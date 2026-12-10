//! Launch at Login via SMAppService (macOS 13+). The system's status is the
//! source of truth: the user can also change it in System Settings.

use objc2_service_management::{SMAppService, SMAppServiceStatus};

pub fn is_enabled() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

/// Turn launch-at-login on or off. If macOS wants the user to approve it,
/// opens System Settings → Login Items.
pub fn set_enabled(on: bool) {
    let svc = unsafe { SMAppService::mainAppService() };
    let result = unsafe {
        if on { svc.registerAndReturnError() } else { svc.unregisterAndReturnError() }
    };
    if let Err(e) = result {
        log::warn!("launch at login ({on}) failed: {e:?}");
    }
    let status = unsafe { svc.status() };
    log::info!("launch at login status: {status:?}");
    if on && status == SMAppServiceStatus::RequiresApproval {
        unsafe { SMAppService::openSystemSettingsLoginItems() };
    }
}
