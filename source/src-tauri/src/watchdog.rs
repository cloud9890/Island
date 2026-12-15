//! Module `src/watchdog.rs` — Process/window enumeration, installed browsers, and Start Menu app discovery.

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use winreg::enums::*;
use winreg::RegKey;

pub fn list_running_process_names() -> Vec<String> {
    let mut out = BTreeSet::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut pe).is_ok() {
                loop {
                    let len = pe
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(pe.szExeFile.len());
                    let name = String::from_utf16_lossy(&pe.szExeFile[..len]);
                    if !name.is_empty() {
                        out.insert(name);
                    }
                    if Process32NextW(snap, &mut pe).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
    }
    out.into_iter().collect()
}

pub fn installed_browsers() -> Vec<Value> {
    let mut out = Vec::new();
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut seen = BTreeSet::new();

    for root in [&hkcu, &hklm] {
        if let Ok(clients) = root.open_subkey(r"SOFTWARE\Clients\StartMenuInternet") {
            for key_name in clients.enum_keys().flatten() {
                if !seen.insert(key_name.clone()) {
                    continue;
                }
                let display = clients
                    .open_subkey(&key_name)
                    .ok()
                    .and_then(|k| k.get_value::<String, _>("").ok())
                    .unwrap_or_else(|| key_name.clone());
                let exe = clients
                    .open_subkey(format!(r"{}\shell\open\command", key_name))
                    .ok()
                    .and_then(|k| k.get_value::<String, _>("").ok())
                    .unwrap_or_default();
                out.push(json!({
                    "id": key_name,
                    "name": display,
                    "command": exe.trim_matches('"')
                }));
            }
        }
    }
    out
}

pub fn scan_start_menu_apps(limit: usize) -> Vec<Value> {
    let mut dirs = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for d in dirs {
        walk_lnk(&d, &mut seen, &mut out, limit);
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn walk_lnk(dir: &Path, seen: &mut BTreeSet<String>, out: &mut Vec<Value>, limit: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return; };
    for entry in rd.flatten() {
        if out.len() >= limit {
            return;
        }
        let p = entry.path();
        if p.is_dir() {
            walk_lnk(&p, seen, out, limit);
        } else if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("lnk")).unwrap_or(false) {
            let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if !name.is_empty() && seen.insert(name.to_lowercase()) {
                out.push(json!({
                    "name": name,
                    "path": p.to_string_lossy().to_string(),
                    "kind": "app"
                }));
            }
        }
    }
}
