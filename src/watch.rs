//! Connects samples to the alert state machines and builds the messages.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::alerts::{Fired, Level, Metric, MetricRules, MetricState, Rule};
use crate::config::{self, AlertConfig, RuleConfig};
use crate::details::fmt_mem;
use crate::metrics::procs::ProcTracker;
use crate::metrics::Sample;

const STATE_FILE: &str = "alert_state.json";
const GB: f64 = 1e9;

pub struct AlertEngine {
    states: HashMap<Metric, MetricState>,
}

/// A notification ready to send.
#[derive(Debug, Clone)]
pub struct Notice {
    pub id: String,
    pub title: String,
    pub body: String,
    pub sound: bool,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn rules(r: &RuleConfig, cooldown_secs: f64) -> MetricRules {
    MetricRules {
        enabled: r.enabled,
        warning: Rule { threshold: r.warn, duration_secs: r.warn_secs, cooldown_secs },
        critical: Rule { threshold: r.crit, duration_secs: r.crit_secs, cooldown_secs },
    }
}

pub fn rule_config(cfg: &AlertConfig, m: Metric) -> &RuleConfig {
    match m {
        Metric::Cpu => &cfg.cpu,
        Metric::Ram => &cfg.ram,
        Metric::Disk => &cfg.disk,
        Metric::Temp => &cfg.temp,
    }
}

pub fn rule_config_mut(cfg: &mut AlertConfig, m: Metric) -> &mut RuleConfig {
    match m {
        Metric::Cpu => &mut cfg.cpu,
        Metric::Ram => &mut cfg.ram,
        Metric::Disk => &mut cfg.disk,
        Metric::Temp => &mut cfg.temp,
    }
}

impl AlertEngine {
    /// Loads the saved alert state (cooldowns survive restarts).
    pub fn load() -> Self {
        Self { states: config::load_json(STATE_FILE).unwrap_or_default() }
    }

    /// After sleep: forget "over since" timers, so time asleep doesn't
    /// count towards "high for N seconds".
    pub fn reset_pending(&mut self) {
        for st in self.states.values_mut() {
            st.warning.over_since = None;
            st.critical.over_since = None;
        }
    }

    /// Feed the latest sample; returns alerts that fired.
    pub fn check(&mut self, s: &Sample, temp_c: Option<f64>, cfg: &AlertConfig) -> Vec<Fired> {
        let t = now();
        let cooldown = cfg.cooldown_mins * 60.0;
        let disk_cooldown = cfg.disk_cooldown_hours * 3600.0;
        let before = self.states.clone();
        let mut fired = Vec::new();

        let mut feed = |m: Metric, value: Option<f64>, cd: f64, extra: bool, extra_normal: bool| {
            let Some(v) = value else { return };
            let st = self.states.entry(m).or_default();
            if let Some(f) = st.update(m, &rules(rule_config(cfg, m), cd), v, extra, extra_normal, t) {
                fired.push(f);
            }
        };
        feed(Metric::Cpu, s.cpu_pct, cooldown, false, true);
        feed(Metric::Ram, s.ram.map(|r| r.pct), cooldown, false, true);
        if let Some(d) = s.disk {
            let limit = cfg.disk_crit_free_gb * GB;
            let free = d.free_bytes as f64;
            feed(Metric::Disk, Some(d.used_pct), disk_cooldown, free < limit, free >= limit * 1.1);
        }
        feed(Metric::Temp, temp_c, cooldown, false, true);

        if self.states != before {
            config::save_json(STATE_FILE, &self.states);
        }
        fired
    }
}

fn held(secs: f64) -> String {
    if secs >= 90.0 {
        format!(" for {:.0} min", secs / 60.0)
    } else if secs >= 5.0 {
        format!(" for {:.0} s", secs)
    } else {
        String::new()
    }
}

/// Turn a fired alert into notification text. `procs` (refreshed by the
/// caller) supplies the top app for CPU and memory alerts.
pub fn notice(f: &Fired, s: &Sample, procs: Option<&ProcTracker>) -> Notice {
    let crit = f.level == Level::Critical;
    let v = f.value;
    let top_cpu = procs
        .and_then(|p| p.top_cpu(1).into_iter().next())
        .map(|a| format!(" — top app: {} ({:.0}%)", a.name, a.cpu))
        .unwrap_or_default();
    let top_mem = procs
        .and_then(|p| p.top_mem(1).into_iter().next())
        .map(|a| format!(" — top app: {} ({})", a.name, fmt_mem(a.mem_bytes)))
        .unwrap_or_default();
    let free_gb = s.disk.map(|d| d.free_bytes as f64 / GB).unwrap_or(0.0);

    let title = match (f.metric, crit) {
        (Metric::Cpu, false) => format!("⚠️ CPU at {v:.0}%{}{top_cpu}", held(f.held_secs)),
        (Metric::Cpu, true) => format!("🔥 CPU at {v:.0}%{}{top_cpu}", held(f.held_secs)),
        (Metric::Ram, false) => format!("⚠️ RAM is {v:.0}% full{top_mem}"),
        (Metric::Ram, true) => format!("🔥 RAM is {v:.0}% full{top_mem}"),
        (Metric::Disk, false) => format!("💾 Disk is {v:.0}% full — {free_gb:.1} GB left"),
        (Metric::Disk, true) => format!("💾 Disk almost full — only {free_gb:.1} GB left"),
        (Metric::Temp, false) => format!("🌡️ CPU is warm: {v:.0}°C{top_cpu}"),
        (Metric::Temp, true) => format!("🔥 CPU is hot: {v:.0}°C{top_cpu}"),
    };
    let body = match f.metric {
        Metric::Disk => "Click to open Storage settings.",
        _ => "Click to open Activity Monitor.",
    };
    let metric = match f.metric {
        Metric::Cpu => "cpu",
        Metric::Ram => "ram",
        Metric::Disk => "disk",
        Metric::Temp => "temp",
    };
    let level = if crit { "critical" } else { "warning" };
    Notice { id: format!("{metric}-{level}"), title, body: body.into(), sound: crit }
}
