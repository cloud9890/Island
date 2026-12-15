//! Module `src/attach.rs` — Native file picker, attachment extraction/thumbnailing, and cleanup.

use crate::state::AppState;
use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::State;

const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 24_000;

fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

pub fn load_attachment_record(state: &AppState, id: &str) -> Option<Value> {
    let clean = sanitize_id(id);
    if clean.is_empty() {
        return None;
    }
    let path = state.attachments_dir.join(format!("{}.json", clean));
    let txt = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&txt).ok()
}

fn persist_attachment_record(state: &AppState, record: &Value) -> Result<(), String> {
    let id = record
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("missing id")?;
    let path = state.attachments_dir.join(format!("{}.json", sanitize_id(id)));
    let body = serde_json::to_string(record).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())
}

fn make_image_thumb(bytes: &[u8]) -> Option<String> {
    let img = image::load_from_memory(bytes).ok()?;
    let thumb = img.thumbnail(180, 140);
    let mut buf = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut buf);
    use image::ImageEncoder as _;
    enc.write_image(
        thumb.to_rgba8().as_raw(),
        thumb.width(),
        thumb.height(),
        image::ExtendedColorType::Rgba8,
    )
    .ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&buf)
    ))
}

fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
}

fn build_record_from_bytes(
    state: &AppState,
    name: &str,
    ext: &str,
    bytes: &[u8],
    src_path: Option<&Path>,
) -> Result<(Value, Value), String> {
    let size = bytes.len() as u64;
    if size > MAX_FILE_BYTES {
        return Err(format!("{}: file is larger than 16 MB", name));
    }
    let id = format!("att_{}", AppState::gen_token());

    if is_image_ext(ext) {
        let mime = match ext {
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            _ => "image/png",
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        let data_url = format!("data:{};base64,{}", mime, b64);
        let thumb = make_image_thumb(bytes).unwrap_or_else(|| data_url.clone());
        let record = json!({
            "id": id,
            "name": name,
            "kind": "image",
            "size": size,
            "chars": 1500,
            "truncated": false,
            "thumb": thumb,
            "dataUrl": data_url
        });
        let client_item = json!({
            "id": record["id"],
            "name": name,
            "kind": "image",
            "size": size,
            "chars": 1500,
            "truncated": false,
            "thumb": record["thumb"]
        });
        persist_attachment_record(state, &record)?;
        return Ok((record, client_item));
    }

    let raw_text = if ext == "pdf" {
        if let Some(p) = src_path {
            pdf_extract::extract_text(p).unwrap_or_default()
        } else {
            let tmp = state.attachments_dir.join(format!("{}_tmp.pdf", id));
            let _ = std::fs::write(&tmp, bytes);
            let txt = pdf_extract::extract_text(&tmp).unwrap_or_default();
            let _ = std::fs::remove_file(&tmp);
            txt
        }
    } else {
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => {
                if bytes.iter().filter(|&&b| b == 0).count() > bytes.len() / 20 {
                    return Err(format!("{}: unsupported binary file", name));
                }
                String::from_utf8_lossy(bytes).to_string()
            }
        }
    };

    let total_chars = raw_text.chars().count();
    let truncated = total_chars > MAX_TEXT_CHARS;
    let snippet: String = raw_text.chars().take(MAX_TEXT_CHARS).collect();
    let snippet_chars = snippet.chars().count();

    let record = json!({
        "id": id,
        "name": name,
        "kind": "text",
        "size": size,
        "chars": snippet_chars,
        "truncated": truncated,
        "text": snippet
    });
    persist_attachment_record(state, &record)?;
    Ok((record.clone(), record))
}

fn process_file_path(state: &AppState, path: &Path) -> Result<Value, String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {}", name, e))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("{}: file is larger than 16 MB", name));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {}", name, e))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let (_rec, client) = build_record_from_bytes(state, &name, &ext, &bytes, Some(path))?;
    Ok(client)
}

fn pick_files_native_dialog() -> Result<Vec<PathBuf>, String> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
        FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
    };

    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<Vec<PathBuf>, String> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
                .map_err(|e| e.to_string())?;
            let opts = dialog.GetOptions().map_err(|e| e.to_string())?;
            dialog
                .SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
                .map_err(|e| e.to_string())?;
            if dialog.Show(None).is_err() {
                return Ok(Vec::new());
            }
            let items = dialog.GetResults().map_err(|e| e.to_string())?;
            let count = items.GetCount().map_err(|e| e.to_string())?;
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                if let Ok(item) = items.GetItemAt(i) {
                    if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                        if let Ok(s) = pwstr.to_string() {
                            if !s.trim().is_empty() {
                                out.push(PathBuf::from(s));
                            }
                        }
                        CoTaskMemFree(Some(pwstr.0 as *const _));
                    }
                }
            }
            Ok(out)
        })();
        if init_hr.is_ok() {
            CoUninitialize();
        }
        res
    }
}

pub fn decode_attach_data_payload(data: Option<Value>) -> Result<(Option<String>, Vec<u8>), String> {
    match data {
        None | Some(Value::Null) => Ok((None, Vec::new())),
        Some(Value::String(s)) => {
            if let Some(rest) = s.strip_prefix("data:") {
                let (header, b64) = rest.split_once(',').ok_or("Invalid data URL")?;
                let mime = header.split(';').next().map(|m| m.trim().to_string());
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .map_err(|e| e.to_string())?;
                Ok((mime, bytes))
            } else {
                Ok((None, s.into_bytes()))
            }
        }
        Some(Value::Array(arr)) => {
            let mut bytes = Vec::with_capacity(arr.len());
            for v in arr {
                let b = v.as_u64().ok_or("Invalid byte array")?;
                bytes.push(b as u8);
            }
            Ok((None, bytes))
        }
        Some(_) => Err("Unsupported attachment data format".into()),
    }
}

pub fn collect_attachment_items(state: &AppState, paths: &[PathBuf]) -> Value {
    let mut items = Vec::new();
    let mut errors = Vec::new();
    for p in paths {
        match process_file_path(state, p) {
            Ok(item) => items.push(item),
            Err(err) => errors.push(err),
        }
    }
    json!({ "items": items, "errors": errors })
}

#[tauri::command]
pub async fn attach_pick(state: State<'_, AppState>) -> Result<Value, String> {
    let picked = tokio::task::spawn_blocking(pick_files_native_dialog)
        .await
        .map_err(|e| e.to_string())??;
    Ok(collect_attachment_items(&state, &picked))
}

#[tauri::command]
pub async fn attach_paths(
    state: State<'_, AppState>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    let list: Vec<PathBuf> = paths
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    Ok(collect_attachment_items(&state, &list))
}

#[tauri::command]
pub async fn attach_data(
    state: State<'_, AppState>,
    name: Option<String>,
    data: Option<Value>,
) -> Result<Value, String> {
    let (mime, bytes) = decode_attach_data_payload(data)?;
    let fallback_ext = match mime.as_deref() {
        Some("image/jpeg") => "jpg",
        Some("image/webp") => "webp",
        Some("image/gif") => "gif",
        Some("image/png") => "png",
        _ => "bin",
    };
    let raw_name = name.unwrap_or_else(|| format!("paste_{}.{}", AppState::now_ms(), fallback_ext));
    let safe_name = Path::new(&raw_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment.bin")
        .to_string();
    let ext = Path::new(&safe_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_ext.to_string());
    let (_rec, client) = build_record_from_bytes(&state, &safe_name, &ext, &bytes, None)?;
    Ok(client)
}

#[tauri::command]
pub async fn attachments_prune(
    state: State<'_, AppState>,
    keep: Option<Vec<String>>,
) -> Result<usize, String> {
    let keep_set: std::collections::HashSet<String> = keep
        .unwrap_or_default()
        .into_iter()
        .map(|id| sanitize_id(&id))
        .filter(|id| !id.is_empty())
        .collect();
    let mut removed = 0usize;
    if let Ok(rd) = std::fs::read_dir(&state.attachments_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .map(sanitize_id)
                .unwrap_or_default();
            if !keep_set.contains(&stem) && std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}
