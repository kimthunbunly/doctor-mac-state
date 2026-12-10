//! Top apps by CPU and memory, refreshed only on demand (menu open, alerts)
//! plus once a minute in the background so CPU % has a baseline.
//!
//! Processes are grouped by their outermost `.app` bundle, so e.g. all
//! "Google Chrome Helper" processes count towards "Google Chrome".
//! Memory uses phys_footprint (the "Memory" column in Activity Monitor),
//! falling back to resident size for processes we may not inspect.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// Background refresh interval when no menu is open.
const IDLE_REFRESH: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct AppUsage {
    pub name: String,
    /// Percent of one core (like Activity Monitor; can exceed 100).
    pub cpu: f32,
    pub mem_bytes: u64,
}

pub struct ProcTracker {
    sys: System,
    apps: Vec<AppUsage>,
    refreshed_at: Option<Instant>,
}

impl ProcTracker {
    pub fn new() -> Option<Self> {
        let sys = System::new()
            .map_err(|e| log::error!("sysinfo init failed (processes): {e:?}"))
            .ok()?;
        Some(Self { sys, apps: Vec::new(), refreshed_at: None })
    }

    /// Refresh if the last refresh is older than `max_age`.
    pub fn refresh_if_older(&mut self, max_age: Duration) {
        if self.refreshed_at.is_none_or(|t| t.elapsed() >= max_age) {
            self.refresh();
        }
    }

    /// Cheap background refresh so the first menu open already has CPU deltas.
    pub fn idle_refresh(&mut self) {
        self.refresh_if_older(IDLE_REFRESH);
    }

    pub fn refresh(&mut self) {
        let started = Instant::now();
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet),
        );
        let mut groups: HashMap<String, AppUsage> = HashMap::new();
        for (pid, p) in self.sys.processes() {
            if p.thread_kind().is_some() {
                continue; // Linux-style thread entries; not on macOS, but be safe
            }
            let name = app_name(p.exe(), &p.name().to_string_lossy());
            let mem = phys_footprint(pid.as_u32() as i32).unwrap_or_else(|| p.memory());
            let g = groups.entry(name.clone()).or_insert(AppUsage { name, cpu: 0.0, mem_bytes: 0 });
            g.cpu += p.cpu_usage();
            g.mem_bytes += mem;
        }
        self.apps = groups.into_values().collect();
        self.refreshed_at = Some(Instant::now());
        log::debug!("process refresh: {} apps in {:?}", self.apps.len(), started.elapsed());
    }

    pub fn top_cpu(&self, n: usize) -> Vec<AppUsage> {
        let mut v = self.apps.clone();
        v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
        v.truncate(n);
        v
    }

    pub fn top_mem(&self, n: usize) -> Vec<AppUsage> {
        let mut v = self.apps.clone();
        v.sort_by(|a, b| b.mem_bytes.cmp(&a.mem_bytes));
        v.truncate(n);
        v
    }

    /// True once CPU % values are meaningful (needs two refreshes).
    pub fn has_cpu_baseline(&self) -> bool {
        self.refreshed_at.is_some() && self.apps.iter().any(|a| a.cpu > 0.0)
    }
}

/// "…/Google Chrome.app/Contents/Frameworks/…/Google Chrome Helper.app/…" → "Google Chrome".
fn app_name(exe: Option<&Path>, fallback: &str) -> String {
    if let Some(exe) = exe {
        for c in exe.components() {
            let s = c.as_os_str().to_string_lossy();
            if let Some(stem) = s.strip_suffix(".app") {
                return stem.to_string();
            }
        }
    }
    fallback.to_string()
}

fn phys_footprint(pid: i32) -> Option<u64> {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            &mut info as *mut _ as *mut libc::rusage_info_t,
        )
    };
    (rc == 0).then_some(info.ri_phys_footprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_helpers_under_outer_app() {
        let p = Path::new("/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)");
        assert_eq!(app_name(Some(p), "x"), "Google Chrome");
        assert_eq!(app_name(Some(Path::new("/usr/sbin/cfprefsd")), "cfprefsd"), "cfprefsd");
        assert_eq!(app_name(None, "kernel_task"), "kernel_task");
    }
}
