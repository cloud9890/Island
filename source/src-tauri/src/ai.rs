//! Module `src/ai.rs` — OpenAI-compatible AI chat/prompt runner (SSE streaming + attachments + local/CLI) & Web AI controller.

use crate::attach::load_attachment_record;
use crate::state::AppState;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn web_ai_url(service: Option<&str>) -> &'static str {
    match service.unwrap_or("gemini") {
        "chatgpt" => "https://chatgpt.com/",
        "deepseek" => "https://chat.deepseek.com/",
        _ => "https://gemini.google.com/app",
    }
}

pub fn is_local_ai_url(base: &str) -> bool {
    let low = base.trim().to_ascii_lowercase();
    low.starts_with("http://localhost")
        || low.starts_with("https://localhost")
        || low.starts_with("http://127.0.0.1")
        || low.starts_with("https://127.0.0.1")
        || low.starts_with("cli:")
}

fn find_cli_in_path(name: &str) -> Option<String> {
    let out = std::process::Command::new("where.exe")
        .arg(name)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    // On Windows npm installs `claude` (sh) alongside `claude.cmd`: prefer `.exe` / `.cmd`
    for ext in [".exe", ".cmd", ".bat"] {
        if let Some(hit) = lines.iter().find(|l| l.to_ascii_lowercase().ends_with(ext)) {
            return Some((*hit).to_string());
        }
    }
    lines.first().map(|s| (*s).to_string())
}

async fn resolve_effective_backend(
    _state: &AppState,
    configured_base: &str,
    configured_model: &str,
    _key: &str,
) -> (String, String) {
    (
        configured_base.trim().to_string(),
        configured_model.trim().to_string(),
    )
}

fn format_ai_http_error(status: reqwest::StatusCode, raw: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        if let Some(msg) = v
            .pointer("/error/message")
            .or_else(|| v.get("message"))
            .and_then(|m| m.as_str())
        {
            if !msg.trim().is_empty() {
                return format!("HTTP {}: {}", status.as_u16(), msg.trim());
            }
        }
    }
    let clean = raw.trim();
    if clean.is_empty() {
        format!("AI request failed (HTTP {})", status.as_u16())
    } else {
        clean.chars().take(240).collect()
    }
}

fn build_client(proxy: &str) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder().timeout(std::time::Duration::from_secs(90));
    if !proxy.trim().is_empty() {
        if let Ok(p) = reqwest::Proxy::all(proxy.trim()) {
            b = b.proxy(p);
        }
    }
    b.build().map_err(|e| e.to_string())
}

fn expand_messages(state: &AppState, raw_msgs: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::with_capacity(raw_msgs.len());
    for m in raw_msgs {
        let role = m
            .get("role")
            .and_then(|v| v.as_str())
            .unwrap_or("user")
            .to_string();
        let text = m
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let att_ids: Vec<String> = m
            .get("attachments")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        if att_ids.is_empty() {
            out.push(json!({ "role": role, "content": text }));
            continue;
        }

        let mut text_blocks = Vec::new();
        if !text.trim().is_empty() {
            text_blocks.push(text.clone());
        }
        let mut image_urls = Vec::new();

        for id in &att_ids {
            if let Some(rec) = load_attachment_record(state, id) {
                let kind = rec.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let name = rec.get("name").and_then(|v| v.as_str()).unwrap_or("file");
                if kind == "image" {
                    if let Some(url) = rec
                        .get("dataUrl")
                        .or_else(|| rec.get("thumb"))
                        .and_then(|v| v.as_str())
                    {
                        image_urls.push(url.to_string());
                    }
                } else if let Some(doc_txt) = rec.get("text").and_then(|v| v.as_str()) {
                    text_blocks.push(format!("[File: {}]\n{}", name, doc_txt));
                }
            }
        }

        let combined_text = text_blocks.join("\n\n");
        if image_urls.is_empty() {
            out.push(json!({ "role": role, "content": combined_text }));
        } else {
            let mut parts = Vec::new();
            parts.push(json!({
                "type": "text",
                "text": if combined_text.is_empty() { "Describe the attached image(s)." } else { &combined_text }
            }));
            for url in image_urls {
                parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": url }
                }));
            }
            out.push(json!({ "role": role, "content": parts }));
        }
    }
    out
}

fn flatten_messages_for_cli(msgs: &[Value]) -> String {
    let mut parts = Vec::new();
    for m in msgs {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        let label = match role {
            "system" => "System",
            "assistant" => "Assistant",
            _ => "User",
        };
        let text = match m.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        if !text.trim().is_empty() {
            parts.push(format!("{}: {}", label, text.trim()));
        }
    }
    parts.join("\n\n")
}

fn build_cli_command(bin: &str) -> std::process::Command {
    let resolved = find_cli_in_path(bin).unwrap_or_else(|| bin.to_string());
    let low = resolved.to_ascii_lowercase();
    if low.ends_with(".cmd") || low.ends_with(".bat") {
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/C", &resolved]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    } else {
        let mut cmd = std::process::Command::new(&resolved);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
}

async fn run_cli_chat(cli: &str, model: &str, prompt: &str) -> Result<String, String> {
    let cli_owned = cli.to_string();
    let model_owned = model.to_string();
    let prompt_owned = prompt.to_string();

    tokio::task::spawn_blocking(move || {
        let mut cmd = build_cli_command(&cli_owned);
        if cli_owned == "claude" {
            cmd.args(["-p", &prompt_owned, "--output-format", "text"]);
            if !model_owned.trim().is_empty() {
                cmd.args(["--model", model_owned.trim()]);
            }
        } else {
            cmd.args(["exec", &prompt_owned]);
            if !model_owned.trim().is_empty() {
                cmd.args(["--model", model_owned.trim()]);
            }
        }
        let out = cmd.output().map_err(|e| {
            format!(
                "{} CLI failed to start ({}). Install it or add an AI API key in Settings → AI",
                cli_owned, e
            )
        })?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() {
            return Err(if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("{} exited with status {}", cli_owned, out.status)
            });
        }
        Ok(if stdout.is_empty() { stderr } else { stdout })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ai_key_set(state: State<'_, AppState>, key: Option<String>) -> Result<bool, String> {
    let raw = key.unwrap_or_default();
    let trimmed = raw.trim();
    state.kv_set("ai_api_key", trimmed)?;
    Ok(!trimmed.is_empty())
}

#[tauri::command]
pub async fn ai_key_status(state: State<'_, AppState>) -> Result<bool, String> {
    let base = state.settings.lock().ai_base_url.clone();
    let key = state.kv_get("ai_api_key").unwrap_or_default();
    if is_local_ai_url(&base) {
        return Ok(true);
    }
    Ok(!base.trim().is_empty() && !key.trim().is_empty())
}

#[tauri::command]
pub async fn ai_models(state: State<'_, AppState>) -> Result<Value, String> {
    let (base, model, proxy) = {
        let s = state.settings.lock();
        (s.ai_base_url.clone(), s.ai_model.clone(), s.ai_proxy.clone())
    };
    let key = state.kv_get("ai_api_key").unwrap_or_default();
    let (eff_base, _) = resolve_effective_backend(&state, &base, &model, &key).await;

    if eff_base == "cli:claude" {
        return Ok(json!(["sonnet", "opus", "haiku"]));
    }
    if eff_base == "cli:codex" {
        return Ok(json!(["o3", "o4-mini", "gpt-4.1"]));
    }
    if eff_base.is_empty() {
        return Err("Select or enter an API provider first".into());
    }
    if key.trim().is_empty() && !is_local_ai_url(&eff_base) {
        return Err("Save an API key in Settings → AI first".into());
    }
    let client = build_client(&proxy)?;
    let url = format!("{}/models", eff_base.trim_end_matches('/'));
    let mut req = client.get(url);
    if !key.trim().is_empty() {
        req = req.bearer_auth(key.trim());
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let raw = resp.text().await.unwrap_or_default();
        return Err(format_ai_http_error(status, &raw));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let models: Vec<String> = body
        .get("data")
        .or_else(|| body.get("models"))
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    x.get("id")
                        .or_else(|| x.get("name"))
                        .and_then(|id| id.as_str())
                        .map(|s| s.strip_prefix("models/").unwrap_or(s).to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!(models))
}

#[tauri::command]
pub async fn ai_test(state: State<'_, AppState>) -> Result<String, String> {
    let (base, model, proxy) = {
        let s = state.settings.lock();
        (s.ai_base_url.clone(), s.ai_model.clone(), s.ai_proxy.clone())
    };
    let key = state.kv_get("ai_api_key").unwrap_or_default();
    let (eff_base, eff_model) = resolve_effective_backend(&state, &base, &model, &key).await;

    if eff_base.is_empty() {
        return Err("Select an AI provider and save your API key in Settings → AI".into());
    }
    if let Some(cli) = eff_base.strip_prefix("cli:") {
        let cli_bin = cli.trim().to_string();
        let ver = tokio::task::spawn_blocking(move || {
            let out = build_cli_command(&cli_bin)
                .arg("--version")
                .output()
                .map_err(|e| format!("{} CLI not found ({})", cli_bin, e))?;
            if !out.status.success() {
                return Err(format!("{} exited with {}", cli_bin, out.status));
            }
            Ok::<_, String>(String::from_utf8_lossy(&out.stdout).trim().to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        return Ok(if ver.is_empty() {
            format!("{} ready", cli)
        } else {
            ver
        });
    }
    if key.trim().is_empty() && !is_local_ai_url(&eff_base) {
        return Err("Add an API key in Settings → AI first".into());
    }
    if eff_model.is_empty() {
        return Err("Enter or select an AI model first".into());
    }
    let client = build_client(&proxy)?;
    let url = format!("{}/chat/completions", eff_base.trim_end_matches('/'));
    let mut req = client.post(url);
    if !key.trim().is_empty() {
        req = req.bearer_auth(key.trim());
    }
    let resp = req
        .json(&json!({
            "model": eff_model,
            "messages": [{"role": "user", "content": "Reply with OK"}],
            "max_tokens": 8
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let txt = resp.text().await.unwrap_or_default();
        return Err(format_ai_http_error(status, &txt));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let reply = body
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    Ok(match reply {
        Some(r) => format!("{} ({})", eff_model, r.chars().take(40).collect::<String>()),
        None => eff_model,
    })
}

#[tauri::command]
pub async fn ai_run(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<Value>,
    system: Option<String>,
    prompt: Option<String>,
) -> Result<Value, String> {
    let mut msgs = Vec::new();
    if let Some(sys) = system.filter(|s| !s.trim().is_empty()) {
        msgs.push(json!({ "role": "system", "content": sys }));
    }
    msgs.push(json!({ "role": "user", "content": prompt.unwrap_or_default() }));
    ai_chat(app, state, id, Some(msgs)).await
}

#[tauri::command]
pub async fn ai_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<Value>,
    messages: Option<Vec<Value>>,
) -> Result<Value, String> {
    let req_id = id.unwrap_or_else(|| json!(AppState::gen_token()));
    let cancel_key = req_id.to_string();
    let cancel = Arc::new(AtomicBool::new(false));
    state.ai_cancels.lock().insert(cancel_key.clone(), cancel.clone());

    let (base, model, proxy) = {
        let s = state.settings.lock();
        (s.ai_base_url.clone(), s.ai_model.clone(), s.ai_proxy.clone())
    };
    let key = state.kv_get("ai_api_key").unwrap_or_default();
    let (eff_base, eff_model) = resolve_effective_backend(&state, &base, &model, &key).await;
    let expanded = expand_messages(&state, messages.unwrap_or_default());

    if let Some(cli) = eff_base.strip_prefix("cli:") {
        let prompt = flatten_messages_for_cli(&expanded);
        let res = run_cli_chat(cli.trim(), &eff_model, &prompt).await;
        state.ai_cancels.lock().remove(&cancel_key);
        if cancel.load(Ordering::SeqCst) {
            let _ = app.emit("ai:done", req_id.clone());
            return Ok(json!({ "id": req_id, "cancelled": true }));
        }
        return match res {
            Ok(text) => {
                let _ = app.emit("ai:chunk", json!({ "id": req_id, "text": text }));
                let _ = app.emit("ai:done", req_id.clone());
                Ok(json!({ "id": req_id, "text": text }))
            }
            Err(err) => {
                let _ = app.emit("ai:error", json!({ "id": req_id, "message": err }));
                Err(err)
            }
        };
    }

    if eff_base.is_empty() || (key.trim().is_empty() && !is_local_ai_url(&eff_base)) {
        state.ai_cancels.lock().remove(&cancel_key);
        let msg = "Configure your AI provider, model, and API key in Settings → AI (or pick Gemini, DeepSeek, or ChatGPT above).";
        let _ = app.emit("ai:error", json!({ "id": req_id, "message": msg }));
        return Err(msg.into());
    }
    if eff_model.is_empty() {
        state.ai_cancels.lock().remove(&cancel_key);
        let msg = "Select or enter an AI model in Settings → AI.";
        let _ = app.emit("ai:error", json!({ "id": req_id, "message": msg }));
        return Err(msg.into());
    }

    let client = match build_client(&proxy) {
        Ok(c) => c,
        Err(e) => {
            state.ai_cancels.lock().remove(&cancel_key);
            let _ = app.emit("ai:error", json!({ "id": req_id, "message": e }));
            return Err(e);
        }
    };
    let url = format!("{}/chat/completions", eff_base.trim_end_matches('/'));
    let mut req = client.post(url);
    if !key.trim().is_empty() {
        req = req.bearer_auth(key);
    }
    let resp = req
        .json(&json!({
            "model": eff_model,
            "messages": expanded,
            "stream": true
        }))
        .send()
        .await;

    let mut r = match resp {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            state.ai_cancels.lock().remove(&cancel_key);
            let st = r.status();
            let raw = r.text().await.unwrap_or_default();
            let err = format_ai_http_error(st, &raw);
            let _ = app.emit("ai:error", json!({ "id": req_id, "message": err }));
            return Err(err);
        }
        Err(e) => {
            state.ai_cancels.lock().remove(&cancel_key);
            let msg = e.to_string();
            let _ = app.emit("ai:error", json!({ "id": req_id, "message": msg }));
            return Err(msg);
        }
    };

    let content_type = r
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if content_type.contains("application/json") && !content_type.contains("event-stream") {
        let body: Value = match r.json().await {
            Ok(b) => b,
            Err(e) => {
                state.ai_cancels.lock().remove(&cancel_key);
                let msg = e.to_string();
                let _ = app.emit("ai:error", json!({ "id": req_id, "message": msg }));
                return Err(msg);
            }
        };
        state.ai_cancels.lock().remove(&cancel_key);
        let text = body
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let _ = app.emit("ai:chunk", json!({ "id": req_id, "text": text }));
        let _ = app.emit("ai:done", req_id.clone());
        return Ok(json!({ "id": req_id, "text": text }));
    }

    let mut full_text = String::new();
    let mut sse_lines = crate::sse::Lines::default();
    'stream: loop {
        if cancel.load(Ordering::SeqCst) {
            state.ai_cancels.lock().remove(&cancel_key);
            let _ = app.emit("ai:done", req_id.clone());
            return Ok(json!({ "id": req_id, "cancelled": true }));
        }
        let next_chunk = tokio::select! {
            chunk = r.chunk() => chunk,
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => continue,
        };
        match next_chunk {
            Ok(Some(bytes)) => {
                let lines = match sse_lines.push(&bytes) {
                    Ok(lines) => lines,
                    Err(message) => {
                        state.ai_cancels.lock().remove(&cancel_key);
                        let _ = app.emit("ai:error", json!({ "id": req_id, "message": message }));
                        return Err(message);
                    }
                };
                for line in lines {
                    if let Some(data) = line.strip_prefix("data:") {
                        let payload = data.trim();
                        if payload == "[DONE]" { break 'stream; }
                        if payload.is_empty() {
                            continue;
                        }
                        if let Ok(j) = serde_json::from_str::<Value>(payload) {
                            if let Some(delta) = j
                                .pointer("/choices/0/delta/content")
                                .or_else(|| j.pointer("/choices/0/message/content"))
                                .and_then(|v| v.as_str())
                            {
                                if !delta.is_empty() {
                                    full_text.push_str(delta);
                                    let _ = app.emit("ai:chunk", json!({ "id": req_id, "text": delta }));
                                }
                            }
                        }
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                state.ai_cancels.lock().remove(&cancel_key);
                let msg = e.to_string();
                let _ = app.emit("ai:error", json!({ "id": req_id, "message": msg }));
                return Err(msg);
            }
        }
    }

    state.ai_cancels.lock().remove(&cancel_key);
    let _ = app.emit("ai:done", req_id.clone());
    Ok(json!({ "id": req_id, "text": full_text }))
}

#[tauri::command]
pub async fn ai_cancel(state: State<'_, AppState>, id: Option<Value>) -> Result<bool, String> {
    if let Some(req_id) = id {
        let cancel_key = req_id.to_string();
        if let Some(flag) = state.ai_cancels.lock().get(&cancel_key) {
            flag.store(true, Ordering::SeqCst);
        }
    }
    Ok(true)
}

#[tauri::command]
pub async fn chat_get(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!(state.kv_get("chat_history").unwrap_or_else(|| "[]".into())))
}

#[tauri::command]
pub async fn chat_set(state: State<'_, AppState>, json: Option<String>) -> Result<bool, String> {
    if let Some(j) = json {
        state.kv_set("chat_history", &j)?;
    }
    Ok(true)
}

pub fn hide_embedded_webai_on_main(app: &AppHandle) {
    let apply_now = move |app_c: &AppHandle| {
        if let Some(wv) = app_c.get_webview("webai-embed") {
            let _ = wv.hide();
        }
    };
    if crate::hotkeys::is_main_thread() {
        apply_now(app);
    } else {
        let app_c = app.clone();
        let _ = app.run_on_main_thread(move || apply_now(&app_c));
    }
}

#[tauri::command]
pub async fn web_ai_open(app: AppHandle, service: Option<String>) -> Result<bool, String> {
    let svc = service.unwrap_or_else(|| "gemini".into());
    let _ = app.emit("webai:open", svc);
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_embed(
    app: AppHandle,
    state: State<'_, AppState>,
    service: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
    focus: Option<bool>,
    _word: Option<u64>,
) -> Result<bool, String> {
    let svc = service.unwrap_or_else(|| "gemini".into());
    let url_str = web_ai_url(Some(&svc));
    let parsed: tauri::Url = url_str.parse().map_err(|e: url::ParseError| e.to_string())?;
    let zoom = (state.settings.lock().scale / 100.0).clamp(0.8, 2.0);
    let lx = x.unwrap_or(16.0).max(0.0) * zoom;
    let ly = y.unwrap_or(72.0).max(0.0) * zoom;
    let lw = width.unwrap_or(460.0).max(120.0) * zoom;
    let lh = height.unwrap_or(420.0).max(120.0) * zoom;
    let want_focus = focus.unwrap_or(false);

    let embed_now = move |app_c: &AppHandle| -> bool {
        let mut ok = false;
        if let Some(island) = app_c.get_webview_window("island") {
            let prev_svc = app_c
                .try_state::<AppState>()
                .and_then(|st| st.kv_get("webai_embed_service"));
            if let Some(wv) = app_c.get_webview("webai-embed") {
                if prev_svc.as_deref() != Some(svc.as_str()) {
                    let _ = wv.navigate(parsed.clone());
                }
                let _ = wv.set_bounds(tauri::Rect {
                    position: tauri::Position::Logical(tauri::LogicalPosition::new(lx, ly)),
                    size: tauri::Size::Logical(tauri::LogicalSize::new(lw, lh)),
                });
                let _ = wv.show();
                if want_focus {
                    crate::win::take_island_focus(app_c);
                    let _ = wv.set_focus();
                }
                ok = true;
            } else {
                let builder = tauri::webview::WebviewBuilder::new(
                    "webai-embed",
                    tauri::WebviewUrl::External(parsed.clone()),
                );
                match island.as_ref().window().add_child(
                    builder,
                    tauri::LogicalPosition::new(lx, ly),
                    tauri::LogicalSize::new(lw, lh),
                ) {
                    Ok(wv) => {
                        if want_focus {
                            crate::win::take_island_focus(app_c);
                            let _ = wv.set_focus();
                        }
                        ok = true;
                    }
                    Err(e) => {
                        if let Some(st) = app_c.try_state::<AppState>() {
                            st.log(&format!("web_ai_embed add_child failed: {}", e));
                        }
                    }
                }
            }
            if ok {
                if let Some(st) = app_c.try_state::<AppState>() {
                    let _ = st.kv_set("webai_embed_service", &svc);
                }
            }
        }
        ok
    };

    let embedded = if crate::hotkeys::is_main_thread() {
        embed_now(&app)
    } else {
        let (tx, rx) = std::sync::mpsc::channel();
        let app_c = app.clone();
        if app
            .run_on_main_thread(move || {
                let ok = embed_now(&app_c);
                let _ = tx.send(ok);
            })
            .is_ok()
        {
            rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or(false)
        } else {
            false
        }
    };
    let _ = app.emit("webai:active", embedded);
    Ok(embedded)
}

#[tauri::command]
pub async fn web_ai_hide(app: AppHandle, _word: Option<u64>) -> Result<bool, String> {
    hide_embedded_webai_on_main(&app);
    let _ = app.emit("webai:active", false);
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_browser(service: Option<String>) -> Result<bool, String> {
    let url = web_ai_url(service.as_deref());
    let _ = crate::commands::shell_open(url);
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_permissions_reset(app: AppHandle, _service: Option<String>) -> Result<bool, String> {
    let app_c = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(wv) = app_c.get_webview("webai-embed") {
            let _ = wv.clear_all_browsing_data();
        }
        if let Some(w) = app_c.get_webview_window("webai") {
            let _ = w.clear_all_browsing_data();
        }
    });
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_window(app: AppHandle, service: Option<String>) -> Result<bool, String> {
    let svc = service.unwrap_or_else(|| "gemini".into());
    let url = web_ai_url(Some(&svc));
    let parsed: tauri::Url = url.parse().map_err(|e: url::ParseError| e.to_string())?;
    let _ = web_ai_hide(app.clone(), None).await;
    let svc_emit = svc.clone();

    let app_c = app.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = app.run_on_main_thread(move || {
        let ok = if let Some(w) = app_c.get_webview_window("webai") {
            let _ = w.navigate(parsed.clone());
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            true
        } else {
            tauri::WebviewWindowBuilder::new(&app_c, "webai", tauri::WebviewUrl::External(parsed))
                .title("Island Web AI")
                .inner_size(520.0, 740.0)
                .build()
                .is_ok()
        };
        let _ = tx.send(ok);
    });
    let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
    let _ = app.emit("webai:popped", svc_emit);
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_window_show(app: AppHandle) -> Result<bool, String> {
    let app_c = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app_c.get_webview_window("webai") {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    });
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_window_close(app: AppHandle) -> Result<bool, String> {
    let app_c = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app_c.get_webview_window("webai") {
            let _ = w.close();
        }
    });
    let _ = app.emit("webai:popped", Value::Null);
    Ok(true)
}

#[tauri::command]
pub async fn web_ai_popped(app: AppHandle) -> Result<bool, String> {
    Ok(app.get_webview_window("webai").is_some())
}
