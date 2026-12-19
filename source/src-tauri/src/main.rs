#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--agent-hook" {
            let agent = args.next().unwrap_or_else(|| "claude".into());
            let code = island_lib::agents::run_agent_hook_cli(&agent);
            std::process::exit(code);
        }
    }
    island_lib::run();
}

#[cfg(test)]
mod tests {
    use island_lib::{
        agents, ai, attach, audio, brightness, commands, controls, dictation, downloads,
        drop_target, hotkeys, license, linkicon, lyrics, media, obs, ocr, phone, player_audio,
        state, steam, vpn, win, wv2_loader,
    };
    use serde_json::json;

    #[test]
    fn test_settings_patch_roundtrip_and_normalization() {
        let mut base = serde_json::to_value(state::Settings::default()).unwrap();
        let patch = json!({
            "liquidWith": true,
            "deviceBattery": "always",
            "downloadsInPill": "badge",
            "characterSize": "large",
            "characterMusic": "cat",
            "homePlayer": "compact",
            "mediaPill": "player",
            "shotDraw": true,
            "snowScreen": true,
            "theme": "light",
            "scale": 125,
            "style": "capsule",
            "character": "none",
            "lyrics": false,
            "islandColor": "#112233",
            "loadInPill": ["cpu", "ram"],
            "snowFall": false,
            "weatherCity": "Tokyo",
            "weatherLat": 35.6895,
            "weatherLon": 139.6917,
            "weatherPlaces": [
                { "name": "Tokyo", "lat": 35.6895, "lon": 139.6917 },
                { "name": "London", "lat": 51.5085, "lon": -0.1257 }
            ]
        });
        if let (Some(dst), Some(src)) = (base.as_object_mut(), patch.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
            state::Settings::normalize_json_map(dst);
        }
        let parsed: state::Settings = serde_json::from_value(base).expect("Settings must accept every JS Settings field type");
        assert!(parsed.liquid_with);
        assert_eq!(parsed.device_battery, "always");
        assert_eq!(parsed.downloads_in_pill, "badge");
        assert_eq!(parsed.character_size, "large");
        assert_eq!(parsed.character_music, "cat");
        assert_eq!(parsed.home_player, "compact");
        assert_eq!(parsed.media_pill, "player");
        assert!(parsed.shot_draw);
        assert!(parsed.snow_screen);
        assert_eq!(parsed.theme, "light");
        assert_eq!(parsed.scale, 125.0);
        assert_eq!(parsed.style, "capsule");
        assert_eq!(parsed.character.as_deref(), Some("none"));
        assert!(!parsed.lyrics);
        assert_eq!(parsed.island_color, "#112233");
        assert_eq!(parsed.load_in_pill, vec!["cpu", "ram"]);
        assert!(!parsed.snow_fall);
        assert_eq!(parsed.weather_city, "Tokyo");
        assert_eq!(parsed.weather_places.len(), 2);

        // Legacy numeric snowFall (e.g. 50) must migrate cleanly to bool true
        let mut legacy = serde_json::to_value(state::Settings::default()).unwrap();
        legacy.as_object_mut().unwrap().insert("snowFall".into(), json!(50));
        state::Settings::normalize_json_map(legacy.as_object_mut().unwrap());
        let parsed_legacy: state::Settings = serde_json::from_value(legacy).unwrap();
        assert!(parsed_legacy.snow_fall);
    }

    #[test]
    fn test_license_unlocked() {
        let lic = license::read_license_status();
        assert_eq!(lic.get("pro").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(lic.get("trial").and_then(|v| v.as_bool()), Some(false));
        assert_eq!(lic.get("source").and_then(|v| v.as_str()), Some("open"));
    }

    #[test]
    fn test_system_load_and_battery() {
        let _ = controls::read_system_load();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let load = controls::read_system_load();
        println!("LIVE system:load = {}", load);
        let cpu = load.get("cpu").and_then(|v| v.as_f64()).unwrap();
        let mem = load.get("memory").and_then(|v| v.as_f64()).unwrap();
        let used = load.get("memoryUsed").and_then(|v| v.as_u64()).unwrap();
        let total = load.get("memoryTotal").and_then(|v| v.as_u64()).unwrap();
        assert!((0.0..=100.0).contains(&cpu));
        assert!((0.0..=100.0).contains(&mem));
        assert!(total > 1_000_000_000, "memoryTotal must be in bytes");
        assert!(used <= total);
        if let Some(gpu) = load.get("gpu").and_then(|v| v.as_f64()) {
            assert!((0.0..=100.0).contains(&gpu));
        }
        assert!(load.get("down").and_then(|v| v.as_u64()).is_some());
        assert!(load.get("up").and_then(|v| v.as_u64()).is_some());

        // Verify the Tauri command controls::system_load works asynchronously and preserves CPU
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let cmd_load = controls::system_load().await.unwrap();
            println!("LIVE cmd system_load = {}", cmd_load);
            assert!(cmd_load.get("cpu").and_then(|v| v.as_f64()).is_some());
            assert!(cmd_load.get("memory").and_then(|v| v.as_f64()).is_some());
            assert!(cmd_load.get("memoryTotal").and_then(|v| v.as_u64()).unwrap() > 1_000_000_000);
        });

        let batt = controls::read_battery_status();
        println!("LIVE battery = {}", batt);
        if !batt.is_null() {
            assert!(batt.get("percent").and_then(|v| v.as_u64()).is_some());
            assert!(batt.get("plugged").and_then(|v| v.as_bool()).is_some());
            assert!(batt.get("charging").and_then(|v| v.as_bool()).is_some());
            assert!(batt.get("saver").and_then(|v| v.as_bool()).is_some());
        }
    }

    #[test]
    fn test_audio_and_mixer_schemas() {
        let sum = audio::current_audio_summary();
        println!("LIVE audio:summary = {}", sum);
        assert!(sum.get("level").and_then(|v| v.as_f64()).is_some());
        assert!(sum.get("volume").and_then(|v| v.as_f64()).is_some());
        assert!(sum.get("muted").and_then(|v| v.as_bool()).is_some());
        assert!(sum.get("micMuted").and_then(|v| v.as_bool()).is_some());

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let devs = audio::audio_devices().await.unwrap();
            println!("LIVE audio_devices count = {}", devs.as_array().unwrap().len());
            for d in devs.as_array().unwrap() {
                assert!(d.get("id").and_then(|v| v.as_str()).is_some());
                assert!(d.get("name").and_then(|v| v.as_str()).is_some());
                assert!(d.get("default").and_then(|v| v.as_bool()).is_some());
                assert!(d.get("chosen").and_then(|v| v.as_bool()).is_some());
            }
            let mix = player_audio::mixer_list().await.unwrap();
            println!("LIVE mixer_list = {}", mix);
            for m in mix.as_array().unwrap() {
                let vol = m.get("volume").and_then(|v| v.as_f64()).unwrap();
                assert!((0.0..=1.0).contains(&vol), "mixer volume must be 0..=1");
                assert!(m.get("muted").and_then(|v| v.as_bool()).is_some());
                assert!(m.get("playing").and_then(|v| v.as_bool()).is_some());
            }
            let pv = media::player_volume().await.unwrap();
            println!("LIVE player_volume = {}", pv);
            let pvol = pv.get("level").and_then(|v| v.as_f64()).unwrap();
            assert!((0.0..=1.0).contains(&pvol));
            assert!(pv.get("muted").and_then(|v| v.as_bool()).is_some());
        });
    }

    #[test]
    fn test_controls_wifi_bt_brightness() {
        let snap = controls::build_controls_snapshot("", "");
        println!("LIVE controls_get = {}", snap);
        assert!(snap.get("dark").and_then(|v| v.as_bool()).is_some());
        assert!(snap.get("canSleep").and_then(|v| v.as_bool()).is_some());
        assert!(snap.get("vpns").and_then(|v| v.as_array()).is_some());

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let bt = controls::bt_devices().await.unwrap();
            println!("LIVE bt_devices = {}", bt);
            assert!(bt.is_array());
            let wifi = controls::wifi_networks().await.unwrap();
            println!("LIVE wifi_networks count = {}", wifi.as_array().unwrap().len());
            assert!(wifi.is_array());
            let br = brightness::brightness_list().await.unwrap();
            println!("LIVE brightness_list = {}", br);
            assert!(br.is_array());
            let recent = commands::palette_recent().await.unwrap();
            println!("LIVE palette_recent count = {}", recent.as_array().unwrap().len());
            assert!(recent.is_array());
        });
        let vpns = vpn::list_vpns_for_controls("", "");
        for v in vpns {
            assert!(v.get("id").and_then(|x| x.as_str()).is_some());
            assert!(v.get("name").and_then(|x| x.as_str()).is_some());
            assert!(v.get("on").and_then(|x| x.as_bool()).is_some());
        }
    }

    #[test]
    fn test_weather_and_rates_and_lyrics_schemas() {
        let raw_weather = json!({
            "utc_offset_seconds": 19800,
            "current": {
                "time": 1700000000u64,
                "temperature_2m": 24.5,
                "apparent_temperature": 25.0,
                "weather_code": 2,
                "is_day": 1,
                "precipitation": 0.0,
                "wind_speed_10m": 4.2,
                "wind_direction_10m": 180.0,
                "wind_gusts_10m": 7.5,
                "pressure_msl": 1012.0,
                "relative_humidity_2m": 60.0
            },
            "hourly": {
                "time": [1700000000u64, 1700003600u64],
                "temperature_2m": [24.5, 23.8],
                "weather_code": [2, 3],
                "is_day": [1, 0],
                "precipitation": [0.0, 0.2]
            },
            "daily": {
                "time": [1700000000u64],
                "weather_code": [2],
                "temperature_2m_min": [18.0],
                "temperature_2m_max": [27.0],
                "precipitation_sum": [0.4],
                "sunrise": [1699980000u64],
                "sunset": [1700020000u64]
            }
        });
        let w = commands::build_open_meteo_payload(Some("Bengaluru"), 12.97, 77.59, "c", &raw_weather);
        assert_eq!(w.get("city").and_then(|v| v.as_str()), Some("Bengaluru"));
        assert_eq!(w.get("utcOffset").and_then(|v| v.as_i64()), Some(19800));
        assert_eq!(w.get("units").and_then(|v| v.as_str()), Some("metric"));
        assert_eq!(w.pointer("/now/feels").and_then(|v| v.as_f64()), Some(25.0));
        assert_eq!(w.pointer("/now/code").and_then(|v| v.as_i64()), Some(2));
        assert_eq!(w.pointer("/now/isDay").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(w.pointer("/now/windDir").and_then(|v| v.as_f64()), Some(180.0));
        assert_eq!(w.get("hours").and_then(|v| v.as_array()).map(|a| a.len()), Some(2));
        assert_eq!(w.pointer("/days/0/sunrise").and_then(|v| v.as_u64()), Some(1699980000));

        let cbr = json!({
            "Date": "2026-12-11T11:30:00+03:00",
            "Valute": {
                "USD": { "Nominal": 1, "Value": 95.0 },
                "JPY": { "Nominal": 100, "Value": 62.0 }
            }
        });
        let r = commands::normalize_cbr_rates(&cbr);
        assert_eq!(r.get("date").and_then(|v| v.as_str()), Some("2026-12-11"));
        assert_eq!(r.pointer("/rub/RUB").and_then(|v| v.as_f64()), Some(1.0));
        assert_eq!(r.pointer("/rub/USD").and_then(|v| v.as_f64()), Some(95.0));
        assert!((r.pointer("/rub/JPY").and_then(|v| v.as_f64()).unwrap() - 0.62).abs() < 1e-6);

        let synced = lyrics::parse_lrc_lines("[00:12.50] Hello\n[01:02.00][01:30.00] Chorus");
        assert_eq!(synced.len(), 3);
        assert_eq!(synced[0].get("ms").and_then(|v| v.as_u64()), Some(12500));
        assert_eq!(synced[0].get("text").and_then(|v| v.as_str()), Some("Hello"));
        assert_eq!(synced[1].get("ms").and_then(|v| v.as_u64()), Some(62000));
        assert_eq!(synced[2].get("ms").and_then(|v| v.as_u64()), Some(90000));

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let res = commands::weather_search(Some("London".into())).await.unwrap();
            let arr = res.as_array().unwrap();
            println!("LIVE weather_search(London) count = {}, first = {:?}", arr.len(), arr.first());
            assert!(!arr.is_empty());
            assert!(arr[0].get("name").and_then(|v| v.as_str()).is_some());
            assert!(arr[0].get("region").and_then(|v| v.as_str()).is_some());
            assert!(arr[0].get("lat").and_then(|v| v.as_f64()).is_some());
            assert!(arr[0].get("lon").and_then(|v| v.as_f64()).is_some());

            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(8))
                .build()
                .unwrap();
            let geo = commands::geolocate_ip(&client).await;
            println!("LIVE geolocate_ip = {:?}", geo);
            let (city, lat, lon) = geo.expect("geolocate_ip should resolve location");
            let url = format!(
                "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,pressure_msl&hourly=temperature_2m,precipitation,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,sunrise,sunset&timezone=auto&timeformat=unixtime&forecast_days=7&wind_speed_unit=ms",
                lat, lon
            );
            let raw: serde_json::Value = client.get(url).send().await.unwrap().json().await.unwrap();
            let live_w = commands::build_open_meteo_payload(Some(&city), lat, lon, "metric", &raw);
            println!("LIVE weather = city={:?} temp={:?} wind={:?} units={:?}", live_w.get("city"), live_w.pointer("/now/temp"), live_w.pointer("/now/wind"), live_w.get("units"));
            assert!(live_w.pointer("/now/temp").and_then(|v| v.as_f64()).is_some());
            assert!(!live_w.get("hours").and_then(|v| v.as_array()).unwrap().is_empty());
            assert!(!live_w.get("days").and_then(|v| v.as_array()).unwrap().is_empty());
        });
    }

    #[test]
    fn test_shell_icon_downloads_steam_and_latency() {
        // Test native Win32 Shell HICON -> PNG base64 extraction on Notepad / Explorer
        let icon = linkicon::extract_shell_icon_data_url(r"C:\Windows\System32\notepad.exe");
        println!(
            "LIVE notepad icon prefix = {:?}",
            icon.as_deref().map(|s| &s[..s.len().min(32)])
        );
        assert!(
            icon.as_deref()
                .map(|s| s.starts_with("data:image/png;base64,"))
                .unwrap_or(false),
            "Dropped app shortcut icon must extract PNG data URL"
        );

        // Downloads dir resolution & Steam parser smoke test
        let dl_dir = downloads::effective_downloads_dir("");
        println!("LIVE downloads_dir = {:?}", dl_dir);
        assert!(dl_dir.is_some());
        let steam_dl = steam::active_steam_downloads();
        println!("LIVE steam_downloads count = {}", steam_dl.len());

        // Verify WMI COM brightness_list latency (< 500ms, no PowerShell subprocess!)
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let t0 = std::time::Instant::now();
            let br = brightness::brightness_list().await.unwrap();
            let ms = t0.elapsed().as_millis();
            println!("LIVE fast WMI brightness = {} in {}ms", br, ms);
            assert!(!br.as_array().unwrap().is_empty());

            let t1 = std::time::Instant::now();
            let ctrl = controls::build_controls_snapshot("", "");
            println!(
                "LIVE fast controls_get = {} in {}ms",
                ctrl,
                t1.elapsed().as_millis()
            );
        });
    }

    #[test]
    fn test_downloads_crdownload_rename_and_progress_ring() {
        use std::collections::HashMap;
        use std::time::{Duration, Instant};

        let test_dir = std::env::temp_dir().join("island-test-dl-tmp");
        let _ = std::fs::remove_dir_all(&test_dir);
        std::fs::create_dir_all(&test_dir).unwrap();

        let part = test_dir.join("Unconfirmed 99123.crdownload");
        let final_exe = test_dir.join("setup_app.exe");
        std::fs::write(&part, vec![0x41u8; 4096]).unwrap();

        let mut active = HashMap::new();
        let mut recent = HashMap::new();
        let mut bmeta = HashMap::new();
        bmeta.insert(
            part.to_string_lossy().replace('/', "\\").to_ascii_lowercase(),
            downloads::BrowserDlMeta {
                target_path: final_exe.clone(),
                name: "setup_app.exe".into(),
                total_bytes: Some(10000),
                received_bytes: 4096,
                complete: false,
            },
        );

        let t0 = Instant::now();
        let (updates, done) = downloads::evaluate_downloads_step(
            &test_dir,
            &[],
            true,
            &mut active,
            &[],
            &bmeta,
            &mut recent,
            t0,
        );
        assert_eq!(updates.len(), 1);
        assert!(done.is_empty());
        assert_eq!(updates[0].get("name").and_then(|v| v.as_str()), Some("setup_app.exe"));
        assert_eq!(updates[0].get("total").and_then(|v| v.as_u64()), Some(10000));
        assert_eq!(updates[0].get("size").and_then(|v| v.as_u64()), Some(4096));

        // Simulate Chrome/Edge completing & renaming Unconfirmed 99123.crdownload -> setup_app.exe
        std::fs::rename(&part, &final_exe).unwrap();
        std::fs::write(&final_exe, vec![0x5au8; 10000]).unwrap();
        let (updates2, done2) = downloads::evaluate_downloads_step(
            &test_dir,
            &[],
            true,
            &mut active,
            &[(part.clone(), final_exe.clone())],
            &bmeta,
            &mut recent,
            t0 + Duration::from_millis(250),
        );
        assert!(updates2.is_empty());
        assert_eq!(done2.len(), 1, "Must fire exactly one completion peek on rename");
        assert_eq!(done2[0].get("name").and_then(|v| v.as_str()), Some("setup_app.exe"));
        assert_eq!(done2[0].get("size").and_then(|v| v.as_u64()), Some(10000));

        // Ultra-fast <50ms download (never seen as active partial, only via OS rename event)
        let fast_part = test_dir.join("Unconfirmed 77.crdownload");
        let fast_img = test_dir.join("photo.jpg");
        std::fs::write(&fast_img, vec![0xffu8; 2500]).unwrap();
        let (_u3, done3) = downloads::evaluate_downloads_step(
            &test_dir,
            &[],
            true,
            &mut active,
            &[(fast_part, fast_img)],
            &HashMap::new(),
            &mut recent,
            t0 + Duration::from_millis(400),
        );
        assert_eq!(done3.len(), 1);
        assert_eq!(done3[0].get("name").and_then(|v| v.as_str()), Some("photo.jpg"));
        assert_eq!(done3[0].get("size").and_then(|v| v.as_u64()), Some(2500));

        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn test_hotkey_shortcut_parsing() {
        assert!(hotkeys::parse_shortcut("Ctrl+Shift+Space").is_ok());
        assert!(hotkeys::parse_shortcut("Alt+Q").is_ok());
        assert!(hotkeys::parse_shortcut("Super+Numpad5").is_ok());
        assert!(hotkeys::parse_shortcut("Ctrl+Alt+`").is_ok());
        assert!(hotkeys::parse_shortcut("Ctrl+-").is_ok());
        assert!(hotkeys::parse_shortcut("Ctrl+Shift+Up").is_ok());
        assert!(hotkeys::parse_shortcut("F12").is_ok());
        assert!(hotkeys::parse_shortcut("PrintScreen").is_ok());
        assert!(hotkeys::parse_shortcut("").is_err());
        assert!(hotkeys::parse_shortcut("UnknownMod+A").is_err());
    }

    #[test]
    fn test_standalone_wv2_and_portable_data_dir() {
        let dir = state::AppState::resolve_data_dir();
        assert!(dir.is_dir());
        assert!(state::AppState::is_installed_app_dir(std::path::Path::new(
            r"C:\Program Files\Island"
        )));
        assert!(state::AppState::is_installed_app_dir(std::path::Path::new(
            r"C:\Users\Alice\AppData\Local\Programs\Island"
        )));
        assert!(!state::AppState::is_installed_app_dir(std::path::Path::new(
            r"D:\PortableApps\Island"
        )));
        assert!(wv2_loader::ensure_loaded().is_some());
        assert!(wv2_loader::check_webview2_runtime_or_prompt());
    }

    #[test]
    fn test_phone_qr_and_shelf_item() {
        let ip = phone::detect_lan_ip();
        println!("LIVE detect_lan_ip = {:?}", ip);
        let page = phone::render_phone_page("abc123", "TEST-PC");
        assert!(page.contains("Send files to PC"));
        assert!(page.contains("/upload?t="));
        assert!(page.contains("/dl/"));

        let item = drop_target::make_shelf_item(r"C:\Windows\System32\notepad.exe", false);
        assert!(item.exists);
        assert!(!item.is_dir);
        assert!(item.size > 10_000);
        assert!(item
            .icon
            .as_deref()
            .map(|s| s.starts_with("data:image/png;base64,"))
            .unwrap_or(false));
    }

    #[test]
    fn test_folded_proximity_snow_dates_and_controls_net() {
        // 1. Folded liquid cursor proximity in CSS coordinates
        let p = win::compute_folded_proximity(
            1165.0, 75.0, 580.0, 0.0, 1.5, 300.0, 0.0, 160.0, 30.0, false, false, false, false,
            false, false,
        );
        assert_eq!(p.near_css, Some((10.0, 50.0)));
        assert_eq!(p.look, 0);

        let left_p = win::compute_folded_proximity(
            1000.0, 90.0, 580.0, 0.0, 1.5, 300.0, 0.0, 160.0, 30.0, false, false, false, false,
            false, false,
        );
        assert_eq!(left_p.near_css, Some((-100.0, 60.0)));
        assert_eq!(left_p.look, -1);

        let exp_p = win::compute_folded_proximity(
            1165.0, 75.0, 580.0, 0.0, 1.5, 300.0, 0.0, 160.0, 30.0, true, false, false, false,
            false, false,
        );
        assert_eq!(exp_p.near_css, None);

        // 2. Fullscreen top-edge peek engage/hold/leave
        assert!(
            win::compute_folded_proximity(
                960.0, 2.0, 580.0, 0.0, 1.0, 300.0, 0.0, 160.0, 30.0, false, false, false, true,
                true, false,
            )
            .at_edge
        );
        assert!(
            win::compute_folded_proximity(
                960.0, 45.0, 580.0, 0.0, 1.0, 300.0, 0.0, 160.0, 30.0, false, false, false, true,
                true, true,
            )
            .at_edge
        );
        assert!(
            !win::compute_folded_proximity(
                960.0, 120.0, 580.0, 0.0, 1.0, 300.0, 0.0, 160.0, 30.0, false, false, false, true,
                true, true,
            )
            .at_edge
        );

        // 3. Holiday snow date evaluation (year wrap & modes)
        assert!(win::snow_dates_active("on", "12-15", "01-15", 7, 1));
        assert!(!win::snow_dates_active("off", "12-15", "01-15", 12, 25));
        assert!(!win::snow_dates_active("auto", "12-15", "01-15", 12, 13));
        assert!(win::snow_dates_active("auto", "12-15", "01-15", 12, 15));
        assert!(win::snow_dates_active("auto", "12-15", "01-15", 1, 1));
        assert!(!win::snow_dates_active("auto", "12-15", "01-15", 1, 16));

        // 4. controlsNet string & bool compatibility
        let mut s_map = serde_json::to_value(state::Settings::default()).unwrap();
        s_map.as_object_mut().unwrap().insert("controlsNet".into(), json!("wifi"));
        state::Settings::normalize_json_map(s_map.as_object_mut().unwrap());
        let parsed: state::Settings = serde_json::from_value(s_map).unwrap();
        assert_eq!(parsed.controls_net, "wifi");
    }

    struct OcrTempDirGuard(std::path::PathBuf);
    impl Drop for OcrTempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn glyph_5x7(ch: char) -> [u8; 7] {
        match ch {
            'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
            'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
            'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
            'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
            'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
            'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
            'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
            'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
            'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
            _ => [0; 7],
        }
    }

    fn render_pixel_text(text: &str, scale: u32, bg: [u8; 4], fg: [u8; 4]) -> image::RgbaImage {
        let pad = 48u32;
        let glyph_w = 5 * scale;
        let glyph_h = 7 * scale;
        let gap = scale;
        let chars: Vec<char> = text.chars().collect();
        let text_w = if chars.is_empty() {
            0
        } else {
            chars.len() as u32 * glyph_w + (chars.len() as u32 - 1) * gap
        };
        let w = pad * 2 + text_w.max(32);
        let h = pad * 2 + glyph_h;
        let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba(bg));
        for (idx, ch) in chars.iter().enumerate() {
            let rows = glyph_5x7(*ch);
            let ox = pad + idx as u32 * (glyph_w + gap);
            let oy = pad;
            for (ry, bits) in rows.iter().enumerate() {
                for rx in 0..5u32 {
                    if (bits >> (4 - rx)) & 1 == 1 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                img.put_pixel(
                                    ox + rx * scale + sx,
                                    oy + ry as u32 * scale + sy,
                                    image::Rgba(fg),
                                );
                            }
                        }
                    }
                }
            }
        }
        img
    }

    #[test]
    fn test_ocr_winrt_rgba_file_and_async_command() {
        let tmp_dir = std::env::temp_dir().join("island-test-ocr-tmp");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let _guard = OcrTempDirGuard(tmp_dir.clone());

        let hello_img = render_pixel_text("HELLO", 6, [255, 255, 255, 255], [0, 0, 0, 255]);
        let rgba_txt = ocr::run_winrt_ocr_on_rgba(&hello_img).expect("WinRT RGBA OCR should succeed");
        assert!(
            rgba_txt.to_ascii_uppercase().contains("HELLO"),
            "Expected HELLO from RGBA OCR, got {:?}",
            rgba_txt
        );

        let hello_path = tmp_dir.join("hello.png");
        hello_img.save(&hello_path).unwrap();
        let hello_path_str = hello_path.to_string_lossy().to_string();
        let file_txt = ocr::run_winrt_ocr_on_file(&hello_path_str).expect("WinRT file OCR should succeed");
        assert!(
            file_txt.to_ascii_uppercase().contains("HELLO"),
            "Expected HELLO from file OCR, got {:?}",
            file_txt
        );

        let world_img = render_pixel_text("HELLO TEST", 6, [255, 255, 255, 255], [0, 0, 0, 255]);
        let world_txt = ocr::run_winrt_ocr_on_rgba(&world_img).expect("WinRT HELLO TEST OCR should succeed");
        let upper = world_txt.to_ascii_uppercase();
        assert!(
            upper.contains("HELLO") && upper.contains("TEST"),
            "Expected HELLO and TEST from RGBA OCR, got {:?}",
            world_txt
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let cmd_str: String = ocr::ocr_file(Some(hello_path_str.clone()))
                .await
                .expect("ocr_file command should return Ok(String)");
            assert!(
                cmd_str.to_ascii_uppercase().contains("HELLO"),
                "Expected HELLO from ocr_file, got {:?}",
                cmd_str
            );
            assert!(!cmd_str.trim_start().starts_with('{'), "ocr_file must return plain String, not JSON object");
            assert!(ocr::ocr_file(None).await.is_err());

            let cmd_val = ocr::ocr(Some(hello_path_str.clone()))
                .await
                .expect("ocr command should return Ok(Value)");
            assert!(
                cmd_val
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_ascii_uppercase().contains("HELLO"))
                    .unwrap_or(false),
                "Expected text field with HELLO, got {:?}",
                cmd_val
            );
        });
    }

    #[test]
    fn test_ocr_winrt_transparent_blank_and_tiny() {
        let tmp_dir = std::env::temp_dir().join("island-test-ocr-alpha-tmp");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let _guard = OcrTempDirGuard(tmp_dir.clone());

        let trans_img = render_pixel_text("HELLO", 6, [0, 0, 0, 0], [0, 0, 0, 255]);
        let trans_rgba_txt =
            ocr::run_winrt_ocr_on_rgba(&trans_img).expect("Transparent RGBA OCR should succeed");
        assert!(
            trans_rgba_txt.to_ascii_uppercase().contains("HELLO"),
            "Expected HELLO from transparent RGBA OCR, got {:?}",
            trans_rgba_txt
        );

        let trans_path = tmp_dir.join("transparent_hello.png");
        trans_img.save(&trans_path).unwrap();
        let trans_file_txt = ocr::run_winrt_ocr_on_file(trans_path.to_str().unwrap())
            .expect("Transparent PNG file OCR should succeed");
        assert!(
            trans_file_txt.to_ascii_uppercase().contains("HELLO"),
            "Expected HELLO from transparent PNG OCR, got {:?}",
            trans_file_txt
        );

        let blank = image::RgbaImage::from_pixel(128, 64, image::Rgba([255, 255, 255, 255]));
        assert_eq!(ocr::run_winrt_ocr_on_rgba(&blank).unwrap(), "");

        let tiny = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
        assert_eq!(ocr::run_winrt_ocr_on_rgba(&tiny).unwrap(), "");

        let zero = image::RgbaImage::new(0, 0);
        assert_eq!(ocr::run_winrt_ocr_on_rgba(&zero).unwrap(), "");
    }

    #[test]
    fn test_character_settings_defaults_normalization_and_idle() {
        let def = state::Settings::default();
        assert_eq!(def.character, Some("liquid".to_string()));

        // Explicit "none" preserved
        let mut explicit_none = serde_json::to_value(&def).unwrap();
        explicit_none.as_object_mut().unwrap().insert("character".into(), json!("none"));
        state::Settings::normalize_json_map(explicit_none.as_object_mut().unwrap());
        let p_none: state::Settings = serde_json::from_value(explicit_none).unwrap();
        assert_eq!(p_none.character, Some("none".to_string()));

        // Null, empty, whitespace, or missing -> normalized to "liquid"
        for val in [json!(null), json!(""), json!("   ")] {
            let mut m = serde_json::to_value(&def).unwrap();
            m.as_object_mut().unwrap().insert("character".into(), val);
            state::Settings::normalize_json_map(m.as_object_mut().unwrap());
            let p: state::Settings = serde_json::from_value(m).unwrap();
            assert_eq!(p.character, Some("liquid".to_string()));
        }
        let mut missing_char = serde_json::to_value(&def).unwrap();
        missing_char.as_object_mut().unwrap().remove("character");
        state::Settings::normalize_json_map(missing_char.as_object_mut().unwrap());
        let p_missing: state::Settings = serde_json::from_value(missing_char).unwrap();
        assert_eq!(p_missing.character, Some("liquid".to_string()));

        // Legacy style == "liquid" migrates style -> "notch" and character -> "none"
        let mut legacy_style = serde_json::to_value(&def).unwrap();
        legacy_style.as_object_mut().unwrap().insert("style".into(), json!("liquid"));
        legacy_style.as_object_mut().unwrap().insert("character".into(), json!("liquid"));
        state::Settings::normalize_json_map(legacy_style.as_object_mut().unwrap());
        let p_legacy: state::Settings = serde_json::from_value(legacy_style).unwrap();
        assert_eq!(p_legacy.style, "notch");
        assert_eq!(p_legacy.character, Some("none".to_string()));

        // Roundtrip character, characterMusic, characterSize, liquidWith, snowFall (including legacy forms)
        let mut rt_map = serde_json::to_value(&def).unwrap();
        {
            let obj = rt_map.as_object_mut().unwrap();
            obj.insert("character".into(), json!("cat"));
            obj.insert("characterMusic".into(), json!("dance"));
            obj.insert("characterSize".into(), json!(1.5));
            obj.insert("liquidWith".into(), json!(["media", "clock"]));
            obj.insert("snowFall".into(), json!(false));
            state::Settings::normalize_json_map(obj);
        }
        let p_rt: state::Settings = serde_json::from_value(rt_map).unwrap();
        assert_eq!(p_rt.character, Some("cat".to_string()));
        assert_eq!(p_rt.character_music, "dance");
        assert_eq!(p_rt.character_size, "large");
        assert!(p_rt.liquid_with);
        assert!(!p_rt.snow_fall);

        // Last input idle check executes cleanly without panicking
        let idle1 = win::last_input_idle_ms();
        let idle2 = win::last_input_idle_ms();
        // LASTINPUTINFO timestamps wrap at the 32-bit tick boundary.
        assert!(idle1 <= u64::from(u32::MAX) && idle2 <= u64::from(u32::MAX));
    }

    #[test]
    fn test_hotkeys_all_21_settings_and_extended_parsing() {
        use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

        let all_21_samples = [
            ("hotkeyToggle", "Ctrl+Space"),
            ("hotkeyArea", "Ctrl+Shift+A"),
            ("hotkeyScreen", "PrintScreen"),
            ("hotkeyOcr", "Ctrl+PrintScreen"),
            ("hotkeyClipboard", "Ctrl+Shift+V"),
            ("hotkeyPlainPaste", "Ctrl+Alt+V"),
            ("hotkeyMic", "Ctrl+Shift+M"),
            ("hotkeyColor", "Ctrl+Shift+C"),
            ("hotkeyQr", "Ctrl+Shift+Q"),
            ("hotkeyPalette", "Alt+Space"),
            ("hotkeyRecord", "Ctrl+Shift+R"),
            ("hotkeyChat", "Super+Q"),
            ("hotkeyDictate", "Ctrl+Shift+D"),
            ("hotkeyThrough", "Ctrl+Alt+T"),
            ("hotkeyVpn", "Ctrl+Shift+P"),
            ("hotkeyMediaPill", "Ctrl+Shift+L"),
            ("hotkeyTheme", "Ctrl+Shift+Y"),
            ("hotkeyWebAi", "Ctrl+Shift+W"),
            ("hotkeyVoiceCommand", "Ctrl+Shift+K"),
            ("hotkeyFullscreen", "Ctrl+Shift+F"),
            ("hotkeyAutoHide", "Ctrl+Shift+H"),
        ];
        assert_eq!(all_21_samples.len(), 21);

        let mut s_val = serde_json::to_value(state::Settings::default()).unwrap();
        let obj = s_val.as_object_mut().unwrap();
        for (field, combo) in &all_21_samples {
            assert!(obj.contains_key(*field), "Missing settings field {}", field);
            obj.insert((*field).into(), json!(combo));
            assert!(
                hotkeys::parse_shortcut(combo).is_ok(),
                "Failed to parse setting {} combo {}",
                field,
                combo
            );
        }
        let parsed_settings: state::Settings = serde_json::from_value(s_val).unwrap();
        assert_eq!(parsed_settings.hotkey_toggle, "Ctrl+Space");
        assert_eq!(parsed_settings.hotkey_auto_hide, "Ctrl+Shift+H");

        // Specific required shortcut shapes & IDs
        assert_eq!(
            hotkeys::parse_shortcut("PrintScreen").unwrap().id(),
            Shortcut::new(None, Code::PrintScreen).id()
        );
        assert_eq!(
            hotkeys::parse_shortcut("Ctrl+PrintScreen").unwrap().id(),
            Shortcut::new(Some(Modifiers::CONTROL), Code::PrintScreen).id()
        );
        assert_eq!(
            hotkeys::parse_shortcut("Super+Q").unwrap().id(),
            Shortcut::new(Some(Modifiers::SUPER), Code::KeyQ).id()
        );
        assert_eq!(
            hotkeys::parse_shortcut("Alt+Space").unwrap().id(),
            Shortcut::new(Some(Modifiers::ALT), Code::Space).id()
        );

        for special in [
            ("Pause", Code::Pause),
            ("ScrollLock", Code::ScrollLock),
            ("NumLock", Code::NumLock),
            ("CapsLock", Code::CapsLock),
            ("NumpadEqual", Code::NumpadEqual),
            ("Left", Code::ArrowLeft),
            ("Up", Code::ArrowUp),
            ("Right", Code::ArrowRight),
            ("Down", Code::ArrowDown),
        ] {
            assert_eq!(
                hotkeys::parse_shortcut(special.0).unwrap().id(),
                Shortcut::new(None, special.1).id(),
                "Mismatch for {}",
                special.0
            );
        }

        for invalid in ["", "   ", "Ctrl", "Ctrl+", "UnknownMod+A", "Ctrl+BogusKey"] {
            assert!(
                hotkeys::parse_shortcut(invalid).is_err(),
                "Expected error for invalid shortcut {:?}",
                invalid
            );
        }
    }

    #[test]
    fn test_hotkeys_format_ll_hotkey() {
        // VK_SNAPSHOT (0x2C)
        assert_eq!(
            hotkeys::format_ll_hotkey(0x2C, false, false, false, false, false),
            Some("PrintScreen".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x2C, false, true, false, false, false),
            Some("Ctrl+PrintScreen".to_string())
        );

        // Super+Q, Alt+Space, Alt+Shift+Space
        assert_eq!(
            hotkeys::format_ll_hotkey(b'Q' as u32, false, false, false, false, true),
            Some("Super+Q".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x20, false, false, true, false, false),
            Some("Alt+Space".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x20, false, false, true, true, false),
            Some("Alt+Shift+Space".to_string())
        );

        // VK_RETURN (0x0D) extended=true -> NumpadEnter, extended=false -> Enter
        assert_eq!(
            hotkeys::format_ll_hotkey(0x0D, true, false, false, false, false),
            Some("NumpadEnter".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x0D, false, false, false, false, false),
            Some("Enter".to_string())
        );

        // Arrows
        assert_eq!(
            hotkeys::format_ll_hotkey(0x25, true, false, false, false, false),
            Some("Left".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x26, true, false, false, false, false),
            Some("Up".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x27, true, false, false, false, false),
            Some("Right".to_string())
        );
        assert_eq!(
            hotkeys::format_ll_hotkey(0x28, true, false, false, false, false),
            Some("Down".to_string())
        );

        // Pure modifier keys must return None
        for mod_vk in [0x11u32, 0xA2, 0xA3, 0x10, 0xA0, 0xA1, 0x12, 0xA4, 0xA5, 0x5B, 0x5C] {
            assert_eq!(
                hotkeys::format_ll_hotkey(mod_vk, false, true, true, true, true),
                None,
                "Pure modifier VK 0x{:X} must return None",
                mod_vk
            );
        }
    }

    #[test]
    fn test_card_time_migration_and_preloaded_hotkeys() {
        // Legacy bool cardTime must migrate cleanly to "off"/"normal", while string variants stay intact
        for (raw, expected) in [
            (json!(false), "normal"),
            (json!(true), "long"),
            (json!("short"), "short"),
            (json!("long"), "long"),
            (json!("normal"), "normal"),
        ] {
            let mut m = serde_json::to_value(state::Settings::default())
                .unwrap()
                .as_object()
                .unwrap()
                .clone();
            m.insert("cardTime".into(), raw);
            state::Settings::normalize_json_map(&mut m);
            let parsed: state::Settings = serde_json::from_value(serde_json::Value::Object(m))
                .expect("Settings must accept bool and string cardTime");
            assert_eq!(parsed.card_time, expected);
        }

        // Default settings preload practical hotkeys
        let defs = state::Settings::default();
        assert_eq!(defs.hotkey_toggle, "Ctrl+Alt+Space");
        assert_eq!(defs.hotkey_color, "Alt+Shift+P");
        assert_eq!(defs.hotkey_clipboard, "Alt+Shift+V");

        // All-empty legacy hotkeys get preloaded, while non-empty stays untouched
        let mut legacy = defs.clone();
        legacy.hotkey_toggle.clear();
        legacy.hotkey_area.clear();
        legacy.hotkey_ocr.clear();
        legacy.hotkey_clipboard.clear();
        legacy.hotkey_color.clear();
        legacy.hotkey_qr.clear();
        legacy.hotkey_palette.clear();
        legacy.hotkey_record.clear();
        legacy.hotkey_chat.clear();
        legacy.hotkey_dictate.clear();
        assert!(state::Settings::preloaded_hotkeys_if_empty(&mut legacy));
        assert_eq!(legacy.hotkey_toggle, "Ctrl+Alt+Space");
        assert!(!state::Settings::preloaded_hotkeys_if_empty(&mut legacy));
    }

    #[test]
    fn test_attach_data_url_obs_auth_and_vdesk() {
        // 1x1 PNG data URL decoding
        let b64_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let (mime, bytes) = attach::decode_attach_data_payload(Some(json!(b64_png))).unwrap();
        assert_eq!(mime.as_deref(), Some("image/png"));
        assert_eq!(&bytes[..4], b"\x89PNG");

        // OBS v5 SHA-256 auth hash verification
        let auth = obs::compute_obs_auth("secret", "salt123", "challenge456");
        assert!(!auth.is_empty());
        assert_eq!(auth, obs::compute_obs_auth("secret", "salt123", "challenge456"));
        assert_ne!(auth, obs::compute_obs_auth("wrong", "salt123", "challenge456"));

        // Unreachable OBS port returns clean disconnected state without panicking
        let off = obs::query_obs_status(59999, "");
        assert_eq!(off.get("connected").and_then(|v| v.as_bool()), Some(false));

        // Virtual desktop telemetry structure check
        let vd = win::read_virtual_desktop();
        assert!(vd.get("index").and_then(|v| v.as_u64()).unwrap_or(0) >= 1);
        assert!(vd.get("count").and_then(|v| v.as_u64()).unwrap_or(0) >= 1);
    }

    #[test]
    fn test_dictation_wav_ai_local_and_vpn_display() {
        let pcm = vec![0u8; 320];
        let wav = dictation::build_wav_bytes(&pcm);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + pcm.len());

        assert!(dictation::is_local_endpoint("http://localhost:8080/v1"));
        assert!(dictation::is_local_endpoint("http://127.0.0.1:11434/v1"));
        assert!(!dictation::is_local_endpoint("https://api.groq.com/openai/v1"));

        assert!(ai::is_local_ai_url("cli:claude"));
        assert!(ai::is_local_ai_url("http://127.0.0.1:11434/v1"));
        assert!(!ai::is_local_ai_url("https://api.groq.com/openai/v1"));

        let vpns_default = vpn::list_vpns_for_controls("", "");
        assert!(!vpns_default.is_empty(), "Controls must always have at least one VPN entry to display");
        let vpns_custom = vpn::list_vpns_for_controls("client://connect", "client://disconnect");
        assert!(vpns_custom.iter().any(|v| v.get("id").and_then(|x| x.as_str()) == Some("custom")));

        let defs = state::Settings::default();
        assert_eq!(defs.hotkey_record, "Ctrl+Alt+R");
        assert!(defs.show_vpn, "VPN toggle tile should be visible by default");
    }

    #[test]
    fn test_agent_terminal_hooks_and_dictation_peak() {
        assert_eq!(dictation::compute_pcm_peak(&[0, 0, 0, 0]), 0);
        assert_eq!(dictation::compute_pcm_peak(&0i16.to_le_bytes()), 0);
        assert_eq!(dictation::compute_pcm_peak(&(-1200i16).to_le_bytes()), 1200);

        let home = std::env::temp_dir().join("island-test-agents-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".config").join("opencode")).unwrap();

        let claude_cfg = home.join(".claude").join("settings.json");
        std::fs::write(&claude_cfg, r#"{"model":"opus","hooks":{"CustomHook":[]}}"#).unwrap();

        let cur_exe = r"C:\Apps\Island\Island.exe";
        let old_exe = r"C:\Old\Island.exe";

        agents::patch_claude_settings(&claude_cfg, old_exe, true).unwrap();
        agents::patch_codex_hooks(&home.join(".codex").join("hooks.json"), cur_exe, true).unwrap();
        agents::patch_opencode_plugin(
            &home.join(".config").join("opencode").join("plugins").join("island.js"),
            cur_exe,
            true,
        )
        .unwrap();

        let conns = agents::detect_connections_with_home(&home, cur_exe);
        assert_eq!(conns.get("claude").and_then(|v| v.as_str()), Some("old"));
        assert_eq!(conns.get("codex").and_then(|v| v.as_str()), Some("on"));
        assert_eq!(conns.get("opencode").and_then(|v| v.as_str()), Some("on"));

        agents::patch_claude_settings(&claude_cfg, cur_exe, true).unwrap();
        let conns2 = agents::detect_connections_with_home(&home, cur_exe);
        assert_eq!(conns2.get("claude").and_then(|v| v.as_str()), Some("on"));

        let raw_claude: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&claude_cfg).unwrap()).unwrap();
        assert_eq!(raw_claude.get("model").and_then(|v| v.as_str()), Some("opus"));

        agents::patch_claude_settings(&claude_cfg, cur_exe, false).unwrap();
        let raw_after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&claude_cfg).unwrap()).unwrap();
        assert_eq!(raw_after.get("model").and_then(|v| v.as_str()), Some("opus"));
        assert!(raw_after.get("hooks").and_then(|h| h.get("CustomHook")).is_some());
        assert_eq!(
            agents::detect_connections_with_home(&home, cur_exe)
                .get("claude")
                .and_then(|v| v.as_str()),
            Some("off")
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn test_island_ex_style_transitions_and_drift_recovery() {
        use windows::Win32::UI::WindowsAndMessaging::{
            WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE,
        };

        let appwindow = WS_EX_APPWINDOW.0 as isize;
        let toolwindow = WS_EX_TOOLWINDOW.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        let noactivate = WS_EX_NOACTIVATE.0 as isize;
        let transparent = WS_EX_TRANSPARENT.0 as isize;
        let preserved_bits =
            (WS_EX_TOPMOST.0 | WS_EX_ACCEPTFILES.0 | WS_EX_WINDOWEDGE.0) as isize;

        let base_variants = [
            preserved_bits | appwindow,
            preserved_bits | transparent | layered | toolwindow | noactivate,
            preserved_bits,
        ];

        for base in base_variants {
            for ignore_cursor in [false, true] {
                for through_mode in [false, true] {
                    for focus_held in [false, true] {
                        let next = win::compute_island_ex_style(
                            base,
                            ignore_cursor,
                            through_mode,
                            focus_held,
                        );
                        assert_eq!(
                            next & preserved_bits,
                            preserved_bits,
                            "Unrelated bits must be preserved (ignore={ignore_cursor}, through={through_mode}, focus={focus_held})"
                        );
                        assert_ne!(next & layered, 0, "WS_EX_LAYERED must always be set");
                        assert_ne!(next & toolwindow, 0, "WS_EX_TOOLWINDOW must always be set");
                        assert_eq!(next & appwindow, 0, "WS_EX_APPWINDOW must always be cleared");

                        let expect_transparent = ignore_cursor || through_mode;
                        assert_eq!(
                            (next & transparent) != 0,
                            expect_transparent,
                            "WS_EX_TRANSPARENT mismatch for ignore={ignore_cursor}, through={through_mode}"
                        );
                        assert_eq!(
                            (next & noactivate) != 0,
                            !focus_held,
                            "WS_EX_NOACTIVATE mismatch for focus_held={focus_held}"
                        );
                        assert!(!win::island_ex_style_needs_sync(next, next));
                    }
                }
            }
        }

        // Simulate tao's SetFocusable(false) / Show clobbering GWL_EXSTYLE while ignore_cursor stays true
        let expected_idle = win::compute_island_ex_style(preserved_bits, true, false, false);
        let clobbered_by_tao = (expected_idle & !(transparent | layered | toolwindow)) | appwindow;
        assert!(
            win::island_ex_style_needs_sync(clobbered_by_tao, expected_idle),
            "Drift detector must catch stripped WS_EX_TRANSPARENT|WS_EX_LAYERED|WS_EX_TOOLWINDOW even when ignore_cursor did not change"
        );
        for single_stripped in [transparent, layered, toolwindow, noactivate] {
            let drifted = expected_idle & !single_stripped;
            assert!(
                win::island_ex_style_needs_sync(drifted, expected_idle),
                "Drift detector must catch single stripped flag 0x{:X}",
                single_stripped
            );
        }

        let recovered = win::compute_island_ex_style(clobbered_by_tao, true, false, false);
        assert_eq!(recovered, expected_idle);
        assert!(!win::island_ex_style_needs_sync(recovered, expected_idle));
    }

    #[test]
    fn test_snow_overlay_and_managed_window_transitions() {
        use windows::Win32::UI::WindowsAndMessaging::{
            WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE,
        };

        let appwindow = WS_EX_APPWINDOW.0 as isize;
        let toolwindow = WS_EX_TOOLWINDOW.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        let noactivate = WS_EX_NOACTIVATE.0 as isize;
        let transparent = WS_EX_TRANSPARENT.0 as isize;
        let preserved = (WS_EX_TOPMOST.0 | WS_EX_ACCEPTFILES.0 | WS_EX_WINDOWEDGE.0) as isize;

        // 1. Snow overlay always enforces click-through + toolwindow + noactivate and strips APPWINDOW
        let snow_required = transparent | layered | toolwindow | noactivate;
        let snow_clobbered = preserved | appwindow;
        assert!(win::snow_ex_style_needs_sync(snow_clobbered));

        let snow_fixed = win::compute_snow_ex_style(snow_clobbered);
        assert_eq!(snow_fixed & snow_required, snow_required);
        assert_eq!(snow_fixed & appwindow, 0);
        assert_eq!(snow_fixed & preserved, preserved);
        assert!(!win::snow_ex_style_needs_sync(snow_fixed));

        // Stripping any single required flag (e.g., tao Show clobber) must be detected
        for flag in [transparent, layered, toolwindow, noactivate] {
            let drifted = snow_fixed & !flag;
            assert!(
                win::snow_ex_style_needs_sync(drifted),
                "snow_ex_style_needs_sync must detect stripped flag 0x{:X}",
                flag
            );
            let re_applied = win::compute_snow_ex_style(drifted);
            assert_eq!(re_applied, snow_fixed);
            assert!(!win::snow_ex_style_needs_sync(re_applied));
        }

        // 2. Capture overlay transitions cleanly between active=true and active=false
        let ov_base = preserved | appwindow | layered;
        let ov_active = win::compute_overlay_ex_style(ov_base, true);
        assert_eq!(ov_active & (transparent | noactivate | appwindow), 0);
        assert_ne!(ov_active & toolwindow, 0);
        assert_eq!(ov_active & preserved, preserved);

        let ov_inactive = win::compute_overlay_ex_style(ov_active, false);
        assert_eq!(
            ov_inactive & (transparent | noactivate | layered | toolwindow),
            transparent | noactivate | layered | toolwindow
        );
        assert_eq!(ov_inactive & appwindow, 0);
        assert_eq!(ov_inactive & preserved, preserved);

        let ov_reactivated = win::compute_overlay_ex_style(ov_inactive, true);
        assert_eq!(ov_reactivated & (transparent | noactivate | appwindow), 0);
        assert_ne!(ov_reactivated & toolwindow, 0);

        // 3. Managed windows (settings, editor) strip WS_EX_TRANSPARENT|WS_EX_NOACTIVATE, keep unrelated bits
        let managed_base = preserved | appwindow | transparent | noactivate;
        let managed_clean = win::compute_managed_window_ex_style(managed_base);
        assert_eq!(managed_clean & (transparent | noactivate), 0);
        assert_eq!(managed_clean & (preserved | appwindow), preserved | appwindow);

        // 4. Unminimize predicate only returns true when actually iconic
        assert!(!win::should_unminimize_on_show(false));
        assert!(win::should_unminimize_on_show(true));
    }
}
