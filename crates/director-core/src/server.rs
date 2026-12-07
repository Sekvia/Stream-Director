//! Local web server (127.0.0.1 only) that serves the overlay page to OBS, hands out Anam session
//! tokens, and carries messages between the engine and the overlay over a WebSocket.

use crate::anam::{self, Look};
use crate::engine::Director;
use crate::events::{LogLevel, OverlayEvent};
use crate::secrets::{self, SecretKey};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::atomic::Ordering;

const OVERLAY_HTML: &str = include_str!("../../../overlay/index.html");
const OVERLAY_JS: &str = include_str!("../../../overlay/overlay.js");
const ANAM_JS: &str = include_str!("../../../overlay/vendor/anam.js");

#[derive(Deserialize)]
struct KeyQuery {
    #[serde(default)]
    k: String,
    #[serde(default)]
    look: String,
}

fn authorized(d: &Director, k: &str) -> bool {
    let expected = d.settings().overlay_key;
    !expected.is_empty() && k == expected
}

pub async fn serve(director: Director) {
    let port = director.settings().server_port;
    let app = Router::new()
        .route("/overlay", get(overlay_page))
        .route("/overlay/overlay.js", get(|| async { js(OVERLAY_JS) }))
        .route("/overlay/anam.js", get(|| async { js(ANAM_JS) }))
        .route("/api/session-token", get(session_token))
        .route("/ws", get(ws_upgrade))
        .route("/health", get(|| async { "ok" }))
        .with_state(director.clone());
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => {
            director.log(LogLevel::Info, format!("Overlay server on http://{addr}"));
            if let Err(e) = axum::serve(listener, app).await {
                director.log(LogLevel::Error, format!("Overlay server stopped: {e}"));
            }
        }
        Err(e) => director.log(
            LogLevel::Error,
            format!("Can't start the overlay server on port {port} ({e}). Is Stream Director already running? You can change the port in Settings."),
        ),
    }
}

fn js(body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

async fn overlay_page(State(d): State<Director>, Query(q): Query<KeyQuery>) -> Response {
    if !authorized(&d, &q.k) {
        return (
            StatusCode::FORBIDDEN,
            "Wrong or missing overlay key: copy the overlay URL from Stream Director again.",
        )
            .into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        OVERLAY_HTML,
    )
        .into_response()
}

async fn session_token(State(d): State<Director>, Query(q): Query<KeyQuery>) -> Response {
    if !authorized(&d, &q.k) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(key) = secrets::get(SecretKey::Anam) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "No Anam API key saved in Stream Director"})),
        )
            .into_response();
    };
    let s = d.settings();
    match anam::session_token(&d.inner.http, &key, &s, Look::parse(&q.look)).await {
        Ok(token) => Json(serde_json::json!({ "sessionToken": token })).into_response(),
        Err(e) => {
            d.log(LogLevel::Error, format!("{e}"));
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn ws_upgrade(
    State(d): State<Director>,
    Query(q): Query<KeyQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !authorized(&d, &q.k) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.on_upgrade(move |socket| overlay_socket(d, socket))
}

async fn overlay_socket(d: Director, socket: WebSocket) {
    d.inner.overlay_clients.fetch_add(1, Ordering::Relaxed);
    let (mut tx, mut rx) = socket.split();
    let mut commands = d.inner.overlay_tx.subscribe();

    // If the director is running, the new overlay should start the avatar right away.
    if let Some(cmd) = d.session_command() {
        if let Ok(text) = serde_json::to_string(&cmd) {
            let _ = tx.send(Message::Text(text.into())).await;
        }
    }

    // Commands go as JSON text; co-host mic sound goes as binary messages (16 kHz mono PCM).
    let mut mic = d.inner.mic_tx.subscribe();
    let send_task = tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            let msg = tokio::select! {
                cmd = commands.recv() => match cmd {
                    Ok(cmd) => match serde_json::to_string(&cmd) {
                        Ok(text) => Message::Text(text.into()),
                        Err(_) => continue,
                    },
                    Err(RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                pcm = mic.recv() => match pcm {
                    Ok(pcm) => Message::Binary(pcm.as_ref().clone().into()),
                    Err(RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
            };
            if tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = rx.next().await {
        if let Message::Text(text) = msg {
            match serde_json::from_str::<OverlayEvent>(&text) {
                Ok(ev) => d.overlay_event(ev),
                Err(e) => d.log(LogLevel::Warn, format!("Unknown overlay message: {e}")),
            }
        }
    }
    send_task.abort();
    d.inner.overlay_clients.fetch_sub(1, Ordering::Relaxed);
    d.log(LogLevel::Info, "Overlay disconnected");
}
