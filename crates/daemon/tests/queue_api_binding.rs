//! Binding the queue to the anchored log again: reopening, ownership and waiting.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use ads_daemon::queue::QueueOpenError;
use ads_storage::{StorageConfig, StorageError};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{Bench, authenticated, bounded, command, exchange, state, wait_for_queue};

#[tokio::test]
async fn reopening_restores_the_queue_stopped_and_refuses_another_owner() {
    let bench = Bench::new("queue-reopen");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    exchange(&mut ws, &command("queue.start", bench.params())).await;
    drop(ws);
    drop(f);

    let queue = bench.reopen().await;
    assert_eq!(bench.kinds(), ["created:2", "enabled:1", "stopped:1"]);
    assert_eq!(bench.audit()[2]["data"]["reason"], "restart");
    drop(queue);

    assert!(matches!(
        bench.open_as("owner-02"),
        Err(QueueOpenError::ForeignOwner)
    ));
    assert_eq!(bench.kinds().len(), 3);
}

#[tokio::test]
async fn opening_a_legacy_stream_restores_it_stopped_and_checks_the_owner() {
    let bench = Bench::new("queue-legacy");
    let owner = json!({"queue_id": bench.queue, "owner_id": "owner-01", "via": "local_ui"});
    let mut created = owner.clone();
    created["state"] = "stopped".into();
    bench.seed(1, "created:1", created);
    bench.seed(2, "enabled:1", owner);

    assert!(matches!(
        bench.open_as("owner-02"),
        Err(QueueOpenError::ForeignOwner)
    ));
    assert_eq!(bench.kinds(), ["created:1", "enabled:1"]);

    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(state(&mut ws, &bench.params()).await, "stopped");
    assert_eq!(bench.kinds(), ["created:1", "enabled:1", "stopped:1"]);
    assert_eq!(bench.audit()[2]["data"]["reason"], "restart");
    bench.finish(f).await;
}

#[test]
fn a_process_holds_one_handle_per_queue() {
    let bench = Bench::new("queue-single-handle");
    let first = bench.open();
    assert!(matches!(
        bench.open_as("owner-01"),
        Err(QueueOpenError::AlreadyOpen)
    ));
    assert_eq!(bench.kinds(), ["created:2"]);
    drop(first);
    drop(bench.open());
}

#[test]
fn binding_an_empty_stream_without_a_session_creates_nothing() {
    let bench = Bench::new("queue-no-session");
    for _ in 0..2 {
        assert!(matches!(
            bench.open_as("owner-01"),
            Err(QueueOpenError::NotCreated)
        ));
    }
    assert!(bench.kinds().is_empty());
    drop(bench.open());
    assert_eq!(bench.kinds(), ["created:2"]);
}

#[tokio::test]
async fn rebinding_waits_for_the_previous_queue_handle() {
    let bench = Bench::new("queue-rebind");
    let mut previous = Some(bench.open());
    wait_for_queue(|| {
        let result = bench.try_bind_or_pending();
        if previous.take().is_some() {
            assert!(matches!(result, Err(QueueOpenError::AlreadyOpen)));
        }
        result
    })
    .await;
}

#[tokio::test]
async fn startup_binds_an_existing_queue_stopped() {
    let bench = Bench::new("queue-create-restart");
    {
        let f = bench.fixture(bench.bind_or_pending()).await;
        let mut ws = authenticated(&f).await;
        for method in ["queue.create", "queue.start"] {
            assert_eq!(
                exchange(&mut ws, &command(method, bench.params())).await["result"]["accepted"],
                true
            );
        }
        f.api.abort();
        drop(ws);
        bounded(async {
            while !f.api.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }
    let queue = wait_for_queue(|| bench.try_bind_or_pending()).await;
    let f = bench.fixture(queue).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(state(&mut ws, &bench.params()).await, "stopped");
    let events = bench.audit();
    assert_eq!(events.len(), 3);
    assert_eq!(events[2]["type"], "urn:ads:event:queue.stopped:1");
    assert_eq!(events[2]["data"]["reason"], "restart");
    bench.finish(f).await;
}

#[test]
fn startup_binding_times_out_while_the_shared_log_is_locked() {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    let mut bench = Bench::new("queue-bind-busy");
    bench.config = StorageConfig::from_toml_str("busy_timeout_ms = 50").unwrap();
    drop(bench.open());
    let log = Arc::new(Mutex::new(bench.open_log()));
    let result = thread::scope(|scope| {
        let (locked, lock_ready) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let held_log = log.clone();
        scope.spawn(move || {
            let _guard = held_log.lock().unwrap();
            locked.send(()).unwrap();
            let _ = released.recv();
        });
        let external_timeout = Duration::from_secs(2);
        lock_ready.recv_timeout(external_timeout).unwrap();

        let (finished, result) = mpsc::channel();
        let bench = &bench;
        let binding_log = log.clone();
        scope.spawn(move || {
            let started = Instant::now();
            let outcome = bench.bind_shared(binding_log);
            let _ = finished.send((outcome, started.elapsed()));
        });
        let result = result.recv_timeout(external_timeout);
        drop(release);
        result
    });
    let (outcome, elapsed) = result.expect("binding did not finish while the log lock was held");
    assert!(matches!(
        outcome,
        Err(QueueOpenError::Storage(StorageError::Busy))
    ));
    assert!(elapsed >= Duration::from_millis(50));
    assert!(bench.bind_shared(log).is_ok());
}
