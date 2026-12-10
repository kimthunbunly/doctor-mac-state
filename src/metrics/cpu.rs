//! Total CPU usage %, computed by sysinfo from tick deltas between two calls
//! (same approach as Stats: host_processor_info deltas).

use sysinfo::System;

pub struct CpuMeter {
    primed: bool,
}

impl CpuMeter {
    pub fn new() -> Self {
        Self { primed: false }
    }

    /// Returns `None` on the very first call: usage needs two samples.
    pub fn read(&mut self, sys: &mut System) -> Option<f64> {
        sys.refresh_cpu_usage();
        if !self.primed {
            self.primed = true;
            return None;
        }
        let v = sys.global_cpu_usage() as f64;
        v.is_finite().then(|| v.clamp(0.0, 100.0))
    }
}
