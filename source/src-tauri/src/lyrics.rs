//! Module `src/lyrics.rs` — Synced & plain lyrics lookup via `https://lrclib.net`.

use serde_json::{json, Value};

pub fn parse_lrc_lines(raw: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(after) = rest.strip_prefix('[') {
            if let Some((tag, rem)) = after.split_once(']') {
                if let Some((mm_s, ss_s)) = tag.split_once(':') {
                    if let (Ok(mm), Ok(ss)) = (mm_s.trim().parse::<u64>(), ss_s.trim().parse::<f64>()) {
                        let ms = mm * 60_000 + (ss * 1000.0).round() as u64;
                        times.push(ms);
                        rest = rem.trim();
                        continue;
                    }
                }
            }
            break;
        }
        let text = rest.trim();
        for ms in times {
            out.push(json!({ "ms": ms, "text": text }));
        }
    }
    out.sort_by_key(|v| v.get("ms").and_then(|x| x.as_u64()).unwrap_or(0));
    out
}

#[tauri::command]
pub async fn lyrics_get(
    artist: Option<String>,
    title: Option<String>,
    album: Option<String>,
    duration_ms: Option<u64>,
) -> Result<Value, String> {
    let t = title.unwrap_or_default().trim().to_string();
    if t.is_empty() {
        return Ok(json!({ "found": false, "instrumental": false, "synced": [], "plain": "" }));
    }
    let a = artist.unwrap_or_default().trim().to_string();
    let alb = album.unwrap_or_default().trim().to_string();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(concat!("Island/", env!("CARGO_PKG_VERSION"), " (https://islandapp.pro)"))
        .build()
        .map_err(|e| e.to_string())?;

    let mut params: Vec<(&str, String)> = vec![("track_name", t.clone())];
    if !a.is_empty() {
        params.push(("artist_name", a));
    }
    if !alb.is_empty() {
        params.push(("album_name", alb));
    }
    if let Some(d) = duration_ms {
        if d > 0 {
            params.push(("duration", (d / 1000).to_string()));
        }
    }

    let resp = client
        .get("https://lrclib.net/api/get")
        .query(&params)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if !resp.status().is_success() {
        return Ok(json!({ "found": false, "instrumental": false, "synced": [], "plain": "" }));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let instrumental = data.get("instrumental").and_then(|v| v.as_bool()).unwrap_or(false);
    let synced_raw = data.get("syncedLyrics").and_then(|v| v.as_str()).unwrap_or("");
    let plain = data.get("plainLyrics").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let synced = parse_lrc_lines(synced_raw);
    let found = !synced.is_empty() || !plain.trim().is_empty() || instrumental;
    Ok(json!({
        "found": found,
        "instrumental": instrumental,
        "synced": synced,
        "plain": plain
    }))
}
