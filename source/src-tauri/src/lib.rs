//! Island application startup, window lifecycle, plugins and IPC registration.

// Tauri links its Common Controls v6 manifest into binaries only. The GNU
// library test harness also imports those controls at process startup.
#[cfg(all(test, target_env = "gnu"))]
#[link(name = "resource", kind = "static", modifiers = "-bundle")]
extern "C" {}

pub mod agents;
pub mod ai;
pub mod attach;
pub mod audio;
pub mod brightness;
pub mod capture;
pub mod classic;
pub mod commands;
pub mod controls;
pub mod dictation;
pub mod downloads;
pub mod drop_target;
pub mod files;
pub mod hotkeys;
pub mod license;
pub mod linkicon;
pub mod lyrics;
pub mod media;
mod mp4;
pub mod obs;
pub mod ocr;
pub mod phone;
pub mod phone_http;
pub mod player_audio;
pub mod privacy;
pub mod record_audio;
pub mod recorder;
pub mod spectrum;
pub mod secrets;
pub mod sse;
pub mod state;
pub mod steam;
pub mod updater;
pub mod vpn;
pub mod watchdog;
pub mod win;
pub mod wv2_loader;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = state::AppState::resolve_data_dir();
    let log_for_panic = data_dir.join("island.log");
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_for_panic) {
            let tname = std::thread::current().name().unwrap_or("unnamed").to_string();
            let _ = writeln!(f, "[PANIC thread={}] {}", tname, info);
        }
    }));
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        let wv_dir = state::AppState::resolve_webview_dir();
        let _ = std::fs::create_dir_all(&wv_dir);
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", wv_dir);
    }
    if !wv2_loader::check_webview2_runtime_or_prompt() {
        return;
    }
    let app_state = state::AppState::new();

    tauri::Builder::default()
        .manage(app_state)
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            use tauri::{Emitter, Manager};
            if let Some(st) = app.try_state::<state::AppState>() {
                st.log("single_instance: second launch woke existing process");
            }
            let offset_x = app
                .try_state::<state::AppState>()
                .map(|s| s.settings.lock().offset_x)
                .unwrap_or(0);
            win::position_island_window(&app, offset_x);
            let _ = app.emit("island:toggle", serde_json::json!({ "tab": serde_json::Value::Null }));
        }))
        .on_window_event(|window, event| {
            use tauri::{Emitter, Manager};
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let lbl = window.label();
                if lbl == "webai" {
                    let _ = window.app_handle().emit("webai:popped", serde_json::Value::Null);
                    return;
                }
                api.prevent_close();
                let app = window.app_handle();
                match lbl {
                    "settings" => {
                        hotkeys::set_recording(app, false);
                        win::hide_managed_window(app, "settings");
                    }
                    "editor" => {
                        win::hide_managed_window(app, "editor");
                    }
                    "overlay" => {
                        capture::cancel_overlay_from_close(app);
                    }
                    "snow" => {
                        win::hide_managed_window(app, "snow");
                    }
                    "island" => {
                        // Never allow accidental Alt+F4 on the Island overlay to kill the resident tray app
                        win::release_island_focus(app);
                        ai::hide_embedded_webai_on_main(app);
                    }
                    _ => {}
                }
            } else if window.label() == "settings" && matches!(event,
                tauri::WindowEvent::Focused(true)
                | tauri::WindowEvent::Resized(tauri::PhysicalSize { width: 0, height: 0 })
            ) {
                // Also cover taskbar restores and native minimize, which bypass open_settings.
                win::yield_to_settings(window.app_handle());
            } else if let tauri::WindowEvent::Focused(false) = event {
                let lbl = window.label();
                if lbl == "settings" {
                    hotkeys::set_recording(window.app_handle(), false);
                } else if lbl == "island" {
                    let app = window.app_handle();
                    if !win::focus_in_grace_window() && !win::foreground_belongs_to_island(app) {
                        win::release_island_focus(app);
                        let _ = app.emit("island:blur", true);
                    }
                }
            }
        })
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    hotkeys::handle_shortcut_event(app, shortcut.id(), event.state);
                })
                .build(),
        )
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("island_diag")
                .js_init_script(r#"
                    if (!window.__ISLAND_DBG__) {
                      window.__ISLAND_DBG__ = true;
                      const send = (m) => window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke('debug_log', { msg: String(m) }).catch(()=>{});
                      window.addEventListener('error', (e) => send('error: ' + (e.message || e.error) + ' @ ' + e.filename + ':' + e.lineno + ':' + e.colno + ' stack=' + (e.error && e.error.stack || '')));
                      window.addEventListener('unhandledrejection', (e) => send('unhandledrejection: ' + (e.reason && (e.reason.stack || e.reason.message) || e.reason)));
                      window.addEventListener('DOMContentLoaded', () => send('page loaded: ' + location.href + ' inner=' + window.innerWidth + 'x' + window.innerHeight + ' dpr=' + window.devicePixelRatio));
                    }
                "#.to_string())
                .build(),
        )
        .on_page_load(|webview, _payload| {
            use tauri::Manager;
            if webview.label() == "snow" {
                let app = webview.app_handle().clone();
                if let Some(st) = app.try_state::<state::AppState>() {
                    let s = st.settings.lock().clone();
                    win::sync_snow_window(&app, &s);
                }
            }
        })
        .setup(|app| {
            use tauri::menu::{Menu, MenuItem};
            use tauri::tray::TrayIconBuilder;
            use tauri::{Emitter, Manager};

            let handle = app.handle().clone();
            app.state::<state::AppState>().log("Tauri setup() entered");
            unsafe {
                hotkeys::set_main_thread_id(
                    windows::Win32::System::Threading::GetCurrentThreadId(),
                );
            }
            win::register_settings_window(&handle);
            for lbl in ["island", "overlay", "snow"] {
                if let Some(w) = app.get_webview_window(lbl) {
                    let _ = w.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
                    win::configure_floating_window(&w);
                    if lbl == "overlay" || lbl == "snow" {
                        let _ = w.set_ignore_cursor_events(true);
                    }
                    if lbl == "snow" {
                        let _ = w.set_focusable(false);
                    }
                    if lbl == "island" {
                        if let Ok(hwnd) = w.hwnd() {
                            app.state::<state::AppState>()
                                .island_hwnd_raw
                                .store(hwnd.0 as isize, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                }
            }
            let (offset_x, settings_snap) = {
                let st = app.state::<state::AppState>();
                let s = st.settings.lock().clone();
                (s.offset_x, s)
            };
            win::position_island_window(&handle, offset_x);
            win::schedule_island_style_sync(&handle);
            win::sync_cursor_hit_test(&handle, &app.state::<state::AppState>());
            win::sync_snow_window(&handle, &settings_snap);
            if settings_snap.autostart {
                state::AppState::set_autostart_registry(true);
            }
            agents::start_agent_hook_server(&handle);
            win::spawn_background_monitors(handle.clone());
            let handle_hk = handle.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(250));
                let _ = hotkeys::sync_hotkeys(&handle_hk);
            });

            let toggle_item = MenuItem::with_id(app, "toggle", "Toggle Island", true, None::<&str>)?;
            let settings_item = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit Island", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle_item, &settings_item, &quit_item])?;

            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .show_menu_on_left_click(false)
                .tooltip("Island")
                .on_tray_icon_event(|tray, event| {
                    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let _ = tray.app_handle().emit("island:toggle", serde_json::json!({ "tab": serde_json::Value::Null }));
                    }
                })
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "toggle" => {
                        let _ = app.emit("island:toggle", serde_json::json!({ "tab": serde_json::Value::Null }));
                    }
                    "settings" => {
                        win::show_settings_window(app, None);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            let _ = tray.build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            agents::agents_answer,
            agents::agents_connect,
            agents::agents_connections,
            agents::agents_now,
            ai::ai_cancel,
            ai::ai_chat,
            ai::ai_key_set,
            ai::ai_key_status,
            ai::ai_models,
            ai::ai_run,
            ai::ai_test,
            ai::chat_get,
            ai::chat_set,
            ai::web_ai_browser,
            ai::web_ai_embed,
            ai::web_ai_hide,
            ai::web_ai_open,
            ai::web_ai_permissions_reset,
            ai::web_ai_popped,
            ai::web_ai_window,
            ai::web_ai_window_close,
            ai::web_ai_window_show,
            attach::attach_data,
            attach::attach_paths,
            attach::attach_pick,
            attach::attachments_prune,
            audio::audio_devices,
            audio::audio_inputs,
            audio::audio_set_default,
            audio::mic_toggle,
            audio::volume_mute_toggle,
            audio::volume_set,
            audio::volume_step,
            brightness::brightness_list,
            brightness::brightness_set,
            capture::capture_cancel,
            capture::capture_region,
            capture::capture_region_drawn,
            capture::capture_start,
            capture::color_history,
            capture::color_patch,
            capture::color_pick,
            capture::editor_image,
            capture::editor_open,
            capture::editor_save,
            capture::overlay_left,
            capture::picker_size,
            capture::prtsc_taken,
            capture::upload_image,
            commands::auto_hide_toggle,
            commands::bootstrap,
            commands::debug_log,
            commands::chime,
            commands::chime_try,
            commands::clip_clear,
            commands::clip_current_text,
            commands::clip_delete,
            commands::clip_list,
            commands::clip_paste,
            commands::clip_pin,
            commands::clip_set_png,
            commands::clip_set_text,
            commands::fullscreen_hide_toggle,
            commands::hotkey_recording,
            commands::hotkeys_check,
            commands::installed_browsers,
            commands::island_tall,
            commands::launcher_add,
            commands::launcher_add_link,
            commands::launcher_edit_link,
            commands::launcher_groups_get,
            commands::launcher_groups_set,
            commands::launcher_hotkeys_get,
            commands::launcher_hotkeys_set,
            commands::launcher_launch,
            commands::launcher_list,
            commands::launcher_pick_icon,
            commands::launcher_remove,
            commands::monitors_list,
            commands::news_get,
            commands::news_told,
            commands::notch_pill,
            commands::note_folders_get,
            commands::note_folders_set,
            commands::note_get,
            commands::note_set,
            commands::notifications_access,
            commands::notifications_request,
            commands::open_path,
            commands::open_programs,
            commands::open_settings,
            commands::open_task_manager,
            commands::palette_apps,
            commands::palette_icon,
            commands::palette_recent,
            commands::pick_sound,
            commands::quit,
            commands::rates,
            commands::release_focus,
            commands::reminders_get,
            commands::reminders_set,
            commands::report_island_rect,
            commands::report_page_scale,
            commands::restart_island,
            commands::run_shell,
            commands::runs_as_admin,
            commands::set_island_hidden,
            commands::settings_get,
            commands::settings_set,
            commands::settings_target,
            commands::take_focus,
            commands::theme_flip,
            commands::through_toggle,
            commands::timer_get,
            commands::timer_set,
            commands::toggle,
            commands::weather_get,
            commands::weather_refresh,
            commands::weather_search,
            commands::whatsnew_clip,
            controls::bt_devices,
            controls::bt_switch,
            controls::controls_get,
            controls::controls_set,
            controls::power_action,
            controls::power_schedule,
            controls::system_load,
            controls::wifi_join,
            controls::wifi_leave,
            controls::wifi_networks,
            dictation::dictate_cancel,
            dictation::dictate_toggle,
            dictation::stt_key_set,
            dictation::stt_key_status,
            dictation::stt_test,
            drop_target::shelf_add,
            drop_target::shelf_clear,
            drop_target::shelf_list,
            drop_target::shelf_remove,
            files::files_held,
            files::files_search,
            files::files_warm,
            license::license_activate,
            license::license_copy_key,
            license::license_remove,
            license::license_status,
            linkicon::launcher_link_icon,
            lyrics::lyrics_get,
            media::media_control,
            media::media_pick,
            media::media_rename,
            media::media_seek,
            media::media_sources,
            media::player_volume,
            media::player_volume_set,
            obs::obs_password_set,
            obs::obs_password_status,
            obs::obs_state,
            ocr::ocr,
            ocr::ocr_file,
            phone::phone_allow,
            phone::phone_firewall,
            phone::phone_renew,
            phone::phone_send,
            phone::phone_start,
            phone::phone_state,
            phone::phone_stop,
            phone::phone_unsend,
            player_audio::mixer_list,
            player_audio::mixer_set,
            recorder::open_captures,
            recorder::record_begin,
            recorder::record_start,
            recorder::record_stop,
            updater::update_check,
            updater::update_install,
            vpn::vpn_chip,
            vpn::vpn_refresh,
            vpn::vpn_toggle_now,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
