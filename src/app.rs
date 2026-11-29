//! HTTP routes and shared application state.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Path, Request, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::config::Config;
use crate::session::{self, SessionContext};

/// Shared, immutable configuration used by all request handlers.
#[derive(Debug, Clone)]
pub struct AppState {
    config: Arc<Config>,
}

impl AppState {
    /// Creates application state from a validated configuration.
    #[must_use]
    pub fn new(config: Config) -> Self {
        Self {
            config: Arc::new(config),
        }
    }
}

/// Builds the HTTP router for liveness, engine discovery, and WebSocket sessions.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/engines", get(engines))
        .route("/v1/engine-sessions/{profileID}", get(engine_session))
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

#[derive(Serialize)]
struct EngineListResponse {
    engines: Vec<EngineListEntry>,
}

#[derive(Serialize)]
struct EngineListEntry {
    id: String,
    name: String,
}

async fn engines(State(state): State<AppState>) -> Json<EngineListResponse> {
    Json(EngineListResponse {
        engines: state
            .config
            .engines
            .iter()
            .map(|profile| EngineListEntry {
                id: profile.id.clone(),
                name: profile.name.clone(),
            })
            .collect(),
    })
}

#[derive(Serialize)]
struct HttpError {
    code: &'static str,
    message: &'static str,
}

async fn engine_session(
    State(state): State<AppState>,
    Path(profile_id): Path<String>,
    request: Request,
) -> Response {
    let Some(profile) = state
        .config
        .engines
        .iter()
        .find(|profile| profile.id == profile_id)
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(HttpError {
                code: "notFound",
                message: "unknown engine profile",
            }),
        )
            .into_response();
    };

    let (mut parts, _) = request.into_parts();
    let websocket = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(websocket) => websocket,
        Err(rejection) => return rejection.into_response(),
    };
    let context = SessionContext {
        profile: profile.clone(),
        config: Arc::clone(&state.config),
    };
    websocket
        .on_upgrade(move |socket| session::run(socket, context))
        .into_response()
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt as _;

    use crate::app::{AppState, router};
    use crate::config::{Config, EngineProfile};

    fn test_state() -> AppState {
        AppState::new(Config {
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
        })
    }

    #[tokio::test]
    async fn health_endpoint_returns_ok() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("building request failed: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("router returned an error: {error}"));
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap_or_else(|error| panic!("reading response body failed: {error}"));
        assert_eq!(body.as_ref(), b"ok");
    }

    #[tokio::test]
    async fn engines_endpoint_returns_profiles() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/v1/engines")
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("building request failed: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("router returned an error: {error}"));
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap_or_else(|error| panic!("reading response body failed: {error}"));
        let value: serde_json::Value = serde_json::from_slice(&body)
            .unwrap_or_else(|error| panic!("decoding response JSON failed: {error}"));
        assert_eq!(
            value,
            serde_json::json!({"engines":[{"id":"engine_1","name":"Example Engine"}]})
        );
    }

    #[tokio::test]
    async fn unknown_profile_returns_json_404() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/v1/engine-sessions/missing")
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("building request failed: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("router returned an error: {error}"));
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap_or_else(|error| panic!("reading response body failed: {error}"));
        let value: serde_json::Value = serde_json::from_slice(&body)
            .unwrap_or_else(|error| panic!("decoding response JSON failed: {error}"));
        assert_eq!(
            value,
            serde_json::json!({"code":"notFound","message":"unknown engine profile"})
        );
    }
}
