//! Signed updates for this build's explicitly configured distribution channel.
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

static INSTALLING: AtomicBool = AtomicBool::new(false);
struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALLING.store(false, Ordering::SeqCst);
    }
}

fn configured_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let endpoint = option_env!("ISLAND_UPDATE_ENDPOINT").filter(|v| !v.trim().is_empty());
    let key = option_env!("ISLAND_UPDATE_PUBLIC_KEY").filter(|v| !v.trim().is_empty());
    let (Some(endpoint), Some(key)) = (endpoint, key) else {
        return Err("Automatic updates are not configured for this working build. Use its locally built installer.".into());
    };
    let url = url::Url::parse(endpoint).map_err(|e| e.to_string())?;
    if url.scheme() != "https" {
        return Err("The update endpoint must use HTTPS".into());
    }
    app.updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?
        .pubkey(key)
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Value, String> {
    match configured_updater(&app)?
        .check()
        .await
        .map_err(|e| e.to_string())?
    {
        Some(update) => {
            let value = json!({ "version": update.version, "body": update.body, "date": update.date.map(|d| d.to_string()) });
            let _ = app.emit("update:available", &value);
            Ok(value)
        }
        None => {
            let _ = app.emit("update:none", env!("CARGO_PKG_VERSION"));
            Ok(Value::Null)
        }
    }
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<bool, String> {
    if INSTALLING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("An update is already in progress".into());
    }
    let _guard = InstallGuard;
    let update = configured_updater(&app)?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("No update is available")?;
    let mut downloaded = 0u64;
    update
        .download_and_install(
            |length, total| {
                downloaded += length as u64;
                let _ = app.emit(
                    "update:progress",
                    json!({ "downloaded": downloaded, "total": total }),
                );
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(true)
}
