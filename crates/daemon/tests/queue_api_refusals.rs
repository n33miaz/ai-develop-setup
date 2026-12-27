//! Queue commands the local API refuses, and the published error codes.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use ads_daemon::events::new_id;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use support::{
    Bench, Counting, authenticated, bounded, command, connect, exchange, fixture, remote, valid,
};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn refused_queue_commands_never_reach_the_queue() {
    let counting = Arc::new(Counting::default());
    let f = fixture(Some(counting.clone())).await;
    let params = json!({"queue_id": "queue-refusals"});
    for method in ["queue.get", "queue.create", "queue.start", "queue.stop"] {
        let mut unauthenticated = connect(&f).await;
        let first = command(method, params.clone()).to_string();
        bounded(unauthenticated.send(Message::Text(first.into())))
            .await
            .unwrap();
        assert!(matches!(
            bounded(unauthenticated.next()).await,
            None | Some(Err(_)) | Some(Ok(Message::Close(_)))
        ));
    }
    let mut ws = authenticated(&f).await;
    for method in ["queue.get", "queue.create", "queue.start", "queue.stop"] {
        let reply = exchange(&mut ws, &remote(command(method, params.clone()))).await;
        assert_eq!(reply["error"]["code"], -32010, "{method}");
        let forged = json!({"queue_id": "queue-refusals", "owner_id": "owner-01"});
        let reply = exchange(&mut ws, &command(method, forged)).await;
        assert_eq!(reply["error"]["code"], -32602, "{method}");
    }
    assert_eq!(counting.0.load(Ordering::SeqCst), 0);
    assert_eq!(counting.1.load(Ordering::SeqCst), 0);
    exchange(&mut ws, &command("queue.get", params)).await;
    assert_eq!(counting.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_mistyped_queue_id_is_refused_as_not_found() {
    let methods = ["queue.get", "queue.create", "queue.start", "queue.stop"];
    let other = json!({"queue_id": "queue-elsewhere"});
    let bench = Bench::new("queue-unknown");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    for method in methods {
        let reply = exchange(&mut ws, &command(method, other.clone())).await;
        assert_eq!(reply["error"]["code"], -32026, "{method}");
    }
    assert_eq!(bench.kinds(), ["created:2"]);
    bench.finish(f).await;

    let pending = Bench::new("queue-unknown-pending");
    let f = pending.fixture(pending.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    for method in methods {
        let reply = exchange(&mut ws, &command(method, other.clone())).await;
        assert_eq!(reply["error"]["code"], -32026, "{method}");
    }
    assert!(pending.audit().is_empty());
    pending.finish(f).await;
}

#[tokio::test]
async fn a_configured_queue_not_yet_created_is_refused_as_not_created() {
    let bench = Bench::new("queue-not-created");
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    for method in ["queue.get", "queue.start", "queue.stop"] {
        let reply = exchange(&mut ws, &command(method, bench.params())).await;
        assert_eq!(reply["error"]["code"], -32027, "{method}");
    }
    assert!(bench.audit().is_empty());
    bench.finish(f).await;
}

#[tokio::test]
async fn queue_commands_without_queue_controls_are_refused_as_not_configured() {
    let f = fixture(None).await;
    let mut ws = authenticated(&f).await;
    let params = json!({"queue_id": "queue-01"});
    for method in ["queue.get", "queue.create", "queue.start", "queue.stop"] {
        let reply = exchange(&mut ws, &command(method, params.clone())).await;
        assert_eq!(reply["error"]["code"], -32015, "{method}");
    }
    let reply = exchange(&mut ws, &command("queue.configured", json!({}))).await;
    assert_eq!(reply["error"]["code"], -32015);
}

#[test]
fn versioned_error_catalogs_keep_the_published_queue_codes() {
    for code in [-32015, -32016] {
        assert!(!valid(
            "urn:ads:contract:local-api.error-code:1",
            &json!(code)
        ));
        assert!(valid(
            "urn:ads:contract:local-api.error-code:2",
            &json!(code)
        ));
        assert!(valid(
            "urn:ads:contract:local-api.error-code:4",
            &json!(code)
        ));
        assert!(valid(
            "urn:ads:contract:local-api.error-code:6",
            &json!(code)
        ));
        let response = json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "error": {"code": code, "message": "queue"}});
        assert!(valid("urn:ads:command:response:2", &response));
    }
    assert!(!valid(
        "urn:ads:contract:local-api.error-code:3",
        &json!(-32024)
    ));
    for code in [-32026, -32027] {
        assert!(!valid(
            "urn:ads:contract:local-api.error-code:5",
            &json!(code)
        ));
        assert!(valid(
            "urn:ads:contract:local-api.error-code:6",
            &json!(code)
        ));
    }
    let listed = json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "result": {
        "harnesses": ["test"], "workdir_aliases": ["home"], "missing_workdir_aliases": ["work"]
    }});
    assert!(!valid(
        "urn:ads:contract:local-api.server-message:7",
        &listed
    ));
    for schema in [
        "urn:ads:contract:local-api.server-message:8",
        "urn:ads:contract:local-api.server-message:9",
        "urn:ads:contract:local-api.server-message:14",
    ] {
        assert!(valid(schema, &listed), "{schema}");
    }
    let configured =
        json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "result": {"queue_id": "queue-01"}});
    assert!(valid(
        "urn:ads:contract:local-api.server-message:14",
        &configured
    ));
    for schema in [
        "urn:ads:contract:local-api.server-message:8",
        "urn:ads:contract:local-api.server-message:9",
    ] {
        assert!(!valid(schema, &configured), "{schema}");
    }
    let listed = json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "result": {"queue_id": "queue-01", "state": "enabled"}});
    assert!(valid(
        "urn:ads:contract:local-api.server-message:3",
        &listed
    ));
    assert!(!valid(
        "urn:ads:contract:local-api.server-message:2",
        &listed
    ));
}
