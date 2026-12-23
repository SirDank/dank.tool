#[cfg(windows)]
use tauri_winrt_notification::{Duration, Toast};

#[cfg(windows)]
use crate::config::is_portable;

#[cfg(windows)]
const INSTALLED_AUMID: &str = "Dankware.DankTool";

/// Best-effort Windows toast notification. Portable mode uses PowerShell's AUMID
/// so we never write HKCU registry entries.
#[cfg(windows)]
pub fn send_toast(title: &str, body: &str) {
    let app_id = if is_portable() {
        Toast::POWERSHELL_APP_ID
    } else {
        INSTALLED_AUMID
    };
    let _ = Toast::new(app_id)
        .title(title)
        .text1(body)
        .duration(Duration::Short)
        .show();
}

#[cfg(not(windows))]
pub fn send_toast(_title: &str, _body: &str) {}
