//! Module `src/obs.rs` — OBS Studio WebSocket v5 status client & authentication.

use crate::state::AppState;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use tungstenite::Message;

pub fn compute_obs_auth(password: &str, salt: &str, challenge: &str) -> String {
    let mut h1 = Sha256::new();
    h1.update(password.as_bytes());
    h1.update(salt.as_bytes());
    let secret = base64::engine::general_purpose::STANDARD.encode(h1.finalize());

    let mut h2 = Sha256::new();
    h2.update(secret.as_bytes());
    h2.update(challenge.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(h2.finalize())
}

pub fn query_obs_status(port: u16, password: &str) -> Value {
    let disconnected = json!({ "connected": false, "recording": false, "streaming": false, "paused": false });
    let Ok(addr) = format!("127.0.0.1:{}", port).parse() else {
        return disconnected;
    };
    let Ok(stream) = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(250)) else {
        return disconnected;
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(400)));

    let url = format!("ws://127.0.0.1:{}", port);
    let Ok((mut ws, _)) = tungstenite::client(&url, stream) else {
        return disconnected;
    };

    // Read Hello (op: 0)
    let Ok(Message::Text(hello_txt)) = ws.read() else {
        let _ = ws.close(None);
        return disconnected;
    };
    let Ok(hello) = serde_json::from_str::<Value>(&hello_txt) else {
        let _ = ws.close(None);
        return disconnected;
    };

    let mut identify_d = json!({ "rpcVersion": 1 });
    if let Some(auth_obj) = hello.pointer("/d/authentication") {
        let challenge = auth_obj.get("challenge").and_then(|v| v.as_str()).unwrap_or("");
        let salt = auth_obj.get("salt").and_then(|v| v.as_str()).unwrap_or("");
        if !challenge.is_empty() && !salt.is_empty() {
            if password.is_empty() {
                let _ = ws.close(None);
                return disconnected;
            }
            identify_d["authentication"] = json!(compute_obs_auth(password, salt, challenge));
        }
    }

    if ws
        .send(Message::Text(json!({ "op": 1, "d": identify_d }).to_string().into()))
        .is_err()
    {
        return disconnected;
    }

    // Read Identified (op: 2)
    let mut identified = false;
    for _ in 0..3 {
        if let Ok(Message::Text(msg)) = ws.read() {
            if let Ok(v) = serde_json::from_str::<Value>(&msg) {
                if v.get("op").and_then(|o| o.as_u64()) == Some(2) {
                    identified = true;
                    break;
                }
            }
        } else {
            break;
        }
    }
    if !identified {
        let _ = ws.close(None);
        return disconnected;
    }

    // Request GetRecordStatus & GetStreamStatus (op: 6)
    let _ = ws.send(Message::Text(
        json!({ "op": 6, "d": { "requestType": "GetRecordStatus", "requestId": "r1" } })
            .to_string()
            .into(),
    ));
    let _ = ws.send(Message::Text(
        json!({ "op": 6, "d": { "requestType": "GetStreamStatus", "requestId": "r2" } })
            .to_string()
            .into(),
    ));

    let mut recording = false;
    let mut paused = false;
    let mut streaming = false;
    let mut got_rec = false;
    let mut got_str = false;

    for _ in 0..8 {
        if got_rec && got_str {
            break;
        }
        let Ok(Message::Text(msg)) = ws.read() else {
            break;
        };
        let Ok(v) = serde_json::from_str::<Value>(&msg) else {
            continue;
        };
        if v.get("op").and_then(|o| o.as_u64()) == Some(7) {
            let rid = v.pointer("/d/requestId").and_then(|x| x.as_str()).unwrap_or("");
            if rid == "r1" {
                got_rec = true;
                recording = v
                    .pointer("/d/responseData/outputActive")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                paused = v
                    .pointer("/d/responseData/outputPaused")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
            } else if rid == "r2" {
                got_str = true;
                streaming = v
                    .pointer("/d/responseData/outputActive")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
            }
        }
    }
    let _ = ws.close(None);
    json!({
        "connected": true,
        "recording": recording,
        "streaming": streaming,
        "paused": paused
    })
}

#[tauri::command]
pub async fn obs_password_set(state: State<'_, AppState>, password: Option<String>) -> Result<bool, String> {
    let pw = password.unwrap_or_default();
    state.kv_set("obs_password", &pw)?;
    Ok(true)
}

#[tauri::command]
pub async fn obs_password_status(state: State<'_, AppState>) -> Result<Value, String> {
    let set = state.kv_get("obs_password").map(|s| !s.is_empty()).unwrap_or(false);
    Ok(json!({ "set": set }))
}

#[tauri::command]
pub async fn obs_state(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let (enabled, port) = {
        let s = state.settings.lock();
        (s.obs_status, s.obs_port)
    };
    if !enabled {
        return Ok(json!({ "connected": false, "recording": false, "streaming": false, "paused": false }));
    }
    let pw = state.kv_get("obs_password").unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || query_obs_status(port, &pw))
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("obs:state", res.clone());
    Ok(res)
}
