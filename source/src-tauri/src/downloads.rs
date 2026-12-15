//! Module `src/downloads.rs` — Real-time Downloads watcher (`ReadDirectoryChangesW`), Chromium/Edge/Brave
//! `History` progress enrichment, completion card emission, & Restart Manager file lock check.

use crate::state::AppState;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
    RM_PROCESS_INFO,
};

const PARTIAL_EXTS: &[&str] = &[
    ".crdownload",
    ".part",
    ".tmp",
    ".opdownload",
    ".download",
    ".!ut",
    ".aria2",
];

#[derive(Clone, Debug)]
pub struct BrowserDlMeta {
    pub target_path: PathBuf,
    pub name: String,
    pub total_bytes: Option<u64>,
    pub received_bytes: u64,
    pub complete: bool,
}

#[derive(Clone)]
pub struct TrackedPart {
    pub name: String,
    pub final_path: PathBuf,
    pub size: u64,
    pub total: Option<u64>,
    pub speed: u64,
    pub last_seen: Instant,
}

#[derive(Default)]
struct DownloadTrackerState {
    active_parts: HashMap<PathBuf, TrackedPart>,
    pending_renames: Vec<(PathBuf, PathBuf)>,
    recently_completed: HashMap<String, Instant>,
    last_emitted_json: String,
    cached_hist_paths: Vec<PathBuf>,
    last_hist_discovery: Option<Instant>,
    last_hist_query: Option<Instant>,
    cached_browser_meta: HashMap<String, BrowserDlMeta>,
}

static DOWNLOAD_TRACKER: Mutex<Option<DownloadTrackerState>> = Mutex::new(None);
static WATCHER_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn file_locked_by_processes(path: &Path) -> Vec<String> {
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut handle = 0u32;
    let mut key_buf = [0u16; (CCH_RM_SESSION_KEY + 1) as usize];
    unsafe {
        if RmStartSession(&mut handle, Some(0), windows::core::PWSTR(key_buf.as_mut_ptr())).0 != 0 {
            return vec![];
        }
        let files = [PCWSTR(wide.as_ptr())];
        let mut names = Vec::new();
        if RmRegisterResources(handle, Some(&files), None, None).0 == 0 {
            let mut needed = 0u32;
            let mut count = 0u32;
            let mut reasons = 0u32;
            let _ = RmGetList(handle, &mut needed, &mut count, None, &mut reasons);
            if needed > 0 {
                let mut infos = vec![RM_PROCESS_INFO::default(); needed as usize];
                count = needed;
                if RmGetList(
                    handle,
                    &mut needed,
                    &mut count,
                    Some(infos.as_mut_ptr()),
                    &mut reasons,
                )
                .0 == 0
                {
                    for info in infos.iter().take(count as usize) {
                        let s = String::from_utf16_lossy(&info.strAppName)
                            .trim_end_matches('\0')
                            .to_string();
                        if !s.is_empty() {
                            names.push(s);
                        }
                    }
                }
            }
        }
        let _ = RmEndSession(handle);
        names
    }
}

pub fn effective_downloads_dir(custom: &str) -> Option<PathBuf> {
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let dl = PathBuf::from(up).join("Downloads");
        if dl.is_dir() {
            return Some(dl);
        }
    }
    None
}

fn is_ignored(fname: &str, ignore: &[String]) -> bool {
    let low = fname.to_lowercase();
    ignore
        .iter()
        .any(|ig| !ig.is_empty() && low.contains(&ig.trim().to_lowercase()))
}

pub fn strip_partial_ext(file_name: &str, include_torrents: bool) -> Option<String> {
    let low = file_name.to_lowercase();
    for ext in PARTIAL_EXTS {
        if low.ends_with(ext) && file_name.len() > ext.len() {
            return Some(file_name[..file_name.len() - ext.len()].to_string());
        }
    }
    if include_torrents && low.ends_with(".!qb") && file_name.len() > 4 {
        return Some(file_name[..file_name.len() - 4].to_string());
    }
    None
}

fn norm_path_key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").to_ascii_lowercase()
}

fn discover_browser_history_dbs() -> Vec<PathBuf> {
    let Some(local_app) = std::env::var_os("LOCALAPPDATA") else {
        return vec![];
    };
    let base = PathBuf::from(local_app);
    let roots = [
        base.join(r"Microsoft\Edge\User Data"),
        base.join(r"Google\Chrome\User Data"),
        base.join(r"BraveSoftware\Brave-Browser\User Data"),
        base.join(r"Vivaldi\User Data"),
        base.join(r"Opera Software\Opera Stable"),
        base.join(r"Yandex\YandexBrowser\User Data"),
    ];
    let mut found = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let direct = root.join("History");
        if direct.is_file() {
            found.push(direct);
        }
        if let Ok(rd) = std::fs::read_dir(&root) {
            for ent in rd.flatten() {
                let p = ent.path();
                if !p.is_dir() {
                    continue;
                }
                let name = ent.file_name().to_string_lossy().to_string();
                if name == "Default" || name.starts_with("Profile ") {
                    let h = p.join("History");
                    if h.is_file() {
                        found.push(h);
                    }
                }
            }
        }
    }
    found
}

fn read_browser_history_into(
    db_path: &Path,
    scratch_db: &Path,
    out: &mut HashMap<String, BrowserDlMeta>,
) {
    // Open with full sharing mode so Chrome/Edge keeping History locked never blocks us.
    let Ok(mut src) = OpenOptions::new().read(true).share_mode(0x7).open(db_path) else {
        return;
    };
    let mut buf = Vec::new();
    if src.read_to_end(&mut buf).is_err() || buf.is_empty() {
        return;
    }
    if let Some(parent) = scratch_db.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut dst) = std::fs::File::create(scratch_db) {
        if dst.write_all(&buf).is_err() {
            return;
        }
    } else {
        return;
    }
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        scratch_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT current_path, target_path, received_bytes, total_bytes, state \
         FROM downloads ORDER BY id DESC LIMIT 16",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        let cur: String = row.get(0)?;
        let tgt: String = row.get(1)?;
        let recv: i64 = row.get(2)?;
        let tot: i64 = row.get(3)?;
        let state: i64 = row.get(4)?;
        Ok((cur, tgt, recv.max(0) as u64, tot, state))
    }) else {
        return;
    };
    for r in rows.flatten() {
        let (cur_str, tgt_str, recv, tot, state) = r;
        if cur_str.is_empty() || tgt_str.is_empty() {
            continue;
        }
        let target_path = PathBuf::from(&tgt_str);
        let name = target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&tgt_str)
            .to_string();
        let meta = BrowserDlMeta {
            target_path,
            name,
            total_bytes: if tot > 0 { Some(tot as u64) } else { None },
            received_bytes: recv,
            complete: state == 1,
        };
        let cur_key = norm_path_key(Path::new(&cur_str));
        out.entry(cur_key).or_insert_with(|| meta.clone());
    }
}

fn scan_partial_files(
    dir: &Path,
    ignore: &[String],
    include_torrents: bool,
) -> Vec<(PathBuf, String, PathBuf, u64)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut found = Vec::new();
    let now = SystemTime::now();
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if fname.is_empty() || fname.starts_with('.') || is_ignored(&fname, ignore) {
            continue;
        }
        let Some(clean_name) = strip_partial_ext(&fname, include_torrents) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        // Ignore stale partial leftovers older than 2 hours
        if let Ok(mod_t) = meta.modified() {
            if now.duration_since(mod_t).map(|d| d.as_secs()).unwrap_or(0) > 7200 {
                continue;
            }
        }
        let final_path = path
            .parent()
            .map(|p| p.join(&clean_name))
            .unwrap_or_else(|| PathBuf::from(&clean_name));
        found.push((path, clean_name, final_path, meta.len()));
    }
    found
}

fn make_completed_peek(final_path: &Path) -> Option<Value> {
    if !final_path.is_file() {
        return None;
    }
    let meta = std::fs::metadata(final_path).ok()?;
    if meta.len() == 0 {
        return None;
    }
    let name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return None;
    }
    let final_str = final_path.to_string_lossy().to_string();
    let icon = crate::linkicon::extract_shell_icon_data_url(&final_str);
    Some(json!({
        "path": final_str,
        "name": name,
        "size": meta.len(),
        "icon": icon
    }))
}

pub fn evaluate_downloads_step(
    dir: &Path,
    ignore: &[String],
    include_torrents: bool,
    active_parts: &mut HashMap<PathBuf, TrackedPart>,
    renames: &[(PathBuf, PathBuf)],
    browser_meta: &HashMap<String, BrowserDlMeta>,
    recently_completed: &mut HashMap<String, Instant>,
    now: Instant,
) -> (Vec<Value>, Vec<Value>) {
    // Expire deduplication entries older than 5 seconds
    recently_completed.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));

    let current_parts = scan_partial_files(dir, ignore, include_torrents);
    let mut active_list: Vec<Value> = Vec::new();
    let mut completed_peeks: Vec<Value> = Vec::new();
    let mut next_parts: HashMap<PathBuf, TrackedPart> = HashMap::new();

    for (part_path, fallback_name, fallback_final, disk_size) in current_parts {
        let key = norm_path_key(&part_path);
        let bmeta = browser_meta.get(&key);
        let display_name = bmeta
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or(fallback_name);
        let final_path = bmeta
            .map(|m| m.target_path.clone())
            .unwrap_or(fallback_final);
        let size = bmeta
            .map(|m| m.received_bytes.max(disk_size))
            .unwrap_or(disk_size);
        let total = bmeta.and_then(|m| m.total_bytes);

        let speed = if let Some(prev) = active_parts.get(&part_path) {
            let dt = now.duration_since(prev.last_seen).as_secs_f64().max(0.15);
            let delta = size.saturating_sub(prev.size);
            if delta > 0 {
                (delta as f64 / dt) as u64
            } else {
                (prev.speed as f64 * 0.72) as u64
            }
        } else {
            0
        };

        next_parts.insert(
            part_path.clone(),
            TrackedPart {
                name: display_name.clone(),
                final_path,
                size,
                total,
                speed,
                last_seen: now,
            },
        );

        active_list.push(json!({
            "id": part_path.to_string_lossy().to_string(),
            "name": display_name,
            "path": part_path.to_string_lossy().to_string(),
            "size": size,
            "total": total,
            "speed": speed,
            "phase": "download"
        }));
    }

    let mut try_push_done = |target: &Path| {
        let fname = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if fname.is_empty()
            || fname.starts_with('.')
            || is_ignored(fname, ignore)
            || strip_partial_ext(fname, true).is_some()
        {
            return;
        }
        let k = norm_path_key(target);
        if recently_completed.contains_key(&k) {
            return;
        }
        if let Some(peek) = make_completed_peek(target) {
            recently_completed.insert(k, now);
            completed_peeks.push(peek);
        }
    };

    // 1. Exact OS rename events (catches Unconfirmed XXXX.crdownload -> real_name.ext even < 50ms)
    for (_old_part, new_final) in renames {
        try_push_done(new_final);
    }

    // 2. Fallback: previously tracked partial file disappeared and final/browser target exists
    for (old_part, info) in active_parts.iter() {
        if !next_parts.contains_key(old_part) {
            let key = norm_path_key(old_part);
            if let Some(bmeta) = browser_meta.get(&key) {
                try_push_done(&bmeta.target_path);
            }
            try_push_done(&info.final_path);
        }
    }

    *active_parts = next_parts;
    (active_list, completed_peeks)
}

fn ensure_dir_watcher(app: &AppHandle, dir: &Path) {
    {
        let mut guard = WATCHER_DIR.lock();
        if guard.as_ref().map(|p| norm_path_key(p) == norm_path_key(dir)).unwrap_or(false) {
            return;
        }
        *guard = Some(dir.to_path_buf());
    }

    let watch_dir = dir.to_path_buf();
    let app_c = app.clone();
    std::thread::spawn(move || {
        let wide: Vec<u16> = watch_dir
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        };
        let Ok(h) = handle else {
            return;
        };
        if h == INVALID_HANDLE_VALUE || h.0.is_null() {
            return;
        }

        let mut buf = vec![0u32; 8192];
        let buf_bytes = buf.len() * 4;
        loop {
            let still_same = WATCHER_DIR
                .lock()
                .as_ref()
                .map(|p| norm_path_key(p) == norm_path_key(&watch_dir))
                .unwrap_or(false);
            if !still_same {
                break;
            }

            let mut bytes_returned = 0u32;
            let ok = unsafe {
                ReadDirectoryChangesW(
                    h,
                    buf.as_mut_ptr() as *mut std::ffi::c_void,
                    buf_bytes as u32,
                    false,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_SIZE
                        | FILE_NOTIFY_CHANGE_LAST_WRITE,
                    Some(&mut bytes_returned),
                    None,
                    None,
                )
            };
            if ok.is_err() || bytes_returned == 0 {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }

            let mut renames: Vec<(PathBuf, PathBuf)> = Vec::new();
            let mut saw_partial_or_rename = false;
            let mut old_name: Option<String> = None;
            let mut offset = 0usize;
            let base_ptr = buf.as_ptr() as *const u8;

            while offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() <= bytes_returned as usize {
                let info_ptr = unsafe { base_ptr.add(offset) as *const FILE_NOTIFY_INFORMATION };
                let info = unsafe { std::ptr::read_unaligned(info_ptr) };
                let name_len = (info.FileNameLength as usize) / 2;
                let fname_ptr = unsafe { std::ptr::addr_of!((*info_ptr).FileName) as *const u16 };
                let mut chars = Vec::with_capacity(name_len);
                for i in 0..name_len {
                    chars.push(unsafe { std::ptr::read_unaligned(fname_ptr.add(i)) });
                }
                let rel_name = String::from_utf16_lossy(&chars);

                match info.Action {
                    x if x == FILE_ACTION_RENAMED_OLD_NAME => {
                        old_name = Some(rel_name);
                    }
                    x if x == FILE_ACTION_RENAMED_NEW_NAME => {
                        if let Some(prev) = old_name.take() {
                            if strip_partial_ext(&prev, true).is_some()
                                && strip_partial_ext(&rel_name, true).is_none()
                            {
                                renames.push((watch_dir.join(&prev), watch_dir.join(&rel_name)));
                                saw_partial_or_rename = true;
                            }
                        }
                    }
                    x if x == FILE_ACTION_ADDED || x == FILE_ACTION_MODIFIED => {
                        if strip_partial_ext(&rel_name, true).is_some() {
                            saw_partial_or_rename = true;
                        }
                    }
                    _ => {}
                }

                if info.NextEntryOffset == 0 {
                    break;
                }
                offset = offset.saturating_add(info.NextEntryOffset as usize);
            }

            if !renames.is_empty() {
                let mut guard = DOWNLOAD_TRACKER.lock();
                let st = guard.get_or_insert_with(DownloadTrackerState::default);
                st.pending_renames.extend(renames);
            }
            if saw_partial_or_rename {
                poll_downloads_tick(&app_c);
            }
        }
        unsafe {
            let _ = CloseHandle(h);
        }
    });
}

pub fn poll_downloads_tick(app: &AppHandle) {
    let (show_dl, dl_dir_cfg, dl_ignore, dl_torrents, steam_dl, scratch_db) =
        if let Some(state) = app.try_state::<AppState>() {
            let s = state.settings.lock();
            (
                s.show_downloads,
                s.downloads_dir.clone(),
                s.downloads_ignore.clone(),
                s.downloads_torrents,
                s.steam_downloads,
                state.data_dir.join("tmp_dl_hist.db"),
            )
        } else {
            return;
        };

    if !show_dl {
        let mut guard = DOWNLOAD_TRACKER.lock();
        let st = guard.get_or_insert_with(DownloadTrackerState::default);
        if st.last_emitted_json != "[]" {
            st.active_parts.clear();
            st.pending_renames.clear();
            st.last_emitted_json = "[]".into();
            let _ = app.emit("downloads:update", json!([]));
        }
        return;
    }

    let dl_dir = effective_downloads_dir(&dl_dir_cfg);
    if let Some(ref d) = dl_dir {
        ensure_dir_watcher(app, d);
    }

    let now = Instant::now();
    let (mut active_list, completed_peeks) = if let Some(ref d) = dl_dir {
        let mut guard = DOWNLOAD_TRACKER.lock();
        let st = guard.get_or_insert_with(DownloadTrackerState::default);
        let renames = std::mem::take(&mut st.pending_renames);

        // Quick pre-check if partial files or active tracked parts exist -> refresh browser History metadata
        let has_partials = !st.active_parts.is_empty()
            || !renames.is_empty()
            || !scan_partial_files(d, &dl_ignore, dl_torrents).is_empty();

        if has_partials {
            let rediscover = st
                .last_hist_discovery
                .map(|t| now.duration_since(t) > Duration::from_secs(60))
                .unwrap_or(true);
            if rediscover {
                st.cached_hist_paths = discover_browser_history_dbs();
                st.last_hist_discovery = Some(now);
            }
            let requery = st
                .last_hist_query
                .map(|t| now.duration_since(t) > Duration::from_millis(400))
                .unwrap_or(true);
            if requery && !st.cached_hist_paths.is_empty() {
                let mut map = HashMap::new();
                for db in &st.cached_hist_paths {
                    read_browser_history_into(db, &scratch_db, &mut map);
                }
                st.cached_browser_meta = map;
                st.last_hist_query = Some(now);
            }
        }

        let DownloadTrackerState {
            active_parts,
            recently_completed,
            cached_browser_meta,
            ..
        } = st;

        evaluate_downloads_step(
            d,
            &dl_ignore,
            dl_torrents,
            active_parts,
            &renames,
            cached_browser_meta,
            recently_completed,
            now,
        )
    } else {
        (Vec::new(), Vec::new())
    };

    if steam_dl {
        active_list.extend(crate::steam::active_steam_downloads());
    }

    let serialized = serde_json::to_string(&active_list).unwrap_or_else(|_| "[]".into());
    let should_emit = {
        let mut guard = DOWNLOAD_TRACKER.lock();
        let st = guard.get_or_insert_with(DownloadTrackerState::default);
        if st.last_emitted_json != serialized {
            st.last_emitted_json = serialized;
            true
        } else {
            false
        }
    };
    if should_emit {
        let _ = app.emit("downloads:update", json!(active_list));
    }

    for file_obj in completed_peeks {
        if let Some(st) = app.try_state::<AppState>() {
            st.log(&format!("downloads:done {}", file_obj.get("name").and_then(|v| v.as_str()).unwrap_or("")));
        }
        let _ = app.emit("downloads:done", file_obj);
    }
}
