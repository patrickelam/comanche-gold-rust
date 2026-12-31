//! `cg-server` binary entry point: `serve` (admin+game ports) and `mcp`
//! (stdio JSON-RPC) subcommands. Hand-rolled flag parsing keeps the
//! dependency surface minimal.

use cg_server::{AppState, ServerConfig};
use std::path::PathBuf;

/// Optional admin credential source. This is the single sanctioned
/// environment-variable exception: deployment secret managers commonly
/// inject passwords this way, and the password itself is never persisted;
/// only its Argon2id hash is kept in process memory for login verification.
/// When unset or empty, admin authentication is disabled.
const ADMIN_PASSWORD_ENV: &str = "CG_SERVER_ADMIN_PASSWORD";

fn apply_runtime_admin_password(state: &AppState) {
    let password = match std::env::var(ADMIN_PASSWORD_ENV) {
        Ok(password) => password,
        Err(std::env::VarError::NotPresent) => return,
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("cg-server: {ADMIN_PASSWORD_ENV} must be valid UTF-8");
            std::process::exit(1);
        }
    };
    if password.is_empty() {
        return;
    }
    if password.len() < 8 {
        eprintln!("cg-server: {ADMIN_PASSWORD_ENV} must be at least 8 characters");
        std::process::exit(1);
    }
    match cg_server::auth::hash_password(&password) {
        Ok(hash) => {
            state.set_runtime_admin_password_hash(hash);
            eprintln!("cg-server: admin credential source={ADMIN_PASSWORD_ENV}");
        }
        Err(error) => {
            eprintln!("cg-server: unable to hash {ADMIN_PASSWORD_ENV}: {error}");
            std::process::exit(1);
        }
    }
}

fn usage() -> ! {
    eprintln!(
        "cg-server — Comanche Gold dedicated server\n\n\
         USAGE:\n  \
         cg-server serve [--assets <dir>] [--data <dir>] \\\n    \
         [--admin-bind <addr>] [--game-bind <addr>] [--web-dir <dir>] \\\n    \
         [--secure-cookies]\n  \
         cg-server mcp   [--assets <dir>] [--data <dir>] \\\n    \
         [--server-url <url> --token <token>]\n\n\
         Flags: --assets/--data apply to both subcommands. --admin-bind,\n\
         --game-bind, --web-dir, --secure-cookies are serve-only;\n\
         --server-url/--token are mcp-only (proxy mode, must be given\n\
         together). Use --secure-cookies only behind HTTPS termination.\n\n\
         Defaults: --data data --admin-bind 127.0.0.1:8080 --game-bind 0.0.0.0:7777\n\
         Assets resolve in order: --assets, /assets, <data>/assets.\n\
         CG_SERVER_ADMIN_PASSWORD (8+ characters), when set, provides the\n\
         admin credential for the lifetime of the serve process. If unset or\n\
         empty, admin authentication is disabled."
    );
    std::process::exit(2)
}

struct Args {
    cfg: ServerConfig,
    server_url: Option<String>,
    token: Option<String>,
}

fn parse_args(argv: &[String]) -> Args {
    let mut cfg = ServerConfig::default();
    let mut server_url = None;
    let mut token = None;
    let mut index = 0;
    while index < argv.len() {
        let flag = argv[index].as_str();
        let value = |index: &mut usize| -> String {
            *index += 1;
            argv.get(*index).cloned().unwrap_or_else(|| usage())
        };
        match flag {
            "--assets" => cfg.assets_dir = Some(PathBuf::from(value(&mut index))),
            "--data" => cfg.data_dir = PathBuf::from(value(&mut index)),
            "--admin-bind" => {
                cfg.admin_bind = value(&mut index).parse().unwrap_or_else(|_| {
                    eprintln!("invalid --admin-bind address");
                    usage()
                })
            }
            "--game-bind" => {
                cfg.game_bind = value(&mut index).parse().unwrap_or_else(|_| {
                    eprintln!("invalid --game-bind address");
                    usage()
                })
            }
            "--web-dir" => cfg.web_dir = Some(PathBuf::from(value(&mut index))),
            "--play-dir" => cfg.play_dir = Some(PathBuf::from(value(&mut index))),
            "--secure-cookies" => cfg.secure_cookies = true,
            "--server-url" => server_url = Some(value(&mut index)),
            "--token" => token = Some(value(&mut index)),
            other => {
                eprintln!("unknown flag {other:?}");
                usage()
            }
        }
        index += 1;
    }
    Args { cfg, server_url, token }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
        .init();

    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = argv.first() else { usage() };
    let args = parse_args(&argv[1..]);

    match command.as_str() {
        "serve" => {
            let state = AppState::init(args.cfg.clone());
            apply_runtime_admin_password(&state);
            if !state.password_set() {
                eprintln!("cg-server: warning: admin authentication is disabled ({ADMIN_PASSWORD_ENV} is unset)");
            }
            let mode = if state.assets_ready() {
                "ready"
            } else {
                "setup"
            };
            eprintln!(
                "cg-server: mode={mode} admin={} game={} assets={}",
                args.cfg.admin_bind,
                args.cfg.game_bind,
                state
                    .asset_dir
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|asset_dir| asset_dir.display().to_string())
                    .unwrap_or_else(|| "missing".into()),
            );

            let game_listener = match tokio::net::TcpListener::bind(args.cfg.game_bind).await {
                Ok(listener) => listener,
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::AddrInUse {
                        eprintln!(
                            "cg-server: game port {} already in use — is another \
                             cg-server instance still running?",
                            args.cfg.game_bind
                        );
                    } else {
                        eprintln!("cg-server: game bind {}: {e}", args.cfg.game_bind);
                    }
                    std::process::exit(1);
                }
            };
            // UDP twin of the game port carries low-latency state input and
            // world traffic; a bind failure degrades to TCP-only transport
            // rather than refusing to serve.
            match tokio::net::UdpSocket::bind(args.cfg.game_bind).await {
                Ok(sock) => {
                    let sock = std::sync::Arc::new(sock);
                    state.lobbies.set_udp(sock.clone());
                    tokio::spawn(cg_server::serve_udp(sock, state.lobbies.clone()));
                }
                Err(e) => {
                    eprintln!(
                        "cg-server: UDP bind {}: {e} — multiplayer stays on TCP",
                        args.cfg.game_bind
                    );
                }
            }
            tokio::spawn(cg_server::serve_game(game_listener, state.lobbies.clone()));

            let app = cg_server::build_router(state);
            let listener = match tokio::net::TcpListener::bind(args.cfg.admin_bind).await {
                Ok(listener) => listener,
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::AddrInUse {
                        eprintln!(
                            "cg-server: admin port {} already in use — is another \
                             cg-server instance still running?",
                            args.cfg.admin_bind
                        );
                    } else {
                        eprintln!("cg-server: admin bind {}: {e}", args.cfg.admin_bind);
                    }
                    std::process::exit(1);
                }
            };
            if let Err(e) = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            {
                eprintln!("cg-server: admin serve: {e}");
                std::process::exit(1);
            }
        }
        "mcp" => {
            let proxy = match (args.server_url, args.token) {
                (Some(url), Some(bearer)) => Some((url, bearer)),
                (None, None) => None,
                _ => {
                    eprintln!("--server-url and --token must be given together");
                    std::process::exit(2);
                }
            };
            let state = if proxy.is_none() {
                Some(AppState::init(args.cfg))
            } else {
                None
            };
            cg_server::mcp::stdio_loop(state, proxy).expect("stdio loop");
        }
        _ => usage(),
    }
}
