//! Server configuration (CLI flags) and the persisted `server.json` state
//! (MCP token hashes and server settings) under the data directory.

use crate::proto::Modifiers;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Runtime configuration resolved from CLI flags.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Explicit `--assets <dir>` override (probe order #1).
    pub assets_dir: Option<PathBuf>,
    /// Persistent data directory (`<data>/server.json`, `missions/`, `assets/`).
    pub data_dir: PathBuf,
    /// Admin/editor HTTP bind (default `127.0.0.1:8080`).
    pub admin_bind: SocketAddr,
    /// Game-protocol TCP bind (default `0.0.0.0:7777`).
    pub game_bind: SocketAddr,
    /// Optional override for the compiled web bundle directory.
    pub web_dir: Option<PathBuf>,
    /// Optional override for the browser game-client bundle directory
    /// (the wasm player served at `/play`).
    pub play_dir: Option<PathBuf>,
    /// Mark session cookies `Secure` for deployments terminated by HTTPS.
    /// This is deliberately a serve-mode CLI flag: local plaintext development
    /// must keep the default, while production operators opt in explicitly.
    pub secure_cookies: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            assets_dir: None,
            data_dir: PathBuf::from("data"),
            admin_bind: "127.0.0.1:8080".parse().unwrap(),
            game_bind: "0.0.0.0:7777".parse().unwrap(),
            web_dir: None,
            play_dir: None,
            secure_cookies: false,
        }
    }
}

/// Asset probe order:
/// 1. `--assets`, 2. read-only `/assets` mount, 3. uploaded `<data>/assets`.
impl ServerConfig {
    pub fn asset_probe_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(dir) = &self.assets_dir {
            dirs.push(dir.clone());
        }
        dirs.push(PathBuf::from("/assets"));
        dirs.push(self.data_dir.join("assets"));
        dirs
    }

    /// First probe directory containing both required archives.
    pub fn resolve_asset_dir(&self) -> Option<PathBuf> {
        self.asset_probe_dirs()
            .into_iter()
            .find(|dir| dir.join("Cgold.pff").is_file() && dir.join("Resource.pff").is_file())
    }
}

/// One persisted MCP bearer-token record. Only the SHA-256 of the plaintext
/// token is stored; the plaintext is shown once at creation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenRecord {
    pub id: u64,
    pub label: String,
    /// SHA-256 hex of the `cg_mcp_...` plaintext token.
    pub sha256: String,
    /// Granted scopes: `editor:read`, `editor:write`, `lobby:admin`.
    pub scopes: Vec<String>,
    pub created_unix: u64,
    /// Last time the token authenticated (audit aid), unix seconds.
    #[serde(default)]
    pub last_used_unix: u64,
}

/// Last-used server-side lobby configuration. Creation endpoints use these
/// values whenever an optional creation setting is omitted, and successful
/// lobby creation/gameplay-settings edits replace them with the lobby's
/// effective configuration. Mission, lobby name, and join password are
/// deliberately not remembered.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LobbyDefaults {
    pub mode: String,
    pub min_players: u8,
    pub max_players: u8,
    pub modifiers: Modifiers,
    pub enhanced_rockets: bool,
    #[serde(alias = "advanced_cannon")]
    pub enhanced_cannon: bool,
    pub enhanced_hellfires: bool,
    pub allow_enhanced_render_distance: bool,
    /// Gameplay permission: players may select non-Comanche aircraft.
    pub allow_aircraft_selection: bool,
    /// Non-stock gameplay tuning in the `modifiers.tuning` wire shape;
    /// `None` means stock.
    pub gameplay_tuning: Option<serde_json::Value>,
    pub sync_mode: String,
}

impl Default for LobbyDefaults {
    fn default() -> Self {
        LobbyDefaults {
            mode: "coop".into(),
            min_players: 1,
            max_players: 10,
            modifiers: Modifiers::default(),
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            allow_enhanced_render_distance: false,
            allow_aircraft_selection: false,
            gameplay_tuning: None,
            sync_mode: "modern".into(),
        }
    }
}

/// Persisted `<data>/server.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerData {
    #[serde(default)]
    pub tokens: Vec<TokenRecord>,
    #[serde(default)]
    pub next_token_id: u64,
    /// Opt-in: log MCP client connect/disconnect events via `logging::log`.
    /// Defaults to disabled — MCP traffic is otherwise silent.
    #[serde(default)]
    pub mcp_connection_log: bool,
    /// Last-used gameplay/lobby creation settings. Ephemeral lobby identity
    /// (name, mission, password) is excluded.
    #[serde(default)]
    pub lobby_defaults: LobbyDefaults,
}

impl ServerData {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("server.json")
    }

    pub fn load(data_dir: &Path) -> Self {
        let path = Self::path(data_dir);
        let mut legacy_admin_hash_present = false;
        let mut data: Self = std::fs::read_to_string(&path)
            .ok()
            .and_then(|contents| {
                let mut value: serde_json::Value = serde_json::from_str(&contents).ok()?;
                let legacy_hash_in_file = value
                    .as_object_mut()
                    .is_some_and(|object| object.remove("admin_password_hash").is_some());
                let parsed = serde_json::from_value(value).ok()?;
                legacy_admin_hash_present = legacy_hash_in_file;
                Some(parsed)
            })
            .unwrap_or_default();
        data.lobby_defaults.sync_mode = "modern".into();
        if crate::proto::validate_death_policy(&data.lobby_defaults.modifiers.death_policy).is_err() {
            data.lobby_defaults.modifiers.death_policy = "manual_respawn".into();
        }
        // The interactive-setup credential is a legacy format. It is neither
        // honored nor carried forward; rewriting the valid document removes
        // the obsolete hash while preserving tokens and server settings.
        if legacy_admin_hash_present {
            let _ = data.save(data_dir);
        }
        data
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        crate::security::create_private_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let tmp_path = path.with_extension("json.tmp");
        crate::security::write_private_atomic(
            &path,
            &tmp_path,
            &serde_json::to_vec_pretty(self).unwrap_or_default(),
        )?;
        Ok(())
    }
}
