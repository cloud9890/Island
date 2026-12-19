//! Screen-region recording with explicit encoder errors and serialized session teardown.
use crate::state::{AppState, Settings};
use serde_json::{json, Value};
use std::fs::File;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

enum RecordCommand {
    Pause(Instant),
    Resume,
    Stop(Instant),
}

pub struct RecordingControl {
    signal: mpsc::Sender<RecordCommand>,
    pub snapshot: Option<Value>,
}

fn effective_sound(settings: &Settings) -> Result<&'static str, String> {
    let (system, mic) = match settings.recording_sound.as_str() {
        "system" => (true, false),
        "mic" => (false, true),
        "both" => (true, true),
        "none" => (false, false),
        _ => return Err("Select an audio source in recording settings.".into()),
    };
    // Never open a device that the user has muted in recording settings.
    Ok(
        match (
            system && settings.recording_system_level > 0,
            mic && settings.recording_mic_level > 0,
        ) {
            (true, true) => "both",
            (true, false) => "system",
            (false, true) => "mic",
            (false, false) => "none",
        },
    )
}

#[tauri::command]
pub async fn record_start(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    if state.recording_active.load(Ordering::SeqCst) {
        return Ok(json!({ "recording": true }));
    }
    let (x, y, w, h) = crate::capture::virtual_screen_bounds();
    let (format, sound) = {
        let settings = state.settings.lock();
        (settings.record_format.clone(), effective_sound(&settings)?)
    };
    crate::capture::start_overlay(
        &app,
        (x, y, w, h),
        None,
        json!({ "mode": "record", "frame": Value::Null, "below": 0,
            "format": format, "sound": sound }),
    )
    .await?;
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
            crate::mp4::Mp4::open(path, w as u32, h as u32, fps, quality, false)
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
    commands: &Receiver<RecordCommand>,
    clock: Instant,
    offset: i64,
) -> Result<(bool, i64), String> {
    let (x, y, w, h) = area;
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let ticks = |instant: Instant| {
        offset + (instant.saturating_duration_since(clock).as_nanos() / 100) as i64
    };
    let capture = || crate::capture::capture_gdi_region(x, y, w, h).map(|image| image.into_raw());
    let mut pixels = capture()?;
    let mut time = offset;
    let mut deadline = clock + interval;
    loop {
        // Keep one frame pending until its actual end is known. Encoding can
        // take longer than a frame interval, especially for large GIFs.
        let remaining = deadline.saturating_duration_since(Instant::now());
        let end = match commands.recv_timeout(remaining) {
            Ok(RecordCommand::Stop(at)) => Some((false, at)),
            Ok(RecordCommand::Pause(at)) => Some((true, at)),
            Ok(RecordCommand::Resume) => continue,
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err("Recording interrupted".into()),
        };
        if let Some((paused, at)) = end {
            // Finish the pending frame at the control timestamp, even if
            // encoding took longer. Ensure at least one audio sample.
            let boundary = ticks(at).max(time + 1).max(offset + 209);
            if let (Encoder::Mp4(writer), Some(audio)) = (&*encoder, &mut sound) {
                audio.write(writer, boundary, true)?;
            }
            encoder.frame(w, h, &mut pixels, time, boundary - time)?;
            return Ok((paused, boundary));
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

struct Session<'a> {
    app: &'a AppHandle,
    commands: &'a Receiver<RecordCommand>,
    settings: &'a Settings,
    area: (i32, i32, i32, i32),
    format: &'a str,
    sound: &'a str,
    fps: u32,
}

impl Session<'_> {
    fn notify(&self, event: &str, offset: i64, paused: bool, error: Option<String>) -> bool {
        let info = json!({
            "startedAt": AppState::now_ms(), "elapsedMs": offset / 10_000,
            "format": self.format, "sound": self.sound, "paused": paused,
            "error": error,
        });
        let state = self.app.state::<AppState>();
        {
            let mut control = state.recording_control.lock();
            let Some(control) = control.as_mut() else {
                // Stop may arrive while Windows is opening an audio endpoint.
                return false;
            };
            control.snapshot = Some(info.clone());
        }
        let _ = self.app.emit(event, info);
        true
    }

    fn start_audio(
        &self,
        offset: i64,
    ) -> Result<Option<crate::record_audio::RecordingAudio>, String> {
        if self.sound == "none" {
            return Ok(None);
        }
        crate::record_audio::RecordingAudio::start(
            &self.settings.recording_sound,
            self.settings.recording_system_level,
            self.settings.recording_mic_level,
            offset,
        )
        .map(Some)
    }

    fn run(&self, encoder: &mut Encoder) -> Result<Duration, String> {
        let mut offset = 0;
        let mut audio = self.start_audio(offset)?;
        let mut clock = Instant::now();
        if !self.notify("record:started", offset, false, None) {
            return Err("Recording stopped before its first frame".into());
        }
        loop {
            // Each segment owns its capture buffers and audio endpoints.
            // The encoder stays open across all segments in this file.
            let (paused, end) = record_frames(
                encoder,
                audio,
                self.area,
                self.fps,
                self.commands,
                clock,
                offset,
            )?;
            offset = end;
            if !paused {
                break;
            }
            if !self.notify("record:state", offset, true, None) {
                break;
            }
            loop {
                match self.commands.recv().map_err(|_| "Recording interrupted")? {
                    RecordCommand::Pause(_) => continue,
                    RecordCommand::Stop(_) => return Ok(Duration::from_nanos(offset as u64 * 100)),
                    RecordCommand::Resume => match self.start_audio(offset) {
                        Ok(input) => {
                            audio = input;
                            clock = Instant::now();
                            if !self.notify("record:state", offset, false, None) {
                                return Ok(Duration::from_nanos(offset as u64 * 100));
                            }
                            break;
                        }
                        // Keep completed segments available for Stop if a
                        // selected audio device disappears during a pause.
                        Err(message) => {
                            self.notify("record:state", offset, true, Some(message));
                        }
                    },
                }
            }
        }
        Ok(Duration::from_nanos(offset as u64 * 100))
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
    let fmt = format.unwrap_or_else(|| settings.record_format.clone());
    if fmt != "gif" && fmt != "mp4" {
        return Err("Supported recording formats are GIF and MP4".into());
    }
    let sound = if fmt == "gif" {
        "none"
    } else {
        effective_sound(&settings)?
    };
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
    let (signal, commands) = mpsc::channel();
    let mut slot = state.recording_control.lock();
    if state.recording_active.load(Ordering::SeqCst) {
        return Ok(json!({ "alreadyRunning": true }));
    }
    *slot = Some(RecordingControl {
        signal,
        snapshot: None,
    });
    state.recording_active.store(true, Ordering::SeqCst);
    let app_c = app.clone();
    let spawned = std::thread::Builder::new().name("island-recorder".into()).spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Duration, String> {
            crate::record_audio::ensure_per_monitor_dpi();
            let mut encoder = if sound == "none" {
                Encoder::new(&path, &fmt, rw, rh, fps, &settings.recording_quality)?
            } else {
                let writer = crate::mp4::Mp4::open(&path, rw as u32, rh as u32, fps,
                    &settings.recording_quality, true)
                    .map_err(|e| format!("Windows could not start MP4 with AAC audio. {e}"))?;
                Encoder::Mp4(writer)
            };
            if matches!(commands.try_recv(), Ok(RecordCommand::Stop(_))) {
                return Err("Recording stopped before its first frame".into());
            }
            let session = Session {
                app: &app_c, commands: &commands, settings: &settings, area: (rx, ry, rw, rh),
                format: &fmt, sound, fps,
            };
            let duration = session.run(&mut encoder)?;
            encoder.finish()?;
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() == 0 { return Err("Recording is empty".into()); }
            Ok(duration)
        })).unwrap_or_else(|_| Err("Recording failed unexpectedly".into()));
        if let Some(st) = app_c.try_state::<AppState>() {
            let mut slot = st.recording_control.lock();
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
pub async fn record_pause(state: State<'_, AppState>, paused: bool) -> Result<bool, String> {
    let control = state.recording_control.lock();
    let control = control
        .as_ref()
        .filter(|c| c.snapshot.is_some())
        .ok_or("Recording unavailable")?;
    let command = if paused {
        RecordCommand::Pause(Instant::now())
    } else {
        RecordCommand::Resume
    };
    control
        .signal
        .send(command)
        .map_err(|_| "Recording ended")?;
    Ok(true)
}

#[tauri::command]
pub async fn record_stop(state: State<'_, AppState>) -> Result<bool, String> {
    if let Some(control) = state.recording_control.lock().take() {
        let _ = control.signal.send(RecordCommand::Stop(Instant::now()));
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
