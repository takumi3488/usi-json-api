//! End-to-end run against a real USI engine. Not part of the default test run: set
//! `USI_E2E_ENGINE` to the engine executable (CI builds `YaneuraOu`'s material edition) and run
//! `cargo test --test real_engine -- --ignored`.

mod common;

use common::{clock, connect, recv, send, until};
use serde_json::{Value, json};
use usi_json_api::protocol::validate_move;

fn last(frames: &[Value]) -> &Value {
    frames.last().unwrap_or(&Value::Null)
}

#[tokio::test]
#[ignore = "needs a real USI engine in USI_E2E_ENGINE"]
async fn real_engine_session() {
    let path = std::env::var("USI_E2E_ENGINE")
        .unwrap_or_else(|_| panic!("USI_E2E_ENGINE must name a USI engine executable"));
    let url = common::serve(
        common::profile(
            &path,
            &[],
            &[
                ("Threads", "1"),
                ("USI_Hash", "16"),
                ("BookFile", "no_book"),
            ],
        ),
        |config| config.info_interval_ms = 50,
    )
    .await;
    let (mut socket, _) = connect(&url).await;

    // prepare + setOptions + newGame
    send(&mut socket, json!({"type": "prepare"})).await;
    let ready = until(&mut socket, "ready").await;
    let options = last(&ready)["options"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(options.iter().any(|option| option["name"] == "MultiPV"));
    send(
        &mut socket,
        json!({"type": "setOptions", "options": {"MultiPV": "2"}}),
    )
    .await;
    until(&mut socket, "ready").await;
    send(&mut socket, json!({"type": "newGame"})).await;
    until(&mut socket, "gameStarted").await;

    // Normal search with two candidates.
    send(
        &mut socket,
        json!({"type": "go", "searchID": "n1", "position": "startpos", "moves": ["7g7f"], "mode": "normal", "clock": clock()}),
    )
    .await;
    let frames = until(&mut socket, "bestmove").await;
    let bestmove = last(&frames);
    assert_eq!(bestmove["searchID"], "n1");
    let movement = bestmove["move"].as_str().unwrap_or_default().to_owned();
    assert!(validate_move(&movement).is_ok(), "{bestmove}");
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "info" && frame["multipv"] == 2)
    );
    assert!(
        frames
            .iter()
            .all(|frame| frame["type"] != "info" || frame["searchID"] == "n1")
    );

    // Ponder on the predicted reply, then ponderhit.
    let ponder = bestmove["ponder"].as_str().unwrap_or("8c8d").to_owned();
    send(
        &mut socket,
        json!({"type": "go", "searchID": "p1", "position": "startpos", "moves": ["7g7f", movement, ponder], "mode": "ponder", "clock": clock()}),
    )
    .await;
    until(&mut socket, "searchStarted").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    send(&mut socket, json!({"type": "ponderhit", "searchID": "p1"})).await;
    let frames = until(&mut socket, "bestmove").await;
    assert_eq!(last(&frames)["searchID"], "p1");
    assert_eq!(last(&frames)["stopped"], false);

    // Analysis, then switch position while it runs: a1 ends (stopped), a2 starts.
    send(
        &mut socket,
        json!({"type": "go", "searchID": "a1", "position": "startpos", "moves": [], "mode": "analysis"}),
    )
    .await;
    until(&mut socket, "searchStarted").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    send(
        &mut socket,
        json!({"type": "go", "searchID": "a2", "position": {"sfen": "lnsgkgsnl/1r5b1/ppppppppp/9/9/2P6/PP1PPPPPP/1B5R1/LNSGKGSNL w - 2"}, "moves": [], "mode": "analysis"}),
    )
    .await;
    let frames = until(&mut socket, "bestmove").await;
    assert_eq!(last(&frames)["searchID"], "a1");
    assert_eq!(last(&frames)["stopped"], true);
    let frames = until(&mut socket, "searchStarted").await;
    assert_eq!(last(&frames)["searchID"], "a2");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    send(&mut socket, json!({"type": "stop", "searchID": "a2"})).await;
    let frames = until(&mut socket, "bestmove").await;
    assert_eq!(last(&frames)["searchID"], "a2");
    assert!(
        frames
            .iter()
            .all(|frame| frame["type"] != "info" || frame["searchID"] == "a2")
    );

    send(&mut socket, json!({"type": "gameover", "result": "draw"})).await;
    send(&mut socket, json!({"type": "quit"})).await;
    assert!(recv(&mut socket).await.is_null(), "quit closes the session");
}
