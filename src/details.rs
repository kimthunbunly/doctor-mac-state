//! Short detail lines shown in each item's menu.

use crate::menubar::{DetailLine, MetricKind};
use crate::metrics::procs::{AppUsage, ProcTracker};
use crate::metrics::ram::sysctl_u64;
use crate::metrics::Sample;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0; // memory: Activity Monitor uses binary units
const GB: f64 = 1000.0 * 1000.0 * 1000.0; // disk: Finder uses decimal units
const TOP_N: usize = 3;
const MAX_NAME: usize = 28;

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

fn short(name: &str) -> String {
    if name.chars().count() <= MAX_NAME {
        name.to_string()
    } else {
        format!("{}…", name.chars().take(MAX_NAME - 1).collect::<String>())
    }
}

pub fn fmt_mem(bytes: u64) -> String {
    let gib = bytes as f64 / GIB;
    if gib >= 1.0 {
        format!("{gib:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn top_lines(out: &mut Vec<DetailLine>, apps: &[AppUsage], value: impl Fn(&AppUsage) -> String) {
    if apps.is_empty() {
        return;
    }
    out.push(DetailLine::new("Top apps:"));
    for a in apps {
        out.push(DetailLine::indented(format!("{}  —  {}", short(&a.name), value(a))));
    }
}

/// Where the temperature comes from: (source name, number of sensors).
pub type TempSource = (&'static str, usize);

pub fn lines(
    kind: MetricKind,
    s: &Sample,
    cpu: &CpuInfo,
    procs: Option<&ProcTracker>,
    temp: TempSource,
) -> Vec<DetailLine> {
    let mut out = Vec::new();
    match kind {
        MetricKind::Cpu => {
            out.push(DetailLine::new(match s.cpu_pct {
                Some(v) => format!("Usage: {v:.0}%"),
                None => "Usage: measuring…".into(),
            }));
            if let Some(t) = s.temp_c {
                out.push(DetailLine::new(format!(
                    "Temperature: {t:.0}°C (average of {} sensors)",
                    temp.1
                )));
            }
            out.extend(cpu.describe().map(DetailLine::new));
            out.extend(load_avg().map(DetailLine::new));
            match procs {
                Some(p) if p.has_cpu_baseline() => {
                    top_lines(&mut out, &p.top_cpu(TOP_N), |a| format!("{:.0}%", a.cpu))
                }
                Some(_) => out.push(DetailLine::new("Top apps: measuring…")),
                None => {}
            }
        }
        MetricKind::Ram => match s.ram {
            Some(r) => {
                out.push(DetailLine::new(format!(
                    "Used: {:.1} GB of {:.0} GB ({:.0}%)",
                    r.used_bytes as f64 / GIB,
                    r.total_bytes as f64 / GIB,
                    r.pct
                )));
                out.push(DetailLine::new(format!(
                    "App {:.1} GB · Wired {:.1} GB · Compressed {:.1} GB",
                    r.app_bytes as f64 / GIB,
                    r.wired_bytes as f64 / GIB,
                    r.compressed_bytes as f64 / GIB
                )));
                if let Some(p) = procs {
                    top_lines(&mut out, &p.top_mem(TOP_N), |a| fmt_mem(a.mem_bytes));
                }
            }
            None => out.push(DetailLine::new("Memory info unavailable")),
        },
        MetricKind::Disk => match s.disk {
            Some(d) => {
                out.push(DetailLine::new(format!(
                    "Used: {:.1} GB of {:.1} GB ({:.0}%)",
                    (d.total_bytes - d.free_bytes) as f64 / GB,
                    d.total_bytes as f64 / GB,
                    d.used_pct
                )));
                out.push(DetailLine::new(format!("Free: {:.1} GB", d.free_bytes as f64 / GB)));
            }
            None => out.push(DetailLine::new("Disk info unavailable")),
        },
        MetricKind::Temp => {
            out.push(DetailLine::new(match s.temp_c {
                Some(t) => format!("CPU: {t:.0}°C"),
                None => "CPU: no reading".into(),
            }));
            out.push(DetailLine::new(format!("Average of {} sensors ({})", temp.1, temp.0)));
        }
    }
    out
}
