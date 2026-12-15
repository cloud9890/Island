//! Module `src/commands.rs` — Core Tauri commands (bootstrap, settings, clipboard, launcher, notes, weather, rates, shell).

use crate::state::{AppState, LauncherItem, Settings};
use base64::Engine;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x08000000;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
pub async fn bootstrap(state: State<'_, AppState>) -> Result<Value, String> {
    state.log("IPC bootstrap() called");
    Ok(state.bootstrap_payload())
}

#[tauri::command]
pub async fn debug_log(state: State<'_, AppState>, msg: Option<String>) -> Result<bool, String> {
    if let Some(m) = msg {
        state.log(&format!("JS: {}", m));
    }
    Ok(true)
}

#[tauri::command]
pub async fn report_island_rect(
    app: AppHandle,
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    expanded: Option<bool>,
    tucked: Option<bool>,
    through: Option<bool>,
) -> Result<bool, String> {
    let rx = x.unwrap_or(305.0);
    let ry = y.unwrap_or(6.0);
    let rw = w.unwrap_or(150.0);
    let rh = h.unwrap_or(30.0);
    let exp = expanded.unwrap_or(false);
    let tck = tucked.unwrap_or(false);
    let thr = through.unwrap_or(false);
    *state.last_rect.lock() = (rx, ry, rw, rh, exp, tck, thr);
    if !exp {
        crate::win::release_island_focus(&app);
        crate::ai::hide_embedded_webai_on_main(&app);
    }
    crate::win::sync_cursor_hit_test(&app, &state);
    Ok(true)
}

#[tauri::command]
pub async fn report_page_scale(state: State<'_, AppState>, width: Option<f64>) -> Result<f64, String> {
    let w = width.unwrap_or(1920.0).max(1.0);
    let scale = w / 1920.0;
    *state.page_scale.lock() = scale;
    Ok(scale)
}

#[tauri::command]
pub async fn take_focus(app: AppHandle) -> Result<bool, String> {
    crate::win::take_island_focus_async(&app).await;
    Ok(true)
}

#[tauri::command]
pub async fn release_focus(app: AppHandle) -> Result<bool, String> {
    crate::win::release_island_focus(&app);
    Ok(true)
}

#[tauri::command]
pub async fn set_island_hidden(
    app: AppHandle,
    state: State<'_, AppState>,
    hidden: Option<bool>,
) -> Result<bool, String> {
    let h = hidden.unwrap_or(false);
    state.island_hidden.store(h, Ordering::SeqCst);
    let app_c = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_c.get_webview_window("island") {
            if h {
                crate::win::release_island_focus(&app_c);
                crate::ai::hide_embedded_webai_on_main(&app_c);
                let _ = win.hide();
                if let Ok(hwnd) = win.hwnd() {
                    unsafe {
                        let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
                        if windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() {
                            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                                hwnd,
                                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                            );
                        }
                    }
                }
                crate::win::schedule_island_style_sync(&app_c);
            } else {
                let _ = win.show();
                crate::win::schedule_island_style_sync(&app_c);
                let app_post = app_c.clone();
                let _ = app_c.run_on_main_thread(move || {
                    crate::win::schedule_island_style_sync(&app_post);
                });
            }
        }
    });
    Ok(h)
}

#[tauri::command]
pub async fn island_tall(state: State<'_, AppState>, on: Option<bool>) -> Result<bool, String> {
    let v = on.unwrap_or(false);
    state.island_tall.store(v, Ordering::SeqCst);
    Ok(v)
}

#[tauri::command]
pub async fn notch_pill(_height: Option<i32>) -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub async fn through_toggle(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let next = {
        let mut s = state.settings.lock();
        s.through = !s.through;
        let _ = state.save_settings(&s);
        state.sync_hot_settings(&s);
        s.clone()
    };
    crate::win::apply_island_rect(&app, next.through);
    let _ = app.emit("settings:changed", json!(&next));
    Ok(json!(next))
}

#[tauri::command]
pub async fn theme_flip(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let next = {
        let mut s = state.settings.lock();
        s.theme = if s.theme == "light" { "dark".into() } else { "light".into() };
        let _ = state.save_settings(&s);
        s.clone()
    };
    let _ = app.emit("settings:changed", json!(&next));
    Ok(json!(next))
}

#[tauri::command]
pub async fn fullscreen_hide_toggle(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let next = {
        let mut s = state.settings.lock();
        s.hide_in_fullscreen = !s.hide_in_fullscreen;
        let _ = state.save_settings(&s);
        s.clone()
    };
    let _ = app.emit("settings:changed", json!(&next));
    Ok(json!(next))
}

#[tauri::command]
pub async fn auto_hide_toggle(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let next = {
        let mut s = state.settings.lock();
        s.auto_hide = !s.auto_hide;
        let _ = state.save_settings(&s);
        s.clone()
    };
    let _ = app.emit("settings:changed", json!(&next));
    Ok(json!(next))
}

#[tauri::command]
pub async fn toggle(app: AppHandle) -> Result<bool, String> {
    let _ = app.emit("island:toggle", json!({ "tab": Value::Null }));
    Ok(true)
}

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!(state.settings.lock().clone()))
}

#[tauri::command]
pub async fn settings_set(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Option<Value>,
) -> Result<Value, String> {
    let prev = state.settings.lock().clone();
    let mut current = serde_json::to_value(&prev).map_err(|e| e.to_string())?;
    if let (Some(dst), Some(Value::Object(patch))) = (current.as_object_mut(), settings) {
        for (k, v) in patch {
            dst.insert(k, v);
        }
        Settings::normalize_json_map(dst);
    }
    let mut updated: Settings = serde_json::from_value(current).map_err(|e| e.to_string())?;
    if updated.upload_key != prev.upload_key && updated.upload_key != crate::secrets::MASK {
        state.kv_set("upload_api_key", updated.upload_key.trim())?;
        if !updated.upload_key.trim().is_empty() {
            updated.upload_key = crate::secrets::MASK.to_owned();
        } else {
            updated.upload_key.clear();
        }
    }
    let weather_changed = updated.weather_lat != prev.weather_lat
        || updated.weather_lon != prev.weather_lon
        || updated.weather_city != prev.weather_city
        || updated.weather_units != prev.weather_units
        || (updated.module_weather && !prev.module_weather);
    let autostart_changed = updated.autostart != prev.autostart;
    let capture_changed = updated.capture_visible != prev.capture_visible;
    let pos_changed = updated.offset_x != prev.offset_x
        || updated.monitor != prev.monitor
        || (updated.scale - prev.scale).abs() > 0.01;
    let rect_changed = updated.through != prev.through
        || updated.opacity_through != prev.opacity_through;
    let snow_changed = updated.snow_screen != prev.snow_screen
        || updated.snow != prev.snow
        || updated.snow_from != prev.snow_from
        || updated.snow_to != prev.snow_to
        || updated.snow_amount != prev.snow_amount
        || updated.monitor != prev.monitor;
    let hotkeys_changed = updated.free_keys_in_fullscreen != prev.free_keys_in_fullscreen
        || updated.hotkey_toggle != prev.hotkey_toggle
        || updated.hotkey_area != prev.hotkey_area
        || updated.hotkey_screen != prev.hotkey_screen
        || updated.hotkey_ocr != prev.hotkey_ocr
        || updated.hotkey_clipboard != prev.hotkey_clipboard
        || updated.hotkey_plain_paste != prev.hotkey_plain_paste
        || updated.hotkey_mic != prev.hotkey_mic
        || updated.hotkey_color != prev.hotkey_color
        || updated.hotkey_qr != prev.hotkey_qr
        || updated.hotkey_palette != prev.hotkey_palette
        || updated.hotkey_record != prev.hotkey_record
        || updated.hotkey_chat != prev.hotkey_chat
        || updated.hotkey_dictate != prev.hotkey_dictate
        || updated.hotkey_through != prev.hotkey_through
        || updated.hotkey_vpn != prev.hotkey_vpn
        || updated.hotkey_media_pill != prev.hotkey_media_pill
        || updated.hotkey_theme != prev.hotkey_theme
        || updated.hotkey_web_ai != prev.hotkey_web_ai
        || updated.hotkey_fullscreen != prev.hotkey_fullscreen
        || updated.hotkey_voice_command != prev.hotkey_voice_command
        || updated.hotkey_auto_hide != prev.hotkey_auto_hide;

    if autostart_changed {
        AppState::set_autostart_registry(updated.autostart);
    }
    if capture_changed {
        crate::win::apply_capture_affinity(&app, updated.capture_visible);
    }
    state.save_settings(&updated)?;
    state.sync_hot_settings(&updated);
    *state.settings.lock() = updated.clone();
    if weather_changed {
        *state.weather_cache.lock() = None;
    }
    if pos_changed {
        crate::win::position_island_window(&app, updated.offset_x);
    }
    if rect_changed || pos_changed {
        crate::win::apply_island_rect(&app, updated.through);
    }
    if snow_changed {
        crate::win::sync_snow_window(&app, &updated);
    }
    let problems = if hotkeys_changed {
        if crate::hotkeys::is_recording() {
            let _ = crate::hotkeys::sync_hotkeys(&app);
            Vec::new()
        } else {
            crate::hotkeys::sync_hotkeys(&app)
        }
    } else {
        crate::hotkeys::current_problems()
    };
    let _ = app.emit("settings:changed", json!(&updated));
    if weather_changed && updated.module_weather {
        spawn_weather_refresh(app.clone());
    }
    Ok(json!(problems))
}

#[tauri::command]
pub async fn settings_target(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!(state.settings_target.lock().take()))
}

#[tauri::command]
pub async fn open_settings(
    app: AppHandle,
    _state: State<'_, AppState>,
    section: Option<String>,
) -> Result<bool, String> {
    crate::win::show_settings_window(&app, section);
    Ok(true)
}

#[tauri::command]
pub async fn monitors_list() -> Result<Value, String> {
    Ok(json!(crate::win::list_monitors()))
}

#[tauri::command]
pub async fn hotkey_recording(app: AppHandle, on: Option<bool>) -> Result<bool, String> {
    let v = on.unwrap_or(false);
    crate::hotkeys::set_recording(&app, v);
    Ok(v)
}

#[tauri::command]
pub async fn hotkeys_check(app: AppHandle) -> Result<Value, String> {
    Ok(json!(crate::hotkeys::sync_hotkeys(&app)))
}

#[tauri::command]
pub async fn notifications_access() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub async fn notifications_request() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub async fn runs_as_admin() -> Result<Value, String> {
    if AppState::is_elevated() {
        let p = std::env::current_exe()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok(json!(p))
    } else {
        Ok(Value::Null)
    }
}

#[tauri::command]
pub async fn quit(app: AppHandle) -> Result<(), String> {
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub async fn restart_island(app: AppHandle) -> Result<(), String> {
    app.restart();
}

pub(crate) fn shell_open(target: &str) -> Result<(), String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("empty target".into());
    }
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    struct ComStaGuard(bool);
    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let exec = || {
        let file: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe {
            ShellExecuteW(
                None,
                None,
                PCWSTR(file.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if (h.0 as isize) <= 32 {
            Err(format!("ShellExecuteW failed ({})", h.0 as isize))
        } else {
            Ok(())
        }
    };

    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if hr == RPC_E_CHANGED_MODE {
        return std::thread::scope(|s| {
            s.spawn(|| {
                let hr2 = unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                };
                let _guard = ComStaGuard(hr2.is_ok());
                exec()
            })
            .join()
            .unwrap_or_else(|_| Err("shell_open thread panicked".into()))
        });
    }
    let _guard = ComStaGuard(hr.is_ok());
    exec()
}

#[tauri::command]
pub async fn open_path(
    path: Option<String>,
    reveal: Option<bool>,
    elevated: Option<bool>,
) -> Result<bool, String> {
    let raw = path.ok_or("missing path")?;
    if reveal.unwrap_or(false) {
        let _ = Command::new("explorer.exe")
            .args([format!("/select,{}", raw)])
            .spawn();
    } else if elevated.unwrap_or(false) {
        let escaped = raw.replace('\'', "''");
        let _ = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("Start-Process -FilePath '{}' -Verb RunAs", escaped),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    } else {
        let raw_c = raw.clone();
        let _ = tokio::task::spawn_blocking(move || shell_open(&raw_c)).await;
    }
    Ok(true)
}

#[tauri::command]
pub async fn run_shell(shell: Option<String>, command: Option<String>) -> Result<bool, String> {
    let cmd_str = command.unwrap_or_default();
    if cmd_str.trim().is_empty() {
        return Ok(false);
    }
    match shell.as_deref() {
        Some("powershell") | Some("pwsh") => {
            let _ = Command::new("powershell.exe")
                .args(["-NoLogo", "-NoExit", "-Command", &cmd_str])
                .spawn();
        }
        _ => {
            let _ = Command::new("cmd.exe")
                .args(["/k", &cmd_str])
                .spawn();
        }
    }
    Ok(true)
}

#[tauri::command]
pub async fn open_task_manager() -> Result<bool, String> {
    let _ = Command::new("taskmgr.exe").spawn();
    Ok(true)
}

#[tauri::command]
pub async fn open_programs() -> Result<Value, String> {
    Ok(json!(crate::watchdog::list_running_process_names()))
}

#[tauri::command]
pub async fn installed_browsers() -> Result<Value, String> {
    Ok(json!(crate::watchdog::installed_browsers()))
}

#[tauri::command]
pub async fn palette_apps() -> Result<Value, String> {
    Ok(json!(crate::watchdog::scan_start_menu_apps(80)))
}

#[tauri::command]
pub async fn palette_recent() -> Result<Value, String> {
    let items = tokio::task::spawn_blocking(|| {
        let mut out = Vec::new();
        let Some(ad) = std::env::var_os("APPDATA") else {
            return out;
        };
        let recent_dir = std::path::PathBuf::from(ad).join(r"Microsoft\Windows\Recent");
        let Ok(rd) = std::fs::read_dir(&recent_dir) else {
            return out;
        };
        let mut entries: Vec<(std::time::SystemTime, String, String)> = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if p.extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
            {
                let name = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let modified = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                entries.push((modified, name, p.to_string_lossy().to_string()));
            }
        }
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, name, path) in entries.into_iter().take(24) {
            out.push(json!({
                "name": name,
                "path": path,
                "kind": "recent"
            }));
        }
        out
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!(items))
}

#[tauri::command]
pub async fn palette_icon(path: Option<String>) -> Result<Value, String> {
    let Some(p) = path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return Ok(Value::Null);
    };
    let icon = tokio::task::spawn_blocking(move || crate::linkicon::extract_shell_icon_data_url(&p))
        .await
        .map_err(|e| e.to_string())?;
    Ok(icon.map(|u| json!(u)).unwrap_or(Value::Null))
}

#[tauri::command]
pub async fn clip_list(state: State<'_, AppState>, query: Option<String>) -> Result<Value, String> {
    Ok(json!(state.list_clips(query.as_deref())))
}

#[tauri::command]
pub async fn clip_current_text() -> Result<String, String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    Ok(cb.get_text().unwrap_or_default())
}

#[tauri::command]
pub async fn clip_set_text(state: State<'_, AppState>, text: Option<String>) -> Result<bool, String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let val = text.unwrap_or_default();
    cb.set_text(val.clone()).map_err(|e| e.to_string())?;
    state
        .clip_suppress_seq
        .store(crate::win::clipboard_seq().into(), Ordering::SeqCst);
    Ok(true)
}

#[tauri::command]
pub async fn clip_set_png(state: State<'_, AppState>, data_url: Option<String>) -> Result<bool, String> {
    let raw = data_url.unwrap_or_default();
    let b64 = raw.split_once(',').map(|(_, b)| b).unwrap_or(&raw);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: Cow::Borrowed(img.as_raw()),
    })
    .map_err(|e| e.to_string())?;
    state
        .clip_suppress_seq
        .store(crate::win::clipboard_seq().into(), Ordering::SeqCst);
    Ok(true)
}

#[tauri::command]
pub async fn clip_paste(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<i64>,
    paste: Option<bool>,
) -> Result<bool, String> {
    let target_id = id.ok_or("missing id")?;
    let item = state
        .list_clips(None)
        .into_iter()
        .find(|c| c.id == target_id);
    if let Some(c) = item {
        let copied = if let Some(txt) = c.text {
            let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
            cb.set_text(txt).is_ok()
        } else if let Some(img_path) = c.path.or(c.image_path) {
            if let Ok(img) = image::open(&img_path).map(|im| im.to_rgba8()) {
                let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
                cb.set_image(arboard::ImageData {
                    width: img.width() as usize,
                    height: img.height() as usize,
                    bytes: Cow::Borrowed(img.as_raw()),
                })
                .is_ok()
            } else {
                false
            }
        } else {
            false
        };
        if copied {
            state
                .clip_suppress_seq
                .store(crate::win::clipboard_seq().into(), Ordering::SeqCst);
            if paste.unwrap_or(false) {
                crate::win::release_island_focus(&app);
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
                    KEYEVENTF_KEYUP, VK_CONTROL, VK_V,
                };
                std::thread::sleep(std::time::Duration::from_millis(90));
                unsafe {
                    let inputs = [
                        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_CONTROL, wScan: 0, dwFlags: KEYBD_EVENT_FLAGS(0), time: 0, dwExtraInfo: 0 } } },
                        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_V, wScan: 0, dwFlags: KEYBD_EVENT_FLAGS(0), time: 0, dwExtraInfo: 0 } } },
                        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_V, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: 0 } } },
                        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_CONTROL, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: 0 } } },
                    ];
                    let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                }
            }
            return Ok(true);
        }
    }
    Ok(false)
}

#[tauri::command]
pub async fn clip_pin(
    state: State<'_, AppState>,
    id: Option<i64>,
    pinned: Option<bool>,
) -> Result<bool, String> {
    let db = state.db.lock();
    db.execute(
        "UPDATE clipboard SET pinned = ?1 WHERE id = ?2",
        rusqlite::params![if pinned.unwrap_or(true) { 1 } else { 0 }, id.unwrap_or(0)],
    )
    .map(|_| true)
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clip_delete(state: State<'_, AppState>, id: Option<i64>) -> Result<bool, String> {
    let db = state.db.lock();
    db.execute("DELETE FROM clipboard WHERE id = ?1", rusqlite::params![id.unwrap_or(0)])
        .map(|_| true)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clip_clear(state: State<'_, AppState>) -> Result<bool, String> {
    let db = state.db.lock();
    db.execute("DELETE FROM clipboard WHERE pinned = 0", [])
        .map(|_| true)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn launcher_list(state: State<'_, AppState>) -> Result<Value, String> {
    let items = state.launcher_items();
    let needs_backfill = items
        .iter()
        .any(|it| it.icon.is_none() && it.kind == "app" && !it.path.starts_with("http"));
    if needs_backfill {
        let updated = tokio::task::spawn_blocking(move || {
            let mut list = items;
            for it in &mut list {
                if it.icon.is_none() && it.kind == "app" && !it.path.starts_with("http") {
                    it.icon = crate::linkicon::extract_shell_icon_data_url(&it.path);
                }
            }
            list
        })
        .await
        .map_err(|e| e.to_string())?;
        let _ = state.save_launcher(&updated);
        return Ok(json!(updated));
    }
    Ok(json!(items))
}

#[tauri::command]
pub async fn launcher_add(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    let raw_paths = paths.unwrap_or_default();
    let new_entries = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for raw in raw_paths {
            let p = Path::new(&raw);
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&raw)
                .to_string();
            let icon = crate::linkicon::extract_shell_icon_data_url(&raw);
            out.push(LauncherItem {
                id: AppState::gen_token(),
                kind: "app".into(),
                path: raw,
                name,
                icon,
                group_id: None,
            });
        }
        out
    })
    .await
    .map_err(|e| e.to_string())?;

    let mut items = state.launcher_items();
    for entry in new_entries {
        if !items.iter().any(|x| x.path.eq_ignore_ascii_case(&entry.path)) {
            items.push(entry);
        }
    }
    state.save_launcher(&items)?;
    let _ = app.emit("launcher:changed", json!(&items));
    Ok(json!(items))
}

async fn resolve_link_icon_arg(url: &str, existing: Option<String>, icon_arg: Option<Value>) -> Option<String> {
    match icon_arg {
        None | Some(Value::Null) => existing,
        Some(Value::String(s)) => {
            if s.trim().is_empty() { None } else { Some(s) }
        }
        Some(Value::Object(obj)) => {
            match obj.get("kind").and_then(|v| v.as_str()).unwrap_or("") {
                "plain" => None,
                "keep" => existing,
                "picture" => obj
                    .get("data")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                "auto" => crate::linkicon::fetch_favicon_data_url(url).await.ok().flatten(),
                _ => existing,
            }
        }
        _ => existing,
    }
}

#[tauri::command]
pub async fn launcher_add_link(
    app: AppHandle,
    state: State<'_, AppState>,
    link: Option<String>,
    name: Option<String>,
    icon: Option<Value>,
) -> Result<Value, String> {
    let url = link.unwrap_or_default().trim().to_string();
    let resolved_icon = resolve_link_icon_arg(&url, None, icon).await;
    let display_name = name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| url.clone());
    let mut items = state.launcher_items();
    items.push(LauncherItem {
        id: AppState::gen_token(),
        kind: "link".into(),
        path: url,
        name: display_name,
        icon: resolved_icon,
        group_id: None,
    });
    state.save_launcher(&items)?;
    let _ = app.emit("launcher:changed", json!(&items));
    Ok(json!(items))
}

#[tauri::command]
pub async fn launcher_edit_link(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
    link: Option<String>,
    name: Option<String>,
    icon: Option<Value>,
) -> Result<Value, String> {
    let target = id.unwrap_or_default();
    let existing = state
        .launcher_items()
        .into_iter()
        .find(|x| x.id == target);
    let url_for_icon = link
        .clone()
        .or_else(|| existing.as_ref().map(|x| x.path.clone()))
        .unwrap_or_default();
    let resolved_icon = resolve_link_icon_arg(
        &url_for_icon,
        existing.and_then(|x| x.icon),
        icon,
    )
    .await;

    let mut items = state.launcher_items();
    if let Some(it) = items.iter_mut().find(|x| x.id == target) {
        if let Some(l) = link {
            it.path = l.trim().to_string();
        }
        if let Some(n) = name.filter(|s| !s.trim().is_empty()) {
            it.name = n.trim().to_string();
        }
        it.icon = resolved_icon;
    }
    state.save_launcher(&items)?;
    let _ = app.emit("launcher:changed", json!(&items));
    Ok(json!(items))
}

#[tauri::command]
pub async fn launcher_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<Value, String> {
    let target = id.unwrap_or_default();
    let mut items = state.launcher_items();
    items.retain(|x| x.id != target);
    state.save_launcher(&items)?;
    if !target.is_empty() {
        if let Some(raw_lh) = state.kv_get("launcher_hotkeys") {
            if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&raw_lh) {
                if map.remove(&target).is_some() {
                    if let Ok(updated_lh) = serde_json::to_string(&Value::Object(map)) {
                        let _ = state.kv_set("launcher_hotkeys", &updated_lh);
                    }
                }
            }
        }
    }
    let _ = crate::hotkeys::sync_hotkeys(&app);
    let _ = app.emit("launcher:changed", json!(&items));
    Ok(json!(items))
}

#[tauri::command]
pub async fn launcher_launch(state: State<'_, AppState>, id: Option<String>) -> Result<bool, String> {
    let target = id.unwrap_or_default();
    if let Some(it) = state.launcher_items().into_iter().find(|x| x.id == target) {
        let p = it.path;
        let _ = tokio::task::spawn_blocking(move || shell_open(&p)).await;
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub async fn launcher_pick_icon() -> Result<Value, String> {
    let script = "Add-Type -AssemblyName System.Windows.Forms; $d=New-Object System.Windows.Forms.OpenFileDialog; $d.Filter='Images (*.png;*.ico;*.jpg;*.jpeg;*.webp;*.svg)|*.png;*.ico;*.jpg;*.jpeg;*.webp;*.svg'; if($d.ShowDialog() -eq 'OK'){ $d.FileName }";
    let out = tokio::task::spawn_blocking(move || {
        Command::new("powershell")
            .args(["-NoProfile", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if p.is_empty() {
        return Ok(Value::Null);
    }
    let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
    let ext = Path::new(&p)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_lowercase();
    let mime = match ext.as_str() {
        "ico" => "image/x-icon",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "image/png",
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(json!(format!("data:{};base64,{}", mime, b64)))
}

#[tauri::command]
pub async fn launcher_groups_get(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!(state.kv_get("launcher_groups").unwrap_or_else(|| "[]".into())))
}

#[tauri::command]
pub async fn launcher_groups_set(state: State<'_, AppState>, json: Option<String>) -> Result<bool, String> {
    if let Some(j) = json {
        state.kv_set("launcher_groups", &j)?;
    }
    Ok(true)
}

#[tauri::command]
pub async fn launcher_hotkeys_get(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!(state.kv_get("launcher_hotkeys").unwrap_or_else(|| "{}".into())))
}

#[tauri::command]
pub async fn launcher_hotkeys_set(
    app: AppHandle,
    state: State<'_, AppState>,
    json: Option<String>,
) -> Result<Value, String> {
    if let Some(j) = json {
        state.kv_set("launcher_hotkeys", &j)?;
    }
    let problems = if crate::hotkeys::is_recording() {
        let _ = crate::hotkeys::sync_hotkeys(&app);
        Vec::new()
    } else {
        crate::hotkeys::sync_hotkeys(&app)
    };
    Ok(json!(problems))
}

#[tauri::command]
pub async fn note_get(state: State<'_, AppState>) -> Result<String, String> {
    Ok(state.kv_get("note_text").unwrap_or_default())
}

#[tauri::command]
pub async fn note_set(state: State<'_, AppState>, text: Option<String>) -> Result<bool, String> {
    state.kv_set("note_text", &text.unwrap_or_default())?;
    Ok(true)
}

#[tauri::command]
pub async fn note_folders_get(state: State<'_, AppState>) -> Result<String, String> {
    Ok(state
        .kv_get("note_folders")
        .unwrap_or_else(|| r#"{"current":"","folders":[]}"#.into()))
}

#[tauri::command]
pub async fn note_folders_set(state: State<'_, AppState>, json: Option<String>) -> Result<bool, String> {
    if let Some(j) = json {
        state.kv_set("note_folders", &j)?;
    }
    Ok(true)
}

#[tauri::command]
pub async fn reminders_get(state: State<'_, AppState>) -> Result<String, String> {
    Ok(state.kv_get("reminders").unwrap_or_else(|| "[]".into()))
}

#[tauri::command]
pub async fn reminders_set(state: State<'_, AppState>, json: Option<String>) -> Result<bool, String> {
    if let Some(j) = json {
        state.kv_set("reminders", &j)?;
    }
    Ok(true)
}

#[tauri::command]
pub async fn timer_get(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!(state.kv_get("timer")))
}

#[tauri::command]
pub async fn timer_set(state: State<'_, AppState>, json: Option<String>) -> Result<bool, String> {
    if let Some(j) = json {
        state.kv_set("timer", &j)?;
    }
    Ok(true)
}

#[tauri::command]
pub async fn chime(state: State<'_, AppState>) -> Result<bool, String> {
    let sound = state.settings.lock().alert_sound.clone();
    chime_try(Some(sound)).await
}

#[tauri::command]
pub async fn chime_try(sound: Option<String>) -> Result<bool, String> {
    let s = sound.unwrap_or_default();
    if s == "none" || s.is_empty() {
        return Ok(false);
    }
    if let Some(path) = s.strip_prefix("file:") {
        let escaped = path.replace('\'', "''");
        let _ = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("(New-Object Media.SoundPlayer '{}').PlaySync()", escaped),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    } else {
        let _ = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "[System.Media.SystemSounds]::Exclamation.Play()",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    Ok(true)
}

#[tauri::command]
pub async fn pick_sound() -> Result<Value, String> {
    let script = "Add-Type -AssemblyName System.Windows.Forms; $d=New-Object System.Windows.Forms.OpenFileDialog; $d.Filter='WAV files (*.wav)|*.wav'; if($d.ShowDialog() -eq 'OK'){ $d.FileName }";
    let out = tokio::task::spawn_blocking(move || {
        Command::new("powershell")
            .args(["-NoProfile", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(if p.is_empty() { Value::Null } else { json!(p) })
}

#[tauri::command]
pub async fn weather_search(query: Option<String>) -> Result<Value, String> {
    let q = query.unwrap_or_default().trim().to_string();
    if q.is_empty() {
        return Ok(json!([]));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(concat!("Island/", env!("CARGO_PKG_VERSION"), " (https://islandapp.pro)"))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query(&[("name", q.as_str()), ("count", "8"), ("language", "en"), ("format", "json")])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Geocoding HTTP {}", resp.status()));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let arr = body
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let places: Vec<Value> = arr
        .into_iter()
        .filter_map(|p| {
            let lat = p.get("latitude")?.as_f64()?;
            let lon = p.get("longitude")?.as_f64()?;
            let name = p.get("name")?.as_str()?.to_string();
            let admin = p.get("admin1").and_then(|v| v.as_str()).unwrap_or("");
            let country = p.get("country").and_then(|v| v.as_str()).unwrap_or("");
            let region = match (admin.is_empty(), country.is_empty()) {
                (false, false) => format!("{}, {}", admin, country),
                (false, true) => admin.to_string(),
                (true, false) => country.to_string(),
                (true, true) => String::new(),
            };
            Some(json!({ "name": name, "region": region, "lat": lat, "lon": lon }))
        })
        .collect();
    Ok(json!(places))
}

pub fn normalize_cbr_rates(raw: &Value) -> Value {
    let date = raw
        .get("Date")
        .and_then(|v| v.as_str())
        .map(|s| s.split('T').next().unwrap_or(s).to_string())
        .unwrap_or_default();
    let mut rub = serde_json::Map::new();
    rub.insert("RUB".into(), json!(1.0));
    if let Some(valute) = raw.get("Valute").and_then(|v| v.as_object()) {
        for (code, entry) in valute {
            let val = entry.get("Value").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let nom = entry.get("Nominal").and_then(|v| v.as_f64()).unwrap_or(1.0);
            if val > 0.0 && nom > 0.0 {
                rub.insert(code.to_uppercase(), json!(val / nom));
            }
        }
    }
    json!({
        "date": date,
        "rub": Value::Object(rub)
    })
}

pub fn build_open_meteo_payload(city: Option<&str>, lat: f64, lon: f64, units: &str, raw: &Value) -> Value {
    let is_imp = units.eq_ignore_ascii_case("imperial") || units.eq_ignore_ascii_case("f");
    let units_label = if is_imp { "imperial" } else { "metric" };
    let utc_offset = raw
        .get("utc_offset_seconds")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let cur = raw.get("current").cloned().unwrap_or(Value::Null);
    let now_s = (AppState::now_ms() / 1000).max(0) as u64;
    let cur_time = cur.get("time").and_then(|v| v.as_u64()).unwrap_or(now_s);

    let now_obj = json!({
        "time": cur_time,
        "temp": cur.get("temperature_2m").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "feels": cur.get("apparent_temperature").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "code": cur.get("weather_code").and_then(|v| v.as_i64()).unwrap_or(0),
        "isDay": cur.get("is_day").and_then(|v| v.as_i64()).unwrap_or(1) != 0,
        "precip": cur.get("precipitation").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "wind": cur.get("wind_speed_10m").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "windDir": cur.get("wind_direction_10m").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "gust": cur.get("wind_gusts_10m").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "pressure": cur.get("pressure_msl").and_then(|v| v.as_f64()).unwrap_or(1013.0),
        "humidity": cur.get("relative_humidity_2m").and_then(|v| v.as_f64()).unwrap_or(0.0)
    });

    let mut hours = Vec::new();
    if let Some(h) = raw.get("hourly") {
        let times = h.get("time").and_then(|v| v.as_array());
        let temps = h.get("temperature_2m").and_then(|v| v.as_array());
        let codes = h.get("weather_code").and_then(|v| v.as_array());
        let days_flag = h.get("is_day").and_then(|v| v.as_array());
        let precs = h.get("precipitation").and_then(|v| v.as_array());
        if let (Some(ts), Some(tm), Some(cd)) = (times, temps, codes) {
            for i in 0..ts.len() {
                let t = ts[i].as_u64().unwrap_or(0);
                if t + 3599 < cur_time {
                    continue;
                }
                hours.push(json!({
                    "time": t,
                    "temp": tm.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "code": cd.get(i).and_then(|v| v.as_i64()).unwrap_or(0),
                    "isDay": days_flag.and_then(|a| a.get(i)).and_then(|v| v.as_i64()).unwrap_or(1) != 0,
                    "precip": precs.and_then(|a| a.get(i)).and_then(|v| v.as_f64()).unwrap_or(0.0)
                }));
                if hours.len() >= 24 {
                    break;
                }
            }
        }
    }

    let mut days = Vec::new();
    if let Some(d) = raw.get("daily") {
        let times = d.get("time").and_then(|v| v.as_array());
        let codes = d.get("weather_code").and_then(|v| v.as_array());
        let mins = d.get("temperature_2m_min").and_then(|v| v.as_array());
        let maxs = d.get("temperature_2m_max").and_then(|v| v.as_array());
        let precs = d.get("precipitation_sum").and_then(|v| v.as_array());
        let sunrises = d.get("sunrise").and_then(|v| v.as_array());
        let sunsets = d.get("sunset").and_then(|v| v.as_array());
        if let (Some(ts), Some(cd), Some(mn), Some(mx)) = (times, codes, mins, maxs) {
            for i in 0..ts.len().min(7) {
                days.push(json!({
                    "time": ts[i].as_u64().unwrap_or(0),
                    "code": cd.get(i).and_then(|v| v.as_i64()).unwrap_or(0),
                    "min": mn.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "max": mx.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "precip": precs.and_then(|a| a.get(i)).and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "sunrise": sunrises.and_then(|a| a.get(i)).and_then(|v| v.as_u64()).unwrap_or(0),
                    "sunset": sunsets.and_then(|a| a.get(i)).and_then(|v| v.as_u64()).unwrap_or(0)
                }));
            }
        }
    }

    json!({
        "city": city,
        "lat": lat,
        "lon": lon,
        "fetchedAt": AppState::now_ms(),
        "utcOffset": utc_offset,
        "units": units_label,
        "now": now_obj,
        "hours": hours,
        "days": days
    })
}

fn parse_f64_or_str(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| {
        x.as_f64()
            .or_else(|| x.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    })
}

pub async fn geolocate_ip(client: &reqwest::Client) -> Option<(String, f64, f64)> {
    if let Ok(resp) = client.get("https://get.geojs.io/v1/ip/geo.json").send().await {
        if let Ok(j) = resp.json::<Value>().await {
            if let (Some(city), Some(lat), Some(lon)) = (
                j.get("city").and_then(|v| v.as_str()).filter(|s| !s.is_empty()),
                parse_f64_or_str(j.get("latitude")),
                parse_f64_or_str(j.get("longitude")),
            ) {
                return Some((city.to_string(), lat, lon));
            }
        }
    }
    if let Ok(resp) = client.get("https://ipinfo.io/json").send().await {
        if let Ok(j) = resp.json::<Value>().await {
            if let (Some(city), Some(loc)) = (
                j.get("city").and_then(|v| v.as_str()).filter(|s| !s.is_empty()),
                j.get("loc").and_then(|v| v.as_str()),
            ) {
                if let Some((la, lo)) = loc.split_once(',') {
                    if let (Ok(lat), Ok(lon)) = (la.trim().parse::<f64>(), lo.trim().parse::<f64>()) {
                        return Some((city.to_string(), lat, lon));
                    }
                }
            }
        }
    }
    None
}

pub async fn weather_refresh_for_app(app: &AppHandle) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let (mut city, mut lat_opt, mut lon_opt, units, module_on) = {
        let s = state.settings.lock();
        (
            s.weather_city.clone(),
            s.weather_lat,
            s.weather_lon,
            s.weather_units.clone(),
            s.module_weather,
        )
    };
    if !module_on {
        return Ok(Value::Null);
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(concat!("Island/", env!("CARGO_PKG_VERSION"), " (https://islandapp.pro)"))
        .build()
        .map_err(|e| e.to_string())?;

    if lat_opt.is_none() || lon_opt.is_none() {
        if let Some((geo_city, geo_lat, geo_lon)) = geolocate_ip(&client).await {
            city = geo_city.clone();
            lat_opt = Some(geo_lat);
            lon_opt = Some(geo_lon);
            let updated_settings = {
                let mut s = state.settings.lock();
                s.weather_city = geo_city.clone();
                s.weather_lat = Some(geo_lat);
                s.weather_lon = Some(geo_lon);
                if s.weather_places.is_empty() {
                    s.weather_places.push(json!({
                        "name": geo_city,
                        "lat": geo_lat,
                        "lon": geo_lon
                    }));
                }
                let _ = state.save_settings(&s);
                s.clone()
            };
            let _ = app.emit("settings:changed", json!(&updated_settings));
        }
    }

    let (Some(lat), Some(lon)) = (lat_opt, lon_opt) else {
        return Ok(Value::Null);
    };
    let is_imp = units.eq_ignore_ascii_case("imperial") || units.eq_ignore_ascii_case("f");
    let mut url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,pressure_msl&hourly=temperature_2m,precipitation,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,sunrise,sunset&timezone=auto&timeformat=unixtime&forecast_days=7",
        lat, lon
    );
    if is_imp {
        url.push_str("&temperature_unit=fahrenheit&wind_speed_unit=mph");
    } else {
        url.push_str("&wind_speed_unit=ms");
    }
    let resp = match client.get(url).send().await {
        Ok(r) => r,
        Err(e) => {
            let msg = e.to_string();
            let _ = app.emit("weather:error", msg.clone());
            return Err(msg);
        }
    };
    let raw: Value = match resp.json().await {
        Ok(j) => j,
        Err(e) => {
            let msg = e.to_string();
            let _ = app.emit("weather:error", msg.clone());
            return Err(msg);
        }
    };
    if raw.get("error").and_then(|v| v.as_bool()) == Some(true) {
        let msg = raw
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("Weather service returned an error")
            .to_string();
        let _ = app.emit("weather:error", msg.clone());
        return Err(msg);
    }
    let city_opt = (!city.is_empty()).then_some(city.as_str());
    let payload = build_open_meteo_payload(city_opt, lat, lon, &units, &raw);
    *state.weather_cache.lock() = Some(payload.clone());
    let _ = app.emit("weather:update", payload.clone());
    Ok(payload)
}

pub fn spawn_weather_refresh(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let _ = weather_refresh_for_app(&app).await;
    });
}

#[tauri::command]
pub async fn weather_refresh(app: AppHandle, _state: State<'_, AppState>) -> Result<Value, String> {
    weather_refresh_for_app(&app).await
}

#[tauri::command]
pub async fn weather_get(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    if let Some(c) = state.weather_cache.lock().clone() {
        return Ok(c);
    }
    weather_refresh(app, state).await
}

#[tauri::command]
pub async fn rates() -> Result<Value, String> {
    let resp = reqwest::get("https://www.cbr-xml-daily.ru/daily_json.js")
        .await
        .map_err(|e| e.to_string())?;
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(normalize_cbr_rates(&data))
}

#[tauri::command]
pub async fn news_get() -> Result<Value, String> {
    let releases: Value = serde_json::from_str(include_str!("../../releases.json"))
        .map_err(|err| err.to_string())?;
    let version = env!("CARGO_PKG_VERSION");
    Ok(json!({ "version": version, "from": version, "releases": releases }))
}

#[tauri::command]
pub async fn news_told() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub async fn whatsnew_clip(
    _version: Option<String>,
    _name: Option<String>,
    _lang: Option<String>,
) -> Result<bool, String> {
    Ok(true)
}
