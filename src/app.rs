//! HTTP routes and shared application state.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Path, Request, State, WebSocketUpgrade};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tokio::sync::Semaphore;

use tracing::Instrument as _;

use crate::config::Config;
use crate::session::{self, SessionContext};

/// Largest client frame accepted on a session socket.
const MAX_CLIENT_MESSAGE_BYTES: usize = 64 * 1024;

/// Shared state used by all request handlers.
#[derive(Debug, Clone)]
pub struct AppState {
    config: Arc<Config>,
    token: Arc<str>,
    sessions: Arc<Semaphore>,
}

impl AppState {
    /// Creates application state from a validated configuration and the bearer token.
    #[must_use]
    pub fn new(config: Config, token: String) -> Self {
        let sessions = Arc::new(Semaphore::new(config.max_sessions));
        Self {
            config: Arc::new(config),
            token: token.into(),
            sessions,
        }
    }
}

/// Builds the HTTP router: `/healthz` is open, everything under `/v1` needs the bearer token.
pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/v1/engines", get(engines))
        .route("/v1/engine-sessions/{profileID}", get(engine_session))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token));
    Router::new()
        .route("/healthz", get(healthz))
        .merge(api)
        // 経路の型だけを span に乗せる。path そのもの（profileID を含む）は乗せない。
        // axum では from_fn はルーティングのあとに動くので MatchedPath が読める
        .layer(middleware::from_fn(otel_request_span))
        .with_state(state)
}

async fn otel_request_span(request: Request, next: Next) -> Response {
    let route = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or_else(String::new, |path| path.as_str().to_owned());
    let span = tracing::info_span!(
        "http.request",
        http.request.method = %request.method(),
        http.route = route,
        http.response.status_code = tracing::field::Empty,
    );
    let response = next.run(request).instrument(span.clone()).await;
    span.record("http.response.status_code", response.status().as_u16());
    response
}

async fn require_token(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let presented = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if presented.is_some_and(|token| constant_time_eq(token.as_bytes(), state.token.as_bytes())) {
        return next.run(request).await;
    }
    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(HttpError {
            code: "unauthorized",
            message: "missing or wrong bearer token",
        }),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

/// Compares without an early exit on the first differing byte.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
            == 0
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

    let Ok(permit) = Arc::clone(&state.sessions).try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HttpError {
                code: "sessionLimit",
                message: "all engine sessions are in use",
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
        .max_message_size(MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            session::run(socket, context).await;
            drop(permit);
        })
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
        AppState::new(
            Config {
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
            },
            TOKEN.to_owned(),
        )
    }

    const TOKEN: &str = "test-token-0123456789";

    async fn status(uri: &str, authorization: Option<&str>) -> axum::response::Response {
        let mut request = Request::builder().uri(uri);
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        router(test_state())
            .oneshot(
                request
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("building request failed: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("router returned an error: {error}"))
    }

    #[tokio::test]
    async fn api_requires_the_bearer_token_but_healthz_does_not() {
        let bearer = format!("Bearer {TOKEN}");
        assert_eq!(status("/healthz", None).await.status(), StatusCode::OK);
        for uri in ["/v1/engines", "/v1/engine-sessions/engine_1"] {
            for authorization in [None, Some("Bearer wrong-token-0123456789"), Some(TOKEN)] {
                let response = status(uri, authorization).await;
                assert_eq!(
                    response.status(),
                    StatusCode::UNAUTHORIZED,
                    "{uri} {authorization:?}"
                );
                assert_eq!(response.headers()["www-authenticate"], "Bearer");
            }
        }
        assert_eq!(
            status("/v1/engines", Some(&bearer)).await.status(),
            StatusCode::OK
        );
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
                    .header("authorization", format!("Bearer {TOKEN}"))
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
                    .header("authorization", format!("Bearer {TOKEN}"))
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
