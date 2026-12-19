//! Module `src/agents.rs` — AI coding agent terminal hooks (Claude Code, Codex, OpenCode),
//! local hook IPC server, live session tracking, and interactive Island permission/question cards.

use crate::state::AppState;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const CLAUDE_EVENTS: &[&str] = &[
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Notification",
    "Stop",
    "SessionStart",
    "SessionEnd",
];
const CODEX_EVENTS: &[&str] = &["PreToolUse", "PostToolUse", "PermissionRequest", "Stop"];

#[derive(Clone)]
struct AgentSession {
    id: String,
    agent: String,
    state: String,
    project: Option<String>,
    message: Option<String>,
    updated_at: u64,
}

static SESSIONS: Lazy<Mutex<HashMap<String, AgentSession>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static PENDING_ASKS: Lazy<Mutex<HashMap<String, mpsc::Sender<(String, Option<Value>)>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn current_exe_str() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "Island.exe".into())
}

fn norm_exe_path(s: &str) -> String {
    s.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn cli_on_path(bin: &str) -> bool {
    std::process::Command::new("where.exe")
        .arg(bin)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn is_island_hook_cmd(cmd: &str, args: Option<&Vec<Value>>) -> bool {
    let low = cmd.to_ascii_lowercase();
    if low.contains("--agent-hook") || low.contains("\\isle.exe") || low.ends_with("isle.exe") {
        return true;
    }
    if let Some(a) = args {
        return a.iter().any(|v| v.as_str() == Some("--agent-hook"));
    }
    false
}

fn strip_args_executable_token(cmd: &str) -> String {
    let trimmed = cmd.trim();
    if let Some(after_q) = trimmed.strip_prefix('"') {
        if let Some(end_q) = after_q.find('"') {
            return after_q[..end_q].to_string();
        }
    }
    if let Some(idx) = trimmed.to_ascii_lowercase().find(" --agent-hook") {
        return trimmed[..idx].trim().trim_matches('"').to_string();
    }
    trimmed.trim_matches('"').to_string()
}

fn inspect_hook_file(path: &Path, expected_exe: &str) -> &'static str {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return "off";
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return "off";
    };
    let Some(hooks) = val.get("hooks").and_then(|v| v.as_object()) else {
        return "off";
    };
    let exp_norm = norm_exe_path(expected_exe);
    let mut found_any = false;
    let mut all_match = true;
    for arr in hooks.values() {
        let Some(entries) = arr.as_array() else {
            continue;
        };
        for entry in entries {
            let Some(inner) = entry.get("hooks").and_then(|v| v.as_array()) else {
                continue;
            };
            for h in inner {
                let cmd = h.get("command").and_then(|v| v.as_str()).unwrap_or("");
                let args = h.get("args").and_then(|v| v.as_array());
                if is_island_hook_cmd(cmd, args) {
                    found_any = true;
                    let exe_part = strip_args_executable_token(cmd);
                    if norm_exe_path(&exe_part) != exp_norm {
                        all_match = false;
                    }
                }
            }
        }
    }
    if !found_any {
        "off"
    } else if all_match {
        "on"
    } else {
        "old"
    }
}

fn inspect_opencode_plugin(path: &Path, expected_exe: &str) -> &'static str {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return "off";
    };
    if !raw.contains("--agent-hook") {
        return "off";
    }
    let exp_escaped = expected_exe.replace('\\', "\\\\");
    if raw.contains(&exp_escaped) || raw.contains(expected_exe) {
        "on"
    } else {
        "old"
    }
}

pub fn detect_connections_with_home(home: &Path, expected_exe: &str) -> Value {
    let claude_dir = home.join(".claude");
    let codex_dir = home.join(".codex");
    let opencode_dir = home.join(".config").join("opencode");

    let claude_installed = claude_dir.exists() || cli_on_path("claude");
    let codex_installed = codex_dir.exists() || cli_on_path("codex");
    let opencode_installed = opencode_dir.exists() || cli_on_path("opencode");

    let claude_state = if !claude_installed {
        "missing"
    } else {
        inspect_hook_file(&claude_dir.join("settings.json"), expected_exe)
    };
    let codex_state = if !codex_installed {
        "missing"
    } else {
        inspect_hook_file(&codex_dir.join("hooks.json"), expected_exe)
    };
    let opencode_state = if !opencode_installed {
        "missing"
    } else {
        inspect_opencode_plugin(&opencode_dir.join("plugins").join("island.js"), expected_exe)
    };

    json!({
        "claude": claude_state,
        "codex": codex_state,
        "opencode": opencode_state
    })
}

fn backup_once(path: &Path) {
    if path.is_file() {
        let bak = PathBuf::from(format!("{}.island.bak", path.display()));
        if !bak.exists() {
            let _ = std::fs::copy(path, bak);
        }
    }
}

pub fn patch_claude_settings(path: &Path, exe_path: &str, enable: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    backup_once(path);
    let mut root: Value = if path.is_file() {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| format!("Invalid JSON in {}: {}", path.display(), e))?
    } else {
        json!({})
    };
    let Some(root_obj) = root.as_object_mut() else {
        return Err("Expected JSON object in Claude settings".into());
    };
    let hooks_val = root_obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Default::default()));
    let Some(hooks_obj) = hooks_val.as_object_mut() else {
        return Err("Expected hooks object in Claude settings".into());
    };

    for &ev in CLAUDE_EVENTS {
        let mut filtered: Vec<Value> = hooks_obj
            .get(ev)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut matcher_entry| {
                if let Some(arr) = matcher_entry.get_mut("hooks").and_then(|v| v.as_array_mut()) {
                    arr.retain(|h| {
                        let cmd = h.get("command").and_then(|v| v.as_str()).unwrap_or("");
                        let args = h.get("args").and_then(|v| v.as_array());
                        !is_island_hook_cmd(cmd, args)
                    });
                    if arr.is_empty() {
                        return None;
                    }
                }
                Some(matcher_entry)
            })
            .collect();

        if enable {
            let mut hook_obj = json!({
                "type": "command",
                "command": exe_path,
                "args": ["--agent-hook", "claude"]
            });
            if ev == "PermissionRequest" || ev == "PreToolUse" {
                hook_obj
                    .as_object_mut()
                    .unwrap()
                    .insert("timeout".into(), json!(600));
            }
            filtered.push(json!({ "hooks": [hook_obj] }));
        }
        if filtered.is_empty() {
            hooks_obj.remove(ev);
        } else {
            hooks_obj.insert(ev.into(), Value::Array(filtered));
        }
    }

    if hooks_obj.is_empty() {
        root_obj.remove("hooks");
    }
    let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    std::fs::write(path, pretty).map_err(|e| e.to_string())
}

pub fn patch_codex_hooks(path: &Path, exe_path: &str, enable: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    backup_once(path);
    let mut root: Value = if path.is_file() {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| format!("Invalid JSON in {}: {}", path.display(), e))?
    } else {
        json!({})
    };
    let Some(root_obj) = root.as_object_mut() else {
        return Err("Expected JSON object in Codex hooks.json".into());
    };
    let hooks_val = root_obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Default::default()));
    let Some(hooks_obj) = hooks_val.as_object_mut() else {
        return Err("Expected hooks object in Codex hooks.json".into());
    };

    for &ev in CODEX_EVENTS {
        let mut filtered: Vec<Value> = hooks_obj
            .get(ev)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut matcher_entry| {
                if let Some(arr) = matcher_entry.get_mut("hooks").and_then(|v| v.as_array_mut()) {
                    arr.retain(|h| {
                        let cmd = h.get("command").and_then(|v| v.as_str()).unwrap_or("");
                        let args = h.get("args").and_then(|v| v.as_array());
                        !is_island_hook_cmd(cmd, args)
                    });
                    if arr.is_empty() {
                        return None;
                    }
                }
                Some(matcher_entry)
            })
            .collect();

        if enable {
            let cmd = if exe_path.contains(' ') {
                format!("\"{}\" --agent-hook codex", exe_path)
            } else {
                format!("{} --agent-hook codex", exe_path)
            };
            let mut hook_obj = json!({
                "type": "command",
                "command": cmd
            });
            if ev == "PermissionRequest" {
                hook_obj
                    .as_object_mut()
                    .unwrap()
                    .insert("timeout".into(), json!(600));
            }
            filtered.push(json!({ "hooks": [hook_obj] }));
        }
        if filtered.is_empty() {
            hooks_obj.remove(ev);
        } else {
            hooks_obj.insert(ev.into(), Value::Array(filtered));
        }
    }

    let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    std::fs::write(path, pretty).map_err(|e| e.to_string())
}

pub fn patch_opencode_plugin(path: &Path, exe_path: &str, enable: bool) -> Result<(), String> {
    if !enable {
        if path.is_file() {
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let exe_js = exe_path.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        r#"// Island OpenCode plugin — auto-managed by Island
import {{ spawn }} from "node:child_process";

const ISLAND_EXE = "{exe}";

function notifyIsland(payload) {{
  try {{
    const child = spawn(ISLAND_EXE, ["--agent-hook", "opencode"], {{
      stdio: ["pipe", "ignore", "ignore"],
      windowsHide: true,
    }});
    child.on("error", () => {{}});
    child.stdin?.end(JSON.stringify(payload));
  }} catch {{}}
}}

export default async ({{ directory }}) => ({{
  event: async ({{ event }}) => {{
    if (!event || !event.type) return;
    if (event.type === "session.status" || event.type === "session.idle" || event.type === "session.error") {{
      notifyIsland({{
        hook_event_name: event.type === "session.idle" ? "Stop" : "PreToolUse",
        session_id: event.properties?.sessionID || directory || "opencode",
        cwd: directory,
        message: event.type === "session.error" ? "Session error" : undefined
      }});
    }}
  }}
}});
"#,
        exe = exe_js
    );
    std::fs::write(path, script).map_err(|e| e.to_string())
}

fn snapshot_sessions() -> Value {
    let cutoff_done = now_ms().saturating_sub(30_000);
    let cutoff_idle = now_ms().saturating_sub(20 * 60_000);
    let mut map = SESSIONS.lock();
    map.retain(|_, s| {
        if s.state == "done" {
            s.updated_at >= cutoff_done
        } else {
            s.updated_at >= cutoff_idle
        }
    });
    let mut list: Vec<Value> = map
        .values()
        .map(|s| {
            json!({
                "id": s.id,
                "agent": s.agent,
                "state": s.state,
                "project": s.project,
                "message": s.message,
                "updatedAt": s.updated_at
            })
        })
        .collect();
    list.sort_by_key(|v| std::cmp::Reverse(v.get("updatedAt").and_then(|x| x.as_u64()).unwrap_or(0)));
    Value::Array(list)
}

fn summarize_tool_detail(tool: &str, input: &Value) -> (String, String) {
    let note = match tool {
        "Bash" | "PowerShell" | "shell" | "exec_command" | "local_shell" => "Run command".into(),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => "Edit file".into(),
        "Read" => "Read file".into(),
        "WebFetch" => "Open URL".into(),
        "WebSearch" => "Web search".into(),
        _ => tool.to_string(),
    };
    let detail = input
        .get("command")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("path"))
        .or_else(|| input.get("url"))
        .or_else(|| input.get("query"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tool.to_string());
    (note, detail)
}

fn handle_hook_event(app: &AppHandle, agent: &str, payload: Value) -> Option<Value> {
    let ev = payload
        .get("hook_event_name")
        .or_else(|| payload.get("event"))
        .and_then(|v| v.as_str())
        .unwrap_or("PreToolUse");
    let session_id = payload
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or("default")
        .to_string();
    let project = payload
        .get("cwd")
        .and_then(|v| v.as_str())
        .and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
        .map(|s| s.to_string());
    let tool = payload
        .get("tool_name")
        .or_else(|| payload.get("tool"))
        .and_then(|v| v.as_str())
        .unwrap_or("Tool")
        .to_string();
    let tool_input = payload.get("tool_input").cloned().unwrap_or_else(|| json!({}));

    let (agents_status_on, agents_ask_on) = app
        .try_state::<AppState>()
        .map(|st| {
            let s = st.settings.lock();
            (s.agents_status, s.agents_ask)
        })
        .unwrap_or((true, true));

    let session_key = format!("{}:{}", agent, session_id);
    let ts = now_ms();

    match ev {
        "SessionEnd" => {
            SESSIONS.lock().remove(&session_key);
            let _ = app.emit("agents:update", snapshot_sessions());
            None
        }
        "Stop" => {
            let msg = payload
                .get("stop_hook_active")
                .and_then(|v| v.as_bool())
                .and_then(|_| None::<String>)
                .or_else(|| {
                    payload
                        .get("message")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                })
                .filter(|s| !s.is_empty());
            SESSIONS.lock().insert(
                session_key,
                AgentSession {
                    id: session_id,
                    agent: agent.to_string(),
                    state: "done".into(),
                    project: project.clone(),
                    message: msg.clone(),
                    updated_at: ts,
                },
            );
            let _ = app.emit("agents:update", snapshot_sessions());
            if agents_status_on {
                let _ = app.emit(
                    "agents:card",
                    json!({
                        "agent": agent,
                        "state": "done",
                        "project": project,
                        "message": msg
                    }),
                );
            }
            None
        }
        "Notification" => {
            let msg = payload
                .get("message")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            SESSIONS.lock().insert(
                session_key,
                AgentSession {
                    id: session_id,
                    agent: agent.to_string(),
                    state: "waiting".into(),
                    project: project.clone(),
                    message: msg.clone(),
                    updated_at: ts,
                },
            );
            let _ = app.emit("agents:update", snapshot_sessions());
            if agents_status_on {
                let _ = app.emit(
                    "agents:card",
                    json!({
                        "agent": agent,
                        "state": "waiting",
                        "project": project,
                        "message": msg
                    }),
                );
            }
            None
        }
        "PermissionRequest" => {
            SESSIONS.lock().insert(
                session_key.clone(),
                AgentSession {
                    id: session_id.clone(),
                    agent: agent.to_string(),
                    state: "waiting".into(),
                    project: project.clone(),
                    message: None,
                    updated_at: ts,
                },
            );
            let _ = app.emit("agents:update", snapshot_sessions());
            if !agents_ask_on {
                return None;
            }
            let ask_id = format!("ask-{}-{}", ts, AppState::gen_token());
            let (note, detail) = summarize_tool_detail(&tool, &tool_input);
            let (tx, rx) = mpsc::channel();
            PENDING_ASKS.lock().insert(ask_id.clone(), tx);

            let _ = app.emit(
                "agents:ask",
                json!({
                    "id": ask_id,
                    "agent": agent,
                    "kind": "permission",
                    "tool": tool,
                    "note": note,
                    "detail": detail,
                    "project": project,
                    "until": ts + 120_000
                }),
            );

            let decision = rx.recv_timeout(Duration::from_secs(120)).ok();
            PENDING_ASKS.lock().remove(&ask_id);
            let _ = app.emit("agents:ask-done", ask_id);

            if let Some(s) = SESSIONS.lock().get_mut(&session_key) {
                s.state = "working".into();
                s.updated_at = now_ms();
            }
            let _ = app.emit("agents:update", snapshot_sessions());

            match decision {
                Some((verdict, _)) if verdict == "allow" => Some(json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PermissionRequest",
                        "decision": { "behavior": "allow" }
                    }
                })),
                Some((verdict, _)) if verdict == "deny" => Some(json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PermissionRequest",
                        "decision": { "behavior": "deny", "message": "Denied from Notch Island" }
                    }
                })),
                _ => None,
            }
        }
        "PreToolUse" if tool == "AskUserQuestion" && agents_ask_on => {
            let questions = tool_input
                .get("questions")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if questions.is_empty() {
                return None;
            }
            let ask_id = format!("q-{}-{}", ts, AppState::gen_token());
            let (tx, rx) = mpsc::channel();
            PENDING_ASKS.lock().insert(ask_id.clone(), tx);
            SESSIONS.lock().insert(
                session_key.clone(),
                AgentSession {
                    id: session_id,
                    agent: agent.to_string(),
                    state: "waiting".into(),
                    project: project.clone(),
                    message: None,
                    updated_at: ts,
                },
            );
            let _ = app.emit("agents:update", snapshot_sessions());
            let _ = app.emit(
                "agents:ask",
                json!({
                    "id": ask_id,
                    "agent": agent,
                    "kind": "question",
                    "questions": questions,
                    "project": project,
                    "until": ts + 120_000
                }),
            );

            let resp = rx.recv_timeout(Duration::from_secs(120)).ok();
            PENDING_ASKS.lock().remove(&ask_id);
            let _ = app.emit("agents:ask-done", ask_id);

            match resp {
                Some((verdict, Some(answers))) if verdict == "answer" => {
                    let mut updated = tool_input;
                    if let Some(obj) = updated.as_object_mut() {
                        obj.insert("answers".into(), answers);
                    }
                    Some(json!({
                        "hookSpecificOutput": {
                            "hookEventName": "PreToolUse",
                            "permissionDecision": "allow",
                            "updatedInput": updated
                        }
                    }))
                }
                _ => None,
            }
        }
        _ => {
            SESSIONS.lock().insert(
                session_key,
                AgentSession {
                    id: session_id,
                    agent: agent.to_string(),
                    state: "working".into(),
                    project,
                    message: Some(tool),
                    updated_at: ts,
                },
            );
            let _ = app.emit("agents:update", snapshot_sessions());
            None
        }
    }
}

fn hook_discovery_paths(app: Option<&AppHandle>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(a) = app {
        if let Some(st) = a.try_state::<AppState>() {
            paths.push(st.data_dir.join("agent_hook.json"));
        }
    } else {
        paths.push(AppState::resolve_data_dir().join("agent_hook.json"));
    }
    // Portable and installed instances publish only to their own data directory.
    paths
}

pub fn start_agent_hook_server(app: &AppHandle) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let token = AppState::gen_token();
    let info = json!({
        "port": addr.port(),
        "token": token,
        "pid": std::process::id()
    })
    .to_string();
    for p in hook_discovery_paths(Some(app)) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, &info);
    }

    let app_c = app.clone();
    std::thread::Builder::new()
        .name("island-agent-hooks".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let app_h = app_c.clone();
                let tok = token.clone();
                std::thread::spawn(move || {
                    serve_hook_conn(app_h, tok, stream);
                });
            }
        })
        .ok();
}

fn serve_hook_conn(app: AppHandle, expected_token: String, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut header_lines = Vec::new();
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.to_ascii_lowercase().strip_prefix("content-length:") {
            content_len = rest.trim().parse::<usize>().unwrap_or(0);
        }
        header_lines.push(trimmed.to_string());
    }
    if content_len > 2 * 1024 * 1024 {
        return;
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body).is_err() {
        return;
    }
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        return;
    };
    if req.get("token").and_then(|v| v.as_str()) != Some(expected_token.as_str()) {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let agent = req
        .get("agent")
        .and_then(|v| v.as_str())
        .unwrap_or("claude")
        .to_string();
    let payload = req.get("payload").cloned().unwrap_or_else(|| json!({}));
    let reply = handle_hook_event(&app, &agent, payload);
    let reply_bytes = match reply {
        Some(v) => v.to_string().into_bytes(),
        None => Vec::new(),
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply_bytes.len()
    );
    let _ = stream.write_all(head.as_bytes());
    if !reply_bytes.is_empty() {
        let _ = stream.write_all(&reply_bytes);
    }
    let _ = stream.flush();
}

pub fn run_agent_hook_cli(agent: &str) -> i32 {
    let mut stdin_raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin_raw);
    let payload: Value = if stdin_raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&stdin_raw).unwrap_or_else(|_| json!({ "raw": stdin_raw }))
    };

    let mut endpoint: Option<(u16, String)> = None;
    for p in hook_discovery_paths(None) {
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let (Some(port), Some(tok)) = (
                    v.get("port").and_then(|x| x.as_u64()),
                    v.get("token").and_then(|x| x.as_str()),
                ) {
                    endpoint = Some((port as u16, tok.to_string()));
                    break;
                }
            }
        }
    }
    let Some((port, token)) = endpoint else {
        return 0;
    };
    let addr: SocketAddr = format!("127.0.0.1:{}", port).parse().unwrap();
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else {
        return 0;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(125)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let req_body = json!({
        "token": token,
        "agent": agent,
        "payload": payload
    })
    .to_string();
    let http_req = format!(
        "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        req_body.len(),
        req_body
    );
    if stream.write_all(http_req.as_bytes()).is_err() {
        return 0;
    }
    let _ = stream.flush();

    let mut resp_raw = Vec::new();
    let _ = stream.read_to_end(&mut resp_raw);
    if let Some(pos) = resp_raw.windows(4).position(|w| w == b"\r\n\r\n") {
        let body = &resp_raw[pos + 4..];
        if !body.is_empty() {
            let _ = std::io::stdout().write_all(body);
            let _ = std::io::stdout().flush();
        }
    }
    0
}

#[tauri::command]
pub async fn agents_now() -> Result<Value, String> {
    Ok(snapshot_sessions())
}

#[tauri::command]
pub async fn agents_connections() -> Result<Value, String> {
    let home = user_home();
    let exe = current_exe_str();
    tokio::task::spawn_blocking(move || detect_connections_with_home(&home, &exe))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn agents_connect(
    app: AppHandle,
    state: State<'_, AppState>,
    agent: Option<String>,
    on: Option<bool>,
    _beside: Option<bool>,
) -> Result<Value, String> {
    let id = agent.unwrap_or_default();
    let enable = on.unwrap_or(true);
    let home = user_home();
    let exe = current_exe_str();

    let id_c = id.clone();
    let home_c = home.clone();
    let exe_c = exe.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        match id_c.as_str() {
            "claude" => patch_claude_settings(&home_c.join(".claude").join("settings.json"), &exe_c, enable),
            "codex" => patch_codex_hooks(&home_c.join(".codex").join("hooks.json"), &exe_c, enable),
            "opencode" => patch_opencode_plugin(
                &home_c.join(".config").join("opencode").join("plugins").join("island.js"),
                &exe_c,
                enable,
            ),
            other => Err(format!("Unknown agent '{}'", other)),
        }
    })
    .await
    .map_err(|e| e.to_string())??;

    state.log(&format!("agents_connect: {} -> {}", id, enable));
    let conns = detect_connections_with_home(&home, &exe);
    let _ = app.emit("agents:connections", conns.clone());
    Ok(conns)
}

#[tauri::command]
pub async fn agents_answer(
    app: AppHandle,
    id: Option<String>,
    verdict: Option<String>,
    answers: Option<Value>,
) -> Result<bool, String> {
    if let Some(ask_id) = id {
        if let Some(tx) = PENDING_ASKS.lock().remove(&ask_id) {
            let _ = tx.send((verdict.unwrap_or_else(|| "terminal".into()), answers));
        }
        let _ = app.emit("agents:ask-done", ask_id);
    }
    Ok(true)
}
