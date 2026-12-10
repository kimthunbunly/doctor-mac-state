//! Short detail lines shown at the top of each item's menu.

use crate::menubar::MetricKind;
use crate::metrics::ram::sysctl_u64;
use crate::metrics::Sample;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0; // memory: Activity Monitor uses binary units
const GB: f64 = 1000.0 * 1000.0 * 1000.0; // disk: Finder uses decimal units

/// Static facts read once at startup.
pub struct CpuInfo {
    cores: Option<u64>,
    p_cores: Option<u64>,
    e_cores: Option<u64>,
}

impl CpuInfo {
    pub fn read() -> Self {
        Self {
            cores: sysctl_u64("hw.logicalcpu"),
            // Apple Silicon: perflevel0 = performance, perflevel1 = efficiency.
            p_cores: sysctl_u64("hw.perflevel0.logicalcpu"),
            e_cores: sysctl_u64("hw.perflevel1.logicalcpu"),
        }
    }

    fn describe(&self) -> Option<String> {
        let n = self.cores?;
        Some(match (self.p_cores, self.e_cores) {
            (Some(p), Some(e)) if p + e == n => format!("{n} cores ({p} performance + {e} efficiency)"),
            _ => format!("{n} cores"),
        })
    }
}

fn load_avg() -> Option<String> {
    let mut l = [0f64; 3];
    let n = unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
    (n == 3).then(|| format!("Load average: {:.2}  {:.2}  {:.2}", l[0], l[1], l[2]))
}

pub fn lines(kind: MetricKind, s: &Sample, cpu: &CpuInfo) -> Vec<String> {
    let mut out = Vec::new();
    match kind {
        MetricKind::Cpu => {
            out.push(match s.cpu_pct {
                Some(v) => format!("Usage: {v:.0}%"),
                None => "Usage: measuring…".into(),
            });
            out.extend(cpu.describe());
            out.extend(load_avg());
        }
        MetricKind::Ram => match s.ram {
            Some(r) => {
                out.push(format!(
                    "Used: {:.1} GB of {:.0} GB ({:.0}%)",
                    r.used_bytes as f64 / GIB,
                    r.total_bytes as f64 / GIB,
                    r.pct
                ));
                out.push(format!(
                    "App {:.1} GB · Wired {:.1} GB · Compressed {:.1} GB",
                    r.app_bytes as f64 / GIB,
                    r.wired_bytes as f64 / GIB,
                    r.compressed_bytes as f64 / GIB
                ));
            }
            None => out.push("Memory info unavailable".into()),
        },
        MetricKind::Disk => match s.disk {
            Some(d) => {
                out.push(format!(
                    "Used: {:.1} GB of {:.1} GB ({:.0}%)",
                    (d.total_bytes - d.free_bytes) as f64 / GB,
                    d.total_bytes as f64 / GB,
                    d.used_pct
                ));
                out.push(format!("Free: {:.1} GB", d.free_bytes as f64 / GB));
            }
            None => out.push("Disk info unavailable".into()),
        },
    }
    out
}
