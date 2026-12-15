//! Module `src/player_audio.rs` — Per-application WASAPI audio session mixer.

use serde_json::{json, Value};
use std::path::Path;
use windows::core::Interface;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionStateActive, IAudioSessionControl, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

pub(crate) fn pid_to_name(pid: u32) -> String {
    if pid == 0 {
        return "System Sounds".into();
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("PID {}", pid);
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            Path::new(&full)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&full)
                .to_string()
        } else {
            format!("PID {}", pid)
        }
    }
}

#[tauri::command]
pub async fn mixer_list() -> Result<Value, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| e.to_string())?;
        let mgr: IAudioSessionManager2 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let list = mgr.GetSessionEnumerator().map_err(|e| e.to_string())?;
        let count = list.GetCount().unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count {
            if let Ok(ctrl) = list.GetSession(i) {
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else { continue };
                let pid = ctrl2.GetProcessId().unwrap_or(0);
                let id = ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .map(|pw| {
                        let s = pw.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(pw.0 as *const _));
                        s
                    })
                    .unwrap_or_else(|| format!("session-{}", i));
                let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else { continue };
                let state = ctrl
                    .cast::<IAudioSessionControl>()
                    .and_then(|c| c.GetState())
                    .ok();
                let playing = state == Some(AudioSessionStateActive);
                let volume = vol.GetMasterVolume().unwrap_or(1.0).clamp(0.0, 1.0);
                let mute = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                out.push(json!({
                    "id": id,
                    "pid": pid,
                    "name": pid_to_name(pid),
                    "volume": volume,
                    "muted": mute,
                    "playing": playing,
                    "icon": Value::Null
                }));
            }
        }
        Ok(json!(out))
    }
}

#[tauri::command]
pub async fn mixer_set(
    id: Option<String>,
    level: Option<f32>,
    mute: Option<bool>,
) -> Result<bool, String> {
    let target = id.unwrap_or_default();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| e.to_string())?;
        let mgr: IAudioSessionManager2 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let list = mgr.GetSessionEnumerator().map_err(|e| e.to_string())?;
        let count = list.GetCount().unwrap_or(0);
        for i in 0..count {
            if let Ok(ctrl) = list.GetSession(i) {
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else { continue };
                let sid = ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .map(|pw| {
                        let s = pw.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(pw.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                if sid == target {
                    if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                        if let Some(lvl) = level {
                            let scalar = if lvl > 1.0 { lvl / 100.0 } else { lvl }.clamp(0.0, 1.0);
                            let _ = vol.SetMasterVolume(scalar, std::ptr::null());
                        }
                        if let Some(m) = mute {
                            let _ = vol.SetMute(m, std::ptr::null());
                        }
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}
