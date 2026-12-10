//! CPU temperature (°C). Apple has no public API, so this uses the same
//! approach as Stats' Sensors module:
//!
//! 1. Apple Silicon: IOHIDEventSystemClient temperature services (private IOKit).
//! 2. Fallback: AppleSMC keys (Intel, and newer M-chips without HID sensors).
//! 3. Nothing found → `None`; the app then hides the temperature item.
//!
//! The reported value is the average of the CPU-core sensors (less spiky
//! than the hottest single sensor). Readings outside 15–130 °C are ignored
//! (some SMC keys exist on chips where they don't hold a CPU temperature and
//! decode to single-digit values).

use std::collections::VecDeque;
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2_foundation::{NSDictionary, NSNumber, NSString};

mod smc;

type CFTypeRef = *const c_void;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDEventSystemClientCreate(allocator: CFTypeRef) -> CFTypeRef;
    fn IOHIDEventSystemClientSetMatching(client: CFTypeRef, matching: CFTypeRef) -> i32;
    fn IOHIDEventSystemClientCopyServices(client: CFTypeRef) -> CFTypeRef;
    fn IOHIDServiceClientCopyProperty(service: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn IOHIDServiceClientCopyEvent(service: CFTypeRef, kind: i64, options: i32, timestamp: i64) -> CFTypeRef;
    fn IOHIDEventGetFloatValue(event: CFTypeRef, field: i32) -> f64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
}

const HID_PAGE_APPLE_VENDOR: i32 = 0xff00;
const HID_USAGE_TEMPERATURE_SENSOR: i32 = 5;
const HID_EVENT_TYPE_TEMPERATURE: i64 = 15;
const HID_EVENT_FIELD_TEMPERATURE: i32 = 15 << 16;

/// Smooth over a few samples to avoid flicker.
const SMOOTHING: usize = 3;
/// HID sensors read per tick (round-robin). Each read is a round trip to
/// the HID daemon, so reading all ~26 every 2 s would cost ~1% CPU alone.
const HID_READS_PER_TICK: usize = 4;

pub fn plausible(c: f64) -> bool {
    c.is_finite() && (15.0..=130.0).contains(&c)
}

/// Is this HID sensor name a CPU-core sensor?
/// Apple Silicon: "PMU tdie*" (die), "pACC MTR Temp Sensor*" (performance
/// cores), "eACC MTR Temp Sensor*" (efficiency cores).
fn is_cpu_sensor(name: &str) -> bool {
    name.contains("tdie") || name.contains("pACC MTR") || name.contains("eACC MTR")
}

struct HidProvider {
    client: CFTypeRef,
    services: CFTypeRef,
    /// (name, service) for the CPU sensors; services are owned by `services`.
    cpu: Vec<(String, CFTypeRef)>,
    /// Latest reading per CPU sensor.
    last: Vec<Option<f64>>,
    cursor: usize,
}

impl HidProvider {
    fn new() -> Option<Self> {
        unsafe {
            let client = IOHIDEventSystemClientCreate(std::ptr::null());
            if client.is_null() {
                return None;
            }
            let matching: Retained<NSDictionary<NSString, NSNumber>> = NSDictionary::from_retained_objects(
                &[&*NSString::from_str("PrimaryUsagePage"), &*NSString::from_str("PrimaryUsage")],
                &[NSNumber::new_i32(HID_PAGE_APPLE_VENDOR), NSNumber::new_i32(HID_USAGE_TEMPERATURE_SENSOR)],
            );
            IOHIDEventSystemClientSetMatching(client, Retained::as_ptr(&matching).cast());
            let services = IOHIDEventSystemClientCopyServices(client);
            if services.is_null() {
                CFRelease(client);
                return None;
            }
            let mut p = Self { client, services, cpu: Vec::new(), last: Vec::new(), cursor: 0 };
            for (name, svc) in p.all() {
                if is_cpu_sensor(&name) {
                    p.cpu.push((name, svc));
                }
            }
            // First reading: all sensors once.
            p.last = p.cpu.iter().map(|(_, s)| Self::read_one(*s)).collect();
            if p.cpu.is_empty() { None } else { Some(p) }
        }
    }

    /// Every temperature service: (product name, service).
    fn all(&self) -> Vec<(String, CFTypeRef)> {
        let mut out = Vec::new();
        unsafe {
            let key = NSString::from_str("Product");
            for i in 0..CFArrayGetCount(self.services) {
                let svc = CFArrayGetValueAtIndex(self.services, i);
                let prop = IOHIDServiceClientCopyProperty(svc, Retained::as_ptr(&key).cast());
                if prop.is_null() {
                    continue;
                }
                // CFStringRef is toll-free bridged with NSString.
                let name = (*(prop as *const NSString)).to_string();
                CFRelease(prop);
                out.push((name, svc));
            }
        }
        out
    }

    fn read_one(svc: CFTypeRef) -> Option<f64> {
        unsafe {
            let ev = IOHIDServiceClientCopyEvent(svc, HID_EVENT_TYPE_TEMPERATURE, 0, 0);
            if ev.is_null() {
                return None;
            }
            let v = IOHIDEventGetFloatValue(ev, HID_EVENT_FIELD_TEMPERATURE);
            CFRelease(ev);
            plausible(v).then_some(v)
        }
    }

    /// Refresh a few sensors (round-robin) and average the latest values.
    fn read(&mut self) -> Option<f64> {
        let n = self.cpu.len();
        for _ in 0..HID_READS_PER_TICK.min(n) {
            let i = self.cursor % n;
            self.last[i] = Self::read_one(self.cpu[i].1);
            self.cursor = (self.cursor + 1) % n;
        }
        average(self.last.iter().flatten().copied())
    }
}

impl Drop for HidProvider {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.services);
            CFRelease(self.client);
        }
    }
}

pub fn average(it: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = it.fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / n as f64)
}

enum Source {
    Hid(HidProvider),
    Smc(smc::SmcProvider),
}

pub struct TempMeter {
    source: Option<Source>,
    recent: VecDeque<f64>,
}

impl TempMeter {
    /// Probe sensors once at startup.
    pub fn new() -> Self {
        let source = match HidProvider::new().filter(|p| p.last.iter().any(|v| v.is_some())) {
            Some(p) => {
                log::info!("temperature: HID, {} CPU sensors", p.cpu.len());
                Some(Source::Hid(p))
            }
            None => match smc::SmcProvider::new() {
                Some(p) => {
                    log::info!("temperature: SMC keys {:?}", p.keys());
                    Some(Source::Smc(p))
                }
                None => {
                    log::warn!("temperature: no sensor found; item hidden");
                    None
                }
            },
        };
        Self { source, recent: VecDeque::new() }
    }

    pub fn available(&self) -> bool {
        self.source.is_some()
    }

    pub fn source_name(&self) -> &'static str {
        match &self.source {
            Some(Source::Hid(_)) => "IOKit HID sensors",
            Some(Source::Smc(_)) => "SMC sensors",
            None => "none",
        }
    }

    pub fn sensor_count(&self) -> usize {
        match &self.source {
            Some(Source::Hid(p)) => p.cpu.len(),
            Some(Source::Smc(p)) => p.keys().len(),
            None => 0,
        }
    }

    pub fn read(&mut self) -> Option<f64> {
        let v = match self.source.as_mut()? {
            Source::Hid(p) => p.read(),
            Source::Smc(p) => p.read(),
        }?;
        self.recent.push_back(v);
        while self.recent.len() > SMOOTHING {
            self.recent.pop_front();
        }
        average(self.recent.iter().copied())
    }
}

/// Debug aid (MACSTATE_SENSORS=1): log every sensor and its value.
pub fn log_all_sensors() {
    match HidProvider::new() {
        Some(p) => {
            for (name, svc) in p.all() {
                let mark = if is_cpu_sensor(&name) { "cpu" } else { "   " };
                log::info!("HID {mark} {name:<30} {:?}", HidProvider::read_one(svc));
            }
        }
        None => log::info!("no HID CPU sensors"),
    }
    smc::log_known_keys();
}
