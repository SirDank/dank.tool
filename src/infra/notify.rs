use tauri_winrt_notification::{Duration, Toast};

use crate::config::is_portable;

const INSTALLED_AUMID: &str = "Dankware.DankTool";

/// Best-effort Windows toast notification. Portable mode uses PowerShell's AUMID
/// so we never write HKCU registry entries.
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
