//! Module `src/phone.rs` — LAN HTTP bidirectional file/text transfer (`tiny_http`),
//! Windows network & firewall detection, & mobile-responsive QR drop web app.

use crate::state::AppState;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Write;
use std::net::{Ipv4Addr, UdpSocket};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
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
    if ip.is_loopback() || ip.is_unspecified() || (o[0] == 169 && o[1] == 254) {
        return false;
    }
    true
}

fn is_rfc1918(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 192 && o[1] == 168
        || o[0] == 10
        || (o[0] == 172 && (16..=31).contains(&o[1]))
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
                        if addr.DadState == IpDadStatePreferred && !sa.is_null() && (*sa).sa_family == AF_INET {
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
        .args(["advfirewall", "firewall", "show", "rule", "name=Island Phone Drop"])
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
    let url = match (lan_ip.as_ref(), port) {
        (Some(ip), Some(p)) if running => Some(format!("http://{}:{}/?t={}", ip, p, token)),
        _ => None,
    };
    let offered = state.phone_files.lock().clone();
    let device = state.phone_device.lock().clone();
    let connected = state
        .phone_last_seen
        .lock()
        .map(|t| t.elapsed() < CONNECT_TIMEOUT)
        .unwrap_or(false)
        && device.is_some();
    let mut problem = state.phone_problem.lock().clone();
    if running && lan_ip.is_none() {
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
    let has_device = state.phone_device.lock().is_some();
    if !has_device {
        return;
    }
    let expired = state
        .phone_last_seen
        .lock()
        .map(|t| t.elapsed() >= CONNECT_TIMEOUT)
        .unwrap_or(false);
    if expired {
        let mut last = state.phone_last_seen.lock();
        if last.is_some() {
            *last = None;
            drop(last);
            let _ = app.emit("phone:state", build_state_payload(&state));
        }
    }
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
    let trimmed = cleaned.trim_matches('.').trim();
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

fn mark_phone_seen(app: &AppHandle, ua: &str) {
    let Some(st) = app.try_state::<AppState>() else {
        return;
    };
    let parsed_dev = parse_device_from_ua(ua);
    let changed = {
        let mut dev = st.phone_device.lock();
        let prev_seen = st.phone_last_seen.lock().is_some();
        *st.phone_last_seen.lock() = Some(Instant::now());
        if dev.is_none() {
            *dev = Some(parsed_dev);
            true
        } else {
            !prev_seen
        }
    };
    if changed {
        let _ = app.emit("phone:state", build_state_payload(&st));
    }
}

pub fn render_phone_page(token: &str, pc_name: &str) -> String {
    let html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<title>Island · Phone Drop</title>
<style>
  :root{--bg:#0b0c10;--card:#14161f;--tile:#1b1e29;--line:rgba(255,255,255,.08);--ink:#f5f7ff;--ink2:rgba(245,247,255,.68);--ink3:rgba(245,247,255,.42);--acc:#8ea2ff;--ok:#34d399;--err:#f87171}
  *{box-sizing:border-box;-webkit-tap-highlight-color:transparent}
  body{margin:0;min-height:100vh;background:radial-gradient(circle at 50% -10%,rgba(142,162,255,.16),transparent 52%),var(--bg);color:var(--ink);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Inter,sans-serif;padding:18px 16px 40px}
  .wrap{max-width:480px;margin:0 auto;display:flex;flex-direction:column;gap:14px}
  .hdr{display:flex;align-items:center;gap:12px;padding:10px 14px;background:#050608;border:1px solid rgba(142,162,255,.22);border-radius:999px;box-shadow:0 12px 30px rgba(0,0,0,.45)}
  .orb{width:12px;height:12px;border-radius:50%;background:var(--acc);box-shadow:0 0 10px var(--acc)}
  .hdr-title{font-size:14px;font-weight:600;flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .pill{font-size:11px;font-weight:600;color:var(--ok);background:rgba(52,211,153,.14);padding:3px 9px;border-radius:999px}
  .card{background:var(--card);border:1px solid var(--line);border-radius:20px;padding:16px;display:flex;flex-direction:column;gap:12px}
  .card-title{font-size:14px;font-weight:600;display:flex;align-items:center;justify-content:space-between}
  .sub{font-size:12px;color:var(--ink3);line-height:1.4}
  .drop-btn{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:6px;padding:22px 14px;border-radius:16px;border:1.5px dashed rgba(142,162,255,.35);background:rgba(142,162,255,.06);color:var(--ink);cursor:pointer;text-align:center}
  .drop-btn:active{transform:scale(.98);background:rgba(142,162,255,.12)}
  .drop-btn strong{font-size:14px;color:var(--acc)}
  .drop-btn span{font-size:12px;color:var(--ink2)}
  input[type=file]{display:none}
  .prog-wrap{display:none;flex-direction:column;gap:6px}
  .prog-wrap.show{display:flex}
  .bar{height:6px;background:rgba(255,255,255,.08);border-radius:999px;overflow:hidden}
  .bar>i{display:block;height:100%;width:0;background:linear-gradient(90deg,var(--acc),#38bdf8);transition:width .12s linear}
  textarea{width:100%;min-height:76px;background:var(--tile);border:1px solid var(--line);border-radius:14px;padding:11px 12px;color:var(--ink);font:inherit;font-size:14px;resize:vertical;outline:none}
  textarea:focus{border-color:rgba(142,162,255,.55)}
  .btn{border:0;border-radius:12px;background:var(--acc);color:#080a10;font:inherit;font-size:13.5px;font-weight:600;padding:11px 14px;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;gap:8px;text-decoration:none}
  .btn:active{transform:scale(.98)}
  .btn:disabled{opacity:.45}
  .file-row{display:flex;align-items:center;gap:10px;padding:10px 12px;background:var(--tile);border-radius:14px}
  .file-meta{flex:1;min-width:0}
  .file-name{font-size:13.5px;font-weight:500;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .file-size{font-size:11.5px;color:var(--ink3);margin-top:2px}
  .dl-btn{background:rgba(142,162,255,.16);color:#c7d2fe;padding:7px 12px;border-radius:10px;font-size:12.5px;font-weight:600;text-decoration:none;white-space:nowrap}
  .dl-btn.taken{background:rgba(52,211,153,.14);color:var(--ok)}
  .toast{position:fixed;left:50%;bottom:18px;transform:translateX(-50%) translateY(20px);opacity:0;background:#1e2230;border:1px solid rgba(255,255,255,.14);color:var(--ink);padding:9px 14px;border-radius:999px;font-size:12.5px;font-weight:500;pointer-events:none;transition:all .2s ease;box-shadow:0 10px 25px rgba(0,0,0,.5)}
  .toast.show{opacity:1;transform:translateX(-50%) translateY(0)}
</style>
</head>
<body>
<div class="wrap">
  <div class="hdr">
    <span class="orb"></span>
    <span class="hdr-title">Island · __PC_NAME__</span>
    <span class="pill" id="connPill">Connected</span>
  </div>

  <div class="card">
    <div class="card-title"><span>Send files to PC</span><span class="sub" id="sentCount"></span></div>
    <label class="drop-btn" for="picker">
      <strong>Tap to choose photos or files</strong>
      <span>Multi-select supported · lands on the Island Shelf</span>
    </label>
    <input id="picker" type="file" multiple>
    <div class="prog-wrap" id="progWrap">
      <div class="sub" id="progText">Uploading...</div>
      <div class="bar"><i id="progBar"></i></div>
    </div>
  </div>

  <div class="card">
    <div class="card-title"><span>Send text or link</span></div>
    <textarea id="txtInput" placeholder="Paste a URL or type a note to copy straight to PC clipboard..."></textarea>
    <button class="btn" id="sendTxtBtn">Send & Copy to PC</button>
  </div>

  <div class="card">
    <div class="card-title"><span>From PC</span><span class="sub" id="offerSub">Waiting for files</span></div>
    <div id="offerList" style="display:flex;flex-direction:column;gap:8px">
      <div class="sub">Files dropped on “To the phone” appear here automatically.</div>
    </div>
  </div>
</div>
<div class="toast" id="toast"></div>
<script>
const TOKEN = __TOKEN_JSON__;
const $ = id => document.getElementById(id);
let sentTotal = 0;

function fmtSize(b){
  if(b < 1024) return b + " B";
  if(b < 1048576) return (b/1024).toFixed(1) + " KB";
  if(b < 1073741824) return (b/1048576).toFixed(1) + " MB";
  return (b/1073741824).toFixed(2) + " GB";
}
function toast(m){
  const t = $("toast");
  t.textContent = m;
  t.classList.add("show");
  clearTimeout(window.__tt);
  window.__tt = setTimeout(()=>t.classList.remove("show"), 2600);
}

$("picker").addEventListener("change", async (e)=>{
  const files = Array.from(e.target.files || []);
  if(!files.length) return;
  $("progWrap").classList.add("show");
  for(let i=0;i<files.length;i++){
    const f = files[i];
    if(f.size > 256 * 1024 * 1024){ toast("Files must be 256 MiB or smaller: " + f.name); continue; }
    await new Promise((res)=>{
      const xhr = new XMLHttpRequest();
      xhr.open("POST", "/upload?t=" + encodeURIComponent(TOKEN) + "&name=" + encodeURIComponent(f.name || "file"));
      xhr.upload.onprogress = (ev)=>{
        if(ev.lengthComputable){
          const pct = Math.round((ev.loaded/ev.total)*100);
          $("progText").textContent = "Uploading (" + (i+1) + "/" + files.length + "): " + f.name + " · " + pct + "%";
          $("progBar").style.width = pct + "%";
        }
      };
      xhr.onload = ()=>{
        if(xhr.status >= 200 && xhr.status < 300){
          sentTotal++;
          $("sentCount").textContent = sentTotal + " sent";
          toast("Sent " + f.name);
        } else {
          toast(xhr.status === 413 ? "File exceeds the 256 MiB limit" : "Upload failed: " + xhr.status);
        }
        res();
      };
      xhr.onerror = ()=>{ toast("Network error"); res(); };
      xhr.timeout = 600000;
      xhr.ontimeout = ()=>{ toast("Upload timed out"); res(); };
      xhr.send(f);
    });
  }
  e.target.value = "";
  setTimeout(()=>{ $("progWrap").classList.remove("show"); $("progBar").style.width = "0"; }, 800);
});

$("sendTxtBtn").addEventListener("click", async ()=>{
  const val = $("txtInput").value.trim();
  if(!val) return;
  if(new TextEncoder().encode(val).length > 65536){ toast("Text must be 64 KiB or smaller"); return; }
  $("sendTxtBtn").disabled = true;
  try{
    const r = await fetch("/text?t=" + encodeURIComponent(TOKEN), {
      method: "POST",
      headers: {"Content-Type": "text/plain; charset=utf-8"},
      body: val
    });
    if(r.ok){ $("txtInput").value = ""; toast("Copied to PC clipboard!"); }
    else toast("Failed: " + r.status);
  }catch{ toast("Connection lost"); }
  finally{ $("sendTxtBtn").disabled = false; }
});

async function poll(){
  try{
    const r = await fetch("/state?t=" + encodeURIComponent(TOKEN));
    if(!r.ok) return;
    const data = await r.json();
    $("connPill").textContent = "Connected";
    $("connPill").style.color = "var(--ok)";
    const list = data.offered || [];
    $("offerSub").textContent = list.length ? (list.length + (list.length===1?" file":" files")) : "No files yet";
    const box = $("offerList");
    if(!list.length){
      box.innerHTML = '<div class="sub">Files dropped onto “To the phone” on your PC will appear here immediately.</div>';
      return;
    }
    box.innerHTML = "";
    for(const it of list){
      const row = document.createElement("div");
      row.className = "file-row";
      const meta = document.createElement("div");
      meta.className = "file-meta";
      const nm = document.createElement("div");
      nm.className = "file-name";
      nm.textContent = it.name;
      const sz = document.createElement("div");
      sz.className = "file-size";
      sz.textContent = fmtSize(it.size || 0) + (it.taken ? " · Downloaded" : "");
      meta.appendChild(nm);
      meta.appendChild(sz);
      const a = document.createElement("a");
      a.className = "dl-btn" + (it.taken ? " taken" : "");
      a.href = "/dl/" + encodeURIComponent(it.id) + "?t=" + encodeURIComponent(TOKEN);
      a.textContent = it.taken ? "Again" : "Download";
      row.appendChild(meta);
      row.appendChild(a);
      box.appendChild(row);
    }
  }catch{
    $("connPill").textContent = "Reconnecting";
    $("connPill").style.color = "var(--err)";
  }
}
poll();
setInterval(poll, 1600);
</script>
</body>
</html>"#;
    let tok_json = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".into());
    html.replace("__PC_NAME__", pc_name)
        .replace("__TOKEN_JSON__", &tok_json)
}

#[tauri::command]
pub async fn phone_state(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(build_state_payload(&state))
}

#[tauri::command]
pub async fn phone_start(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    if detect_lan_ip().is_none() {
        *state.phone_problem.lock() = Some("nonet".into());
        let p = build_state_payload(&state);
        let _ = app.emit("phone:state", p.clone());
        return Ok(p);
    }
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

    let server = match std::net::TcpListener::bind("0.0.0.0:0") {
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
    *state.phone_port.lock() = Some(port);
    let stop_flag = Arc::new(AtomicBool::new(false));
    *server_slot = Some(stop_flag.clone());
    state.phone_running.store(true, Ordering::SeqCst);

    let token = state.phone_token.lock().clone();
    let app_clone = app.clone();
    std::thread::spawn(move || {
        let transfer_stop = stop_flag.clone();
        crate::phone_http::serve(server, stop_flag, token.clone(), move |mut req| {
                let raw_url = req.url().to_string();
                let req_tok = extract_query_param(&raw_url, "t").unwrap_or_default();
                if req_tok != token {
                    let _ = req.respond(
                        tiny_http::Response::from_string("Invalid or expired QR link")
                            .with_status_code(403),
                    );
                    return;
                }

                let ua = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("User-Agent"))
                    .map(|h| h.value.as_str().to_string())
                    .unwrap_or_default();
                mark_phone_seen(&app_clone, &ua);

                let path_only = raw_url.split('?').next().unwrap_or("/");
                match (req.method(), path_only) {
                    (tiny_http::Method::Post, "/upload") | (tiny_http::Method::Post, "/") => {
                        let raw_name = extract_query_param(&raw_url, "name")
                            .unwrap_or_else(|| format!("phone_{}.bin", AppState::now_ms()));
                        let safe_name = sanitize_filename(&raw_name);
                        if let Some(st) = app_clone.try_state::<AppState>() {
                            let dest = unique_dest_path(&st.phone_dir, &safe_name);
                            let mut ok_write = false;
                            let mut created = false;
                            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
                                created = true;
                                let mut buf = vec![0u8; 64 * 1024];
                                ok_write = true;
                                loop {
                                    if transfer_stop.load(Ordering::SeqCst) { ok_write = false; break; }
                                    match std::io::Read::read(req.as_reader(), &mut buf) {
                                        Ok(0) => break,
                                        Ok(n) => {
                                            if f.write_all(&buf[..n]).is_err() {
                                                ok_write = false;
                                                break;
                                            }
                                        }
                                        Err(_) => {
                                            ok_write = false;
                                            break;
                                        }
                                    }
                                }
                                ok_write = ok_write && req.remaining() == 0 && !transfer_stop.load(Ordering::SeqCst);
                                if ok_write && f.sync_all().is_err() { ok_write = false; }
                            }
                            if ok_write {
                                let item = crate::drop_target::make_shelf_item(
                                    &dest.to_string_lossy(),
                                    true,
                                );
                                let _guard = st.shelf_writes.lock();
                                if transfer_stop.load(Ordering::SeqCst) {
                                    let _ = std::fs::remove_file(&dest);
                                    return;
                                }
                                let mut shelf = st.shelf_items();
                                shelf.insert(0, item.clone());
                                if st.save_shelf(&shelf).is_err() {
                                    let _ = std::fs::remove_file(&dest);
                                    let _ = req.respond(tiny_http::Response::from_string("Could not save to shelf").with_status_code(500));
                                    return;
                                }
                                drop(_guard);
                                let _ = app_clone.emit("shelf:changed", json!(&shelf));
                                let _ = app_clone.emit(
                                    "phone:got",
                                    json!({
                                        "kind": "file",
                                        "path": item.path,
                                        "name": item.name,
                                        "size": item.size,
                                        "icon": item.icon
                                    }),
                                );
                                let _ = req.respond(tiny_http::Response::from_string("OK"));
                            } else {
                                if created { let _ = std::fs::remove_file(&dest); }
                                let _ = req.respond(
                                    tiny_http::Response::from_string("Write failed")
                                        .with_status_code(500),
                                );
                            }
                        }
                    }
                    (tiny_http::Method::Post, "/text") => {
                        let mut text = String::new();
                        if std::io::Read::read_to_string(req.as_reader(), &mut text).is_err()
                            || req.remaining() != 0 || transfer_stop.load(Ordering::SeqCst) {
                            let _ = req.respond(tiny_http::Response::from_string("Incomplete or cancelled text transfer").with_status_code(400));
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
                            let is_link = trimmed.starts_with("http://")
                                || trimmed.starts_with("https://");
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
                            for file in &mut offered {
                                if let Some(obj) = file.as_object_mut() { obj.remove("path"); }
                            }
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
                            if let Ok(file) = std::fs::File::open(&file_path) {
                                let fallback: String = file_name.chars().map(|c| {
                                    if c.is_ascii_graphic() && !matches!(c, '"' | '\\') { c } else { '_' }
                                }).collect();
                                let encoded: String = url::form_urlencoded::byte_serialize(file_name.as_bytes()).collect();
                                let cd = format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{}", encoded.replace('+', "%20"));
                                let resp = tiny_http::Response::from_file(file)
                                    .with_header(
                                        tiny_http::Header::from_bytes(
                                            "Content-Type",
                                            "application/octet-stream",
                                        )
                                        .unwrap(),
                                    )
                                    .with_header(
                                        tiny_http::Header::from_bytes(
                                            "Content-Disposition",
                                            cd.as_bytes(),
                                        )
                                        .unwrap(),
                                    );
                                if req.respond(resp).is_ok() {
                                    if let Some(st) = app_clone.try_state::<AppState>() {
                                        {
                                            let mut files = st.phone_files.lock();
                                            for it in files.iter_mut() {
                                                if it.get("id").and_then(|x| x.as_str())
                                                    == Some(req_id)
                                                {
                                                    if let Some(obj) = it.as_object_mut() {
                                                        obj.insert("taken".into(), json!(true));
                                                    }
                                                }
                                            }
                                        }
                                        let _ = app_clone
                                            .emit("phone:state", build_state_payload(&st));
                                        let _ = app_clone.emit("phone:taken", json!(file_name));
                                    }
                                }
                            } else {
                                let _ = req.respond(
                                    tiny_http::Response::from_string("File missing")
                                        .with_status_code(404),
                                );
                            }
                        } else {
                            let _ = req.respond(
                                tiny_http::Response::from_string("Not found").with_status_code(404),
                            );
                        }
                    }
                    _ => {
                        let pc = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
                        let html = render_phone_page(&token, &pc);
                        let resp = tiny_http::Response::from_string(html).with_header(
                            tiny_http::Header::from_bytes(
                                "Content-Type",
                                "text/html; charset=utf-8",
                            )
                            .unwrap(),
                        );
                        let _ = req.respond(resp);
                    }
                }
        });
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
    *state.phone_device.lock() = None;
    *state.phone_last_seen.lock() = None;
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
    *state.phone_device.lock() = None;
    *state.phone_last_seen.lock() = None;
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
            .filter_map(|v| v.get("path").and_then(|x| x.as_str()).map(|s| s.to_ascii_lowercase()))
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
