//! "Edit Thresholds…" dialog: an NSAlert with a grid of number fields.

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSGridCellPlacement,
    NSGridView, NSTextAlignment, NSTextField, NSView,
};
use objc2_foundation::{NSArray, NSString};

use crate::config::{AlertConfig, RuleConfig};

const FIELD_WIDTH: f64 = 60.0;

struct RuleFields {
    warn: Retained<NSTextField>,
    warn_secs: Retained<NSTextField>,
    crit: Retained<NSTextField>,
    crit_secs: Retained<NSTextField>,
}

fn label(s: &str, mtm: MainThreadMarker) -> Retained<NSView> {
    Retained::into_super(Retained::into_super(NSTextField::labelWithString(&NSString::from_str(s), mtm)))
}

fn field(v: f64, enabled: bool, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let text = if enabled { fmt_num(v) } else { "—".to_string() };
    let f = NSTextField::textFieldWithString(&NSString::from_str(&text), mtm);
    f.setAlignment(NSTextAlignment::Right);
    f.setEnabled(enabled);
    f.widthAnchor().constraintEqualToConstant(FIELD_WIDTH).setActive(true);
    f
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v}") }
}

fn view(f: &Retained<NSTextField>) -> Retained<NSView> {
    Retained::into_super(Retained::into_super(f.clone()))
}

fn parse(f: &NSTextField) -> Option<f64> {
    f.stringValue().to_string().trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Show the dialog. Returns the edited config, or `None` if cancelled.
/// On invalid input it says so and shows the dialog again.
pub fn edit_thresholds(current: &AlertConfig, mtm: MainThreadMarker) -> Option<AlertConfig> {
    let mut cfg = current.clone();
    loop {
        match run_once(&cfg, mtm) {
            Ok(Some(new)) => return Some(new),
            Ok(None) => return None,
            Err((partial, msg)) => {
                cfg = partial;
                show_error(&msg, mtm);
            }
        }
    }
}

type DialogResult = Result<Option<AlertConfig>, (AlertConfig, String)>;

fn run_once(cfg: &AlertConfig, mtm: MainThreadMarker) -> DialogResult {
    let rows_spec: [(&str, &RuleConfig, bool); 4] = [
        ("CPU (%)", &cfg.cpu, true),
        ("Memory (%)", &cfg.ram, true),
        ("Disk used (%)", &cfg.disk, false), // disk: no duration
        ("Temperature (°C)", &cfg.temp, true),
    ];
    let mut rows: Vec<Retained<NSArray<NSView>>> = vec![NSArray::from_retained_slice(&[
        label("", mtm),
        label("Warning above", mtm),
        label("for (sec)", mtm),
        label("Critical above", mtm),
        label("for (sec)", mtm),
    ])];
    let mut fields = Vec::new();
    for (name, r, durations) in rows_spec {
        let f = RuleFields {
            warn: field(r.warn, true, mtm),
            warn_secs: field(r.warn_secs, durations, mtm),
            crit: field(r.crit, true, mtm),
            crit_secs: field(r.crit_secs, durations, mtm),
        };
        rows.push(NSArray::from_retained_slice(&[
            label(name, mtm),
            view(&f.warn),
            view(&f.warn_secs),
            view(&f.crit),
            view(&f.crit_secs),
        ]));
        fields.push(f);
    }
    let cooldown = field(cfg.cooldown_mins, true, mtm);
    let disk_free = field(cfg.disk_crit_free_gb, true, mtm);
    rows.push(NSArray::from_retained_slice(&[
        label("Repeat after (min)", mtm),
        view(&cooldown),
        label("", mtm),
        label("Disk critical below (GB free)", mtm),
        view(&disk_free),
    ]));

    let grid = NSGridView::gridViewWithViews(&NSArray::from_retained_slice(&rows), mtm);
    grid.setRowSpacing(8.0);
    grid.setColumnSpacing(10.0);
    grid.columnAtIndex(0).setXPlacement(NSGridCellPlacement::Trailing);
    grid.setFrameSize(grid.fittingSize());

    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Notification Thresholds"));
    alert.setInformativeText(&NSString::from_str(
        "An alert fires when a value stays above its threshold for the given time. \
         It repeats only after the value drops 10% below the threshold, \
         and not sooner than the repeat time (disk: once a day).",
    ));
    alert.setAccessoryView(Some(&grid));
    alert.addButtonWithTitle(&NSString::from_str("Save"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));

    // Accessory apps must activate to bring the dialog to the front.
    NSApplication::sharedApplication(mtm).activate();
    if alert.runModal() != NSAlertFirstButtonReturn {
        return Ok(None);
    }

    // Read back. Disabled (duration) fields keep their old values.
    let mut new = cfg.clone();
    let mut errors = Vec::new();
    let names = ["CPU", "Memory", "Disk", "Temperature"];
    let targets: [&mut RuleConfig; 4] = [&mut new.cpu, &mut new.ram, &mut new.disk, &mut new.temp];
    for ((r, f), name) in targets.into_iter().zip(&fields).zip(names) {
        let warn = parse(&f.warn);
        let crit = parse(&f.crit);
        match (warn, crit) {
            (Some(w), Some(c)) if w > 0.0 && w < c && c <= 200.0 => {
                r.warn = w;
                r.crit = c;
            }
            _ => errors.push(format!("{name}: warning must be a number below critical.")),
        }
        if f.warn_secs.isEnabled() {
            match (parse(&f.warn_secs), parse(&f.crit_secs)) {
                (Some(a), Some(b)) if (0.0..=86_400.0).contains(&a) && (0.0..=86_400.0).contains(&b) => {
                    r.warn_secs = a;
                    r.crit_secs = b;
                }
                _ => errors.push(format!("{name}: durations must be 0–86400 seconds.")),
            }
        }
    }
    match parse(&cooldown) {
        Some(v) if (0.0..=1440.0).contains(&v) => new.cooldown_mins = v,
        _ => errors.push("Repeat time must be 0–1440 minutes.".into()),
    }
    match parse(&disk_free) {
        Some(v) if v >= 0.0 => new.disk_crit_free_gb = v,
        _ => errors.push("Disk free space must be a positive number.".into()),
    }
    if errors.is_empty() {
        Ok(Some(new))
    } else {
        Err((new, errors.join("\n")))
    }
}

fn show_error(msg: &str, mtm: MainThreadMarker) {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str("Some values are not valid"));
    alert.setInformativeText(&NSString::from_str(msg));
    alert.runModal();
}
