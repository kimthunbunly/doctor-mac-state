//! System metric sampling. Each metric returns `Option` so a missing
//! reading never crashes the app.

pub mod cpu;
pub mod disk;
pub mod procs;
pub mod ram;
pub mod temp;

use std::time::{Duration, Instant};

use sysinfo::{CpuRefreshKind, RefreshKind, System};

pub use disk::DiskSample;
pub use ram::RamSample;

/// Disk changes slowly: re-read once a minute.
const DISK_INTERVAL: Duration = Duration::from_secs(60);

/// Latest values.
#[derive(Debug, Default, Clone, Copy)]
pub struct Sample {
    pub cpu_pct: Option<f64>,
    pub ram: Option<RamSample>,
    pub disk: Option<DiskSample>,
    /// CPU temperature in °C (`None` if no sensor).
    pub temp_c: Option<f64>,
}

/// Owns the `sysinfo::System` and refreshes only what is needed.
pub struct Sampler {
    /// `None` if sysinfo failed to initialise: CPU then shows `--`.
    sys: Option<System>,
    cpu: cpu::CpuMeter,
    ram: ram::RamMeter,
    disk: Option<DiskSample>,
    disk_read_at: Option<Instant>,
    pub temp: temp::TempMeter,
}

impl Sampler {
    pub fn new() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing().with_usage()),
        )
        .map_err(|e| log::error!("sysinfo init failed: {e:?}"))
        .ok();
        Self {
            sys,
            cpu: cpu::CpuMeter::new(),
            ram: ram::RamMeter::new(),
            disk: None,
            disk_read_at: None,
            temp: temp::TempMeter::new(),
        }
    }

    /// Called every tick (2 s). Must stay cheap.
    pub fn sample(&mut self) -> Sample {
        let cpu_pct = self.sys.as_mut().and_then(|sys| self.cpu.read(sys));
        let ram = self.ram.read();

        let now = Instant::now();
        if self.disk_read_at.is_none_or(|t| now.duration_since(t) >= DISK_INTERVAL) {
            self.disk = disk::read();
            self.disk_read_at = Some(now);
        }

        let temp_c = self.temp.read();
        Sample { cpu_pct, ram, disk: self.disk, temp_c }
    }
}
