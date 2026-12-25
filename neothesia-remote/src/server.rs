//! Serves the web client and connects it to the engine

use std::path::PathBuf;

use axum::{
    Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tokio::sync::{broadcast::error::RecvError, oneshot};

use crate::{
    engine::{Command, Handle},
    protocol::ClientMessage,
};

const FILES: [(&str, &str); 6] = [
    ("index.html", "text/html; charset=utf-8"),
    ("style.css", "text/css; charset=utf-8"),
    ("app.js", "text/javascript; charset=utf-8"),
    ("neothesia_web.js", "text/javascript; charset=utf-8"),
    ("neothesia_web_bg.wasm", "application/wasm"),
    // Only there when the Android app was built, handy to install it from the phone's browser
    (
        "neothesia-remote.apk",
        "application/vnd.android.package-archive",
    ),
];

/// Client messages are tiny
const MAX_MESSAGE: usize = 16 * 1024;

#[derive(Clone)]
struct App {
    engine: Handle,
    web_dir: PathBuf,
}

pub fn router(engine: Handle, web_dir: PathBuf) -> Router {
    Router::new()
        .route("/", get(|state| file(state, Path("index.html".into()))))
        .route("/{file}", get(file))
        .route("/song/{id}", get(song))
        .route("/ws", get(connect))
        .with_state(App { engine, web_dir })
}

async fn file(State(app): State<App>, Path(name): Path<String>) -> Response {
    let Some((name, content_type)) = FILES.iter().find(|(file, _)| *file == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match std::fs::read(app.web_dir.join(name)) {
        Ok(bytes) => {
            // Clients should notice an update right away
            let headers = [
                (header::CONTENT_TYPE, *content_type),
                (header::CACHE_CONTROL, "no-cache"),
            ];
            (headers, bytes).into_response()
        }
        Err(err) => {
            log::error!("{}/{name}: {err}", app.web_dir.display());
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

async fn song(State(app): State<App>, Path(id): Path<u64>) -> Response {
    let song = app.engine.song.lock().unwrap();
    match &*song {
        Some((current, bytes)) if *current == id => (
            [
                (header::CONTENT_TYPE, "audio/midi"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes.clone(),
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn connect(
    State(app): State<App>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !is_same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade
        .max_message_size(MAX_MESSAGE)
        .on_upgrade(|socket| client(socket, app.engine))
}

/// Browsers let any website open a socket to a local address, so check who is asking
fn is_same_origin(headers: &HeaderMap) -> bool {
    let get = |name| headers.get(name).and_then(|value| value.to_str().ok());
    match (get(header::ORIGIN), get(header::HOST)) {
        (Some(origin), Some(host)) => origin
            .split_once("://")
            .is_some_and(|(_, origin)| origin.eq_ignore_ascii_case(host)),
        // Not a browser
        (None, _) => true,
        _ => false,
    }
}

/// Tells the engine that the client left, however the connection ends
struct Joined(Handle);

impl Drop for Joined {
    fn drop(&mut self) {
        self.0.commands.send(Command::Leave).ok();
    }
}

async fn client(mut socket: WebSocket, engine: Handle) {
    // Subscribe before the snapshot, so nothing is missed in between
    let mut messages = engine.messages.subscribe();
    let (reply, snapshot) = oneshot::channel();
    if engine.commands.send(Command::Join(reply)).is_err() {
        return;
    }
    let _joined = Joined(engine.clone());
    if !send_snapshot(&mut socket, snapshot).await {
        return;
    }

    // Finds clients that went away without a goodbye, like a phone that lost Wi-Fi
    let mut ping = tokio::time::interval(PING_INTERVAL);
    let mut last_heard = tokio::time::Instant::now();

    loop {
        tokio::select! {
            message = messages.recv() => match message {
                Ok(text) => {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let (reply, snapshot) = oneshot::channel();
                    engine.commands.send(Command::Snapshot(reply)).ok();
                    if !send_snapshot(&mut socket, snapshot).await {
                        return;
                    }
                }
                Err(RecvError::Closed) => return,
            },
            message = socket.recv() => {
                last_heard = tokio::time::Instant::now();
                match message {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<ClientMessage>(&text) {
                            Ok(message) => {
                                engine.commands.send(Command::Client(message)).ok();
                            }
                            Err(err) => log::warn!("Bad message from a client: {err}"),
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => {}
                }
            }
            _ = ping.tick() => {
                if last_heard.elapsed() > PING_INTERVAL * 3
                    || socket.send(Message::Ping(Default::default())).await.is_err()
                {
                    return;
                }
            }
        }
    }
}

const PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

async fn send_snapshot(socket: &mut WebSocket, snapshot: oneshot::Receiver<Vec<String>>) -> bool {
    let Ok(messages) = snapshot.await else {
        return false;
    };
    for message in messages {
        if socket.send(Message::Text(message.into())).await.is_err() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(origin: Option<&str>, host: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        if let Some(origin) = origin {
            headers.insert(header::ORIGIN, origin.parse().unwrap());
        }
        headers
    }

    #[test]
    fn only_its_own_page_may_connect() {
        let host = "192.168.1.5:8700";
        assert!(is_same_origin(&headers(
            Some("http://192.168.1.5:8700"),
            host
        )));
        assert!(is_same_origin(&headers(None, host)));
        assert!(!is_same_origin(&headers(Some("https://example.com"), host)));
        assert!(!is_same_origin(&headers(
            Some("http://192.168.1.5:9000"),
            host
        )));
        assert!(!is_same_origin(&headers(Some("null"), host)));
    }
}
