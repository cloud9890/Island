//! Module `src/hotkeys.rs` — Global shortcut parsing, registration, fullscreen-yield & action dispatch.
//!
//! Handles all 21 `hotkey_*` Settings fields plus per-item `launcher_hotkeys` shortcuts.

use crate::state::AppState;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Once, OnceLock};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_ADD, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DECIMAL, VK_DELETE,
    VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NUMLOCK, VK_PAUSE, VK_PRIOR,
    VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT,
    VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetAncestor, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, GA_ROOTOWNER, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_QUIT, WM_SYSKEYDOWN,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingHotkeyKind {
    Toggle,
    Palette,
    Chat,
    Dictate,
    Record,
    Area,
    Screen,
    Ocr,
    Clipboard,
    PlainPaste,
    Mic,
    Color,
    Qr,
    Through,
    Vpn,
    MediaPill,
    Theme,
    WebAi,
    VoiceCommand,
    Fullscreen,
    AutoHide,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    Setting(SettingHotkeyKind),
    Launcher(String),
}

static HOTKEY_BINDINGS: Mutex<Option<HashMap<u32, HotkeyAction>>> = Mutex::new(None);
static HOTKEY_PROBLEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static SYNC_LOCK: Mutex<()> = Mutex::new(());
static RECORDING_ACTIVE: AtomicBool = AtomicBool::new(false);
static RECORDING_SINCE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_APPLIED_SIG: Mutex<Option<(bool, Vec<String>)>> = Mutex::new(None);
static FULLSCREEN_ACTIVE: AtomicBool = AtomicBool::new(false);
static LL_HOOK_EMIT_ONCE: Once = Once::new();
static LL_HOOK_TX: OnceLock<mpsc::Sender<String>> = OnceLock::new();
static LL_HOOK_THREAD_ID: Mutex<Option<u32>> = Mutex::new(None);
static MAIN_THREAD_ID: OnceLock<u32> = OnceLock::new();

pub fn set_main_thread_id(tid: u32) {
    let _ = MAIN_THREAD_ID.set(tid);
}

pub fn is_main_thread() -> bool {
    let cur_tid = unsafe { GetCurrentThreadId() };
    MAIN_THREAD_ID
        .get()
        .copied()
        .map(|main_tid| cur_tid == main_tid)
        .unwrap_or(false)
}

pub fn is_recording() -> bool {
    RECORDING_ACTIVE.load(Ordering::SeqCst)
}

pub fn format_ll_hotkey(
    vk: u32,
    extended: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    super_key: bool,
) -> Option<String> {
    // Ignore pure modifier keys
    if vk == VK_CONTROL.0 as u32
        || vk == VK_LCONTROL.0 as u32
        || vk == VK_RCONTROL.0 as u32
        || vk == VK_MENU.0 as u32
        || vk == VK_LMENU.0 as u32
        || vk == VK_RMENU.0 as u32
        || vk == VK_SHIFT.0 as u32
        || vk == VK_LSHIFT.0 as u32
        || vk == VK_RSHIFT.0 as u32
        || vk == VK_LWIN.0 as u32
        || vk == VK_RWIN.0 as u32
    {
        return None;
    }

    let key_name: String = match vk {
        x if x == VK_SPACE.0 as u32 => "Space".into(),
        x if x == VK_RETURN.0 as u32 => {
            if extended { "NumpadEnter" } else { "Enter" }.into()
        }
        x if x == VK_TAB.0 as u32 => "Tab".into(),
        x if x == VK_BACK.0 as u32 => "Backspace".into(),
        x if x == VK_DELETE.0 as u32 => "Delete".into(),
        x if x == VK_ESCAPE.0 as u32 => "Escape".into(),
        x if x == VK_INSERT.0 as u32 => "Insert".into(),
        x if x == VK_HOME.0 as u32 => "Home".into(),
        x if x == VK_END.0 as u32 => "End".into(),
        x if x == VK_PRIOR.0 as u32 => "PageUp".into(),
        x if x == VK_NEXT.0 as u32 => "PageDown".into(),
        x if x == VK_LEFT.0 as u32 => "Left".into(),
        x if x == VK_UP.0 as u32 => "Up".into(),
        x if x == VK_RIGHT.0 as u32 => "Right".into(),
        x if x == VK_DOWN.0 as u32 => "Down".into(),
        x if x == VK_SNAPSHOT.0 as u32 => "PrintScreen".into(),
        x if x == VK_PAUSE.0 as u32 => "Pause".into(),
        x if x == VK_SCROLL.0 as u32 => "ScrollLock".into(),
        x if x == VK_NUMLOCK.0 as u32 => "NumLock".into(),
        x if x == VK_CAPITAL.0 as u32 => "CapsLock".into(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x60..=0x69 => format!("Numpad{}", vk - 0x60),
        x if x == VK_MULTIPLY.0 as u32 => "NumpadMultiply".into(),
        x if x == VK_ADD.0 as u32 => "NumpadAdd".into(),
        x if x == VK_SUBTRACT.0 as u32 => "NumpadSubtract".into(),
        x if x == VK_DECIMAL.0 as u32 => "NumpadDecimal".into(),
        x if x == VK_DIVIDE.0 as u32 => "NumpadDivide".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => return None,
    };

    let mut parts: Vec<String> = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl".into());
    }
    if alt {
        parts.push("Alt".into());
    }
    if shift {
        parts.push("Shift".into());
    }
    if super_key {
        parts.push("Super".into());
    }
    parts.push(key_name);
    Some(parts.join("+"))
}

#[inline]
unsafe fn async_key_down(vk: VIRTUAL_KEY) -> bool {
    (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 || !RECORDING_ACTIVE.load(Ordering::SeqCst) {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let started = RECORDING_SINCE_MS.load(Ordering::SeqCst);
    if started != 0 && (AppState::now_ms() as u64).saturating_sub(started) > 15_000 {
        RECORDING_ACTIVE.store(false, Ordering::SeqCst);
        teardown_ll_hook();
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    if msg != WM_KEYDOWN && msg != WM_SYSKEYDOWN {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let fg = GetForegroundWindow();
    if fg.0.is_null() {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let cur_pid = std::process::id();
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(fg, Some(&mut pid));
    if pid != cur_pid {
        let owner = GetAncestor(fg, GA_ROOTOWNER);
        let mut owner_pid: u32 = 0;
        if !owner.0.is_null() {
            GetWindowThreadProcessId(owner, Some(&mut owner_pid));
        }
        if owner_pid != cur_pid {
            return CallNextHookEx(None, code, wparam, lparam);
        }
    }

    let kbd = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    let vk = kbd.vkCode;
    let extended = (kbd.flags.0 & 0x01) != 0;
    let alt_flag = (kbd.flags.0 & 0x20) != 0;

    let ctrl = async_key_down(VK_CONTROL)
        || async_key_down(VK_LCONTROL)
        || async_key_down(VK_RCONTROL);
    let alt = alt_flag
        || async_key_down(VK_MENU)
        || async_key_down(VK_LMENU)
        || async_key_down(VK_RMENU);
    let shift = async_key_down(VK_SHIFT)
        || async_key_down(VK_LSHIFT)
        || async_key_down(VK_RSHIFT);
    let super_key = async_key_down(VK_LWIN) || async_key_down(VK_RWIN);

    let should_intercept = vk == VK_SNAPSHOT.0 as u32
        || super_key
        || (vk == VK_SPACE.0 as u32 && alt && !ctrl && !super_key);

    if !should_intercept {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if let Some(combo) = format_ll_hotkey(vk, extended, ctrl, alt, shift, super_key) {
        if let Some(tx) = LL_HOOK_TX.get() {
            let _ = tx.send(combo);
        }
        return LRESULT(1);
    }

    CallNextHookEx(None, code, wparam, lparam)
}

pub fn ensure_ll_hook(app: &AppHandle) {
    let app_emit = app.clone();
    LL_HOOK_EMIT_ONCE.call_once(|| {
        let (tx, rx) = mpsc::channel::<String>();
        let _ = LL_HOOK_TX.set(tx);
        let _ = std::thread::Builder::new()
            .name("island-ll-hotkey-emit".into())
            .spawn(move || {
                while let Ok(combo) = rx.recv() {
                    let _ = app_emit.emit("settings:hotkey", combo);
                }
            });
    });

    let mut tid_guard = LL_HOOK_THREAD_ID.lock();
    if tid_guard.is_some() {
        return;
    }
    let (ready_tx, ready_rx) = mpsc::channel::<u32>();
    if std::thread::Builder::new()
        .name("island-ll-hotkey-hook".into())
        .spawn(move || unsafe {
            let tid = GetCurrentThreadId();
            let _ = ready_tx.send(tid);
            let hmod = GetModuleHandleW(None).ok().map(|h| HINSTANCE(h.0));
            if let Ok(hhook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0) {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(hhook);
            }
        })
        .is_ok()
    {
        if let Ok(tid) = ready_rx.recv_timeout(std::time::Duration::from_secs(1)) {
            *tid_guard = Some(tid);
        }
    }
}

pub fn teardown_ll_hook() {
    if let Some(tid) = LL_HOOK_THREAD_ID.lock().take() {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn parse_shortcut(raw: &str) -> Result<Shortcut, String> {
    let parts: Vec<&str> = raw
        .split('+')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("empty shortcut".into());
    }

    let mut mods = Modifiers::empty();
    let mut key_tok: Option<&str> = None;

    for (idx, tok) in parts.iter().enumerate() {
        let low = tok.to_ascii_lowercase();
        let is_last = idx + 1 == parts.len();
        match low.as_str() {
            "ctrl" | "control" | "cmdorctrl" if !is_last => mods |= Modifiers::CONTROL,
            "alt" | "option" if !is_last => mods |= Modifiers::ALT,
            "shift" if !is_last => mods |= Modifiers::SHIFT,
            "super" | "win" | "meta" | "cmd" | "command" if !is_last => mods |= Modifiers::SUPER,
            _ if is_last => key_tok = Some(tok),
            _ => return Err(format!("unknown modifier '{}'", tok)),
        }
    }

    let key = key_tok.ok_or_else(|| "missing key".to_string())?;
    let code = parse_key_code(key)?;
    let mods_opt = if mods.is_empty() { None } else { Some(mods) };
    Ok(Shortcut::new(mods_opt, code))
}

fn parse_key_code(tok: &str) -> Result<Code, String> {
    let trimmed = tok.trim();
    if trimmed.len() == 1 {
        let ch = trimmed.chars().next().unwrap();
        match ch.to_ascii_uppercase() {
            'A' => return Ok(Code::KeyA),
            'B' => return Ok(Code::KeyB),
            'C' => return Ok(Code::KeyC),
            'D' => return Ok(Code::KeyD),
            'E' => return Ok(Code::KeyE),
            'F' => return Ok(Code::KeyF),
            'G' => return Ok(Code::KeyG),
            'H' => return Ok(Code::KeyH),
            'I' => return Ok(Code::KeyI),
            'J' => return Ok(Code::KeyJ),
            'K' => return Ok(Code::KeyK),
            'L' => return Ok(Code::KeyL),
            'M' => return Ok(Code::KeyM),
            'N' => return Ok(Code::KeyN),
            'O' => return Ok(Code::KeyO),
            'P' => return Ok(Code::KeyP),
            'Q' => return Ok(Code::KeyQ),
            'R' => return Ok(Code::KeyR),
            'S' => return Ok(Code::KeyS),
            'T' => return Ok(Code::KeyT),
            'U' => return Ok(Code::KeyU),
            'V' => return Ok(Code::KeyV),
            'W' => return Ok(Code::KeyW),
            'X' => return Ok(Code::KeyX),
            'Y' => return Ok(Code::KeyY),
            'Z' => return Ok(Code::KeyZ),
            '0' => return Ok(Code::Digit0),
            '1' => return Ok(Code::Digit1),
            '2' => return Ok(Code::Digit2),
            '3' => return Ok(Code::Digit3),
            '4' => return Ok(Code::Digit4),
            '5' => return Ok(Code::Digit5),
            '6' => return Ok(Code::Digit6),
            '7' => return Ok(Code::Digit7),
            '8' => return Ok(Code::Digit8),
            '9' => return Ok(Code::Digit9),
            '`' => return Ok(Code::Backquote),
            '-' => return Ok(Code::Minus),
            '=' => return Ok(Code::Equal),
            '[' => return Ok(Code::BracketLeft),
            ']' => return Ok(Code::BracketRight),
            ';' => return Ok(Code::Semicolon),
            '\'' => return Ok(Code::Quote),
            ',' => return Ok(Code::Comma),
            '.' => return Ok(Code::Period),
            '/' => return Ok(Code::Slash),
            '\\' => return Ok(Code::Backslash),
            _ => {}
        }
    }

    match trimmed.to_ascii_lowercase().as_str() {
        "space" => Ok(Code::Space),
        "enter" | "return" => Ok(Code::Enter),
        "tab" => Ok(Code::Tab),
        "backspace" => Ok(Code::Backspace),
        "delete" | "del" => Ok(Code::Delete),
        "escape" | "esc" => Ok(Code::Escape),
        "insert" | "ins" => Ok(Code::Insert),
        "home" => Ok(Code::Home),
        "end" => Ok(Code::End),
        "pageup" | "pgup" => Ok(Code::PageUp),
        "pagedown" | "pgdn" => Ok(Code::PageDown),
        "up" | "arrowup" => Ok(Code::ArrowUp),
        "down" | "arrowdown" => Ok(Code::ArrowDown),
        "left" | "arrowleft" => Ok(Code::ArrowLeft),
        "right" | "arrowright" => Ok(Code::ArrowRight),
        "printscreen" | "prtsc" | "prntscrn" => Ok(Code::PrintScreen),
        "pause" => Ok(Code::Pause),
        "scrolllock" => Ok(Code::ScrollLock),
        "numlock" => Ok(Code::NumLock),
        "capslock" => Ok(Code::CapsLock),
        "backquote" => Ok(Code::Backquote),
        "minus" => Ok(Code::Minus),
        "equal" => Ok(Code::Equal),
        "bracketleft" => Ok(Code::BracketLeft),
        "bracketright" => Ok(Code::BracketRight),
        "semicolon" => Ok(Code::Semicolon),
        "quote" => Ok(Code::Quote),
        "comma" => Ok(Code::Comma),
        "period" => Ok(Code::Period),
        "slash" => Ok(Code::Slash),
        "backslash" => Ok(Code::Backslash),
        "f1" => Ok(Code::F1),
        "f2" => Ok(Code::F2),
        "f3" => Ok(Code::F3),
        "f4" => Ok(Code::F4),
        "f5" => Ok(Code::F5),
        "f6" => Ok(Code::F6),
        "f7" => Ok(Code::F7),
        "f8" => Ok(Code::F8),
        "f9" => Ok(Code::F9),
        "f10" => Ok(Code::F10),
        "f11" => Ok(Code::F11),
        "f12" => Ok(Code::F12),
        "f13" => Ok(Code::F13),
        "f14" => Ok(Code::F14),
        "f15" => Ok(Code::F15),
        "f16" => Ok(Code::F16),
        "f17" => Ok(Code::F17),
        "f18" => Ok(Code::F18),
        "f19" => Ok(Code::F19),
        "f20" => Ok(Code::F20),
        "f21" => Ok(Code::F21),
        "f22" => Ok(Code::F22),
        "f23" => Ok(Code::F23),
        "f24" => Ok(Code::F24),
        "numpad0" => Ok(Code::Numpad0),
        "numpad1" => Ok(Code::Numpad1),
        "numpad2" => Ok(Code::Numpad2),
        "numpad3" => Ok(Code::Numpad3),
        "numpad4" => Ok(Code::Numpad4),
        "numpad5" => Ok(Code::Numpad5),
        "numpad6" => Ok(Code::Numpad6),
        "numpad7" => Ok(Code::Numpad7),
        "numpad8" => Ok(Code::Numpad8),
        "numpad9" => Ok(Code::Numpad9),
        "numpadadd" => Ok(Code::NumpadAdd),
        "numpadsubtract" => Ok(Code::NumpadSubtract),
        "numpadmultiply" => Ok(Code::NumpadMultiply),
        "numpaddivide" => Ok(Code::NumpadDivide),
        "numpaddecimal" => Ok(Code::NumpadDecimal),
        "numpadenter" => Ok(Code::NumpadEnter),
        "numpadequal" => Ok(Code::NumpadEqual),
        other => Err(format!("unsupported key '{}'", other)),
    }
}

fn collect_configured_bindings(state: &AppState) -> Vec<(String, String, HotkeyAction)> {
    let s = state.settings.lock().clone();
    let mut entries = vec![
        ("Open / close the island".into(), s.hotkey_toggle, HotkeyAction::Setting(SettingHotkeyKind::Toggle)),
        ("Command bar".into(), s.hotkey_palette, HotkeyAction::Setting(SettingHotkeyKind::Palette)),
        ("AI chat".into(), s.hotkey_chat, HotkeyAction::Setting(SettingHotkeyKind::Chat)),
        ("Voice to text".into(), s.hotkey_dictate, HotkeyAction::Setting(SettingHotkeyKind::Dictate)),
        ("Screen recording".into(), s.hotkey_record, HotkeyAction::Setting(SettingHotkeyKind::Record)),
        ("Screenshot of an area".into(), s.hotkey_area, HotkeyAction::Setting(SettingHotkeyKind::Area)),
        ("Screenshot of the whole screen".into(), s.hotkey_screen, HotkeyAction::Setting(SettingHotkeyKind::Screen)),
        ("Screen text (OCR)".into(), s.hotkey_ocr, HotkeyAction::Setting(SettingHotkeyKind::Ocr)),
        ("Clipboard history".into(), s.hotkey_clipboard, HotkeyAction::Setting(SettingHotkeyKind::Clipboard)),
        ("Paste without formatting".into(), s.hotkey_plain_paste, HotkeyAction::Setting(SettingHotkeyKind::PlainPaste)),
        ("Microphone mute / unmute".into(), s.hotkey_mic, HotkeyAction::Setting(SettingHotkeyKind::Mic)),
        ("Color picker".into(), s.hotkey_color, HotkeyAction::Setting(SettingHotkeyKind::Color)),
        ("QR code from screen".into(), s.hotkey_qr, HotkeyAction::Setting(SettingHotkeyKind::Qr)),
        ("Through mode".into(), s.hotkey_through, HotkeyAction::Setting(SettingHotkeyKind::Through)),
        ("VPN on / off".into(), s.hotkey_vpn, HotkeyAction::Setting(SettingHotkeyKind::Vpn)),
        ("Music pill view".into(), s.hotkey_media_pill, HotkeyAction::Setting(SettingHotkeyKind::MediaPill)),
        ("Notch Island theme".into(), s.hotkey_theme, HotkeyAction::Setting(SettingHotkeyKind::Theme)),
        ("Web AI".into(), s.hotkey_web_ai, HotkeyAction::Setting(SettingHotkeyKind::WebAi)),
        ("Voice command".into(), s.hotkey_voice_command, HotkeyAction::Setting(SettingHotkeyKind::VoiceCommand)),
        ("Hide over full-screen programs".into(), s.hotkey_fullscreen, HotkeyAction::Setting(SettingHotkeyKind::Fullscreen)),
        ("Auto-hide".into(), s.hotkey_auto_hide, HotkeyAction::Setting(SettingHotkeyKind::AutoHide)),
    ];

    if let Some(raw_lh) = state.kv_get("launcher_hotkeys") {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_lh) {
            let names: HashMap<String, String> = state
                .launcher_items()
                .into_iter()
                .map(|it| (it.id, it.name))
                .collect();
            for (id, val) in map {
                let Some(name) = names.get(&id) else {
                    continue;
                };
                if let Some(combo) = val.as_str() {
                    let trimmed = combo.trim();
                    if !trimmed.is_empty() {
                        let label = format!("Launcher: {}", name);
                        entries.push((label, trimmed.to_string(), HotkeyAction::Launcher(id)));
                    }
                }
            }
        }
    }

    entries
}

pub fn set_recording(app: &AppHandle, on: bool) {
    let prev = RECORDING_ACTIVE.swap(on, Ordering::SeqCst);
    if on {
        RECORDING_SINCE_MS.store(AppState::now_ms() as u64, Ordering::SeqCst);
        ensure_ll_hook(app);
    } else {
        RECORDING_SINCE_MS.store(0, Ordering::SeqCst);
        teardown_ll_hook();
    }
    if prev != on {
        let _ = sync_hotkeys(app);
    }
}

pub fn set_fullscreen_active(app: &AppHandle, fs: bool) {
    let prev = FULLSCREEN_ACTIVE.swap(fs, Ordering::SeqCst);
    if prev != fs {
        let free = app
            .try_state::<AppState>()
            .map(|st| st.settings.lock().free_keys_in_fullscreen)
            .unwrap_or(false);
        if free {
            let _ = sync_hotkeys(app);
        }
    }
}

pub fn current_problems() -> Vec<String> {
    HOTKEY_PROBLEMS.lock().clone()
}

pub fn sync_hotkeys(app: &AppHandle) -> Vec<String> {
    // tauri-plugin-global-shortcut dispatches every register/unregister call onto the main
    // thread via run_on_main_thread + rx.recv(). Calling it *from* the main thread deadlocks.
    if is_main_thread() {
        let app_c = app.clone();
        std::thread::spawn(move || {
            let _ = sync_hotkeys_inner(&app_c);
        });
        return HOTKEY_PROBLEMS.lock().clone();
    }
    sync_hotkeys_inner(app)
}

fn sync_hotkeys_inner(app: &AppHandle) -> Vec<String> {
    let _sync_guard = SYNC_LOCK.lock();
    let Some(state) = app.try_state::<AppState>() else {
        return vec![];
    };
    let suspended = RECORDING_ACTIVE.load(Ordering::SeqCst)
        || (state.settings.lock().free_keys_in_fullscreen && FULLSCREEN_ACTIVE.load(Ordering::SeqCst));
    let entries = collect_configured_bindings(&state);
    let sig_vec: Vec<String> = entries
        .iter()
        .filter(|(_, c, _)| !c.trim().is_empty())
        .map(|(l, c, _)| format!("{}={}", l, c.trim()))
        .collect();
    let cur_sig = (suspended, sig_vec);
    {
        let last = LAST_APPLIED_SIG.lock();
        if last.as_ref() == Some(&cur_sig) {
            return HOTKEY_PROBLEMS.lock().clone();
        }
    }
    let has_active_prev = HOTKEY_BINDINGS
        .lock()
        .as_ref()
        .map(|m| !m.is_empty())
        .unwrap_or(false);
    let has_entries = !cur_sig.1.is_empty();

    // Avoid unnecessary main-thread roundtrips when nothing is registered or configured
    if !has_active_prev && (suspended || !has_entries) {
        *LAST_APPLIED_SIG.lock() = Some(cur_sig);
        if !has_entries {
            HOTKEY_PROBLEMS.lock().clear();
            if !suspended {
                let empty: Vec<String> = Vec::new();
                let _ = app.emit("hotkeys:problems", &empty);
                return empty;
            }
        }
        return HOTKEY_PROBLEMS.lock().clone();
    }

    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let mut map = HashMap::new();
    let mut problems = Vec::new();

    if suspended {
        *HOTKEY_BINDINGS.lock() = Some(map);
        *LAST_APPLIED_SIG.lock() = Some(cur_sig);
        return HOTKEY_PROBLEMS.lock().clone();
    }

    for (label, combo, action) in entries {
        let trimmed = combo.trim();
        if trimmed.is_empty() {
            continue;
        }
        match parse_shortcut(trimmed) {
            Ok(shortcut) => {
                if map.contains_key(&shortcut.id()) {
                    problems.push(format!("{}: {} is already assigned to another Notch Island action", label, trimmed));
                    continue;
                }
                match gs.register(shortcut) {
                    Ok(()) => {
                        map.insert(shortcut.id(), action);
                    }
                    Err(e) => {
                        state.log(&format!("hotkey register failed {} ({}): {}", label, trimmed, e));
                        problems.push(format!("{}: {} could not be registered ({})", label, trimmed, e));
                    }
                }
            }
            Err(e) => {
                state.log(&format!("hotkey parse failed {} ({}): {}", label, trimmed, e));
                problems.push(format!("{}: invalid shortcut '{}' ({})", label, trimmed, e));
            }
        }
    }

    *HOTKEY_BINDINGS.lock() = Some(map);
    *HOTKEY_PROBLEMS.lock() = problems.clone();
    *LAST_APPLIED_SIG.lock() = Some(cur_sig);
    let _ = app.emit("hotkeys:problems", &problems);
    problems
}

pub fn handle_shortcut_event(app: &AppHandle, shortcut_id: u32, state_ev: ShortcutState) {
    if state_ev != ShortcutState::Pressed {
        return;
    }
    if RECORDING_ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    if let Some(st) = app.try_state::<AppState>() {
        if st.settings.lock().free_keys_in_fullscreen && crate::win::is_foreground_fullscreen() {
            return;
        }
    }

    let action = {
        let guard = HOTKEY_BINDINGS.lock();
        guard.as_ref().and_then(|m| m.get(&shortcut_id).cloned())
    };
    let Some(action) = action else {
        return;
    };

    if let Some(st) = app.try_state::<AppState>() {
        st.log(&format!("hotkey pressed -> {:?}", action));
    }

    let app_c = app.clone();
    tauri::async_runtime::spawn(async move {
        dispatch_action(&app_c, action).await;
    });
}

async fn dispatch_action(app: &AppHandle, action: HotkeyAction) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if matches!(&action, HotkeyAction::Setting(
        SettingHotkeyKind::Toggle | SettingHotkeyKind::Palette | SettingHotkeyKind::Chat
        | SettingHotkeyKind::Clipboard | SettingHotkeyKind::WebAi
    )) {
        if let Err(error) = crate::settings_window::request_panel(app).await {
            state.log(&error);
            return;
        }
    }
    match action {
        HotkeyAction::Setting(kind) => match kind {
            SettingHotkeyKind::Toggle => {
                let _ = app.emit("island:toggle", json!({ "tab": Value::Null }));
            }
            SettingHotkeyKind::Palette => {
                let _ = app.emit("island:palette", true);
            }
            SettingHotkeyKind::Chat => {
                let _ = app.emit("island:toggle", json!({ "tab": "chat" }));
            }
            SettingHotkeyKind::Clipboard => {
                let _ = app.emit("island:toggle", json!({ "tab": "clipboard" }));
            }
            SettingHotkeyKind::Dictate => {
                let _ = crate::dictation::dictate_toggle(app.clone(), state, Some("clipboard".into())).await;
            }
            SettingHotkeyKind::VoiceCommand => {
                let _ = crate::dictation::dictate_toggle(app.clone(), state, Some("command".into())).await;
            }
            SettingHotkeyKind::Record => {
                if state.recording_active.load(Ordering::SeqCst) {
                    let _ = crate::recorder::record_stop(state).await;
                } else {
                    let _ = crate::recorder::record_start(app.clone(), state).await;
                }
            }
            SettingHotkeyKind::Area => {
                let _ = crate::capture::capture_start(app.clone(), state, Some("area".into())).await;
            }
            SettingHotkeyKind::Screen => {
                let _ = crate::capture::capture_start(app.clone(), state, Some("screen".into())).await;
            }
            SettingHotkeyKind::Ocr => {
                let _ = crate::capture::capture_start(app.clone(), state, Some("ocr".into())).await;
            }
            SettingHotkeyKind::Color => {
                let _ = crate::capture::capture_start(app.clone(), state, Some("color".into())).await;
            }
            SettingHotkeyKind::Qr => {
                let _ = crate::capture::capture_start(app.clone(), state, Some("qr".into())).await;
            }
            SettingHotkeyKind::PlainPaste => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(txt) = cb.get_text() {
                        if txt.is_empty() {
                            let _ = app.emit("island:warn", "There's no text on the clipboard");
                        } else if cb.set_text(txt).is_ok() {
                            let _ = app.emit("island:note", "Formatting removed, plain text copied");
                        }
                    } else {
                        let _ = app.emit("island:warn", "There's no text on the clipboard");
                    }
                }
            }
            SettingHotkeyKind::Mic => {
                let _ = crate::audio::mic_toggle(app.clone()).await;
            }
            SettingHotkeyKind::Through => {
                let _ = crate::commands::through_toggle(app.clone(), state).await;
            }
            SettingHotkeyKind::Vpn => {
                let _ = crate::vpn::vpn_toggle_now(app.clone(), state, None).await;
            }
            SettingHotkeyKind::MediaPill => {
                if let Err(error) = crate::commands::edit_preference(app, &state, |s| {
                    s.media_pill = match s.media_pill.as_str() {
                        "normal" => "title",
                        "title" => "player",
                        "player" => "lyrics",
                        _ => "normal",
                    }
                    .into();
                }) {
                    state.log(&error);
                }
            }
            SettingHotkeyKind::Theme => {
                let _ = crate::commands::theme_flip(app.clone(), state).await;
            }
            SettingHotkeyKind::WebAi => {
                let _ = app.emit("webai:open", Value::Null);
            }
            SettingHotkeyKind::Fullscreen => {
                let _ = crate::commands::fullscreen_hide_toggle(app.clone(), state).await;
            }
            SettingHotkeyKind::AutoHide => {
                let _ = crate::commands::auto_hide_toggle(app.clone(), state).await;
            }
        },
        HotkeyAction::Launcher(id) => {
            if let Some(it) = state.launcher_items().into_iter().find(|x| x.id == id) {
                let target = it.path;
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = crate::commands::shell_open(&target);
                })
                .await;
            }
        }
    }
}
