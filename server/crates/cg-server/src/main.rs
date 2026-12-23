//! `cg-server` binary entry point: `serve` (admin+game ports) and `mcp`
//! (stdio JSON-RPC) subcommands. Hand-rolled flag parsing keeps the
//! dependency surface minimal.

use cg_server::{AppState, ServerConfig};
use std::path::PathBuf;

fn usage() -> ! {
    eprintln!(
        "cg-server — Comanche Gold dedicated server\n\n\
         USAGE:\n  \
         cg-server serve [--assets <dir>] [--data <dir>] \\\n    \
         [--admin-bind <addr>] [--game-bind <addr>] [--web-dir <dir>]\n  \
         cg-server mcp   [--assets <dir>] [--data <dir>] \\\n    \
         [--server-url <url> --token <token>]\n\n\
         Flags: --assets/--data apply to both subcommands. --admin-bind,\n\
         --game-bind, --web-dir are serve-only; --server-url/--token are\n\
         mcp-only (proxy mode, must be given together).\n\n\
         Defaults: --data data --admin-bind 127.0.0.1:8080 --game-bind 0.0.0.0:7777\n\
         Assets resolve in order: --assets, /assets, <data>/assets."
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
            let mode = if state.password_set() { "ready" } else { "setup" };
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
            if let Err(e) = axum::serve(listener, app).await {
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
