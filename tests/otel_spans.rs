// span の中身の検証: 経路の型が乗り、path そのもの（profileID）は乗らない
use std::sync::{Arc, Mutex};

use axum::{body::Body, http::Request};
use tower::ServiceExt as _;
use tracing_subscriber::{Layer, Registry, layer::SubscriberExt};
use usi_json_api::app::{AppState, router};
use usi_json_api::config::Config;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<(String, String)>>>);

impl<S> Layer<S> for Capture
where
    S: tracing::Subscriber,
{
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _id: &tracing::span::Id,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut values = Vec::new();
        attrs.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                values.push((field.name().to_owned(), format!("{value:?}")));
            },
        );
        if let Ok(mut guard) = self.0.lock() {
            guard.extend(values);
        }
    }
}

#[tokio::test]
async fn span_has_route_template_not_raw_path() {
    let capture = Capture::default();
    let subscriber = Registry::default().with(capture.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = router(AppState::new(Config::default(), "t".into()));
    for uri in ["/healthz", "/v1/engine-sessions/secret-profile-123"] {
        let req = Request::builder()
            .uri(uri)
            .body(Body::empty())
            .unwrap_or_else(|error| panic!("building request failed: {error}"));
        let _ = app
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|error| panic!("router returned an error: {error}"));
    }
    let values = capture
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let routes: Vec<&str> = values
        .iter()
        .filter(|(k, _)| k == "http.route")
        .map(|(_, v)| v.trim_matches('"'))
        .collect();
    assert!(
        routes.contains(&"/healthz"),
        "healthz route missing: {routes:?}"
    );
    assert!(
        routes.iter().any(|r| r.contains("{profileID}")),
        "template missing: {routes:?}"
    );
    assert!(
        !routes.iter().any(|r| r.contains("secret-profile-123")),
        "raw path leaked: {routes:?}"
    );
}
