//! Minimal WebSocket behavior until engine process handling is implemented.

use axum::extract::ws::{Message, WebSocket};

use crate::protocol::{
    ClientMessage, ErrorCode, ServerEvent, ServerFrame, validate_client_message,
};

/// Context needed to identify a new socket session.
pub(crate) struct SessionContext {
    pub(crate) profile_id: String,
}

pub(crate) async fn run(mut socket: WebSocket, context: SessionContext) {
    let session_id = uuid::Uuid::new_v4().to_string();
    let hello = ServerFrame {
        session_id: session_id.clone(),
        event: ServerEvent::Hello {
            profile_id: context.profile_id,
        },
    };
    if !send_frame(&mut socket, hello).await {
        return;
    }

    while let Some(frame) = socket.recv().await {
        match frame {
            Ok(Message::Text(text)) => {
                let event = match serde_json::from_str::<ClientMessage>(text.as_str()) {
                    Ok(message) if validate_client_message(&message).is_ok() => {
                        ServerEvent::Error {
                            code: ErrorCode::NotReady,
                            message: "engine session is not implemented in this build".to_owned(),
                            search_id: None,
                        }
                    }
                    _ => ServerEvent::Error {
                        code: ErrorCode::InvalidRequest,
                        message: "invalid client message".to_owned(),
                        search_id: None,
                    },
                };
                if !send_frame(
                    &mut socket,
                    ServerFrame {
                        session_id: session_id.clone(),
                        event,
                    },
                )
                .await
                {
                    break;
                }
            }
            Ok(Message::Binary(_)) => {
                let event = ServerEvent::Error {
                    code: ErrorCode::InvalidRequest,
                    message: "text frames are required".to_owned(),
                    search_id: None,
                };
                if !send_frame(
                    &mut socket,
                    ServerFrame {
                        session_id: session_id.clone(),
                        event,
                    },
                )
                .await
                {
                    break;
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
        }
    }
}

async fn send_frame(socket: &mut WebSocket, frame: ServerFrame) -> bool {
    let Ok(text) = serde_json::to_string(&frame) else {
        return false;
    };
    socket.send(Message::Text(text.into())).await.is_ok()
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    use crate::app::{AppState, router};
    use crate::config::{Config, EngineProfile};

    #[tokio::test]
    async fn websocket_sends_hello_then_invalid_request_for_garbage() {
        let config = Config {
            engines: vec![EngineProfile {
                id: "engine_1".to_owned(),
                name: "Example Engine".to_owned(),
                path: "/engine".to_owned(),
                args: Vec::new(),
                working_dir: "/".to_owned(),
                memory_limit_mb: None,
                fixed_options: std::collections::BTreeMap::new(),
                client_options: Vec::new(),
            }],
            ..Config::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|error| panic!("binding test listener failed: {error}"));
        let address = listener
            .local_addr()
            .unwrap_or_else(|error| panic!("reading test listener address failed: {error}"));
        let app: Router = router(AppState::new(config));
        let server = tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, app).await {
                panic!("test server failed: {error}");
            }
        });
        let connection =
            tokio_tungstenite::connect_async(format!("ws://{address}/v1/engine-sessions/engine_1"))
                .await;
        let (mut socket, _) =
            connection.unwrap_or_else(|error| panic!("connecting test websocket failed: {error}"));
        let hello = socket
            .next()
            .await
            .unwrap_or_else(|| panic!("websocket closed before hello"))
            .unwrap_or_else(|error| panic!("receiving hello failed: {error}"));
        let Message::Text(hello) = hello else {
            panic!("expected hello text frame");
        };
        let hello: serde_json::Value = serde_json::from_str(hello.as_str())
            .unwrap_or_else(|error| panic!("decoding hello failed: {error}"));
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["profileID"], "engine_1");
        let session_id = hello["sessionID"].as_str();
        assert!(session_id.is_some_and(|id| !id.is_empty()));

        socket
            .send(Message::Text("garbage".into()))
            .await
            .unwrap_or_else(|error| panic!("sending malformed request failed: {error}"));
        let response = socket
            .next()
            .await
            .unwrap_or_else(|| panic!("websocket closed before error response"))
            .unwrap_or_else(|error| panic!("receiving error response failed: {error}"));
        let Message::Text(response) = response else {
            panic!("expected error text frame");
        };
        let response: serde_json::Value = serde_json::from_str(response.as_str())
            .unwrap_or_else(|error| panic!("decoding error response failed: {error}"));
        assert_eq!(response["type"], "error");
        assert_eq!(response["code"], "invalidRequest");
        assert_eq!(response["sessionID"], hello["sessionID"]);
        drop(socket);
        server.abort();
    }
}
