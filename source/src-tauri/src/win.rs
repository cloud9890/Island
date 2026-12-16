//! Module `src/win.rs` — Win32/DWM window placement, click-through, fullscreen detection, hotkeys, and indicators.

use chrono::Datelike;
use crate::{aux_windows, settings_window, state::AppState};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, COLORREF, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW,
    MonitorFromWindow, SetWindowRgn, HDC, HMONITOR, MONITORINFOEXW, RGN_OR,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, GetLastInputInfo, SetActiveWindow,
    LASTINPUTINFO, VK_CAPITAL, VK_LBUTTON, VK_RBUTTON,
};

static PREV_OUTSIDE_CLICK_DOWN: AtomicBool = AtomicBool::new(false);
static LAYERED_ALPHA_ACTIVE: AtomicBool = AtomicBool::new(false);
static PENDING_STYLE_SYNC: AtomicBool = AtomicBool::new(false);
static PENDING_SNOW_STYLE_SYNC: AtomicBool = AtomicBool::new(false);
static SNOW_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static FOCUS_GRACE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, ASFW_ANY, GA_ROOT, GWL_EXSTYLE, GW_OWNER, HWND_TOPMOST, LWA_ALPHA, SM_CXSCREEN,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE,
    SW_SHOW, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

const ISLAND_MANAGED_EX_MASK: isize = (WS_EX_APPWINDOW.0
    | WS_EX_TOOLWINDOW.0
    | WS_EX_LAYERED.0
    | WS_EX_NOACTIVATE.0
    | WS_EX_TRANSPARENT.0) as isize;

pub fn compute_island_ex_style(
    base_ex: isize,
    ignore_cursor: bool,
    through_mode: bool,
    focus_held: bool,
) -> isize {
    let mut next = (base_ex & !(WS_EX_APPWINDOW.0 as isize))
        | (WS_EX_TOOLWINDOW.0 as isize)
        | (WS_EX_LAYERED.0 as isize);
    if ignore_cursor || through_mode {
        next |= WS_EX_TRANSPARENT.0 as isize;
    } else {
        next &= !(WS_EX_TRANSPARENT.0 as isize);
    }
    if focus_held {
        next &= !(WS_EX_NOACTIVATE.0 as isize);
    } else {
        next |= WS_EX_NOACTIVATE.0 as isize;
    }
    next
}

pub fn island_ex_style_needs_sync(actual_ex: isize, expected_ex: isize) -> bool {
    (actual_ex & ISLAND_MANAGED_EX_MASK) != (expected_ex & ISLAND_MANAGED_EX_MASK)
}

const SNOW_MANAGED_EX_MASK: isize = (WS_EX_APPWINDOW.0
    | WS_EX_TOOLWINDOW.0
    | WS_EX_LAYERED.0
    | WS_EX_NOACTIVATE.0
    | WS_EX_TRANSPARENT.0) as isize;

pub fn compute_snow_ex_style(base_ex: isize) -> isize {
    (base_ex & !(WS_EX_APPWINDOW.0 as isize))
        | (WS_EX_TOOLWINDOW.0 as isize)
        | (WS_EX_NOACTIVATE.0 as isize)
        | (WS_EX_TRANSPARENT.0 as isize)
        | (WS_EX_LAYERED.0 as isize)
}

pub fn snow_ex_style_needs_sync(actual_ex: isize) -> bool {
    (actual_ex & SNOW_MANAGED_EX_MASK) != (compute_snow_ex_style(actual_ex) & SNOW_MANAGED_EX_MASK)
}

pub fn compute_overlay_ex_style(base_ex: isize, active: bool) -> isize {
    if active {
        (base_ex
            & !(WS_EX_APPWINDOW.0 as isize)
            & !(WS_EX_NOACTIVATE.0 as isize)
            & !(WS_EX_TRANSPARENT.0 as isize))
            | (WS_EX_TOOLWINDOW.0 as isize)
    } else {
        (base_ex & !(WS_EX_APPWINDOW.0 as isize))
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_NOACTIVATE.0 as isize)
            | (WS_EX_TRANSPARENT.0 as isize)
            | (WS_EX_LAYERED.0 as isize)
    }
}

pub fn compute_managed_window_ex_style(base_ex: isize) -> isize {
    base_ex & !(WS_EX_TRANSPARENT.0 as isize) & !(WS_EX_NOACTIVATE.0 as isize)
}

pub fn should_unminimize_on_show(is_iconic: bool) -> bool {
    is_iconic
}

pub fn read_input_indicators() -> (bool, String) {
    unsafe {
        let caps = (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0;
        let fg = GetForegroundWindow();
        let tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let hkl = GetKeyboardLayout(tid);
        let lang_id = (hkl.0 as usize) & 0xffff;
        let code = match lang_id & 0x3ff {
            0x09 => "EN",
            0x19 => "RU",
            0x07 => "DE",
            0x0c => "FR",
            0x0a => "ES",
            0x10 => "IT",
            0x11 => "JA",
            0x12 => "KO",
            0x04 => "ZH",
            0x22 => "UK",
            _ => "EN",
        };
        (caps, code.to_string())
    }
}

pub fn list_monitors() -> Vec<Value> {
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let out = &mut *(data.0 as *mut Vec<Value>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let len = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = OsString::from_wide(&info.szDevice[..len])
                .to_string_lossy()
                .to_string();
            let primary = (info.monitorInfo.dwFlags & 1) != 0;
            out.push(json!({
                "id": name,
                "name": if primary { format!("{} (Primary)", name) } else { name.clone() },
                "primary": primary,
                "x": r.left,
                "y": r.top,
                "width": r.right - r.left,
                "height": r.bottom - r.top,
                "scale": 1.0
            }));
        }
        BOOL(1)
    }

    let mut out: Vec<Value> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut out as *mut Vec<Value> as isize),
        );
    }
    out
}

pub fn is_foreground_fullscreen() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let mut fg_pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == GetCurrentProcessId() {
            return false;
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            fg,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return false;
        }
        let mut cls_buf = [0u16; 128];
        let n = GetClassNameW(fg, &mut cls_buf);
        let cls = String::from_utf16_lossy(&cls_buf[..n as usize]);
        if cls == "Progman" || cls == "WorkerW" || cls == "Shell_TrayWnd" {
            return false;
        }
        let mut wr = RECT::default();
        if GetWindowRect(fg, &mut wr).is_err() {
            return false;
        }
        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi.monitorInfo).as_bool() {
            return false;
        }
        let mr = mi.monitorInfo.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

pub fn apply_capture_affinity(app: &AppHandle, capture_visible: bool) {
    if let Some(win) = app.get_webview_window("island") {
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let aff = if capture_visible { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE };
                let _ = SetWindowDisplayAffinity(HWND(hwnd.0), aff);
            }
        }
    }
}

pub fn configure_floating_window(win: &tauri::WebviewWindow) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = (ex & !(WS_EX_APPWINDOW.0 as isize))
                | (WS_EX_TOOLWINDOW.0 as isize)
                | (WS_EX_NOACTIVATE.0 as isize);
            if next != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }
}

fn parse_mmdd(s: &str, fb_m: u32, fb_d: u32) -> (u32, u32) {
    let parts: Vec<&str> = s.trim().split('-').collect();
    if parts.len() == 2 {
        if let (Ok(m), Ok(d)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                return (m, d);
            }
        }
    }
    (fb_m, fb_d)
}

/// Evaluates whether Island/screen snow is active according to `Settings.snow` (`"on"`,
/// `"off"`, or `"auto"` within `snowFrom..snowTo` inclusive). Matches frontend `snow-CuyxS9N3.js`.
pub fn snow_dates_active(snow: &str, snow_from: &str, snow_to: &str, month: u32, day: u32) -> bool {
    if snow == "on" {
        return true;
    }
    if snow == "off" {
        return false;
    }
    let (fm, fd) = parse_mmdd(snow_from, 12, 15);
    let (tm, td) = parse_mmdd(snow_to, 1, 15);
    let cur = month * 100 + day;
    let start = fm * 100 + fd;
    let end = tm * 100 + td;
    if start <= end {
        cur >= start && cur <= end
    } else {
        cur >= start || cur <= end
    }
}

pub fn snow_active_now(s: &crate::state::Settings) -> bool {
    let now = chrono::Local::now();
    snow_dates_active(&s.snow, &s.snow_from, &s.snow_to, now.month(), now.day())
}

pub fn sync_snow_window(app: &AppHandle, s: &crate::state::Settings) {
    let active = s.snow_screen && snow_active_now(s) && !is_foreground_fullscreen();
    if !active && app.get_webview_window("snow").is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = aux_windows::SNOW.run(&app, active, |app, window| {
            // Settings and foreground can change while WebView2 starts.
            let state = app.state::<AppState>();
            let (enabled, monitor, amount) = {
                let current = state.settings.lock();
                (current.snow_screen && snow_active_now(&current), current.monitor.clone(), current.snow_amount)
            };
            if !enabled || is_foreground_fullscreen() {
                hide_snow_window(app);
                return Ok(());
            }
            place_snow_window(window, monitor);
            apply_snow_style_now(app);
            window.show().map_err(|e| e.to_string())?;
            if let Some(webview) = app.get_webview("snow") {
                let _ = webview.show();
            }
            apply_snow_style_now(app);
            set_topmost(app, "island");
            window.eval(&format!("window.__snow(true, {amount})")).map_err(|e| e.to_string())
        }).await;
        if let Err(err) = result {
            app.state::<AppState>().log(&format!("Snow window: {err}"));
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || hide_snow_window(&handle));
        }
    });
}

fn place_snow_window(win: &tauri::WebviewWindow, monitor: Option<String>) {
    let monitors = list_monitors();
    let chosen = monitor
        .as_deref()
        .and_then(|id| monitors.iter().find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id)))
        .or_else(|| monitors.iter().find(|m| m.get("primary").and_then(|v| v.as_bool()) == Some(true)))
        .or_else(|| monitors.first());
    if let Some(m) = chosen {
        let x = m.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = m.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let w = m.get("width").and_then(|v| v.as_i64()).unwrap_or(1920) as u32;
        let h = m.get("height").and_then(|v| v.as_i64()).unwrap_or(1080) as u32;
        let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        let _ = win.set_size(tauri::PhysicalSize::new(w, h));
    }
}

pub(crate) fn hide_snow_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("snow") {
        let _ = window.eval("window.__snow?.(false)");
        hide_managed_window(app, "snow");
        SNOW_HWND_RAW.store(0, Ordering::SeqCst);
        aux_windows::SNOW.release_when_idle(app, std::time::Duration::from_secs(5));
    }
}

pub fn position_island_window(app: &AppHandle, offset_x: i32) {
    let apply_now = move |app_c: &AppHandle| {
        if let Some(win) = app_c.get_webview_window("island") {
            let scale = win.scale_factor().unwrap_or(1.0);
            let (mon_id, ui_scale) = app_c
                .try_state::<AppState>()
                .map(|s| {
                    let st = s.settings.lock();
                    (st.monitor.clone(), st.scale)
                })
                .unwrap_or((None, 100.0));
            let zoom = (ui_scale / 100.0).clamp(0.8, 2.0);
            let _ = win.set_size(tauri::LogicalSize::new(760.0 * zoom, 820.0 * zoom));
            let _ = win.set_zoom(zoom);
            let monitors = list_monitors();
            let chosen = mon_id
                .as_deref()
                .and_then(|id| monitors.iter().find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id)))
                .or_else(|| monitors.iter().find(|m| m.get("primary").and_then(|v| v.as_bool()) == Some(true)))
                .or_else(|| monitors.first());
            let (mon_x, mon_y, screen_w) = if let Some(m) = chosen {
                (
                    m.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("width").and_then(|v| v.as_i64()).unwrap_or(1920) as i32,
                )
            } else {
                (0, 0, unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800))
            };
            let phys_w = (760.0 * scale * zoom).round() as i32;
            let phys_off = (offset_x as f64 * scale).round() as i32;
            let x = mon_x + ((screen_w - phys_w) / 2) + phys_off;
            let _ = win.set_position(tauri::PhysicalPosition::new(x, mon_y));
            configure_floating_window(&win);
            // Initialize tao's visibility flag at startup. Subsequent temporary
            // hides use ShowWindow so a restore never activates the panel.
            let state = app_c.state::<AppState>();
            if !state.island_hidden.load(Ordering::SeqCst)
                && !win.is_visible().unwrap_or(false)
            {
                apply_island_style_now(app_c);
                let _ = win.show();
            }
            sync_island_visibility(app_c);
            if let Ok(hwnd) = win.hwnd() {
                unsafe {
                    let _ = SetWindowPos(
                        HWND(hwnd.0),
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            let app_post = app_c.clone();
            let _ = app_c.run_on_main_thread(move || {
                schedule_island_style_sync(&app_post);
            });
        }
    };
    if crate::hotkeys::is_main_thread() {
        apply_now(app);
    } else {
        let app_c = app.clone();
        let _ = app.run_on_main_thread(move || apply_now(&app_c));
    }
}

pub fn focus_in_grace_window() -> bool {
    let until = FOCUS_GRACE_UNTIL_MS.load(Ordering::SeqCst);
    until != 0 && (AppState::now_ms() as u64) <= until
}

pub fn foreground_belongs_to_island(app: &AppHandle) -> bool {
    let raw = app
        .try_state::<AppState>()
        .map(|s| s.island_hwnd_raw.load(Ordering::SeqCst))
        .unwrap_or(0);
    if raw == 0 {
        return false;
    }
    unsafe {
        let island = HWND(raw as *mut _);
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        fg == island
            || GetAncestor(fg, GA_ROOT) == island
            || matches!(GetWindow(fg, GW_OWNER), Ok(owner) if owner == island)
    }
}

// The host is 760 x 820 CSS pixels, mostly empty. A cursor poll alone
// leaves that entire window clickable between mouse movement and the next
// style change. Bound it before accepting input, even if the poll is late.
// Outside the panel, allow decorations to extend beyond the hit area once
// the host is click-through. Keep the folded bound as a second guard while
// Settings is active.
#[derive(Clone, Copy, PartialEq)]
struct PanelRegion {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    diameter: i32,
}

thread_local! {
    static APPLIED_REGION: std::cell::Cell<Option<PanelRegion>> = const { std::cell::Cell::new(None) };
}

fn corner_radius(width: f64, height: f64, expanded: bool) -> f64 {
    (height.min(width) / 2.0).min(if expanded { 32.0 } else { 26.0 })
}

fn panel_region(app: &AppHandle) -> Option<PanelRegion> {
    let state = app.state::<AppState>();
    let (_, _, _, scale) = island_origin_and_scale(app, &state)?;
    let (x, y, w, h, expanded, tucked, through) = state.last_rect.lock().current;
    if tucked || through || w <= 0.0 || h <= 0.0 {
        return None;
    }
    // Match the page's capsule and square-topped notch corner radii.
    let diameter = 2.0 * corner_radius(w, h, expanded);
    Some(PanelRegion {
        left: (x * scale).floor() as i32,
        top: (y * scale).floor() as i32,
        right: ((x + w) * scale).ceil() as i32,
        bottom: ((y + h) * scale).ceil() as i32,
        diameter: (diameter * scale).round() as i32,
    })
}

// Main window only, on its owning thread. Windows takes ownership of
// the final HRGN only on success. Never enable input after a failed clip.
fn set_panel_region(hwnd: HWND, region: Option<PanelRegion>) -> bool {
    if APPLIED_REGION.get() == region {
        return true;
    }
    unsafe {
        let handle = if let Some(r) = region {
            let clip = CreateRoundRectRgn(
                r.left, r.top, r.right + 1, r.bottom + 1, r.diameter, r.diameter,
            );
            if clip.0.is_null() {
                return false;
            }
            if r.top == 0 {
                let top = CreateRectRgn(r.left, 0, r.right, r.diameter / 2);
                if !top.0.is_null() {
                    let _ = CombineRgn(Some(clip), Some(clip), Some(top), RGN_OR);
                    let _ = DeleteObject(top.into());
                }
            }
            Some(clip)
        } else {
            None
        };
        if SetWindowRgn(hwnd, handle, true) == 0 {
            if let Some(clip) = handle {
                let _ = DeleteObject(clip.into());
            }
            return false;
        }
        APPLIED_REGION.set(region);
    }
    true
}

pub fn apply_island_style_now(app: &AppHandle) {
    PENDING_STYLE_SYNC.store(false, Ordering::SeqCst);
    let Some(win) = app.get_webview_window("island") else {
        return;
    };
    let (ignore, through, op_through, focus_held, hidden) = if let Some(st) = app.try_state::<AppState>() {
        (
            st.ignore_cursor.load(Ordering::SeqCst),
            st.through_mode.load(Ordering::SeqCst),
            st.opacity_through_val.load(Ordering::SeqCst),
            st.focus_held.load(Ordering::SeqCst),
            st.island_hidden.load(Ordering::SeqCst),
        )
    } else {
        (true, false, 45, false, false)
    };
    let need_layered_alpha = through && op_through < 100;

    if let Ok(hwnd) = win.hwnd() {
        if let Some(st) = app.try_state::<AppState>() {
            st.island_hwnd_raw.store(hwnd.0 as isize, Ordering::SeqCst);
        }
        unsafe {
            let hwnd = HWND(hwnd.0);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            // Keep WS_EX_LAYERED permanently on the transparent DirectComposition window so DWM
            // never destroys/recreates the visual tree on hover and WS_EX_TRANSPARENT hit-test
            // pass-through always stays responsive.
            let parked = settings_window::blocks_panel();
            let suspended = hidden || parked;
            let clip = if parked || !(hidden || ignore || through) {
                panel_region(app)
            } else {
                None
            };
            let bounded = clip.is_some() && set_panel_region(hwnd, clip);
            let next = compute_island_ex_style(
                ex, ignore || suspended || !bounded, through, focus_held && !suspended,
            );
            if next != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );
            }
            // Remove the clip only after the OS confirms pass-through.
            let pass_mask = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
            if clip.is_none() && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & pass_mask == pass_mask {
                set_panel_region(hwnd, None);
            }
            if need_layered_alpha {
                LAYERED_ALPHA_ACTIVE.store(true, Ordering::SeqCst);
                let alpha: u8 = ((op_through * 255) / 100).clamp(20, 255) as u8;
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
            } else if LAYERED_ALPHA_ACTIVE.swap(false, Ordering::SeqCst) {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
        }
    }
}

pub fn schedule_island_style_sync(app: &AppHandle) {
    if crate::hotkeys::is_main_thread() {
        apply_island_style_now(app);
        return;
    }
    if !PENDING_STYLE_SYNC.swap(true, Ordering::SeqCst) {
        let app_c = app.clone();
        if app
            .run_on_main_thread(move || {
                apply_island_style_now(&app_c);
            })
            .is_err()
        {
            PENDING_STYLE_SYNC.store(false, Ordering::SeqCst);
        }
    }
}

fn apply_island_focus_now(app_c: &AppHandle) {
    // A request from the panel can already be queued when Settings opens.
    let state = app_c.state::<AppState>();
    if settings_window::blocks_panel() || state.island_hidden.load(Ordering::SeqCst) {
        release_island_focus(app_c);
        return;
    }
    if !state.focus_held.load(Ordering::SeqCst) {
        return;
    }
    if let Some(win) = app_c.get_webview_window("island") {
        apply_island_style_now(app_c);
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let hwnd = HWND(hwnd.0);
                let fg = GetForegroundWindow();
                let fg_tid = if !fg.0.is_null() {
                    GetWindowThreadProcessId(fg, None)
                } else {
                    0
                };
                let cur_tid = GetCurrentThreadId();
                let attached =
                    fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetActiveWindow(hwnd);
                let _ = win.set_focus();
                if attached {
                    let _ = AttachThreadInput(cur_tid, fg_tid, false);
                }
            }
        } else {
            let _ = win.set_focus();
        }
    }
}

pub fn take_island_focus(app: &AppHandle) {
    FOCUS_GRACE_UNTIL_MS.store(
        (AppState::now_ms() as u64).saturating_add(650),
        Ordering::SeqCst,
    );
    if let Some(st) = app.try_state::<AppState>() {
        st.focus_held.store(true, Ordering::SeqCst);
    }
    if crate::hotkeys::is_main_thread() {
        apply_island_focus_now(app);
    } else {
        let app_c = app.clone();
        let _ = app.run_on_main_thread(move || apply_island_focus_now(&app_c));
    }
}

pub async fn take_island_focus_async(app: &AppHandle) {
    FOCUS_GRACE_UNTIL_MS.store(
        (AppState::now_ms() as u64).saturating_add(650),
        Ordering::SeqCst,
    );
    if let Some(st) = app.try_state::<AppState>() {
        st.focus_held.store(true, Ordering::SeqCst);
    }
    if crate::hotkeys::is_main_thread() {
        apply_island_focus_now(app);
        return;
    }
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let app_c = app.clone();
    let _ = app.run_on_main_thread(move || {
        apply_island_focus_now(&app_c);
        let _ = tx.send(());
    });
    let _ = rx.await;
}

pub fn release_island_focus(app: &AppHandle) {
    FOCUS_GRACE_UNTIL_MS.store(0, Ordering::SeqCst);
    if let Some(st) = app.try_state::<AppState>() {
        if !st.focus_held.swap(false, Ordering::SeqCst) {
            return;
        }
    }
    schedule_island_style_sync(app);
}

// Settings can suspend input but must never override the user's visibility choice.
pub(crate) fn sync_island_visibility(app: &AppHandle) {
    let state = app.state::<AppState>();
    let hwnd = HWND(state.island_hwnd_raw.load(Ordering::SeqCst) as *mut _);
    if hwnd.0.is_null() {
        return;
    }
    let hide = state.island_hidden.load(Ordering::SeqCst);
    if hide {
        state.ignore_cursor.store(true, Ordering::SeqCst);
    }
    apply_island_style_now(app);
    unsafe {
        if IsWindowVisible(hwnd).as_bool() == hide {
            let _ = ShowWindow(hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
    }
    aux_windows::set_page_activity(app, "island", !hide);
}

pub(crate) fn suspend_island_input(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.ignore_cursor.store(true, Ordering::SeqCst);
    {
        let mut bounds = state.last_rect.lock();
        bounds.current = bounds.folded;
    }
    PREV_OUTSIDE_CLICK_DOWN.store(false, Ordering::SeqCst);
    if state.is_hovered.swap(false, Ordering::SeqCst) {
        let _ = app.emit("hover", false);
    }
    release_island_focus(app);
    let _ = app.emit("island:force-close", true);
}

fn apply_show_managed_window(app: &AppHandle, label: &str) {
    let Some(win) = app.get_webview_window(label) else {
        return;
    };
    let _ = win.set_ignore_cursor_events(false);
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = compute_managed_window_ex_style(ex);
            if next != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }
    let _ = win.show();
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0);
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            if should_unminimize_on_show(IsIconic(hwnd).as_bool()) {
                let _ = win.unminimize();
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
            }
        }
    }
    if let Some(wv) = app.get_webview(label) {
        let _ = wv.show();
    }
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0);
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    let _ = win.set_focus();
}

pub fn show_managed_window(app: &AppHandle, label: &str) {
    if crate::hotkeys::is_main_thread() {
        apply_show_managed_window(app, label);
    } else {
        let app_c = app.clone();
        let label_owned = label.to_string();
        let _ = app.run_on_main_thread(move || apply_show_managed_window(&app_c, &label_owned));
    }
}

fn apply_hide_managed_window(app: &AppHandle, label: &str) {
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.hide();
        if let Some(wv) = app.get_webview(label) {
            let _ = wv.hide();
        }
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let hwnd = HWND(hwnd.0);
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                if label == "snow" {
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    let next = compute_snow_ex_style(ex);
                    if next != ex {
                        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                        );
                    }
                }
            }
        }
    }
}

pub fn hide_managed_window(app: &AppHandle, label: &str) {
    if crate::hotkeys::is_main_thread() {
        apply_hide_managed_window(app, label);
    } else {
        let app_c = app.clone();
        let label_owned = label.to_string();
        let _ = app.run_on_main_thread(move || apply_hide_managed_window(&app_c, &label_owned));
    }
}

pub fn apply_ignore_cursor_on_main(app: &AppHandle, _ignore: bool) {
    schedule_island_style_sync(app);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoldedProximity {
    pub near_css: Option<(f64, f64)>,
    pub look: i8,
    pub at_edge: bool,
}

/// Computes folded-island cursor proximity coordinates (`[dx_css, y_css]` for `"cursor:near"`),
/// mascot eye look direction (`-1 | 0 | 1` for `"mascot:look"`), and fullscreen top-edge
/// peek state (`"island:edge"`).
#[allow(clippy::too_many_arguments)]
pub fn compute_folded_proximity(
    cx: f64,
    cy: f64,
    win_x: f64,
    win_y: f64,
    scale: f64,
    rx: f64,
    ry: f64,
    rw: f64,
    rh: f64,
    expanded: bool,
    tucked: bool,
    force_through: bool,
    in_fullscreen: bool,
    fullscreen_peek_edge: bool,
    prev_at_edge: bool,
) -> FoldedProximity {
    if scale <= 0.0 || rw <= 0.0 || rh <= 0.0 {
        return FoldedProximity {
            near_css: None,
            look: 0,
            at_edge: false,
        };
    }

    let left = win_x + (rx - 6.0) * scale;
    let right = win_x + (rx + rw + 6.0) * scale;
    let bottom = win_y + (ry + rh + 6.0) * scale;

    let horiz_edge = cx >= (left - 48.0 * scale) && cx <= (right + 48.0 * scale);
    let at_edge = if in_fullscreen && fullscreen_peek_edge && !expanded && !force_through {
        if prev_at_edge {
            horiz_edge && cy <= bottom + 32.0 * scale
        } else {
            horiz_edge && cy <= win_y + 4.0 * scale
        }
    } else {
        false
    };

    if expanded || tucked || force_through {
        return FoldedProximity {
            near_css: None,
            look: 0,
            at_edge,
        };
    }

    let center_css_x = rx + rw * 0.5;
    let dx_css = (cx - win_x) / scale - center_css_x;
    let y_css = (cy - win_y) / scale;
    let rel_y = y_css - ry;

    let in_liquid_range =
        dx_css.abs() <= (rw * 0.5 + 88.0) && rel_y >= -8.0 && rel_y <= (rh + 240.0);
    let near_css = if in_liquid_range {
        Some(((dx_css * 10.0).round() / 10.0, (y_css * 10.0).round() / 10.0))
    } else {
        None
    };

    let in_look_range =
        dx_css.abs() <= (rw * 0.5 + 260.0) && rel_y >= -20.0 && rel_y <= (rh + 320.0);
    let look = if in_look_range {
        let thresh = (rw * 0.25).max(24.0);
        if dx_css < -thresh {
            -1
        } else if dx_css > thresh {
            1
        } else {
            0
        }
    } else {
        0
    };

    FoldedProximity {
        near_css,
        look,
        at_edge,
    }
}

struct CursorProximityTracker {
    prev_near: Option<(i32, i32)>,
    prev_look: i8,
    prev_edge: bool,
    prev_inside: bool,
    settle_until: Option<std::time::Instant>,
}

impl CursorProximityTracker {
    fn new() -> Self {
        Self {
            prev_near: None,
            prev_look: 0,
            prev_edge: false,
            prev_inside: false,
            settle_until: None,
        }
    }

    fn tick(&mut self, app: &AppHandle, state: &AppState, in_fullscreen: bool) {
        let Some((_, win_x, win_y, scale)) = island_origin_and_scale(app, state) else {
            return;
        };
        let fullscreen_peek_edge = state.fullscreen_peek_edge.load(Ordering::SeqCst);
        let (rx, ry, rw, rh, exp, tucked, force_through) = state.last_rect.lock().current;
        let (cx, cy) = cursor_pos();
        let inside = state.is_hovered.load(Ordering::SeqCst);

        // After cursor exits the pill into transparent click-through space, JS ignores `cursor:near`
        // for 250ms (`performance.now() - kn < 250`). Re-emit through a 360ms settle window so
        // the liquid pull tracks or relaxes smoothly once WebView2 `mousemove` stops firing.
        let now = std::time::Instant::now();
        if self.prev_inside && !inside {
            self.settle_until = Some(now + std::time::Duration::from_millis(360));
        }
        self.prev_inside = inside;
        let settling = self.settle_until.map(|t| now <= t).unwrap_or(false);
        if !settling {
            self.settle_until = None;
        }

        let prox = compute_folded_proximity(
            cx as f64,
            cy as f64,
            win_x,
            win_y,
            scale,
            rx,
            ry,
            rw,
            rh,
            exp,
            tucked,
            force_through,
            in_fullscreen,
            fullscreen_peek_edge,
            self.prev_edge,
        );

        let quant = prox
            .near_css
            .map(|(dx, y)| (dx.round() as i32, y.round() as i32));
        if quant != self.prev_near || settling {
            self.prev_near = quant;
            let payload = match prox.near_css {
                Some((dx, y)) => json!([dx, y]),
                None => Value::Null,
            };
            let _ = app.emit("cursor:near", payload);
        }

        if prox.look != self.prev_look {
            self.prev_look = prox.look;
            let _ = app.emit("mascot:look", prox.look);
        }

        if prox.at_edge != self.prev_edge {
            self.prev_edge = prox.at_edge;
            let _ = app.emit("island:edge", prox.at_edge);
        }
    }
}

fn island_origin_and_scale(app: &AppHandle, state: &AppState) -> Option<(HWND, f64, f64, f64)> {
    let mut raw = state.island_hwnd_raw.load(Ordering::SeqCst);
    if raw == 0 {
        if let Some(win) = app.get_webview_window("island") {
            if let Ok(h) = win.hwnd() {
                raw = h.0 as isize;
                state.island_hwnd_raw.store(raw, Ordering::SeqCst);
            }
        }
    }
    if raw == 0 {
        return None;
    }
    let hwnd = HWND(raw as *mut _);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let dpi_raw = GetDpiForWindow(hwnd);
        let dpi = if dpi_raw > 0 { dpi_raw as f64 / 96.0 } else { 1.0 };
        let zoom = (state.scale_pct_x10.load(Ordering::SeqCst) as f64 / 1000.0).clamp(0.8, 2.0);
        Some((hwnd, wr.left as f64, wr.top as f64, dpi * zoom))
    }
}

pub fn sync_cursor_hit_test(app: &AppHandle, state: &AppState) {
    let Some((hwnd, win_x, win_y, scale)) = island_origin_and_scale(app, state) else {
        return;
    };
    let hidden = state.island_hidden.load(Ordering::SeqCst);
    let suspended = hidden || settings_window::blocks_panel();
    let should_ignore = if suspended {
        if state.is_hovered.swap(false, Ordering::SeqCst) {
            let _ = app.emit("hover", false);
        }
        PREV_OUTSIDE_CLICK_DOWN.store(false, Ordering::SeqCst);
        true
    } else {
        let (rx, ry, rw, rh, exp, tucked, force_through) = state.last_rect.lock().current;
        let (cx, cy) = cursor_pos();
        // Generous cushion around open cards avoids edge-corner jitter and premature folding.
        let pad = if exp { 14.0 } else { 6.0 };
        let left = win_x + (rx - pad) * scale;
        let top = win_y + (ry - pad) * scale;
        let right = win_x + (rx + rw + pad) * scale;
        let bottom = win_y + (ry + rh + pad) * scale;
        let x = (cx as f64 - win_x) / scale - rx;
        let y = (cy as f64 - win_y) / scale - ry;
        let radius = corner_radius(rw, rh, exp);
        let dx = (radius - x).max(x - rw + radius).max(0.0);
        let top_corner = if ry > 0.0 { radius - y } else { 0.0 };
        let dy = top_corner.max(y - rh + radius).max(0.0);
        let over_content = x >= 0.0 && x < rw && y >= 0.0 && y < rh
            && dx * dx + dy * dy <= radius * radius;
        // A tucked Island still needs hover to reveal it, but its old
        // footprint cannot receive clicks until the page reports it back.
        let within_margin = (cx as f64) >= left
            && (cx as f64) <= right
            && (cy as f64) >= top
            && (cy as f64) <= bottom;
        let inside = over_content || (within_margin && state.is_hovered.load(Ordering::SeqCst));
        let prev_hover = state.is_hovered.swap(inside, Ordering::SeqCst);
        if inside != prev_hover {
            let _ = app.emit("hover", inside);
        }

        // If focus was held while another window took foreground (Alt+Tab, fast tap, Win key), release once focus acquisition grace expires.
        if state.focus_held.load(Ordering::SeqCst)
            && !focus_in_grace_window()
            && !foreground_belongs_to_island(app)
        {
            release_island_focus(app);
            let _ = app.emit("island:blur", true);
        }

        let mouse_down = unsafe {
            ((GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0)
                || ((GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0)
        };
        let prev_down = PREV_OUTSIDE_CLICK_DOWN.swap(mouse_down && !inside, Ordering::SeqCst);
        let focus_held = state.focus_held.load(Ordering::SeqCst);
        if !inside && mouse_down && !prev_down && (exp || focus_held) {
            release_island_focus(app);
            if exp {
                crate::ai::hide_embedded_webai_on_main(app);
                let _ = app.emit("outside-click", true);
            }
        }
        tucked || force_through || !over_content
    };
    // Transparent area outside the pill/card (or when hidden) must ALWAYS pass clicks straight through
    let prev_ignore = state.ignore_cursor.swap(should_ignore, Ordering::SeqCst);
    let actual_ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let through_mode = state.through_mode.load(Ordering::SeqCst);
    let focus_held = state.focus_held.load(Ordering::SeqCst);
    let expected_ex = compute_island_ex_style(actual_ex, should_ignore, through_mode, focus_held && !suspended);
    if should_ignore != prev_ignore || island_ex_style_needs_sync(actual_ex, expected_ex) {
        schedule_island_style_sync(app);
    }

    // Self-heal fullscreen snow window if Win32/tao stripped WS_EX_TRANSPARENT | WS_EX_LAYERED
    let snow_raw = SNOW_HWND_RAW.load(Ordering::SeqCst);
    if snow_raw != 0 {
        let snow_hwnd = HWND(snow_raw as *mut _);
        let snow_visible = unsafe { IsWindowVisible(snow_hwnd).as_bool() };
        if snow_visible {
            let actual_snow_ex = unsafe { GetWindowLongPtrW(snow_hwnd, GWL_EXSTYLE) };
            if snow_ex_style_needs_sync(actual_snow_ex) {
                schedule_snow_style_sync(app);
            }
        }
    }
}

fn apply_snow_style_now(app: &AppHandle) {
    PENDING_SNOW_STYLE_SYNC.store(false, Ordering::SeqCst);
    let Some(win) = app.get_webview_window("snow") else {
        return;
    };
    let _ = win.set_ignore_cursor_events(true);
    let _ = win.set_focusable(false);
    if let Ok(hwnd) = win.hwnd() {
        SNOW_HWND_RAW.store(hwnd.0 as isize, Ordering::SeqCst);
        unsafe {
            let hwnd = HWND(hwnd.0);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = compute_snow_ex_style(ex);
            if next != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            }
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

fn schedule_snow_style_sync(app: &AppHandle) {
    if crate::hotkeys::is_main_thread() {
        apply_snow_style_now(app);
        return;
    }
    if !PENDING_SNOW_STYLE_SYNC.swap(true, Ordering::SeqCst) {
        let app_c = app.clone();
        if app
            .run_on_main_thread(move || {
                if SNOW_HWND_RAW.load(Ordering::SeqCst) != 0 {
                    apply_snow_style_now(&app_c);
                } else {
                    PENDING_SNOW_STYLE_SYNC.store(false, Ordering::SeqCst);
                }
            })
            .is_err()
        {
            PENDING_SNOW_STYLE_SYNC.store(false, Ordering::SeqCst);
        }
    }
}

pub fn apply_island_rect(app: &AppHandle, through: bool) {
    if let Some(state) = app.try_state::<AppState>() {
        if through {
            state.ignore_cursor.store(true, Ordering::SeqCst);
            schedule_island_style_sync(app);
        } else {
            sync_cursor_hit_test(app, &state);
        }
    }
}

pub fn set_topmost(app: &AppHandle, label: &str) {
    if let Some(win) = app.get_webview_window(label) {
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let _ = SetWindowPos(
                    HWND(hwnd.0),
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

pub fn cursor_pos() -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            (pt.x, pt.y)
        } else {
            (0, 0)
        }
    }
}

pub fn last_input_idle_ms() -> u64 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii).as_bool() {
            let now = GetTickCount64() as u32;
            now.wrapping_sub(lii.dwTime) as u64
        } else {
            0
        }
    }
}

#[link(name = "user32")]
extern "system" {
    fn GetClipboardSequenceNumber() -> u32;
}

pub fn clipboard_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn foreground_app_info() -> (bool, Option<String>, Option<i32>, bool) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return (false, None, None, false);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return (true, None, None, false);
        }
        let mut cls_buf = [0u16; 128];
        let n = GetClassNameW(fg, &mut cls_buf);
        let cls = String::from_utf16_lossy(&cls_buf[..n as usize]);
        let on_desktop = cls == "Progman" || cls == "WorkerW";

        let mut wr = RECT::default();
        let top_px = if GetWindowRect(fg, &mut wr).is_ok() {
            Some(wr.top)
        } else {
            None
        };

        let mut exe_name = None;
        if pid != 0 {
            if let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut buf = [0u16; 520];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(
                    proc_h,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok()
                {
                    let full = String::from_utf16_lossy(&buf[..len as usize]);
                    if let Some(name) = std::path::Path::new(&full).file_name().and_then(|s| s.to_str()) {
                        exe_name = Some(name.to_string());
                    }
                }
                let _ = CloseHandle(proc_h);
            }
        }
        (false, exe_name, top_px, on_desktop)
    }
}

fn exe_matches_list(list: &[String], exe: &str) -> bool {
    let exe_l = exe.trim().to_ascii_lowercase();
    if exe_l.is_empty() {
        return false;
    }
    let exe_stem = exe_l.strip_suffix(".exe").unwrap_or(&exe_l);
    list.iter().any(|raw| {
        let cand = raw.trim().to_ascii_lowercase();
        if cand.is_empty() {
            return false;
        }
        let cand_stem = cand.strip_suffix(".exe").unwrap_or(&cand);
        cand == exe_l || cand_stem == exe_stem
    })
}

fn format_guid_braced(b: &[u8]) -> String {
    if b.len() < 16 {
        return String::new();
    }
    let d1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let d2 = u16::from_le_bytes([b[4], b[5]]);
    let d3 = u16::from_le_bytes([b[6], b[7]]);
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        d1, d2, d3, b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn read_virtual_desktop() -> Value {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(vd) = hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops") else {
        return json!({ "index": 1, "count": 1, "name": Value::Null });
    };
    let ids: Vec<u8> = vd
        .get_raw_value("VirtualDesktopIDs")
        .map(|v| v.bytes.to_vec())
        .unwrap_or_default();
    let count = (ids.len() / 16).max(1);
    let cur: Vec<u8> = vd
        .get_raw_value("CurrentVirtualDesktop")
        .map(|v| v.bytes.to_vec())
        .unwrap_or_default();
    let mut idx = 0usize;
    let mut name_val: Value = Value::Null;
    if cur.len() == 16 && ids.len() >= 16 {
        if let Some(pos) = ids.chunks_exact(16).position(|c| c == cur.as_slice()) {
            idx = pos;
        }
        let guid = format_guid_braced(&cur);
        if let Ok(dk) = vd.open_subkey(format!("Desktops\\{}", guid)) {
            if let Ok(nm) = dk.get_value::<String, _>("Name") {
                if !nm.trim().is_empty() {
                    name_val = json!(nm.trim());
                }
            }
        }
    }
    json!({
        "index": idx + 1,
        "count": count,
        "name": name_val
    })
}

fn unescape_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_toast_texts(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<text") {
        let after = &rest[start + 5..];
        let Some(gt) = after.find('>') else { break };
        let body_start = &after[gt + 1..];
        if let Some(end) = body_start.find("</text>") {
            let txt = unescape_xml_entities(body_start[..end].trim());
            if !txt.is_empty() {
                out.push(txt);
            }
            rest = &body_start[end + 7..];
        } else {
            break;
        }
    }
    out
}

fn poll_wpn_notifications(app: &AppHandle, last_id: &mut i64, initialized: &mut bool) {
    let Ok(local_app) = std::env::var("LOCALAPPDATA") else {
        return;
    };
    let db_path = std::path::PathBuf::from(local_app)
        .join("Microsoft")
        .join("Windows")
        .join("Notifications")
        .join("wpndatabase.db");
    if !db_path.exists() {
        return;
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = rusqlite::Connection::open_with_flags(&db_path, flags) else {
        return;
    };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(50));

    if !*initialized {
        *last_id = conn
            .query_row("SELECT COALESCE(MAX(Id), 0) FROM Notification", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0);
        *initialized = true;
        return;
    }

    let Ok(mut stmt) = conn.prepare(
        "SELECT n.Id, COALESCE(h.PrimaryId, ''), COALESCE(h.DisplayName, ''), CAST(n.Payload AS TEXT) \
         FROM Notification n \
         LEFT JOIN NotificationHandler h ON n.HandlerId = h.RecordId \
         WHERE n.Id > ?1 AND LOWER(COALESCE(n.Type, '')) = 'toast' \
         ORDER BY n.Id ASC LIMIT 8",
    ) else {
        return;
    };

    let Ok(rows) = stmt.query_map([*last_id], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1).unwrap_or_default(),
            r.get::<_, String>(2).unwrap_or_default(),
            r.get::<_, String>(3).unwrap_or_default(),
        ))
    }) else {
        return;
    };

    let (enabled, muted) = if let Some(st) = app.try_state::<AppState>() {
        let s = st.settings.lock();
        (s.show_notifications, s.notify_muted.clone())
    } else {
        (false, Vec::new())
    };

    for row in rows.flatten() {
        let (id, aumid, display_name, payload) = row;
        if id > *last_id {
            *last_id = id;
        }
        if !enabled {
            continue;
        }
        let app_label = if !display_name.trim().is_empty() {
            display_name.trim().to_string()
        } else {
            aumid
                .split(['\\', '!', '.'])
                .rfind(|p| !p.trim().is_empty())
                .unwrap_or(&aumid)
                .to_string()
        };
        let muted_match = muted.iter().any(|m| {
            let ml = m.trim().to_ascii_lowercase();
            !ml.is_empty()
                && (aumid.to_ascii_lowercase().contains(&ml)
                    || app_label.to_ascii_lowercase().contains(&ml))
        });
        if muted_match {
            continue;
        }
        let texts = extract_toast_texts(&payload);
        if texts.is_empty() {
            continue;
        }
        let title = texts[0].clone();
        let body = if texts.len() > 1 {
            texts[1..].join("\n")
        } else {
            String::new()
        };
        let _ = app.emit(
            "notify:new",
            json!({
                "title": title,
                "body": body,
                "app": app_label,
                "aumid": if aumid.is_empty() { Value::Null } else { json!(aumid) },
                "icon": Value::Null
            }),
        );
    }
}

fn encode_clip_image_png(state: &AppState, img: arboard::ImageData<'_>, source: Option<&str>) -> Option<crate::state::ClipItem> {
    let w = img.width as u32;
    let h = img.height as u32;
    if w == 0 || h == 0 {
        return None;
    }
    let rgba = image::RgbaImage::from_raw(w, h, img.bytes.into_owned())?;
    let dyn_img = image::DynamicImage::ImageRgba8(rgba);
    let _ = std::fs::create_dir_all(&state.captures_dir);
    let ts = chrono::Utc::now().timestamp_millis();
    let path = state.captures_dir.join(format!("clip_{}.png", ts));
    dyn_img.save_with_format(&path, image::ImageFormat::Png).ok()?;

    let thumb_img = if w > 180 || h > 180 {
        dyn_img.resize(180, 180, image::imageops::FilterType::Triangle)
    } else {
        dyn_img
    };
    let mut thumb_bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut thumb_bytes);
    thumb_img.write_to(&mut cursor, image::ImageFormat::Png).ok()?;
    use base64::Engine as _;
    let thumb = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&thumb_bytes)
    );
    let path_str = path.to_string_lossy().to_string();
    state.add_clip_image(&path_str, w, h, Some(&thumb), source)
}

pub fn spawn_background_monitors(app: AppHandle) {
    // Dedicated lock-free 60Hz loop (~16ms) for cursor hit-testing, click-through, and proximity
    let app_ptr = app.clone();
    std::thread::spawn(move || {
        let mut proximity = CursorProximityTracker::new();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(16));
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(state) = app_ptr.try_state::<AppState>() {
                    settings_window::observe(&app_ptr, &state);
                    sync_cursor_hit_test(&app_ptr, &state);
                    let fs = state.fullscreen_active.load(Ordering::SeqCst);
                    if !settings_window::blocks_panel() {
                        proximity.tick(&app_ptr, &state, fs);
                    }
                }
            }));
        }
    });

    // Medium loop (~250ms) for media, clipboard, downloads, foreground/fullscreen & input indicators
    let app_med = app.clone();
    std::thread::spawn(move || {
        let mut prev_clip_seq = clipboard_seq();
        let mut prev_caps = false;
        let mut prev_layout = String::new();
        let mut prev_fs = false;
        let mut prev_desktop = false;
        let mut prev_shy = false;
        let mut prev_keep = false;
        let mut prev_vdesk = Value::Null;
        let mut was_asleep = false;
        let mut med_tick = 0u64;

        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            med_tick += 1;

            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if was_asleep || med_tick % 2 == 0 {
                    let asleep = last_input_idle_ms() >= 300_000;
                    if asleep != was_asleep {
                        was_asleep = asleep;
                        let _ = app_med.emit("mascot:sleep", asleep);
                    }
                }
                let (caps, layout) = read_input_indicators();
                if caps != prev_caps {
                    prev_caps = caps;
                    let _ = app_med.emit("input:caps", caps);
                }
                if layout != prev_layout {
                    let initial = prev_layout.is_empty();
                    prev_layout = layout.clone();
                    let _ = app_med.emit("input:lang", &layout);
                    if !initial {
                        let _ = app_med.emit("input:layout", &layout);
                    }
                }

                if med_tick % 2 == 0 {
                    let vdesk = read_virtual_desktop();
                    if vdesk != prev_vdesk {
                        prev_vdesk = vdesk.clone();
                        let _ = app_med.emit("desktop:virtual", vdesk);
                    }
                    if let Some(state) = app_med.try_state::<AppState>() {
                        let (is_self, fg_exe, fg_top, on_desktop) = foreground_app_info();
                        if !is_self {
                            if on_desktop != prev_desktop {
                                prev_desktop = on_desktop;
                                let _ = app_med.emit("island:desktop", on_desktop);
                            }
                            let (hide_apps, keep_apps, hide_only_under, island_bottom_css, scale_pct) = {
                                let s = state.settings.lock();
                                let lr = state.last_rect.lock().current;
                                (
                                    s.hide_for_apps.clone(),
                                    s.keep_for_apps.clone(),
                                    s.hide_only_under,
                                    lr.1 + lr.3,
                                    s.scale,
                                )
                            };
                            let dpi = app_med
                                .get_webview_window("island")
                                .and_then(|w| w.scale_factor().ok())
                                .unwrap_or(1.0);
                            let island_bottom_phys =
                                ((island_bottom_css * (scale_pct / 100.0).clamp(0.8, 2.0) * dpi) as i32)
                                    .max(60);

                            let keep = fg_exe
                                .as_deref()
                                .map(|e| exe_matches_list(&keep_apps, e))
                                .unwrap_or(false);
                            if keep != prev_keep {
                                prev_keep = keep;
                                let _ = app_med.emit("island:keep", keep);
                            }

                            let matches_hide = fg_exe
                                .as_deref()
                                .map(|e| exe_matches_list(&hide_apps, e))
                                .unwrap_or(false);
                            let shy = matches_hide
                                && (!hide_only_under
                                    || fg_top.map(|t| t <= island_bottom_phys).unwrap_or(true));
                            if shy != prev_shy {
                                prev_shy = shy;
                                let _ = app_med.emit("island:shy", shy);
                            }
                        }
                    }

                    let fs = is_foreground_fullscreen();
                    if fs != prev_fs {
                        prev_fs = fs;
                        if let Some(state) = app_med.try_state::<AppState>() {
                            state.fullscreen_active.store(fs, Ordering::SeqCst);
                        }
                        crate::hotkeys::set_fullscreen_active(&app_med, fs);
                        let _ = app_med.emit("fullscreen", fs);
                        if let Some(state) = app_med.try_state::<AppState>() {
                            let s = state.settings.lock().clone();
                            sync_snow_window(&app_med, &s);
                        }
                    }
                }

                crate::media::poll_media_tick(&app_med);

                let cur_seq = clipboard_seq();
                if cur_seq != prev_clip_seq {
                    prev_clip_seq = cur_seq;
                    if let Some(state) = app_med.try_state::<AppState>() {
                        let suppressed = state.clip_suppress_seq.swap(0, Ordering::SeqCst);
                        if suppressed == 0 || suppressed != cur_seq as u64 {
                            let (_, fg_exe, _, _) = foreground_app_info();
                            if let Ok(mut cb) = arboard::Clipboard::new() {
                                if let Ok(txt) = cb.get_text() {
                                    if let Some(item) = state.add_clip_text(&txt, fg_exe.as_deref()) {
                                        let _ = app_med.emit(
                                            "clipboard:new",
                                            json!({ "clip": item, "own": false, "again": false }),
                                        );
                                    }
                                } else if let Ok(img) = cb.get_image() {
                                    let excluded = fg_exe
                                        .as_deref()
                                        .map(|ex| {
                                            let s = state.settings.lock();
                                            exe_matches_list(&s.clip_excluded_apps, ex)
                                        })
                                        .unwrap_or(false);
                                    if !excluded {
                                        if let Some(item) =
                                            encode_clip_image_png(&state, img, fg_exe.as_deref())
                                        {
                                            let _ = app_med.emit(
                                                "clipboard:new",
                                                json!({ "clip": item, "own": false, "again": false }),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                crate::downloads::poll_downloads_tick(&app_med);
            }));
        }
    });

    // Slow telemetry loop (~2s) for privacy, system load, battery, Bluetooth, OBS, notifications & weather
    std::thread::spawn(move || {
        let mut prev_batt = Value::Null;
        let mut prev_bt: Vec<Value> = Vec::new();
        let mut bt_seeded = false;
        let mut prev_obs = Value::Null;
        let mut wpn_last_id = 0i64;
        let mut wpn_init = false;
        let mut tick = 0u64;

        loop {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let priv_state = crate::privacy::current_privacy_state();
                let _ = app.emit("privacy:update", priv_state);
                let load = crate::controls::read_system_load();
                let _ = app.emit("system:load", load);
                let batt = crate::controls::read_battery_status();
                if batt != prev_batt {
                    prev_batt = batt.clone();
                    let _ = app.emit("power:update", batt);
                }

                if tick == 0 || tick % 5 == 0 {
                    let bt = crate::controls::read_bt_devices();
                    let low_thresh = app
                        .try_state::<AppState>()
                        .map(|st| st.settings.lock().device_battery_low as u64)
                        .unwrap_or(20);
                    if bt != prev_bt {
                        if bt_seeded {
                            for dev in &bt {
                                let id = dev.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                let conn = dev.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
                                let bat = dev.get("battery").and_then(|v| v.as_u64());
                                let prev_dev = prev_bt
                                    .iter()
                                    .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(id));
                                let was_conn = prev_dev
                                    .and_then(|p| p.get("connected"))
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                let prev_bat = prev_dev.and_then(|p| p.get("battery")).and_then(|v| v.as_u64());
                                if conn && !was_conn {
                                    let _ = app.emit("bt:came", dev);
                                } else if conn {
                                    if let Some(lvl) = bat {
                                        if lvl <= low_thresh && prev_bat.map(|p| p > low_thresh).unwrap_or(true) {
                                            let _ = app.emit("bt:low", dev);
                                        }
                                    }
                                }
                            }
                        }
                        bt_seeded = true;
                        prev_bt = bt.clone();
                        let _ = app.emit("bt:devices", json!(bt));
                    }
                }

                if let Some(st) = app.try_state::<AppState>() {
                    let (obs_enabled, obs_port) = {
                        let s = st.settings.lock();
                        (s.obs_status, s.obs_port)
                    };
                    if obs_enabled {
                        let obs_pass = st.kv_get("obs_password").unwrap_or_default();
                        let obs = crate::obs::query_obs_status(obs_port, &obs_pass);
                        if obs != prev_obs {
                            prev_obs = obs.clone();
                            let _ = app.emit("obs:state", obs);
                        }
                    } else if prev_obs != Value::Null {
                        prev_obs = Value::Null;
                        let _ = app.emit("obs:state", Value::Null);
                    }
                }

                poll_wpn_notifications(&app, &mut wpn_last_id, &mut wpn_init);

                // Weather: immediate (~1.5s) at boot, then every 20 minutes (600 ticks @ 2s)
                if tick == 1 || tick % 600 == 0 {
                    crate::commands::spawn_weather_refresh(app.clone());
                }
                crate::phone::tick_phone_heartbeat(&app);
            }));

            tick += 1;
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}
