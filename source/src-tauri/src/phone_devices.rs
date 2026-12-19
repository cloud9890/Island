//! Local HTTPS identity and per-browser approval for Phone Drop.
use super::{parse_device_from_ua, transfer::Uploads, CONNECT_TIMEOUT};
use crate::{phone_http::Request, state::AppState};
use rustls::{
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    ServerConfig,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tiny_http::{Header, Response};

const TRUST_MS: i64 = 30 * 24 * 3600 * 1000;
const REQUEST_TTL: Duration = Duration::from_secs(120);
const COOKIE: &str = "__Host-IslandDrop";
const TRUST_KEY: &str = "phone_trust_v1";

#[derive(Serialize, Deserialize)]
struct Identity {
    ip: String,
    certificate: Vec<u8>,
    private_key: Vec<u8>,
}

pub(super) fn tls(state: &AppState, ip: &str) -> Result<(Arc<ServerConfig>, String), String> {
    let identity = match state
        .kv_get("phone_tls_v1")
        .and_then(|s| serde_json::from_str::<Identity>(&s).ok())
        .filter(|i| i.ip == ip)
    {
        Some(identity) => identity,
        None => {
            let generated = rcgen::generate_simple_self_signed(vec![ip.to_owned()])
                .map_err(|e| e.to_string())?;
            let identity = Identity {
                ip: ip.to_owned(),
                certificate: generated.cert.der().to_vec(),
                private_key: generated.signing_key.serialize_der(),
            };
            state.kv_set(
                "phone_tls_v1",
                &serde_json::to_string(&identity).map_err(|e| e.to_string())?,
            )?;
            identity
        }
    };
    let fingerprint = format!("{:X}", Sha256::digest(&identity.certificate));
    let config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(identity.certificate)],
        PrivatePkcs8KeyDer::from(identity.private_key).into(),
    )
    .map_err(|e| e.to_string())?;
    Ok((Arc::new(config), fingerprint))
}

#[derive(Clone, Serialize, Deserialize)]
struct Trust {
    id: String,
    name: String,
    digest: String,
    expires: i64,
}

#[derive(Clone, Default)]
pub(super) struct Access {
    pub revoked: Arc<AtomicBool>,
    pub uploads: Arc<Uploads>,
    pub received: Arc<parking_lot::Mutex<std::collections::HashMap<String, i64>>>,
}

struct Client {
    record: Trust,
    code: String,
    approved: bool,
    created: Instant,
    seen: Option<Instant>,
    access: Access,
}
impl Client {
    fn online(&self) -> bool {
        self.approved && self.seen.is_some()
    }
    fn revoke(&self) {
        self.access.revoked.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct Devices {
    pub(super) host: String,
    fingerprint: String,
    clients: Vec<Client>,
}

pub(super) enum Visit {
    Denied,
    Pending {
        code: String,
        cookie: Option<String>,
    },
    Approved(Access, String),
}

impl Devices {
    pub(super) fn start(&mut self, state: &AppState, host: String, fingerprint: String) {
        self.clear();
        self.host = host;
        self.fingerprint = fingerprint;
        let saved = state
            .kv_get(TRUST_KEY)
            .and_then(|v| serde_json::from_str::<Vec<Trust>>(&v).ok())
            .unwrap_or_default();
        self.clients = saved
            .into_iter()
            .filter(|c| c.expires > AppState::now_ms())
            .take(8)
            .map(|record| Client {
                record,
                code: String::new(),
                approved: true,
                created: Instant::now(),
                seen: None,
                access: Access::default(),
            })
            .collect();
    }
    pub(super) fn clear(&mut self) {
        for c in &self.clients {
            c.revoke();
        }
        *self = Self::default();
    }
    pub(super) fn expire_uploads(&self) {
        for c in &self.clients {
            c.access.uploads.expire();
        }
    }
    pub(super) fn tick(&mut self) -> bool {
        let mut changed = false;
        let now = AppState::now_ms();
        self.clients.retain_mut(|c| {
            if (!c.approved && c.created.elapsed() >= REQUEST_TTL)
                || (c.record.expires != 0 && c.record.expires <= now)
            {
                c.revoke();
                changed = true;
                return false;
            }
            if c.seen.is_some_and(|t| t.elapsed() >= CONNECT_TIMEOUT) {
                c.seen = None;
                changed = true;
            }
            true
        });
        changed
    }
    pub(super) fn summary(&self) -> (Option<String>, bool, Value) {
        let online = self.clients.iter().filter(|c| c.online()).count();
        let name = self
            .clients
            .iter()
            .find(|c| c.online())
            .or_else(|| {
                self.clients
                    .iter()
                    .find(|c| c.approved && !c.code.is_empty())
            })
            .map(|c| c.record.name.clone());
        let list: Vec<_> = self
            .clients
            .iter()
            .map(|c| {
                json!({
                    "id":c.record.id,"name":c.record.name,"approved":c.approved,
                    "online":c.online(),"code":c.code,"expires":c.record.expires,
                })
            })
            .collect();
        (
            name,
            online > 0,
            json!({"devices":list,"online":online,"fingerprint":self.fingerprint}),
        )
    }

    pub(super) fn visit(&mut self, req: &Request, landing: bool, invited: bool) -> (Visit, bool) {
        let mut changed = self.tick();
        let header = |key: &'static str| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(key))
                .map(|h| h.value.as_str())
                .unwrap_or("")
        };
        if header("Host") != self.host {
            return (Visit::Denied, changed);
        }
        if let Some(secret) = header("Cookie")
            .split(';')
            .filter_map(|part| part.trim().split_once('='))
            .find_map(|(name, v)| (name == COOKIE).then_some(v))
        {
            let digest = format!("{:x}", Sha256::digest(secret.as_bytes()));
            if let Some(c) = self.clients.iter_mut().find(|c| c.record.digest == digest) {
                if c.approved {
                    if c.seen.is_none() {
                        changed = true;
                    }
                    c.seen = Some(Instant::now());
                    return (
                        Visit::Approved(c.access.clone(), c.record.id.chars().take(6).collect()),
                        changed,
                    );
                }
                return (
                    if landing {
                        Visit::Pending {
                            code: c.code.clone(),
                            cookie: None,
                        }
                    } else {
                        Visit::Denied
                    },
                    changed,
                );
            }
        }
        // Scanning is only an invitation. Clients cannot upload, read offers,
        // set clipboard contents or download files until the PC approves.
        if !invited
            || !landing
            || self.clients.len() >= 12
            || self.clients.iter().filter(|c| !c.approved).count() >= 4
        {
            return (Visit::Denied, changed);
        }
        let secret = AppState::gen_token();
        let code = AppState::gen_token()[..6].to_ascii_uppercase();
        let record = Trust {
            id: AppState::gen_token(),
            name: parse_device_from_ua(header("User-Agent")),
            digest: format!("{:x}", Sha256::digest(secret.as_bytes())),
            expires: 0,
        };
        self.clients.push(Client {
            record,
            code: code.clone(),
            approved: false,
            created: Instant::now(),
            seen: None,
            access: Access::default(),
        });
        (
            Visit::Pending {
                code,
                cookie: Some(secret),
            },
            true,
        )
    }

    pub(super) fn decide(
        &mut self,
        state: &AppState,
        id: &str,
        action: &str,
    ) -> Result<(), String> {
        self.tick();
        let index = self
            .clients
            .iter()
            .position(|c| c.record.id == id)
            .ok_or("Request expired")?;
        let client = &self.clients[index];
        let revoke = action == "revoke";
        if !revoke && (client.approved || !matches!(action, "once" | "trust")) {
            return Err("Invalid request".into());
        }
        if !revoke && self.clients.iter().filter(|c| c.approved).count() >= 8 {
            return Err("Remove another device first.".into());
        }
        let expires = if action == "trust" {
            AppState::now_ms() + TRUST_MS
        } else {
            0
        };
        if expires > 0 || client.record.expires > 0 {
            let mut saved: Vec<_> = self
                .clients
                .iter()
                .filter(|c| c.record.expires > 0 && c.record.id != id)
                .map(|c| c.record.clone())
                .collect();
            if expires > 0 {
                saved.push(Trust {
                    expires,
                    ..client.record.clone()
                });
            }
            state.kv_set(
                TRUST_KEY,
                &serde_json::to_string(&saved).map_err(|e| e.to_string())?,
            )?;
        }
        if revoke {
            self.clients.remove(index).revoke();
        } else {
            let client = &mut self.clients[index];
            client.approved = true;
            client.record.expires = expires;
        }
        Ok(())
    }
}

pub(super) fn pending(req: Request, code: &str, cookie: Option<String>) {
    let page = include_str!("phone_pair.html").replace("__CODE__", code);
    let mut response = Response::from_string(page)
        .with_status_code(202)
        .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap());
    if let Some(secret) = cookie {
        let value =
            format!("{COOKIE}={secret}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=2592000");
        response = response.with_header(Header::from_bytes("Set-Cookie", value).unwrap());
    }
    let _ = req.respond(response);
}
