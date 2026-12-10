//! MacState — menu bar system monitor.

mod config;
mod details;
mod menubar;
mod metrics;

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSTimer};

use config::Config;
use details::CpuInfo;
use menubar::{Action, MenuBar, MetricKind, Reading};
use metrics::{Sample, Sampler};

const TICK_SECS: f64 = 2.0;

/// Red-number limit in percent (Step 6 makes these configurable).
const RED_PCT: f64 = 90.0;

struct App {
    config: Config,
    sampler: Sampler,
    last: Sample,
    cpu_info: CpuInfo,
    bar: MenuBar,
    ticks: u64,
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
    Reading { kind, value, alert: value.is_some_and(|v| v > RED_PCT) }
}

impl App {
    fn tick(&mut self, mtm: MainThreadMarker) {
        let s = self.sampler.sample();
        log::debug!("sample: {s:?}");
        self.last = s;
        self.bar.update(
            &[
                reading(MetricKind::Cpu, s.cpu_pct),
                reading(MetricKind::Ram, s.ram.map(|r| r.pct)),
                reading(MetricKind::Disk, s.disk.map(|d| d.used_pct)),
            ],
            mtm,
        );
        self.refresh_details(false);

        self.ticks += 1;
        if self.ticks == 3 {
            if let Some(dir) = &self.snapshot_dir {
                self.bar.snapshot(dir, mtm);
            }
        }
    }

    fn refresh_details(&self, only_new: bool) {
        self.bar.refresh_details(only_new, |k| details::lines(k, &self.last, &self.cpu_info));
    }

    fn handle(&mut self, action: Action, mtm: MainThreadMarker) {
        match action {
            Action::ToggleCombined => {
                self.config.combined = !self.bar.is_combined();
                self.config.save();
                self.bar.set_combined(self.config.combined, mtm);
                self.ticks = 0; // re-snapshot the new layout if enabled
                self.tick(mtm);
            }
        }
    }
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

    let config = Config::load();
    log::info!("config: {config:?}");
    let bar = MenuBar::new(config.combined, mtm);

    let mut state = App {
        config,
        sampler: Sampler::new(),
        last: Sample::default(),
        cpu_info: CpuInfo::read(),
        bar,
        ticks: 0,
        snapshot_dir: std::env::var_os("MACSTATE_SNAPSHOT").map(PathBuf::from),
    };
    state.tick(mtm); // primes the CPU baseline
    APP.with(|a| *a.borrow_mut() = Some(state));

    // When a menu opens, fill in its details right away.
    menubar::set_open_hook(|| with_app(|app| app.refresh_details(true)));
    // Menu commands: run after the menu has closed (rebuilding items while
    // their menu is still tracking is unsafe).
    menubar::set_action_hook(|action| {
        defer(move || {
            let mtm = MainThreadMarker::new().expect("main thread");
            with_app(|app| app.handle(action, mtm));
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
