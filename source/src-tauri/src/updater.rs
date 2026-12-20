//! Settings updates. A configured signed channel takes precedence. Otherwise
//! check public GitHub releases over HTTPS without credentials.
use crate::state::AppState;
use semver::Version;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://api.github.com/repos/cloud9890/Island/releases";
// Settings can be destroyed and recreated while a request is running.
#[derive(Clone, serde::Serialize)]
struct UpdateState {
    revision: u64,
    release: Option<Value>,
    phase: &'static str,
    progress: u64,
    file: Option<String>,
    error: Option<String>,
}

static STATUS: parking_lot::Mutex<UpdateState> = parking_lot::const_mutex(UpdateState {
    revision: 0,
    release: None,
    phase: "idle",
    progress: 0,
    file: None,
    error: None,
});

fn publish(app: &AppHandle, edit: impl FnOnce(&mut UpdateState)) {
    let snapshot = {
        let mut state = STATUS.lock();
        edit(&mut state);
        state.revision += 1;
        state.clone()
    };
    let _ = app.emit_to("settings", "update:status", snapshot);
}

#[tauri::command]
pub fn update_status() -> Value {
    let state = STATUS.lock().clone();
    json!(state)
}

static CHECK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static INSTALLING: AtomicBool = AtomicBool::new(false);
struct InstallGuard;
impl InstallGuard {
    fn acquire() -> Result<Self, String> {
        INSTALLING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| Self)
            .map_err(|_| "An update is already in progress".to_owned())
    }
}

impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALLING.store(false, Ordering::SeqCst);
    }
}

fn configured_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let endpoint = option_env!("ISLAND_UPDATE_ENDPOINT").filter(|v| !v.trim().is_empty());
    let key = option_env!("ISLAND_UPDATE_PUBLIC_KEY").filter(|v| !v.trim().is_empty());
    let (Some(endpoint), Some(key)) = (endpoint, key) else {
        return Err("The signed update channel requires both an endpoint and a public key.".into());
    };
    let url = url::Url::parse(endpoint).map_err(|e| e.to_string())?;
    if url.scheme() != "https" {
        return Err("The update endpoint must use HTTPS".into());
    }
    app.updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?
        .pubkey(key)
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    published_at: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    digest: Option<String>,
    state: String,
}

fn signed_channel() -> bool {
    [
        option_env!("ISLAND_UPDATE_ENDPOINT"),
        option_env!("ISLAND_UPDATE_PUBLIC_KEY"),
    ]
    .into_iter()
    .flatten()
    .any(|value| !value.trim().is_empty())
}

async fn github_get(
    path: &str,
    accept: &str,
    timeout: Duration,
) -> Result<reqwest::Response, String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("Island/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|_| "Could not initialize the update client.")?;
    let response = client
        .get(format!("{RELEASES}{path}"))
        .header(reqwest::header::ACCEPT, accept)
        .timeout(timeout)
        .send()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                "GitHub did not respond in time. Please retry."
            } else {
                "Could not reach GitHub. Check your connection and retry."
            }
        })?;
    match response.status().as_u16() {
        200 => Ok(response),
        403 | 429 => {
            Err("GitHub limited this request. Try again later or open GitHub releases.".into())
        }
        404 => Err("The release or download is unavailable. Check again later.".into()),
        _ => Err("GitHub could not complete the request. Please retry later.".into()),
    }
}

fn stable_version(release: &Release) -> Option<Version> {
    let tag = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name);
    let version = Version::parse(tag).ok()?;
    (!release.draft && !release.prerelease && version.pre.is_empty() && version.build.is_empty())
        .then_some(version)
}

fn checksum(asset: &Asset) -> Option<&str> {
    asset.digest.as_deref()?.strip_prefix("sha256:")
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
}

async fn latest() -> Result<(Version, Release), String> {
    let release = github_get(
        "/latest",
        "application/vnd.github+json",
        Duration::from_secs(20),
    )
    .await?
    .json::<Release>()
    .await
    .map_err(|_| "Invalid GitHub release metadata")?;
    let version = stable_version(&release).ok_or("No stable release is available")?;
    let current = Version::parse(CURRENT).map_err(|e| e.to_string())?;
    if version <= current || package(&release, &version).is_ok() {
        return Ok((version, release));
    }

    // Packages may be uploaded separately. Respect the maintainer's latest
    // tag as the ceiling, and never substitute an installer for a portable ZIP.
    let recent = github_get(
        "?per_page=30",
        "application/vnd.github+json",
        Duration::from_secs(20),
    )
    .await?
    .json::<Vec<Release>>()
    .await
    .map_err(|_| "Invalid GitHub release list")?;
    recent.into_iter().filter_map(|item| {
        let v = stable_version(&item)?;
        (v > current && v <= version && package(&item, &v).is_ok()).then_some((v, item))
    }).max_by(|a, b| a.0.cmp(&b.0)).ok_or_else(|| {
        let kind = if portable() { "portable ZIP" } else { "Windows installer" };
        format!("No newer {kind} with a SHA-256 checksum is available yet. Check again later.")
    })
}

fn portable() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.parent().map(|dir| {
                dir.join("portable.txt").is_file()
                    || dir.join(".portable").is_file()
                    || (dir.join("runtime-data").is_dir() && !AppState::is_installed_app_dir(dir))
            })
        })
        .unwrap_or(false)
}

fn package<'a>(release: &'a Release, version: &Version) -> Result<&'a Asset, String> {
    let suffix = if portable() {
        "Windows-x64-Portable.zip"
    } else {
        "Setup.exe"
    };
    let name = format!("Island-{version}-{suffix}");
    release
        .assets
        .iter()
        .find(|asset| {
            asset.name == name
                && asset.state == "uploaded"
                && checksum(asset).is_some()
                && (1..=256 * 1024 * 1024).contains(&asset.size)
        })
        .ok_or_else(|| "The Windows download is not available yet. Try again later.".into())
}

async fn fetch_update(app: &AppHandle) -> Result<Option<Value>, String> {
    if signed_channel() {
        return configured_updater(app)?
            .check()
            .await
            .map_err(|e| e.to_string())
            .map(|update| {
                update.map(|u| {
                    json!({
                        "version": u.version, "current":CURRENT, "body":u.body, "kind":"signed",
                        "date":u.date.map(|d| d.to_string())
                    })
                })
            });
    }
    let (version, release) = latest().await?;
    if version <= Version::parse(CURRENT).map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let asset = package(&release, &version)?;
    Ok(Some(json!({
        "version":version.to_string(), "current":CURRENT, "date":release.published_at,
        "kind":if asset.name.ends_with(".zip") {"portable"} else {"installer"},
        "size":asset.size, "name":asset.name, "digest":asset.digest, "body":release.body
    })))
}

async fn check(app: &AppHandle, automatic: bool) -> Result<Option<Value>, String> {
    let _serial = CHECK.lock().await;
    if INSTALLING.load(Ordering::SeqCst) {
        return Err("An update is already in progress".into());
    }
    if !automatic {
        publish(app, |state| {
            state.phase = "checking";
            state.error = None;
        });
    }
    let update = match fetch_update(app).await {
        Ok(info) => info,
        Err(message) => {
            if !automatic {
                publish(app, |state| {
                    state.phase = "error";
                    state.error = Some(message.clone());
                });
            }
            return Err(message);
        }
    };
    if automatic && !app.state::<AppState>().settings.lock().check_updates {
        return Ok(update);
    }
    let changed = STATUS.lock().release != update;
    if changed || !automatic {
        publish(app, |state| {
            if changed
                || state
                    .file
                    .as_deref()
                    .is_some_and(|path| !std::path::Path::new(path).is_file())
            {
                state.file = None;
            }
            state.phase = if state.file.is_some() {
                "saved"
            } else if update.is_some() {
                "available"
            } else {
                "current"
            };
            state.release = update.clone();
            state.error = None;
        });
        if automatic {
            if let Some(info) = &update {
                let _ = app.emit_to("island", "update:available", info);
            }
        }
    }
    Ok(update)
}

pub fn schedule_checks(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(25)).await;
        loop {
            if app.state::<AppState>().settings.lock().check_updates
                && !INSTALLING.load(Ordering::SeqCst)
            {
                // Only manual checks display connection errors.
                let _ = check(&app, true).await;
            }
            tokio::time::sleep(Duration::from_secs(6 * 60 * 60)).await;
        }
    });
}

#[tauri::command]
pub async fn update_check(app: AppHandle, cached: Option<bool>) -> Result<Option<Value>, String> {
    if cached.unwrap_or(false) {
        return Ok(STATUS.lock().release.clone());
    }
    check(&app, false).await
}

#[tauri::command]
pub async fn update_download(app: AppHandle, version: String) -> Result<String, String> {
    let _guard = InstallGuard::acquire()?;
    if signed_channel() {
        return Err("Use the configured signed installer.".into());
    }
    let _serial = CHECK.lock().await;
    publish(&app, |state| {
        state.phase = "downloading";
        state.progress = 0;
        state.file = None;
        state.error = None;
    });
    let result = download_version(&app, version).await;
    publish(&app, |state| match &result {
        Ok(file) => {
            state.phase = "saved";
            state.file = Some(file.clone());
            state.progress = 100;
        }
        Err(message) => {
            state.phase = "error";
            state.error = Some(message.clone());
        }
    });
    result
}

async fn download_version(app: &AppHandle, version: String) -> Result<String, String> {
    // Recheck the tag. The WebView never supplies URLs, asset IDs or paths.
    let (newest, release) = latest().await?;
    if newest.to_string() != version
        || newest <= Version::parse(CURRENT).map_err(|e| e.to_string())?
    {
        return Err("The release changed. Check for updates again.".into());
    }
    let asset = package(&release, &newest)?;
    // A maintainer may replace an asset without changing the tag. Require
    // another check before downloading a different file for the same version.
    let matches_selection = STATUS.lock().release.as_ref().is_some_and(|shown| {
        shown["version"] == version
            && shown["name"] == asset.name
            && shown["size"] == asset.size
            && shown["digest"].as_str() == asset.digest.as_deref()
    });
    if !matches_selection {
        return Err("The release changed. Check for updates again.".into());
    }
    tokio::time::timeout(Duration::from_secs(300), download(app, asset))
        .await
        .map_err(|_| "The download timed out. Please retry.".to_string())?
}

async fn download(app: &AppHandle, asset: &Asset) -> Result<String, String> {
    let expected = checksum(asset)
        .ok_or("No SHA-256 checksum is available for this release.")?;
    let dir = app.path().download_dir().map_err(|e| e.to_string())?;
    let path = dir.join(&asset.name);
    if path.try_exists().map_err(|_| "Cannot access Downloads")? {
        let existing = path.clone();
        let digest = expected.to_owned();
        let size = asset.size;
        let verified = tokio::task::spawn_blocking(move || -> std::io::Result<bool> {
            let meta = existing.symlink_metadata()?;
            if !meta.is_file() || meta.len() != size {
                return Ok(false);
            }
            let mut input = std::fs::File::open(existing)?.take(size + 1);
            let mut hash = Sha256::new();
            let count = std::io::copy(&mut input, &mut hash)?;
            Ok(count == size && format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&digest))
        })
        .await
        .map_err(|_| "File verification was interrupted.")?
        .map_err(|_| "Cannot verify the existing file in Downloads.")?;
        if verified {
            return Ok(path.to_string_lossy().into_owned());
        }
        return Err(
            "A different file with this name exists in Downloads. Move it before retrying.".into(),
        );
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".island-")
        .suffix(".part")
        .tempfile_in(&dir)
        .map_err(|_| "Cannot write to Downloads")?;
    let mut response = github_get(
        &format!("/assets/{}", asset.id),
        "application/octet-stream",
        Duration::from_secs(300),
    )
    .await?;
    if response
        .content_length()
        .is_some_and(|len| len != asset.size)
    {
        return Err("Unexpected download size".into());
    }
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    let mut percent = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Download interrupted. Check your connection and retry.")?
    {
        bytes += chunk.len() as u64;
        if bytes > asset.size {
            return Err("Unexpected download size".into());
        }
        hash.update(&chunk);
        temp.write_all(&chunk)
            .map_err(|_| "Cannot save update to Downloads")?;
        let next = bytes * 100 / asset.size;
        if next != percent {
            percent = next;
            publish(app, |state| state.progress = percent);
        }
    }
    if bytes != asset.size {
        return Err("Incomplete download. Check your connection and retry.".into());
    }
    if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
        return Err("Checksum mismatch. The download was discarded.".into());
    }
    temp.as_file()
        .sync_all()
        .map_err(|_| "Cannot finish saving the download")?;
    temp.persist_noclobber(&path).map_err(|err| {
        if err.error.kind() == std::io::ErrorKind::AlreadyExists {
            "A file with this name already exists in Downloads. Move it before retrying."
        } else {
            "Cannot save update to Downloads"
        }
    })?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn update_install(app: AppHandle, version: String) -> Result<bool, String> {
    let _guard = InstallGuard::acquire()?;
    let _serial = CHECK.lock().await;
    publish(&app, |state| {
        state.phase = "installing";
        state.error = None;
    });
    let result = install_signed(&app, version).await;
    publish(&app, |state| {
        state.phase = if result.is_ok() { "installed" } else { "error" };
        state.error = result.as_ref().err().cloned();
    });
    result
}

async fn install_signed(app: &AppHandle, version: String) -> Result<bool, String> {
    let state = app.state::<AppState>();
    if state.recording_active.load(Ordering::SeqCst) || state.dictate_active.load(Ordering::SeqCst)
    {
        return Err("Stop recording or dictation before installing.".into());
    }
    let update = configured_updater(app)?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("No update is available")?;
    if update.version != version {
        return Err("The release changed. Check for updates again.".into());
    }
    let mut downloaded = 0u64;
    update
        .download_and_install(
            |length, total| {
                downloaded += length as u64;
                let _ = app.emit(
                    "update:progress",
                    json!({ "downloaded": downloaded, "total": total }),
                );
            },
            || {},
        )
        .await
        .map_err(|e| {
            let _ = app.emit("update:progress", Value::Null);
            e.to_string()
        })?;
    Ok(true)
}
