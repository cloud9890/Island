//! Module `src/media.rs` — Windows GSMTC live media session tracking, transport, cover art, audio peak meter, & per-player WASAPI volume.

use crate::state::AppState;
use base64::Engine;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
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
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
};

#[derive(Default)]
struct PollCache {
    last_key: String,
    art_reads: usize,
    next_art_read: Option<Instant>,
    last_duration: u64,
    last_position: u64,
    last_rate: f64,
    last_seekable: bool,
    last_sources: usize,
    last_pinned: bool,
    last_album: String,
    last_playing: Option<bool>,
    last_emit_ms: u64,
    missing_since: Option<Instant>,
    phase: f32,
}

static POLL_CACHE: Mutex<Option<PollCache>> = Mutex::new(None);
static ACTIVE_APP_ID: Mutex<Option<String>> = Mutex::new(None);

// Bind transport to the session that supplied the visible track. Several
// tabs can share one app ID, so selecting again on click can control a
// different tab, even when the source picker still says Chrome.
type Session = GlobalSystemMediaTransportControlsSession;
static DISPLAYED_SESSION: Mutex<Option<(String, Session)>> = Mutex::new(None);
// A browser can expose several tabs with the same application ID. Persist
// only the app preference, and remember the tab for this process.
static PINNED_SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn send_media_vk(vk: VIRTUAL_KEY) -> bool {
    unsafe {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_EXTENDEDKEY,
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
                        dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == inputs.len() as u32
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
) -> Option<(Session, usize)> {
    let current = mgr.GetCurrentSession().ok();
    let pinned = PINNED_SESSION.lock().clone();
    let mut sources = Vec::new();
    for session in mgr.GetSessions().ok()? {
        let Ok(id) = session.SourceAppUserModelId() else { continue };
        let id = id.to_string();
        if ignored_source(ignored, &id) {
            continue;
        }
        let playing = session.GetPlaybackInfo().ok().and_then(|p| p.PlaybackStatus().ok())
            == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
        let preferred = picked.is_some_and(|p| !p.is_empty() && id.eq_ignore_ascii_case(p));
        let active = current.as_ref() == Some(&session);
        let exact = preferred && pinned.as_ref() == Some(&session);
        sources.push(((exact, preferred, playing, active), session));
    }
    // Prefer a playing tab over an idle browser session. Keep enumeration
    // order stable for ties and honor a manually selected source first.
    let count = sources.len();
    if let Some(pinned) = pinned {
        // Some browsers return different wrappers each time GetSessions is
        // called. Keep the original live tab while its app has multiple tabs.
        if !sources.iter().any(|((exact, ..), _)| *exact)
            && sources.iter().filter(|((_, preferred, ..), _)| *preferred).count() > 1
            && pinned.SourceAppUserModelId().is_ok_and(|id| picked.is_some_and(|wanted| id == wanted))
            && pinned.GetPlaybackInfo().and_then(|info| info.PlaybackStatus())
                .is_ok_and(|status| status != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed)
        {
            return Some((pinned, count));
        }
    }
    sources.into_iter().rev().max_by_key(|(rank, _)| *rank).map(|(_, s)| (s, count))
}

// Reject Chrome's circular fallback icon only when both the blue center
// and the three outer color sectors are present. Keep real square covers.
fn browser_placeholder(bytes: &[u8], format: image::ImageFormat) -> bool {
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let Ok((w, h)) = reader.into_dimensions() else { return false };
    if w != h || !(16..=1024).contains(&w) {
        return false;
    }
    let Ok(image) = image::load_from_memory_with_format(bytes, format) else { return true };
    let icon = image.thumbnail_exact(32, 32).to_rgb8();
    let [r, g, b] = icon.get_pixel(16, 16).0;
    if b < 155 || b.saturating_sub(r) < 65 || b.saturating_sub(g) < 25 {
        return false;
    }
    // Sample at two radii to handle padding around the icon.
    [8.0, 11.0].into_iter().any(|radius| {
        let mut sectors = [0u8; 3];
        for i in 0..24 {
            let angle = std::f64::consts::TAU * i as f64 / 24.0;
            let x = (16.0 + radius * angle.cos()) as u32;
            let y = (16.0 + radius * angle.sin()) as u32;
            let [r, g, b] = icon.get_pixel(x, y).0;
            if r > 165 && g < 125 && b < 125 {
                sectors[0] += 1;
            } else if r > 175 && g > 130 && b < 100 {
                sectors[1] += 1;
            } else if g > 100 && g.saturating_sub(r) > 40 && g.saturating_sub(b) > 28 {
                sectors[2] += 1;
            }
        }
        sectors.into_iter().all(|count| count >= 4)
    })
}

fn extract_cover_data_url(
    browser: bool,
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
    if loaded as u64 != size {
        return None;
    }
    let format = image::guess_format(&buf).ok()?;
    let mime = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::WebP => "image/webp",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::Bmp => "image/bmp",
        image::ImageFormat::Gif => "image/gif",
        _ => return None,
    };
    if browser && browser_placeholder(&buf, format) {
        return None;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    Some(format!("data:{};base64,{}", mime, b64))
}

fn read_session_json(
    session: &GlobalSystemMediaTransportControlsSession,
    renames: &HashMap<String, String>,
    previous_key: &str,
    retry_art: bool,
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

    let rate = pb.PlaybackRate().and_then(|value| value.Value()).ok()
        .filter(|rate| rate.is_finite() && *rate > 0.0).unwrap_or(1.0);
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
    let cover = if key != previous_key || retry_art {
        extract_cover_data_url(app_id.to_ascii_lowercase().contains("chrome"), &props)
    } else {
        None
    };

    let item = json!({
        "key": key,
        "title": if title.is_empty() { artist.clone() } else { title },
        "artist": artist,
        "album": album,
        "app": app_id,
        "appName": friendly_app_name(&app_id, renames),
        "playbackRate": rate,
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

    let retry_art = cache.next_art_read.is_some_and(|due| Instant::now() >= due);
    let snap = get_gsmtc_manager()
        .and_then(|mgr| select_session(&mgr, picked.as_deref(), &ignored))
        .and_then(|(session, count)| {
            let (mut media, cover) = read_session_json(&session, &renames, &cache.last_key, retry_art)?;
            media["sources"] = json!(count);
            media["pinned"] = json!(picked.as_deref().is_some_and(|id| !id.is_empty()));
            Some((session, media, cover, count))
        });

    match snap {
        Some((session, mut media, cover, count)) => {
            cache.missing_since = None;
            let key = media.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let playing = media.get("playing").and_then(|v| v.as_bool()).unwrap_or(false);
            let aid = media
                .get("appId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            *ACTIVE_APP_ID.lock() = aid;
            *DISPLAYED_SESSION.lock() = Some((key.clone(), session));

            let key_changed = cache.last_key != key;
            let play_changed = cache.last_playing != Some(playing);
            let time_due = playing && now_ms.saturating_sub(cache.last_emit_ms) >= 950;

            let album = media["album"].as_str().unwrap_or_default();
            let duration = media["durationMs"].as_u64().unwrap_or_default();
            let position = media["positionMs"].as_u64().unwrap_or_default();
            let rate = media["playbackRate"].as_f64().unwrap_or(1.0);
            let seekable = media["seekable"] == true;
            let pinned = media["pinned"] == true;
            let publish = refresh || key_changed || play_changed || time_due
                || cache.last_sources != count || cache.last_pinned != pinned
                || cache.last_rate != rate || cache.last_seekable != seekable
                || (!playing && cache.last_position != position)
                || cache.last_album != album || cache.last_duration != duration;
            if publish {
                cache.last_key.clone_from(&key);
                cache.last_playing = Some(playing);
                cache.last_emit_ms = now_ms;
                cache.last_sources = count;
                cache.last_pinned = pinned;
                cache.last_position = position;
                cache.last_rate = rate;
                cache.last_seekable = seekable;
                cache.last_duration = duration;
                cache.last_album = album.to_owned();
            }

            // Windows can publish the new title before its thumbnail. Read
            // again even if the first image looked valid (often the last song).
            if key_changed {
                cache.art_reads = 0;
            }
            let mut changed_art = false;
            if let Some(state) = app.try_state::<AppState>() {
                let mut snapshot = state.media_state.lock();
                if publish {
                    snapshot.0 = Some(media.clone());
                }
                if key_changed {
                    snapshot.1 = None;
                }
                if key_changed || retry_art {
                    if cover.is_some() && cover != snapshot.1 {
                        snapshot.1.clone_from(&cover);
                        changed_art = true;
                    }
                    let delay = match cache.art_reads {
                        0 => Some(500),
                        1 => Some(1200),
                        2 => Some(3000),
                        3 if snapshot.1.is_none() => Some(8000),
                        _ if snapshot.1.is_none() => Some(30000),
                        _ => None,
                    };
                    cache.art_reads += 1;
                    cache.next_art_read = delay.map(|ms| Instant::now() + Duration::from_millis(ms));
                }
            }
            // Send a ready thumbnail with the first frame of a new track.
            // Subsequent timeline updates never repeat the image payload.
            if key_changed && changed_art {
                media["initialCover"] = json!(cover);
                changed_art = false;
            }
            if publish {
                let _ = app.emit_to("island", "media:update", media);
            }
            if changed_art {
                let _ = app.emit_to("island", "media:cover", json!({ "key": key, "cover": cover }));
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
                let _ = app.emit_to("island", "media:level", peak);
                let _ = app.emit_to("island", "media:bands", bands);
            } else if play_changed {
                let _ = app.emit_to("island", "media:level", 0.0f32);
                let _ = app.emit_to("island", "media:bands", vec![0.0f32; 8]);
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
            *DISPLAYED_SESSION.lock() = None;
            if !cache.last_key.is_empty() || cache.last_playing.is_some() {
                cache.last_key.clear();
                cache.next_art_read = None;
                cache.last_playing = None;
                if let Some(state) = app.try_state::<AppState>() {
                    *state.media_state.lock() = (None, None);
                }
                let _ = app.emit_to("island", "media:update", Value::Null);
                let _ = app.emit_to("island", "media:level", 0.0f32);
            }
        }
    }
}

fn displayed_session(key: Option<&str>) -> Option<Session> {
    let guard = DISPLAYED_SESSION.lock();
    let (shown, session) = guard.as_ref()?;
    if key.is_some_and(|key| key != shown) {
        return None;
    }
    Some(session.clone())
}

// Some providers create fresh WinRT wrappers for the same session. In
// that case only accept a matching app ID when it identifies one session.
fn is_current_player(manager: &GlobalSystemMediaTransportControlsSessionManager, session: &Session) -> bool {
    let Ok(current) = manager.GetCurrentSession() else { return false };
    if current == *session {
        return true;
    }
    let Ok(id) = session.SourceAppUserModelId() else { return false };
    if id.is_empty() || current.SourceAppUserModelId().ok().as_ref() != Some(&id) {
        return false;
    }
    let Ok(sessions) = manager.GetSessions() else { return false };
    let mut count = 0;
    for source in sessions {
        let Ok(source_id) = source.SourceAppUserModelId() else { return false };
        if source_id == id {
            count += 1;
        }
    }
    count == 1
}

fn transport(action: &str, key: Option<&str>, playing: Option<bool>) -> bool {
    let Some(manager) = get_gsmtc_manager() else { return false };
    let Some(session) = displayed_session(key) else { return false };
    let action = match (action, playing) {
        ("toggle", Some(true)) => "play",
        ("toggle", Some(false)) => "pause",
        _ => action,
    };
    let (request, vk) = match action {
        "play" => (session.TryPlayAsync(), VK_MEDIA_PLAY_PAUSE),
        "pause" => (session.TryPauseAsync(), VK_MEDIA_PLAY_PAUSE),
        "toggle" => (session.TryTogglePlayPauseAsync(), VK_MEDIA_PLAY_PAUSE),
        "next" => (session.TrySkipNextAsync(), VK_MEDIA_NEXT_TRACK),
        "prev" | "previous" => (session.TrySkipPreviousAsync(), VK_MEDIA_PREV_TRACK),
        _ => return false,
    };
    if request.ok().and_then(|op| op.join().ok()) == Some(true) {
        return true;
    }
    if action == "play" || action == "pause" {
        // Some providers only implement the session-specific toggle. Never
        // toggle blindly if the first command already changed playback.
        let target_reached = || {
            let status = session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?;
            Some((status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                == (action == "play"))
        };
        match target_reached() {
            Some(true) => return true,
            None => return false,
            Some(false) => {}
        }
        if displayed_session(key).is_none() {
            return false;
        }
        if session.TryTogglePlayPauseAsync().ok().and_then(|op| op.join().ok()) == Some(true) {
            return true;
        }
        match target_reached() {
            Some(true) => return true,
            None => return false,
            Some(false) => {}
        }
    }
    // Never send a global media key to an unrelated foreground player.
    let Some(shown) = displayed_session(key) else { return false };
    is_current_player(&manager, &shown) && is_current_player(&manager, &session)
        && send_media_vk(vk)
}

#[tauri::command]
pub async fn media_control(
    app: AppHandle,
    state: State<'_, AppState>,
    action: String,
    playing: Option<bool>,
    key: Option<String>,
) -> Result<bool, String> {
    let handled = tokio::task::spawn_blocking(move || transport(&action, key.as_deref(), playing))
        .await.map_err(|e| e.to_string())?;
    if !handled {
        state.log("Media control unavailable for displayed session");
    }
    refresh_media(app);
    Ok(handled)
}

#[tauri::command]
pub async fn media_pick(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
    title: Option<String>,
) -> Result<bool, String> {
    let id = id.unwrap_or_default();
    let selected = if !id.is_empty() && title.is_some() {
        let wanted = id.clone();
        let pick = tokio::task::spawn_blocking(move || -> Option<Session> {
            let manager = get_gsmtc_manager()?;
            let mut candidates = Vec::new();
            for session in manager.GetSessions().ok()? {
                if session.SourceAppUserModelId().is_ok_and(|id| id == wanted) {
                    candidates.push(session);
                }
            }
            if candidates.len() == 1 {
                return candidates.pop();
            }
            let mut matches = candidates.into_iter().filter(|session| {
                session.TryGetMediaPropertiesAsync().ok()
                    .and_then(|request| request.join().ok())
                    .and_then(|props| props.Title().ok())
                    .map(|track| track.to_string()) == title
            });
            let selected = matches.next()?;
            matches.next().is_none().then_some(selected)
        }).await.map_err(|err| err.to_string())?;
        Some(pick.ok_or("Player changed or multiple tabs have this title. Choose the player again.")?)
    } else {
        None
    };
    state.kv_set("media_picked_source", &id)?;
    *PINNED_SESSION.lock() = selected;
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
pub async fn media_seek(ms: u64, key: Option<String>) -> Result<bool, String> {
    let ticks = i64::try_from(ms).ok().and_then(|v| v.checked_mul(10_000))
        .ok_or_else(|| "Invalid playback position".to_owned())?;
    tokio::task::spawn_blocking(move || {
        let Some(_manager) = get_gsmtc_manager() else { return false };
        let Some(session) = displayed_session(key.as_deref()) else { return false };
        session.TryChangePlaybackPositionAsync(ticks)
            .ok().and_then(|op| op.join().ok()).unwrap_or(false)
    }).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn media_sources(state: State<'_, AppState>) -> Result<Value, String> {
    let ignored = state.settings.lock().media_ignored.clone();
    let renames: HashMap<String, String> = state
        .kv_get("media_renames")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let picked = state.kv_get("media_picked_source").unwrap_or_default();
    let visible = state.media_state.lock().0.clone();
    let list = tokio::task::spawn_blocking(move || {
        let Some(mgr) = get_gsmtc_manager() else {
            return vec![];
        };
        let Ok(sessions) = mgr.GetSessions() else {
            return vec![];
        };
        let displayed = displayed_session(None);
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
            let shown = displayed.as_ref() == Some(&s);
            out.push(json!({
                "id": aid,
                "name": friendly_app_name(&aid, &renames),
                "title": title,
                "playing": playing,
                "shown": shown,
                "ignored": ignored_source(&ignored, &aid),
                "picked": !picked.is_empty() && picked.eq_ignore_ascii_case(&aid)
            }));
        }
        // Providers can return fresh WinRT wrappers on enumeration. Only
        // fall back to the visible metadata if it identifies a single row.
        if let Some(visible) = visible.filter(|_| !out.iter().any(|row| row["shown"] == true)) {
            let mut rows = out.iter_mut().filter(|row| {
                row["id"] == visible["appId"] && row["title"] == visible["title"]
            });
            if let Some(row) = rows.next() {
                if rows.next().is_none() {
                    row["shown"] = json!(true);
                }
            }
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
