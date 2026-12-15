//! Module `src/license.rs` — Open-source unlocked state compatibility shims.

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

pub fn read_license_status() -> Value {
    json!({
        "pro": true,
        "trial": false,
        "trialDaysLeft": 0,
        "source": "open",
        "serial": Value::Null,
        "key": Value::Null
    })
}

#[tauri::command]
pub async fn license_status() -> Result<Value, String> {
    Ok(read_license_status())
}

#[tauri::command]
pub async fn license_activate(app: AppHandle, _key: Option<String>) -> Result<Value, String> {
    let st = read_license_status();
    let _ = app.emit("license:changed", st.clone());
    Ok(st)
}

#[tauri::command]
pub async fn license_remove(app: AppHandle) -> Result<Value, String> {
    let st = read_license_status();
    let _ = app.emit("license:changed", st.clone());
    Ok(st)
}

#[tauri::command]
pub async fn license_copy_key() -> Result<bool, String> {
    Ok(false)
}
