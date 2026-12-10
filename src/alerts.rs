//! Alert logic: thresholds, "stays high for N seconds", cooldown and reset.
//!
//! Pure Rust (no AppKit) and driven by an explicit `now` (seconds since the
//! Unix epoch), so it is fully unit-tested below.
//!
//! Per metric there are two levels (warning, critical), each a small state machine:
//!
//! ```text
//! armed ──value > threshold──▶ pending(since)
//! pending ──value ≤ threshold──▶ armed               (brief spike: ignored)
//! pending ──held for `duration` and cooldown over──▶ FIRE → disarmed
//! disarmed ──value < threshold × 0.9──▶ armed         (must drop back to normal first)
//! ```
//!
//! A critical alert also disarms that metric's warning, so a warning never
//! follows a critical one. Warning → critical escalation is always allowed.

use serde::{Deserialize, Serialize};

/// Hysteresis: a level re-arms once the value is 10 % below its threshold.
pub const RESET_FACTOR: f64 = 0.9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    Cpu,
    Ram,
    Disk,
    Temp,
}

impl Metric {
    pub const ALL: [Metric; 4] = [Metric::Cpu, Metric::Ram, Metric::Disk, Metric::Temp];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Warning,
    Critical,
}

/// One threshold: fire when `value > threshold` for at least `duration_secs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub threshold: f64,
    pub duration_secs: f64,
    pub cooldown_secs: f64,
}

/// Per-level state, persisted in state.json so restarts don't re-alert.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LevelState {
    pub armed: bool,
    #[serde(skip)]
    pub over_since: Option<f64>,
    pub last_fired: Option<f64>,
}

impl Default for LevelState {
    fn default() -> Self {
        Self { armed: true, over_since: None, last_fired: None }
    }
}

impl LevelState {
    /// Advance one sample. `over` = value is above the threshold (or an extra
    /// trigger such as "< 5 GB free" is active); `normal` = value is back
    /// below the reset level. Returns true if the alert should fire now.
    fn step(&mut self, rule: &Rule, over: bool, normal: bool, now: f64) -> bool {
        if !self.armed && normal {
            self.armed = true;
        }
        if !over {
            self.over_since = None;
            return false;
        }
        let since = *self.over_since.get_or_insert(now);
        let held = now - since >= rule.duration_secs;
        let cooled = self.last_fired.is_none_or(|t| now - t >= rule.cooldown_secs);
        if self.armed && held && cooled {
            self.armed = false;
            self.last_fired = Some(now);
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricState {
    pub warning: LevelState,
    pub critical: LevelState,
}

/// Rules for one metric. `crit_extra` is an additional critical trigger
/// evaluated by the caller (disk: "less than 5 GB free").
#[derive(Debug, Clone, Copy)]
pub struct MetricRules {
    pub enabled: bool,
    pub warning: Rule,
    pub critical: Rule,
}

/// An alert to send.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fired {
    pub metric: Metric,
    pub level: Level,
    pub value: f64,
    /// How long the value has been over the threshold (seconds).
    pub held_secs: f64,
}

impl MetricState {
    /// Feed one sample. Returns at most one alert (critical wins).
    pub fn update(
        &mut self,
        metric: Metric,
        rules: &MetricRules,
        value: f64,
        crit_extra: bool,
        crit_extra_normal: bool,
        now: f64,
    ) -> Option<Fired> {
        if !rules.enabled {
            // Disabled: forget pending timers but keep cooldown history.
            self.warning.over_since = None;
            self.critical.over_since = None;
            return None;
        }
        let crit_over = value > rules.critical.threshold || crit_extra;
        let crit_normal =
            value < rules.critical.threshold * RESET_FACTOR && crit_extra_normal;
        let crit_since = self.critical.over_since;
        if self.critical.step(&rules.critical, crit_over, crit_normal, now) {
            // No warning after a critical alert until things return to normal.
            self.warning.armed = false;
            self.warning.last_fired = Some(now);
            let held = now - crit_since.unwrap_or(now);
            return Some(Fired { metric, level: Level::Critical, value, held_secs: held });
        }

        let warn_over = value > rules.warning.threshold;
        let warn_normal = value < rules.warning.threshold * RESET_FACTOR;
        let warn_since = self.warning.over_since;
        if self.warning.step(&rules.warning, warn_over, warn_normal, now) {
            let held = now - warn_since.unwrap_or(now);
            return Some(Fired { metric, level: Level::Warning, value, held_secs: held });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: f64 = 60.0;

    fn cpu_rules() -> MetricRules {
        MetricRules {
            enabled: true,
            warning: Rule { threshold: 90.0, duration_secs: MIN, cooldown_secs: 15.0 * MIN },
            critical: Rule { threshold: 95.0, duration_secs: 3.0 * MIN, cooldown_secs: 15.0 * MIN },
        }
    }

    /// Feed `value` every 2 s from `from` to `to` (exclusive); collect alerts.
    fn run(s: &mut MetricState, r: &MetricRules, value: f64, from: f64, to: f64) -> Vec<(Level, f64)> {
        let mut out = Vec::new();
        let mut t = from;
        while t < to {
            if let Some(f) = s.update(Metric::Cpu, r, value, false, true, t) {
                out.push((f.level, t));
            }
            t += 2.0;
        }
        out
    }

    #[test]
    fn brief_spike_is_ignored() {
        let (mut s, r) = (MetricState::default(), cpu_rules());
        assert!(run(&mut s, &r, 99.0, 0.0, 50.0).is_empty()); // 50 s < 60 s
        assert!(run(&mut s, &r, 20.0, 50.0, 60.0).is_empty());
        assert!(run(&mut s, &r, 92.0, 60.0, 110.0).is_empty()); // timer restarted
    }

    #[test]
    fn sustained_fires_once() {
        let (mut s, r) = (MetricState::default(), cpu_rules());
        let fired = run(&mut s, &r, 92.0, 0.0, 30.0 * MIN);
        assert_eq!(fired, vec![(Level::Warning, 60.0)]);
    }

    #[test]
    fn needs_drop_below_reset_level_to_fire_again() {
        let (mut s, r) = (MetricState::default(), cpu_rules());
        assert_eq!(run(&mut s, &r, 92.0, 0.0, 2.0 * MIN).len(), 1);
        // Dips to 85 % (not below 81 %), then high again long after cooldown: no alert.
        run(&mut s, &r, 85.0, 2.0 * MIN, 3.0 * MIN);
        assert!(run(&mut s, &r, 92.0, 3.0 * MIN, 40.0 * MIN).is_empty());
        // Drops below 81 %, then high again after cooldown: fires.
        run(&mut s, &r, 50.0, 40.0 * MIN, 41.0 * MIN);
        let fired = run(&mut s, &r, 92.0, 41.0 * MIN, 45.0 * MIN);
        assert_eq!(fired, vec![(Level::Warning, 42.0 * MIN)]);
    }

    #[test]
    fn cooldown_blocks_repeat_even_after_reset() {
        let (mut s, r) = (MetricState::default(), cpu_rules());
        assert_eq!(run(&mut s, &r, 92.0, 0.0, 2.0 * MIN).len(), 1); // fired at 60 s
        run(&mut s, &r, 10.0, 2.0 * MIN, 3.0 * MIN); // reset
        // High again at 3 min: held by 4 min, but cooldown lasts until 16 min.
        let fired = run(&mut s, &r, 92.0, 3.0 * MIN, 20.0 * MIN);
        assert_eq!(fired, vec![(Level::Warning, 16.0 * MIN)]);
    }

    #[test]
    fn escalates_to_critical_and_no_warning_after() {
        let (mut s, r) = (MetricState::default(), cpu_rules());
        let fired = run(&mut s, &r, 97.0, 0.0, 10.0 * MIN);
        assert_eq!(fired, vec![(Level::Warning, 60.0), (Level::Critical, 3.0 * MIN)]);
        // Drops to 92 % (still above warning): no new warning.
        assert!(run(&mut s, &r, 92.0, 10.0 * MIN, 60.0 * MIN).is_empty());
    }

    #[test]
    fn critical_extra_trigger_and_once_per_day() {
        // Disk: no duration, 24 h cooldown, critical also on "< 5 GB free".
        let day = 24.0 * 3600.0;
        let r = MetricRules {
            enabled: true,
            warning: Rule { threshold: 85.0, duration_secs: 0.0, cooldown_secs: day },
            critical: Rule { threshold: 95.0, duration_secs: 0.0, cooldown_secs: day },
        };
        let mut s = MetricState::default();
        // 90 % used but < 5 GB free → critical immediately.
        let f = s.update(Metric::Disk, &r, 90.0, true, false, 0.0).unwrap();
        assert_eq!(f.level, Level::Critical);
        // Space freed (back to normal), then full again 1 h later: still inside 24 h.
        assert!(s.update(Metric::Disk, &r, 50.0, false, true, 1800.0).is_none());
        assert!(s.update(Metric::Disk, &r, 96.0, false, true, 3600.0).is_none());
        // Next day: fires again.
        let f = s.update(Metric::Disk, &r, 96.0, false, true, day + 3600.0).unwrap();
        assert_eq!(f.level, Level::Critical);
    }

    #[test]
    fn disabled_never_fires() {
        let mut r = cpu_rules();
        r.enabled = false;
        let mut s = MetricState::default();
        assert!(run(&mut s, &r, 99.0, 0.0, 30.0 * MIN).is_empty());
    }

    #[test]
    fn state_roundtrips_through_json() {
        let mut s = MetricState::default();
        s.critical.armed = false;
        s.critical.last_fired = Some(123.0);
        let back: MetricState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.critical.last_fired, Some(123.0));
        assert!(!back.critical.armed);
    }
}
