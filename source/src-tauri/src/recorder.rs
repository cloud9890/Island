//! Screen-region recording with explicit encoder errors and serialized session teardown.
use crate::state::AppState;
use serde_json::{json, Value};
use std::fs::File;
use std::path::Path;
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
pub async fn record_start(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    if state.recording_active.load(Ordering::SeqCst) {
        return Ok(json!({ "recording": true }));
    }
    let token = AppState::gen_token();
    *state.overlay_token.lock() = Some(token.clone());
    let (x, y, w, h) = crate::capture::virtual_screen_bounds();
    crate::capture::show_overlay_focused(&app, x, y, w, h);
    let _ = app.emit(
        "overlay:start",
        json!({ "mode": "record", "token": token, "frame": Value::Null, "below": 0 }),
    );
    Ok(json!({ "started": true }))
}

fn validate_region(w: i32, h: i32) -> Result<(), String> {
    if !(16..=8192).contains(&w)
        || !(16..=8192).contains(&h)
        || i64::from(w) * i64::from(h) > 32_000_000
    {
        return Err(
            "Recording region must be between 16 and 8192 pixels per side, at most 32 megapixels"
                .into(),
        );
    }
    Ok(())
}

enum Encoder {
    Gif(gif::Encoder<File>),
    Mp4(crate::mp4::Mp4),
}
impl Encoder {
    fn new(
        path: &Path,
        format: &str,
        w: i32,
        h: i32,
        fps: u32,
        quality: &str,
    ) -> Result<Self, String> {
        if format == "gif" {
            let file = File::options()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|e| e.to_string())?;
            let mut encoder =
                gif::Encoder::new(file, w as u16, h as u16, &[]).map_err(|e| e.to_string())?;
            encoder
                .set_repeat(gif::Repeat::Infinite)
                .map_err(|e| e.to_string())?;
            Ok(Self::Gif(encoder))
        } else {
            crate::mp4::Mp4::new(path, w as u32, h as u32, fps, quality == "high")
                .map(Self::Mp4)
                .map_err(|e| {
                    format!(
                        "Windows could not start the MP4 encoder. Try GIF or a smaller region. {e}"
                    )
                })
        }
    }
    fn frame(
        &mut self,
        w: i32,
        h: i32,
        pixels: &mut [u8],
        time: i64,
        duration: i64,
    ) -> Result<(), String> {
        match self {
            Self::Gif(enc) => {
                let mut frame = gif::Frame::from_rgba_speed(w as u16, h as u16, pixels, 10);
                frame.delay = ((duration + 50_000) / 100_000).clamp(2, u16::MAX as i64) as u16;
                enc.write_frame(&frame).map_err(|e| e.to_string())
            }
            Self::Mp4(enc) => enc
                .frame(pixels, time, duration)
                .map_err(|e| format!("MP4 encoding failed. {e}")),
        }
    }
    fn finish(self) -> Result<(), String> {
        match self {
            Self::Gif(enc) => enc
                .into_inner()
                .map_err(|e| e.to_string())?
                .sync_all()
                .map_err(|e| e.to_string()),
            Self::Mp4(enc) => enc
                .finish()
                .map_err(|e| format!("MP4 finalization failed. {e}")),
        }
    }
}

#[tauri::command]
pub async fn record_begin(
    app: AppHandle,
    state: State<'_, AppState>,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    format: Option<String>,
) -> Result<Value, String> {
    *state.overlay_token.lock() = None;
    *state.overlay_frame.lock() = None;
    crate::capture::hide_overlay_reset(&app);
    let result = begin(&app, &state, x, y, w, h, format);
    if let Err(message) = &result {
        let _ = app.emit("record:error", message);
    }
    result
}

fn begin(
    app: &AppHandle,
    state: &AppState,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    format: Option<String>,
) -> Result<Value, String> {
    let settings = state.settings.lock().clone();
    let fmt = format.unwrap_or(settings.record_format);
    if fmt != "gif" && fmt != "mp4" {
        return Err("Supported recording formats are GIF and MP4".into());
    }
    if fmt == "mp4" && settings.recording_sound != "none" {
        return Err("MP4 audio capture is not available in this build. Select No sound in recording settings.".into());
    }
    let (vx, vy, vw, vh) = crate::capture::virtual_screen_bounds();
    let (nx, ny, nw, nh) = (
        x.unwrap_or(0.0),
        y.unwrap_or(0.0),
        w.unwrap_or(1.0),
        h.unwrap_or(1.0),
    );
    if ![nx, ny, nw, nh].iter().all(|v| v.is_finite()) || nw <= 0.0 || nh <= 0.0 {
        return Err("Invalid recording region".into());
    }
    let rx = if nx <= 1.0001 && nw <= 1.0001 {
        vx + (nx.clamp(0.0, 1.0) * vw as f64).round() as i32
    } else {
        nx.round() as i32
    };
    let ry = if ny <= 1.0001 && nh <= 1.0001 {
        vy + (ny.clamp(0.0, 1.0) * vh as f64).round() as i32
    } else {
        ny.round() as i32
    };
    let rw = if nw <= 1.0001 {
        (nw * vw as f64).round() as i32
    } else {
        nw.round() as i32
    };
    let rh = if nh <= 1.0001 {
        (nh * vh as f64).round() as i32
    } else {
        nh.round() as i32
    };
    validate_region(rw, rh)?;
    if rx < vx
        || ry < vy
        || i64::from(rx) + i64::from(rw) > i64::from(vx) + i64::from(vw)
        || i64::from(ry) + i64::from(rh) > i64::from(vy) + i64::from(vh)
    {
        return Err("Recording region is outside the screen".into());
    }
    let fps = settings
        .recording_fps
        .clamp(5, if fmt == "gif" { 50 } else { 60 });
    let started_at = AppState::now_ms();
    let path = state.effective_recording_dir().join(format!(
        "island_rec_{}_{}.{}",
        started_at,
        AppState::gen_token(),
        fmt
    ));
    let stop = Arc::new(AtomicBool::new(false));
    let mut slot = state.recording_stop_flag.lock();
    if state.recording_active.load(Ordering::SeqCst) {
        return Ok(json!({ "alreadyRunning": true }));
    }
    *slot = Some(stop.clone());
    state.recording_active.store(true, Ordering::SeqCst);
    let app_c = app.clone();
    let spawned = std::thread::Builder::new().name("island-recorder".into()).spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
            crate::record_audio::ensure_per_monitor_dpi();
            let mut encoder = Encoder::new(&path, &fmt, rw, rh, fps, &settings.recording_quality)?;
            let interval = Duration::from_secs_f64(1.0 / fps as f64);
            let clock = Instant::now();
            let mut frames = 0;
            let _ = app_c.emit("record:started", json!({ "startedAt": started_at, "format": fmt }));
            while !stop.load(Ordering::SeqCst) {
                let frame_start = Instant::now();
                let time = (clock.elapsed().as_nanos() / 100) as i64;
                let mut pixels = crate::capture::capture_gdi_region(rx, ry, rw, rh)?.into_raw();
                encoder.frame(rw, rh, &mut pixels, time, 10_000_000 / i64::from(fps))?;
                frames += 1;
                if let Some(wait) = interval.checked_sub(frame_start.elapsed()) { std::thread::sleep(wait); }
            }
            if frames == 0 { return Err("Recording stopped before its first frame".into()); }
            encoder.finish()?;
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() == 0 { return Err("Recording is empty".into()); }
            Ok(())
        })).unwrap_or_else(|_| Err("Recording failed unexpectedly".into()));
        if let Some(st) = app_c.try_state::<AppState>() {
            let mut slot = st.recording_stop_flag.lock();
            match result {
                Ok(()) => { let _ = app_c.emit("record:done", json!({ "path": path, "format": fmt, "durationMs": AppState::now_ms().saturating_sub(started_at), "thumb": Value::Null, "width": rw, "height": rh })); }
                Err(message) => { let _ = std::fs::remove_file(&path); let _ = app_c.emit("record:error", message); }
            }
            *slot = None;
            st.recording_active.store(false, Ordering::SeqCst);
        }
    });
    if let Err(e) = spawned {
        *slot = None;
        state.recording_active.store(false, Ordering::SeqCst);
        return Err(format!("Cannot start recording worker: {e}"));
    }
    Ok(json!({ "started": true, "startedAt": started_at }))
}

#[tauri::command]
pub async fn record_stop(state: State<'_, AppState>) -> Result<bool, String> {
    if let Some(flag) = state.recording_stop_flag.lock().as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
    // The worker owns the active flag until the encoder is finalized and closed.
    Ok(true)
}

#[tauri::command]
pub async fn open_captures(
    state: State<'_, AppState>,
    kind: Option<String>,
) -> Result<bool, String> {
    let dir = match kind.as_deref() {
        Some("recording") | Some("recordings") => state.effective_recording_dir(),
        _ => state.effective_screenshot_dir(),
    };
    Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_sizes_and_finalizes_a_readable_gif() {
        assert!(validate_region(0, 100).is_err());
        assert!(validate_region(8192, 8192).is_err());
        assert!(validate_region(1920, 1080).is_ok());
        let path = std::env::temp_dir().join(format!("island-{}.gif", AppState::gen_token()));
        let mut encoder = Encoder::new(&path, "gif", 16, 16, 10, "normal").unwrap();
        encoder
            .frame(16, 16, &mut vec![255; 16 * 16 * 4], 0, 1_000_000)
            .unwrap();
        encoder.finish().unwrap();
        let mut decoder = gif::DecodeOptions::new()
            .read_info(File::open(&path).unwrap())
            .unwrap();
        assert_eq!(decoder.width(), 16);
        assert!(decoder.read_next_frame().unwrap().is_some());
        assert!(decoder.read_next_frame().unwrap().is_none());
        drop(decoder);
        std::fs::remove_file(&path).unwrap();
        assert!(Encoder::new(&path.join("missing"), "gif", 16, 16, 10, "normal").is_err());
    }
}
