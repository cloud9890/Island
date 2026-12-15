//! Screen-region recording with explicit encoder errors and serialized session teardown.
use crate::state::AppState;
use serde_json::{json, Value};
use std::fs::File;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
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
    let (format, sound) = {
        let settings = state.settings.lock();
        (settings.record_format.clone(), settings.recording_sound.clone())
    };
    crate::capture::show_overlay_focused(&app, x, y, w, h);
    let _ = app.emit(
        "overlay:start",
        json!({ "mode": "record", "token": token, "frame": Value::Null, "below": 0,
            "format": format, "sound": sound }),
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
                // Quantize the two boundaries together so 30 fps alternates 3 and 4 ticks.
                let ticks = |t: i64| (t + 50_000) / 100_000;
                frame.delay =
                    (ticks(time + duration) - ticks(time)).clamp(2, u16::MAX as i64) as u16;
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

// The overlay sends fractions of the entire virtual desktop. Round the two
// edges independently so neighboring selections agree on their shared edge.
fn region_axis(start: f64, size: f64, origin: i32, extent: i32) -> Result<(i32, i32), String> {
    if !start.is_finite() || !size.is_finite() || size <= 0.0 || extent <= 0 {
        return Err("Invalid recording region".into());
    }
    let (position, length) = if size <= 1.0 {
        if start < 0.0 || start + size > 1.000001 {
            return Err("Recording region is outside the screen".into());
        }
        let pixel = |v: f64| (v * f64::from(extent)).round() as i32;
        let left = pixel(start);
        (origin + left, pixel((start + size).min(1.0)) - left)
    } else {
        // Absolute coordinates can be negative on a secondary display.
        (start.round() as i32, size.round() as i32)
    };
    if position < origin
        || i64::from(position) + i64::from(length) > i64::from(origin) + i64::from(extent)
    {
        return Err("Recording region is outside the screen".into());
    }
    Ok((position, length))
}

fn record_frames(
    encoder: &mut Encoder,
    mut sound: Option<crate::record_audio::RecordingAudio>,
    area: (i32, i32, i32, i32),
    fps: u32,
    stop: &Receiver<Instant>,
    clock: Instant,
) -> Result<Duration, String> {
    let (x, y, w, h) = area;
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let ticks =
        |instant: Instant| (instant.saturating_duration_since(clock).as_nanos() / 100) as i64;
    let capture = || crate::capture::capture_gdi_region(x, y, w, h).map(|image| image.into_raw());
    let mut pixels = capture()?;
    let mut time = 0;
    let mut deadline = clock + interval;
    loop {
        // Keep one frame pending until its actual end is known. Encoding can
        // take longer than a frame interval, especially for large GIFs.
        let remaining = deadline.saturating_duration_since(Instant::now());
        let end = match stop.recv_timeout(remaining) {
            Ok(stopped) => Some(stopped),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err("Recording interrupted".into()),
        };
        if let Some(stopped) = end {
            if let (Encoder::Mp4(writer), Some(audio)) = (&*encoder, &mut sound) {
                audio.write(writer, ticks(stopped), true)?;
            }
            encoder.frame(w, h, &mut pixels, time, (ticks(stopped) - time).max(1))?;
            return Ok(stopped.saturating_duration_since(clock));
        }
        let next = Instant::now();
        let next_time = ticks(next);
        let next_pixels = capture()?;
        encoder.frame(w, h, &mut pixels, time, next_time - time)?;
        if let (Encoder::Mp4(writer), Some(audio)) = (&*encoder, &mut sound) {
            audio.write(writer, next_time, false)?;
        }
        pixels = next_pixels;
        time = next_time;
        // Skip missed slots rather than capturing a burst of near-identical frames.
        deadline += interval;
        if deadline <= next
            || (matches!(encoder, Encoder::Gif(_))
                && deadline.duration_since(next) < Duration::from_millis(20))
        {
            deadline = next + interval;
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
    let sound = if fmt == "gif" { "none".to_owned() } else { settings.recording_sound };
    if !matches!(sound.as_str(), "none" | "system" | "mic" | "both") {
        return Err("Select an audio source in recording settings.".into());
    }
    let (vx, vy, vw, vh) = crate::capture::virtual_screen_bounds();
    let (rx, rw) = region_axis(x.unwrap_or(0.0), w.unwrap_or(1.0), vx, vw)?;
    let (ry, rh) = region_axis(y.unwrap_or(0.0), h.unwrap_or(1.0), vy, vh)?;
    validate_region(rw, rh)?;
    let fps = settings
        .recording_fps
        .clamp(5, if fmt == "gif" { 50 } else { 60 });
    let requested_at = AppState::now_ms();
    let path = state.effective_recording_dir().join(format!(
        "island_rec_{}_{}.{}",
        requested_at,
        AppState::gen_token(),
        fmt
    ));
    let (signal, stop) = mpsc::channel();
    let mut slot = state.recording_stop.lock();
    if state.recording_active.load(Ordering::SeqCst) {
        return Ok(json!({ "alreadyRunning": true }));
    }
    *slot = Some(signal);
    state.recording_active.store(true, Ordering::SeqCst);
    let app_c = app.clone();
    let spawned = std::thread::Builder::new().name("island-recorder".into()).spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Duration, String> {
            crate::record_audio::ensure_per_monitor_dpi();
            let mut encoder = if sound == "none" {
                Encoder::new(&path, &fmt, rw, rh, fps, &settings.recording_quality)?
            } else {
                let writer = crate::mp4::Mp4::open(&path, rw as u32, rh as u32, fps,
                    settings.recording_quality == "high", true)
                    .map_err(|e| format!("Windows could not start MP4 with AAC audio. {e}"))?;
                Encoder::Mp4(writer)
            };
            if stop.try_recv().is_ok() {
                return Err("Recording stopped before its first frame".into());
            }
            // The MP4 writer owns COM. Stop and release WASAPI before finalizing it.
            let audio = if sound == "none" { None } else {
                Some(crate::record_audio::RecordingAudio::start(&sound)?)
            };
            let started_at = AppState::now_ms();
            let clock = Instant::now();
            let _ = app_c.emit("record:started", json!({ "startedAt": started_at, "format": fmt, "sound": sound }));
            let duration = record_frames(&mut encoder, audio, (rx, ry, rw, rh), fps, &stop, clock)?;
            encoder.finish()?;
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() == 0 { return Err("Recording is empty".into()); }
            Ok(duration)
        })).unwrap_or_else(|_| Err("Recording failed unexpectedly".into()));
        if let Some(st) = app_c.try_state::<AppState>() {
            let mut slot = st.recording_stop.lock();
            match result {
                Ok(duration) => { let _ = app_c.emit("record:done", json!({ "path": path, "format": fmt, "durationMs": duration.as_millis() as u64, "thumb": Value::Null, "width": rw, "height": rh })); }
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
    Ok(json!({ "started": true, "startedAt": requested_at }))
}

#[tauri::command]
pub async fn record_stop(state: State<'_, AppState>) -> Result<bool, String> {
    if let Some(signal) = state.recording_stop.lock().take() {
        let _ = signal.send(Instant::now());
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
