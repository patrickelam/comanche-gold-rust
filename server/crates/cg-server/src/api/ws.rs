//! WebSocket handlers: `/ws/lobbies` streams the lobby event feed and
//! `/ws/editor/{id}` streams per-mission editor events. Split from
//! `api.rs`.

use super::S;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path as AxumPath, State, WebSocketUpgrade};
use axum::response::IntoResponse;

pub(super) async fn ws_lobbies(State(state): State<S>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket| lobby_ws(socket, state))
}

pub(super) async fn lobby_ws(mut socket: WebSocket, state: S) {
    // Send the current list first, then stream manager events.
    let initial = serde_json::json!({"type": "lobby_list", "lobbies": state.lobbies.list_json()});
    if socket
        .send(Message::Text(initial.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    let mut rx = state.lobbies.subscribe();
    loop {
        tokio::select! {
            recv_result = rx.recv() => {
                match recv_result {
                    Ok(event) => {
                        if socket.send(Message::Text(event.to_string().into())).await.is_err() {
                            return;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => return,
                    Some(Err(_)) => return,
                    _ => {}
                }
            }
        }
    }
}

pub(super) async fn ws_editor(State(state): State<S>, AxumPath(mission_id): AxumPath<String>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket| editor_ws(socket, state, mission_id))
}

pub(super) async fn editor_ws(mut socket: WebSocket, state: S, mission_id: String) {
    let _ = socket
        .send(Message::Text(
            serde_json::json!({"type": "subscribed", "mission_id": mission_id}).to_string().into(),
        ))
        .await;
    let mut rx = state.editor_subscribe();
    loop {
        tokio::select! {
            recv_result = rx.recv() => {
                match recv_result {
                    Ok(event) => {
                        if event.get("mission_id").and_then(|id| id.as_str()) != Some(mission_id.as_str()) {
                            continue;
                        }
                        if socket.send(Message::Text(event.to_string().into())).await.is_err() {
                            return;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => return,
                    Some(Err(_)) => return,
                    _ => {}
                }
            }
        }
    }
}
