//! Module `src/steam.rs` — Steam library & `appmanifest_*.acf` active download tracker.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

pub fn find_steam_path() -> Option<PathBuf> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(k) = hkcu.open_subkey(r"Software\Valve\Steam") {
        if let Ok(p) = k.get_value::<String, _>("SteamPath") {
            return Some(PathBuf::from(p));
        }
    }
    let fallback = PathBuf::from(r"C:\Program Files (x86)\Steam");
    if fallback.exists() {
        Some(fallback)
    } else {
        None
    }
}

fn find_library_roots(steam_root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam_root.to_path_buf()];
    let vdf = steam_root.join("steamapps").join("libraryfolders.vdf");
    if let Ok(content) = std::fs::read_to_string(&vdf) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("\"path\"") {
                if let Some(val) = trimmed.split('"').nth(3) {
                    let p = PathBuf::from(val.replace("\\\\", "\\"));
                    if p.exists() && !libs.iter().any(|x| x == &p) {
                        libs.push(p);
                    }
                }
            }
        }
    }
    libs
}

fn extract_acf_str(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix(&needle) {
            let parts: Vec<&str> = rest.split('"').collect();
            if parts.len() >= 2 {
                return Some(parts[1].to_string());
            }
        }
    }
    None
}

fn read_content_log_speed_bps(steam_root: &Path) -> u64 {
    let log_path = steam_root.join("logs").join("content_log.txt");
    let Ok(content) = std::fs::read_to_string(log_path) else {
        return 0;
    };
    for line in content.lines().rev().take(60) {
        if let Some(idx) = line.find("Current download rate:") {
            let after = &line[idx + "Current download rate:".len()..];
            let num_str: String = after
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(mbps) = num_str.parse::<f64>() {
                // Steam reports Mbps -> bytes/sec
                if after.contains("Mbps") {
                    return ((mbps * 1_000_000.0) / 8.0) as u64;
                } else if after.contains("MB/s") {
                    return (mbps * 1_000_000.0) as u64;
                }
            }
        }
    }
    0
}

pub fn active_steam_downloads() -> Vec<Value> {
    let Some(steam_root) = find_steam_path() else {
        return vec![];
    };
    let speed_bps = read_content_log_speed_bps(&steam_root);
    let mut out = Vec::new();
    for lib in find_library_roots(&steam_root) {
        let apps_dir = lib.join("steamapps");
        let Ok(rd) = std::fs::read_dir(&apps_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !fname.starts_with("appmanifest_") || !fname.ends_with(".acf") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let state_flags: u32 = extract_acf_str(&text, "StateFlags")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            // Bit 1024 (0x400) downloading, 2048 (0x800) staging; exclude fully installed (4)
            let is_downloading = (state_flags & 1024) != 0 || (state_flags & 2) != 0 && state_flags != 4;
            let is_staging = (state_flags & 2048) != 0;
            if !is_downloading && !is_staging {
                continue;
            }
            let name = extract_acf_str(&text, "name").unwrap_or_else(|| "Steam".into());
            let app_id = extract_acf_str(&text, "appid").unwrap_or_else(|| fname.into());
            let b_dl: u64 = extract_acf_str(&text, "BytesDownloaded")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let b_to_dl: u64 = extract_acf_str(&text, "BytesToDownload")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let b_staged: u64 = extract_acf_str(&text, "BytesStaged")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let b_to_stage: u64 = extract_acf_str(&text, "BytesToStage")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);

            let (size, total, phase) = if is_staging && b_to_stage > 0 && b_dl >= b_to_dl {
                (b_staged, Some(b_to_stage), "staging")
            } else if b_to_dl > 0 {
                (b_dl, Some(b_to_dl), "download")
            } else {
                continue;
            };

            out.push(json!({
                "id": format!("steam:{}", app_id),
                "name": name,
                "path": apps_dir.to_string_lossy().to_string(),
                "size": size,
                "total": total,
                "speed": if phase == "download" { speed_bps } else { 0 },
                "phase": phase,
                "steam": true
            }));
        }
    }
    out
}

pub fn read_steam_download_status() -> Option<Value> {
    active_steam_downloads().into_iter().next()
}
