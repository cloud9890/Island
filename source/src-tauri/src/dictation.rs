//! Module `src/dictation.rs` — Real WinMM microphone capture, RMS level streaming,
//! cloud Whisper/Gemini transcription, and zero-key Windows SAPI offline fallback.

use crate::state::AppState;
use base64::Engine;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
const WAVE_FORMAT_PCM: u16 = 1;
const WHDR_DONE: u32 = 0x0000_0001;
const SAMPLE_RATE: u32 = 16_000;
const CHANNELS: u16 = 1;
const BITS_PER_SAMPLE: u16 = 16;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct WaveFormatEx {
    w_format_tag: u16,
    n_channels: u16,
    n_samples_per_sec: u32,
    n_avg_bytes_per_sec: u32,
    n_block_align: u16,
    w_bits_per_sample: u16,
    cb_size: u16,
}

#[repr(C)]
struct WaveHdr {
    lp_data: *mut u8,
    dw_buffer_length: u32,
    dw_bytes_recorded: u32,
    dw_user: usize,
    dw_flags: u32,
    dw_loops: u32,
    lp_next: *mut WaveHdr,
    reserved: usize,
}

#[link(name = "winmm")]
extern "system" {
    fn waveInGetNumDevs() -> u32;
    fn waveInOpen(
        phwi: *mut *mut c_void,
        u_device_id: u32,
        pwfx: *const WaveFormatEx,
        dw_callback: usize,
        dw_instance: usize,
        fdw_open: u32,
    ) -> u32;
    fn waveInPrepareHeader(hwi: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
    fn waveInAddBuffer(hwi: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
    fn waveInStart(hwi: *mut c_void) -> u32;
    fn waveInStop(hwi: *mut c_void) -> u32;
    fn waveInReset(hwi: *mut c_void) -> u32;
    fn waveInUnprepareHeader(hwi: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
    fn waveInClose(hwi: *mut c_void) -> u32;
}

struct ActiveRecording {
    target: String,
    stop_flag: Arc<AtomicBool>,
    abort_flag: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<Result<Vec<u8>, String>>>,
}

static ACTIVE_REC: Mutex<Option<ActiveRecording>> = Mutex::new(None);

pub fn is_local_endpoint(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.starts_with("http://localhost")
        || low.starts_with("https://localhost")
        || low.starts_with("http://127.0.0.1")
        || low.starts_with("https://127.0.0.1")
        || low.starts_with("cli:")
}

pub fn build_wav_bytes(pcm: &[u8]) -> Vec<u8> {
    let data_len = pcm.len() as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let byte_rate = SAMPLE_RATE * (CHANNELS as u32) * ((BITS_PER_SAMPLE / 8) as u32);
    let block_align = CHANNELS * (BITS_PER_SAMPLE / 8);
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&WAVE_FORMAT_PCM.to_le_bytes());
    out.extend_from_slice(&CHANNELS.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

fn compute_pcm_rms_level(pcm: &[u8]) -> f64 {
    let sample_count = pcm.len() / 2;
    if sample_count == 0 {
        return 0.0;
    }
    let mut sum_sq = 0.0f64;
    for chunk in pcm.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f64;
        sum_sq += s * s;
    }
    let rms = (sum_sq / sample_count as f64).sqrt();
    (rms / 4500.0).clamp(0.0, 1.0)
}

pub fn compute_pcm_peak(pcm: &[u8]) -> i16 {
    let mut peak = 0i32;
    for chunk in pcm.chunks_exact(2) {
        let v = (i16::from_le_bytes([chunk[0], chunk[1]]) as i32).abs();
        if v > peak {
            peak = v;
        }
    }
    peak.min(i16::MAX as i32) as i16
}

struct DictateIdleGuard {
    app: AppHandle,
    armed: bool,
}

impl Drop for DictateIdleGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.app.emit("dictation:state", json!({ "state": "idle" }));
        }
    }
}

fn record_mic_pcm_loop(
    app: AppHandle,
    stop_flag: Arc<AtomicBool>,
    abort_flag: Arc<AtomicBool>,
) -> Result<Vec<u8>, String> {
    unsafe {
        if waveInGetNumDevs() == 0 {
            return Err("No microphone found on this PC".into());
        }
        let wfx = WaveFormatEx {
            w_format_tag: WAVE_FORMAT_PCM,
            n_channels: CHANNELS,
            n_samples_per_sec: SAMPLE_RATE,
            n_avg_bytes_per_sec: SAMPLE_RATE * (CHANNELS as u32) * 2,
            n_block_align: CHANNELS * 2,
            w_bits_per_sample: BITS_PER_SAMPLE,
            cb_size: 0,
        };
        let mut hwi: *mut c_void = std::ptr::null_mut();
        let rc = waveInOpen(&mut hwi, WAVE_MAPPER, &wfx, 0, 0, 0);
        if rc != 0 || hwi.is_null() {
            return Err(format!("Could not open microphone (WinMM error {})", rc));
        }

        const BUF_BYTES: usize = 2560; // 80ms @ 16kHz 16-bit mono
        const NUM_BUFS: usize = 4;
        let hdr_size = std::mem::size_of::<WaveHdr>() as u32;
        let mut bufs: Vec<Vec<u8>> = (0..NUM_BUFS).map(|_| vec![0u8; BUF_BYTES]).collect();
        let mut hdrs: Vec<Box<WaveHdr>> = bufs
            .iter_mut()
            .map(|b| {
                Box::new(WaveHdr {
                    lp_data: b.as_mut_ptr(),
                    dw_buffer_length: BUF_BYTES as u32,
                    dw_bytes_recorded: 0,
                    dw_user: 0,
                    dw_flags: 0,
                    dw_loops: 0,
                    lp_next: std::ptr::null_mut(),
                    reserved: 0,
                })
            })
            .collect();

        for h in hdrs.iter_mut() {
            let hp = h.as_mut() as *mut WaveHdr;
            let prc = waveInPrepareHeader(hwi, hp, hdr_size);
            if prc != 0 {
                let _ = waveInClose(hwi);
                return Err(format!("Microphone buffer prep failed ({})", prc));
            }
            let arc = waveInAddBuffer(hwi, hp, hdr_size);
            if arc != 0 {
                let _ = waveInUnprepareHeader(hwi, hp, hdr_size);
                let _ = waveInClose(hwi);
                return Err(format!("Microphone buffer queue failed ({})", arc));
            }
        }

        if waveInStart(hwi) != 0 {
            for h in hdrs.iter_mut() {
                let _ = waveInUnprepareHeader(hwi, h.as_mut(), hdr_size);
            }
            let _ = waveInClose(hwi);
            return Err("Could not start microphone capture".into());
        }

        let mut pcm_all: Vec<u8> = Vec::with_capacity(SAMPLE_RATE as usize * 2 * 10);
        let started = std::time::Instant::now();

        loop {
            if abort_flag.load(Ordering::SeqCst) || stop_flag.load(Ordering::SeqCst) {
                break;
            }
            if started.elapsed().as_secs() >= 120 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));

            for i in 0..NUM_BUFS {
                let hp = hdrs[i].as_mut() as *mut WaveHdr;
                if ((*hp).dw_flags & WHDR_DONE) != 0 {
                    let rec = ((*hp).dw_bytes_recorded as usize).min(BUF_BYTES);
                    if rec > 0 {
                        let slice = &bufs[i][..rec];
                        pcm_all.extend_from_slice(slice);
                        let lvl = compute_pcm_rms_level(slice);
                        let _ = app.emit("dictation:level", lvl);
                    }
                    (*hp).dw_bytes_recorded = 0;
                    (*hp).dw_flags &= !WHDR_DONE;
                    let _ = waveInAddBuffer(hwi, hp, hdr_size);
                }
            }
        }

        let _ = waveInReset(hwi);
        let _ = waveInStop(hwi);
        std::thread::sleep(std::time::Duration::from_millis(25));

        if !abort_flag.load(Ordering::SeqCst) {
            for i in 0..NUM_BUFS {
                let hp = hdrs[i].as_mut() as *mut WaveHdr;
                if ((*hp).dw_flags & WHDR_DONE) != 0 {
                    let rec = ((*hp).dw_bytes_recorded as usize).min(BUF_BYTES);
                    if rec > 0 {
                        pcm_all.extend_from_slice(&bufs[i][..rec]);
                    }
                }
            }
        }

        for h in hdrs.iter_mut() {
            let _ = waveInUnprepareHeader(hwi, h.as_mut(), hdr_size);
        }
        let _ = waveInClose(hwi);

        if abort_flag.load(Ordering::SeqCst) {
            return Ok(Vec::new());
        }
        Ok(pcm_all)
    }
}

fn effective_stt_key(state: &AppState, stt_base: &str) -> String {
    let stt_key = state.kv_get("stt_api_key").unwrap_or_default();
    if !stt_key.trim().is_empty() {
        return stt_key.trim().to_string();
    }
    let ai_key = state.kv_get("ai_api_key").unwrap_or_default();
    if ai_key.trim().is_empty() {
        return String::new();
    }
    let stt_l = stt_base.to_ascii_lowercase();
    let ai_l = state.settings.lock().ai_base_url.to_ascii_lowercase();
    if stt_l.trim().is_empty() || ai_l.trim().is_empty() {
        return String::new();
    }
    if (stt_l.contains("groq.com") && ai_l.contains("groq.com"))
        || (stt_l.contains("generativelanguage.googleapis.com")
            && ai_l.contains("generativelanguage.googleapis.com"))
        || (stt_l.contains("openai.com") && ai_l.contains("openai.com"))
        || stt_l.trim_end_matches('/') == ai_l.trim_end_matches('/')
    {
        return ai_key.trim().to_string();
    }
    String::new()
}

fn format_provider_error(status: reqwest::StatusCode, raw: &str, fallback: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        if let Some(msg) = v
            .pointer("/error/message")
            .or_else(|| v.get("message"))
            .and_then(|m| m.as_str())
        {
            if !msg.trim().is_empty() {
                return format!("HTTP {}: {}", status.as_u16(), msg.trim());
            }
        }
    }
    let clean = raw.trim();
    if clean.is_empty() {
        format!("{} (HTTP {})", fallback, status.as_u16())
    } else {
        clean.chars().take(240).collect()
    }
}

async fn transcribe_cloud(
    base_url: &str,
    model: &str,
    language: &str,
    api_key: &str,
    wav_bytes: Vec<u8>,
) -> Result<String, String> {
    if base_url.trim().is_empty() {
        return Err("Select a speech provider in Settings → Voice to text".into());
    }
    if api_key.trim().is_empty() && !is_local_endpoint(base_url) {
        return Err("Add an API key in Settings → Voice to text".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;

    if base_url.contains("generativelanguage.googleapis.com") {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&wav_bytes);
        let m_trim = model.trim();
        let mdl = if m_trim.is_empty() || m_trim.contains("whisper") {
            "gemini-2.5-flash"
        } else {
            m_trim
        };
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
            mdl, api_key
        );
        let prompt = if language.trim().is_empty() || language == "auto" {
            "Transcribe the spoken words accurately in their original language. Reply with only the exact transcript text."
        } else {
            "Transcribe the spoken words accurately. Reply with only the exact transcript text."
        };
        let resp = client
            .post(url)
            .json(&json!({
                "contents": [{
                    "parts": [
                        { "text": prompt },
                        { "inlineData": { "mimeType": "audio/wav", "data": b64 } }
                    ]
                }]
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            let raw = resp.text().await.unwrap_or_default();
            return Err(format_provider_error(status, &raw, "Gemini transcription failed"));
        }
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        let text = body
            .pointer("/candidates/0/content/parts/0/text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        return Ok(text);
    }

    let mdl = if model.trim().is_empty() {
        "whisper-large-v3-turbo"
    } else {
        model.trim()
    };
    let url = format!("{}/audio/transcriptions", base_url.trim_end_matches('/'));
    let part = reqwest::multipart::Part::bytes(wav_bytes)
        .file_name("dictation.wav")
        .mime_str("audio/wav")
        .map_err(|e| e.to_string())?;
    let mut form = reqwest::multipart::Form::new()
        .part("file", part)
        .text("model", mdl.to_string());
    if !language.trim().is_empty() && language != "auto" {
        form = form.text("language", language.trim().to_string());
    }
    let mut req = client.post(url).multipart(form);
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let raw = resp.text().await.unwrap_or_default();
        return Err(format_provider_error(status, &raw, "Speech transcription failed"));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(body
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string())
}

#[tauri::command]
pub async fn stt_key_set(state: State<'_, AppState>, key: Option<String>) -> Result<bool, String> {
    let trimmed = key.unwrap_or_default().trim().to_string();
    state.kv_set("stt_api_key", &trimmed)?;
    Ok(!trimmed.is_empty())
}

#[tauri::command]
pub async fn stt_key_status(state: State<'_, AppState>) -> Result<Value, String> {
    let base = state.settings.lock().stt_base_url.clone();
    let set = if base.trim().is_empty() {
        !state.kv_get("stt_api_key").unwrap_or_default().trim().is_empty()
    } else {
        !effective_stt_key(&state, &base).is_empty() || is_local_endpoint(&base)
    };
    Ok(json!({ "set": set }))
}

#[tauri::command]
pub async fn stt_test(state: State<'_, AppState>) -> Result<String, String> {
    let base = state.settings.lock().stt_base_url.clone();
    if base.trim().is_empty() {
        return Err("Select a provider and save an API key in Settings → Voice to text".into());
    }
    let key = effective_stt_key(&state, &base);
    if key.is_empty() && !is_local_endpoint(&base) {
        return Err("Add an API key in Settings → Voice to text first".into());
    }

    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("{}/models", base.trim_end_matches('/'));
    let mut req = client.get(url);
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let raw = resp.text().await.unwrap_or_default();
        return Err(format_provider_error(status, &raw, "STT API check failed"));
    }
    Ok(base)
}

#[tauri::command]
pub async fn dictate_toggle(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<String>,
) -> Result<Value, String> {
    if state.dictate_active.load(Ordering::SeqCst) {
        let rec = { ACTIVE_REC.lock().take() };
        state.dictate_active.store(false, Ordering::SeqCst);
        let Some(mut active) = rec else {
            let _ = app.emit("dictation:state", json!({ "state": "idle" }));
            return Ok(json!({ "active": false }));
        };
        active.stop_flag.store(true, Ordering::SeqCst);
        let tgt = active.target.clone();
        let _ = app.emit("dictation:state", json!({ "state": "transcribing", "target": tgt }));

        let _idle_guard = DictateIdleGuard {
            app: app.clone(),
            armed: true,
        };

        let pcm = if let Some(jh) = active.handle.take() {
            tokio::task::spawn_blocking(move || jh.join().unwrap_or_else(|_| Err("Recorder thread panicked".into())))
                .await
                .map_err(|e| e.to_string())??
        } else {
            Vec::new()
        };

        if pcm.len() < 1600 || compute_pcm_peak(&pcm) < 60 {
            let msg = if pcm.len() < 1600 {
                "Recording was too short or silent"
            } else {
                "No microphone input heard — check your default microphone"
            };
            let _ = app.emit("dictation:error", msg);
            return Ok(json!({ "active": false, "error": msg }));
        }

        let wav = build_wav_bytes(&pcm);
        let (base_url, model, lang, paste_opt) = {
            let s = state.settings.lock();
            (
                s.stt_base_url.clone(),
                s.stt_model.clone(),
                s.stt_language.clone(),
                s.dictate_paste,
            )
        };
        let key = effective_stt_key(&state, &base_url);

        let result = if !key.is_empty() || is_local_endpoint(&base_url) {
            transcribe_cloud(&base_url, &model, &lang, &key, wav).await
        } else {
            Err("Add a speech API key in Settings → Voice to text".into())
        };

        let _ = app.emit("dictation:state", json!({ "state": "idle" }));

        return match result {
            Ok(text) if !text.trim().is_empty() => {
                let clean = text.trim().to_string();
                let mut pasted = false;
                if tgt == "clipboard" {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        if cb.set_text(clean.clone()).is_ok() {
                            state
                                .clip_suppress_seq
                                .store(crate::win::clipboard_seq().into(), Ordering::SeqCst);
                        }
                    }
                    if let Some(item) = state.add_clip_text(&clean, Some("Notch Island")) {
                        let _ = app.emit(
                            "clipboard:new",
                            json!({ "clip": item, "own": true, "again": false }),
                        );
                    }
                    if paste_opt {
                        use windows::Win32::UI::Input::KeyboardAndMouse::{
                            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
                            KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_CONTROL, VK_V,
                        };
                        std::thread::sleep(std::time::Duration::from_millis(60));
                        unsafe {
                            let inputs = [
                                INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_CONTROL, wScan: 0, dwFlags: KEYBD_EVENT_FLAGS(0), time: 0, dwExtraInfo: 0 } } },
                                INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_V, wScan: 0, dwFlags: KEYBD_EVENT_FLAGS(0), time: 0, dwExtraInfo: 0 } } },
                                INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_V, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: 0 } } },
                                INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_CONTROL, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: 0 } } },
                            ];
                            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                        }
                        pasted = true;
                    }
                }
                let _ = app.emit(
                    "dictation:done",
                    json!({ "target": tgt, "text": clean, "pasted": pasted }),
                );
                Ok(json!({ "active": false, "text": clean, "pasted": pasted }))
            }
            Ok(_) => {
                let msg = "No speech recognized. Check your microphone input or model settings";
                let _ = app.emit("dictation:error", msg);
                Ok(json!({ "active": false, "error": msg }))
            }
            Err(e) => {
                state.log(&format!("dictation error: {}", e));
                let _ = app.emit("dictation:error", e.clone());
                Ok(json!({ "active": false, "error": e }))
            }
        };
    }

    let (stt_base, stt_key) = {
        let base = state.settings.lock().stt_base_url.clone();
        let key = effective_stt_key(&state, &base);
        (base, key)
    };
    if stt_base.trim().is_empty() || (stt_key.is_empty() && !is_local_endpoint(&stt_base)) {
        let msg = "Configure a Speech API key and provider in Settings → Voice to text";
        let _ = app.emit("dictation:error", msg);
        return Ok(json!({ "active": false, "error": msg }));
    }

    if unsafe { waveInGetNumDevs() } == 0 {
        let msg = "No microphone found on this PC";
        let _ = app.emit("dictation:error", msg);
        return Ok(json!({ "active": false, "error": msg }));
    }

    let tgt = target.unwrap_or_else(|| "clipboard".into());
    let stop_flag = Arc::new(AtomicBool::new(false));
    let abort_flag = Arc::new(AtomicBool::new(false));
    let sf_c = stop_flag.clone();
    let af_c = abort_flag.clone();
    let app_c = app.clone();

    let jh = std::thread::Builder::new()
        .name("island-dictate-rec".into())
        .spawn(move || record_mic_pcm_loop(app_c, sf_c, af_c))
        .map_err(|e| e.to_string())?;

    *ACTIVE_REC.lock() = Some(ActiveRecording {
        target: tgt.clone(),
        stop_flag,
        abort_flag,
        handle: Some(jh),
    });
    state.dictate_active.store(true, Ordering::SeqCst);
    let _ = app.emit("dictation:state", json!({ "state": "recording", "target": tgt }));
    Ok(json!({ "active": true, "target": tgt }))
}

#[tauri::command]
pub async fn dictate_cancel(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    let active_opt = { ACTIVE_REC.lock().take() };
    if let Some(mut active) = active_opt {
        active.abort_flag.store(true, Ordering::SeqCst);
        active.stop_flag.store(true, Ordering::SeqCst);
        if let Some(jh) = active.handle.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = jh.join();
            })
            .await;
        }
    }
    state.dictate_active.store(false, Ordering::SeqCst);
    let _ = app.emit("dictation:state", json!({ "state": "idle" }));
    Ok(true)
}
