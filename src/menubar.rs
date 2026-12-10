//! Status bar items: SF Symbol template icon + monospaced-digit number,
//! each with its own menu that starts with a few short detail lines.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSCellImagePosition, NSColor, NSFont, NSFontAttributeName, NSFontWeightRegular,
    NSForegroundColorAttributeName, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{
    ns_string, NSAttributedString, NSDictionary, NSObject, NSObjectProtocol, NSString,
};

/// Max detail lines per menu (unused ones are hidden).
const MAX_DETAIL_LINES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Cpu,
    Ram,
    Disk,
}

impl MetricKind {
    fn symbol(self) -> &'static str {
        match self {
            MetricKind::Cpu => "cpu",
            MetricKind::Ram => "memorychip",
            MetricKind::Disk => "internaldrive",
        }
    }
    fn description(self) -> &'static str {
        match self {
            MetricKind::Cpu => "CPU usage",
            MetricKind::Ram => "Memory usage",
            MetricKind::Disk => "Disk usage",
        }
    }
    fn header(self) -> &'static str {
        match self {
            MetricKind::Cpu => "CPU",
            MetricKind::Ram => "Memory",
            MetricKind::Disk => "Disk (Macintosh HD)",
        }
    }
    fn autosave_name(self) -> &'static str {
        match self {
            MetricKind::Cpu => "macstate.cpu",
            MetricKind::Ram => "macstate.ram",
            MetricKind::Disk => "macstate.disk",
        }
    }
    fn format(self, v: f64) -> String {
        match self {
            MetricKind::Cpu | MetricKind::Ram | MetricKind::Disk => format!("{:.0}%", v),
        }
    }
}

// ---- menu delegate: tracks whether the menu is open --------------------------

pub struct MenuWatchIvars {
    open: Cell<bool>,
    /// Set when the menu opens; the app refreshes details on the next chance.
    needs_refresh: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MacStateMenuWatch"]
    #[ivars = MenuWatchIvars]
    pub struct MenuWatch;

    unsafe impl NSObjectProtocol for MenuWatch {}

    unsafe impl NSMenuDelegate for MenuWatch {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.ivars().open.set(true);
            self.ivars().needs_refresh.set(true);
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

thread_local! {
    /// Called when any menu opens, so details are fresh before it is drawn.
    static OPEN_HOOK: Cell<Option<fn()>> = const { Cell::new(None) };
}

/// Register a function to run when any status menu opens.
pub fn set_open_hook(f: fn()) {
    OPEN_HOOK.with(|h| h.set(Some(f)));
}

impl MenuWatch {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuWatchIvars {
            open: Cell::new(false),
            needs_refresh: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }
}

// ---- status item -----------------------------------------------------------

pub struct StatusItemView {
    pub kind: MetricKind,
    item: Retained<NSStatusItem>,
    #[allow(dead_code)] // keeps the menu alive alongside its delegate
    menu: Retained<NSMenu>,
    watch: Retained<MenuWatch>,
    detail_items: Vec<Retained<NSMenuItem>>,
    font: Retained<NSFont>,
    last_text: String,
    last_alert: bool,
}

impl StatusItemView {
    pub fn new(kind: MetricKind, mtm: MainThreadMarker) -> Self {
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        item.setAutosaveName(Some(&NSString::from_str(kind.autosave_name())));

        if let Some(button) = item.button(mtm) {
            let desc = NSString::from_str(kind.description());
            if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(kind.symbol()),
                Some(&desc),
            ) {
                img.setTemplate(true); // follows light/dark menu bar automatically
                button.setImage(Some(&img));
            }
            button.setImagePosition(NSCellImagePosition::ImageLeft);
            button.setToolTip(Some(&desc));
        }

        let font = NSFont::monospacedDigitSystemFontOfSize_weight(
            NSFont::systemFontSize(),
            unsafe { NSFontWeightRegular },
        );

        // Menu: header, detail lines, separator, Quit.
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(kind.header()), mtm));
        let detail_items: Vec<_> = (0..MAX_DETAIL_LINES)
            .map(|_| {
                let it = NSMenuItem::new(mtm);
                it.setEnabled(false); // info only, not clickable
                it.setHidden(true);
                menu.addItem(&it);
                it
            })
            .collect();
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&quit_item(mtm));

        let watch = MenuWatch::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*watch)));
        item.setMenu(Some(&menu));

        let mut view = Self {
            kind,
            item,
            menu,
            watch,
            detail_items,
            font,
            last_text: String::new(),
            last_alert: false,
        };
        view.set_text("--".into(), false, mtm);
        view
    }

    /// True while this item's menu is open (details should then update live).
    pub fn menu_is_open(&self) -> bool {
        self.watch.ivars().open.get()
    }

    /// True once after the menu opened; clears the flag.
    pub fn take_needs_refresh(&self) -> bool {
        self.watch.ivars().needs_refresh.replace(false)
    }

    pub fn set_details(&self, lines: &[String]) {
        for (i, it) in self.detail_items.iter().enumerate() {
            match lines.get(i) {
                Some(l) => {
                    it.setTitle(&NSString::from_str(l));
                    it.setHidden(false);
                }
                None => it.setHidden(true),
            }
        }
    }

    /// Update the number. `alert` turns it red.
    pub fn update(&mut self, value: Option<f64>, alert: bool, mtm: MainThreadMarker) {
        let text = value.map(|v| self.kind.format(v)).unwrap_or_else(|| "--".into());
        self.set_text(text, alert, mtm);
    }

    fn set_text(&mut self, text: String, alert: bool, mtm: MainThreadMarker) {
        // Skip redundant redraws: keeps our own CPU use minimal.
        if text == self.last_text && alert == self.last_alert && !self.last_text.is_empty() {
            return;
        }
        let Some(button) = self.item.button(mtm) else { return };
        // Leading space separates the icon from the number.
        let s = NSString::from_str(&format!(" {text}"));
        let font: Retained<AnyObject> = Retained::into_super(Retained::into_super(self.font.clone()));
        let attrs: Retained<NSDictionary<NSString, AnyObject>> = if alert {
            let red: Retained<AnyObject> =
                Retained::into_super(Retained::into_super(NSColor::systemRedColor()));
            NSDictionary::from_retained_objects(
                &[unsafe { NSFontAttributeName }, unsafe { NSForegroundColorAttributeName }],
                &[font, red],
            )
        } else {
            // No color attribute: the system picks the right menu bar color.
            NSDictionary::from_retained_objects(&[unsafe { NSFontAttributeName }], &[font])
        };
        let title = unsafe {
            NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &s, Some(&attrs))
        };
        button.setAttributedTitle(&title);
        self.last_text = text;
        self.last_alert = alert;
    }
}

fn quit_item(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let quit = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            ns_string!("Quit MacState"),
            Some(sel!(terminate:)),
            ns_string!("q"),
        )
    };
    quit
}
