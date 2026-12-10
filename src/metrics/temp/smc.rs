//! AppleSMC temperature keys (fallback for Intel Macs and M-chips without
//! HID temperature services). Key lists adapted from Stats' Sensors module
//! (MIT, see CREDITS).

use std::ffi::{c_char, c_void, CString};

use super::{average, plausible};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, owning_task: u32, kind: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connection: u32,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
}

const KERNEL_INDEX_SMC: u32 = 2;
const SMC_CMD_READ_BYTES: u8 = 5;
const SMC_CMD_READ_KEYINFO: u8 = 9;

/// CPU temperature keys by chip family. Only keys that return a plausible
/// value on this Mac are used.
const CPU_KEYS: &[&str] = &[
    // Apple M1
    "Tp09", "Tp0T", "Tp01", "Tp05", "Tp0D", "Tp0H", "Tp0L", "Tp0P", "Tp0X", "Tp0b",
    // Apple M2
    "Tp1h", "Tp1t", "Tp1p", "Tp1l", "Tp0f", "Tp0j",
    // Apple M3
    "Te05", "Te0L", "Te0P", "Te0S", "Tf04", "Tf09", "Tf0A", "Tf0B", "Tf0D", "Tf0E",
    "Tf44", "Tf49", "Tf4A", "Tf4B", "Tf4D", "Tf4E",
    // Apple M4
    "Te09", "Te0H", "Tp0V", "Tp0Y", "Tp0e",
    // Intel
    "TC0P", "TC0D", "TC0E", "TC0F", "TC1C", "TC2C", "TC3C", "TC4C",
];

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyDataVers {
    major: u8,
    minor: u8,
    build: u8,
    reserved: u8,
    release: u16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PLimitData {
    version: u16,
    length: u16,
    cpu_p_limit: u32,
    gpu_p_limit: u32,
    mem_p_limit: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyInfo {
    data_size: u32,
    data_type: u32,
    data_attributes: u8,
}

/// Mirrors the kernel's SMCKeyData_t (80 bytes).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyData {
    key: u32,
    vers: KeyDataVers,
    p_limit: PLimitData,
    key_info: KeyInfo,
    result: u8,
    status: u8,
    data8: u8,
    data32: u32,
    bytes: [u8; 32],
}

const _: () = assert!(std::mem::size_of::<KeyData>() == 80);

fn fourcc(s: &str) -> u32 {
    s.bytes().fold(0u32, |acc, b| (acc << 8) | b as u32)
}

struct Smc {
    conn: u32,
}

impl Smc {
    fn open() -> Option<Self> {
        unsafe {
            let name = CString::new("AppleSMC").ok()?;
            let service = IOServiceGetMatchingService(0, IOServiceMatching(name.as_ptr()));
            if service == 0 {
                return None;
            }
            let mut conn = 0u32;
            #[allow(deprecated)]
            let task = libc::mach_task_self();
            let kr = IOServiceOpen(service, task, 0, &mut conn);
            IOObjectRelease(service);
            (kr == 0).then_some(Self { conn })
        }
    }

    fn call(&self, input: &KeyData) -> Option<KeyData> {
        let mut out = KeyData::default();
        let mut size = std::mem::size_of::<KeyData>();
        let kr = unsafe {
            IOConnectCallStructMethod(
                self.conn,
                KERNEL_INDEX_SMC,
                input as *const _ as *const c_void,
                std::mem::size_of::<KeyData>(),
                &mut out as *mut _ as *mut c_void,
                &mut size,
            )
        };
        (kr == 0 && out.result == 0).then_some(out)
    }

    /// Read a temperature key in °C.
    fn read_temp(&self, key: &str) -> Option<f64> {
        let info = self.call(&KeyData { key: fourcc(key), data8: SMC_CMD_READ_KEYINFO, ..Default::default() })?;
        let size = info.key_info.data_size;
        if size == 0 || size > 32 {
            return None;
        }
        let mut req = KeyData { key: fourcc(key), data8: SMC_CMD_READ_BYTES, ..Default::default() };
        req.key_info.data_size = size;
        let out = self.call(&req)?;
        let b = out.bytes;
        let v = match &info.key_info.data_type.to_be_bytes() {
            b"flt " if size >= 4 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            b"sp78" if size >= 2 => i16::from_be_bytes([b[0], b[1]]) as f64 / 256.0,
            b"fpe2" if size >= 2 => u16::from_be_bytes([b[0], b[1]]) as f64 / 4.0,
            _ => return None,
        };
        plausible(v).then_some(v)
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.conn) };
    }
}

pub struct SmcProvider {
    smc: Smc,
    keys: Vec<&'static str>,
}

impl SmcProvider {
    pub fn new() -> Option<Self> {
        let smc = Smc::open()?;
        let keys: Vec<_> = CPU_KEYS.iter().copied().filter(|k| smc.read_temp(k).is_some()).collect();
        if keys.is_empty() { None } else { Some(Self { smc, keys }) }
    }

    pub fn keys(&self) -> &[&'static str] {
        &self.keys
    }

    pub fn read(&mut self) -> Option<f64> {
        average(self.keys.iter().filter_map(|k| self.smc.read_temp(k)))
    }
}

/// Debug aid: log every known key that answers on this Mac.
pub fn log_known_keys() {
    let Some(smc) = Smc::open() else {
        log::info!("SMC: not available");
        return;
    };
    for k in CPU_KEYS {
        if let Some(v) = smc.read_temp(k) {
            log::info!("SMC key {k}: {v:.1} °C");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fourcc_packs_big_endian() {
        assert_eq!(super::fourcc("TC0P"), 0x5443_3050);
    }
}
