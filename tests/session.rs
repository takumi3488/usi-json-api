//! End-to-end WebSocket sessions against the fake USI engine (`src/bin/fake-usi-engine.rs`).

mod common;

use std::time::Duration;

use common::{clock, connect, recv, send, start_game, until};
use serde_json::{Value, json};
use usi_json_api::config::{Config, EngineProfile};

async fn serve(args: &[&str], tweak: impl FnOnce(&mut Config)) -> String {
    common::serve(fake(args), tweak).await
}

fn fake(args: &[&str]) -> EngineProfile {
    common::profile(
        env!("CARGO_BIN_EXE_fake-usi-engine"),
        args,
        &[("Threads", "1")],
    )
}

/// `searchID` of every `info string go <n>` frame, keyed by n.
fn go_markers(frames: &[Value]) -> Vec<(String, String)> {
    frames
        .iter()
        .filter(|frame| frame["type"] == "info")
        .filter_map(|frame| {
            let marker = frame["string"].as_str()?.strip_prefix("go ")?;
            Some((marker.to_owned(), frame["searchID"].as_str()?.to_owned()))
        })
        .collect()
}

#[tokio::test]
async fn normal_search_ends_with_bestmove_and_every_frame_has_the_session_id() {
    let url = serve(&["--think-ms", "100"], |_| {}).await;
    let (mut socket, session_id) = connect(&url).await;
    start_game(&mut socket).await;
    send(
        &mut socket,
        json!({"type": "go", "searchID": "s1", "position": "startpos", "moves": [], "mode": "normal", "clock": clock()}),
    )
    .await;
    let frames = until(&mut socket, "bestmove").await;
    assert_eq!(frames[0]["type"], "searchStarted");
    assert!(
        frames
            .iter()
            .all(|frame| frame["sessionID"] == session_id.as_str())
    );
    let bestmove = frames.last().unwrap_or(&Value::Null);
    assert_eq!(bestmove["searchID"], "s1");
    assert_eq!(bestmove["move"], "2g2f");
    assert_eq!(bestmove["stopped"], false);
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "info" && frame["score"]["cp"].is_i64())
    );
}

#[tokio::test]
async fn late_output_after_stop_is_never_attributed_to_the_next_search() {
    let url = serve(&["--stop-delay-ms", "300"], |_| {}).await;
    let (mut socket, _) = connect(&url).await;
    start_game(&mut socket).await;
    send(
        &mut socket,
        json!({"type": "go", "searchID": "a1", "position": "startpos", "moves": [], "mode": "analysis"}),
    )
    .await;
    until(&mut socket, "searchStarted").await;
    // Switch position while a1 is still running: the server stops a1 and queues a2.
    send(
        &mut socket,
        json!({"type": "go", "searchID": "a2", "position": "startpos", "moves": ["7g7f"], "mode": "analysis"}),
    )
    .await;
    let first = until(&mut socket, "bestmove").await;
    let bestmove = first.last().unwrap_or(&Value::Null);
    assert_eq!(bestmove["searchID"], "a1");
    assert_eq!(bestmove["stopped"], true);
    assert!(
        first
            .iter()
            .filter(|frame| frame["type"] == "info")
            .all(|frame| frame["searchID"] == "a1"),
        "late info after stop must stay with a1"
    );

    let second = until(&mut socket, "searchStarted").await;
    assert_eq!(second.last().unwrap_or(&Value::Null)["searchID"], "a2");
    send(&mut socket, json!({"type": "stop", "searchID": "a2"})).await;
    let second = until(&mut socket, "bestmove").await;
    assert_eq!(second.last().unwrap_or(&Value::Null)["searchID"], "a2");
    let mut markers = go_markers(&first);
    markers.extend(go_markers(&second));
    assert_eq!(
        markers,
        [
            ("1".to_owned(), "a1".to_owned()),
            ("2".to_owned(), "a2".to_owned())
        ]
    );
}

#[tokio::test]
async fn premature_ponder_bestmove_is_ignored_until_ponderhit() {
    let url = serve(&["--premature-bestmove", "--think-ms", "100"], |_| {}).await;
    let (mut socket, _) = connect(&url).await;
    start_game(&mut socket).await;
    send(
        &mut socket,
        json!({"type": "go", "searchID": "p1", "position": "startpos", "moves": ["7g7f", "3c3d"], "mode": "ponder", "clock": clock()}),
    )
    .await;
    until(&mut socket, "searchStarted").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    send(&mut socket, json!({"type": "ponderhit", "searchID": "p1"})).await;
    let frames = until(&mut socket, "bestmove").await;
    let bestmove = frames.last().unwrap_or(&Value::Null);
    assert_eq!(bestmove["searchID"], "p1");
    assert_eq!(
        bestmove["move"], "2g2f",
        "the premature 7g7f must be dropped"
    );
    assert_eq!(bestmove["stopped"], false);
}

#[tokio::test]
async fn engine_crash_ends_the_search_with_an_error_and_closes() {
    let url = serve(&["--crash-on-go", "1"], |_| {}).await;
    let (mut socket, _) = connect(&url).await;
    start_game(&mut socket).await;
    send(
        &mut socket,
        json!({"type": "go", "searchID": "s1", "position": "startpos", "moves": [], "mode": "normal", "clock": clock()}),
    )
    .await;
    let frames = until(&mut socket, "error").await;
    let error = frames.last().unwrap_or(&Value::Null);
    assert_eq!(error["code"], "engineExited");
    assert_eq!(error["searchID"], "s1");
    let last = recv(&mut socket).await;
    assert_eq!(last["code"], "engineExited");
    assert!(recv(&mut socket).await.is_null(), "session must close");
}

#[tokio::test]
async fn engine_output_that_is_not_utf8_does_not_end_the_session() {
    let url = serve(&["--shift-jis"], |_| {}).await;
    let (mut socket, _) = connect(&url).await;
    start_game(&mut socket).await;
    for search_id in ["s1", "s2"] {
        send(
            &mut socket,
            json!({"type": "go", "searchID": search_id, "position": "startpos", "moves": [], "mode": "normal", "clock": clock()}),
        )
        .await;
        let frames = until(&mut socket, "bestmove").await;
        assert_eq!(frames.last().unwrap_or(&Value::Null)["searchID"], search_id);
        assert!(
            frames
                .iter()
                .filter_map(|frame| frame["string"].as_str())
                .any(|text| text.contains('\u{fffd}')),
            "the undecodable text is shown with replacement characters: {frames:?}"
        );
    }
}

#[tokio::test]
async fn missing_readyok_times_out() {
    let url = serve(&["--never-readyok"], |config| config.ready_timeout_secs = 1).await;
    let (mut socket, _) = connect(&url).await;
    send(&mut socket, json!({"type": "prepare"})).await;
    let frame = recv(&mut socket).await;
    assert_eq!(frame["code"], "timeout");
    assert!(recv(&mut socket).await.is_null());
}

#[tokio::test]
async fn silent_client_loses_its_lease() {
    let url = serve(&[], |config| {
        config.lease_secs = 1;
        config.ping_interval_secs = 1;
    })
    .await;
    let (mut socket, _) = connect(&url).await;
    // Not reading means no pongs: the lease runs out.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let frame = recv(&mut socket).await;
    assert_eq!(frame["code"], "leaseExpired");
}

#[tokio::test]
async fn reconnect_gets_a_new_generation() {
    let url = serve(&[], |_| {}).await;
    let (first, first_id) = connect(&url).await;
    drop(first);
    let (_second, second_id) = connect(&url).await;
    assert_ne!(first_id, second_id);
}

#[tokio::test]
async fn disconnect_ends_the_engine_process() {
    let tag = format!("usi-e2e-tag-{}", std::process::id());
    let url = serve(&[tag.as_str()], |_| {}).await;
    let (socket, _) = connect(&url).await;
    assert!(
        engine_running(&tag).await,
        "engine should run while connected"
    );
    drop(socket);
    for _ in 0..50 {
        if !engine_running(&tag).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("engine still running after disconnect");
}

async fn engine_running(tag: &str) -> bool {
    tokio::process::Command::new("pgrep")
        .args(["-f", tag])
        .output()
        .await
        .is_ok_and(|output| output.status.success())
}

#[tokio::test]
async fn session_limit_rejects_extra_connections_until_one_ends() {
    let url = serve(&[], |config| config.max_sessions = 1).await;
    let (first, _) = connect(&url).await;
    let rejected = common::try_connect(&url).await;
    let Err(tokio_tungstenite::tungstenite::Error::Http(response)) = rejected else {
        panic!("second session must be refused, got {rejected:?}");
    };
    assert_eq!(response.status(), 503);
    drop(first);
    for _ in 0..50 {
        if common::try_connect(&url).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("slot not released after disconnect");
}

#[tokio::test]
async fn wrong_token_is_refused_before_any_engine_starts() {
    let url = serve(&[], |_| {}).await;
    let rejected = tokio_tungstenite::connect_async(url.as_str()).await;
    let Err(tokio_tungstenite::tungstenite::Error::Http(response)) = rejected else {
        panic!("unauthenticated session must be refused, got {rejected:?}");
    };
    assert_eq!(response.status(), 401);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn memory_limit_applies_to_the_engine_process() {
    let mut profile = fake(&[]);
    profile.memory_limit_mb = Some(1);
    let url = common::serve(profile, |_| {}).await;
    let (mut socket, _) = connect(&url).await;
    let frame = recv(&mut socket).await;
    assert_eq!(
        frame["code"], "engineExited",
        "1 MiB address space cannot run the engine"
    );
}
