//! Secondary WebViews start on demand. Creation runs off the UI thread, and
//! the first action waits until the page has registered its event handlers.
use crate::state::AppState;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, ICoreWebView2_3, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    },
    TrySuspendCompletedHandler,
};
use windows::core::Interface;

pub static SETTINGS: Slot = Slot::new("settings");
pub static OVERLAY: Slot = Slot::new("overlay");
pub static EDITOR: Slot = Slot::new("editor");
pub static SNOW: Slot = Slot::new("snow");

pub struct Slot {
    label: &'static str,
    // Never take this lock from the UI thread or the ready callback.
    lifecycle: AsyncMutex<()>,
    ready: Mutex<Option<oneshot::Sender<()>>>,
    revision: AtomicU64,
}

#[tauri::command]
pub fn auxiliary_ready(webview: tauri::Webview) -> Result<(), String> {
    let slot = match webview.label() {
        "settings" => &SETTINGS,
        "overlay" => &OVERLAY,
        "editor" => &EDITOR,
        "snow" => &SNOW,
        _ => return Err("Unexpected window".into()),
    };
    if let Some(sender) = slot.ready.lock().take() {
        let _ = sender.send(());
    }
    Ok(())
}

impl Slot {
    const fn new(label: &'static str) -> Self {
        Self {
            label,
            lifecycle: AsyncMutex::const_new(()),
            ready: Mutex::new(None),
            revision: AtomicU64::new(0),
        }
    }

    async fn create(&'static self, app: &AppHandle) -> Result<WebviewWindow, String> {
        let (tx, rx) = oneshot::channel();
        *self.ready.lock() = Some(tx);
        let handle = app.clone();
        let label = self.label;
        let built = tokio::task::spawn_blocking(move || {
            let config = handle
                .config()
                .app
                .windows
                .iter()
                .find(|config| config.label == label && !config.create)
                .ok_or(tauri::Error::WindowNotFound)?;
            WebviewWindowBuilder::from_config(&handle, config)?.build()
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
        let window = match built {
            Ok(window) => window,
            Err(err) => {
                self.ready.lock().take();
                return Err(format!("Could not create {label}: {err}"));
            }
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(12), rx).await,
            Ok(Ok(()))
        ) {
            self.ready.lock().take();
            self.destroy(app, &window).await;
            return Err(format!("The {label} page did not become ready. Try again."));
        }
        Ok(window)
    }

    // Hold the async guard through the UI action, including its visibility
    // change. A queued idle cleanup cannot destroy a window being reopened.
    pub async fn run(
        &'static self,
        app: &AppHandle,
        create: bool,
        action: impl FnOnce(&AppHandle, &WebviewWindow) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let _guard = self.lifecycle.lock().await;
        self.revision.fetch_add(1, Ordering::SeqCst);
        let (window, fresh) = match app.get_webview_window(self.label) {
            Some(window) => (window, false),
            None if create => (self.create(app).await?, true),
            None => return Ok(()),
        };
        let handle = app.clone();
        let (tx, rx) = oneshot::channel();
        app.run_on_main_thread(move || {
            if fresh && matches!(self.label, "overlay" | "snow") {
                let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
                crate::win::configure_floating_window(&window);
                let _ = window.set_ignore_cursor_events(true);
                let _ = window.set_focusable(false);
            }
            let _ = tx.send(action(&handle, &window));
        })
        .map_err(|e| e.to_string())?;
        rx.await
            .map_err(|_| format!("{} window closed during startup", self.label))?
    }

    pub fn release_when_idle(&'static self, app: &AppHandle, delay: Duration) {
        let revision = self.revision.fetch_add(1, Ordering::SeqCst) + 1;
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(delay).await;
            let _guard = self.lifecycle.lock().await;
            if self.revision.load(Ordering::SeqCst) != revision {
                return;
            }
            if let Some(window) = app.get_webview_window(self.label) {
                if matches!(window.is_visible(), Ok(false)) {
                    self.destroy(&app, &window).await;
                }
            }
        });
    }

    async fn destroy(&self, app: &AppHandle, window: &WebviewWindow) {
        if let Err(err) = window.destroy() {
            app.state::<AppState>()
                .log(&format!("Failed to release {}: {err}", self.label));
            return;
        }
        // Tauri posts Destroy asynchronously. Wait for both labels to be
        // unregistered before another caller can reuse this slot.
        let removed = async {
            while app.get_window(self.label).is_some() || app.get_webview(self.label).is_some() {
                tokio::time::sleep(Duration::from_millis(16)).await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(3), removed)
            .await
            .is_err()
        {
            app.state::<AppState>()
                .log(&format!("Slow window teardown: {}", self.label));
        }
    }
}

// ShowWindow changes the native parent, but the embedded browser has its
// own visibility flag. Stop painting both hidden pages. Only Settings can
// sleep completely: the main page still handles shortcuts and reminders.
pub fn set_page_activity(app: &AppHandle, label: &'static str, active: bool) {
    let Some(view) = app.get_webview(label) else {
        return;
    };
    let _ = view.with_webview(move |platform| unsafe {
        let controller = platform.controller();
        let _ = controller.SetIsVisible(active);
        let Ok(core) = controller.CoreWebView2() else {
            return;
        };
        if let Ok(memory) = core.cast::<ICoreWebView2_19>() {
            let _ = memory.SetMemoryUsageTargetLevel(if active {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            });
        }
        if label == "settings" {
            if let Ok(suspend) = core.cast::<ICoreWebView2_3>() {
                if active {
                    let _ = suspend.Resume();
                } else {
                    let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = suspend.TrySuspend(&done);
                }
            }
        }
    });
}
