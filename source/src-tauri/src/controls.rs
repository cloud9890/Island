//! Module `src/controls.rs` — System load, battery, power actions, Wi-Fi, Bluetooth, and quick toggles.

use crate::state::AppState;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Instant;
use tauri::{AppHandle, Emitter, State};
use windows::core::GUID;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Devices::Bluetooth::{
    BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio,
    BluetoothFindNextDevice, BluetoothFindNextRadio, BluetoothFindRadioClose,
    BluetoothSetServiceState, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS,
    BLUETOOTH_FIND_RADIO_PARAMS, BLUETOOTH_SERVICE_DISABLE, BLUETOOTH_SERVICE_ENABLE,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW, SetupDiGetDeviceRegistryPropertyW,
    DIGCF_ALLCLASSES, DIGCF_PRESENT, SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SP_DEVINFO_DATA,
};
use windows::Win32::Devices::Properties::{DEVPROPTYPE, DEVPROP_TYPE_BYTE};
use windows::Win32::Foundation::{
    CloseHandle, DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, FILETIME, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable, GetIfTable2, IF_OPER_STATUS_OPERATIONAL, MIB_IFROW, MIB_IFTABLE,
    MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::MediaConnectStateConnected;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};
use windows::Win32::System::Power::{
    GetPwrCapabilities, GetSystemPowerStatus, SYSTEM_POWER_CAPABILITIES, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, EWX_REBOOT, EWX_SHUTDOWN, SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};
use winreg::enums::*;
use winreg::RegKey;

const CREATE_NO_WINDOW: u32 = 0x08000000;

static PREV_CPU: Mutex<Option<(u64, u64, Instant, f64)>> = Mutex::new(None);
static PREV_NET: Mutex<Option<(u64, u64, Instant, u64, u64)>> = Mutex::new(None);

struct GpuPdhState {
    query: isize,
    counter: isize,
    primed: bool,
    last_val: Option<f64>,
    last_at: Instant,
}
static GPU_PDH: Mutex<Option<GpuPdhState>> = Mutex::new(None);

fn read_gpu_usage_pct() -> Option<f64> {
    unsafe {
        let mut guard = GPU_PDH.lock();
        if guard.is_none() {
            let mut q = PDH_HQUERY::default();
            if PdhOpenQueryW(None, 0, &mut q) != 0 {
                return None;
            }
            let path: Vec<u16> = "\\GPU Engine(*engtype_3D)\\Utilization Percentage\0"
                .encode_utf16()
                .collect();
            let mut c = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(q, windows::core::PCWSTR(path.as_ptr()), 0, &mut c) != 0 {
                return None;
            }
            let _ = PdhCollectQueryData(q);
            *guard = Some(GpuPdhState {
                query: q.0 as isize,
                counter: c.0 as isize,
                primed: true,
                last_val: Some(0.0),
                last_at: Instant::now(),
            });
            return Some(0.0);
        }
        let st = guard.as_mut()?;
        if st.last_at.elapsed().as_secs_f64() < 0.25 {
            return st.last_val;
        }
        let q = PDH_HQUERY(st.query as *mut _);
        let c = PDH_HCOUNTER(st.counter as *mut _);
        if PdhCollectQueryData(q) != 0 || !st.primed {
            return st.last_val;
        }
        let mut buf_size = 0u32;
        let mut item_count = 0u32;
        let _ = PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut buf_size, &mut item_count, None);
        if buf_size == 0 || item_count == 0 {
            st.last_val = Some(0.0);
            st.last_at = Instant::now();
            return Some(0.0);
        }
        let mut buf = vec![0u8; buf_size as usize];
        let ptr = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut buf_size, &mut item_count, Some(ptr))
            == 0
        {
            let items = std::slice::from_raw_parts(ptr, item_count as usize);
            let mut sum = 0.0f64;
            for it in items {
                if it.FmtValue.CStatus == 0 {
                    let v = it.FmtValue.Anonymous.doubleValue;
                    if v.is_finite() && v > 0.0 {
                        sum += v;
                    }
                }
            }
            let pct = (sum.clamp(0.0, 100.0) * 10.0).round() / 10.0;
            st.last_val = Some(pct);
            st.last_at = Instant::now();
            return Some(pct);
        }
        st.last_val
    }
}

pub fn detect_vpn_adapter_from_if_table() -> Option<String> {
    detect_vpn_adapters_all()
        .into_iter()
        .find(|(_, on)| *on)
        .map(|(name, _)| name)
}

pub fn detect_vpn_adapters_all() -> Vec<(String, bool)> {
    with_if_table(|rows| {
        let mut out = Vec::new();
        for row in rows {
            if row.dwType == 24 {
                continue;
            }
            let len = row
                .bDescr
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(row.bDescr.len());
            let desc = String::from_utf8_lossy(&row.bDescr[..len]).to_string();
            let low = desc.to_lowercase();
            if low.contains("wan miniport")
                || low.contains("kernel debug")
                || low.contains("wi-fi direct")
            {
                continue;
            }
            if low.contains("wireguard")
                || low.contains("wintun")
                || low.contains("tailscale")
                || low.contains("proton")
                || low.contains("mullvad")
                || low.contains("nord")
                || low.contains("windscribe")
                || low.contains("amnezia")
                || low.contains("outline")
                || low.contains("happ")
                || low.contains("karing")
                || low.contains("v2ray")
                || low.contains("tap-windows")
                || low.contains("openvpn")
                || low.contains("cloudflare")
                || low.contains("warp")
                || (low.contains("vpn") && !low.contains("wan miniport"))
            {
                let on = row.dwOperStatus == IF_OPER_STATUS_OPERATIONAL;
                out.push((desc, on));
            }
        }
        out
    })
}

fn with_if_table<F: FnOnce(&[MIB_IFROW]) -> T, T: Default>(f: F) -> T {
    unsafe {
        let mut size = 0u32;
        let rc = GetIfTable(None, &mut size, false);
        if rc != ERROR_INSUFFICIENT_BUFFER.0 && size == 0 {
            return T::default();
        }
        let mut buf = vec![0u8; size as usize];
        let ptr = buf.as_mut_ptr() as *mut MIB_IFTABLE;
        if GetIfTable(Some(ptr), &mut size, false) != 0 {
            return T::default();
        }
        let count = (*ptr).dwNumEntries as usize;
        let rows = std::slice::from_raw_parts((*ptr).table.as_ptr(), count);
        f(rows)
    }
}

pub fn read_battery_status() -> Value {
    unsafe {
        let mut sps = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut sps).is_ok()
            && sps.BatteryFlag != 128
            && sps.BatteryLifePercent <= 100
        {
            let plugged = sps.ACLineStatus == 1;
            let charging = (sps.BatteryFlag & 8) != 0 || (plugged && sps.BatteryLifePercent < 100);
            let saver = sps.SystemStatusFlag == 1;
            json!({
                "percent": sps.BatteryLifePercent,
                "plugged": plugged,
                "charging": charging,
                "saver": saver
            })
        } else {
            Value::Null
        }
    }
}

pub fn read_system_load() -> Value {
    let cpu = unsafe {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            let idle_u = ft_to_u64(idle);
            let total_u = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
            let now = Instant::now();
            let mut prev = PREV_CPU.lock();
            if let Some((p_idle, p_total, p_at, last_pct)) = *prev {
                if now.duration_since(p_at).as_secs_f64() < 0.25 {
                    last_pct
                } else {
                    let d_total = total_u.saturating_sub(p_total);
                    let d_idle = idle_u.saturating_sub(p_idle);
                    let pct = if d_total > 0 {
                        let raw = ((d_total.saturating_sub(d_idle)) as f64 / d_total as f64) * 100.0;
                        (raw.clamp(0.0, 100.0) * 10.0).round() / 10.0
                    } else {
                        last_pct
                    };
                    *prev = Some((idle_u, total_u, now, pct));
                    pct
                }
            } else {
                *prev = Some((idle_u, total_u, now, 0.0));
                0.0
            }
        } else {
            0.0
        }
    };

    let (mem_pct, mem_used, mem_total) = unsafe {
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut mem).is_ok() {
            let total = mem.ullTotalPhys;
            let used = total.saturating_sub(mem.ullAvailPhys);
            (mem.dwMemoryLoad as f64, used, total)
        } else {
            (0.0, 0u64, 0u64)
        }
    };

    let (rx_total, tx_total) = unsafe {
        let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table_ptr).is_ok() && !table_ptr.is_null() {
            let table = &*table_ptr;
            let rows = std::slice::from_raw_parts(table.Table.as_ptr(), table.NumEntries as usize);
            let mut rx = 0u64;
            let mut tx = 0u64;
            for row in rows {
                // Skip loopback (dwType == 24) and NDIS lightweight filter interfaces
                let is_filter = (row.InterfaceAndOperStatusFlags._bitfield & 0x02) != 0;
                if row.Type == 24
                    || is_filter
                    || row.OperStatus.0 != 1
                    || row.MediaConnectState != MediaConnectStateConnected
                {
                    continue;
                }
                rx = rx.saturating_add(row.InOctets);
                tx = tx.saturating_add(row.OutOctets);
            }
            FreeMibTable(table_ptr as *const std::ffi::c_void);
            (rx, tx)
        } else {
            with_if_table(|rows| {
                let mut rx = 0u64;
                let mut tx = 0u64;
                for row in rows {
                    if row.dwType == 24 || row.dwOperStatus != IF_OPER_STATUS_OPERATIONAL {
                        continue;
                    }
                    rx = rx.saturating_add(row.dwInOctets as u64);
                    tx = tx.saturating_add(row.dwOutOctets as u64);
                }
                (rx, tx)
            })
        }
    };

    let (down_bps, up_bps) = {
        let now = Instant::now();
        let mut prev = PREV_NET.lock();
        if let Some((p_rx, p_tx, p_at, last_down, last_up)) = *prev {
            let secs = now.duration_since(p_at).as_secs_f64();
            if secs < 0.15 {
                (last_down, last_up)
            } else {
                let d_rx = rx_total.saturating_sub(p_rx);
                let d_tx = tx_total.saturating_sub(p_tx);
                let down = if d_rx as f64 / secs < 5_000_000_000.0 {
                    (d_rx as f64 / secs) as u64
                } else {
                    0
                };
                let up = if d_tx as f64 / secs < 5_000_000_000.0 {
                    (d_tx as f64 / secs) as u64
                } else {
                    0
                };
                *prev = Some((rx_total, tx_total, now, down, up));
                (down, up)
            }
        } else {
            *prev = Some((rx_total, tx_total, now, 0, 0));
            (0, 0)
        }
    };

    let gpu_pct = read_gpu_usage_pct();

    json!({
        "cpu": cpu,
        "memory": mem_pct,
        "memoryUsed": mem_used,
        "memoryTotal": mem_total,
        "gpu": gpu_pct,
        "up": up_bps,
        "down": down_bps
    })
}

fn bt_kind_from_cod(cod: u32) -> &'static str {
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    match major {
        0x01 => "computer",
        0x02 => "phone",
        0x04 => "audio",
        0x05 => {
            if minor == 0x01 || minor == 0x02 {
                "gamepad"
            } else if (minor & 0x10) != 0 {
                "keyboard"
            } else if (minor & 0x20) != 0 {
                "mouse"
            } else {
                "other"
            }
        }
        _ => "other",
    }
}

fn extract_mac12_from_instance_id(inst: &str) -> Option<String> {
    let upper = inst.to_ascii_uppercase();
    for marker in ["DEV_", "_"] {
        let mut pos = 0;
        while let Some(found) = upper[pos..].find(marker) {
            let start = pos + found + marker.len();
            if start + 12 <= upper.len() {
                let cand = &upper[start..start + 12];
                if cand.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Some(cand.to_string());
                }
            }
            pos = start;
        }
    }
    None
}

fn read_pnp_bt_batteries() -> (
    std::collections::HashMap<String, u8>,
    std::collections::HashMap<String, u8>,
) {
    let mut by_mac = std::collections::HashMap::new();
    let mut by_name = std::collections::HashMap::new();
    // DEVPKEY_Bluetooth_Battery = {104EA319-6EE2-4701-BD47-8DDBF425BBE5}, pid = 2
    const DEVPKEY_BT_BATTERY: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
        pid: 2,
    };

    let enumerators = ["BTHENUM", "BTHLEDevice", "BTH"];
    unsafe {
        for enum_name in enumerators {
            let wide_enum: Vec<u16> = enum_name.encode_utf16().chain(std::iter::once(0)).collect();
            let Ok(dev_info) = SetupDiGetClassDevsW(
                None,
                windows::core::PCWSTR(wide_enum.as_ptr()),
                None,
                DIGCF_PRESENT | DIGCF_ALLCLASSES,
            ) else {
                continue;
            };
            let mut idx = 0u32;
            loop {
                let mut dev_data = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ..Default::default()
                };
                if SetupDiEnumDeviceInfo(dev_info, idx, &mut dev_data).is_err() {
                    break;
                }
                idx += 1;

                let mut prop_type = DEVPROPTYPE::default();
                let mut batt_byte = [0u8; 4];
                let mut req_size = 0u32;
                if SetupDiGetDevicePropertyW(
                    dev_info,
                    &dev_data,
                    &DEVPKEY_BT_BATTERY,
                    &mut prop_type,
                    Some(&mut batt_byte),
                    Some(&mut req_size),
                    0,
                )
                .is_ok()
                    && prop_type == DEVPROP_TYPE_BYTE
                    && batt_byte[0] <= 100
                {
                    let pct = batt_byte[0];
                    let mut id_buf = [0u16; 512];
                    let mut id_len = 0u32;
                    if SetupDiGetDeviceInstanceIdW(
                        dev_info,
                        &dev_data,
                        Some(&mut id_buf),
                        Some(&mut id_len),
                    )
                    .is_ok()
                    {
                        let inst = String::from_utf16_lossy(
                            &id_buf[..id_len.saturating_sub(1) as usize],
                        );
                        if let Some(mac) = extract_mac12_from_instance_id(&inst) {
                            by_mac.entry(mac).or_insert(pct);
                        }
                    }
                    for prop in [SPDRP_FRIENDLYNAME, SPDRP_DEVICEDESC] {
                        let mut nbuf = [0u8; 512];
                        let mut rtype = 0u32;
                        let mut rlen = 0u32;
                        if SetupDiGetDeviceRegistryPropertyW(
                            dev_info,
                            &dev_data,
                            prop,
                            Some(&mut rtype),
                            Some(&mut nbuf),
                            Some(&mut rlen),
                        )
                        .is_ok()
                            && rlen >= 2
                        {
                            let u16_slice = std::slice::from_raw_parts(
                                nbuf.as_ptr() as *const u16,
                                (rlen as usize) / 2,
                            );
                            let end = u16_slice
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(u16_slice.len());
                            let nm = String::from_utf16_lossy(&u16_slice[..end])
                                .trim()
                                .to_ascii_lowercase();
                            if !nm.is_empty() {
                                by_name.entry(nm).or_insert(pct);
                            }
                        }
                    }
                }
            }
            let _ = SetupDiDestroyDeviceInfoList(dev_info);
        }
    }
    (by_mac, by_name)
}

pub fn read_bt_devices() -> Vec<Value> {
    let mut out = Vec::new();
    let (batt_macs, batt_names) = read_pnp_bt_batteries();
    unsafe {
        let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: true.into(),
            fReturnRemembered: true.into(),
            fReturnUnknown: false.into(),
            fReturnConnected: true.into(),
            fIssueInquiry: false.into(),
            cTimeoutMultiplier: 0,
            hRadio: HANDLE::default(),
        };
        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        let Ok(h_find) = BluetoothFindFirstDevice(&params, &mut info) else {
            return out;
        };
        loop {
            let len = info
                .szName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szName.len());
            let name = String::from_utf16_lossy(&info.szName[..len]).trim().to_string();
            let addr = info.Address.Anonymous.ullLong;
            let id = format!("{:012X}", addr);
            let connected = info.fConnected.as_bool();
            let kind = bt_kind_from_cod(info.ulClassofDevice);
            let battery = if connected {
                let low_name = name.to_ascii_lowercase();
                batt_macs
                    .get(&id)
                    .copied()
                    .or_else(|| {
                        batt_names
                            .iter()
                            .find(|(k, _)| !low_name.is_empty() && (k.contains(&low_name) || low_name.contains(k.as_str())))
                            .map(|(_, v)| *v)
                    })
                    .map(|p| json!(p))
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            out.push(json!({
                "id": id,
                "name": if name.is_empty() { format!("Bluetooth {:012X}", addr) } else { name },
                "kind": kind,
                "connected": connected,
                "battery": battery,
                "switchable": true
            }));
            if BluetoothFindNextDevice(h_find, &mut info).is_err() {
                break;
            }
        }
        let _ = BluetoothFindDeviceClose(h_find);
    }
    out.sort_by(|a, b| {
        let ac = a.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
        let bc = b.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
        bc.cmp(&ac)
    });
    out
}

#[tauri::command]
pub async fn system_load() -> Result<Value, String> {
    tokio::task::spawn_blocking(read_system_load)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn bt_devices() -> Result<Value, String> {
    let devs = tokio::task::spawn_blocking(read_bt_devices)
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!(devs))
}

#[inline]
fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn enum_bt_radios() -> Vec<HANDLE> {
    unsafe {
        let mut radios = Vec::new();
        let params = BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        };
        let mut h_radio = HANDLE::default();
        if let Ok(h_find) = BluetoothFindFirstRadio(&params, &mut h_radio) {
            if !h_radio.0.is_null() {
                radios.push(h_radio);
            }
            loop {
                let mut next = HANDLE::default();
                if BluetoothFindNextRadio(h_find, &mut next).is_ok() && !next.0.is_null() {
                    radios.push(next);
                } else {
                    break;
                }
            }
            let _ = BluetoothFindRadioClose(h_find);
        }
        radios
    }
}

#[tauri::command]
pub async fn bt_switch(
    app: AppHandle,
    id: Option<String>,
    on: Option<bool>,
) -> Result<bool, String> {
    let target = id.unwrap_or_default().trim().to_ascii_uppercase();
    if target.is_empty() {
        return Ok(false);
    }
    let want = on.unwrap_or(true);
    let ok = tokio::task::spawn_blocking(move || unsafe {
        const UUID_AUDIO_SINK: GUID = GUID::from_u128(0x0000110b_0000_1000_8000_00805f9b34fb);
        const UUID_AV_REMOTE: GUID = GUID::from_u128(0x0000110c_0000_1000_8000_00805f9b34fb);
        const UUID_HANDSFREE: GUID = GUID::from_u128(0x0000111e_0000_1000_8000_00805f9b34fb);
        const UUID_HEADSET: GUID = GUID::from_u128(0x00001108_0000_1000_8000_00805f9b34fb);
        const UUID_HID: GUID = GUID::from_u128(0x00001124_0000_1000_8000_00805f9b34fb);

        let radios = enum_bt_radios();
        let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: true.into(),
            fReturnRemembered: true.into(),
            fReturnUnknown: false.into(),
            fReturnConnected: true.into(),
            fIssueInquiry: false.into(),
            cTimeoutMultiplier: 0,
            hRadio: HANDLE::default(),
        };
        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        let Ok(h_find) = BluetoothFindFirstDevice(&params, &mut info) else {
            for r in radios {
                let _ = CloseHandle(r);
            }
            return false;
        };
        let mut matched = false;
        let mut toggled = false;
        loop {
            let id_str = format!("{:012X}", info.Address.Anonymous.ullLong);
            if id_str == target {
                matched = true;
                let flags = if want {
                    BLUETOOTH_SERVICE_ENABLE
                } else {
                    BLUETOOTH_SERVICE_DISABLE
                };
                let svcs = [
                    UUID_AUDIO_SINK,
                    UUID_AV_REMOTE,
                    UUID_HANDSFREE,
                    UUID_HEADSET,
                    UUID_HID,
                ];
                if radios.is_empty() {
                    for svc in svcs {
                        if BluetoothSetServiceState(None, &info, &svc, flags) == 0 {
                            toggled = true;
                        }
                    }
                } else {
                    for &r in &radios {
                        for svc in svcs {
                            if BluetoothSetServiceState(Some(r), &info, &svc, flags) == 0 {
                                toggled = true;
                            }
                        }
                    }
                }
                break;
            }
            if BluetoothFindNextDevice(h_find, &mut info).is_err() {
                break;
            }
        }
        let _ = BluetoothFindDeviceClose(h_find);
        for r in radios {
            let _ = CloseHandle(r);
        }
        matched && toggled
    })
    .await
    .map_err(|e| e.to_string())?;
    let _ = app.emit("bt:devices", json!(read_bt_devices()));
    Ok(ok)
}

pub fn current_wifi_ssid() -> Option<String> {
    let out = Command::new("netsh")
        .args(["wlan", "show", "interfaces"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut state_connected = false;
    let mut ssid = None;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("State") && l.contains("connected") && !l.contains("disconnected") {
            state_connected = true;
        } else if l.starts_with("SSID") && !l.starts_with("BSSID") {
            if let Some((_, val)) = l.split_once(':') {
                let s = val.trim().to_string();
                if !s.is_empty() {
                    ssid = Some(s);
                }
            }
        }
    }
    if state_connected {
        ssid
    } else {
        None
    }
}

#[tauri::command]
pub async fn wifi_networks() -> Result<Value, String> {
    tokio::task::spawn_blocking(|| {
        let connected = current_wifi_ssid();
        let out = Command::new("netsh")
            .args(["wlan", "show", "networks", "mode=bssid"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let Ok(output) = out else {
            return Ok(json!([]));
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let mut nets: Vec<Value> = Vec::new();
        let mut cur_ssid: Option<String> = None;
        for line in text.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("SSID ") {
                if let Some((_, name)) = rest.split_once(':') {
                    let ssid = name.trim().to_string();
                    if !ssid.is_empty() {
                        cur_ssid = Some(ssid.clone());
                        let is_conn = connected
                            .as_ref()
                            .map(|c| c.eq_ignore_ascii_case(&ssid))
                            .unwrap_or(false);
                        nets.push(json!({
                            "ssid": ssid,
                            "bars": 3,
                            "secure": true,
                            "connected": is_conn
                        }));
                    } else {
                        cur_ssid = None;
                    }
                }
            } else if cur_ssid.is_some() {
                if l.starts_with("Authentication") {
                    if let Some(last) = nets.last_mut() {
                        last["secure"] = json!(!l.contains("Open"));
                    }
                } else if l.starts_with("Signal") {
                    if let Some((_, pct_str)) = l.split_once(':') {
                        let pct: u32 = pct_str
                            .trim()
                            .trim_end_matches('%')
                            .parse()
                            .unwrap_or(60);
                        let bars = if pct >= 75 {
                            4
                        } else if pct >= 50 {
                            3
                        } else if pct >= 25 {
                            2
                        } else {
                            1
                        };
                        if let Some(last) = nets.last_mut() {
                            last["bars"] = json!(bars);
                        }
                    }
                }
            }
        }
        nets.sort_by(|a, b| {
            let ac = a.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
            let bc = b.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
            let ab = a.get("bars").and_then(|v| v.as_u64()).unwrap_or(0);
            let bb = b.get("bars").and_then(|v| v.as_u64()).unwrap_or(0);
            bc.cmp(&ac).then(bb.cmp(&ab))
        });
        Ok(json!(nets))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn has_wlan_profile(ssid: &str) -> bool {
    let Ok(out) = Command::new("netsh")
        .args(["wlan", "show", "profiles"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some((_, val)) = line.split_once(':') {
            if val.trim().eq_ignore_ascii_case(ssid) {
                return true;
            }
        }
    }
    false
}

#[tauri::command]
pub async fn wifi_join(
    state: State<'_, AppState>,
    ssid: Option<String>,
    password: Option<String>,
) -> Result<Value, String> {
    let Some(name) = ssid.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return Ok(json!({ "ok": false, "needsPassword": false, "message": "Missing SSID" }));
    };
    let pw = password.filter(|p| !p.is_empty());
    let tmp_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(pass) = pw {
            let escaped_name = xml_escape(&name);
            let escaped_pass = xml_escape(&pass);
            let xml = format!(
                r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
  <name>{0}</name>
  <SSIDConfig><SSID><name>{0}</name></SSID></SSIDConfig>
  <connectionType>ESS</connectionType>
  <connectionMode>auto</connectionMode>
  <MSM><security>
    <authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption>
    <sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{1}</keyMaterial></sharedKey>
  </security></MSM>
</WLANProfile>"#,
                escaped_name, escaped_pass
            );
            let profile_path = tmp_dir.join("wlan_profile_tmp.xml");
            let _ = std::fs::write(&profile_path, xml);
            let _ = Command::new("netsh")
                .args([
                    "wlan",
                    "add",
                    "profile",
                    &format!("filename={}", profile_path.to_string_lossy()),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            let _ = std::fs::remove_file(&profile_path);
        } else if !has_wlan_profile(&name) {
            return json!({
                "ok": false,
                "needsPassword": true,
                "message": "Enter network password"
            });
        }

        let out = Command::new("netsh")
            .args(["wlan", "connect", &format!("name={}", name)])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match out {
            Ok(o) if o.status.success() => {
                json!({ "ok": true, "needsPassword": false, "message": "Connecting" })
            }
            Ok(o) => {
                let msg = String::from_utf8_lossy(&o.stdout).trim().to_string();
                let needs_pw = msg.to_lowercase().contains("profile")
                    || msg.to_lowercase().contains("key");
                json!({
                    "ok": false,
                    "needsPassword": needs_pw,
                    "message": if msg.is_empty() { "Connection failed".to_string() } else { msg }
                })
            }
            Err(e) => json!({ "ok": false, "needsPassword": false, "message": e.to_string() }),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn wifi_leave() -> Result<bool, String> {
    let st = Command::new("netsh")
        .args(["wlan", "disconnect"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(st.success())
}

fn ensure_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn read_radio_states() -> (Option<bool>, Option<bool>) {
    ensure_mta();
    let Ok(op) = Radio::GetRadiosAsync() else {
        return (None, None);
    };
    let Ok(radios) = op.join() else {
        return (None, None);
    };
    let mut wifi = None;
    let mut bt = None;
    for r in radios {
        if let (Ok(kind), Ok(state)) = (r.Kind(), r.State()) {
            let is_on = state == RadioState::On;
            if kind == RadioKind::WiFi {
                wifi = Some(is_on);
            } else if kind == RadioKind::Bluetooth {
                bt = Some(is_on);
            }
        }
    }
    (wifi, bt)
}

fn set_radio_state(target: RadioKind, on: bool) -> bool {
    ensure_mta();
    let Ok(op) = Radio::GetRadiosAsync() else {
        return false;
    };
    let Ok(radios) = op.join() else {
        return false;
    };
    let state = if on { RadioState::On } else { RadioState::Off };
    let mut changed = false;
    for r in radios {
        if r.Kind().ok() == Some(target) {
            if let Ok(set_op) = r.SetStateAsync(state) {
                if set_op.join().is_ok() {
                    changed = true;
                }
            }
        }
    }
    changed
}

fn ethernet_connected() -> Option<bool> {
    with_if_table(|rows| {
        let mut has_eth = false;
        for row in rows {
            if row.dwType == 6 {
                let len = row
                    .bDescr
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(row.bDescr.len());
                let desc = String::from_utf8_lossy(&row.bDescr[..len]).to_lowercase();
                if desc.contains("virtual")
                    || desc.contains("bluetooth")
                    || desc.contains("hyper-v")
                    || desc.contains("wan miniport")
                    || desc.contains("vpn")
                    || desc.contains("wireguard")
                    || desc.contains("tailscale")
                {
                    continue;
                }
                has_eth = true;
                if row.dwOperStatus == IF_OPER_STATUS_OPERATIONAL {
                    return Some(true);
                }
            }
        }
        if has_eth {
            Some(false)
        } else {
            None
        }
    })
}

fn read_dark_theme() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
    {
        if let Ok(v) = key.get_value::<u32, _>("AppsUseLightTheme") {
            return v == 0;
        }
    }
    true
}

fn set_dark_theme(dark: bool) -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let val: u32 = if dark { 0 } else { 1 };
    if let Ok((key, _)) =
        hkcu.create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
    {
        let _ = key.set_value("AppsUseLightTheme", &val);
        let _ = key.set_value("SystemUsesLightTheme", &val);
        unsafe {
            let wide: Vec<u16> = "ImmersiveColorSet\0".encode_utf16().collect();
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                None,
            );
        }
        return true;
    }
    false
}

fn can_system_sleep() -> bool {
    unsafe {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        if GetPwrCapabilities(&mut caps) {
            caps.SystemS1 || caps.SystemS2 || caps.SystemS3 || caps.HiberFilePresent
        } else {
            true
        }
    }
}

pub fn build_controls_snapshot(custom_on: &str, custom_off: &str) -> Value {
    let (wifi, bluetooth) = read_radio_states();
    let ethernet = ethernet_connected();
    let dark = read_dark_theme();
    let can_sleep = can_system_sleep();
    let vpns = crate::vpn::list_vpns_for_controls(custom_on, custom_off);
    json!({
        "wifi": wifi,
        "bluetooth": bluetooth,
        "ethernet": ethernet,
        "dark": dark,
        "canSleep": can_sleep,
        "vpns": vpns
    })
}

#[tauri::command]
pub async fn controls_get(state: State<'_, AppState>) -> Result<Value, String> {
    let (on_cmd, off_cmd) = {
        let s = state.settings.lock();
        (s.vpn_custom_on.clone(), s.vpn_custom_off.clone())
    };
    tokio::task::spawn_blocking(move || build_controls_snapshot(&on_cmd, &off_cmd))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn controls_set(
    app: AppHandle,
    state: State<'_, AppState>,
    what: Option<String>,
    on: Option<bool>,
) -> Result<Value, String> {
    let target = what.unwrap_or_default();
    let want = on.unwrap_or(true);
    let (on_cmd, off_cmd) = {
        let s = state.settings.lock();
        (s.vpn_custom_on.clone(), s.vpn_custom_off.clone())
    };
    if target.starts_with("vpn") {
        let vpn_id = target
            .strip_prefix("vpn:")
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        let _ = crate::vpn::vpn_toggle_now(app, state.clone(), vpn_id).await;
    } else {
        tokio::task::spawn_blocking(move || match target.as_str() {
            "wifi" => {
                set_radio_state(RadioKind::WiFi, want);
            }
            "bluetooth" => {
                set_radio_state(RadioKind::Bluetooth, want);
            }
            "dark" => {
                set_dark_theme(want);
            }
            _ => {}
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    tokio::task::spawn_blocking(move || build_controls_snapshot(&on_cmd, &off_cmd))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn power_action(action: Option<String>) -> Result<bool, String> {
    match action.as_deref() {
        Some("lock") => {
            let _ = Command::new("rundll32.exe")
                .args(["user32.dll,LockWorkStation"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        Some("sleep") => {
            let _ = Command::new("rundll32.exe")
                .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        Some("restart") => unsafe {
            let _ = ExitWindowsEx(EWX_REBOOT, SHTDN_REASON_MAJOR_OTHER);
        },
        Some("shutdown") => unsafe {
            let _ = ExitWindowsEx(EWX_SHUTDOWN, SHTDN_REASON_MAJOR_OTHER);
        },
        _ => return Ok(false),
    }
    Ok(true)
}

#[tauri::command]
pub async fn power_schedule(restart: Option<bool>, seconds: Option<u64>) -> Result<bool, String> {
    let secs = seconds.unwrap_or(0);
    if secs == 0 {
        let _ = Command::new("shutdown")
            .args(["/a"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        return Ok(true);
    }
    let flag = if restart.unwrap_or(false) { "/r" } else { "/s" };
    let st = Command::new("shutdown")
        .args([flag, "/t", &secs.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(st.success())
}
