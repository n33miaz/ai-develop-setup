//! Cleanup of the scratch folder behind a queue API fixture.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use futures_util::SinkExt;
use std::time::Duration;
use support::{Bench, HeldWrite, authenticated, bounded, command};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn queue_fixture_removes_its_scratch_after_the_server_closes() {
    let bench = Bench::new("queue-fixture-cleanup");
    let path = bench.scratch.path().to_owned();
    let fixture = bench.fixture(bench.bind_or_pending()).await;

    drop(bench);
    assert!(path.is_dir(), "the running server keeps its scratch folder");

    fixture.close().await;
    assert!(
        !path.exists(),
        "the fixture removes the scratch folder after closing the server"
    );
}

#[tokio::test]
async fn queue_fixture_keeps_its_scratch_while_an_aborted_client_write_finishes() {
    let bench = Bench::new("queue-fixture-client-cleanup");
    let path = bench.scratch.path().to_owned();
    let fixture = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&fixture).await;

    let (entered, writing) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    *bench.anchor.hold_write.lock().unwrap() = Some(HeldWrite {
        entered,
        release: held,
    });
    let start = command("queue.start", bench.params());
    bounded(ws.send(Message::Text(start.to_string().into())))
        .await
        .unwrap();
    bounded(writing).await.unwrap();

    drop(bench);
    bounded(fixture.close()).await;
    assert!(
        path.is_dir(),
        "the in-flight write keeps its scratch folder"
    );

    release.send(()).unwrap();
    bounded(async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}
