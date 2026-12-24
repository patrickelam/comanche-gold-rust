//! Authentication: Argon2id admin password, `cg_session` cookie sessions,
//! and scoped `cg_mcp_…` Bearer tokens (SHA-256 persisted, constant-time
//! verify). Spec §4.2.

use crate::config::TokenRecord;
use crate::{clock, security};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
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

/// Per-source failed-login throttle. Argon2id is intentionally expensive,
/// so even wrong-password attempts must be scarce; locking out briefly is
/// preferable to letting an Internet client turn verification into a CPU
/// amplification primitive.
pub(crate) struct LoginThrottle {
    inner: Mutex<HashMap<IpAddr, LoginFailures>>,
    global: Mutex<(Instant, u32)>,
}

#[derive(Debug, Clone, Copy)]
struct LoginFailures {
    count: u32,
    window_start: Instant,
    locked_until: Option<Instant>,
}

impl Default for LoginThrottle {
    fn default() -> Self {
        LoginThrottle {
            inner: Mutex::new(HashMap::new()),
            global: Mutex::new((Instant::now(), 0)),
        }
    }
}

impl LoginThrottle {
    const WINDOW: Duration = Duration::from_secs(10 * 60);
    const LOCKOUT: Duration = Duration::from_secs(10 * 60);
    const MAX_FAILURES: u32 = 5;
    const MAX_TRACKED_ADDRS: usize = 4096;
    const GLOBAL_WINDOW: Duration = Duration::from_secs(60);
    const MAX_GLOBAL_ATTEMPTS_PER_WINDOW: u32 = 12;

    /// `Err(secs)` means the source or the login endpoint as a whole is
    /// currently locked out. The global window is deliberately small: this
    /// server has one interactive administrator, while unrestricted parallel
    /// attempts would otherwise keep the bounded Argon2 workers saturated.
    pub(crate) fn check(&self, ip: IpAddr) -> Result<(), u64> {
        let now = Instant::now();
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.len() > Self::MAX_TRACKED_ADDRS {
                inner.retain(|_, failure| {
                    failure.locked_until.is_some_and(|until| until > now)
                        || failure.window_start.elapsed() < Self::WINDOW
                });
            }
            if let Some(failure) = inner.get(&ip) {
                if let Some(locked_until) = failure.locked_until {
                    if locked_until > now {
                        return Err(locked_until.duration_since(now).as_secs().max(1));
                    }
                }
            }
        }

        // Count only sources that pass their per-IP lockout. Otherwise one
        // already-throttled address could keep the global window saturated
        // with cheap requests and lock the legitimate administrator out.
        let mut global = self.global.lock().unwrap();
        if now.duration_since(global.0) >= Self::GLOBAL_WINDOW {
            *global = (now, 0);
        }
        if global.1 >= Self::MAX_GLOBAL_ATTEMPTS_PER_WINDOW {
            let retry_after = Self::GLOBAL_WINDOW
                .saturating_sub(now.duration_since(global.0))
                .as_secs()
                .max(1);
            return Err(retry_after);
        }
        global.1 += 1;
        Ok(())
    }

    pub(crate) fn record_failure(&self, ip: IpAddr) {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        if inner.len() >= Self::MAX_TRACKED_ADDRS && !inner.contains_key(&ip) {
            // A flood of spoofed/NATed source addresses must not turn the
            // throttle table itself into unbounded memory. Dropping new
            // entries is safe because the expensive verify is still globally
            // bounded; existing abusive sources remain locked.
            return;
        }
        let failure = inner.entry(ip).or_insert(LoginFailures {
            count: 0,
            window_start: now,
            locked_until: None,
        });
        if failure.window_start.elapsed() >= Self::WINDOW {
            failure.count = 0;
            failure.window_start = now;
            failure.locked_until = None;
        }
        failure.count = failure.count.saturating_add(1);
        if failure.count >= Self::MAX_FAILURES {
            failure.locked_until = Some(now + Self::LOCKOUT);
        }
    }

    pub(crate) fn record_success(&self, ip: IpAddr) {
        self.inner.lock().unwrap().remove(&ip);
    }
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
            let _ = security::create_private_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_vec_pretty(&file) {
            let tmp_path = path.with_extension("json.tmp");
            let _ = security::write_private_atomic(path, &tmp_path, &json);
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
    fn login_throttle_locks_after_repeated_failures_and_success_clears() {
        let throttle = LoginThrottle::default();
        let ip: IpAddr = "192.0.2.10".parse().unwrap();
        for _ in 0..LoginThrottle::MAX_FAILURES {
            assert!(throttle.check(ip).is_ok());
            throttle.record_failure(ip);
        }
        assert!(throttle.check(ip).is_err());
        throttle.record_success(ip);
        assert!(throttle.check(ip).is_ok());
    }

    #[test]
    fn login_throttle_has_a_distributed_attempt_ceiling() {
        let throttle = LoginThrottle::default();
        for octet in 0..LoginThrottle::MAX_GLOBAL_ATTEMPTS_PER_WINDOW {
            let ip = IpAddr::from([192, 0, 2, octet as u8]);
            assert!(throttle.check(ip).is_ok());
        }
        let another_ip = IpAddr::from([192, 0, 2, 250]);
        assert!(throttle.check(another_ip).is_err());
    }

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
