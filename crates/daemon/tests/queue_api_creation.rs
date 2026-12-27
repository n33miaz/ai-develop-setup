//! Queue creation and the policy `queue.get` reports, through the local API.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use ads_core::queue::{DEFAULT_POLICY, QueuePolicy, new_local_stopped};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{Bench, authenticated, bounded, command, connect, exchange, id, queue_result, state};
use tokio_tungstenite::tungstenite::Message;

fn custom_creation(bench: &Bench) -> Value {
    let policy: QueuePolicy =
        toml::from_str("attempt_limit = 5\nadmission_limit = 77\nwindow_seconds = 1800").unwrap();
    let (_, created) = new_local_stopped(id(&bench.queue), &id("owner-01"), &policy);
    let created = serde_json::to_value(created).unwrap();
    bench.seed(1, "created:2", created.clone());
    created["policy"].clone()
}

#[tokio::test]
async fn get_reports_the_recorded_creation_policy() {
    let bench = Bench::new("queue-get-creation");
    let policy = custom_creation(&bench);
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(
        queue_result(&mut ws, &bench.params()).await,
        json!({"queue_id": bench.queue, "state": "stopped", "policy": policy, "tasks": [], "more_tasks": false})
    );
    bench.finish(f).await;
}

#[tokio::test]
async fn get_reports_the_latest_policy_change_without_rebinding() {
    let bench = Bench::new("queue-get-change");
    let mut policy = custom_creation(&bench);
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    let request = command("queue.get", bench.params());
    assert_eq!(
        exchange(&mut ws, &request).await["result"]["policy"],
        policy
    );

    for (seq, window) in [(2, 900), (3, 450)] {
        policy["window_seconds"] = json!(window);
        bench.seed(
            seq,
            "policy_changed:1",
            json!({
                "queue_id": bench.queue, "owner_id": "owner-01",
                "via": "local_ui", "policy": policy
            }),
        );
    }

    assert_eq!(
        exchange(&mut ws, &request).await["result"]["policy"],
        policy
    );
    bench.finish(f).await;
}

#[tokio::test]
async fn get_reports_null_for_a_legacy_queue_without_a_policy() {
    let bench = Bench::new("queue-get-legacy");
    bench.seed(
        1,
        "created:1",
        json!({"queue_id": bench.queue, "owner_id": "owner-01", "via": "local_ui", "state": "stopped"}),
    );
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(
        queue_result(&mut ws, &bench.params()).await,
        json!({"queue_id": bench.queue, "state": "stopped", "policy": null, "tasks": [], "more_tasks": false})
    );
    assert_eq!(bench.kinds(), ["created:1"]);
    bench.finish(f).await;
}

#[tokio::test]
async fn create_without_a_session_leaves_the_stream_empty() {
    let bench = Bench::new("queue-create-no-session");
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = connect(&f).await;
    let create = command("queue.create", bench.params());
    bounded(ws.send(Message::Text(create.to_string().into())))
        .await
        .unwrap();
    assert!(matches!(
        bounded(ws.next()).await,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    assert!(bench.audit().is_empty());
    bench.finish(f).await;
}

#[tokio::test]
async fn create_records_the_default_policy_and_refuses_a_second_creation() {
    let bench = Bench::new("queue-create-policy");
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    let create = command("queue.create", bench.params());
    assert_eq!(exchange(&mut ws, &create).await["result"]["accepted"], true);
    assert_eq!(state(&mut ws, &bench.params()).await, "stopped");

    let policy: QueuePolicy = toml::from_str(DEFAULT_POLICY).unwrap();
    let (_, expected) = new_local_stopped(id(&bench.queue), &id("owner-01"), &policy);
    let events = bench.audit();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["type"], "urn:ads:event:queue.created:2");
    assert_eq!(events[0]["data"], serde_json::to_value(expected).unwrap());
    assert_eq!(events[0]["actor"]["id"], "device-01");
    assert_eq!(events[0]["cause"], create["id"]);

    assert_eq!(exchange(&mut ws, &create).await["result"]["replayed"], true);
    let again = exchange(&mut ws, &command("queue.create", bench.params())).await;
    assert_eq!(again["error"]["code"], -32024);
    assert_eq!(again["error"]["message"], "queue already created");
    assert_eq!(bench.audit(), events);
    bench.finish(f).await;
}
