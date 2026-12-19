//! Shared application state, Settings persistence, and SQLite storage (`island.db`).

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64};
use std::sync::Arc;

fn deserialize_bool_or_u32<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Value::deserialize(deserializer)?;
    Ok(match v {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_u64().map(|u| u > 0).or_else(|| n.as_f64().map(|f| f > 0.0)).unwrap_or(true),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "on" | "yes"),
        _ => true,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub autostart: bool,
    pub hover_delay_ms: u64,
    pub collapse_delay_ms: u64,
    pub style: String,
    pub hide_in_fullscreen: bool,
    pub fullscreen_peek_edge: bool,
    pub capture_visible: bool,
    pub auto_hide: bool,
    pub show_on_desktop: bool,
    pub auto_hide_music: bool,
    pub hide_only_under: bool,
    pub through: bool,
    pub opacity_through: u8,
    pub offset_x: i32,
    pub under_taskbar: bool,
    pub monitor: Option<String>,
    pub liquid_spectrum: bool,
    pub snow: String,
    pub snow_screen: bool,
    pub snow_screens: String,
    pub snow_from: String,
    pub snow_to: String,
    pub snow_amount: u32,
    #[serde(deserialize_with = "deserialize_bool_or_u32")]
    pub snow_fall: bool,
    pub snow_cap: bool,
    pub garland: String,
    pub notch_bar: bool,
    pub notch_look: String,
    pub theme: String,
    pub scale: f64,
    pub opacity_rest: u8,
    pub opacity_open: u8,
    pub island_color: String,
    pub island_colors: Option<Value>,
    #[serde(alias = "hotDraw")]
    pub shot_draw: bool,
    pub show_clock: bool,
    pub clock_seconds: bool,
    pub clock_format: String,
    pub show_battery: bool,
    pub media_pill: String,
    pub lyrics: bool,
    pub lyrics_in_player: bool,
    pub lyrics_in_home: bool,
    pub home_player: String,
    pub alert_sound: String,
    pub downloads_in_pill: String,
    pub device_battery: String,
    pub device_battery_low: u8,
    pub load_in_pill: Vec<String>,
    pub gpu_acceleration: bool,
    pub paste_on_click: bool,
    pub hotkey_toggle: String,
    pub hotkey_area: String,
    pub hotkey_screen: String,
    pub hotkey_ocr: String,
    pub hotkey_clipboard: String,
    pub hotkey_plain_paste: String,
    pub hotkey_mic: String,
    pub hotkey_color: String,
    pub hotkey_qr: String,
    pub hotkey_palette: String,
    pub hotkey_record: String,
    pub hotkey_chat: String,
    pub hotkey_dictate: String,
    pub hotkey_through: String,
    pub hotkey_vpn: String,
    pub hotkey_media_pill: String,
    pub hotkey_theme: String,
    pub hotkey_web_ai: String,
    pub hotkey_fullscreen: String,
    pub hotkey_voice_command: String,
    pub hotkey_auto_hide: String,
    pub free_keys_in_fullscreen: bool,
    pub media_ignored: Vec<String>,
    pub card_time: String,
    pub home_hidden: Vec<String>,
    pub tabs_hidden: Vec<String>,
    pub liquid_with: bool,
    pub record_format: String,
    pub recording_fps: u32,
    pub recording_sound: String,
    pub recording_system_level: u32,
    pub recording_mic_level: u32,
    pub recording_quality: String,
    pub clip_limit: usize,
    pub clip_excluded_apps: Vec<String>,
    pub screenshot_dir: String,
    pub recording_dir: String,
    pub upload_service: String,
    pub upload_key: String,
    pub show_notifications: bool,
    pub notify_muted: Vec<String>,
    pub palette_files: bool,
    pub palette_folders: Vec<String>,
    pub hide_for_apps: Vec<String>,
    pub keep_for_apps: Vec<String>,
    pub hide_for_apps_mode: String,
    pub search_engine: String,
    pub search_url: String,
    pub module_media: bool,
    pub module_shelf: bool,
    pub module_launcher: bool,
    pub module_controls: bool,
    pub controls_net: String,
    pub vpn_custom_name: String,
    pub vpn_custom_on: String,
    pub vpn_custom_off: String,
    pub vpn_custom_admin: bool,
    pub audio_output: bool,
    pub audio_input: bool,
    pub show_volume: bool,
    pub show_layout: bool,
    pub layout_in_pill: bool,
    pub desktop_in_pill: bool,
    pub show_caps: bool,
    pub show_downloads: bool,
    pub steam_downloads: bool,
    pub obs_status: bool,
    pub obs_port: u16,
    pub agents_status: bool,
    pub agents_ask: bool,
    pub show_privacy: bool,
    pub show_vpn: bool,
    pub vpn_lookup_ip: bool,
    pub downloads_dir: String,
    pub downloads_ignore: Vec<String>,
    pub downloads_torrents: bool,
    pub check_updates: bool,
    pub mascot: bool,
    pub character: Option<String>,
    pub character_music: String,
    pub character_size: String,
    pub language: String,
    pub ai_base_url: String,
    pub ai_model: String,
    pub ai_proxy: String,
    pub stt_base_url: String,
    pub stt_model: String,
    pub stt_language: String,
    pub dictate_paste: bool,
    pub module_weather: bool,
    pub weather_city: String,
    pub weather_lat: Option<f64>,
    pub weather_lon: Option<f64>,
    pub weather_places: Vec<Value>,
    pub weather_units: String,
    pub show_weather: bool,
    pub weather_alerts: bool,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            autostart: false,
            hover_delay_ms: 150,
            collapse_delay_ms: 350,
            style: "notch".into(),
            hide_in_fullscreen: true,
            fullscreen_peek_edge: false,
            capture_visible: false,
            auto_hide: false,
            show_on_desktop: true,
            auto_hide_music: false,
            hide_only_under: false,
            through: false,
            opacity_through: 45,
            offset_x: 0,
            under_taskbar: false,
            monitor: None,
            liquid_spectrum: true,
            snow: "auto".into(),
            snow_screen: false,
            snow_screens: "primary".into(),
            snow_from: "12-15".into(),
            snow_to: "01-15".into(),
            snow_amount: 50,
            snow_fall: true,
            snow_cap: true,
            garland: "off".into(),
            notch_bar: false,
            notch_look: "dark".into(),
            theme: "dark".into(),
            scale: 100.0,
            opacity_rest: 92,
            opacity_open: 96,
            island_color: String::new(),
            island_colors: None,
            shot_draw: false,
            show_clock: true,
            clock_seconds: false,
            clock_format: "24".into(),
            show_battery: true,
            media_pill: "normal".into(),
            lyrics: true,
            lyrics_in_player: true,
            lyrics_in_home: false,
            home_player: "soft".into(),
            alert_sound: "Notification.Looping.Alarm3".into(),
            downloads_in_pill: "full".into(),
            device_battery: "low".into(),
            device_battery_low: 20,
            load_in_pill: vec![],
            gpu_acceleration: true,
            paste_on_click: false,
            hotkey_toggle: "Ctrl+Alt+Space".into(),
            hotkey_area: "Alt+Shift+S".into(),
            hotkey_screen: String::new(),
            hotkey_ocr: "Alt+Shift+T".into(),
            hotkey_clipboard: "Alt+Shift+V".into(),
            hotkey_plain_paste: String::new(),
            hotkey_mic: String::new(),
            hotkey_color: "Alt+Shift+P".into(),
            hotkey_qr: "Alt+Shift+Q".into(),
            hotkey_palette: "Alt+Space".into(),
            hotkey_record: "Ctrl+Alt+R".into(),
            hotkey_chat: "Alt+Shift+C".into(),
            hotkey_dictate: "Alt+Shift+D".into(),
            hotkey_through: String::new(),
            hotkey_vpn: String::new(),
            hotkey_media_pill: String::new(),
            hotkey_theme: String::new(),
            hotkey_web_ai: String::new(),
            hotkey_fullscreen: String::new(),
            hotkey_voice_command: String::new(),
            hotkey_auto_hide: String::new(),
            free_keys_in_fullscreen: false,
            media_ignored: vec![],
            card_time: "normal".into(),
            home_hidden: vec![],
            tabs_hidden: vec![],
            liquid_with: false,
            record_format: "mp4".into(),
            recording_fps: 30,
            recording_sound: "none".into(),
            recording_system_level: 100,
            recording_mic_level: 100,
            recording_quality: "high".into(),
            clip_limit: 50,
            clip_excluded_apps: vec![],
            screenshot_dir: String::new(),
            recording_dir: String::new(),
            upload_service: "imgbb".into(),
            upload_key: String::new(),
            show_notifications: true,
            notify_muted: vec![],
            palette_files: true,
            palette_folders: vec![],
            hide_for_apps: vec![],
            keep_for_apps: vec![],
            hide_for_apps_mode: "off".into(),
            search_engine: "google".into(),
            search_url: String::new(),
            module_media: true,
            module_shelf: true,
            module_launcher: true,
            module_controls: true,
            controls_net: "auto".into(),
            vpn_custom_name: String::new(),
            vpn_custom_on: String::new(),
            vpn_custom_off: String::new(),
            vpn_custom_admin: false,
            audio_output: true,
            audio_input: true,
            show_volume: true,
            show_layout: true,
            layout_in_pill: false,
            desktop_in_pill: false,
            show_caps: true,
            show_downloads: true,
            steam_downloads: false,
            obs_status: false,
            obs_port: 4455,
            agents_status: true,
            agents_ask: true,
            show_privacy: true,
            show_vpn: true,
            vpn_lookup_ip: false,
            downloads_dir: String::new(),
            downloads_ignore: vec![],
            downloads_torrents: true,
            check_updates: true,
            mascot: false,
            character: Some("liquid".into()),
            character_music: String::new(),
            character_size: "normal".into(),
            language: "auto".into(),
            ai_base_url: String::new(),
            ai_model: String::new(),
            ai_proxy: String::new(),
            stt_base_url: String::new(),
            stt_model: String::new(),
            stt_language: "auto".into(),
            dictate_paste: true,
            module_weather: true,
            weather_city: String::new(),
            weather_lat: None,
            weather_lon: None,
            weather_places: vec![],
            weather_units: "metric".into(),
            show_weather: true,
            weather_alerts: true,
            extra: HashMap::new(),
        }
    }
}

impl Settings {
    pub fn normalize_json_map(map: &mut serde_json::Map<String, Value>) {
        if let Some(v) = map.get("liquidWith").and_then(|x| x.as_array()) {
            let b = !v.is_empty();
            map.insert("liquidWith".into(), json!(b));
        }
        if let Some(v) = map.get("deviceBattery").and_then(|x| x.as_bool()) {
            map.insert("deviceBattery".into(), json!(if v { "low" } else { "off" }));
        }
        if let Some(v) = map.get("downloadsInPill").and_then(|x| x.as_bool()) {
            map.insert("downloadsInPill".into(), json!(if v { "full" } else { "badge" }));
        }
        if map.get("mediaPill").is_some_and(Value::is_boolean) {
            map.insert("mediaPill".into(), json!("normal"));
        }
        if let Some(v) = map.get("homePlayer").and_then(|x| x.as_bool()) {
            map.insert("homePlayer".into(), json!(if v { "soft" } else { "compact" }));
        }
        if let Some(v) = map.get("characterSize").and_then(|x| x.as_f64()) {
            map.insert("characterSize".into(), json!(if v > 1.2 { "large" } else { "normal" }));
        }
        if let Some(v) = map.get("characterMusic").and_then(|x| x.as_bool()) {
            let _ = v;
            map.insert("characterMusic".into(), json!(""));
        }
        if let Some(v) = map.remove("hotDraw") {
            map.entry("shotDraw".to_string()).or_insert(v);
        }
        let legacy_liquid_style = map.get("style").and_then(|v| v.as_str()) == Some("liquid");
        if legacy_liquid_style {
            map.insert("style".into(), json!("notch"));
            if map.get("character").and_then(|v| v.as_str()) == Some("liquid") {
                map.insert("character".into(), json!("none"));
            }
        }
        let character_missing_or_empty = match map.get("character") {
            None => true,
            Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        };
        if character_missing_or_empty {
            map.insert(
                "character".into(),
                json!(if legacy_liquid_style { "none" } else { "liquid" }),
            );
        }
        if let Some(v) = map.get("cardTime").and_then(|x| x.as_bool()) {
            map.insert("cardTime".into(), json!(if v { "long" } else { "normal" }));
        }
        if let Some(v) = map.get("controlsNet").and_then(|x| x.as_bool()) {
            map.insert("controlsNet".into(), json!(if v { "auto" } else { "off" }));
        }
        if let Some(u) = map.get("snowFall").and_then(|v| v.as_f64()) {
            map.insert("snowFall".into(), json!(u > 0.0));
        }
        if let Some(u) = map.get("weatherUnits").and_then(|v| v.as_str()) {
            if u.eq_ignore_ascii_case("c") {
                map.insert("weatherUnits".into(), json!("metric"));
            } else if u.eq_ignore_ascii_case("f") {
                map.insert("weatherUnits".into(), json!("imperial"));
            }
        }
    }

    pub fn preloaded_hotkeys_if_empty(s: &mut Settings) -> bool {
        let all_empty = [
            &s.hotkey_toggle,
            &s.hotkey_area,
            &s.hotkey_screen,
            &s.hotkey_ocr,
            &s.hotkey_clipboard,
            &s.hotkey_plain_paste,
            &s.hotkey_mic,
            &s.hotkey_color,
            &s.hotkey_qr,
            &s.hotkey_palette,
            &s.hotkey_record,
            &s.hotkey_chat,
            &s.hotkey_dictate,
            &s.hotkey_through,
            &s.hotkey_vpn,
            &s.hotkey_media_pill,
            &s.hotkey_theme,
            &s.hotkey_web_ai,
            &s.hotkey_fullscreen,
            &s.hotkey_voice_command,
            &s.hotkey_auto_hide,
        ]
        .iter()
        .all(|v| v.trim().is_empty());
        if !all_empty {
            return false;
        }
        let d = Settings::default();
        s.hotkey_toggle = d.hotkey_toggle;
        s.hotkey_palette = d.hotkey_palette;
        s.hotkey_chat = d.hotkey_chat;
        s.hotkey_dictate = d.hotkey_dictate;
        s.hotkey_record = d.hotkey_record;
        s.hotkey_area = d.hotkey_area;
        s.hotkey_ocr = d.hotkey_ocr;
        s.hotkey_clipboard = d.hotkey_clipboard;
        s.hotkey_color = d.hotkey_color;
        s.hotkey_qr = d.hotkey_qr;
        true
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipItem {
    pub id: i64,
    pub kind: String,
    pub text: Option<String>,
    pub path: Option<String>,
    pub image_path: Option<String>,
    pub preview: String,
    pub thumb: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub length: usize,
    pub source: Option<String>,
    pub app: Option<String>,
    pub pinned: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfItem {
    pub id: String,
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub exists: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub icon: Option<String>,
    pub added: i64,
    pub from_phone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherItem {
    pub id: String,
    pub kind: String,
    pub path: String,
    pub name: String,
    pub icon: Option<String>,
    pub group_id: Option<String>,
}

pub type IslandRect = (f64, f64, f64, f64, bool, bool, bool);

// Keep a known folded hit target even if the WebView pauses before sending
// the collapse caused by opening Settings.
pub struct IslandBounds {
    pub current: IslandRect,
    pub folded: IslandRect,
}

pub struct AppState {
    pub data_dir: PathBuf,
    pub captures_dir: PathBuf,
    pub recordings_dir: PathBuf,
    pub attachments_dir: PathBuf,
    pub phone_dir: PathBuf,
    pub shelf_writes: Mutex<()>,
    pub settings: Mutex<Settings>,
    settings_writable: bool,
    pub db: Mutex<Connection>,
    pub island_hidden: AtomicBool,
    pub overlay_token: Mutex<Option<String>>,
    pub overlay_frame: Mutex<Option<(i32, i32, image::RgbaImage)>>,
    pub editor_image_path: Mutex<Option<String>>,
    pub ai_cancels: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    pub dictate_active: AtomicBool,
    pub dictate_cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub recording_active: AtomicBool,
    pub recording_control: Mutex<Option<crate::recorder::RecordingControl>>,
    pub phone_running: AtomicBool,
    pub phone_stop_flag: Mutex<Option<Arc<AtomicBool>>>,
    pub phone_port: Mutex<Option<u16>>,
    pub phone_token: Mutex<String>,
    pub phone_files: Mutex<Vec<Value>>,
    pub phone_devices: Mutex<crate::phone::Devices>,
    pub phone_problem: Mutex<Option<String>>,
    pub weather_cache: Mutex<Option<Value>>,
    pub media_state: Mutex<(Option<Value>, Option<String>)>,
    pub last_rect: Mutex<IslandBounds>,
    pub ignore_cursor: AtomicBool,
    pub is_hovered: AtomicBool,
    pub focus_held: AtomicBool,
    pub scale_pct_x10: AtomicU32,
    pub fullscreen_peek_edge: AtomicBool,
    pub fullscreen_active: AtomicBool,
    pub island_hwnd_raw: AtomicIsize,
    pub next_id: AtomicU64,
    pub clip_suppress_seq: AtomicU64,
}

impl AppState {
    pub fn is_installed_app_dir(dir: &std::path::Path) -> bool {
        let s = dir.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
        s.contains("\\program files\\")
            || s.contains("\\program files (x86)\\")
            || s.contains("\\appdata\\local\\programs\\")
            || s.ends_with("\\appdata\\local\\island")
            || s.contains("\\appdata\\local\\island\\")
    }

    pub fn resolve_data_dir() -> PathBuf {
        if let Some(override_dir) = std::env::var_os("ISLAND_DATA_DIR") {
            let p = PathBuf::from(override_dir);
            if !p.as_os_str().is_empty() && fs::create_dir_all(&p).is_ok() {
                return p;
            }
        }
        if let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        {
            let portable_marker =
                exe_dir.join("portable.txt").is_file() || exe_dir.join(".portable").is_file();
            let existing_portable =
                exe_dir.join("runtime-data").is_dir() && !Self::is_installed_app_dir(&exe_dir);
            if portable_marker || existing_portable {
                let candidate = exe_dir.join("runtime-data");
                if fs::create_dir_all(&candidate).is_ok() {
                    let probe = candidate.join(".write_probe");
                    if fs::write(&probe, b"ok").is_ok() {
                        let _ = fs::remove_file(&probe);
                        return candidate;
                    }
                }
            }
        }
        let roaming_base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
            })
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        let public_dir = roaming_base.join("Island");
        let _ = fs::create_dir_all(&public_dir);
        public_dir
    }

    pub fn resolve_webview_dir() -> PathBuf {
        if std::env::var_os("ISLAND_DATA_DIR")
            .filter(|v| !v.is_empty())
            .is_some()
        {
            return Self::resolve_data_dir().join("ebwebview");
        }
        if let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        {
            let portable_marker =
                exe_dir.join("portable.txt").is_file() || exe_dir.join(".portable").is_file();
            let existing_portable =
                exe_dir.join("runtime-data").is_dir() && !Self::is_installed_app_dir(&exe_dir);
            if portable_marker || existing_portable {
                return Self::resolve_data_dir().join("ebwebview");
            }
        }
        let local_base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Local"))
            })
            .unwrap_or_else(Self::resolve_data_dir);
        let dir = local_base.join("Island").join("WebView2");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub fn new() -> Self {
        let data_dir = Self::resolve_data_dir();
        let captures_dir = data_dir.join("captures");
        let recordings_dir = data_dir.join("recordings");
        let attachments_dir = data_dir.join("attachments");
        let phone_dir = data_dir.join("phone");

        for dir in [&data_dir, &captures_dir, &recordings_dir, &attachments_dir, &phone_dir] {
            let _ = fs::create_dir_all(dir);
        }

        let settings_path = data_dir.join("settings.json");
        let had_settings_file = settings_path.is_file();
        let mut recovered = false;
        let mut settings = Self::read_settings(&settings_path).or_else(|| {
            let backup = Self::read_settings(&data_dir.join(".island-backup-settings.json"))?;
            recovered = true;
            Some(backup)
        }).unwrap_or_default();
        if recovered {
            use std::io::Write;
            if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(data_dir.join("island.log")) {
                let _ = writeln!(log, "[{}] Settings recovered from local backup", Self::now_ms());
            }
        }

        let db_path = data_dir.join("island.db");
        let mut conn = Connection::open(db_path).expect("failed to open island.db");
        let _ = conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clipboard (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                text TEXT,
                image_path TEXT,
                preview TEXT NOT NULL,
                thumb TEXT,
                width INTEGER,
                height INTEGER,
                app TEXT,
                pinned INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS clipboard_recency
                ON clipboard(pinned DESC, created_at DESC, id DESC);
            CREATE TABLE IF NOT EXISTS kv (
                k TEXT PRIMARY KEY,
                v TEXT NOT NULL
            );",
        );
        let migration = crate::secrets::migrate(&mut conn)
            .and_then(|_| crate::secrets::migrate_upload(&conn, &data_dir));
        // A failed migration must leave the last recoverable copy intact.
        let settings_writable = migration.is_ok() || settings.upload_key.is_empty();
        settings.upload_key = match migration {
            Ok(true) => crate::secrets::MASK.to_owned(),
            Ok(false) => String::new(),
            Err(_) => {
                // Fail closed for credentials while leaving the desktop utility usable.
                use std::io::Write;
                if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(data_dir.join("island.log")) {
                    let _ = writeln!(f, "Credential migration failed. Check Windows profile and data directory permissions.");
                }
                String::new()
            }
        };
        let _ = conn.execute("ALTER TABLE clipboard ADD COLUMN thumb TEXT", []);
        let _ = conn.execute("ALTER TABLE clipboard ADD COLUMN width INTEGER", []);
        let _ = conn.execute("ALTER TABLE clipboard ADD COLUMN height INTEGER", []);

        if settings_writable {
            if recovered {
                // Do not copy the unreadable primary over the good backup.
                if let Ok(body) = serde_json::to_vec_pretty(&settings) {
                    let _ = Self::replace_settings_file(&settings_path, &body);
                }
            }
            Self::migrate_settings(&conn, &mut settings, &settings_path, had_settings_file || recovered);
        }

        let scale_pct_x10 = ((settings.scale * 10.0).round() as u32).clamp(800, 2000);
        let fullscreen_peek_edge = settings.fullscreen_peek_edge;

        Self {
            data_dir,
            captures_dir,
            recordings_dir,
            attachments_dir,
            phone_dir,
            shelf_writes: Mutex::new(()),
            settings: Mutex::new(settings),
            settings_writable,
            db: Mutex::new(conn),
            island_hidden: AtomicBool::new(false),
            overlay_token: Mutex::new(None),
            overlay_frame: Mutex::new(None),
            editor_image_path: Mutex::new(None),
            ai_cancels: Mutex::new(HashMap::new()),
            dictate_active: AtomicBool::new(false),
            dictate_cancel: Mutex::new(None),
            recording_active: AtomicBool::new(false),
            recording_control: Mutex::new(None),
            phone_running: AtomicBool::new(false),
            phone_stop_flag: Mutex::new(None),
            phone_port: Mutex::new(None),
            phone_token: Mutex::new(Self::gen_token()),
            phone_files: Mutex::new(vec![]),
            phone_devices: Mutex::new(crate::phone::Devices::default()),
            phone_problem: Mutex::new(None),
            weather_cache: Mutex::new(None),
            media_state: Mutex::new((None, None)),
            last_rect: Mutex::new({
                let folded = (305.0, 6.0, 150.0, 30.0, false, false, false);
                IslandBounds { current: folded, folded }
            }),
            ignore_cursor: AtomicBool::new(true),
            is_hovered: AtomicBool::new(false),
            focus_held: AtomicBool::new(false),
            scale_pct_x10: AtomicU32::new(scale_pct_x10),
            fullscreen_peek_edge: AtomicBool::new(fullscreen_peek_edge),
            fullscreen_active: AtomicBool::new(false),
            island_hwnd_raw: AtomicIsize::new(0),
            next_id: AtomicU64::new(1),
            clip_suppress_seq: AtomicU64::new(0),
        }
    }

    pub fn sync_hot_settings(&self, s: &Settings) {
        use std::sync::atomic::Ordering;
        self.scale_pct_x10
            .store(((s.scale * 10.0).round() as u32).clamp(800, 2000), Ordering::SeqCst);
        self.fullscreen_peek_edge
            .store(s.fullscreen_peek_edge, Ordering::SeqCst);
    }

    pub fn log(&self, msg: &str) {
        use std::io::Write;
        let p = self.data_dir.join("island.log");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "[{}] {}", Self::now_ms(), msg);
        }
    }

    pub fn gen_token() -> String {
        use ring::rand::{SecureRandom, SystemRandom};
        use base64::Engine;
        let mut bytes = [0u8; 32];
        SystemRandom::new().fill(&mut bytes).expect("Windows secure random generator failed");
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    pub fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn read_settings(path: &Path) -> Option<Settings> {
        let mut value: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        Settings::normalize_json_map(value.as_object_mut()?);
        serde_json::from_value(value).ok()
    }

    // Write alongside the destination so replacement stays on one volume.
    // A crash before the rename leaves the previous file readable.
    fn replace_settings_file(path: &Path, body: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let temp = path.with_file_name(format!(".settings-{}.tmp", Self::gen_token()));
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        let result = file.write_all(body).and_then(|_| file.sync_all());
        drop(file);
        let result = result.and_then(|_| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn migrate_settings(conn: &Connection, settings: &mut Settings, settings_path: &Path, had_settings_file: bool) {
        let preloaded: Option<String> = conn
            .query_row("SELECT v FROM kv WHERE k = 'preloaded_hotkeys_v1'", [], |r| r.get(0))
            .ok();
        if preloaded.is_none() {
            if Settings::preloaded_hotkeys_if_empty(settings) {
                if let Ok(body) = serde_json::to_string_pretty(settings) {
                    let _ = Self::replace_settings_file(settings_path, body.as_bytes());
                }
            }
            let _ = conn.execute(
                "INSERT INTO kv (k, v) VALUES ('preloaded_hotkeys_v1', '1') ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [],
            );
        }

        let upgraded_rec: Option<String> = conn
            .query_row("SELECT v FROM kv WHERE k = 'preloaded_hotkeys_v2'", [], |r| r.get(0))
            .ok();
        if upgraded_rec.is_none() {
            if settings.hotkey_record == "Alt+Shift+R" {
                settings.hotkey_record = "Ctrl+Alt+R".into();
                if let Ok(json_str) = serde_json::to_string_pretty(settings) {
                    let _ = Self::replace_settings_file(settings_path, json_str.as_bytes());
                }
            }
            let _ = conn.execute(
                "INSERT INTO kv (k, v) VALUES ('preloaded_hotkeys_v2', '1') ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [],
            );
        }

        let upgraded_vpn: Option<String> = conn
            .query_row("SELECT v FROM kv WHERE k = 'enable_vpn_v1'", [], |r| r.get(0))
            .ok();
        if upgraded_vpn.is_none() {
            if !settings.show_vpn {
                settings.show_vpn = true;
                if let Ok(json_str) = serde_json::to_string_pretty(settings) {
                    let _ = Self::replace_settings_file(settings_path, json_str.as_bytes());
                }
            }
            let _ = conn.execute(
                "INSERT INTO kv (k, v) VALUES ('enable_vpn_v1', '1') ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [],
            );
        }

        let cleaned_creds: Option<String> = conn
            .query_row("SELECT v FROM kv WHERE k = 'clean_ai_stt_defaults_v2'", [], |r| r.get(0))
            .ok();
        if cleaned_creds.is_none() {
            let has_ai_key: bool = conn
                .query_row("SELECT v FROM kv WHERE k = 'ai_api_key'", [], |r| r.get::<_, String>(0))
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let has_stt_key: bool = conn
                .query_row("SELECT v FROM kv WHERE k = 'stt_api_key'", [], |r| r.get::<_, String>(0))
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let mut changed = false;
            if !has_ai_key
                && settings.ai_base_url == "https://apinet.cloud/v1"
                && settings.ai_model == "gemini-3.8-flash"
            {
                settings.ai_base_url.clear();
                settings.ai_model.clear();
                changed = true;
            }
            if !has_stt_key
                && settings.stt_base_url == "https://api.groq.com/openai/v1"
                && settings.stt_model == "whisper-large-v3-turbo"
            {
                settings.stt_base_url.clear();
                settings.stt_model.clear();
                changed = true;
            }
            if changed {
                if let Ok(json_str) = serde_json::to_string_pretty(settings) {
                    let _ = Self::replace_settings_file(settings_path, json_str.as_bytes());
                }
            }
            let _ = conn.execute(
                "INSERT INTO kv (k, v) VALUES ('clean_ai_stt_defaults_v2', '1') ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [],
            );
        }

        if !had_settings_file {
            if Self::has_autostart_registry() && std::env::current_exe().ok().and_then(|p| p.parent().map(Self::is_installed_app_dir)).unwrap_or(false) {
                settings.autostart = true;
            }
            if let Ok(json_str) = serde_json::to_string_pretty(settings) {
                let _ = Self::replace_settings_file(settings_path, json_str.as_bytes());
            }
        } else if settings.autostart {
            Self::set_autostart_registry(true);
        }
    }

    pub fn save_settings(&self, s: &Settings) -> Result<(), String> {
        if !self.settings_writable {
            return Err("Settings are read-only until Windows credential migration succeeds. Check profile and folder permissions and restart Notch Island.".into());
        }
        let p = self.data_dir.join("settings.json");
        let bak = self.data_dir.join(".island-backup-settings.json");
        let body = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
        if let Ok(previous) = fs::read(&p) {
            if previous == body {
                return Ok(());
            }
            if serde_json::from_slice::<Settings>(&previous).is_ok() {
                Self::replace_settings_file(&bak, &previous).map_err(|e| e.to_string())?;
            }
        }
        Self::replace_settings_file(&p, &body).map_err(|e| e.to_string())
    }

    pub fn kv_get(&self, key: &str) -> Option<String> {
        let db = self.db.lock();
        let value: String = db.query_row("SELECT v FROM kv WHERE k = ?1", params![key], |r| r.get(0)).ok()?;
        if crate::secrets::is_secret(key) {
            match crate::secrets::unprotect(&value) {
                Ok(value) => Some(value),
                Err(_) => { self.log("Stored credential could not be decrypted for this Windows user; re-enter it in Settings."); None }
            }
        } else { Some(value) }
    }

    pub fn kv_set(&self, key: &str, val: &str) -> Result<(), String> {
        let protected;
        let val = if crate::secrets::is_secret(key) {
            protected = crate::secrets::protect(val)?;
            protected.as_str()
        } else { val };
        let db = self.db.lock();
        db.execute(
            "INSERT INTO kv (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            params![key, val],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    pub fn effective_screenshot_dir(&self) -> PathBuf {
        let s = self.settings.lock();
        if !s.screenshot_dir.trim().is_empty() {
            let p = PathBuf::from(s.screenshot_dir.trim());
            let _ = fs::create_dir_all(&p);
            return p;
        }
        self.captures_dir.clone()
    }

    pub fn effective_recording_dir(&self) -> PathBuf {
        let s = self.settings.lock();
        if !s.recording_dir.trim().is_empty() {
            let p = PathBuf::from(s.recording_dir.trim());
            let _ = fs::create_dir_all(&p);
            return p;
        }
        self.recordings_dir.clone()
    }

    pub fn add_clip_text(&self, text: &str, app: Option<&str>) -> Option<ClipItem> {
        if text.is_empty() {
            return None;
        }
        let limit = {
            let settings = self.settings.lock();
            if app.is_some_and(|exe| crate::win::exe_matches_list(&settings.clip_excluded_apps, exe)) {
                return None;
            }
            settings.clip_limit.max(10)
        };
        let db = self.db.lock();
        // Reuse the original row and pin when text reappears, even after an
        // image or other clips. Preserve exact whitespace and letter case.
        let existing = db.query_row(
            "SELECT id, pinned, id = (SELECT id FROM clipboard ORDER BY created_at DESC, id DESC LIMIT 1)
             FROM clipboard WHERE kind = 'text' AND text = ?1
             ORDER BY pinned DESC, created_at DESC, id DESC LIMIT 1",
            [text],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?, row.get::<_, bool>(2)?)),
        ).optional().ok()?;
        if matches!(existing, Some((_, _, true))) {
            return None;
        }
        let preview: String = text.chars().take(160).collect();
        let len_chars = text.chars().count();
        let now = Self::now_ms();
        let (id, pinned) = if let Some((id, pinned, _)) = existing {
            db.execute("UPDATE clipboard SET created_at = ?1, app = ?2 WHERE id = ?3",
                params![now, app, id]).ok()?;
            (id, pinned)
        } else {
            db.execute(
                "INSERT INTO clipboard (kind, text, preview, app, pinned, created_at)
                 VALUES ('text', ?1, ?2, ?3, 0, ?4)",
                params![text, preview, app, now],
            ).ok()?;
            let id = db.last_insert_rowid();
            Self::trim_clip_history(&db, limit);
            (id, false)
        };
        let src = app.map(|s| s.to_string());
        Some(ClipItem {
            id,
            kind: "text".into(),
            text: Some(text.to_string()),
            path: None,
            image_path: None,
            preview,
            thumb: None,
            width: None,
            height: None,
            length: len_chars,
            source: src.clone(),
            app: src,
            pinned,
            created_at: now,
        })
    }

    fn trim_clip_history(db: &Connection, limit: usize) {
        let _ = db.execute(
            "DELETE FROM clipboard WHERE pinned = 0 AND id NOT IN
             (SELECT id FROM clipboard WHERE pinned = 0 ORDER BY created_at DESC, id DESC LIMIT ?1)",
            params![limit as i64],
        );
    }

    pub fn add_clip_image(
        &self,
        path: &str,
        width: u32,
        height: u32,
        thumb: Option<&str>,
        app: Option<&str>,
    ) -> Option<ClipItem> {
        if path.trim().is_empty() {
            return None;
        }
        let limit = {
            let settings = self.settings.lock();
            if app.is_some_and(|exe| crate::win::exe_matches_list(&settings.clip_excluded_apps, exe)) {
                return None;
            }
            settings.clip_limit.max(10)
        };
        let db = self.db.lock();
        let latest: Option<String> = db
            .query_row(
                "SELECT image_path FROM clipboard WHERE kind = 'image' ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        if latest.as_deref() == Some(path) {
            return None;
        }
        let preview = format!("Image {}x{}", width, height);
        let now = Self::now_ms();
        db.execute(
            "INSERT INTO clipboard (kind, text, image_path, preview, thumb, width, height, app, pinned, created_at) VALUES ('image', NULL, ?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
            params![path, preview, thumb, width as i64, height as i64, app, now],
        ).ok()?;
        let id = db.last_insert_rowid();
        Self::trim_clip_history(&db, limit);
        let src = app.map(|s| s.to_string());
        Some(ClipItem {
            id,
            kind: "image".into(),
            text: None,
            path: Some(path.to_string()),
            image_path: Some(path.to_string()),
            preview,
            thumb: thumb.map(|s| s.to_string()),
            width: Some(width),
            height: Some(height),
            length: 0,
            source: src.clone(),
            app: src,
            pinned: false,
            created_at: now,
        })
    }

    pub fn list_clips(&self, query: Option<&str>, limit: usize) -> Vec<ClipItem> {
        let db = self.db.lock();
        let q = query.unwrap_or("").trim().to_lowercase();
        let mut stmt = match db.prepare(
            "SELECT id, kind, text, image_path, preview, thumb, width, height, app, pinned, created_at FROM clipboard ORDER BY pinned DESC, created_at DESC, id DESC",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt
            .query_map([], |r| {
                let text: Option<String> = r.get(2)?;
                let img_path: Option<String> = r.get(3)?;
                let app_name: Option<String> = r.get(8)?;
                let length = text.as_deref().map(|s| s.chars().count()).unwrap_or(0);
                Ok(ClipItem {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    text,
                    path: img_path.clone(),
                    image_path: img_path,
                    preview: r.get(4)?,
                    thumb: r.get(5)?,
                    width: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u32),
                    height: r.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u32),
                    length,
                    source: app_name.clone(),
                    app: app_name,
                    pinned: r.get::<_, i64>(9)? != 0,
                    created_at: r.get(10)?,
                })
            })
            .ok();
        let mut out = vec![];
        if let Some(iter) = rows {
            for item in iter.flatten() {
                // Apply the result limit after matching the full history.
                if q.is_empty()
                    || item.app.as_deref().is_some_and(|source| source.to_lowercase().contains(&q))
                    || item.text.as_deref().unwrap_or(&item.preview).to_lowercase().contains(&q)
                {
                    out.push(item);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        out
    }

    pub fn shelf_items(&self) -> Vec<ShelfItem> {
        let mut items: Vec<ShelfItem> = self
            .kv_get("shelf")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        for it in &mut items {
            let p = Path::new(&it.path);
            it.exists = p.exists();
            it.is_dir = p.is_dir();
        }
        items
    }

    pub fn save_shelf(&self, items: &[ShelfItem]) -> Result<(), String> {
        let raw = serde_json::to_string(items).map_err(|e| e.to_string())?;
        self.kv_set("shelf", &raw)
    }

    pub fn launcher_items(&self) -> Vec<LauncherItem> {
        self.kv_get("launcher")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_launcher(&self, items: &[LauncherItem]) -> Result<(), String> {
        let raw = serde_json::to_string(items).map_err(|e| e.to_string())?;
        self.kv_set("launcher", &raw)
    }

    pub fn has_autostart_registry() -> bool {
        use winreg::enums::*;
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let run_val = hkcu
            .open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Run", KEY_READ)
            .ok()
            .and_then(|key| key.get_value::<String, _>("Island").ok())
            .map(|v| v.trim().trim_matches('"').to_string())
            .filter(|v| !v.is_empty());
        let Some(exe_str) = run_val else {
            return false;
        };
        if !Path::new(&exe_str).is_file() {
            return false;
        }
        if let Ok(app_key) = hkcu.open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            KEY_READ,
        ) {
            if let Ok(raw) = app_key.get_raw_value("Island") {
                if let Some(&b0) = raw.bytes.first() {
                    if b0 & 1 != 0 {
                        return false;
                    }
                }
            }
        }
        true
    }

    pub fn set_autostart_registry(enabled: bool) {
        use winreg::enums::*;
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok((key, _)) = hkcu.create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run") {
            if enabled {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = key.set_value("Island", &format!("\"{}\"", exe.display()));
                }
            } else {
                let _ = key.delete_value("Island");
            }
        }
        if let Ok((app_key, _)) = hkcu.create_subkey(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
        ) {
            if enabled {
                let enabled_bytes: [u8; 12] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
                let raw = winreg::RegValue {
                    bytes: enabled_bytes.to_vec().into(),
                    vtype: RegType::REG_BINARY,
                };
                let _ = app_key.set_raw_value("Island", &raw);
            } else {
                let _ = app_key.delete_value("Island");
            }
        }
    }

    pub fn is_elevated() -> bool {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elev = TOKEN_ELEVATION::default();
            let mut len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elev as *mut _ as *mut _),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(token);
            ok && elev.TokenIsElevated != 0
        }
    }

    pub fn bootstrap_payload(&self) -> Value {
        let settings = self.settings.lock().clone();
        let shelf = self.shelf_items();
        let launcher = self.launcher_items();
        let (media, cover) = self.media_state.lock().clone();
        let license = crate::license::read_license_status();
        let audio = crate::audio::current_audio_summary();
        let privacy = crate::privacy::current_privacy_state();
        let vpn = crate::vpn::current_vpn_chip(false);
        let battery = crate::controls::read_battery_status();
        let (caps_lock, layout) = crate::win::read_input_indicators();

        json!({
            "settings": settings,
            "shelf": shelf,
            "launcher": launcher,
            "media": media,
            "cover": cover,
            "audio": audio,
            "privacy": privacy,
            "vpn": vpn,
            "update": Value::Null,
            "recording": self.recording_control.lock().as_ref().and_then(|control| control.snapshot.clone()),
            "panelParked": crate::settings_window::blocks_panel(),
            "fullscreen": self.fullscreen_active.load(std::sync::atomic::Ordering::SeqCst),
            "version": env!("CARGO_PKG_VERSION"),
            "capsLock": caps_lock,
            "layout": layout,
            "license": license,
            "battery": battery,
            "elevated": Self::is_elevated(),
            "trialOver": false,
            "news": {
                "told": true,
                "from": env!("CARGO_PKG_VERSION"),
                "version": env!("CARGO_PKG_VERSION")
            }
        })
    }
}
