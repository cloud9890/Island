//! Module `src/phone.rs` — LAN HTTP bidirectional file/text transfer (`tiny_http`),
//! Windows network & firewall detection, & mobile-responsive QR drop web app.

use crate::state::AppState;
use serde_json::{json, Value};
use std::collections::HashSet;
#[path = "phone_devices.rs"]
mod devices;
#[path = "phone_transfer.rs"]
mod transfer;
pub use devices::Devices;
use std::net::{Ipv4Addr, UdpSocket};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use url::Url;
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
    GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::Networking::WinSock::{IpDadStatePreferred, AF_INET, SOCKADDR_IN};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use winreg::enums::*;
use winreg::RegKey;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);

fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_loopback() || ip.is_unspecified() || (o[0] == 169 && o[1] == 254))
}

fn is_rfc1918(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 192 && o[1] == 168 || o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1]))
}

pub fn detect_lan_ip() -> Option<String> {
    let mut best_ip: Option<(i32, Ipv4Addr)> = None;

    unsafe {
        let flags = GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER
            | GAA_FLAG_INCLUDE_GATEWAYS;
        let mut size = 16 * 1024u32;
        let mut buf = vec![0u8; size as usize];
        let mut rc = GetAdaptersAddresses(
            AF_INET.0 as u32,
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut size,
        );
        if rc == ERROR_BUFFER_OVERFLOW.0 && size > 0 {
            buf.resize(size as usize, 0);
            rc = GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            );
        }
        if rc == 0 {
            let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !cur.is_null() {
                let adapter = &*cur;
                // OperStatus == 1 (IfOperStatusUp)
                if adapter.OperStatus.0 == 1 {
                    let desc = if !adapter.Description.0.is_null() {
                        let mut len = 0usize;
                        while *adapter.Description.0.add(len) != 0 {
                            len += 1;
                        }
                        String::from_utf16_lossy(std::slice::from_raw_parts(
                            adapter.Description.0,
                            len,
                        ))
                        .to_ascii_lowercase()
                    } else {
                        String::new()
                    };
                    let is_virtual = desc.contains("hyper-v")
                        || desc.contains("vethernet")
                        || desc.contains("vmware")
                        || desc.contains("virtualbox")
                        || desc.contains("wi-fi direct")
                        || desc.contains("virtual adapter")
                        || desc.contains("wsl")
                        || desc.contains("loopback")
                        || desc.contains("tailscale")
                        || desc.contains("wireguard")
                        || desc.contains("wintun")
                        || desc.contains("tap-");
                    let has_gateway = !adapter.FirstGatewayAddress.is_null();

                    let mut ua = adapter.FirstUnicastAddress;
                    while !ua.is_null() {
                        let addr = &*ua;
                        let sa = addr.Address.lpSockaddr;
                        if addr.DadState == IpDadStatePreferred
                            && !sa.is_null()
                            && (*sa).sa_family == AF_INET
                        {
                            let sin = &*(sa as *const SOCKADDR_IN);
                            let raw_ip = u32::from_be(sin.sin_addr.S_un.S_addr);
                            let ip = Ipv4Addr::from(raw_ip);
                            if is_usable_lan_ipv4(ip) {
                                let mut score = 10i32;
                                if has_gateway {
                                    score += 100;
                                }
                                if is_rfc1918(ip) {
                                    score += 40;
                                }
                                if adapter.IfType == 71 {
                                    score += 25; // Wi-Fi
                                } else if adapter.IfType == 6 {
                                    score += 15; // Ethernet
                                }
                                if is_virtual || ip.octets() == [192, 168, 137, 1] {
                                    score -= 60;
                                }
                                if best_ip.map(|(s, _)| score > s).unwrap_or(true) {
                                    best_ip = Some((score, ip));
                                }
                            }
                        }
                        ua = addr.Next;
                    }
                }
                cur = adapter.Next;
            }
        }
    }

    if let Some((_, ip)) = best_ip {
        return Some(ip.to_string());
    }

    // UDP route fallback
    for probe in ["192.168.1.1:80", "10.0.0.1:80", "8.8.8.8:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(probe).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    if let std::net::IpAddr::V4(v4) = addr.ip() {
                        if is_usable_lan_ipv4(v4) {
                            return Some(v4.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

fn detect_network_and_public() -> (Option<String>, bool) {
    let ssid = crate::controls::current_wifi_ssid();
    let mut is_public = false;
    let mut best_name: Option<String> = ssid.clone();

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    if let Ok(profiles) =
        hklm.open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\NetworkList\Profiles")
    {
        for sub_name in profiles.enum_keys().flatten() {
            if let Ok(pk) = profiles.open_subkey(&sub_name) {
                let pname: String = pk.get_value("ProfileName").unwrap_or_default();
                let cat: u32 = pk.get_value("Category").unwrap_or(0);
                if let Some(ref s) = ssid {
                    if pname.eq_ignore_ascii_case(s) {
                        is_public = cat == 0;
                        break;
                    }
                } else if best_name.is_none() && !pname.is_empty() {
                    best_name = Some(pname);
                    is_public = cat == 0;
                }
            }
        }
    }
    (best_name, is_public)
}

fn firewall_needs_permission() -> bool {
    let out = Command::new("netsh")
        .args(["advfirewall", "show", "currentprofile", "state"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(o) = out else {
        return false;
    };
    let state_txt = String::from_utf8_lossy(&o.stdout).to_ascii_uppercase();
    if !state_txt.contains("ON") {
        return false;
    }
    let rule_out = Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "show",
            "rule",
            "name=Island Phone Drop",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(ro) = rule_out {
        let txt = String::from_utf8_lossy(&ro.stdout);
        if txt.contains("Island Phone Drop") && txt.contains("Enabled:") && txt.contains("Yes") {
            return false;
        }
    }
    true
}

fn build_state_payload(state: &AppState) -> Value {
    let running = state.phone_running.load(Ordering::SeqCst);
    let port = *state.phone_port.lock();
    let token = state.phone_token.lock().clone();
    let lan_ip = detect_lan_ip();
    let (device, connected, access, host) = {
        let devices = state.phone_devices.lock();
        let (name, online, info) = devices.summary();
        (name, online, info, devices.host.clone())
    };
    let url = (running && port.is_some() && !host.is_empty())
        .then(|| format!("https://{host}/?t={token}"));
    let offered = state.phone_files.lock().clone();
    let mut problem = state.phone_problem.lock().clone();
    if running && !lan_ip.is_some_and(|ip| host.starts_with(&format!("{ip}:"))) {
        problem = Some("nonet".into());
    }
    let (network, public) = detect_network_and_public();
    json!({
        "running": running,
        "url": url,
        "token": token,
        "network": network,
        "public": public,
        "problem": problem,
        "device": device,
        "access": access,
        "connected": connected,
        "offered": offered
    })
}

pub fn tick_phone_heartbeat(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if !state.phone_running.load(Ordering::SeqCst) {
        return;
    }
    let changed = state.phone_devices.lock().tick();
    if changed {
        let _ = app.emit("phone:state", build_state_payload(&state));
    }
}

#[tauri::command]
pub async fn phone_access(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    action: String,
) -> Result<Value, String> {
    let outcome = state.phone_devices.lock().decide(&state, &id, &action);
    let payload = build_state_payload(&state);
    let _ = app.emit("phone:state", payload.clone());
    outcome.map(|_| payload)
}

fn parse_device_from_ua(ua: &str) -> String {
    let low = ua.to_ascii_lowercase();
    if low.contains("iphone") {
        "iPhone".into()
    } else if low.contains("ipad") {
        "iPad".into()
    } else if low.contains("sm-") || low.contains("samsung") {
        "Samsung Galaxy".into()
    } else if low.contains("pixel") {
        "Google Pixel".into()
    } else if low.contains("oneplus") || low.contains("cph") || low.contains("le2") {
        "OnePlus".into()
    } else if low.contains("xiaomi") || low.contains("redmi") || low.contains("poco") {
        "Xiaomi".into()
    } else if low.contains("android") {
        "Android Phone".into()
    } else if low.contains("windows") {
        "Windows Browser".into()
    } else if low.contains("macintosh") {
        "Mac Browser".into()
    } else {
        "Phone".into()
    }
}

fn extract_query_param(raw_url: &str, key: &str) -> Option<String> {
    let full = format!("http://localhost{}", raw_url);
    let parsed = Url::parse(&full).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == key {
            return Some(v.into_owned());
        }
    }
    None
}

fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(
            &stem[3..],
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    {
        return format!("_{trimmed}");
    }
    if trimmed.is_empty() {
        format!("phone_{}.bin", AppState::now_ms())
    } else {
        trimmed.to_string()
    }
}

fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    let cand = dir.join(filename);
    if !cand.exists() {
        return cand;
    }
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s))
        .unwrap_or_default();
    for i in 1..1000 {
        let p = dir.join(format!("{} ({}){}", stem, i, ext));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{}_{}{}", stem, AppState::now_ms(), ext))
}

pub fn render_phone_page(token: &str, pc_name: &str) -> String {
    let html = include_str!("phone_page.html");
    let tok_json = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".into());
    let pc = pc_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    html.replace("__UPLOAD_SCRIPT__", include_str!("phone_upload.js"))
        .replace("__TOKEN_JSON__", &tok_json)
        .replace("__PC_NAME__", &pc)
}

#[tauri::command]
pub async fn phone_state(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(build_state_payload(&state))
}

#[tauri::command]
pub async fn phone_start(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let Some(ip) = detect_lan_ip() else {
        *state.phone_problem.lock() = Some("nonet".into());
        let p = build_state_payload(&state);
        let _ = app.emit("phone:state", p.clone());
        return Ok(p);
    };
    if firewall_needs_permission() {
        *state.phone_problem.lock() = Some("firewall".into());
        let p = build_state_payload(&state);
        let _ = app.emit("phone:state", p.clone());
        return Ok(p);
    }
    *state.phone_problem.lock() = None;

    let mut server_slot = state.phone_stop_flag.lock();
    if state.phone_running.load(Ordering::SeqCst) {
        let p = build_state_payload(&state);
        let _ = app.emit("phone:state", p.clone());
        return Ok(p);
    }

    let (tls, fingerprint) = match devices::tls(&state, &ip) {
        Ok(pair) => pair,
        Err(_) => {
            *state.phone_problem.lock() =
                Some("Could not prepare local HTTPS. Check Windows credentials.".into());
            let payload = build_state_payload(&state);
            let _ = app.emit("phone:state", payload.clone());
            return Ok(payload);
        }
    };
    // Keep bookmarks working if the LAN address and port are still available.
    let preferred = state
        .kv_get("phone_https_port")
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p >= 1024)
        .unwrap_or(48761);
    let server = match std::net::TcpListener::bind((ip.as_str(), preferred))
        .or_else(|_| std::net::TcpListener::bind((ip.as_str(), 0)))
    {
        Ok(s) => s,
        Err(e) => {
            *state.phone_problem.lock() = Some(format!("failed: {}", e));
            let p = build_state_payload(&state);
            let _ = app.emit("phone:state", p.clone());
            return Ok(p);
        }
    };
    server.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = server.local_addr().map_err(|e| e.to_string())?.port();
    let _ = state.kv_set("phone_https_port", &port.to_string());
    state
        .phone_devices
        .lock()
        .start(&state, format!("{ip}:{port}"), fingerprint);
    *state.phone_port.lock() = Some(port);
    let stop_flag = Arc::new(AtomicBool::new(false));
    *server_slot = Some(stop_flag.clone());
    state.phone_running.store(true, Ordering::SeqCst);

    let token = state.phone_token.lock().clone();
    let app_clone = app.clone();
    std::thread::spawn(move || {
        let session_stop = stop_flag.clone();
        let cleanup = app_clone.clone();
        crate::phone_http::serve(
            server,
            stop_flag,
            token.clone(),
            tls,
            move || {
                cleanup
                    .state::<AppState>()
                    .phone_devices
                    .lock()
                    .expire_uploads();
            },
            move |mut req| {
                let raw_url = req.url().to_owned();
                let path_only = raw_url.split('?').next().unwrap_or("/");
                let landing = req.method() == &tiny_http::Method::Get && path_only == "/";
                let invited = extract_query_param(&raw_url, "t").as_deref() == Some(token.as_str());
                let st = app_clone.state::<AppState>();
                let (visit, changed) = {
                    let mut devices = st.phone_devices.lock();
                    if session_stop.load(Ordering::SeqCst) {
                        return;
                    }
                    devices.visit(&req, landing, invited)
                };
                if changed {
                    let _ = app_clone.emit("phone:state", build_state_payload(&st));
                }
                let (access, device_tag) = match visit {
                    devices::Visit::Denied => {
                        let _ = req.respond(
                            tiny_http::Response::from_string(
                                "Access ended. Scan the current QR code in Notch Island.",
                            )
                            .with_status_code(403),
                        );
                        return;
                    }
                    devices::Visit::Pending { code, cookie } => {
                        devices::pending(req, &code, cookie);
                        return;
                    }
                    devices::Visit::Approved(access, tag) => (access, tag),
                };
                let transfer_stop = access.revoked;
                req.bind_device(transfer_stop.clone());
                let uploads = access.uploads;
                match (req.method(), path_only) {
                    (tiny_http::Method::Post, "/upload" | "/" | "/cancel" | "/pause") => {
                        uploads.handle(req, &app_clone, &transfer_stop, path_only == "/cancel");
                    }
                    (tiny_http::Method::Post, "/text") => {
                        let mut text = String::new();
                        if std::io::Read::read_to_string(req.as_reader(), &mut text).is_err()
                            || req.remaining() != 0
                            || transfer_stop.load(Ordering::SeqCst)
                        {
                            let _ = req.respond(
                                tiny_http::Response::from_string(
                                    "Incomplete or cancelled text transfer",
                                )
                                .with_status_code(400),
                            );
                            return;
                        }
                        let trimmed = text.trim().to_string();
                        if !trimmed.is_empty() {
                            if let Ok(mut cb) = arboard::Clipboard::new() {
                                let _ = cb.set_text(&trimmed);
                            }
                            if let Some(st) = app_clone.try_state::<AppState>() {
                                if let Some(clip) = st.add_clip_text(&trimmed, Some("Phone")) {
                                    let _ = app_clone.emit(
                                        "clipboard:new",
                                        json!({ "clip": clip, "own": true, "again": false }),
                                    );
                                }
                            }
                            let is_link =
                                trimmed.starts_with("http://") || trimmed.starts_with("https://");
                            let _ = app_clone.emit(
                                "phone:got",
                                json!({
                                    "kind": if is_link { "link" } else { "text" },
                                    "text": trimmed
                                }),
                            );
                        }
                        let _ = req.respond(tiny_http::Response::from_string("OK"));
                    }
                    (tiny_http::Method::Get, "/state") => {
                        let body = if let Some(st) = app_clone.try_state::<AppState>() {
                            let pc = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
                            let mut offered = st.phone_files.lock().clone();
                            // Each browser sees only its own download acknowledgements.
                            let mut received = access.received.lock();
                            let offered_ids: HashSet<&str> =
                                offered.iter().filter_map(|f| f["id"].as_str()).collect();
                            received.retain(|id, _| offered_ids.contains(id.as_str()));
                            drop(offered_ids);
                            for file in &mut offered {
                                let taken = file["id"].as_str().and_then(|id| received.get(id));
                                if let Some(obj) = file.as_object_mut() {
                                    obj.remove("path");
                                }
                                file["taken"] = json!(taken.is_some());
                                file["takenAt"] = json!(taken);
                            }
                            drop(received);
                            json!({
                                "computer": pc,
                                "offered": offered
                            })
                            .to_string()
                        } else {
                            "{}".into()
                        };
                        let resp = tiny_http::Response::from_string(body).with_header(
                            tiny_http::Header::from_bytes("Content-Type", "application/json")
                                .unwrap(),
                        );
                        let _ = req.respond(resp);
                    }
                    (tiny_http::Method::Get, p) if p.starts_with("/dl/") => {
                        let req_id = p.trim_start_matches("/dl/");
                        let found = app_clone.try_state::<AppState>().and_then(|st| {
                            let files = st.phone_files.lock();
                            files
                                .iter()
                                .find(|v| v.get("id").and_then(|x| x.as_str()) == Some(req_id))
                                .and_then(|v| {
                                    Some((
                                        v.get("path")?.as_str()?.to_string(),
                                        v.get("name")?.as_str()?.to_string(),
                                    ))
                                })
                        });
                        if let Some((file_path, file_name)) = found {
                            if transfer::download(
                                req,
                                &file_path,
                                &file_name,
                                &app_clone,
                                &transfer_stop,
                            ) {
                                access
                                    .received
                                    .lock()
                                    .insert(req_id.to_owned(), AppState::now_ms());
                                if let Some(st) = app_clone.try_state::<AppState>() {
                                    let changed = {
                                        let mut files = st.phone_files.lock();
                                        files
                                            .iter_mut()
                                            .find(|file| file["id"] == req_id)
                                            .is_some_and(|file| {
                                                let first = file["taken"] != true;
                                                file["taken"] = json!(true);
                                                file["takenAt"] = json!(AppState::now_ms());
                                                first
                                            })
                                    };
                                    if changed {
                                        let _ =
                                            app_clone.emit("phone:state", build_state_payload(&st));
                                        let _ = app_clone.emit("phone:taken", json!(file_name));
                                    }
                                }
                            }
                        } else {
                            let _ = req.respond(
                                tiny_http::Response::from_string("Not found").with_status_code(404),
                            );
                        }
                    }
                    (tiny_http::Method::Get, "/") => {
                        let pc = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
                        let html = render_phone_page(&token, &format!("{pc} · {device_tag}"));
                        let resp = tiny_http::Response::from_string(html).with_header(
                            tiny_http::Header::from_bytes(
                                "Content-Type",
                                "text/html; charset=utf-8",
                            )
                            .unwrap(),
                        );
                        let _ = req.respond(resp);
                    }
                    _ => {
                        let _ = req.respond(tiny_http::Response::empty(404));
                    }
                }
            },
        );
    });

    let payload = build_state_payload(&state);
    let _ = app.emit("phone:state", payload.clone());
    Ok(payload)
}

#[tauri::command]
pub async fn phone_stop(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let mut server_slot = state.phone_stop_flag.lock();
    if let Some(flag) = server_slot.take() {
        flag.store(true, Ordering::SeqCst);
    }
    state.phone_running.store(false, Ordering::SeqCst);
    *state.phone_token.lock() = AppState::gen_token();
    *state.phone_port.lock() = None;
    state.phone_devices.lock().clear();
    state.phone_files.lock().clear();
    *state.phone_problem.lock() = None;
    let payload = build_state_payload(&state);
    let _ = app.emit("phone:state", payload.clone());
    Ok(payload)
}

#[tauri::command]
pub async fn phone_renew(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let was_running = state.phone_running.load(Ordering::SeqCst);
    if was_running {
        let _ = phone_stop(app.clone(), state.clone()).await;
    } else {
        *state.phone_token.lock() = AppState::gen_token();
    }
    if was_running {
        phone_start(app, state).await
    } else {
        Ok(build_state_payload(&state))
    }
}

#[tauri::command]
pub async fn phone_send(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Option<Vec<String>>,
) -> Result<usize, String> {
    let mut added = 0usize;
    {
        let mut list = state.phone_files.lock();
        let mut existing: HashSet<String> = list
            .iter()
            .filter_map(|v| {
                v.get("path")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_ascii_lowercase())
            })
            .collect();
        for raw in paths.unwrap_or_default() {
            let p = Path::new(&raw);
            let low = raw.to_ascii_lowercase();
            if !p.is_file() || !existing.insert(low) {
                continue;
            }
            let size = p.metadata().map(|m| m.len()).unwrap_or(0);
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or(&raw);
            list.push(json!({
                "id": AppState::gen_token(),
                "path": raw,
                "name": name,
                "size": size,
                "taken": false
            }));
            added += 1;
        }
    }
    let _ = app.emit("phone:state", build_state_payload(&state));
    Ok(added)
}

#[tauri::command]
pub async fn phone_unsend(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<Value, String> {
    let target = id.unwrap_or_default();
    {
        let mut list = state.phone_files.lock();
        list.retain(|x| x.get("id").and_then(|v| v.as_str()) != Some(&target));
    }
    let payload = build_state_payload(&state);
    let _ = app.emit("phone:state", payload.clone());
    Ok(payload)
}

#[tauri::command]
pub async fn phone_allow(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let ok = tokio::task::spawn_blocking(|| {
        let exe = std::env::current_exe().ok();
        let Some(exe_path) = exe else { return false };
        let args = format!(
            "advfirewall firewall add rule name=\"Island Phone Drop\" dir=in action=allow program=\"{}\" enable=yes profile=private,domain",
            exe_path.display()
        );
        let verb: Vec<u16> = "runas\0".encode_utf16().collect();
        let file: Vec<u16> = "netsh.exe\0".encode_utf16().collect();
        let params: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR(params.as_ptr()),
                None,
                SW_HIDE,
            )
        };
        if (h.0 as isize) <= 32 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(900));
        !firewall_needs_permission()
    })
    .await
    .unwrap_or(false);

    if ok {
        *state.phone_problem.lock() = None;
        phone_start(app, state).await
    } else {
        *state.phone_problem.lock() = Some("declined".into());
        let p = build_state_payload(&state);
        let _ = app.emit("phone:state", p.clone());
        Ok(p)
    }
}

#[tauri::command]
pub async fn phone_firewall() -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let _ = Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "add",
            "rule",
            "name=Island Phone Drop",
            "dir=in",
            "action=allow",
            &format!("program={}", exe.display()),
            "enable=yes",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    Ok(true)
}
