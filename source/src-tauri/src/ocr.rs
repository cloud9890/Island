//! Module `src/ocr.rs` — Windows.Media.Ocr recognition for image files & screen captures.

use image::RgbaImage;
use serde_json::{json, Value};
use std::sync::Once;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CoIncrementMTAUsage, CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED,
};

struct ComInitGuard {
    should_uninit: bool,
}

impl ComInitGuard {
    fn init_mta() -> (Self, windows::core::HRESULT) {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        (Self { should_uninit: hr.is_ok() }, hr)
    }
}

impl Drop for ComInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn ensure_mta_usage() {
    static INIT: Once = Once::new();
    INIT.call_once(|| unsafe {
        if let Ok(cookie) = CoIncrementMTAUsage() {
            // Keep MTA usage active for the lifetime of the process.
            let _ = cookie;
        }
    });
}

fn create_ocr_engine() -> Result<OcrEngine, String> {
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }
    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        for lang in langs {
            if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                return Ok(engine);
            }
        }
    }
    Err("No Windows OCR language pack is installed".into())
}

fn composite_over_white(img: &RgbaImage) -> RgbaImage {
    let mut out = RgbaImage::new(img.width(), img.height());
    for (x, y, px) in img.enumerate_pixels() {
        let a = px[3] as u32;
        let (r, g, b) = if a == 255 {
            (px[0], px[1], px[2])
        } else if a == 0 {
            (255, 255, 255)
        } else {
            let inv = 255 - a;
            (
                ((px[0] as u32 * a + 255 * inv + 127) / 255) as u8,
                ((px[1] as u32 * a + 255 * inv + 127) / 255) as u8,
                ((px[2] as u32 * a + 255 * inv + 127) / 255) as u8,
            )
        };
        out.put_pixel(x, y, image::Rgba([r, g, b, 255]));
    }
    out
}

fn run_winrt_ocr_mta(img: &RgbaImage) -> Result<String, String> {
    if img.width() == 0 || img.height() == 0 {
        return Ok(String::new());
    }

    let engine = create_ocr_engine()?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(16);

    let mut working = composite_over_white(img);
    let (w, h) = working.dimensions();
    if w > max_dim || h > max_dim {
        let scale = (max_dim as f64 / w as f64).min(max_dim as f64 / h as f64);
        let nw = ((w as f64 * scale).round() as u32).clamp(1, max_dim);
        let nh = ((h as f64 * scale).round() as u32).clamp(1, max_dim);
        working = image::imageops::resize(&working, nw, nh, image::imageops::FilterType::Triangle);
    }

    let (w, h) = working.dimensions();
    if w < 16 || h < 16 {
        let cw = w.max(32).min(max_dim);
        let ch = h.max(32).min(max_dim);
        let mut canvas = RgbaImage::from_pixel(cw, ch, image::Rgba([255, 255, 255, 255]));
        let ox = ((cw - w) / 2) as i64;
        let oy = ((ch - h) / 2) as i64;
        image::imageops::overlay(&mut canvas, &working, ox, oy);
        working = canvas;
    }

    let (w, h) = working.dimensions();
    let raw = working.as_raw();
    let mut bgra = Vec::with_capacity(raw.len());
    for px in raw.chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }

    let buf = CryptographicBuffer::CreateFromByteArray(&bgra).map_err(|e| e.to_string())?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buf,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
        BitmapAlphaMode::Premultiplied,
    )
    .map_err(|e| e.to_string())?;

    let op = engine.RecognizeAsync(&bitmap).map_err(|e| e.to_string())?;
    let result = op.join().map_err(|e| e.to_string())?;
    let lines = result.Lines().map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for line in lines {
        let t = line.Text().map_err(|e| e.to_string())?.to_string();
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
    Ok(out.join("\n"))
}

pub fn run_winrt_ocr_on_rgba(img: &RgbaImage) -> Result<String, String> {
    if img.width() == 0 || img.height() == 0 {
        return Ok(String::new());
    }
    ensure_mta_usage();
    let (_guard, hr) = ComInitGuard::init_mta();
    if hr == RPC_E_CHANGED_MODE {
        return std::thread::scope(|s| {
            s.spawn(|| {
                let (_worker_guard, _) = ComInitGuard::init_mta();
                run_winrt_ocr_mta(img)
            })
            .join()
            .map_err(|_| "OCR worker thread panicked".to_string())?
        });
    }
    run_winrt_ocr_mta(img)
}

pub fn run_winrt_ocr_on_file(path: &str) -> Result<String, String> {
    let dyn_img = image::open(path).map_err(|e| format!("Failed to open image '{}': {}", path, e))?;
    let rgba = dyn_img.to_rgba8();
    run_winrt_ocr_on_rgba(&rgba)
}

#[tauri::command]
pub async fn ocr(path: Option<String>) -> Result<Value, String> {
    let p = path.ok_or("missing path")?;
    let text = tokio::task::spawn_blocking(move || run_winrt_ocr_on_file(&p))
        .await
        .map_err(|e| e.to_string())??;
    Ok(json!({ "text": text }))
}

#[tauri::command]
pub async fn ocr_file(path: Option<String>) -> Result<String, String> {
    let p = path.ok_or("missing path")?;
    tokio::task::spawn_blocking(move || run_winrt_ocr_on_file(&p))
        .await
        .map_err(|e| e.to_string())?
}
