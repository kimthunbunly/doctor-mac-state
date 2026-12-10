//! MacState — menu bar system monitor.

mod details;
mod menubar;
mod metrics;

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSTimer};

use details::CpuInfo;
use menubar::{MetricKind, StatusItemView};
use metrics::{Sample, Sampler};

const TICK_SECS: f64 = 2.0;

/// Red-number limit in percent (Step 6 makes these configurable).
const RED_PCT: f64 = 90.0;

struct App {
    sampler: Sampler,
    last: Sample,
    cpu_info: CpuInfo,
    cpu: StatusItemView,
    ram: StatusItemView,
    disk: StatusItemView,
}

thread_local! {
    /// The app state lives on the main thread; timer and menu callbacks reach it here.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn update(view: &mut StatusItemView, v: Option<f64>, mtm: MainThreadMarker) {
    view.update(v, v.is_some_and(|v| v > RED_PCT), mtm);
}

impl App {
    fn tick(&mut self, mtm: MainThreadMarker) {
        let s = self.sampler.sample();
        log::debug!("sample: {s:?}");
        self.last = s;
        update(&mut self.cpu, s.cpu_pct, mtm);
        update(&mut self.ram, s.ram.map(|r| r.pct), mtm);
        update(&mut self.disk, s.disk.map(|d| d.used_pct), mtm);
        self.refresh_details(false);
    }

    /// Detail lines are only rebuilt for a menu that is open (or just opened).
    fn refresh_details(&self, only_new: bool) {
        for v in [&self.cpu, &self.ram, &self.disk] {
            let just_opened = v.take_needs_refresh();
            if just_opened || (!only_new && v.menu_is_open()) {
                v.set_details(&details::lines(v.kind, &self.last, &self.cpu_info));
            }
        }
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mtm = MainThreadMarker::new().expect("must run on the main thread");

    let app = NSApplication::sharedApplication(mtm);
    // No Dock icon even when run outside the bundle (LSUIElement covers the bundle case).
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    // macOS places each new status item to the LEFT of the previous ones,
    // so create them right-to-left to get: CPU  RAM  Disk.
    let disk = StatusItemView::new(MetricKind::Disk, mtm);
    let ram = StatusItemView::new(MetricKind::Ram, mtm);
    let cpu = StatusItemView::new(MetricKind::Cpu, mtm);

    let mut state = App {
        sampler: Sampler::new(),
        last: Sample::default(),
        cpu_info: CpuInfo::read(),
        cpu,
        ram,
        disk,
    };
    state.tick(mtm); // primes the CPU baseline
    if log::log_enabled!(log::Level::Debug) {
        for k in [MetricKind::Cpu, MetricKind::Ram, MetricKind::Disk] {
            log::debug!("{k:?} details: {:?}", details::lines(k, &state.last, &state.cpu_info));
        }
    }
    APP.with(|a| *a.borrow_mut() = Some(state));

    // When a menu opens, fill in its details right away.
    menubar::set_open_hook(|| {
        APP.with(|a| {
            if let Ok(a) = a.try_borrow() {
                if let Some(app) = a.as_ref() {
                    app.refresh_details(true);
                }
            }
        })
    });

    let block = RcBlock::new(move |_t: NonNull<NSTimer>| {
        APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                app.tick(mtm);
            }
        })
    });
    let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(TICK_SECS, true, &block) };
    // Allow the OS to coalesce wakeups — saves energy.
    timer.setTolerance(0.2);
    // Keep ticking while a menu is open (menus run the loop in a tracking mode).
    unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };

    log::info!("MacState started");
    app.run();
}
