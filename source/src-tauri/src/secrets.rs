//! Windows user-bound credential storage. Never fall back to plaintext writes.
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

const PREFIX: &str = "dpapi:v1:";
const KEYS: [&str; 6] = [
    "phone_tls_v1",
    "phone_trust_v1",
    "ai_api_key",
    "stt_api_key",
    "obs_password",
    "upload_api_key",
];
pub const MASK: &str = "********";

pub fn is_secret(key: &str) -> bool {
    KEYS.contains(&key)
}

fn transform(bytes: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes
            .len()
            .try_into()
            .map_err(|_| "Credential is too large")?,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let result = if protect {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        result.map_err(|e| format!("Windows credential protection failed: {}", e.code()))?;
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        // DPAPI owns this allocation. Wipe the decrypted native buffer before releasing it.
        for i in 0..output.cbData as usize {
            output.pbData.add(i).write_volatile(0);
        }
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

pub fn protect(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "{PREFIX}{}",
        STANDARD.encode(transform(value.as_bytes(), true)?)
    ))
}

pub fn unprotect(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    let encoded = value
        .strip_prefix(PREFIX)
        .ok_or("Credential has not been migrated")?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "Invalid protected credential")?;
    String::from_utf8(transform(&bytes, false)?).map_err(|_| "Invalid credential encoding".into())
}

// The settings UI gets only a marker. Keep the actual upload key in the same
// protected store as other credentials and scrub both legacy settings files.
pub fn migrate_upload(conn: &Connection, dir: &std::path::Path) -> Result<bool, String> {
    for name in ["settings.json", ".island-backup-settings.json"] {
        let path = dir.join(name);
        if !path.is_file() {
            continue;
        }
        let raw = std::fs::read(&path).map_err(|e| e.to_string())?;
        let Ok(mut settings) = serde_json::from_slice::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(key) = settings.get("uploadKey").and_then(|v| v.as_str()) else {
            continue;
        };
        if key.is_empty() || key == MASK {
            continue;
        }
        if name == "settings.json" {
            conn.execute("INSERT INTO kv(k,v) VALUES ('upload_api_key',?1) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
                [protect(key)?]).map_err(|e| e.to_string())?;
        }
        settings["uploadKey"] = serde_json::json!(MASK);
        let tmp = dir.join(format!(
            ".settings-{}.tmp",
            crate::state::AppState::gen_token()
        ));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(tmp, path).map_err(|e| e.to_string())?;
    }
    use rusqlite::OptionalExtension;
    let stored: Option<String> = conn
        .query_row("SELECT v FROM kv WHERE k='upload_api_key'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(stored.is_some_and(|s| !s.is_empty()))
}

pub fn migrate(conn: &mut Connection) -> Result<(), String> {
    conn.execute_batch("PRAGMA secure_delete=ON;")
        .map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut changed = false;
    for key in KEYS {
        use rusqlite::OptionalExtension;
        let old: Option<String> = tx
            .query_row("SELECT v FROM kv WHERE k=?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(old) = old.filter(|v| !v.is_empty() && !v.starts_with(PREFIX)) {
            let encrypted = protect(&old)?;
            tx.execute("UPDATE kv SET v=?1 WHERE k=?2", params![encrypted, key])
                .map_err(|e| e.to_string())?;
            changed = true;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    if changed {
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_key_moves_out_of_both_settings_files() {
        let dir = std::env::temp_dir().join(crate::state::AppState::gen_token());
        std::fs::create_dir(&dir).unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE kv(k TEXT PRIMARY KEY,v TEXT NOT NULL);")
            .unwrap();
        for (name, key) in [
            ("settings.json", "current-key"),
            (".island-backup-settings.json", "old-key"),
        ] {
            std::fs::write(
                dir.join(name),
                serde_json::json!({"uploadKey": key, "scale": 125}).to_string(),
            )
            .unwrap();
        }
        assert!(migrate_upload(&db, &dir).unwrap());
        assert!(migrate_upload(&db, &dir).unwrap());
        let stored: String = db
            .query_row("SELECT v FROM kv WHERE k='upload_api_key'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(unprotect(&stored).unwrap(), "current-key");
        for name in ["settings.json", ".island-backup-settings.json"] {
            let path = dir.join(name);
            let data: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(data["uploadKey"], MASK);
            assert_eq!(data["scale"], 125);
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn tokens_have_256_bits_and_are_unique_url_safe_values() {
        use std::collections::HashSet;
        let tokens: HashSet<_> = (0..1024)
            .map(|_| crate::state::AppState::gen_token())
            .collect();
        assert_eq!(tokens.len(), 1024);
        for token in tokens {
            assert_eq!(
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(token)
                    .unwrap()
                    .len(),
                32
            );
        }
    }
    #[test]
    fn protects_and_migrates_credentials_without_changing_other_values() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE kv(k TEXT PRIMARY KEY,v TEXT NOT NULL);")
            .unwrap();
        for key in KEYS {
            db.execute(
                "INSERT INTO kv VALUES(?1,?2)",
                params![key, "test-secret-你好"],
            )
            .unwrap();
        }
        db.execute("INSERT INTO kv VALUES('note','ordinary text')", [])
            .unwrap();
        migrate(&mut db).unwrap();
        for key in KEYS {
            let stored: String = db
                .query_row("SELECT v FROM kv WHERE k=?1", [key], |r| r.get(0))
                .unwrap();
            assert!(stored.starts_with(PREFIX));
            assert!(!stored.contains("test-secret"));
            assert_eq!(unprotect(&stored).unwrap(), "test-secret-你好");
        }
        migrate(&mut db).unwrap();
        let note: String = db
            .query_row("SELECT v FROM kv WHERE k='note'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(note, "ordinary text");
        assert!(unprotect("plaintext").is_err());
        assert!(unprotect("dpapi:v1:broken").is_err());
        assert_eq!(unprotect(&protect("").unwrap()).unwrap(), "");
    }
}
