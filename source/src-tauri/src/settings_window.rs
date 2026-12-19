//! Settings is a normal taskbar window. Park only the panel's input while
//! Settings is on screen. Its visibility still belongs to the user.
use crate::{ai, aux_windows, hotkeys, state::AppState, win};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_MINIMIZE, SW_RESTORE,
};

// Created on first open, retained on close to preserve form state.
static SETTINGS: AtomicIsize = AtomicIsize::new(0);
static PARKED: AtomicBool = AtomicBool::new(false);
static SYNC_PENDING: AtomicBool = AtomicBool::new(false);

fn on_screen() -> bool {
    let hwnd = HWND(SETTINGS.load(Ordering::SeqCst) as *mut _);
    !hwnd.0.is_null() && unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
}

pub fn blocks_panel() -> bool {
    PARKED.load(Ordering::SeqCst) || on_screen()
}

// Main thread only. Do not use a focus event as a proxy for minimize:
// WebView2 children and file pickers can all take focus.
fn set_parked(app: &AppHandle, parked: bool) {
    let changed = PARKED.swap(parked, Ordering::SeqCst) != parked;
    if !changed {
        return;
    }
    let state = app.state::<AppState>();
    if parked {
        win::suspend_island_input(app);
        ai::hide_embedded_webai_on_main(app);
        state.log("Settings shown, folded Island passes clicks through");
    } else {
        hotkeys::set_recording(app, false);
        state.log("Settings minimized or closed, panel released");
    }
    let _ = app.emit_to("island", "island:parked", parked);
    win::sync_cursor_hit_test(app, &state);
    win::apply_island_style_now(app);
}

// The cursor worker also sees taskbar actions, Win+D, and native restores
// that don't produce a zero-size Tauri resize. Never apply an old snapshot.
pub fn observe(app: &AppHandle, state: &AppState) {
    let island = HWND(state.island_hwnd_raw.load(Ordering::SeqCst) as *mut _);
    let hidden_but_visible = state.island_hidden.load(Ordering::SeqCst)
        && !island.0.is_null()
        && unsafe { IsWindowVisible(island).as_bool() };
    if !hidden_but_visible && on_screen() == PARKED.load(Ordering::SeqCst) {
        return;
    }
    if !SYNC_PENDING.swap(true, Ordering::SeqCst) {
        let handle = app.clone();
        if app
            .run_on_main_thread(move || {
                SYNC_PENDING.store(false, Ordering::SeqCst);
                set_parked(&handle, on_screen());
                if hidden_but_visible {
                    win::sync_island_visibility(&handle);
                }
            })
            .is_err()
        {
            SYNC_PENDING.store(false, Ordering::SeqCst);
        }
    }
}

pub async fn open(app: &AppHandle, section: Option<String>) -> Result<(), String> {
    aux_windows::SETTINGS
        .run(app, true, move |handle, window| {
            let hwnd = window.hwnd().map_err(|e| e.to_string())?;
            SETTINGS.store(hwnd.0 as isize, Ordering::SeqCst);
            set_parked(handle, true);
            let result = (|| -> tauri::Result<()> {
                if !unsafe { IsWindowVisible(hwnd).as_bool() } {
                    // Taskbar minimize and restore belong to Windows.
                    aux_windows::set_page_activity(handle, "settings", true);
                    window.show()?;
                }
                unsafe {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                }
                window.set_focus()?;
                if let Some(section) = section {
                    handle.emit_to("settings", "settings:goto", section)?;
                }
                Ok(())
            })();
            set_parked(handle, on_screen());
            result.map_err(|err| format!("Settings open failed: {err}"))
        })
        .await
}

// Explicit panel requests (tray, shortcuts, Ask) may switch windows. A
// delayed WebView focus request or a hover must never minimize Settings.
pub async fn request_panel(app: &AppHandle) -> Result<(), String> {
    // Queue the request behind any pending Settings open. Wait for the
    // unpark event before sending the shortcut or captured question.
    aux_windows::SETTINGS
        .run(app, false, |handle, _| {
            let hwnd = HWND(SETTINGS.load(Ordering::SeqCst) as *mut _);
            if on_screen() && unsafe { IsWindowEnabled(hwnd).as_bool() } {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
            }
            let blocked = on_screen();
            set_parked(handle, blocked);
            if blocked {
                return Err("Close the active Settings dialog first.".into());
            }
            Ok(())
        })
        .await
}

pub fn toggle_panel(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = crate::commands::toggle(handle.clone()).await {
            handle.state::<AppState>().log(&error);
        }
    });
}

pub fn close(window: &tauri::Window) {
    let app = window.app_handle();
    if let Err(error) = window.hide() {
        app.state::<AppState>()
            .log(&format!("Settings hide failed: {error}"));
    } else {
        aux_windows::set_page_activity(app, "settings", false);
    }
    set_parked(app, on_screen());
}
