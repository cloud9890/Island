//! Module `src/lyrics.rs` — Synced & plain lyrics lookup via `https://lrclib.net`.

use regex::Regex;
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub fn parse_lrc_lines(raw: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let raw = raw.trim_start_matches('\u{feff}');
    let offset = raw
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("[offset:")?
                .strip_suffix(']')?
                .trim()
                .parse::<i64>()
                .ok()
        })
        .unwrap_or_default();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(after) = rest.strip_prefix('[') {
            if let Some((tag, rem)) = after.split_once(']') {
                if let Some((mm_s, ss_s)) = tag.split_once(':') {
                    if let (Ok(mm), Ok(ss)) =
                        (mm_s.trim().parse::<u64>(), ss_s.trim().parse::<f64>())
                    {
                        if mm > 1440 || !ss.is_finite() || !(0.0..60.0).contains(&ss) {
                            break;
                        }
                        let ms = (mm * 60_000 + (ss * 1000.0).round() as u64)
                            .saturating_add_signed(offset.saturating_neg());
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

static VIDEO_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ix)\s*(?:[\[(|]\s*|\s+[-\u{2013}\u{2014}]\s+)(?:official\s+)?(?:music\s+video|video|audio|lyrics?(?:\s+video)?|visuali[sz]er|hd|4k)(?:\s+(?:hd|4k))?\s*[\])]*\s*$").unwrap()
});
static CHANNEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*(?:-\s*topic|vevo)\s*$").unwrap());
static FEATURE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+[\[(]?(?:feat(?:uring)?|ft)\.?\s+.+$").unwrap());
static RETRY_AFTER: Mutex<Option<Instant>> = Mutex::new(None);

fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn clean_metadata(artist: &str, title: &str) -> (String, String) {
    let mut artist = CHANNEL.replace(artist.trim(), "").trim().to_owned();
    let mut title = title.trim();
    while let Some(label) = VIDEO_LABEL.find(title) {
        title = title[..label.start()].trim();
    }
    for separator in [" - ", " \u{2013} ", " \u{2014} "] {
        if let Some((name, song)) = title.split_once(separator) {
            if !name.trim().is_empty()
                && !song.trim().is_empty()
                && (artist.is_empty() || normalized(name) == normalized(&artist))
            {
                artist = name.trim().to_owned();
                title = song.trim();
                break;
            }
        }
    }
    (
        FEATURE.replace(&artist, "").trim().to_owned(),
        FEATURE.replace(title, "").trim().to_owned(),
    )
}

fn lyrics(data: &Value) -> Value {
    let instrumental = data["instrumental"].as_bool().unwrap_or(false);
    let plain = data["plainLyrics"].as_str().unwrap_or_default().trim();
    let mut synced = parse_lrc_lines(data["syncedLyrics"].as_str().unwrap_or_default());
    if !synced
        .iter()
        .any(|line| line["text"].as_str().is_some_and(|s| !s.is_empty()))
    {
        synced.clear();
    }
    json!({
        "found": !synced.is_empty() || !plain.is_empty() || instrumental,
        "instrumental": instrumental, "synced": synced, "plain": plain
    })
}

fn timed(result: &Value) -> bool {
    result["synced"].as_array().is_some_and(|v| !v.is_empty())
}

// A search is less precise than an exact lookup. Preserve version labels
// (live, remix, acoustic) and reject ambiguous title-only matches.
fn search_match(
    rows: &[Value],
    artist: &str,
    title: &str,
    album: &str,
    seconds: u64,
) -> Option<Value> {
    let title = normalized(title);
    let artist = normalized(artist);
    if title.is_empty() || (artist.is_empty() && seconds == 0) {
        return None;
    }
    let mut best = None;
    let mut matched_artist = None;
    for row in rows {
        let (Some(credit), Some(track)) = (row["artistName"].as_str(), row["trackName"].as_str())
        else {
            continue;
        };
        let (by, name) = clean_metadata(credit, track);
        let by = normalized(&by);
        if normalized(&name) != title || by.is_empty() || (!artist.is_empty() && by != artist) {
            continue;
        }
        let length = row["duration"].as_f64().unwrap_or_default().round() as u64;
        let difference = if seconds > 0 {
            seconds.abs_diff(length)
        } else {
            0
        };
        if difference > (if artist.is_empty() { 2 } else { 10 }) {
            continue;
        }
        if artist.is_empty() && matched_artist.as_ref().is_some_and(|other| other != &by) {
            return None;
        }
        matched_artist = Some(by);
        let mut result = lyrics(row);
        if !result["found"].as_bool().unwrap_or(false) {
            continue;
        }
        // A longer video intro makes line timing unreliable. Still show
        // readable lyrics in the expanded player if the recording matches.
        if difference > 3 && timed(&result) {
            if result["plain"] == "" {
                result["plain"] = Value::String(
                    result["synced"]
                        .as_array()?
                        .iter()
                        .filter_map(|line| line["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            result["synced"] = json!([]);
        }
        let same_album = !album.is_empty()
            && normalized(album) == normalized(row["albumName"].as_str().unwrap_or_default());
        let rank = (
            timed(&result),
            same_album,
            !result["instrumental"].as_bool().unwrap_or(false),
            10 - difference,
        );
        if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
            best = Some((rank, result));
        }
    }
    best.map(|(_, result)| result)
}

async fn request(
    client: &reqwest::Client,
    path: &str,
    params: &[(&str, &str)],
) -> Result<Value, String> {
    if RETRY_AFTER
        .lock()
        .unwrap()
        .is_some_and(|until| Instant::now() < until)
    {
        return Err("Lyrics service is busy".into());
    }
    let response = client
        .get(format!("https://lrclib.net/api/{path}"))
        .query(params)
        .send()
        .await
        .map_err(|_| "Lyrics service unreachable".to_owned())?;
    match response.status().as_u16() {
        404 | 400 => Ok(Value::Null),
        429 | 503 => {
            let seconds = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                .unwrap_or(15)
                .clamp(1, 3600);
            *RETRY_AFTER.lock().unwrap() = Some(Instant::now() + Duration::from_secs(seconds));
            Err("Lyrics service is busy".into())
        }
        200 => response
            .json()
            .await
            .map_err(|_| "Invalid lyrics response".into()),
        _ => Err("Lyrics service unavailable".into()),
    }
}

#[tauri::command]
pub async fn lyrics_get(
    artist: Option<String>,
    title: Option<String>,
    album: Option<String>,
    duration_ms: Option<u64>,
) -> Result<Value, String> {
    let title = title.unwrap_or_default();
    let artist = artist.unwrap_or_default();
    let album = album.unwrap_or_default();
    let (title, artist, album) = (title.trim(), artist.trim(), album.trim());
    let seconds = duration_ms.unwrap_or_default().saturating_add(500) / 1000;
    let (by, song) = clean_metadata(artist, title);
    let mut fallback = lyrics(&Value::Null);
    if song.is_empty() || (by.is_empty() && seconds == 0) {
        return Ok(fallback);
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent(concat!("Island/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    if !artist.is_empty() {
        let length = seconds.to_string();
        let mut params = vec![("track_name", title), ("artist_name", artist)];
        if !album.is_empty() {
            params.push(("album_name", album));
        }
        if seconds > 0 {
            params.push(("duration", length.as_str()));
        }
        fallback = lyrics(&request(&client, "get", &params).await?);
        if timed(&fallback) || fallback["instrumental"] == true {
            return Ok(fallback);
        }
    }
    let mut params = vec![("track_name", song.as_str())];
    if !by.is_empty() {
        params.push(("artist_name", by.as_str()));
    }
    match request(&client, "search", &params).await {
        Ok(rows) => {
            if let Some(candidate) = rows
                .as_array()
                .and_then(|r| search_match(r, &by, &song, album, seconds))
            {
                if timed(&candidate) || fallback["found"] != true {
                    return Ok(candidate);
                }
            }
        }
        Err(error) if fallback["found"] != true => return Err(error),
        Err(_) => {}
    }
    // A video channel may be credited as the artist. Only use a different
    // artist embedded in the title when the track length also agrees.
    if fallback["found"] != true && seconds > 0 {
        let (credited, track) = clean_metadata("", title);
        if !credited.is_empty() && track != song && !track.is_empty() {
            let params = [
                ("track_name", track.as_str()),
                ("artist_name", credited.as_str()),
            ];
            let rows = request(&client, "search", &params).await?;
            if let Some(rows) = rows.as_array() {
                let close: Vec<_> = rows
                    .iter()
                    .filter(|row| {
                        row["duration"]
                            .as_f64()
                            .is_some_and(|d| (d - seconds as f64).abs() <= 2.0)
                    })
                    .cloned()
                    .collect();
                if let Some(candidate) = search_match(&close, &credited, &track, album, seconds) {
                    return Ok(candidate);
                }
            }
        }
    }
    Ok(fallback)
}
