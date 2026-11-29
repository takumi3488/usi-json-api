//! Shared WebSocket test client helpers.
#![allow(dead_code, reason = "each test binary uses a subset")]

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use usi_json_api::app::{AppState, router};
use usi_json_api::config::{Config, EngineProfile};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub const TOKEN: &str = "integration-test-token";

pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Profile that runs `path` with `args`.
pub fn profile(path: &str, args: &[&str], fixed: &[(&str, &str)]) -> EngineProfile {
    EngineProfile {
        id: "fake".to_owned(),
        name: "Engine".to_owned(),
        path: path.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        working_dir: std::path::Path::new(path)
            .parent()
            .map_or_else(|| "/".to_owned(), |dir| dir.display().to_string()),
        memory_limit_mb: None,
        fixed_options: fixed
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
        client_options: vec!["MultiPV".to_owned(), "USI_Ponder".to_owned()],
    }
}

/// Serves one engine profile on a random port; returns its session URL.
pub async fn serve(profile: EngineProfile, tweak: impl FnOnce(&mut Config)) -> String {
    let mut config = Config {
        engines: vec![profile],
        ..Config::default()
    };
    tweak(&mut config);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("bind: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("local_addr: {error}"));
    tokio::spawn(async move {
        if let Err(error) =
            axum::serve(listener, router(AppState::new(config, TOKEN.to_owned()))).await
        {
            panic!("server: {error}");
        }
    });
    format!("ws://{address}/v1/engine-sessions/fake")
}

/// Opens a session with the test bearer token.
pub async fn try_connect(url: &str) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let mut request = url.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {TOKEN}")
            .parse()
            .unwrap_or_else(|error| panic!("header: {error}")),
    );
    Ok(tokio_tungstenite::connect_async(request).await?.0)
}

pub async fn connect(url: &str) -> (Socket, String) {
    let mut socket = try_connect(url)
        .await
        .unwrap_or_else(|error| panic!("connect: {error}"));
    let hello = recv(&mut socket).await;
    assert_eq!(hello["type"], "hello");
    let session_id = hello["sessionID"].as_str().unwrap_or_default().to_owned();
    assert_ne!(session_id, "");
    (socket, session_id)
}

pub async fn send(socket: &mut Socket, value: Value) {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .unwrap_or_else(|error| panic!("send: {error}"));
}

/// Next JSON frame; `Value::Null` when the socket closed.
pub async fn recv(socket: &mut Socket) -> Value {
    loop {
        let frame = tokio::time::timeout(TIMEOUT, socket.next())
            .await
            .unwrap_or_else(|_| panic!("no frame within {TIMEOUT:?}"));
        match frame {
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(text.as_str())
                    .unwrap_or_else(|error| panic!("json: {error}"));
            }
            Some(Ok(Message::Close(_)) | Err(_)) | None => return Value::Null,
            Some(Ok(_)) => {}
        }
    }
}

/// Collects frames until one with `type == until` (inclusive).
pub async fn until(socket: &mut Socket, until: &str) -> Vec<Value> {
    let mut frames = Vec::new();
    loop {
        let frame = recv(socket).await;
        assert!(!frame.is_null(), "closed before {until}: {frames:?}");
        let done = frame["type"] == until;
        frames.push(frame);
        if done {
            return frames;
        }
    }
}

pub async fn start_game(socket: &mut Socket) {
    send(socket, json!({"type": "prepare"})).await;
    until(socket, "ready").await;
    send(socket, json!({"type": "newGame"})).await;
    until(socket, "gameStarted").await;
}

pub fn clock() -> Value {
    json!({"btime": 1000, "wtime": 1000, "byoyomi": 1000})
}
