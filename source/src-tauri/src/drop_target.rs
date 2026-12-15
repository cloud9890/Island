//! Module `src/drop_target.rs` — File shelf (`shelf_*`) management backed by `AppState`.

use crate::state::{AppState, ShelfItem};
use base64::Engine;
use serde_json::{json, Value};
use std::path::Path;
use tauri::{AppHandle, Emitter, State};

fn build_shelf_preview(p: &Path, is_dir: bool) -> Option<String> {
    if !is_dir {
        if let Some(ext) = p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()) {
            if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif") {
                if p.metadata().map(|m| m.len() <= 12 * 1024 * 1024).unwrap_or(false) {
                    if let Ok(img) = image::open(p) {
                        let thumb = img.thumbnail(160, 160);
                        let mut buf = std::io::Cursor::new(Vec::new());
                        if thumb.write_to(&mut buf, image::ImageFormat::Png).is_ok() {
                            return Some(format!(
                                "data:image/png;base64,{}",
                                base64::engine::general_purpose::STANDARD.encode(buf.into_inner())
                            ));
                        }
                    }
                }
            }
        }
    }
    crate::linkicon::extract_shell_icon_data_url(&p.to_string_lossy())
}

pub fn make_shelf_item(raw: &str, from_phone: bool) -> ShelfItem {
    let p = Path::new(raw);
    let is_dir = p.is_dir();
    let exists = p.exists();
    let size = if exists && !is_dir {
        p.metadata().map(|m| m.len()).unwrap_or(0)
    } else {
        0
    };
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(raw)
        .to_string();
    let icon = if exists {
        build_shelf_preview(p, is_dir)
    } else {
        None
    };
    ShelfItem {
        id: AppState::gen_token(),
        path: raw.to_string(),
        name,
        is_dir,
        exists,
        size,
        icon,
        added: AppState::now_ms(),
        from_phone,
    }
}

#[tauri::command]
pub async fn shelf_list(state: State<'_, AppState>) -> Result<Value, String> {
    let _guard = state.shelf_writes.lock();
    let mut items = state.shelf_items();
    let mut changed = false;
    for it in &mut items {
        let p = Path::new(&it.path);
        let ex = p.exists();
        if it.exists != ex {
            it.exists = ex;
            changed = true;
        }
        if ex && !it.is_dir && it.size == 0 {
            if let Ok(m) = p.metadata() {
                it.size = m.len();
                changed = true;
            }
        }
        if ex && it.icon.is_none() {
            it.icon = build_shelf_preview(p, it.is_dir);
            if it.icon.is_some() {
                changed = true;
            }
        }
    }
    if changed {
        let _ = state.save_shelf(&items);
    }
    Ok(json!(items))
}

#[tauri::command]
pub async fn shelf_add(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    let _guard = state.shelf_writes.lock();
    let mut items = state.shelf_items();
    for raw in paths.unwrap_or_default() {
        if items.iter().any(|x| x.path.eq_ignore_ascii_case(&raw)) {
            continue;
        }
        items.insert(0, make_shelf_item(&raw, false));
    }
    state.save_shelf(&items)?;
    let _ = app.emit("shelf:changed", json!(&items));
    Ok(json!(items))
}

#[tauri::command]
pub async fn shelf_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<Value, String> {
    let target = id.unwrap_or_default();
    let _guard = state.shelf_writes.lock();
    let mut items = state.shelf_items();
    items.retain(|x| x.id != target);
    state.save_shelf(&items)?;
    let _ = app.emit("shelf:changed", json!(&items));
    Ok(json!(items))
}

#[tauri::command]
pub async fn shelf_clear(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let _guard = state.shelf_writes.lock();
    state.save_shelf(&[])?;
    let _ = app.emit("shelf:changed", json!([]));
    Ok(json!([]))
}
