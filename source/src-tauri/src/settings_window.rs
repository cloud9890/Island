//! Native Settings owns a normal taskbar window. While it is on screen the
//! floating HWND is hidden, so even a reset of its extended styles cannot
//! turn transparent pixels into a desktop-sized mouse target.
use crate::{ai, hotkeys, state::AppState, win};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_MINIMIZE, SW_RESTORE,
};

// Close hides the parent only. Keeping the WebView attached preserves the
// selected page and edits across minimize / restore and avoids racing two
// independent parent and WebView visibility requests.
static SETTINGS: AtomicIsize = AtomicIsize::new(0);
static PARKED: AtomicBool = AtomicBool::new(false);
static SYNC_PENDING: AtomicBool = AtomicBool::new(false);

pub fn register(app: &AppHandle) -> tauri::Result<()> {
    let settings = app
        .get_webview_window("settings")
        .ok_or(tauri::Error::WindowNotFound)?;
    SETTINGS.store(settings.hwnd()?.0 as isize, Ordering::SeqCst);
    Ok(())
}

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
    if changed && parked {
        win::suspend_island_input(app);
    }
    win::sync_island_visibility(app);
    if changed {
        if parked {
            ai::hide_embedded_webai_on_main(app);
        } else {
            hotkeys::set_recording(app, false);
        }
        let state = app.state::<AppState>();
        state.log(if parked {
            "Settings shown, panel suspended"
        } else {
            "Settings minimized or closed, panel released"
        });
    }
}

// The cursor worker also sees taskbar actions, Win+D, and native restores
// that don't produce a zero-size Tauri resize. Never apply an old snapshot.
pub fn observe(app: &AppHandle, state: &AppState) {
    let visible = on_screen();
    let island = HWND(state.island_hwnd_raw.load(Ordering::SeqCst) as *mut _);
    let should_hide = visible || state.island_hidden.load(Ordering::SeqCst);
    let panel_leaked =
        should_hide && !island.0.is_null() && unsafe { IsWindowVisible(island).as_bool() };
    if visible == PARKED.load(Ordering::SeqCst) && !panel_leaked {
        return;
    }
    if !SYNC_PENDING.swap(true, Ordering::SeqCst) {
        let handle = app.clone();
        if app
            .run_on_main_thread(move || {
                SYNC_PENDING.store(false, Ordering::SeqCst);
                set_parked(&handle, on_screen());
            })
            .is_err()
        {
            SYNC_PENDING.store(false, Ordering::SeqCst);
        }
    }
}

pub fn open(app: &AppHandle, section: Option<String>) -> tauri::Result<()> {
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window("settings") else {
            return;
        };
        let state = handle.state::<AppState>();
        *state.settings_target.lock() = section.clone();
        set_parked(&handle, true);
        let result = (|| -> tauri::Result<()> {
            let hwnd = window.hwnd()?;
            if !unsafe { IsWindowVisible(hwnd).as_bool() } {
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
                window.emit("settings:goto", section)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            state.log(&format!("Settings open failed: {error}"));
        }
        set_parked(&handle, on_screen());
    })
}

// Explicit panel requests (tray, shortcuts, Ask) may switch windows. A
// delayed WebView focus request or a hover must never minimize Settings.
pub fn request_panel(app: &AppHandle) {
    if !blocks_panel() {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let hwnd = HWND(SETTINGS.load(Ordering::SeqCst) as *mut _);
        if on_screen() && unsafe { IsWindowEnabled(hwnd).as_bool() } {
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        set_parked(&handle, on_screen());
    });
}

pub fn close(window: &tauri::Window) {
    let app = window.app_handle();
    if let Err(error) = window.hide() {
        app.state::<AppState>()
            .log(&format!("Settings hide failed: {error}"));
    }
    set_parked(app, on_screen());
}
