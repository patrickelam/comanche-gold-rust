//! Authentication: Argon2id admin password, `cg_session` cookie sessions,
//! and scoped `cg_mcp_…` Bearer tokens (SHA-256 persisted, constant-time
//! verify). Spec §4.2.

use crate::config::TokenRecord;
use crate::{clock, security};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Session lifetime before the cookie is rejected server-side. Also the
/// cookie's `Max-Age`, so the browser keeps the credential for exactly the
/// window the server will honor.
pub(crate) const SESSION_TTL: Duration = Duration::from_secs(60 * 60 * 24 * 7);
pub(crate) const SESSION_MAX_AGE_SECS: u64 = 60 * 60 * 24 * 7;

pub fn hash_password(password: &str) -> Result<String, String> {
    let mut salt_bytes = [0u8; 16];
    rand::fill(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|err| format!("salt: {err}"))?;
    argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| format!("argon2: {err}"))
}

pub fn verify_password(password: &str, password_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(password_hash) else {
        return false;
    };
    argon2::Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// One persisted session row in `<data>/sessions.json`. Only the SHA-256 of
/// the cookie token is stored — the same treatment MCP bearer tokens get —
/// so the file never contains a usable credential.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionRecord {
    sha256: String,
    created_unix: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SessionFile {
    #[serde(default)]
    sessions: Vec<SessionRecord>,
}

/// In-memory session table keyed by the SHA-256 of the cookie token,
/// optionally backed by `<data>/sessions.json` so logins survive server
/// restarts. `Default` (no path) is the memory-only form used by tests.
pub struct Sessions {
    inner: Mutex<HashMap<String, Instant>>,
    path: Option<PathBuf>,
}

impl Default for Sessions {
    fn default() -> Self {
        Sessions {
            inner: Mutex::new(HashMap::new()),
            path: None,
        }
    }
}

impl Sessions {
    /// Load persisted sessions, dropping rows already past `SESSION_TTL`.
    /// Unparseable or missing files yield an empty table.
    pub fn load(data_dir: &std::path::Path) -> Self {
        let sessions = Sessions {
            inner: Mutex::new(HashMap::new()),
            path: Some(data_dir.join("sessions.json")),
        };
        if let Some(path) = &sessions.path {
            if let Ok(raw) = std::fs::read_to_string(path) {
                if let Ok(file) = serde_json::from_str::<SessionFile>(&raw) {
                    let now = clock::unix_now();
                    let mut inner = sessions.inner.lock().unwrap();
                    for record in file.sessions {
                        let age = now.saturating_sub(record.created_unix);
                        if Duration::from_secs(age) >= SESSION_TTL {
                            continue;
                        }
                        // Reconstruct the issue instant approximately so the
                        // remaining TTL is honored rather than restarted.
                        let issued_at = Instant::now()
                            .checked_sub(Duration::from_secs(age))
                            .unwrap_or_else(Instant::now);
                        inner.insert(record.sha256, issued_at);
                    }
                }
            }
        }
        sessions
    }

    /// Rewrite the persisted table. IO failures are swallowed — a session
    /// that cannot be written still works until the next restart.
    fn persist(&self) {
        let Some(path) = &self.path else { return };
        let inner = self.inner.lock().unwrap();
        // created_unix is reconstructed approximately from the issue
        // instant; one second of skew is immaterial against a 7-day TTL.
        let now = clock::unix_now();
        let file = SessionFile {
            sessions: inner
                .iter()
                .map(|(sha256, issued_at)| SessionRecord {
                    sha256: sha256.clone(),
                    created_unix: now.saturating_sub(issued_at.elapsed().as_secs()),
                })
                .collect(),
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_vec_pretty(&file) {
            let tmp_path = path.with_extension("json.tmp");
            if std::fs::write(&tmp_path, json).is_ok() {
                let _ = std::fs::rename(&tmp_path, path);
            }
        }
    }

    pub fn create(&self) -> String {
        let token = security::rand_hex(32);
        let token_hash = security::sha256_hex(token.as_bytes());
        self.inner.lock().unwrap().insert(token_hash, Instant::now());
        self.persist();
        token
    }

    pub fn valid(&self, token: &str) -> bool {
        let token_hash = security::sha256_hex(token.as_bytes());
        let mut inner = self.inner.lock().unwrap();
        match inner.get(&token_hash) {
            Some(issued_at) if issued_at.elapsed() <= SESSION_TTL => true,
            Some(_) => {
                inner.remove(&token_hash);
                drop(inner);
                self.persist();
                false
            }
            None => false,
        }
    }

    pub fn revoke(&self, token: &str) {
        let token_hash = security::sha256_hex(token.as_bytes());
        let removed = self.inner.lock().unwrap().remove(&token_hash).is_some();
        if removed {
            self.persist();
        }
    }
}

/// Parse the `cg_session` cookie out of a `Cookie:` header value.
pub fn session_cookie(headers: &axum::http::HeaderMap) -> Option<String> {
    let cookie_header = headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
    for cookie_part in cookie_header.split(';') {
        let cookie_part = cookie_part.trim();
        if let Some(cookie_value) = cookie_part.strip_prefix("cg_session=") {
            return Some(cookie_value.to_string());
        }
    }
    None
}

/// Extract a `Bearer` token from the Authorization header.
pub fn bearer_token(headers: &axum::http::HeaderMap) -> Option<String> {
    let header_value = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    header_value.strip_prefix("Bearer ").map(str::trim).map(str::to_string)
}

/// Verify a presented `cg_mcp_…` plaintext token against the persisted
/// SHA-256 records. Returns the matching record's id/scopes.
/// Comparison is constant-time over the *hashes*.
pub fn verify_bearer(token: &str, records: &[TokenRecord]) -> Option<TokenRecord> {
    let presented_hash = security::sha256_hex(token.as_bytes());
    let mut matched_record: Option<TokenRecord> = None;
    for record in records {
        // Deliberately evaluate every record — no early exit on match.
        if security::ct_eq(presented_hash.as_bytes(), record.sha256.as_bytes()) {
            matched_record = Some(record.clone());
        }
    }
    matched_record
}

/// Mint a new `cg_mcp_<48hex>` token; returns (plaintext, sha256).
pub fn mint_bearer() -> (String, String) {
    let plaintext = format!("cg_mcp_{}", security::rand_hex(24));
    let sha256 = security::sha256_hex(plaintext.as_bytes());
    (plaintext, sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_survive_reload_and_revoke_persists() {
        let dir = std::env::temp_dir().join(format!("cgserver-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let token = {
            let sessions = Sessions::load(&dir);
            let token = sessions.create();
            assert!(sessions.valid(&token));
            assert!(!sessions.valid("cg_session=not-a-real-token"));
            token
        };
        // The file holds only the SHA-256 — never the usable cookie value.
        let raw = std::fs::read_to_string(dir.join("sessions.json")).unwrap();
        assert!(!raw.contains(&token), "persisted session file leaks the token");

        // A fresh Sessions over the same data dir (server restart) still
        // honors the cookie.
        let reloaded = Sessions::load(&dir);
        assert!(reloaded.valid(&token));

        // Revocation persists too: a second reload must reject it.
        reloaded.revoke(&token);
        let reloaded = Sessions::load(&dir);
        assert!(!reloaded.valid(&token));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
