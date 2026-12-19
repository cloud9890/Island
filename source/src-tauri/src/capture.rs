//! Module `src/capture.rs` — GDI screen/region capture, color picker, QR decoding, editor, and image upload.

use crate::{aux_windows, state::AppState};
use std::time::Duration;
use base64::Engine;
use image::{DynamicImage, RgbaImage};
use serde_json::{json, Value};
use std::borrow::Cow;
use tauri::{AppHandle, Emitter, Manager, State};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, ASFW_ANY, GWL_EXSTYLE, HWND_TOPMOST,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW,
};

pub fn capture_gdi_region(x: i32, y: i32, w: i32, h: i32) -> Result<RgbaImage, String> {
    let w = w.max(1);
    let h = h.max(1);
    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.0.is_null() {
            return Err("GetDC failed".into());
        }
        let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
        if hdc_mem.0.is_null() {
            ReleaseDC(None, hdc_screen);
            return Err("Could not create a screen capture context".into());
        }
        let hbm = CreateCompatibleBitmap(hdc_screen, w, h);
        if hbm.0.is_null() {
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(None, hdc_screen);
            return Err("Could not allocate a screen capture bitmap".into());
        }
        let old = SelectObject(hdc_mem, hbm.into());
        let ok = !old.0.is_null()
            && BitBlt(hdc_mem, 0, 0, w, h, Some(hdc_screen), x, y, SRCCOPY).is_ok();
        // GetDIBits requires the source bitmap to be deselected first.
        if !old.0.is_null() {
            let _ = SelectObject(hdc_mem, old);
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (w * h * 4) as usize];
        let rows = if ok {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                h as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else { 0 };

        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(None, hdc_screen);

        if !ok {
            return Err("BitBlt failed".into());
        }
        if rows != h {
            return Err(format!("Screen capture returned {rows} of {h} rows"));
        }
        // Convert BGRA -> RGBA
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        RgbaImage::from_raw(w as u32, h as u32, buf).ok_or_else(|| "Invalid image buffer".into())
    }
}

pub fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1920),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1080),
        )
    }
}

// The native window must stay hidden and click-through until the selector
// has registered its listeners. Both screenshots and recordings use this path.
pub(crate) async fn start_overlay(
    app: &AppHandle,
    bounds: (i32, i32, i32, i32),
    frame: Option<RgbaImage>,
    mut payload: Value,
) -> Result<(), String> {
    aux_windows::OVERLAY.run(app, true, move |app, window| {
        let state = app.state::<AppState>();
        let token = AppState::gen_token();
        {
            let mut active = state.overlay_token.lock();
            if active.is_some() {
                return Err("A selection is already in progress".into());
            }
            *active = Some(token.clone());
        }
        *state.overlay_frame.lock() = frame.map(|img| (bounds.0, bounds.1, img));
        payload["token"] = json!(token);
        if let Err(err) = show_overlay_focused(app, window, bounds)
            .and_then(|_| app.emit_to("overlay", "overlay:start", payload))
        {
            cancel_overlay_from_close(app);
            return Err(err.to_string());
        }
        Ok(())
    }).await
}

fn show_overlay_focused(
    app_c: &AppHandle,
    ov: &tauri::WebviewWindow,
    (x, y, w, h): (i32, i32, i32, i32),
) -> tauri::Result<()> {
    let _ = ov.set_ignore_cursor_events(false);
    let _ = ov.set_focusable(true);
    let _ = ov.set_position(tauri::PhysicalPosition::new(x, y));
    let _ = ov.set_size(tauri::PhysicalSize::new(w.max(1) as u32, h.max(1) as u32));
    if let Ok(hwnd) = ov.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = crate::win::compute_overlay_ex_style(ex, true);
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
                SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
            );
        }
    }
    ov.show()?;
    if let Some(wv) = app_c.get_webview("overlay") {
        let _ = wv.show();
    }
    if let Ok(hwnd) = ov.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0);
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.0.is_null() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let attached = fg_tid != 0
                && fg_tid != cur_tid
                && AttachThreadInput(fg_tid, cur_tid, true).as_bool();
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetActiveWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            if attached {
                let _ = AttachThreadInput(fg_tid, cur_tid, false);
            }
        }
    }
    ov.set_focus()
}

pub(crate) fn hide_overlay_reset(app: &AppHandle) {
    let enforce_inactive_style = |app_c: &AppHandle| {
        if let Some(ov) = app_c.get_webview_window("overlay") {
            if let Some(wv) = app_c.get_webview("overlay") {
                let _ = wv.hide();
            }
            if let Ok(hwnd) = ov.hwnd() {
                unsafe {
                    let hwnd = HWND(hwnd.0);
                    if IsWindowVisible(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    let next = crate::win::compute_overlay_ex_style(ex, false);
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
    };
    let apply_now = move |app_c: &AppHandle| {
        if app_c.state::<AppState>().overlay_token.lock().is_some() {
            return;
        }
        let _ = app_c.emit_to("overlay", "overlay:leave", Value::Null);
        if let Some(ov) = app_c.get_webview_window("overlay") {
            let _ = ov.set_ignore_cursor_events(true);
            let _ = ov.set_focusable(false);
            let _ = ov.hide();
        }
        enforce_inactive_style(app_c);
        aux_windows::OVERLAY.release_when_idle(app_c, Duration::from_secs(15));
        let app_post = app_c.clone();
        let _ = app_c.run_on_main_thread(move || {
            let still_inactive = app_post
                .try_state::<AppState>()
                .map(|s| s.overlay_token.lock().is_none())
                .unwrap_or(true);
            if still_inactive {
                enforce_inactive_style(&app_post);
            }
        });
    };

    if crate::hotkeys::is_main_thread() {
        apply_now(app);
    } else {
        let app_c = app.clone();
        let _ = app.run_on_main_thread(move || apply_now(&app_c));
    }
}

pub fn cancel_overlay_from_close(app: &AppHandle) {
    if let Some(st) = app.try_state::<AppState>() {
        *st.overlay_token.lock() = None;
        *st.overlay_frame.lock() = None;
    }
    hide_overlay_reset(app);
}

fn save_capture_png(state: &AppState, img: &RgbaImage, copy_clip: bool) -> Result<String, String> {
    let dir = state.effective_screenshot_dir();
    let path = dir.join(format!("island_{}.png", AppState::now_ms()));
    img.save(&path).map_err(|e| e.to_string())?;
    if copy_clip {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if cb
                .set_image(arboard::ImageData {
                    width: img.width() as usize,
                    height: img.height() as usize,
                    bytes: Cow::Borrowed(img.as_raw()),
                })
                .is_ok()
            {
                state
                    .clip_suppress_seq
                    .store(crate::win::clipboard_seq() as u64, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
    Ok(path.to_string_lossy().to_string())
}

fn record_own_clip_image(app: &AppHandle, state: &AppState, path: &str, img: &RgbaImage, thumb: &Value) {
    let thumb_opt = thumb.as_str();
    if let Some(item) = state.add_clip_image(path, img.width(), img.height(), thumb_opt, Some("Notch Island")) {
        let _ = app.emit(
            "clipboard:new",
            json!({ "clip": item, "own": true, "again": false }),
        );
    }
}

fn record_own_clip_text(app: &AppHandle, state: &AppState, text: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if cb.set_text(text.to_string()).is_ok() {
            state
                .clip_suppress_seq
                .store(crate::win::clipboard_seq() as u64, std::sync::atomic::Ordering::SeqCst);
        }
    }
    if let Some(item) = state.add_clip_text(text, Some("Notch Island")) {
        let _ = app.emit(
            "clipboard:new",
            json!({ "clip": item, "own": true, "again": false }),
        );
    }
}

fn make_thumb_data_url(img: &RgbaImage) -> Value {
    let thumb = DynamicImage::ImageRgba8(img.clone()).thumbnail(220, 140);
    let mut buf = Vec::new();
    let rgb = thumb.to_rgb8();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85);
    if enc.encode_image(&rgb).is_ok() {
        json!(format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&buf)
        ))
    } else {
        Value::Null
    }
}

fn norm_point(v: f64, origin: i32, span: i32) -> i32 {
    if (0.0..=1.0001).contains(&v) {
        origin + (v.clamp(0.0, 1.0) * (span.max(1) - 1) as f64).round() as i32
    } else {
        v.round() as i32
    }
}

fn norm_span(v: f64, span: i32) -> i32 {
    if (0.0..=1.0001).contains(&v) {
        (v.clamp(0.0, 1.0) * span as f64).round() as i32
    } else {
        v.round() as i32
    }
}

#[tauri::command]
pub async fn picker_size() -> Result<Value, String> {
    let (_x, _y, w, h) = virtual_screen_bounds();
    Ok(json!([w, h]))
}

#[tauri::command]
pub async fn capture_start(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: Option<String>,
) -> Result<Value, String> {
    let m = mode.unwrap_or_else(|| "area".into());
    state.log(&format!("IPC capture_start(mode={})", m));
    let (x, y, w, h) = virtual_screen_bounds();
    if m == "screen" {
        let img = capture_gdi_region(x, y, w, h)?;
        let path = save_capture_png(&state, &img, true)?;
        let thumb = make_thumb_data_url(&img);
        record_own_clip_image(&app, &state, &path, &img, &thumb);
        let res = json!({
            "kind": "screenshot",
            "mode": "screen",
            "path": path,
            "thumb": thumb,
            "width": w,
            "height": h,
            "moved": false
        });
        state.log(&format!("emit capture:done (screen): {}", path));
        let _ = app.emit("capture:done", res.clone());
        return Ok(res);
    }

    if state.overlay_token.lock().is_some() {
        return Err("A selection is already in progress".into());
    }
    let captured = capture_gdi_region(x, y, w, h).ok();
    let frame_url = captured.as_ref().and_then(|img| {
        let mut buf = Vec::new();
        if m == "color" {
            let enc = image::codecs::png::PngEncoder::new_with_quality(
                &mut buf,
                image::codecs::png::CompressionType::Fast,
                image::codecs::png::FilterType::NoFilter,
            );
            use image::ImageEncoder as _;
            if enc
                .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
                .is_ok()
            {
                return Some(format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&buf)
                ));
            }
        }
        let rgb = image::buffer::ConvertBuffer::<image::RgbImage>::convert(img);
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 92);
        if enc.encode_image(&rgb).is_ok() {
            Some(format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&buf)
            ))
        } else {
            None
        }
    });
    if m == "ask" && frame_url.is_none() {
        return Err("Could not capture the screen. Try again.".into());
    }
    start_overlay(
        &app, (x, y, w, h), captured,
        json!({ "mode": m, "frame": frame_url, "below": 0.04 }),
    ).await?;
    Ok(json!({ "started": true, "mode": m }))
}

#[tauri::command]
pub async fn capture_region(
    app: AppHandle,
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    mode: Option<String>,
) -> Result<Value, String> {
    capture_region_impl(app, state, x, y, w, h, mode, None).await
}

// Use the exact frame that was shown in the selector. Never recapture a changed
// desktop or substitute the entire screen for a missing or invalid selection.
fn question_image(frame: &RgbaImage, rect: [Option<f64>; 4]) -> Result<String, String> {
    let invalid = "Drag to select an area of the screen.";
    let [Some(x), Some(y), Some(w), Some(h)] = rect else {
        return Err(invalid.into());
    };
    if ![x, y, w, h].iter().all(|v| (0.0..=1.0).contains(v))
        || x + w > 1.000001 || y + h > 1.000001
    {
        return Err(invalid.into());
    }
    let px = |fraction: f64, size: u32| (fraction * size as f64).round() as u32;
    let left = px(x, frame.width());
    let top = px(y, frame.height());
    let width = px((x + w).min(1.0), frame.width()) - left;
    let height = px((y + h).min(1.0), frame.height()) - top;
    if width < 4 || height < 4 {
        return Err(invalid.into());
    }
    let crop = image::imageops::crop_imm(frame, left, top, width, height).to_image();
    let mut image = DynamicImage::ImageRgba8(crop);
    if width.max(height) > 2048 {
        image = image.thumbnail(2048, 2048);
    }
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 92)
        .encode_image(&image.to_rgb8())
        .map_err(|err| err.to_string())?;
    Ok(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

async fn capture_region_impl(
    app: AppHandle,
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    mode: Option<String>,
    drawing: Option<Value>,
) -> Result<Value, String> {
    *state.overlay_token.lock() = None;
    hide_overlay_reset(&app);
    if mode.as_deref() == Some("ask") {
        let cached = state.overlay_frame.lock().take();
        let result = cached
            .ok_or_else(|| "Screen selection expired. Try again.".to_string())
            .and_then(|(_, _, frame)| question_image(&frame, [x, y, w, h]));
        let result = match result {
            Ok(url) => crate::settings_window::request_panel(&app).await.and_then(|()| {
                app.emit_to("island", "capture:question", url).map_err(|e| e.to_string())
            }),
            Err(err) => Err(err),
        };
        if let Err(message) = result {
            let _ = app.emit_to("island", "capture:error", &message);
            return Err(message);
        }
        return Ok(json!({ "kind": "ask" }));
    }
    let (vx, vy, vw, vh) = virtual_screen_bounds();
    let nx = x.unwrap_or(0.0);
    let ny = y.unwrap_or(0.0);
    let nw = w.unwrap_or(1.0);
    let nh = h.unwrap_or(1.0);
    let rx = if (0.0..=1.0001).contains(&nx) && (0.0..=1.0001).contains(&nw) {
        vx + (nx.clamp(0.0, 1.0) * vw as f64).round() as i32
    } else {
        nx.round() as i32
    };
    let ry = if (0.0..=1.0001).contains(&ny) && (0.0..=1.0001).contains(&nh) {
        vy + (ny.clamp(0.0, 1.0) * vh as f64).round() as i32
    } else {
        ny.round() as i32
    };
    let rw = norm_span(nw, vw).max(1);
    let rh = norm_span(nh, vh).max(1);

    let cached = state.overlay_frame.lock().take();
    let mut img = if let Some((fx, fy, full)) = cached {
        let cx = (rx - fx).clamp(0, (full.width() as i32 - 1).max(0)) as u32;
        let cy = (ry - fy).clamp(0, (full.height() as i32 - 1).max(0)) as u32;
        let cw = (rw as u32).min(full.width().saturating_sub(cx)).max(1);
        let ch = (rh as u32).min(full.height().saturating_sub(cy)).max(1);
        image::imageops::crop_imm(&full, cx, cy, cw, ch).to_image()
    } else {
        capture_gdi_region(rx, ry, rw, rh)?
    };

    if let Some(Value::String(data_url)) = drawing {
        let b64 = data_url.split_once(',').map(|(_, b)| b).unwrap_or(&data_url);
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
            if let Ok(overlay_img) = image::load_from_memory(&bytes) {
                let resized = overlay_img
                    .resize_exact(img.width(), img.height(), image::imageops::FilterType::Triangle)
                    .to_rgba8();
                image::imageops::overlay(&mut img, &resized, 0, 0);
            }
        }
    }

    let m = mode.unwrap_or_else(|| "area".into());
    state.log(&format!("IPC capture_region(mode={}, {}x{} at {},{})", m, img.width(), img.height(), rx, ry));

    if m == "qr" {
        let luma = DynamicImage::ImageRgba8(img.clone()).to_luma8();
        let mut prepared = rqrr::PreparedImage::prepare(luma);
        let grids = prepared.detect_grids();
        let mut texts = Vec::new();
        for g in grids {
            if let Ok((_, content)) = g.decode() {
                texts.push(content);
            }
        }
        let text = texts.join("\n");
        let url = text.starts_with("http://") || text.starts_with("https://");
        if !text.is_empty() {
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(text.clone());
            }
        }
        let res = json!({ "kind": "qr", "mode": "qr", "text": text, "url": url, "qr": texts });
        let _ = app.emit("capture:done", res.clone());
        return Ok(res);
    }

    if m == "ocr" {
        let ocr_img = img;
        let res = tokio::task::spawn_blocking(move || crate::ocr::run_winrt_ocr_on_rgba(&ocr_img))
            .await
            .map_err(|e| e.to_string())?;
        match res {
            Err(e) => {
                let _ = app.emit("capture:error", e.clone());
                return Err(e);
            }
            Ok(text) => {
                if text.trim().is_empty() {
                    let msg = "No text was found on the screenshot";
                    let _ = app.emit("capture:error", msg);
                    return Ok(json!({ "kind": "error", "mode": "ocr", "text": "" }));
                }
                record_own_clip_text(&app, &state, &text);
                let out = json!({ "kind": "ocr", "mode": "ocr", "text": text });
                let _ = app.emit("capture:done", out.clone());
                return Ok(out);
            }
        }
    }

    let path = save_capture_png(&state, &img, true)?;
    let thumb = make_thumb_data_url(&img);
    record_own_clip_image(&app, &state, &path, &img, &thumb);

    let res = json!({
        "kind": "screenshot",
        "mode": m,
        "path": path,
        "thumb": thumb,
        "width": img.width(),
        "height": img.height(),
        "moved": false
    });
    let _ = app.emit("capture:done", res.clone());
    Ok(res)
}

#[tauri::command]
pub async fn capture_region_drawn(
    app: AppHandle,
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    drawing: Option<Value>,
) -> Result<Value, String> {
    capture_region_impl(app, state, x, y, w, h, Some("area".into()), drawing).await
}

#[tauri::command]
pub async fn capture_cancel(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    *state.overlay_token.lock() = None;
    *state.overlay_frame.lock() = None;
    hide_overlay_reset(&app);
    Ok(true)
}

#[tauri::command]
pub async fn overlay_left(
    app: AppHandle,
    state: State<'_, AppState>,
    token: Option<String>,
) -> Result<bool, String> {
    let matched = {
        let mut guard = state.overlay_token.lock();
        if guard.is_some() && *guard == token {
            *guard = None;
            true
        } else {
            false
        }
    };
    if matched {
        *state.overlay_frame.lock() = None;
        hide_overlay_reset(&app);
    }
    Ok(true)
}

#[tauri::command]
pub async fn prtsc_taken() -> Result<bool, String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(r"Control Panel\Keyboard") {
        let val: u32 = key.get_value("PrintScreenKeyForSnippingEnabled").unwrap_or(0);
        return Ok(val != 0);
    }
    Ok(false)
}

#[tauri::command]
pub async fn color_patch(
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
    radius: Option<i32>,
) -> Result<Value, String> {
    let r = radius.unwrap_or(5).clamp(1, 16);
    let size = r * 2 + 1;
    let (vx, vy, vw, vh) = virtual_screen_bounds();
    let nx = x.unwrap_or(0.5);
    let ny = y.unwrap_or(0.5);

    if let Some((fx, fy, ref full)) = *state.overlay_frame.lock() {
        let fw = full.width() as i32;
        let fh = full.height() as i32;
        let px = norm_point(nx, vx, vw) - fx;
        let py = norm_point(ny, vy, vh) - fy;
        let mut pixels: Vec<u32> = Vec::with_capacity((size * size) as usize);
        for dy in -r..=r {
            let sy = (py + dy).clamp(0, (fh - 1).max(0)) as u32;
            for dx in -r..=r {
                let sx = (px + dx).clamp(0, (fw - 1).max(0)) as u32;
                let p = full.get_pixel(sx, sy);
                pixels.push(((p[0] as u32) << 16) | ((p[1] as u32) << 8) | (p[2] as u32));
            }
        }
        return Ok(json!(pixels));
    }

    let cx = norm_point(nx, vx, vw);
    let cy = norm_point(ny, vy, vh);
    let img = capture_gdi_region(cx - r, cy - r, size, size)?;
    let mut pixels: Vec<u32> = Vec::with_capacity((size * size) as usize);
    for p in img.pixels() {
        pixels.push(((p[0] as u32) << 16) | ((p[1] as u32) << 8) | (p[2] as u32));
    }
    Ok(json!(pixels))
}

#[tauri::command]
pub async fn color_pick(
    app: AppHandle,
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<Value, String> {
    *state.overlay_token.lock() = None;
    hide_overlay_reset(&app);
    let (vx, vy, vw, vh) = virtual_screen_bounds();
    let nx = x.unwrap_or(0.5);
    let ny = y.unwrap_or(0.5);
    let cx = norm_point(nx, vx, vw);
    let cy = norm_point(ny, vy, vh);

    let cached = state.overlay_frame.lock().take();
    let p = if let Some((fx, fy, full)) = cached {
        let sx = (cx - fx).clamp(0, (full.width() as i32 - 1).max(0)) as u32;
        let sy = (cy - fy).clamp(0, (full.height() as i32 - 1).max(0)) as u32;
        *full.get_pixel(sx, sy)
    } else {
        let img = capture_gdi_region(cx, cy, 1, 1)?;
        *img.get_pixel(0, 0)
    };

    let hex = format!("#{:02X}{:02X}{:02X}", p[0], p[1], p[2]);
    record_own_clip_text(&app, &state, &hex);
    let mut hist: Vec<String> = state
        .kv_get("color_history")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    hist.retain(|h| h != &hex);
    hist.insert(0, hex.clone());
    hist.truncate(24);
    let _ = state.kv_set("color_history", &serde_json::to_string(&hist).unwrap_or_default());
    let payload = json!({
        "kind": "color",
        "hex": hex,
        "rgb": [p[0], p[1], p[2]],
        "history": hist
    });
    let _ = app.emit("capture:done", payload);
    Ok(json!({ "hex": hex, "r": p[0], "g": p[1], "b": p[2] }))
}

#[tauri::command]
pub async fn color_history(state: State<'_, AppState>) -> Result<Value, String> {
    let hist: Vec<String> = state
        .kv_get("color_history")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(json!(hist))
}

#[tauri::command]
pub async fn editor_open(
    app: AppHandle,
    path: Option<String>,
) -> Result<bool, String> {
    let path = path.ok_or("Missing screenshot path")?;
    aux_windows::EDITOR.run(&app, true, move |app, _| {
        let state = app.state::<AppState>();
        if state.editor_image_path.lock().is_none() {
            *state.editor_image_path.lock() = Some(path);
            if let Err(err) = app.emit_to("editor", "editor:load", ()) {
                close_editor(app);
                return Err(err.to_string());
            }
        }
        crate::win::show_managed_window(app, "editor");
        Ok(())
    }).await?;
    Ok(true)
}

pub(crate) fn close_editor(app: &AppHandle) {
    *app.state::<AppState>().editor_image_path.lock() = None;
    crate::win::hide_managed_window(app, "editor");
    aux_windows::EDITOR.release_when_idle(app, Duration::ZERO);
}

#[tauri::command]
pub async fn editor_image(state: State<'_, AppState>) -> Result<Value, String> {
    let Some(p) = state.editor_image_path.lock().clone() else {
        return Ok(Value::Null);
    };
    let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(json!(format!("data:image/png;base64,{}", b64)))
}

#[tauri::command]
pub async fn editor_save(
    app: AppHandle,
    state: State<'_, AppState>,
    data_url: Option<String>,
    copy: Option<bool>,
) -> Result<Value, String> {
    let raw = data_url.unwrap_or_default();
    let b64 = raw.split_once(',').map(|(_, b)| b).unwrap_or(&raw);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let copy_clip = copy.unwrap_or(true);
    let path = save_capture_png(&state, &img, copy_clip)?;
    if copy_clip {
        let thumb = make_thumb_data_url(&img);
        record_own_clip_image(&app, &state, &path, &img, &thumb);
    }
    Ok(json!({ "path": path }))
}

#[tauri::command]
pub async fn upload_image(state: State<'_, AppState>, path: Option<String>) -> Result<Value, String> {
    let p = path.ok_or("missing path")?;
    let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let service = state.settings.lock().upload_service.clone();
    let api_key = state.kv_get("upload_api_key").unwrap_or_default();
    if api_key.trim().is_empty() {
        return Err("Upload API key is not configured in settings".into());
    }
    let client = reqwest::Client::new();
    if service == "imgur" {
        let resp = client
            .post("https://api.imgur.com/3/image")
            .header("Authorization", format!("Client-ID {}", api_key))
            .form(&[("image", b64)])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let j: Value = resp.json().await.map_err(|e| e.to_string())?;
        let url = j
            .pointer("/data/link")
            .and_then(|v| v.as_str())
            .ok_or("Imgur upload failed")?
            .to_string();
        return Ok(json!({ "url": url }));
    }
    let resp = client
        .post("https://api.imgbb.com/1/upload")
        .form(&[("key", api_key), ("image", b64)])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let j: Value = resp.json().await.map_err(|e| e.to_string())?;
    let url = j
        .pointer("/data/url")
        .and_then(|v| v.as_str())
        .ok_or("ImgBB upload failed")?
        .to_string();
    Ok(json!({ "url": url }))
}

#[cfg(test)]
mod question_tests {
    use super::*;

    #[test]
    fn question_rejects_missing_small_or_invalid_rectangles() {
        let image = RgbaImage::new(100, 100);
        for rect in [
            [None; 4],
            [Some(0.0), Some(0.0), Some(0.01), Some(1.0)],
            [Some(0.0), Some(-0.1), Some(0.2), Some(0.2)],
            [Some(0.5), Some(0.1), Some(0.8), Some(0.2)],
            [Some(f64::NAN), Some(0.1), Some(0.2), Some(0.2)],
        ] {
            assert!(question_image(&image, rect).is_err());
        }
    }

    #[test]
    fn question_encodes_only_selected_pixels_and_bounds_large_images() {
        let frame = RgbaImage::from_fn(128, 64, |x, y| {
            if (32..96).contains(&x) && y >= 32 {
                image::Rgba([0, 255, 0, 255])
            } else {
                image::Rgba([255, 0, 0, 255])
            }
        });
        let decode = |frame, rect| {
            let url = question_image(frame, rect).unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(url.strip_prefix("data:image/jpeg;base64,").unwrap())
                .unwrap();
            image::load_from_memory(&bytes).unwrap().to_rgb8()
        };
        let selected = decode(&frame, [0.25, 0.5, 0.5, 0.5].map(Some));
        assert_eq!(selected.dimensions(), (64, 32));
        assert!(selected.pixels().all(|p| p[1] > 250 && p[0] < 5));
        let wide = decode(&RgbaImage::new(4096, 128), [0.0, 0.0, 1.0, 1.0].map(Some));
        assert_eq!(wide.dimensions(), (2048, 64));
    }
}
