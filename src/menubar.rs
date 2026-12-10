//! Status bar items: SF Symbol template icon + monospaced-digit number.
//!
//! Two layouts:
//! - separate: one status item per metric (icon as the button image)
//! - combined: one status item; icons are inline text attachments
//!   (saves the padding macOS puts around each item — matters next to the notch)
//!
//! Each item's menu starts with short detail lines for its metrics.

use std::cell::Cell;
use std::path::Path;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{
    define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSAttributedStringAttachmentConveniences, NSEvent, NSEventModifierFlags, NSBitmapImageFileType, NSCellImagePosition,
    NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSFontAttributeName,
    NSFontWeightRegular, NSForegroundColorAttributeName, NSImage, NSImageSymbolConfiguration,
    NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem, NSTextAttachment,
    NSVariableStatusItemLength,
};
use crate::alerts::Metric;
use objc2_foundation::{
    ns_string, NSAttributedString, NSDictionary, NSMutableAttributedString, NSObject,
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};

/// Max detail lines per metric (unused ones are hidden).
const MAX_DETAIL_LINES: usize = 8;
/// Point size of the inline icons in combined mode.
const ICON_POINT_SIZE: f64 = 13.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Cpu,
    Ram,
    Disk,
    Temp,
}

impl MetricKind {
    pub const ALL: [MetricKind; 4] =
        [MetricKind::Cpu, MetricKind::Ram, MetricKind::Disk, MetricKind::Temp];

    fn index(self) -> isize {
        MetricKind::ALL.iter().position(|k| *k == self).unwrap() as isize
    }
    fn from_index(i: isize) -> Option<Self> {
        MetricKind::ALL.get(usize::try_from(i).ok()?).copied()
    }
    fn show_label(self) -> &'static str {
        match self {
            MetricKind::Cpu => "Show CPU",
            MetricKind::Ram => "Show Memory",
            MetricKind::Disk => "Show Disk",
            MetricKind::Temp => "Show Temperature",
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            MetricKind::Cpu => "cpu",
            MetricKind::Ram => "memorychip",
            MetricKind::Disk => "internaldrive",
            MetricKind::Temp => "thermometer.medium",
        }
    }
    fn description(self) -> &'static str {
        match self {
            MetricKind::Cpu => "CPU usage",
            MetricKind::Ram => "Memory usage",
            MetricKind::Disk => "Disk usage",
            MetricKind::Temp => "CPU temperature",
        }
    }
    fn header(self) -> &'static str {
        match self {
            MetricKind::Cpu => "CPU",
            MetricKind::Ram => "Memory",
            MetricKind::Disk => "Disk (Macintosh HD)",
            MetricKind::Temp => "CPU Temperature",
        }
    }
    fn autosave_name(self) -> &'static str {
        match self {
            MetricKind::Cpu => "macstate.cpu",
            MetricKind::Ram => "macstate.ram",
            MetricKind::Disk => "macstate.disk",
            MetricKind::Temp => "macstate.temp",
        }
    }
    fn format(self, v: f64) -> String {
        match self {
            MetricKind::Cpu | MetricKind::Ram | MetricKind::Disk => format!("{:.0}%", v),
            MetricKind::Temp => format!("{:.0}°", v),
        }
    }
}

/// One metric's current display value.
#[derive(Debug, Clone)]
pub struct Reading {
    pub kind: MetricKind,
    pub value: Option<f64>,
    /// Show the number in red.
    pub alert: bool,
    /// Extra value shown right after this one, e.g. CPU temperature
    /// "(43°)" after the CPU percentage; red on its own when `alert`.
    pub suffix: Option<Suffix>,
}

#[derive(Debug, Clone)]
pub struct Suffix {
    pub text: String,
    pub alert: bool,
}

impl Reading {
    /// `pad`: left-pad single digits with a figure space so the width stays
    /// stable (used in combined mode, where a width change shifts later metrics).
    fn text(&self, pad: bool) -> String {
        let t = self.value.map(|v| self.kind.format(v)).unwrap_or_else(|| "--".into());
        if pad && t.chars().filter(|c| c.is_ascii_digit()).count() == 1 {
            format!("\u{2007}{t}")
        } else {
            t
        }
    }
}

/// Menu commands handled by the app.
#[derive(Debug, Clone, Copy)]
pub enum Action {
    ToggleCombined,
    ToggleShow(MetricKind),
    ToggleAlert(Metric),
    EditThresholds,
    SendTestNotification,
    OpenNotificationSettings,
    ToggleLaunchAtLogin,
}

/// Menu state that can change without rebuilding the status items.
pub struct MenuModel {
    /// Metrics whose alerts are switched on.
    pub alert_on: Vec<Metric>,
    /// Metrics that have an alert toggle (temperature only if a sensor exists).
    pub alert_metrics: Vec<Metric>,
    /// Shown greyed at the top of the Notifications submenu when not `None`.
    pub permission_problem: Option<&'static str>,
    pub launch_at_login: bool,
}

fn alert_label(m: Metric) -> &'static str {
    match m {
        Metric::Cpu => "CPU Alerts",
        Metric::Ram => "Memory Alerts",
        Metric::Disk => "Disk Alerts",
        Metric::Temp => "Temperature Alerts",
    }
}

fn metric_index(m: Metric) -> isize {
    Metric::ALL.iter().position(|x| *x == m).unwrap() as isize
}

/// One line of detail text in a menu.
#[derive(Debug, Clone)]
pub struct DetailLine {
    pub text: String,
    /// Indented (e.g. the entries of a "Top apps" list).
    pub indent: bool,
}

impl DetailLine {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), indent: false }
    }
    pub fn indented(text: impl Into<String>) -> Self {
        Self { text: text.into(), indent: true }
    }
}

thread_local! {
    /// Called when any status menu opens, so details are fresh before it is drawn.
    static OPEN_HOOK: Cell<Option<fn()>> = const { Cell::new(None) };
    /// Called when a menu command is chosen.
    static ACTION_HOOK: Cell<Option<fn(Action)>> = const { Cell::new(None) };
}

pub fn set_open_hook(f: fn()) {
    OPEN_HOOK.with(|h| h.set(Some(f)));
}

pub fn set_action_hook(f: fn(Action)) {
    ACTION_HOOK.with(|h| h.set(Some(f)));
}

fn fire_action(a: Action) {
    if let Some(cb) = ACTION_HOOK.with(|h| h.get()) {
        cb(a);
    }
}

// ---- Objective-C helper classes ----------------------------------------------

pub struct MenuWatchIvars {
    open: Cell<bool>,
    needs_refresh: Cell<bool>,
    /// ⌥ was held when the menu opened: reveal hidden items.
    option_held: Cell<bool>,
}

define_class!(
    /// Menu delegate: tracks whether the menu is open.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MacStateMenuWatch"]
    #[ivars = MenuWatchIvars]
    struct MenuWatch;

    unsafe impl NSObjectProtocol for MenuWatch {}

    unsafe impl NSMenuDelegate for MenuWatch {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.ivars().open.set(true);
            self.ivars().needs_refresh.set(true);
            self.ivars()
                .option_held
                .set(NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option));
            if let Some(cb) = OPEN_HOOK.with(|h| h.get()) {
                cb();
            }
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.ivars().open.set(false);
        }
    }
);

impl MenuWatch {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuWatchIvars {
            open: Cell::new(false),
            needs_refresh: Cell::new(false),
            option_held: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// Target for menu item actions.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MacStateMenuHandler"]
    struct MenuHandler;

    impl MenuHandler {
        #[unsafe(method(toggleCombined:))]
        fn toggle_combined(&self, _sender: Option<&AnyObject>) {
            fire_action(Action::ToggleCombined);
        }

        #[unsafe(method(toggleAlert:))]
        fn toggle_alert(&self, sender: &NSMenuItem) {
            if let Some(m) = usize::try_from(sender.tag()).ok().and_then(|i| Metric::ALL.get(i)) {
                fire_action(Action::ToggleAlert(*m));
            }
        }

        #[unsafe(method(editThresholds:))]
        fn edit_thresholds(&self, _sender: Option<&AnyObject>) {
            fire_action(Action::EditThresholds);
        }

        #[unsafe(method(sendTestNotification:))]
        fn send_test(&self, _sender: Option<&AnyObject>) {
            fire_action(Action::SendTestNotification);
        }

        #[unsafe(method(openNotificationSettings:))]
        fn open_notification_settings(&self, _sender: Option<&AnyObject>) {
            fire_action(Action::OpenNotificationSettings);
        }

        #[unsafe(method(toggleLaunchAtLogin:))]
        fn toggle_launch_at_login(&self, _sender: Option<&AnyObject>) {
            fire_action(Action::ToggleLaunchAtLogin);
        }

        #[unsafe(method(toggleShow:))]
        fn toggle_show(&self, sender: &NSMenuItem) {
            if let Some(k) = MetricKind::from_index(sender.tag()) {
                fire_action(Action::ToggleShow(k));
            }
        }
    }
);

impl MenuHandler {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

// ---- one status item ------------------------------------------------------------

struct Entry {
    item: Retained<NSStatusItem>,
    #[allow(dead_code)] // keeps the menu alive alongside its delegate
    menu: Retained<NSMenu>,
    watch: Retained<MenuWatch>,
    kinds: Vec<MetricKind>,
    details: Vec<(MetricKind, Vec<Retained<NSMenuItem>>)>,
    alert_items: Vec<(Metric, Retained<NSMenuItem>)>,
    permission_item: Retained<NSMenuItem>,
    permission_settings_item: Retained<NSMenuItem>,
    test_item: Retained<NSMenuItem>,
    login_item: Retained<NSMenuItem>,
    /// Text last drawn; skips redundant redraws (keeps our CPU use low).
    last_key: String,
}

// ---- the whole menu bar presence ------------------------------------------------

pub struct MenuBar {
    entries: Vec<Entry>,
    handler: Retained<MenuHandler>,
    font: Retained<NSFont>,
    combined: bool,
    /// Metrics shown, in display order.
    visible: Vec<MetricKind>,
    /// Metrics switched on in settings (checkmarks of the Show toggles).
    checked: Vec<MetricKind>,
    /// Metrics that can be shown at all (temperature needs a sensor).
    available: Vec<MetricKind>,
}

impl MenuBar {
    pub fn new(
        combined: bool,
        visible: Vec<MetricKind>,
        checked: Vec<MetricKind>,
        available: Vec<MetricKind>,
        mtm: MainThreadMarker,
    ) -> Self {
        let font = NSFont::monospacedDigitSystemFontOfSize_weight(
            NSFont::systemFontSize(),
            unsafe { NSFontWeightRegular },
        );
        let mut bar =
            Self { entries: Vec::new(), handler: MenuHandler::new(mtm), font, combined, visible, checked, available };
        bar.build(mtm);
        bar
    }

    pub fn is_combined(&self) -> bool {
        self.combined
    }

    /// Switch layout: removes the current status items and creates new ones.
    pub fn set_layout(
        &mut self,
        combined: bool,
        visible: Vec<MetricKind>,
        checked: Vec<MetricKind>,
        mtm: MainThreadMarker,
    ) {
        let bar = NSStatusBar::systemStatusBar();
        for e in self.entries.drain(..) {
            bar.removeStatusItem(&e.item);
        }
        self.combined = combined;
        self.visible = visible;
        self.checked = checked;
        self.build(mtm);
    }

    fn build(&mut self, mtm: MainThreadMarker) {
        if self.combined {
            let e = self.make_entry(self.visible.clone(), "macstate.combined", mtm);
            self.entries.push(e);
        } else {
            // macOS places each new status item to the LEFT of the previous ones,
            // so create them right-to-left to get: CPU  RAM  Disk.
            for k in self.visible.iter().rev() {
                let e = self.make_entry(vec![*k], k.autosave_name(), mtm);
                self.entries.push(e);
            }
        }
    }

    fn make_entry(&self, kinds: Vec<MetricKind>, autosave: &str, mtm: MainThreadMarker) -> Entry {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        item.setAutosaveName(Some(&NSString::from_str(autosave)));

        if let Some(button) = item.button(mtm) {
            if let [k] = kinds[..] {
                let desc = NSString::from_str(k.description());
                if let Some(img) = symbol_image(k, None) {
                    button.setImage(Some(&img));
                }
                button.setImagePosition(NSCellImagePosition::ImageLeft);
                // Keep the number tight against the icon: saves menu bar space.
                button.setImageHugsTitle(true);
                button.setToolTip(Some(&desc));
            } else {
                button.setImage(None);
                button.setToolTip(Some(ns_string!("CPU, memory and disk usage")));
            }
        }

        // Menu: [header + detail lines] per metric, then the common items.
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let mut details = Vec::new();
        for (i, k) in kinds.iter().enumerate() {
            if i > 0 {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(k.header()), mtm));
            let lines: Vec<_> = (0..MAX_DETAIL_LINES)
                .map(|_| {
                    let it = NSMenuItem::new(mtm);
                    it.setEnabled(false); // info only, not clickable
                    it.setHidden(true);
                    menu.addItem(&it);
                    it
                })
                .collect();
            details.push((*k, lines));
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for k in self.available.clone() {
            let shown = self.checked.contains(&k);
            let it = menu_item(k.show_label(), Some(sel!(toggleShow:)), "", mtm);
            unsafe { it.setTarget(Some(&self.handler)) };
            it.setTag(k.index());
            it.setState(if shown { NSControlStateValueOn } else { NSControlStateValueOff });
            // Never allow hiding the last visible item: the app would become unreachable.
            it.setEnabled(!(shown && self.checked.len() == 1));
            menu.addItem(&it);
        }
        let combine = menu_item("Combine into One Item", Some(sel!(toggleCombined:)), "", mtm);
        unsafe { combine.setTarget(Some(&self.handler)) };
        combine.setState(if self.combined { NSControlStateValueOn } else { NSControlStateValueOff });
        menu.addItem(&combine);
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        // Notifications submenu.
        let sub = NSMenu::new(mtm);
        sub.setAutoenablesItems(false);
        let permission_item = NSMenuItem::new(mtm);
        permission_item.setEnabled(false);
        permission_item.setHidden(true);
        sub.addItem(&permission_item);
        let permission_settings_item =
            self.action_item("Open Notification Settings…", sel!(openNotificationSettings:), mtm);
        permission_settings_item.setHidden(true);
        sub.addItem(&permission_settings_item);
        let mut alert_items = Vec::new();
        for m in Metric::ALL {
            let it = self.action_item(alert_label(m), sel!(toggleAlert:), mtm);
            it.setTag(metric_index(m));
            sub.addItem(&it);
            alert_items.push((m, it));
        }
        sub.addItem(&NSMenuItem::separatorItem(mtm));
        sub.addItem(&self.action_item("Edit Thresholds…", sel!(editThresholds:), mtm));
        let notif = menu_item("Notifications", None, "", mtm);
        notif.setSubmenu(Some(&sub));
        menu.addItem(&notif);
        let login_item = self.action_item("Launch at Login", sel!(toggleLaunchAtLogin:), mtm);
        menu.addItem(&login_item);
        // Hidden test item: visible only when ⌥ is held while opening the menu.
        let test_item = self.action_item("Send Test Notification", sel!(sendTestNotification:), mtm);
        test_item.setHidden(true);
        menu.addItem(&test_item);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        // terminate: goes up the responder chain to NSApplication.
        menu.addItem(&menu_item("Quit MacState", Some(sel!(terminate:)), "q", mtm));

        let watch = MenuWatch::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*watch)));
        item.setMenu(Some(&menu));

        let mut e = Entry {
            item,
            menu,
            watch,
            kinds,
            details,
            alert_items,
            permission_item,
            permission_settings_item,
            test_item,
            login_item,
            last_key: String::new(),
        };
        let placeholder: Vec<_> =
            e.kinds.iter().map(|&kind| Reading { kind, value: None, alert: false, suffix: None }).collect();
        self.draw(&mut e, &placeholder, mtm);
        e
    }

    /// Update the numbers shown in the menu bar.
    pub fn update(&mut self, readings: &[Reading], mtm: MainThreadMarker) {
        let mut entries = std::mem::take(&mut self.entries);
        for e in &mut entries {
            let mine: Vec<Reading> =
                readings.iter().filter(|r| e.kinds.contains(&r.kind)).cloned().collect();
            self.draw(e, &mine, mtm);
        }
        self.entries = entries;
    }

    fn draw(&self, e: &mut Entry, readings: &[Reading], mtm: MainThreadMarker) {
        let pad = self.combined;
        let key: String = readings
            .iter()
            .map(|r| {
                let sfx = r.suffix.as_ref().map(|s| format!("{}{}", s.text, s.alert)).unwrap_or_default();
                format!("{}{}{sfx} ", r.text(pad), r.alert)
            })
            .collect();
        if key == e.last_key {
            return;
        }
        let Some(button) = e.item.button(mtm) else { return };
        let title = NSMutableAttributedString::new();
        for (i, r) in readings.iter().enumerate() {
            if self.combined {
                if i > 0 {
                    title.appendAttributedString(&self.styled("  ", false));
                }
                if let Some(icon) = self.inline_icon(r.kind) {
                    title.appendAttributedString(&icon);
                }
            }
            // Thin space (U+2009) between icon and number: narrower than a normal space.
            title.appendAttributedString(&self.styled(&format!("\u{2009}{}", r.text(pad)), r.alert));
            if let Some(s) = &r.suffix {
                title.appendAttributedString(&self.styled(&s.text, s.alert));
            }
        }
        button.setAttributedTitle(&title);
        e.last_key = key;
    }

    /// Text in the monospaced-digit font; red if `alert`. Without a color
    /// attribute the system picks the right menu bar color for light/dark.
    fn styled(&self, text: &str, alert: bool) -> Retained<NSAttributedString> {
        let font: Retained<AnyObject> = Retained::into_super(Retained::into_super(self.font.clone()));
        let attrs: Retained<NSDictionary<NSString, AnyObject>> = if alert {
            let red: Retained<AnyObject> =
                Retained::into_super(Retained::into_super(NSColor::systemRedColor()));
            NSDictionary::from_retained_objects(
                &[unsafe { NSFontAttributeName }, unsafe { NSForegroundColorAttributeName }],
                &[font, red],
            )
        } else {
            NSDictionary::from_retained_objects(&[unsafe { NSFontAttributeName }], &[font])
        };
        unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(text),
                Some(&attrs),
            )
        }
    }

    /// The metric's template symbol as an inline text attachment, vertically
    /// centred on the digits.
    fn inline_icon(&self, kind: MetricKind) -> Option<Retained<NSAttributedString>> {
        let img = symbol_image(kind, Some(ICON_POINT_SIZE))?;
        let size = img.size();
        let att = NSTextAttachment::new();
        att.setImage(Some(&img));
        let y = ((self.font.capHeight() - size.height) / 2.0).round();
        att.setBounds(NSRect::new(NSPoint::new(0.0, y), NSSize::new(size.width, size.height)));
        Some(NSAttributedString::attributedStringWithAttachment(&att))
    }

    fn action_item(&self, title: &str, action: objc2::runtime::Sel, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
        let it = menu_item(title, Some(action), "", mtm);
        unsafe { it.setTarget(Some(&self.handler)) };
        it
    }

    /// Update checkmarks and hidden items of menus that are about to open.
    pub fn sync(&self, model: &MenuModel) {
        for e in &self.entries {
            if !e.watch.ivars().needs_refresh.get() {
                continue;
            }
            for (m, it) in &e.alert_items {
                it.setHidden(!model.alert_metrics.contains(m));
                let on = model.alert_on.contains(m);
                it.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            }
            match model.permission_problem {
                Some(msg) => {
                    e.permission_item.setTitle(&NSString::from_str(msg));
                    e.permission_item.setHidden(false);
                    e.permission_settings_item.setHidden(false);
                }
                None => {
                    e.permission_item.setHidden(true);
                    e.permission_settings_item.setHidden(true);
                }
            }
            e.test_item.setHidden(!e.watch.ivars().option_held.get());
            e.login_item.setState(if model.launch_at_login {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
    }

    /// True if any status menu is open (details then update every tick).
    pub fn any_menu_open(&self) -> bool {
        self.entries.iter().any(|e| e.watch.ivars().open.get())
    }

    /// Rebuild detail lines for menus that are open (or, with `only_new`,
    /// just opened). `lines` produces the text for one metric.
    pub fn refresh_details(&self, only_new: bool, lines: impl Fn(MetricKind) -> Vec<DetailLine>) {
        for e in &self.entries {
            let just_opened = e.watch.ivars().needs_refresh.replace(false);
            if !(just_opened || (!only_new && e.watch.ivars().open.get())) {
                continue;
            }
            for (kind, items) in &e.details {
                let text = lines(*kind);
                for (i, it) in items.iter().enumerate() {
                    match text.get(i) {
                        Some(l) => {
                            it.setTitle(&NSString::from_str(&l.text));
                            it.setIndentationLevel(if l.indent { 1 } else { 0 });
                            it.setHidden(false);
                        }
                        None => it.setHidden(true),
                    }
                }
            }
        }
    }

    /// Debug aid: render each status button to a PNG in `dir`
    /// (works without screen-recording permission — it draws our own views).
    pub fn snapshot(&self, dir: &Path, mtm: MainThreadMarker) {
        let _ = std::fs::create_dir_all(dir);
        for (i, e) in self.entries.iter().enumerate() {
            let Some(button) = e.item.button(mtm) else { continue };
            let bounds = button.bounds();
            let Some(rep) = button.bitmapImageRepForCachingDisplayInRect(bounds) else { continue };
            button.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
            let props = NSDictionary::new();
            if let Some(data) =
                unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
            {
                let p = dir.join(format!("item{i}.png"));
                match std::fs::write(&p, data.to_vec()) {
                    Ok(()) => log::info!("snapshot {} ({}x{} pt)", p.display(), bounds.size.width, bounds.size.height),
                    Err(err) => log::warn!("snapshot failed: {err}"),
                }
            }
        }
    }
}

/// Template SF Symbol (follows light/dark), optionally at a given point size.
fn symbol_image(kind: MetricKind, point_size: Option<f64>) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(kind.symbol()),
        Some(&NSString::from_str(kind.description())),
    )?;
    let img = match point_size {
        Some(pt) => {
            let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(pt, unsafe {
                NSFontWeightRegular
            });
            img.imageWithSymbolConfiguration(&cfg)?
        }
        None => img,
    };
    img.setTemplate(true);
    Some(img)
}

fn menu_item(
    title: &str,
    action: Option<objc2::runtime::Sel>,
    key: &str,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    }
}
