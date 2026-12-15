//! Module `src/linkicon.rs` — Launcher URL favicon fetcher & native Windows Shell HICON -> PNG extractor.

use base64::Engine;
use image::ImageEncoder;
use serde_json::{json, Value};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

static ICON_TX: std::sync::OnceLock<
    std::sync::mpsc::Sender<(String, std::sync::mpsc::Sender<Option<String>>)>,
> = std::sync::OnceLock::new();

fn run_shell_icon_on_persistent_sta(clean: &str) -> Option<String> {
    let tx = ICON_TX.get_or_init(|| {
        let (tx, rx) =
            std::sync::mpsc::channel::<(String, std::sync::mpsc::Sender<Option<String>>)>();
        std::thread::Builder::new()
            .name("island-shell-icon-sta".into())
            .spawn(move || unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                );
                while let Ok((path, reply)) = rx.recv() {
                    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                    let mut sfi = SHFILEINFOW::default();
                    let mut res = SHGetFileInfoW(
                        PCWSTR(wide.as_ptr()),
                        windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
                        Some(&mut sfi),
                        std::mem::size_of::<SHFILEINFOW>() as u32,
                        SHGFI_ICON | SHGFI_LARGEICON,
                    );
                    if res == 0 || sfi.hIcon.0.is_null() {
                        res = SHGetFileInfoW(
                            PCWSTR(wide.as_ptr()),
                            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
                            Some(&mut sfi),
                            std::mem::size_of::<SHFILEINFOW>() as u32,
                            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
                        );
                    }
                    let png = if res != 0 && !sfi.hIcon.0.is_null() {
                        let out = hicon_to_png_data_url(sfi.hIcon);
                        let _ = DestroyIcon(sfi.hIcon);
                        out
                    } else {
                        None
                    };
                    let _ = reply.send(png);
                }
            })
            .expect("spawn shell icon sta thread");
        tx
    });
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    if tx.send((clean.to_string(), reply_tx)).is_err() {
        return None;
    }
    reply_rx.recv().ok().flatten()
}

pub fn extract_shell_icon_data_url(raw_path: &str) -> Option<String> {
    let clean = raw_path.trim().trim_matches('"');
    if clean.is_empty() || clean.starts_with("http://") || clean.starts_with("https://") {
        return None;
    }
    run_shell_icon_on_persistent_sta(clean)
}

unsafe fn hicon_to_png_data_url(hicon: HICON) -> Option<String> {
    let mut ii = ICONINFO::default();
    if GetIconInfo(hicon, &mut ii).is_err() {
        return None;
    }
    let bmp_handle: HBITMAP = if !ii.hbmColor.0.is_null() {
        ii.hbmColor
    } else {
        ii.hbmMask
    };
    let mut bm = BITMAP::default();
    let got = GetObjectW(
        HGDIOBJ(bmp_handle.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut _ as *mut _),
    );
    let w = bm.bmWidth.max(0) as u32;
    let h = bm.bmHeight.max(0) as u32;
    let result = if got > 0 && w > 0 && h > 0 && w <= 512 && h <= 512 {
        let screen_dc = GetDC(None);
        let mem_dc: HDC = CreateCompatibleDC(Some(screen_dc));
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            mem_dc,
            bmp_handle,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bi,
            DIB_RGB_COLORS,
        );
        let mut has_alpha = false;
        for chunk in pixels.chunks_exact_mut(4) {
            chunk.swap(0, 2); // BGRA -> RGBA
            if chunk[3] != 0 {
                has_alpha = true;
            }
        }
        // If legacy 24-bit icon without alpha channel, derive alpha from AND mask
        if lines > 0 && !has_alpha && !ii.hbmMask.0.is_null() && !ii.hbmColor.0.is_null() {
            let mut mask_px = vec![0u8; (w * h * 4) as usize];
            if GetDIBits(
                mem_dc,
                ii.hbmMask,
                0,
                h,
                Some(mask_px.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            ) > 0
            {
                for (px, mk) in pixels.chunks_exact_mut(4).zip(mask_px.chunks_exact(4)) {
                    px[3] = if mk[0] > 128 && px[0] == 0 && px[1] == 0 && px[2] == 0 {
                        0
                    } else if mk[0] > 128 {
                        0
                    } else {
                        255
                    };
                }
            }
        } else if lines > 0 && !has_alpha {
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }

        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if lines > 0 {
            let mut png_bytes = Vec::new();
            let enc = image::codecs::png::PngEncoder::new(&mut png_bytes);
            if enc
                .write_image(&pixels, w, h, image::ExtendedColorType::Rgba8)
                .is_ok()
            {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
                Some(format!("data:image/png;base64,{}", b64))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    if !ii.hbmColor.0.is_null() {
        let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
    }
    if !ii.hbmMask.0.is_null() {
        let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
    }
    result
}

pub async fn fetch_favicon_data_url(raw: &str) -> Result<Option<String>, String> {
    let parsed = url::Url::parse(raw).map_err(|e| e.to_string())?;
    let origin = parsed.origin().ascii_serialization();
    let favicon_url = format!("{}/favicon.ico", origin);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(&favicon_url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let mime = if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else if bytes.starts_with(b"<svg") {
        "image/svg+xml"
    } else {
        "image/x-icon"
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Some(format!("data:{};base64,{}", mime, b64)))
}

#[tauri::command]
pub async fn launcher_link_icon(link: Option<String>) -> Result<Value, String> {
    let raw = link.unwrap_or_default().trim().to_string();
    if raw.is_empty() {
        return Ok(Value::Null);
    }
    Ok(match fetch_favicon_data_url(&raw).await? {
        Some(url) => json!(url),
        None => Value::Null,
    })
}
