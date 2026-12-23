//! Shared application state threaded through every handler: config,
//! persisted `server.json`, asset vault + catalog, mission store, lobby
//! manager, session table, audit log, and the editor diff broadcast feed.

use crate::assets::AssetVault;
use crate::auth::Sessions;
use crate::config::{ServerConfig, ServerData, TokenRecord};
use crate::lobby::{Lobby, LobbyManager, gameplay_tuning_to_json};
use crate::missions::MissionStore;
use crate::clock;
use cg_mission_edit::{AssetCatalog, MissionDocument};
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// One audit-log entry (persisted to `<data>/audit.log` as JSONL).
#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    pub unix: u64,
    /// `mcp` or `admin`.
    pub actor: String,
    /// Token label for MCP actions, `admin` for cookie sessions.
    pub identity: String,
    /// Tool/op name, e.g. `place_unit`.
    pub action: String,
    /// Mission id or lobby id context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// One-line detail (diff summary, error, …).
    pub detail: String,
}

const AUDIT_CAP: usize = 500;

pub struct AppState {
    pub config: ServerConfig,
    /// Persisted `server.json` (password hash + token hashes).
    data: Mutex<ServerData>,
    /// Retail archives; `None` until both PFFs are present (setup mode).
    vault: Mutex<Option<AssetVault>>,
    /// Resolved asset directory (for status reporting).
    pub asset_dir: Mutex<Option<std::path::PathBuf>>,
    catalog: Mutex<AssetCatalog>,
    pub missions: Mutex<MissionStore>,
    pub lobbies: Arc<LobbyManager>,
    pub sessions: Sessions,
    /// Live mission-document diffs for `/ws/editor/<id>` subscribers.
    editor_tx: broadcast::Sender<serde_json::Value>,
    audit: Mutex<VecDeque<AuditEntry>>,
    /// Per-mission undo history: pre-edit document snapshots, newest last.
    /// Keyed by the bare store id (`cust01`); retail refs never appear.
    undo: Mutex<BTreeMap<String, Vec<MissionDocument>>>,
}

/// Deepest undo history kept per mission.
const UNDO_CAP: usize = 64;

impl AppState {
    /// Build state from config: load `server.json`, open the mission store,
    /// and probe the asset-resolution order for the two retail archives.
    pub fn init(config: ServerConfig) -> Arc<AppState> {
        let data = ServerData::load(&config.data_dir);
        let missions = MissionStore::load(&config.data_dir.join("missions"))
            .unwrap_or_else(|_| MissionStore::load(std::path::Path::new(".")).unwrap());
        let mut vault = None;
        let mut asset_dir = None;
        let mut catalog = AssetCatalog::default();
        if let Some(dir) = config.resolve_asset_dir() {
            match AssetVault::open_dir(&dir) {
                Ok(mut v) => {
                    catalog = v.build_catalog();
                    vault = Some(v);
                    asset_dir = Some(dir);
                }
                Err(_) => asset_dir = None,
            }
        }
        let (editor_tx, _) = broadcast::channel(512);
        let sessions = Sessions::load(&config.data_dir);
        let lobbies = LobbyManager::new();
        if let Some(dir) = &asset_dir {
            lobbies.set_asset_dir(dir.clone());
        }
        Arc::new(AppState {
            config,
            data: Mutex::new(data),
            vault: Mutex::new(vault),
            asset_dir: Mutex::new(asset_dir),
            catalog: Mutex::new(catalog),
            missions: Mutex::new(missions),
            lobbies,
            sessions,
            editor_tx,
            audit: Mutex::new(VecDeque::new()),
            undo: Mutex::new(BTreeMap::new()),
        })
    }

    /// Re-probe the asset directories (called after a successful upload).
    pub fn refresh_assets(&self) {
        if let Some(dir) = self.config.resolve_asset_dir() {
            if let Ok(mut vault) = AssetVault::open_dir(&dir) {
                let catalog = vault.build_catalog();
                *self.vault.lock().unwrap() = Some(vault);
                *self.catalog.lock().unwrap() = catalog;
                *self.asset_dir.lock().unwrap() = Some(dir.clone());
                self.lobbies.set_asset_dir(dir);
            }
        }
    }

    pub fn assets_ready(&self) -> bool {
        self.vault.lock().unwrap().is_some()
    }

    /// Run `f` with exclusive access to the vault (`None` in setup mode).
    pub fn with_vault<T>(&self, func: impl FnOnce(&mut AssetVault) -> T) -> Option<T> {
        self.vault.lock().unwrap().as_mut().map(func)
    }

    pub fn catalog(&self) -> AssetCatalog {
        self.catalog.lock().unwrap().clone()
    }

    // ---- persisted server.json ----------------------------------------

    pub fn password_set(&self) -> bool {
        self.data.lock().unwrap().admin_password_hash.is_some()
    }

    pub fn set_password(&self, password_hash: String) -> std::io::Result<()> {
        let mut server_data = self.data.lock().unwrap();
        server_data.admin_password_hash = Some(password_hash);
        server_data.save(&self.config.data_dir)
    }

    pub fn check_password(&self, password: &str) -> bool {
        let server_data = self.data.lock().unwrap();
        server_data
            .admin_password_hash
            .as_deref()
            .map(|hash| crate::auth::verify_password(password, hash))
            .unwrap_or(false)
    }

    pub fn tokens(&self) -> Vec<TokenRecord> {
        self.data.lock().unwrap().tokens.clone()
    }

    /// Insert a token record (sha256 already computed by the caller) and
    /// persist; returns the assigned id.
    pub fn add_token(&self, label: String, sha256: String, scopes: Vec<String>) -> std::io::Result<TokenRecord> {
        let mut server_data = self.data.lock().unwrap();
        server_data.next_token_id += 1;
        let record = TokenRecord {
            id: server_data.next_token_id,
            label,
            sha256,
            scopes,
            created_unix: clock::unix_now(),
            last_used_unix: 0,
        };
        server_data.tokens.push(record.clone());
        server_data.save(&self.config.data_dir)?;
        Ok(record)
    }

    pub fn revoke_token(&self, id: u64) -> bool {
        let mut server_data = self.data.lock().unwrap();
        let before = server_data.tokens.len();
        server_data.tokens.retain(|token| token.id != id);
        let removed = server_data.tokens.len() != before;
        if removed {
            let _ = server_data.save(&self.config.data_dir);
        }
        removed
    }

    /// Verify a presented bearer token and stamp `last_used`.
    pub fn authenticate_bearer(&self, token: &str) -> Option<TokenRecord> {
        let mut server_data = self.data.lock().unwrap();
        let record = crate::auth::verify_bearer(token, &server_data.tokens);
        if let Some(matched) = &record {
            if let Some(stored) = server_data.tokens.iter_mut().find(|token| token.id == matched.id) {
                stored.last_used_unix = clock::unix_now();
            }
            let _ = server_data.save(&self.config.data_dir);
        }
        record
    }

    // ---- settings ---------------------------------------------------------

    /// Whether MCP connect/disconnect events are logged (persisted in
    /// `server.json`; defaults to disabled).
    pub fn mcp_connection_log(&self) -> bool {
        self.data.lock().unwrap().mcp_connection_log
    }

    pub fn set_mcp_connection_log(&self, on: bool) -> std::io::Result<()> {
        let mut server_data = self.data.lock().unwrap();
        server_data.mcp_connection_log = on;
        server_data.save(&self.config.data_dir)
    }

    /// Last-used server-side lobby creation settings.
    pub fn lobby_defaults(&self) -> crate::config::LobbyDefaults {
        self.data.lock().unwrap().lobby_defaults.clone()
    }

    /// Remember a lobby's effective gameplay configuration as the defaults
    /// for subsequent creation. Identity fields (name, mission, password)
    /// are deliberately excluded; the persisted set is limited to the
    /// reusable gameplay/session choices.
    pub fn remember_lobby_defaults(&self, lobby: &Lobby) -> std::io::Result<()> {
        let mut server_data = self.data.lock().unwrap();
        let mut next_data = server_data.clone();
        next_data.lobby_defaults = crate::config::LobbyDefaults {
            mode: lobby.mode.clone(),
            min_players: lobby.min_players,
            max_players: lobby.max_players,
            modifiers: lobby.modifiers.clone(),
            enhanced_rockets: lobby.enhanced_rockets(),
            advanced_cannon: lobby.advanced_cannon(),
            allow_enhanced_render_distance: lobby.allow_enhanced_render_distance(),
            gameplay_tuning: lobby
                .gameplay_tuning()
                .map(|tuning| gameplay_tuning_to_json(&tuning)),
            sync_mode: lobby.sync_mode().to_string(),
        };
        next_data.save(&self.config.data_dir)?;
        server_data.lobby_defaults = next_data.lobby_defaults;
        Ok(())
    }

    // ---- editor broadcast + audit --------------------------------------

    pub fn editor_subscribe(&self) -> broadcast::Receiver<serde_json::Value> {
        self.editor_tx.subscribe()
    }

    /// Broadcast a mission-document diff to `/ws/editor/<id>` listeners.
    pub fn broadcast_edit(&self, mission_id: &str, diff: &cg_mission_edit::EditDiff, actor: &str) {
        let _ = self.editor_tx.send(serde_json::json!({
            "type": "edit",
            "mission_id": mission_id,
            "actor": actor,
            "diff": diff,
        }));
    }

    /// Push a full-document refresh event (save/delete/etc.).
    pub fn broadcast_doc_event(&self, mission_id: &str, kind: &str) {
        let _ = self.editor_tx.send(serde_json::json!({
            "type": kind,
            "mission_id": mission_id,
        }));
    }

    pub fn audit(&self, actor: &str, identity: &str, action: &str, subject: Option<String>, detail: String) {
        let entry = AuditEntry {
            unix: clock::unix_now(),
            actor: actor.to_string(),
            identity: identity.to_string(),
            action: action.to_string(),
            subject,
            detail,
        };
        let mut audit_log = self.audit.lock().unwrap();
        if let Ok(json) = serde_json::to_string(&entry) {
            let path = self.config.data_dir.join("audit.log");
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{json}");
            }
        }
        audit_log.push_back(entry);
        while audit_log.len() > AUDIT_CAP {
            audit_log.pop_front();
        }
    }

    pub fn audit_entries(&self) -> Vec<AuditEntry> {
        self.audit.lock().unwrap().iter().cloned().collect()
    }

    // ---- undo ------------------------------------------------------------

    /// Snapshot the pre-edit document so the next undo restores it.
    pub fn push_undo(&self, store_id: &str, doc: MissionDocument) {
        let mut undo_map = self.undo.lock().unwrap();
        let stack = undo_map.entry(store_id.to_string()).or_default();
        stack.push(doc);
        if stack.len() > UNDO_CAP {
            stack.remove(0);
        }
    }

    /// Pop the most recent pre-edit snapshot, if any.
    pub fn pop_undo(&self, store_id: &str) -> Option<MissionDocument> {
        self.undo.lock().unwrap().get_mut(store_id)?.pop()
    }

    /// Drop a mission's history (delete paths call this).
    pub fn clear_undo(&self, store_id: &str) {
        self.undo.lock().unwrap().remove(store_id);
    }
}
