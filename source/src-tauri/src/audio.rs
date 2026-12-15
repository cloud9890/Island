//! Module `src/audio.rs` — Windows Core Audio (WASAPI) master volume, mic mute, and endpoint enumeration.

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use windows::core::{IUnknown, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole,
    IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};

fn with_endpoint_volume<T, F: FnOnce(&IAudioEndpointVolume) -> Result<T, String>>(
    flow: EDataFlow,
    f: F,
) -> Result<T, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(flow, eConsole)
            .map_err(|e| e.to_string())?;
        let vol: IAudioEndpointVolume = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        f(&vol)
    }
}

pub fn current_audio_summary() -> Value {
    let (level, muted) = with_endpoint_volume(eRender, |v| unsafe {
        let lvl = v.GetMasterVolumeLevelScalar().unwrap_or(0.5).clamp(0.0, 1.0);
        let m = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        Ok((lvl, m))
    })
    .unwrap_or((0.5, false));

    let mic_muted = with_endpoint_volume(eCapture, |v| unsafe {
        Ok(v.GetMute().map(|b| b.as_bool()).unwrap_or(false))
    })
    .unwrap_or(false);

    let device = enumerate_endpoints(eRender)
        .into_iter()
        .find(|d| d.get("isDefault").and_then(|v| v.as_bool()) == Some(true))
        .and_then(|d| d.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| "Speakers".into());

    json!({
        "level": level,
        "volume": (level * 100.0).round() as u32,
        "muted": muted,
        "micMuted": mic_muted,
        "device": device
    })
}

fn enumerate_endpoints(flow: EDataFlow) -> Vec<Value> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return vec![];
        };
        let default_id = enumerator
            .GetDefaultAudioEndpoint(flow, eConsole)
            .ok()
            .and_then(|d| d.GetId().ok())
            .map(|pw| {
                let s = pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pw.0 as *const _));
                s
            })
            .unwrap_or_default();

        let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return vec![];
        };
        let count = coll.GetCount().unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count {
            if let Ok(dev) = coll.Item(i) {
                let id = dev
                    .GetId()
                    .ok()
                    .map(|pw| {
                        let s = pw.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(pw.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                let name = dev
                    .OpenPropertyStore(STGM_READ)
                    .ok()
                    .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName).ok())
                    .and_then(|pv| PropVariantToStringAlloc(&pv).ok())
                    .map(|pw| {
                        let s = pw.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(pw.0 as *const _));
                        s
                    })
                    .unwrap_or_else(|| id.clone());
                out.push(json!({
                    "id": id,
                    "name": name,
                    "default": id == default_id,
                    "chosen": false
                }));
            }
        }
        out
    }
}

#[tauri::command]
pub async fn audio_devices() -> Result<Value, String> {
    Ok(json!(enumerate_endpoints(eRender)))
}

#[tauri::command]
pub async fn audio_inputs() -> Result<Value, String> {
    Ok(json!(enumerate_endpoints(eCapture)))
}

#[repr(C)]
struct IPolicyConfigVtbl {
    base: windows::core::IUnknown_Vtbl,
    get_mix_format: usize,
    get_device_format: usize,
    reset_device_format: usize,
    set_device_format: usize,
    get_processing_period: usize,
    set_processing_period: usize,
    get_share_mode: usize,
    set_share_mode: usize,
    get_property_value: usize,
    set_property_value: usize,
    set_default_endpoint: unsafe extern "system" fn(
        this: *mut std::ffi::c_void,
        wsz_device_id: PCWSTR,
        role: ERole,
    ) -> HRESULT,
    set_endpoint_visibility: usize,
}

fn set_default_endpoint_com(device_id: &str) -> bool {
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    const CLSID_POLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x294935ce_f637_4e7c_a41b_ab255460b862);
    const IID_POLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x568b9108_44bf_40b4_9006_86afe5b5a620);

    let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        for (clsid, iid) in [
            (&CLSID_POLICY_CONFIG, &IID_POLICY_CONFIG),
            (&CLSID_POLICY_CONFIG_VISTA, &IID_POLICY_CONFIG_VISTA),
        ] {
            let Ok(unk) = CoCreateInstance::<_, IUnknown>(clsid, None, CLSCTX_ALL) else {
                continue;
            };
            let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            if unk.query(iid, &mut ptr).is_ok() && !ptr.is_null() {
                let vtbl = *(ptr as *const *const IPolicyConfigVtbl);
                let mut ok = true;
                for role in [eConsole, eMultimedia, eCommunications] {
                    if ((*vtbl).set_default_endpoint)(ptr, PCWSTR(wide.as_ptr()), role).is_err() {
                        ok = false;
                    }
                }
                let _owned = IUnknown::from_raw(ptr);
                return ok;
            }
        }
    }
    false
}

#[tauri::command]
pub async fn audio_set_default(app: AppHandle, id: Option<String>) -> Result<bool, String> {
    let target = id.unwrap_or_default();
    if target.is_empty() {
        return Ok(false);
    }
    let ok = set_default_endpoint_com(&target);
    let sum = current_audio_summary();
    let _ = app.emit("audio:state", json!({ "state": sum, "reason": "device" }));
    Ok(ok)
}

#[tauri::command]
pub async fn volume_set(app: AppHandle, level: Option<f32>) -> Result<Value, String> {
    let raw = level.unwrap_or(0.5);
    let scalar = if raw > 1.0 { raw / 100.0 } else { raw }.clamp(0.0, 1.0);
    with_endpoint_volume(eRender, |v| unsafe {
        v.SetMasterVolumeLevelScalar(scalar, std::ptr::null())
            .map_err(|e| e.to_string())?;
        if scalar > 0.0 {
            let _ = v.SetMute(false, std::ptr::null());
        }
        Ok(())
    })?;
    let sum = current_audio_summary();
    let _ = app.emit("audio:state", json!({ "state": sum.clone(), "reason": "volume" }));
    Ok(sum)
}

#[tauri::command]
pub async fn volume_step(app: AppHandle, delta: Option<f32>) -> Result<Value, String> {
    let raw = delta.unwrap_or(0.02);
    let step = if raw.abs() > 1.0 { raw / 100.0 } else { raw };
    with_endpoint_volume(eRender, |v| unsafe {
        let cur = v.GetMasterVolumeLevelScalar().unwrap_or(0.5);
        let next = (cur + step).clamp(0.0, 1.0);
        v.SetMasterVolumeLevelScalar(next, std::ptr::null())
            .map_err(|e| e.to_string())
    })?;
    let sum = current_audio_summary();
    let _ = app.emit("audio:state", json!({ "state": sum.clone(), "reason": "volume" }));
    Ok(sum)
}

#[tauri::command]
pub async fn volume_mute_toggle(app: AppHandle) -> Result<Value, String> {
    with_endpoint_volume(eRender, |v| unsafe {
        let m = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        v.SetMute(!m, std::ptr::null()).map_err(|e| e.to_string())
    })?;
    let sum = current_audio_summary();
    let _ = app.emit("audio:state", json!({ "state": sum.clone(), "reason": "volume" }));
    Ok(sum)
}

#[tauri::command]
pub async fn mic_toggle(app: AppHandle) -> Result<Value, String> {
    with_endpoint_volume(eCapture, |v| unsafe {
        let m = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        v.SetMute(!m, std::ptr::null()).map_err(|e| e.to_string())
    })?;
    let sum = current_audio_summary();
    let _ = app.emit("audio:state", json!({ "state": sum.clone(), "reason": "mic" }));
    Ok(sum)
}
