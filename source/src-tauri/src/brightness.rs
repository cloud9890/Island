//! Module `src/brightness.rs` — Fast native DDC/CI + WMI COM monitor brightness enumeration and control.

use serde_json::{json, Value};
use windows::core::{w, BSTR, BOOL, PCWSTR};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VariantClear, VariantToInt32, VARIANT, VT_I4, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

fn connect_wmi_root_wmi() -> Option<IWbemServices> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let loc: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = loc
            .ConnectServer(
                &BSTR::from(r"ROOT\WMI"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .ok()?;
        let _ = CoSetProxyBlanket(
            &svc,
            10,
            0,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        );
        Some(svc)
    }
}

fn wmi_read_brightness() -> Option<u32> {
    unsafe {
        let svc = connect_wmi_root_wmi()?;
        let enumerator = svc
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from("SELECT CurrentBrightness FROM WmiMonitorBrightness"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;
        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        if enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned).is_ok() && returned > 0 {
            if let Some(obj) = &objs[0] {
                let mut val = VARIANT::default();
                if obj
                    .Get(w!("CurrentBrightness"), 0, &mut val, None, None)
                    .is_ok()
                {
                    let res = VariantToInt32(&val).ok().map(|v| v.clamp(0, 100) as u32);
                    let _ = VariantClear(&mut val);
                    return res;
                }
            }
        }
        None
    }
}

fn variant_ui1(v: u8) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_UI1;
        inner.Anonymous.bVal = v;
    }
    var
}

fn variant_i4(v: i32) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = v;
    }
    var
}

fn wmi_set_brightness(pct: u32) -> bool {
    unsafe {
        let Some(svc) = connect_wmi_root_wmi() else {
            return false;
        };
        let mut cls: Option<IWbemClassObject> = None;
        if svc
            .GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut cls),
                None,
            )
            .is_err()
        {
            return false;
        }
        let Some(cls) = cls else {
            return false;
        };
        let mut in_sig: Option<IWbemClassObject> = None;
        if cls
            .GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, std::ptr::null_mut())
            .is_err()
        {
            return false;
        }
        let Some(in_sig) = in_sig else {
            return false;
        };
        let Ok(enumerator) = svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT __PATH FROM WmiMonitorBrightnessMethods"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) else {
            return false;
        };
        let mut ok = false;
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            if enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned).is_err() || returned == 0 {
                break;
            }
            if let Some(inst) = &objs[0] {
                let mut path_var = VARIANT::default();
                if inst.Get(w!("__PATH"), 0, &mut path_var, None, None).is_ok() {
                    let bstr_ptr = (*path_var.Anonymous.Anonymous).Anonymous.bstrVal.as_ptr();
                    let path_str = if !bstr_ptr.is_null() {
                        PCWSTR(bstr_ptr).to_string().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let _ = VariantClear(&mut path_var);
                    if !path_str.is_empty() {
                        if let Ok(in_params) = in_sig.SpawnInstance(0) {
                            let v_timeout = variant_i4(1);
                            let v_bright = variant_ui1(pct.min(100) as u8);
                            let _ = in_params.Put(w!("Timeout"), 0, &v_timeout, 0);
                            let _ = in_params.Put(w!("Brightness"), 0, &v_bright, 0);
                            if svc
                                .ExecMethod(
                                    &BSTR::from(&path_str),
                                    &BSTR::from("WmiSetBrightness"),
                                    WBEM_GENERIC_FLAG_TYPE(0),
                                    None,
                                    &in_params,
                                    None,
                                    None,
                                )
                                .is_ok()
                            {
                                ok = true;
                            }
                        }
                    }
                }
            }
        }
        ok
    }
}

struct MonHandle {
    id: String,
    name: String,
    hmon: HMONITOR,
}

fn enum_hmonitors() -> Vec<MonHandle> {
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let vec = &mut *(data.0 as *mut Vec<MonHandle>);
        let idx = vec.len();
        vec.push(MonHandle {
            id: format!("mon-{}", idx),
            name: format!("Display {}", idx + 1),
            hmon,
        });
        BOOL(1)
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(cb),
            LPARAM(&mut out as *mut Vec<MonHandle> as isize),
        );
    }
    out
}

#[tauri::command]
pub async fn brightness_list() -> Result<Value, String> {
    tokio::task::spawn_blocking(|| {
        let mons = enum_hmonitors();
        let mut out = Vec::new();
        unsafe {
            for m in mons {
                let mut count = 0u32;
                if GetNumberOfPhysicalMonitorsFromHMONITOR(m.hmon, &mut count).is_ok() && count > 0
                {
                    let mut pms = vec![PHYSICAL_MONITOR::default(); count as usize];
                    if GetPhysicalMonitorsFromHMONITOR(m.hmon, &mut pms).is_ok() {
                        let mut min = 0u32;
                        let mut cur = 0u32;
                        let mut max = 100u32;
                        if GetMonitorBrightness(
                            pms[0].hPhysicalMonitor,
                            &mut min,
                            &mut cur,
                            &mut max,
                        ) != 0
                        {
                            let pct = if max > min {
                                ((cur - min) * 100) / (max - min)
                            } else {
                                cur
                            };
                            let raw_desc = pms[0].szPhysicalMonitorDescription;
                            let name = String::from_utf16_lossy(&raw_desc)
                                .trim_end_matches('\0')
                                .to_string();
                            out.push(json!({
                                "id": m.id,
                                "name": if name.is_empty() { m.name } else { name },
                                "level": pct
                            }));
                        }
                        let _ = DestroyPhysicalMonitors(&pms);
                    }
                }
            }
        }
        if out.is_empty() {
            if let Some(pct) = wmi_read_brightness() {
                out.push(json!({
                    "id": "wmi-0",
                    "name": "Built-in Display",
                    "level": pct.min(100)
                }));
            }
        }
        json!(out)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn brightness_set(id: Option<String>, level: Option<u32>) -> Result<Value, String> {
    let target = id.unwrap_or_else(|| "all".into());
    let pct = level.unwrap_or(50).min(100);
    tokio::task::spawn_blocking(move || {
        if target == "wmi-0" {
            let _ = wmi_set_brightness(pct);
            return;
        }
        let mons = enum_hmonitors();
        let mut ddc_hit = false;
        unsafe {
            for m in mons {
                if target != "all" && m.id != target {
                    continue;
                }
                let mut count = 0u32;
                if GetNumberOfPhysicalMonitorsFromHMONITOR(m.hmon, &mut count).is_ok() && count > 0
                {
                    let mut pms = vec![PHYSICAL_MONITOR::default(); count as usize];
                    if GetPhysicalMonitorsFromHMONITOR(m.hmon, &mut pms).is_ok() {
                        let mut min = 0u32;
                        let mut cur = 0u32;
                        let mut max = 100u32;
                        if GetMonitorBrightness(
                            pms[0].hPhysicalMonitor,
                            &mut min,
                            &mut cur,
                            &mut max,
                        ) != 0
                        {
                            let val = min + ((max - min) * pct) / 100;
                            if SetMonitorBrightness(pms[0].hPhysicalMonitor, val) != 0 {
                                ddc_hit = true;
                            }
                        }
                        let _ = DestroyPhysicalMonitors(&pms);
                    }
                }
            }
        }
        if !ddc_hit && (target == "all" || target.starts_with("wmi")) {
            let _ = wmi_set_brightness(pct);
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    brightness_list().await
}
