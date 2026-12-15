//! Module `src/privacy.rs` — Camera & microphone active-usage monitor via Windows ConsentStore.

use serde_json::{json, Value};
use winreg::enums::*;
use winreg::RegKey;

fn scan_consent_capability(cap: &str) -> Vec<String> {
    let mut active = Vec::new();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let base = format!(
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{}",
        cap
    );
    let Ok(root) = hkcu.open_subkey(&base) else {
        return active;
    };

    for name in root.enum_keys().flatten() {
        if name.eq_ignore_ascii_case("NonPackaged") {
            if let Ok(np) = root.open_subkey("NonPackaged") {
                for app_key in np.enum_keys().flatten() {
                    if let Ok(sub) = np.open_subkey(&app_key) {
                        let stop: u64 = sub.get_value("LastUsedTimeStop").unwrap_or(1);
                        let start: u64 = sub.get_value("LastUsedTimeStart").unwrap_or(0);
                        if start > 0 && stop == 0 {
                            let exe = app_key.replace('#', "\\");
                            let short = exe.rsplit('\\').next().unwrap_or(&exe).to_string();
                            active.push(short);
                        }
                    }
                }
            }
        } else if let Ok(sub) = root.open_subkey(&name) {
            let stop: u64 = sub.get_value("LastUsedTimeStop").unwrap_or(1);
            let start: u64 = sub.get_value("LastUsedTimeStart").unwrap_or(0);
            if start > 0 && stop == 0 {
                let short = name.split('_').next().unwrap_or(&name).to_string();
                active.push(short);
            }
        }
    }
    active
}

pub fn current_privacy_state() -> Value {
    json!({
        "mic": scan_consent_capability("microphone"),
        "cam": scan_consent_capability("webcam")
    })
}
