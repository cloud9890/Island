//! Bounded, cached file search across configured user folders.
use crate::state::AppState;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::State;

struct Index {
    roots: Vec<PathBuf>,
    refreshed: Instant,
    entries: Arc<Vec<Value>>,
}
static INDEX: Lazy<Mutex<Option<Index>>> = Lazy::new(|| Mutex::new(None));

fn default_search_roots(state: &AppState) -> Vec<PathBuf> {
    let mut roots: Vec<_> = state
        .settings
        .lock()
        .palette_folders
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect();
    if roots.is_empty() {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            for sub in ["Desktop", "Documents", "Downloads"] {
                let p = PathBuf::from(&profile).join(sub);
                if p.is_dir() {
                    roots.push(p);
                }
            }
        }
    }
    roots
}

fn scan(dir: &Path, depth: usize, out: &mut Vec<Value>, deadline: Instant) {
    use std::os::windows::fs::MetadataExt;
    if depth == 0 || out.len() >= 10_000 || Instant::now() >= deadline {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 10_000 || Instant::now() >= deadline {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        out.push(json!({ "name": name, "path": path, "isDir": meta.is_dir() }));
        // Do not follow Windows junctions/symlinks into unbounded directory trees.
        if meta.is_dir() && meta.file_attributes() & 0x400 == 0 {
            scan(&path, depth - 1, out, deadline);
        }
    }
}

async fn indexed(roots: Vec<PathBuf>) -> Result<Arc<Vec<Value>>, String> {
    tokio::task::spawn_blocking(move || {
        // Serialize warming and searching so simultaneous queries reuse one scan.
        let mut cache = INDEX.lock();
        if let Some(index) = cache.as_ref() {
            if index.roots == roots && index.refreshed.elapsed() < Duration::from_secs(30) {
                return index.entries.clone();
            }
        }
        let mut entries = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        for root in &roots {
            scan(root, 3, &mut entries, deadline);
        }
        let entries = Arc::new(entries);
        *cache = Some(Index {
            roots,
            refreshed: Instant::now(),
            entries: entries.clone(),
        });
        entries
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn files_search(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<Value, String> {
    let query = query.unwrap_or_default().trim().to_lowercase();
    if query.is_empty() {
        return Ok(json!([]));
    }
    let entries = indexed(default_search_roots(&state)).await?;
    Ok(json!(entries
        .iter()
        .filter(|v| v["name"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .contains(&query))
        .take(30)
        .collect::<Vec<_>>()))
}

#[tauri::command]
pub async fn files_warm(state: State<'_, AppState>) -> Result<bool, String> {
    indexed(default_search_roots(&state)).await?;
    Ok(true)
}

#[tauri::command]
pub async fn files_held(
    state: State<'_, AppState>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    // The bundled wrapper sends no arguments. Limit that query to files on the shelf.
    let paths = paths.unwrap_or_else(|| {
        state
            .shelf_items()
            .into_iter()
            .filter(|item| item.exists && !item.is_dir)
            .map(|item| item.path)
            .collect()
    });
    tokio::task::spawn_blocking(move || {
        let mut held = Vec::new();
        for raw in paths {
            let path = Path::new(&raw);
            if !path.is_file() {
                continue;
            }
            let processes = crate::downloads::file_locked_by_processes(path);
            if !processes.is_empty() {
                held.push(json!({"path": raw, "processes": processes}));
            }
        }
        Value::Array(held)
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn changing_search_folders_replaces_warmed_results() {
        let root = std::env::temp_dir().join(AppState::gen_token());
        let other = root.join("second");
        std::fs::create_dir_all(&other).unwrap();
        let doc = root.join("report.txt");
        std::fs::write(&doc, "report").unwrap();
        let initial = indexed(vec![root.clone()]).await.unwrap();
        assert!(initial.iter().any(|entry| entry["name"] == "report.txt"));
        assert!(Arc::ptr_eq(
            &initial,
            &indexed(vec![root.clone()]).await.unwrap()
        ));
        assert!(indexed(vec![other.clone()]).await.unwrap().is_empty());
        std::fs::remove_file(doc).unwrap();
        std::fs::remove_dir(other).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
