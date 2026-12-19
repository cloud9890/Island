//! Module `src/media.rs` — Windows GSMTC live media session tracking, transport, cover art, audio peak meter, & per-player WASAPI volume.

use crate::state::AppState;
use base64::Engine;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use windows::core::Interface;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
};

#[derive(Default)]
struct PollCache {
    last_key: String,
    last_cover_key: String,
    last_playing: Option<bool>,
    last_emit_ms: u64,
    missing_since: Option<Instant>,
    phase: f32,
}

static POLL_CACHE: Mutex<Option<PollCache>> = Mutex::new(None);
static ACTIVE_APP_ID: Mutex<Option<String>> = Mutex::new(None);

fn send_media_vk(vk: VIRTUAL_KEY) {
    unsafe {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn friendly_app_name(app_id: &str, renames: &HashMap<String, String>) -> String {
    if let Some(custom) = renames.get(app_id) {
        if !custom.trim().is_empty() {
            return custom.clone();
        }
    }
    let clean = app_id.trim();
    let lower = clean.to_lowercase();
    if lower.contains("spotify") {
        return "Spotify".into();
    }
    if lower.contains("chrome") {
        return "Chrome".into();
    }
    if lower.contains("msedge") {
        return "Edge".into();
    }
    if lower.contains("firefox") {
        return "Firefox".into();
    }
    if lower.contains("brave") {
        return "Brave".into();
    }
    if lower.contains("vlc") {
        return "VLC".into();
    }
    if lower.contains("foobar") {
        return "foobar2000".into();
    }
    if lower.contains("itunes") || lower.contains("applemusic") {
        return "Apple Music".into();
    }
    if lower.contains("zune") || lower.contains("mediaplayer") {
        return "Media Player".into();
    }
    let before_bang = clean.split('!').next().unwrap_or(clean);
    let base = before_bang.split('.').next().unwrap_or(before_bang);
    let trimmed = base.strip_suffix("AB").unwrap_or(base);
    if trimmed.is_empty() {
        clean.to_string()
    } else {
        trimmed.to_string()
    }
}

thread_local! {
    static CACHED_GSMTC: std::cell::RefCell<Option<GlobalSystemMediaTransportControlsSessionManager>> = const { std::cell::RefCell::new(None) };
    static CACHED_METER: std::cell::RefCell<Option<(Instant, IAudioMeterInformation)>> = const { std::cell::RefCell::new(None) };
}

fn get_gsmtc_manager() -> Option<GlobalSystemMediaTransportControlsSessionManager> {
    CACHED_GSMTC.with(|cell| {
        if let Some(m) = cell.borrow().as_ref() {
            return Some(m.clone());
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()?
            .join()
            .ok()?;
        *cell.borrow_mut() = Some(mgr.clone());
        Some(mgr)
    })
}

// The UI stores either the application id or "id<TAB>friendly name".
fn ignored_source(ignored: &[String], id: &str) -> bool {
    ignored.iter().any(|entry| entry.split('\t').next().unwrap_or("").eq_ignore_ascii_case(id))
}

fn select_session(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
    picked: Option<&str>,
    ignored: &[String],
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let sessions = mgr.GetSessions().ok()?;
    let mut all = Vec::new();
    for s in sessions {
        let aid = s
            .SourceAppUserModelId()
            .map(|h| h.to_string())
            .unwrap_or_default();
        if !ignored_source(ignored, &aid) {
            all.push((aid, s));
        }
    }
    if let Some(p) = picked.filter(|x| !x.is_empty()) {
        if let Some((_, s)) = all.iter().find(|(aid, _)| aid.eq_ignore_ascii_case(p)) {
            return Some(s.clone());
        }
    }
    if let Ok(cur) = mgr.GetCurrentSession() {
        let cur_id = cur
            .SourceAppUserModelId()
            .map(|h| h.to_string())
            .unwrap_or_default();
        if !ignored_source(ignored, &cur_id) {
            return Some(cur);
        }
    }
    for (_, s) in &all {
        if let Ok(pb) = s.GetPlaybackInfo() {
            if pb.PlaybackStatus().ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) {
                return Some(s.clone());
            }
        }
    }
    all.into_iter().next().map(|(_, s)| s)
}

fn extract_cover_data_url(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<String> {
    let thumb = props.Thumbnail().ok()?;
    let stream = thumb.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.join().ok()?;
    let mut buf = vec![0u8; loaded as usize];
    if reader.ReadBytes(&mut buf).is_err() || buf.is_empty() {
        return None;
    }
    let mime = if buf.starts_with(b"\x89PNG") {
        "image/png"
    } else if buf.starts_with(b"RIFF") {
        "image/webp"
    } else {
        "image/jpeg"
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    Some(format!("data:{};base64,{}", mime, b64))
}

fn read_session_json(
    session: &GlobalSystemMediaTransportControlsSession,
    renames: &HashMap<String, String>,
    last_cover_key: &str,
) -> Option<(Value, Option<String>)> {
    let app_id = session.SourceAppUserModelId().ok()?.to_string();
    let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
    let album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();

    // Treat failed status reads like a missing session, so the grace
    // interval filters out transient failures without reporting a pause.
    let pb = session.GetPlaybackInfo().ok()?;
    let playing = pb.PlaybackStatus().ok()?
        == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;

    if title.trim().is_empty() && artist.trim().is_empty() && !playing {
        return None;
    }

    let seekable = pb
        .Controls()
        .ok()
        .and_then(|c| c.IsPlaybackPositionEnabled().ok())
        .unwrap_or(false);

    let tl = session.GetTimelineProperties().ok();
    let pos_ms = tl
        .as_ref()
        .and_then(|t| t.Position().ok())
        .map(|ts| (ts.Duration.max(0) / 10_000) as u64)
        .unwrap_or(0);
    let dur_ms = tl
        .as_ref()
        .and_then(|t| t.EndTime().ok())
        .map(|ts| (ts.Duration.max(0) / 10_000) as u64)
        .unwrap_or(0);
    let updated_at = tl
        .as_ref()
        .and_then(|t| t.LastUpdatedTime().ok())
        .map(|dt| {
            const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
            if dt.UniversalTime > EPOCH_DIFF_100NS {
                ((dt.UniversalTime - EPOCH_DIFF_100NS) / 10_000) as u64
            } else {
                AppState::now_ms().max(0) as u64
            }
        })
        .unwrap_or_else(|| AppState::now_ms().max(0) as u64);

    let key = format!("{}|{}|{}", app_id, title, artist);
    let cover = if key != last_cover_key {
        extract_cover_data_url(&props)
    } else {
        None
    };

    let item = json!({
        "key": key,
        "title": if title.is_empty() { artist.clone() } else { title },
        "artist": artist,
        "album": album,
        "app": friendly_app_name(&app_id, renames),
        "appId": app_id,
        "playing": playing,
        "positionMs": pos_ms,
        "durationMs": dur_ms,
        "updatedAt": updated_at,
        "seekable": seekable
    });
    Some((item, cover))
}

fn read_render_peak() -> f32 {
    CACHED_METER.with(|cell| {
        let now = Instant::now();
        {
            if let Some((at, meter)) = cell.borrow().as_ref() {
                if now.duration_since(*at).as_secs_f64() < 3.0 {
                    if let Ok(v) = unsafe { meter.GetPeakValue() } {
                        return v.clamp(0.0, 1.0);
                    }
                }
            }
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return 0.0;
            };
            let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
                return 0.0;
            };
            let Ok(meter) = dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) else {
                return 0.0;
            };
            let val = meter.GetPeakValue().unwrap_or(0.0).clamp(0.0, 1.0);
            *cell.borrow_mut() = Some((now, meter));
            val
        }
    })
}

pub fn poll_media_tick(app: &AppHandle) {
    // Do not stall the clipboard and indicator worker behind a user refresh.
    if let Some(mut guard) = POLL_CACHE.try_lock() {
        poll_media(app, guard.get_or_insert_with(PollCache::default), false);
    }
}

fn refresh_media(app: AppHandle) {
    tokio::task::spawn_blocking(move || {
        let mut guard = POLL_CACHE.lock();
        poll_media(&app, guard.get_or_insert_with(PollCache::default), true);
    });
}

// Serialize snapshots from the periodic worker and source changes. Retain
// the previous key until a replacement or confirmed removal is published.
fn poll_media(app: &AppHandle, cache: &mut PollCache, refresh: bool) {
    let (picked, ignored, renames) = if let Some(state) = app.try_state::<AppState>() {
        let picked = state.kv_get("media_picked_source");
        let ignored = state.settings.lock().media_ignored.clone();
        let renames: HashMap<String, String> = state
            .kv_get("media_renames")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        (picked, ignored, renames)
    } else {
        (None, vec![], HashMap::new())
    };

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let snap = get_gsmtc_manager()
        .and_then(|mgr| select_session(&mgr, picked.as_deref(), &ignored))
        .and_then(|session| read_session_json(&session, &renames, &cache.last_cover_key));

    match snap {
        Some((media, cover)) => {
            cache.missing_since = None;
            let key = media.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let playing = media.get("playing").and_then(|v| v.as_bool()).unwrap_or(false);
            let aid = media
                .get("appId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            *ACTIVE_APP_ID.lock() = aid;

            let key_changed = cache.last_key != key;
            let play_changed = cache.last_playing != Some(playing);
            let time_due = playing && now_ms.saturating_sub(cache.last_emit_ms) >= 950;

            if refresh || key_changed || play_changed || time_due {
                cache.last_key = key.clone();
                cache.last_playing = Some(playing);
                cache.last_emit_ms = now_ms;
                if let Some(state) = app.try_state::<AppState>() {
                    *state.media_state.lock() = Some(media.clone());
                }
                let _ = app.emit("media:update", media);
            }

            if key_changed || (cache.last_cover_key != key && cover.is_some()) {
                cache.last_cover_key = key.clone();
                let _ = app.emit("media:cover", json!({ "key": key, "cover": cover }));
            }

            if playing {
                let peak = read_render_peak().max(0.18);
                cache.phase += 0.45;
                let p = cache.phase;
                let bands: Vec<f32> = (0..8)
                    .map(|i| {
                        let wave = ((p + i as f32 * 0.85).sin() * 0.5 + 0.5).clamp(0.15, 1.0);
                        (peak * (0.45 + 0.55 * wave)).clamp(0.05, 1.0)
                    })
                    .collect();
                let _ = app.emit("media:level", peak);
                let _ = app.emit("media:bands", bands);
            } else if play_changed {
                let _ = app.emit("media:level", 0.0f32);
                let _ = app.emit("media:bands", vec![0.0f32; 8]);
            }
        }
        None => {
            // A transient WinRT read failure used to remove the player,
            // cover and accent immediately, then rebuild them on the next tick.
            if cache.last_playing.is_some()
                && cache.missing_since.get_or_insert_with(Instant::now).elapsed()
                    < std::time::Duration::from_millis(1200)
            {
                return;
            }
            *ACTIVE_APP_ID.lock() = None;
            if !cache.last_key.is_empty() || cache.last_playing.is_some() {
                cache.last_key.clear();
                cache.last_cover_key.clear();
                cache.last_playing = None;
                if let Some(state) = app.try_state::<AppState>() {
                    *state.media_state.lock() = None;
                }
                let _ = app.emit("media:update", Value::Null);
                let _ = app.emit("media:level", 0.0f32);
            }
        }
    }
}

#[tauri::command]
pub async fn media_control(
    state: State<'_, AppState>,
    action: Option<String>,
    _playing: Option<bool>,
) -> Result<bool, String> {
    let act = action.unwrap_or_default();
    let act_bg = act.clone();
    let picked = state.kv_get("media_picked_source");
    let ignored = state.settings.lock().media_ignored.clone();

    let handled = tokio::task::spawn_blocking(move || {
        let Some(mgr) = get_gsmtc_manager() else {
            return false;
        };
        let Some(session) = select_session(&mgr, picked.as_deref(), &ignored) else {
            return false;
        };
        match act_bg.as_str() {
            "play" => session.TryPlayAsync().ok().and_then(|o| o.join().ok()).unwrap_or(false),
            "pause" => session.TryPauseAsync().ok().and_then(|o| o.join().ok()).unwrap_or(false),
            "toggle" => session.TryTogglePlayPauseAsync().ok().and_then(|o| o.join().ok()).unwrap_or(false),
            "next" => session.TrySkipNextAsync().ok().and_then(|o| o.join().ok()).unwrap_or(false),
            "prev" | "previous" => session.TrySkipPreviousAsync().ok().and_then(|o| o.join().ok()).unwrap_or(false),
            _ => false,
        }
    })
    .await
    .unwrap_or(false);

    if !handled {
        match act.as_str() {
            "play" | "pause" | "toggle" => send_media_vk(VK_MEDIA_PLAY_PAUSE),
            "next" => send_media_vk(VK_MEDIA_NEXT_TRACK),
            "prev" | "previous" => send_media_vk(VK_MEDIA_PREV_TRACK),
            _ => {}
        }
    }
    Ok(true)
}

#[tauri::command]
pub async fn media_pick(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<bool, String> {
    state.kv_set("media_picked_source", &id.unwrap_or_default())?;
    refresh_media(app);
    Ok(true)
}

#[tauri::command]
pub async fn media_rename(
    app: AppHandle,
    state: State<'_, AppState>,
    app_id: Option<String>,
    name: Option<String>,
) -> Result<bool, String> {
    let Some(aid) = app_id else { return Ok(false); };
    let mut map: HashMap<String, String> = state
        .kv_get("media_renames")
        .and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
        .unwrap_or_default();
    if let Some(n) = name.filter(|x| !x.trim().is_empty()) {
        map.insert(aid, n);
    } else {
        map.remove(&aid);
    }
    let raw = serde_json::to_string(&map).map_err(|e| e.to_string())?;
    state.kv_set("media_renames", &raw)?;
    refresh_media(app);
    Ok(true)
}

#[tauri::command]
pub async fn media_seek(state: State<'_, AppState>, ms: Option<u64>) -> Result<bool, String> {
    let pos_ms = ms.unwrap_or(0);
    let picked = state.kv_get("media_picked_source");
    let ignored = state.settings.lock().media_ignored.clone();
    let ok = tokio::task::spawn_blocking(move || {
        let Some(mgr) = get_gsmtc_manager() else {
            return false;
        };
        let Some(session) = select_session(&mgr, picked.as_deref(), &ignored) else {
            return false;
        };
        session
            .TryChangePlaybackPositionAsync((pos_ms as i64) * 10_000)
            .ok()
            .and_then(|o| o.join().ok())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false);
    Ok(ok)
}

#[tauri::command]
pub async fn media_sources(state: State<'_, AppState>) -> Result<Value, String> {
    let ignored = state.settings.lock().media_ignored.clone();
    let renames: HashMap<String, String> = state
        .kv_get("media_renames")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let list = tokio::task::spawn_blocking(move || {
        let Some(mgr) = get_gsmtc_manager() else {
            return vec![];
        };
        let Ok(sessions) = mgr.GetSessions() else {
            return vec![];
        };
        let mut out = Vec::new();
        for s in sessions {
            let aid = s
                .SourceAppUserModelId()
                .map(|h| h.to_string())
                .unwrap_or_default();
            let title = s
                .TryGetMediaPropertiesAsync()
                .ok()
                .and_then(|o| o.join().ok())
                .and_then(|p| p.Title().ok())
                .map(|h| h.to_string())
                .unwrap_or_default();
            let playing = s
                .GetPlaybackInfo()
                .ok()
                .and_then(|pb| pb.PlaybackStatus().ok())
                == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
            let shown = !ignored_source(&ignored, &aid);
            out.push(json!({
                "id": aid,
                "name": friendly_app_name(&aid, &renames),
                "title": title,
                "playing": playing,
                "shown": shown
            }));
        }
        out
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!(list))
}

fn find_player_simple_volume(app_hint: Option<&str>) -> Option<ISimpleAudioVolume> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let mgr: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
        let enum_sess = mgr.GetSessionEnumerator().ok()?;
        let count = enum_sess.GetCount().ok()?;
        let hint = app_hint.unwrap_or("").to_lowercase();
        let hint_base = hint
            .split('!')
            .next()
            .unwrap_or(&hint)
            .split('.')
            .next()
            .unwrap_or(&hint);

        let mut fallback: Option<ISimpleAudioVolume> = None;
        for i in 0..count {
            let Ok(ctrl) = enum_sess.GetSession(i) else { continue; };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else { continue; };
            if ctrl2.IsSystemSoundsSession().is_ok() {
                continue;
            }
            let pid = ctrl2.GetProcessId().unwrap_or(0);
            if pid == 0 {
                continue;
            }
            let pname = crate::player_audio::pid_to_name(pid).to_lowercase();
            let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else { continue; };
            if !hint_base.is_empty() && (pname.contains(hint_base) || hint_base.contains(pname.trim_end_matches(".exe"))) {
                return Some(vol);
            }
            if fallback.is_none() {
                fallback = Some(vol);
            }
        }
        fallback
    }
}

#[tauri::command]
pub async fn player_volume() -> Result<Value, String> {
    let hint = ACTIVE_APP_ID.lock().clone();
    tokio::task::spawn_blocking(move || unsafe {
        if let Some(sv) = find_player_simple_volume(hint.as_deref()) {
            let lvl = sv.GetMasterVolume().unwrap_or(1.0);
            let muted = sv.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            return json!({ "level": lvl, "muted": muted });
        }
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
            if let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
                if let Ok(ep) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                    let lvl = ep.GetMasterVolumeLevelScalar().unwrap_or(1.0);
                    let muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                    return json!({ "level": lvl, "muted": muted });
                }
            }
        }
        json!({ "level": 1.0, "muted": false })
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn player_volume_set(
    level: Option<f32>,
    mute: Option<bool>,
) -> Result<Value, String> {
    let hint = ACTIVE_APP_ID.lock().clone();
    tokio::task::spawn_blocking(move || unsafe {
        if let Some(sv) = find_player_simple_volume(hint.as_deref()) {
            if let Some(l) = level {
                let s = if l > 1.0 { l / 100.0 } else { l }.clamp(0.0, 1.0);
                let _ = sv.SetMasterVolume(s, std::ptr::null());
                if s > 0.0 && mute.is_none() {
                    let _ = sv.SetMute(false, std::ptr::null());
                }
            }
            if let Some(m) = mute {
                let _ = sv.SetMute(m, std::ptr::null());
            }
            let cur_l = sv.GetMasterVolume().unwrap_or(1.0);
            let cur_m = sv.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            return json!({ "level": cur_l, "muted": cur_m });
        }
        let _ = send_media_vk;
        json!({
            "level": level.map(|l| if l > 1.0 { l / 100.0 } else { l }.clamp(0.0, 1.0)).unwrap_or(1.0),
            "muted": mute.unwrap_or(false)
        })
    })
    .await
    .map_err(|e| e.to_string())
}
