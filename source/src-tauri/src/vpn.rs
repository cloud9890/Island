//! Module `src/vpn.rs` — Multi-client VPN detection, toggling, and IP country lookup (`country.is`).

use crate::state::AppState;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::{AppHandle, Emitter, State};

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn run_hidden_stdout(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn active_ras_connections() -> Vec<String> {
    let text = run_hidden_stdout("rasdial", &[]);
    let mut out = Vec::new();
    let mut in_list = false;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let low = t.to_lowercase();
        if low.contains("connected to") {
            in_list = true;
            continue;
        }
        if low.contains("command completed") || low.contains("no connections") {
            break;
        }
        if in_list {
            out.push(t.to_string());
        }
    }
    out
}

fn ras_pbk_profiles() -> Vec<String> {
    let mut profiles = BTreeSet::new();
    let mut pbks = Vec::new();
    if let Some(ad) = std::env::var_os("APPDATA") {
        pbks.push(PathBuf::from(ad).join(r"Microsoft\Network\Connections\Pbk\rasphone.pbk"));
    }
    if let Some(pd) = std::env::var_os("ProgramData") {
        pbks.push(PathBuf::from(pd).join(r"Microsoft\Network\Connections\Pbk\rasphone.pbk"));
    }
    for p in pbks {
        if let Ok(content) = std::fs::read_to_string(p) {
            for line in content.lines() {
                let t = line.trim();
                if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
                    profiles.insert(t[1..t.len() - 1].to_string());
                }
            }
        }
    }
    profiles.into_iter().collect()
}

fn find_program_path(candidates: &[&str]) -> Option<PathBuf> {
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    for rel in candidates {
        for base in [&pf, &pf86, &local].into_iter().flatten() {
            let p = base.join(rel);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

fn detect_installed_vpn_clients(adapters: &[(String, bool)]) -> Vec<Value> {
    let mut out = Vec::new();
    let adapter_active = |kw: &str| {
        adapters
            .iter()
            .any(|(d, on)| *on && d.to_ascii_lowercase().contains(kw))
    };

    if let Some(warp) = find_program_path(&[r"Cloudflare\Cloudflare WARP\warp-cli.exe"]) {
        let st = run_hidden_stdout(&warp.to_string_lossy(), &["status"]).to_lowercase();
        let on = st.contains("status update: connected")
            || st.contains("connected\n")
            || adapter_active("cloudflare")
            || adapter_active("warp");
        out.push(json!({ "id": "cli:warp", "name": "Cloudflare WARP", "on": on, "ready": true }));
    }

    if let Some(ts) = find_program_path(&[r"Tailscale\tailscale.exe"]) {
        let st = run_hidden_stdout(&ts.to_string_lossy(), &["status"]).to_lowercase();
        let on = adapter_active("tailscale") && !st.contains("tailscale is stopped");
        out.push(json!({ "id": "cli:tailscale", "name": "Tailscale", "on": on, "ready": true }));
    }

    if let Some(mv) = find_program_path(&[r"Mullvad VPN\resources\mullvad.exe"]) {
        let st = run_hidden_stdout(&mv.to_string_lossy(), &["status"]).to_lowercase();
        let on = st.starts_with("connected") || adapter_active("mullvad");
        out.push(json!({ "id": "cli:mullvad", "name": "Mullvad VPN", "on": on, "ready": true }));
    }

    if find_program_path(&[r"WireGuard\wireguard.exe"]).is_some() {
        let on = adapter_active("wireguard");
        out.push(json!({ "id": "app:wireguard", "name": "WireGuard", "on": on, "ready": true }));
    }

    if find_program_path(&[r"OpenVPN\bin\openvpn-gui.exe"]).is_some() {
        let on = adapter_active("openvpn") || adapter_active("tap-windows");
        out.push(json!({ "id": "app:openvpn", "name": "OpenVPN", "on": on, "ready": true }));
    }

    let gui_clients: &[(&str, &str, &[&str], &str)] = &[
        ("app:proton", "Proton VPN", &[r"Proton\VPN\ProtonVPN.Launcher.exe", r"Proton Technologies\ProtonVPN\ProtonVPN.exe"], "proton"),
        ("app:windscribe", "Windscribe", &[r"Windscribe\Windscribe.exe"], "windscribe"),
        ("app:amnezia", "AmneziaVPN", &[r"AmneziaVPN\AmneziaVPN.exe"], "amnezia"),
        ("app:outline", "Outline", &[r"Outline\Outline.exe", r"Programs\Outline\Outline.exe"], "outline"),
        ("app:happ", "Happ", &[r"Programs\Happ\Happ.exe", r"Happ\Happ.exe"], "happ"),
        ("app:v2raytun", "v2RayTun", &[r"Programs\v2RayTun\v2RayTun.exe", r"v2RayTun\v2RayTun.exe"], "v2ray"),
        ("app:karing", "Karing", &[r"Karing\karing.exe", r"Programs\Karing\karing.exe"], "karing"),
    ];
    for &(id, name, paths, kw) in gui_clients {
        if find_program_path(paths).is_some() {
            out.push(json!({ "id": id, "name": name, "on": adapter_active(kw), "ready": true }));
        }
    }

    out
}

pub fn list_vpns_for_controls(custom_on: &str, custom_off: &str) -> Vec<Value> {
    let active_ras = active_ras_connections();
    let pbk = ras_pbk_profiles();
    let adapters = crate::controls::detect_vpn_adapters_all();
    let mut list = Vec::new();
    let mut seen = BTreeSet::new();

    for name in &pbk {
        seen.insert(name.to_lowercase());
        let on = active_ras.iter().any(|a| a.eq_ignore_ascii_case(name));
        list.push(json!({
            "id": format!("ras:{}", name),
            "name": name,
            "on": on,
            "ready": true
        }));
    }
    for name in &active_ras {
        if seen.insert(name.to_lowercase()) {
            list.push(json!({
                "id": format!("ras:{}", name),
                "name": name,
                "on": true,
                "ready": true
            }));
        }
    }

    for client in detect_installed_vpn_clients(&adapters) {
        if let Some(nm) = client.get("name").and_then(|v| v.as_str()) {
            seen.insert(nm.to_lowercase());
        }
        list.push(client);
    }

    for (adapter, on) in adapters {
        let low = adapter.to_lowercase();
        let covered = seen.iter().any(|s| low.contains(s) || s.contains(&low));
        if !covered && seen.insert(low) {
            list.push(json!({
                "id": format!("if:{}", adapter),
                "name": adapter,
                "on": on,
                "ready": false
            }));
        }
    }

    if !custom_on.trim().is_empty() || !custom_off.trim().is_empty() {
        let active_any = list.iter().any(|x| x.get("on").and_then(|v| v.as_bool()) == Some(true));
        list.push(json!({
            "id": "custom",
            "name": "Custom VPN",
            "on": active_any,
            "ready": true
        }));
    }

    if list.is_empty() {
        list.push(json!({
            "id": "win:settings",
            "name": "Windows VPN",
            "on": false,
            "ready": true
        }));
    }
    list
}

pub fn current_vpn_chip(_lookup_ip: bool) -> Value {
    let ras = active_ras_connections();
    let vpn_name = ras
        .into_iter()
        .next()
        .or_else(crate::controls::detect_vpn_adapter_from_if_table);
    json!({
        "active": vpn_name.is_some(),
        "name": vpn_name
    })
}

#[tauri::command]
pub async fn vpn_chip(state: State<'_, AppState>) -> Result<Value, String> {
    let lookup = state.settings.lock().vpn_lookup_ip;
    Ok(current_vpn_chip(lookup))
}

#[tauri::command]
pub async fn vpn_refresh(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let lookup = state.settings.lock().vpn_lookup_ip;
    let mut chip = tokio::task::spawn_blocking(move || current_vpn_chip(lookup))
        .await
        .map_err(|e| e.to_string())?;
    if lookup {
        if let Ok(resp) = reqwest::get("https://api.country.is/").await {
            if let Ok(j) = resp.json::<Value>().await {
                chip["ip"] = j.get("ip").cloned().unwrap_or(Value::Null);
                chip["country"] = j.get("country").cloned().unwrap_or(Value::Null);
            }
        }
    }
    let _ = app.emit("vpn:update", chip.clone());
    Ok(chip)
}

#[tauri::command]
pub async fn vpn_toggle_now(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<Value, String> {
    let (on_cmd, off_cmd) = {
        let s = state.settings.lock();
        (s.vpn_custom_on.clone(), s.vpn_custom_off.clone())
    };
    let target_id = id.clone();

    tokio::task::spawn_blocking(move || {
        let active_ras = active_ras_connections();
        if let Some(target) = target_id.as_deref().and_then(|s| s.strip_prefix("ras:")) {
            let is_on = active_ras.iter().any(|a| a.eq_ignore_ascii_case(target));
            let mut args = vec![target];
            if is_on {
                args.push("/DISCONNECT");
            }
            let _ = Command::new("rasdial")
                .args(&args)
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        } else if target_id.as_deref() == Some("cli:warp") {
            if let Some(warp) = find_program_path(&[r"Cloudflare\Cloudflare WARP\warp-cli.exe"]) {
                let st = run_hidden_stdout(&warp.to_string_lossy(), &["status"]).to_lowercase();
                let verb = if st.contains("connected") && !st.contains("disconnected") {
                    "disconnect"
                } else {
                    "connect"
                };
                let _ = Command::new(warp)
                    .arg(verb)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        } else if target_id.as_deref() == Some("cli:tailscale") {
            if let Some(ts) = find_program_path(&[r"Tailscale\tailscale.exe"]) {
                let st = run_hidden_stdout(&ts.to_string_lossy(), &["status"]).to_lowercase();
                let verb = if st.contains("tailscale is stopped") { "up" } else { "down" };
                let _ = Command::new(ts)
                    .arg(verb)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        } else if target_id.as_deref() == Some("cli:mullvad") {
            if let Some(mv) = find_program_path(&[r"Mullvad VPN\resources\mullvad.exe"]) {
                let st = run_hidden_stdout(&mv.to_string_lossy(), &["status"]).to_lowercase();
                let verb = if st.starts_with("connected") { "disconnect" } else { "connect" };
                let _ = Command::new(mv)
                    .arg(verb)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        } else if let Some(app_id) = target_id.as_deref().and_then(|s| s.strip_prefix("app:")) {
            let candidates: &[&str] = match app_id {
                "wireguard" => &[r"WireGuard\wireguard.exe"],
                "openvpn" => &[r"OpenVPN\bin\openvpn-gui.exe"],
                "proton" => &[r"Proton\VPN\ProtonVPN.Launcher.exe", r"Proton Technologies\ProtonVPN\ProtonVPN.exe"],
                "windscribe" => &[r"Windscribe\Windscribe.exe"],
                "amnezia" => &[r"AmneziaVPN\AmneziaVPN.exe"],
                "outline" => &[r"Outline\Outline.exe", r"Programs\Outline\Outline.exe"],
                "happ" => &[r"Programs\Happ\Happ.exe", r"Happ\Happ.exe"],
                "v2raytun" => &[r"Programs\v2RayTun\v2RayTun.exe", r"v2RayTun\v2RayTun.exe"],
                "karing" => &[r"Karing\karing.exe", r"Programs\Karing\karing.exe"],
                _ => &[],
            };
            if let Some(exe) = find_program_path(candidates) {
                let _ = crate::commands::shell_open(&exe.to_string_lossy());
            }
        } else if target_id.as_deref() == Some("win:settings") || target_id.as_deref().map(|s| s.starts_with("if:")).unwrap_or(false) {
            let _ = crate::commands::shell_open("ms-settings:network-vpn");
        } else if !on_cmd.trim().is_empty() || !off_cmd.trim().is_empty() {
            let active = current_vpn_chip(false)
                .get("active")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let cmd = if active { off_cmd } else { on_cmd };
            if !cmd.trim().is_empty() {
                if Path::new(cmd.trim()).exists() || cmd.contains("://") {
                    let _ = crate::commands::shell_open(cmd.trim());
                } else {
                    let _ = Command::new("cmd")
                        .args(["/C", &cmd])
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();
                }
            }
        } else if let Some(first_pbk) = ras_pbk_profiles().into_iter().next() {
            let is_on = active_ras.iter().any(|a| a.eq_ignore_ascii_case(&first_pbk));
            let mut args = vec![first_pbk.as_str()];
            if is_on {
                args.push("/DISCONNECT");
            }
            let _ = Command::new("rasdial")
                .args(&args)
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        } else {
            let _ = crate::commands::shell_open("ms-settings:network-vpn");
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    vpn_refresh(app, state).await
}
