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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowFlags {
    pub cpu: bool,
    pub ram: bool,
    pub disk: bool,
}

impl Default for ShowFlags {
    fn default() -> Self {
        Self { cpu: true, ram: true, disk: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self { version: 1, combined: true, show: ShowFlags::default() }
    }
}

fn path() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join(APP_DIR).join("config.json"))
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
        let Some(p) = path() else { return };
        let result = (|| -> std::io::Result<()> {
            fs::create_dir_all(p.parent().unwrap())?;
            let tmp = p.with_extension("json.tmp");
            fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
            fs::rename(&tmp, &p)
        })();
        if let Err(e) = result {
            log::error!("could not save config {}: {e}", p.display());
        }
    }
}
