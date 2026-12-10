//! Settings saved as JSON in ~/Library/Application Support/MacState/config.json.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const APP_DIR: &str = "MacState";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    /// Show all metrics in one menu bar item (saves space next to the notch).
    pub combined: bool,
    /// Which metrics are shown in the menu bar.
    pub show: ShowFlags,
    /// Notification thresholds.
    pub alerts: AlertConfig,
}

/// One metric's alert thresholds: warn when value > `warn` for `warn_secs`,
/// critical when value > `crit` for `crit_secs`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RuleConfig {
    pub enabled: bool,
    pub warn: f64,
    pub warn_secs: f64,
    pub crit: f64,
    pub crit_secs: f64,
}

impl RuleConfig {
    const fn new(warn: f64, warn_secs: f64, crit: f64, crit_secs: f64) -> Self {
        Self { enabled: true, warn, warn_secs, crit, crit_secs }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertConfig {
    /// Minimum time between two alerts of the same kind (CPU, RAM, temp).
    pub cooldown_mins: f64,
    /// Disk alerts: at most once per this many hours.
    pub disk_cooldown_hours: f64,
    /// Disk critical also fires when free space drops below this.
    pub disk_crit_free_gb: f64,
    pub cpu: RuleConfig,
    pub ram: RuleConfig,
    pub disk: RuleConfig,
    pub temp: RuleConfig,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            cooldown_mins: 15.0,
            disk_cooldown_hours: 24.0,
            disk_crit_free_gb: 5.0,
            cpu: RuleConfig::new(90.0, 60.0, 95.0, 180.0),
            ram: RuleConfig::new(85.0, 60.0, 95.0, 60.0),
            disk: RuleConfig::new(85.0, 0.0, 95.0, 0.0),
            temp: RuleConfig::new(85.0, 30.0, 95.0, 10.0),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowFlags {
    pub cpu: bool,
    pub ram: bool,
    pub disk: bool,
    pub temp: bool,
}

impl Default for ShowFlags {
    fn default() -> Self {
        Self { cpu: true, ram: true, disk: true, temp: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            combined: true,
            show: ShowFlags::default(),
            alerts: AlertConfig::default(),
        }
    }
}

fn dir() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join(APP_DIR))
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("config.json"))
}

/// Read a JSON file from the app's folder (missing/corrupt → None).
pub fn load_json<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    let text = fs::read_to_string(dir()?.join(name)).ok()?;
    serde_json::from_str(&text).map_err(|e| log::warn!("bad {name}: {e}")).ok()
}

/// Atomically write a JSON file into the app's folder.
pub fn save_json<T: Serialize>(name: &str, value: &T) {
    let Some(d) = dir() else { return };
    let p = d.join(name);
    let result = (|| -> std::io::Result<()> {
        fs::create_dir_all(&d)?;
        let tmp = p.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
        fs::rename(&tmp, &p)
    })();
    if let Err(e) = result {
        log::error!("could not save {}: {e}", p.display());
    }
}

impl Config {
    /// Missing file → defaults. Corrupt file → backed up as config.json.bad, defaults used.
    pub fn load() -> Self {
        let Some(p) = path() else { return Self::default() };
        match fs::read_to_string(&p) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("bad config {}: {e}; using defaults", p.display());
                let _ = fs::rename(&p, p.with_extension("json.bad"));
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Atomic save: write a temp file, then rename over the old one.
    pub fn save(&self) {
        save_json("config.json", self);
    }
}
