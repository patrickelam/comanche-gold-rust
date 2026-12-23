//! cg-server: Comanche Gold dedicated server library.
//!
//! Hosts the Axum admin/editor HTTP+WS API (`api`), the MCP JSON-RPC
//! endpoint (`mcp`), and the multi-lobby server-authoritative game
//! service (`lobby`, `proto`). Shared state lives in `state::AppState`;
//! persistence in `config` (server.json) and `missions` (mission store).

pub mod api;
pub mod assets;
pub mod auth;
pub mod epoch_assets;
pub mod clock;
pub mod config;
pub mod hex;
pub mod lobby;
pub mod logging;
pub mod mcp;
pub mod missions;
pub mod game_epoch;
pub mod simulation_driver;
pub mod projection;
pub mod proto;
pub mod security;
pub mod state;
mod tuning;

pub use api::build_router;
pub use config::{ServerConfig, ServerData};
pub use lobby::{serve_game, serve_udp, LobbyManager};
pub use state::AppState;
