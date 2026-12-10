//! RAM usage, computed like Activity Monitor's "Memory Used":
//! app memory (internal − purgeable) + wired + compressed.
//! Same idea as Stats' RAM module; read directly via host_statistics64
//! because sysinfo's "used" figure doesn't match Activity Monitor.

use std::mem;

#[derive(Debug, Clone, Copy)]
pub struct RamSample {
    pub used_bytes: u64,
    pub app_bytes: u64,
    pub wired_bytes: u64,
    pub compressed_bytes: u64,
    pub total_bytes: u64,
    pub pct: f64,
}

pub struct RamMeter {
    host: libc::mach_port_t,
    page_size: u64,
    total_bytes: u64,
}

impl RamMeter {
    pub fn new() -> Self {
        // mach_host_self() adds a port reference on every call, so call it once.
        #[allow(deprecated)]
        let host = unsafe { libc::mach_host_self() };
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        Self { host, page_size, total_bytes: sysctl_u64("hw.memsize").unwrap_or(0) }
    }

    pub fn read(&self) -> Option<RamSample> {
        if self.total_bytes == 0 {
            return None;
        }
        let mut stats: libc::vm_statistics64 = unsafe { mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let kr = unsafe {
            libc::host_statistics64(
                self.host,
                libc::HOST_VM_INFO64,
                &mut stats as *mut _ as libc::host_info64_t,
                &mut count,
            )
        };
        if kr != libc::KERN_SUCCESS {
            log::warn!("host_statistics64 failed: {kr}");
            return None;
        }
        let ps = self.page_size;
        let app = (stats.internal_page_count as u64).saturating_sub(stats.purgeable_count as u64);
        let wired = stats.wire_count as u64;
        let compressed = stats.compressor_page_count as u64;
        let used_bytes = ((app + wired + compressed) * ps).min(self.total_bytes);
        Some(RamSample {
            used_bytes,
            app_bytes: app * ps,
            wired_bytes: wired * ps,
            compressed_bytes: compressed * ps,
            total_bytes: self.total_bytes,
            pct: used_bytes as f64 / self.total_bytes as f64 * 100.0,
        })
    }
}

/// Reads an integer sysctl (works for 4- and 8-byte values on little-endian Macs).
pub fn sysctl_u64(name: &str) -> Option<u64> {
    let cname = std::ffi::CString::new(name).ok()?;
    let mut value: u64 = 0;
    let mut size = mem::size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            &mut value as *mut u64 as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(value)
}
