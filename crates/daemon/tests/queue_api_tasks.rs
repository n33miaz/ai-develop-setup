//! Adding tasks through the local API and the start of the next one.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use ads_core::queue::{QueuePolicy, new_local_stopped};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use support::{
    Bench, Counting, add_params, authenticated, bounded, command, connect, exchange, fixture, id,
    queue_result, remote, state, wait_for_queue,
};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn refused_queue_add_never_reaches_the_queue() {
    let counting = Arc::new(Counting::default());
    let f = fixture(Some(counting.clone())).await;
    let params = add_params("queue-add-refusals", "Fix the parser");
    let mut unauthenticated = connect(&f).await;
    let first = command("queue.add", params.clone()).to_string();
    bounded(unauthenticated.send(Message::Text(first.into())))
        .await
        .unwrap();
    assert!(matches!(
        bounded(unauthenticated.next()).await,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &remote(command("queue.add", params.clone()))).await;
    assert_eq!(reply["error"]["code"], -32010);
    let mut forged = params.clone();
    forged["owner_id"] = json!("owner-01");
    let reply = exchange(&mut ws, &command("queue.add", forged)).await;
    assert_eq!(reply["error"]["code"], -32602);
    assert_eq!(counting.0.load(Ordering::SeqCst), 0);
    assert_eq!(counting.1.load(Ordering::SeqCst), 0);
    let reply = exchange(&mut ws, &command("queue.add", params)).await;
    assert_eq!(
        reply["result"],
        json!({"accepted": true, "replayed": false})
    );
    assert_eq!(counting.0.load(Ordering::SeqCst), 1);
    // A local add lets the queue start its next task.
    bounded(async {
        while counting.1.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn add_records_a_task_with_the_queue_stopped_and_enabled() {
    let bench = Bench::new("queue-add-states");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let first = command("queue.add", add_params(&bench.queue, "Fix the parser"));
    let reply = exchange(&mut ws, &first).await;
    assert_eq!(
        reply["result"],
        json!({"accepted": true, "replayed": false})
    );
    let shown = queue_result(&mut ws, &bench.params()).await;
    assert_eq!(shown["state"], "stopped");
    assert_eq!(
        shown["tasks"],
        json!([{
            "id": bench.audit()[1]["data"]["task_id"], "title": "Fix the parser",
            "workspace_alias": "docs", "tool": "claude", "state": "queued"
        }])
    );
    assert_eq!(shown["more_tasks"], false);
    exchange(&mut ws, &command("queue.start", bench.params())).await;
    let second = command("queue.add", add_params(&bench.queue, "Review the docs"));
    assert_eq!(exchange(&mut ws, &second).await["result"]["accepted"], true);
    assert_eq!(
        bench.kinds(),
        ["created:2", "task_created:4", "enabled:1", "task_created:4"]
    );
    let events = bench.audit();
    let created = &events[1];
    assert_eq!(
        created["actor"],
        json!({"kind": "device", "id": "device-01"})
    );
    assert_eq!(created["cause"], first["id"]);
    assert_eq!(created["data_class"], "internal");
    let data = &created["data"];
    assert_eq!(data["queue_id"], bench.queue);
    assert_eq!(data["title"], "Fix the parser");
    assert_eq!(data["workspace_alias"], "docs");
    assert_eq!(data["tool"], "claude");
    assert_eq!(data["state"], "queued");
    assert_eq!(data["attempts"], 0);
    assert_eq!(data["attempt_limit"], 2);
    assert_eq!(
        data["origin"],
        json!({"kind": "manual", "request_id": first["params"]["_meta"]["idempotency_key"]})
    );
    bench.finish(f).await;
}

#[tokio::test]
async fn a_repeated_add_writes_one_task() {
    let bench = Bench::new("queue-add-repeat");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let add = command("queue.add", add_params(&bench.queue, "Fix the parser"));
    assert_eq!(exchange(&mut ws, &add).await["result"]["replayed"], false);
    assert_eq!(exchange(&mut ws, &add).await["result"]["replayed"], true);
    let mut other = add.clone();
    other["params"]["title"] = json!("Another title");
    assert_eq!(exchange(&mut ws, &other).await["error"]["code"], -32012);
    assert_eq!(bench.kinds(), ["created:2", "task_created:4"]);
    // Same key after the cache forgot it: the stream still holds the origin.
    f.close().await;
    let queue = wait_for_queue(|| bench.open_as("owner-01")).await;
    let f = bench.fixture(queue).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(exchange(&mut ws, &add).await["result"]["replayed"], true);
    let mut changed = add.clone();
    changed["params"]["tool"] = json!("codex");
    assert_eq!(exchange(&mut ws, &changed).await["error"]["code"], -32012);
    assert_eq!(bench.kinds(), ["created:2", "task_created:4"]);
    bench.finish(f).await;
}

#[tokio::test]
async fn add_stops_at_the_recorded_manual_window() {
    let bench = Bench::new("queue-add-window");
    let policy: QueuePolicy =
        toml::from_str("attempt_limit = 2\nadmission_limit = 1000\nmanual_window_admissions = 1")
            .unwrap();
    let (_, created) = new_local_stopped(id(&bench.queue), &id("owner-01"), &policy);
    bench.seed(1, "created:2", serde_json::to_value(created).unwrap());
    let f = bench.fixture(bench.open_as("owner-01").unwrap()).await;
    let mut ws = authenticated(&f).await;
    let first = command("queue.add", add_params(&bench.queue, "First task"));
    assert_eq!(exchange(&mut ws, &first).await["result"]["accepted"], true);
    let second = command("queue.add", add_params(&bench.queue, "Second task"));
    assert_eq!(exchange(&mut ws, &second).await["error"]["code"], -32003);
    assert_eq!(bench.kinds(), ["created:2", "task_created:4"]);
    bench.finish(f).await;
}

#[tokio::test]
async fn add_needs_a_created_and_configured_queue() {
    let bench = Bench::new("queue-add-pending");
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    let add = command("queue.add", add_params(&bench.queue, "Fix the parser"));
    assert_eq!(exchange(&mut ws, &add).await["error"]["code"], -32027);
    assert!(bench.audit().is_empty());
    let wrong = command("queue.add", add_params("other-queue", "Fix the parser"));
    assert_eq!(exchange(&mut ws, &wrong).await["error"]["code"], -32026);
    bench.finish(f).await;

    let f = fixture(None).await;
    let mut ws = authenticated(&f).await;
    let add = command("queue.add", add_params("queue-none", "Fix the parser"));
    assert_eq!(exchange(&mut ws, &add).await["error"]["code"], -32015);
}

/// Waits until the queue stream holds `count` events.
async fn wait_for_events(bench: &Bench, count: usize) {
    bounded(async {
        while bench.audit().len() < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_stopped_queue_starts_no_task() {
    let bench = Bench::new("queue-run-stopped");
    let f = bench.fixture_running(bench.open(), true).await;
    let mut ws = authenticated(&f).await;
    let add = command("queue.add", add_params(&bench.queue, "Fix the parser"));
    assert_eq!(exchange(&mut ws, &add).await["result"]["accepted"], true);
    // The service loop runs the stop only after the dispatch that follows the add.
    let stop = exchange(&mut ws, &command("queue.stop", bench.params())).await;
    assert_eq!(stop["result"]["replayed"], true);
    assert_eq!(bench.kinds(), ["created:2", "task_created:4"]);
    bench.finish(f).await;
}

#[tokio::test]
async fn a_task_the_launcher_refuses_is_finished_failed_and_frees_the_queue() {
    let bench = Bench::new("queue-run-refused");
    let f = bench.fixture_running(bench.open(), true).await;
    let mut ws = authenticated(&f).await;
    let add = command("queue.add", add_params(&bench.queue, "Fix the parser"));
    exchange(&mut ws, &add).await;
    let start = command("queue.start", bench.params());
    assert_eq!(exchange(&mut ws, &start).await["result"]["accepted"], true);
    wait_for_events(&bench, 5).await;
    assert_eq!(
        bench.kinds(),
        [
            "created:2",
            "task_created:4",
            "enabled:1",
            "task_state_changed:2",
            "task_state_changed:2"
        ]
    );
    let events = bench.audit();
    let task = &events[1]["data"]["task_id"];
    assert_eq!(events[3]["data"]["task_id"], *task);
    assert_eq!(events[3]["data"]["to"], "running");
    assert_eq!(events[3]["data"]["attempts"], 1);
    assert_eq!(events[4]["data"]["from"], "running");
    assert_eq!(events[4]["data"]["to"], "failed");
    // The failed task no longer holds the runner: the next one is started as well.
    let second = command("queue.add", add_params(&bench.queue, "Review the docs"));
    exchange(&mut ws, &second).await;
    wait_for_events(&bench, 8).await;
    let events = bench.audit();
    assert_eq!(events[6]["data"]["task_id"], events[5]["data"]["task_id"]);
    assert_eq!(events[6]["data"]["to"], "running");
    assert_eq!(events[7]["data"]["to"], "failed");
    assert_eq!(state(&mut ws, &bench.params()).await, "enabled");
    bench.finish(f).await;
}
