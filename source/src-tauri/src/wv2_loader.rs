//! Embedded self-extracting `WebView2Loader.dll` shim so `Island.exe` runs as a single standalone `.exe`
//! with zero external DLL dependencies next to the executable.

use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::core::{HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HMODULE, S_OK};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO,
};

static WV2_DLL_BYTES: &[u8] = include_bytes!("../wv2/WebView2Loader.dll");
static WV2_MODULE: OnceLock<isize> = OnceLock::new();

const E_FAIL_HR: HRESULT = HRESULT(0x80004005u32 as i32);

fn extract_dll_path() -> PathBuf {
    let dir = crate::state::AppState::resolve_webview_dir();
    if fs::create_dir_all(&dir).is_ok() {
        let p = dir.join("WebView2Loader.dll");
        if p.metadata().map(|m| m.len() == WV2_DLL_BYTES.len() as u64).unwrap_or(false) {
            return p;
        }
        let tmp = dir.join("WebView2Loader.dll.tmp");
        if fs::write(&tmp, WV2_DLL_BYTES).is_ok() {
            let _ = fs::rename(&tmp, &p);
            if p.is_file() {
                return p;
            }
        }
        if fs::write(&p, WV2_DLL_BYTES).is_ok() || p.is_file() {
            return p;
        }
    }
    let temp_p = std::env::temp_dir().join("Notch Island_WebView2Loader.dll");
    if !temp_p
        .metadata()
        .map(|m| m.len() == WV2_DLL_BYTES.len() as u64)
        .unwrap_or(false)
    {
        let _ = fs::write(&temp_p, WV2_DLL_BYTES);
    }
    temp_p
}

pub fn ensure_loaded() -> Option<HMODULE> {
    let raw = *WV2_MODULE.get_or_init(|| {
        let path = extract_dll_path();
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            LoadLibraryW(PCWSTR(wide.as_ptr()))
                .map(|m| m.0 as isize)
                .unwrap_or(0)
        }
    });
    if raw != 0 {
        Some(HMODULE(raw as *mut c_void))
    } else {
        None
    }
}

unsafe fn get_proc(name: &[u8]) -> Option<*const c_void> {
    let h = ensure_loaded()?;
    GetProcAddress(h, windows::core::PCSTR(name.as_ptr())).map(|f| f as *const c_void)
}

pub fn check_webview2_runtime_or_prompt() -> bool {
    unsafe {
        let mut ver = PWSTR::null();
        let hr = GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut ver);
        if hr == S_OK && !ver.is_null() {
            CoTaskMemFree(Some(ver.0 as *const c_void));
            return true;
        }
        let title: Vec<u16> = "Notch Island\0".encode_utf16().collect();
        let msg: Vec<u16> = "Notch Island requires the Microsoft Edge WebView2 Runtime, which is missing on this PC.\n\nOpen Microsoft's official WebView2 download page now?\0"
            .encode_utf16()
            .collect();
        let choice = MessageBoxW(
            None,
            PCWSTR(msg.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING,
        );
        if choice == IDYES {
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", "https://go.microsoft.com/fwlink/p/?LinkId=2124703"])
                .spawn();
        }
        false
    }
}

#[no_mangle]
pub unsafe extern "system" fn CompareBrowserVersions(
    version1: PCWSTR,
    version2: PCWSTR,
    result: *mut i32,
) -> HRESULT {
    type FnTy = unsafe extern "system" fn(PCWSTR, PCWSTR, *mut i32) -> HRESULT;
    if let Some(p) = get_proc(b"CompareBrowserVersions\0") {
        let f: FnTy = std::mem::transmute(p);
        f(version1, version2, result)
    } else {
        E_FAIL_HR
    }
}

#[no_mangle]
pub unsafe extern "system" fn CreateCoreWebView2Environment(
    environmentcreatedhandler: *mut c_void,
) -> HRESULT {
    type FnTy = unsafe extern "system" fn(*mut c_void) -> HRESULT;
    if let Some(p) = get_proc(b"CreateCoreWebView2Environment\0") {
        let f: FnTy = std::mem::transmute(p);
        f(environmentcreatedhandler)
    } else {
        E_FAIL_HR
    }
}

#[no_mangle]
pub unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(
    browserexecutablefolder: PCWSTR,
    userdatafolder: PCWSTR,
    environmentoptions: *mut c_void,
    environmentcreatedhandler: *mut c_void,
) -> HRESULT {
    type FnTy = unsafe extern "system" fn(PCWSTR, PCWSTR, *mut c_void, *mut c_void) -> HRESULT;
    if let Some(p) = get_proc(b"CreateCoreWebView2EnvironmentWithOptions\0") {
        let f: FnTy = std::mem::transmute(p);
        f(
            browserexecutablefolder,
            userdatafolder,
            environmentoptions,
            environmentcreatedhandler,
        )
    } else {
        E_FAIL_HR
    }
}

#[no_mangle]
pub unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(
    browserexecutablefolder: PCWSTR,
    versioninfo: *mut PWSTR,
) -> HRESULT {
    type FnTy = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> HRESULT;
    if let Some(p) = get_proc(b"GetAvailableCoreWebView2BrowserVersionString\0") {
        let f: FnTy = std::mem::transmute(p);
        f(browserexecutablefolder, versioninfo)
    } else {
        E_FAIL_HR
    }
}

#[no_mangle]
pub unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionStringWithOptions(
    browserexecutablefolder: PCWSTR,
    environmentoptions: *mut c_void,
    versioninfo: *mut PWSTR,
) -> HRESULT {
    type FnTy = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut PWSTR) -> HRESULT;
    if let Some(p) = get_proc(b"GetAvailableCoreWebView2BrowserVersionStringWithOptions\0") {
        let f: FnTy = std::mem::transmute(p);
        f(browserexecutablefolder, environmentoptions, versioninfo)
    } else {
        E_FAIL_HR
    }
}
