//! MacState — menu bar system monitor.

mod alerts;
mod config;
mod details;
mod login;
mod menubar;
mod metrics;
mod notify;
mod settings_ui;
mod watch;

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSTimer};

use config::Config;
use details::CpuInfo;
use alerts::Metric;
use menubar::{Action, MenuBar, MenuModel, MetricKind, Reading};
use notify::{Notifier, Permission};
use watch::AlertEngine;
use metrics::procs::ProcTracker;
use metrics::{Sample, Sampler};
use std::time::{Duration, Instant};

const TICK_SECS: f64 = 2.0;

/// Numbers turn red above these limits.
const RED_PCT: f64 = 90.0;
const RED_TEMP_C: f64 = 90.0;

struct App {
    config: Config,
    sampler: Sampler,
    last: Sample,
    cpu_info: CpuInfo,
    /// Top apps; `None` if process listing is unavailable.
    procs: Option<ProcTracker>,
    bar: MenuBar,
    alerts: AlertEngine,
    notifier: Notifier,
    ticks: u64,
    /// Detects sleep/wake: a long gap between ticks.
    last_tick: Instant,
    /// MACSTATE_SNAPSHOT=<dir>: write PNGs of the menu bar items (debug aid).
    snapshot_dir: Option<PathBuf>,
}

thread_local! {
    /// The app state lives on the main thread; timer and menu callbacks reach it here.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(app) = a.as_mut() {
                f(app);
            }
        }
    });
}

fn reading(kind: MetricKind, value: Option<f64>) -> Reading {
    let limit = if kind == MetricKind::Temp { RED_TEMP_C } else { RED_PCT };
    Reading { kind, value, alert: value.is_some_and(|v| v > limit), suffix: None }
}

/// "(43°)" shown after the CPU percentage.
fn temp_suffix(temp_c: Option<f64>) -> menubar::Suffix {
    menubar::Suffix {
        text: match temp_c {
            Some(t) => format!("({t:.0}°)"),
            None => "(--°)".into(),
        },
        alert: temp_c.is_some_and(|t| t > RED_TEMP_C),
    }
}

impl App {
    fn tick(&mut self, mtm: MainThreadMarker) {
        let gap = self.last_tick.elapsed();
        self.last_tick = Instant::now();
        if gap > Duration::from_secs(30) {
            log::info!("woke up after {gap:?}: resetting alert timers");
            self.alerts.reset_pending();
        }
        let s = self.sampler.sample();
        log::debug!("sample: {s:?}");
        self.last = s;
        let mut cpu = reading(MetricKind::Cpu, s.cpu_pct);
        if temp_attached(&self.config, self.temp_available()) {
            cpu.suffix = Some(temp_suffix(s.temp_c));
        }
        self.bar.update(
            &[
                cpu,
                reading(MetricKind::Ram, s.ram.map(|r| r.pct)),
                reading(MetricKind::Disk, s.disk.map(|d| d.used_pct)),
                reading(MetricKind::Temp, s.temp_c),
            ],
            mtm,
        );
        if let Some(p) = self.procs.as_mut() {
            if self.bar.any_menu_open() {
                p.refresh(); // live top apps while a menu is open
            } else {
                p.idle_refresh(); // once a minute: keeps a CPU baseline
            }
        }
        self.refresh_details(false);
        self.check_alerts();

        self.ticks += 1;
        if self.ticks == 3 {
            if let Some(dir) = &self.snapshot_dir {
                self.bar.snapshot(dir, mtm);
                // Also log the menu text (debug aid).
                if let Some(p) = self.procs.as_mut() {
                    p.refresh();
                }
                for k in MetricKind::ALL {
                    for l in details::lines(k, &self.last, &self.cpu_info, self.procs.as_ref(), self.temp_source()) {
                        log::info!("{k:?} | {}{}", if l.indent { "    " } else { "" }, l.text);
                    }
                }
            }
        }
    }

    fn refresh_details(&self, only_new: bool) {
        let temp = self.temp_source();
        self.bar.refresh_details(only_new, |k| {
            details::lines(k, &self.last, &self.cpu_info, self.procs.as_ref(), temp)
        });
    }

    fn temp_source(&self) -> details::TempSource {
        (self.sampler.temp.source_name(), self.sampler.temp.sensor_count())
    }

    fn temp_available(&self) -> bool {
        self.sampler.temp.available()
    }

    fn check_alerts(&mut self) {
        let fired = self.alerts.check(&self.last, self.last.temp_c, &self.config.alerts);
        if fired.is_empty() {
            return;
        }
        // Fresh top-app data for the message.
        if let Some(p) = self.procs.as_mut() {
            p.refresh_if_older(Duration::from_secs(2));
        }
        for f in fired {
            let n = watch::notice(&f, &self.last, self.procs.as_ref());
            log::info!("alert {:?} {:?}: {}", f.metric, f.level, n.title);
            self.notifier.send(&n.id, &n.title, &n.body, n.sound);
        }
    }

    fn menu_model(&self) -> MenuModel {
        let mut alert_metrics = vec![Metric::Cpu, Metric::Ram, Metric::Disk];
        if self.temp_available() {
            alert_metrics.push(Metric::Temp);
        }
        let alert_on = alert_metrics
            .iter()
            .copied()
            .filter(|m| watch::rule_config(&self.config.alerts, *m).enabled)
            .collect();
        let permission_problem = match notify::permission() {
            Permission::Denied => Some("Notifications are turned off for MacState"),
            Permission::Unavailable => Some("Notifications need MacState.app (not cargo run)"),
            _ => None,
        };
        MenuModel { alert_on, alert_metrics, permission_problem, launch_at_login: login::is_enabled() }
    }

    fn on_menu_open(&mut self) {
        if let Some(p) = self.procs.as_mut() {
            p.refresh_if_older(Duration::from_secs(1));
        }
        self.bar.sync(&self.menu_model());
        self.refresh_details(true);
        self.notifier.refresh_permission(); // for the next time the menu opens
    }

    fn send_test_notifications(&self) {
        let top = self
            .procs
            .as_ref()
            .and_then(|p| p.top_mem(1).into_iter().next())
            .map(|a| format!(" — top app: {} ({})", a.name, details::fmt_mem(a.mem_bytes)))
            .unwrap_or_default();
        let ram = self.last.ram.map(|r| r.pct).unwrap_or(0.0);
        self.notifier.send(
            "test-warning",
            &format!("⚠️ Test: RAM is {ram:.0}% full{top}"),
            "Test warning (silent). Click to open Activity Monitor.",
            false,
        );
        self.notifier.send(
            "disk-test-critical",
            "💾 Test: Disk almost full",
            "Test critical alert (with sound). Click to open Storage settings.",
            true,
        );
    }

    fn visible(&self) -> Vec<MetricKind> {
        visible_kinds(&self.config, self.temp_available())
    }

    fn relayout(&mut self, mtm: MainThreadMarker) {
        self.config.save();
        let checked = checked_kinds(&self.config, self.temp_available());
        self.bar.set_layout(self.config.combined, self.visible(), checked, mtm);
        self.ticks = 0; // re-snapshot the new layout if enabled
        self.tick(mtm);
    }

    fn handle(&mut self, action: Action, mtm: MainThreadMarker) {
        match action {
            Action::ToggleCombined => {
                self.config.combined = !self.bar.is_combined();
                self.relayout(mtm);
            }
            Action::ToggleShow(kind) => {
                let s = &mut self.config.show;
                let flag = match kind {
                    MetricKind::Cpu => &mut s.cpu,
                    MetricKind::Ram => &mut s.ram,
                    MetricKind::Disk => &mut s.disk,
                    MetricKind::Temp => &mut s.temp,
                };
                *flag = !*flag;
                // Never hide everything (the menu also disables this case).
                if !(s.cpu || s.ram || s.disk || s.temp) {
                    s.cpu = true;
                }
                self.relayout(mtm);
            }
            Action::ToggleAlert(m) => {
                let r = watch::rule_config_mut(&mut self.config.alerts, m);
                r.enabled = !r.enabled;
                self.config.save();
            }
            Action::SendTestNotification => self.send_test_notifications(),
            Action::OpenNotificationSettings => notify::open_notification_settings(),
            Action::ToggleLaunchAtLogin => login::set_enabled(!login::is_enabled()),
            Action::EditThresholds => {} // handled outside the borrow (modal dialog)
        }
    }
}

/// Run the thresholds dialog without holding the app state borrowed, so the
/// timer keeps ticking while it is open.
fn edit_thresholds(mtm: MainThreadMarker) {
    let mut current = None;
    with_app(|app| current = Some(app.config.alerts.clone()));
    let Some(current) = current else { return };
    if let Some(new) = settings_ui::edit_thresholds(&current, mtm) {
        with_app(|app| {
            app.config.alerts = new;
            app.config.save();
            log::info!("thresholds saved: {:?}", app.config.alerts);
        });
    }
}

/// Metrics that can be shown on this Mac (temperature needs a sensor).
fn available_kinds(temp_available: bool) -> Vec<MetricKind> {
    MetricKind::ALL.into_iter().filter(|k| *k != MetricKind::Temp || temp_available).collect()
}

/// Metrics switched on in settings (and available on this Mac).
fn checked_kinds(config: &Config, temp_available: bool) -> Vec<MetricKind> {
    let s = &config.show;
    available_kinds(temp_available)
        .into_iter()
        .filter(|k| match k {
            MetricKind::Cpu => s.cpu,
            MetricKind::Ram => s.ram,
            MetricKind::Disk => s.disk,
            MetricKind::Temp => s.temp,
        })
        .collect()
}

/// Temperature is shown next to the CPU value ("10%(43°)") when both are on.
fn temp_attached(config: &Config, temp_available: bool) -> bool {
    temp_available && config.show.temp && config.show.cpu
}

/// Status items to show, in display order. Never empty (falls back to CPU).
/// Temperature gets its own item only when CPU is hidden.
fn visible_kinds(config: &Config, temp_available: bool) -> Vec<MetricKind> {
    let s = &config.show;
    let v: Vec<_> = available_kinds(temp_available)
        .into_iter()
        .filter(|k| match k {
            MetricKind::Cpu => s.cpu,
            MetricKind::Ram => s.ram,
            MetricKind::Disk => s.disk,
            MetricKind::Temp => s.temp && !s.cpu,
        })
        .collect();
    if v.is_empty() { vec![MetricKind::Cpu] } else { v }
}

/// Run `f` on the main run loop once the current event (e.g. a menu) is done.
fn defer(f: impl Fn() + 'static) {
    let block = RcBlock::new(move |_t: NonNull<NSTimer>| f());
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.0, false, &block) };
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mtm = MainThreadMarker::new().expect("must run on the main thread");

    let app = NSApplication::sharedApplication(mtm);
    // No Dock icon even when run outside the bundle (LSUIElement covers the bundle case).
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    if std::env::var_os("MACSTATE_SENSORS").is_some() {
        metrics::temp::log_all_sensors();
        return;
    }
    let config = Config::load();
    log::info!("config: {config:?}");

    let sampler = Sampler::new();
    let temp_ok = sampler.temp.available();
    let bar = MenuBar::new(
        config.combined,
        visible_kinds(&config, temp_ok),
        checked_kinds(&config, temp_ok),
        available_kinds(temp_ok),
        mtm,
    );
    let mut state = App {
        config,
        sampler,
        last: Sample::default(),
        cpu_info: CpuInfo::read(),
        procs: ProcTracker::new(),
        bar,
        alerts: AlertEngine::load(),
        notifier: Notifier::new(),
        ticks: 0,
        last_tick: Instant::now(),
        snapshot_dir: std::env::var_os("MACSTATE_SNAPSHOT").map(PathBuf::from),
    };
    state.tick(mtm); // primes the CPU baseline
    APP.with(|a| *a.borrow_mut() = Some(state));

    // When a menu opens, fill in its details right away.
    menubar::set_open_hook(|| with_app(|app| app.on_menu_open()));
    // Menu commands: run after the menu has closed (rebuilding items while
    // their menu is still tracking is unsafe).
    menubar::set_action_hook(|action| {
        defer(move || {
            let mtm = MainThreadMarker::new().expect("main thread");
            match action {
                Action::EditThresholds => edit_thresholds(mtm),
                _ => with_app(|app| app.handle(action, mtm)),
            }
        })
    });

    let block = RcBlock::new(move |_t: NonNull<NSTimer>| with_app(|app| app.tick(mtm)));
    let timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(TICK_SECS, true, &block) };
    // Allow the OS to coalesce wakeups — saves energy.
    timer.setTolerance(0.2);
    // Keep ticking while a menu is open (menus run the loop in a tracking mode).
    unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };

    log::info!("MacState started");
    app.run();
}
