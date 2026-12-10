//! macOS notifications via UNUserNotificationCenter.
//!
//! Only works when running from the signed .app bundle (the API needs a
//! bundle identifier); otherwise notifications are disabled with a log line
//! instead of crashing.
//!
//! The request identifier encodes what a click should open:
//! "disk-…" → Storage settings, anything else → Activity Monitor.

use std::sync::atomic::{AtomicU8, Ordering};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

const ACTIVITY_MONITOR: &str = "/System/Applications/Utilities/Activity Monitor.app";
const STORAGE_SETTINGS: &str = "x-apple.systempreferences:com.apple.settings.Storage";
const NOTIFICATION_SETTINGS: &str = "x-apple.systempreferences:com.apple.Notifications-Settings.extension";

/// Permission as last reported by the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Unknown,
    Denied,
    Allowed,
    /// Not running from an .app bundle: notifications can't work.
    Unavailable,
}

static PERMISSION: AtomicU8 = AtomicU8::new(0);

fn set_permission(p: Permission) {
    PERMISSION.store(p as u8, Ordering::Relaxed);
}

pub fn permission() -> Permission {
    match PERMISSION.load(Ordering::Relaxed) {
        1 => Permission::Denied,
        2 => Permission::Allowed,
        3 => Permission::Unavailable,
        _ => Permission::Unknown,
    }
}

/// What clicking the notification opens.
#[derive(Debug, Clone, Copy)]
pub enum OnClick {
    ActivityMonitor,
    StorageSettings,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MacStateNotificationDelegate"]
    struct NotifyDelegate;

    unsafe impl NSObjectProtocol for NotifyDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotifyDelegate {
        /// Show banners even though we're the "active" app.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &block2::DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier().to_string();
            log::info!("notification clicked: {id}");
            open(if id.starts_with("disk-") { OnClick::StorageSettings } else { OnClick::ActivityMonitor });
            handler.call(());
        }
    }
);

impl NotifyDelegate {
    fn new() -> Retained<Self> {
        unsafe { msg_send![Self::alloc(), init] }
    }
}

pub struct Notifier {
    center: Option<Retained<UNUserNotificationCenter>>,
    #[allow(dead_code)] // the center holds its delegate weakly
    delegate: Retained<NotifyDelegate>,
}

impl Notifier {
    /// Set up the delegate and ask for permission (the system only shows the
    /// prompt the first time).
    pub fn new() -> Self {
        let delegate = NotifyDelegate::new();
        let bundle = NSBundle::mainBundle();
        let in_app = bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app");
        if !in_app {
            log::warn!("not running from MacState.app: notifications disabled");
            set_permission(Permission::Unavailable);
            return Self { center: None, delegate };
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        let done = RcBlock::new(|granted: Bool, err: *mut NSError| {
            if let Some(err) = unsafe { err.as_ref() } {
                log::warn!("notification permission error: {err:?}");
            }
            log::info!("notification permission granted: {}", granted.as_bool());
            set_permission(if granted.as_bool() { Permission::Allowed } else { Permission::Denied });
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &done,
        );
        Self { center: Some(center), delegate }
    }

    /// Re-read the permission (user may have changed it in System Settings).
    pub fn refresh_permission(&self) {
        let Some(center) = &self.center else { return };
        let done = RcBlock::new(|settings: std::ptr::NonNull<UNNotificationSettings>| {
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            set_permission(match status {
                UNAuthorizationStatus::Denied => Permission::Denied,
                UNAuthorizationStatus::NotDetermined => Permission::Unknown,
                _ => Permission::Allowed,
            });
        });
        center.getNotificationSettingsWithCompletionHandler(&done);
    }

    /// Post a notification. `id` replaces any earlier one with the same id;
    /// ids starting with "disk-" open Storage settings when clicked.
    /// `sound` = critical alerts make a sound, warnings are silent.
    pub fn send(&self, id: &str, title: &str, body: &str, sound: bool) {
        let Some(center) = &self.center else {
            log::info!("(notification not sent, no bundle) {title} — {body}");
            return;
        };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        if sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(id),
            &content,
            None,
        );
        let title_owned = title.to_string();
        let done = RcBlock::new(move |err: *mut NSError| {
            match unsafe { err.as_ref() } {
                Some(err) => log::warn!("notification failed ({title_owned}): {err:?}"),
                None => log::info!("notification sent: {title_owned}"),
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }
}

pub fn open(target: OnClick) {
    let ws = NSWorkspace::sharedWorkspace();
    let url = match target {
        OnClick::ActivityMonitor => NSURL::fileURLWithPath(&NSString::from_str(ACTIVITY_MONITOR)),
        OnClick::StorageSettings => match NSURL::URLWithString(&NSString::from_str(STORAGE_SETTINGS)) {
            Some(u) => u,
            None => return,
        },
    };
    if !ws.openURL(&url) {
        log::warn!("could not open {target:?}");
    }
}

pub fn open_notification_settings() {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(NOTIFICATION_SETTINGS)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}
