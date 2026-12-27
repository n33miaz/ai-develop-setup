//! Owner start and stop of the queue through the local API, including blocked and failed
//! writes.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use ads_contracts::{CommandQueueGetResponseV3Result, CommonIdV1, RecordTaskQueueV1State};
use ads_daemon::api::ApiError;
use ads_daemon::auth::LocalSession;
use ads_daemon::queue::{LoggedQueue, QueueControl};
use ads_storage::StorageConfig;
use serde_json::{Value, json};
use std::sync::Mutex;
use support::{Bench, authenticated, bounded, command, exchange, state};

#[tokio::test]
async fn start_records_the_owner_and_stop_reports_whether_it_stopped() {
    let bench = Bench::new("queue-start");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let params = bench.params();
    assert_eq!(state(&mut ws, &params).await, "stopped");

    let reply = exchange(&mut ws, &command("queue.stop", params.clone())).await;
    assert_eq!(reply["result"], json!({"accepted": true, "replayed": true}));
    assert_eq!(
        bench.kinds(),
        ["created:2"],
        "a stopped queue gets no event"
    );

    let start = command("queue.start", params.clone());
    let reply = exchange(&mut ws, &start).await;
    assert_eq!(
        reply["result"],
        json!({"accepted": true, "replayed": false})
    );
    assert_eq!(state(&mut ws, &params).await, "enabled");
    assert_eq!(exchange(&mut ws, &start).await["result"]["replayed"], true);
    let again = exchange(&mut ws, &command("queue.start", params.clone())).await;
    assert_eq!(again["error"]["code"], -32016);

    assert_eq!(bench.kinds(), ["created:2", "enabled:1"]);
    let enabled = &bench.audit()[1];
    assert_eq!(
        enabled["actor"],
        json!({"kind": "device", "id": "device-01"})
    );
    assert_eq!(enabled["cause"], start["id"]);
    assert_eq!(
        enabled["data"],
        json!({"queue_id": bench.queue, "owner_id": "owner-01", "via": "local_ui"})
    );
    assert!(enabled["ts"].as_str().unwrap().ends_with('Z'));

    let stop = command("queue.stop", params.clone());
    let reply = exchange(&mut ws, &stop).await;
    assert_eq!(
        reply["result"],
        json!({"accepted": true, "replayed": false})
    );
    assert_eq!(state(&mut ws, &params).await, "stopped");
    let last = bench.audit().pop().unwrap();
    assert_eq!(last["cause"], stop["id"]);
    assert_eq!(
        last["data"],
        json!({"queue_id": bench.queue, "reason": "owner", "owner_id": "owner-01", "via": "local_ui"})
    );
    bench.finish(f).await;
}

#[tokio::test]
async fn an_old_stop_sent_again_after_a_restart_stops_the_queue() {
    let bench = Bench::new("queue-old-stop");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let params = bench.params();
    let first_start = command("queue.start", params.clone());
    exchange(&mut ws, &first_start).await;
    let stop = command("queue.stop", params.clone());
    assert_eq!(exchange(&mut ws, &stop).await["result"]["replayed"], false);
    exchange(&mut ws, &command("queue.start", params.clone())).await;
    assert_eq!(state(&mut ws, &params).await, "enabled");

    let reply = exchange(&mut ws, &stop).await;
    assert_eq!(
        reply["result"],
        json!({"accepted": true, "replayed": false})
    );
    assert_eq!(state(&mut ws, &params).await, "stopped");
    assert_eq!(
        bench.kinds(),
        [
            "created:2",
            "enabled:1",
            "stopped:1",
            "enabled:1",
            "stopped:1"
        ]
    );
    assert_eq!(bench.audit()[4]["cause"], stop["id"]);

    // A key already taken by another command does not block a stop either.
    exchange(&mut ws, &command("queue.start", params.clone())).await;
    let mut reused = command("queue.stop", params.clone());
    reused["params"]["_meta"]["idempotency_key"] =
        first_start["params"]["_meta"]["idempotency_key"].clone();
    assert_eq!(exchange(&mut ws, &reused).await["result"]["accepted"], true);
    assert_eq!(state(&mut ws, &params).await, "stopped");
    bench.finish(f).await;
}

struct ObservedStop {
    queue: LoggedQueue,
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl QueueControl for ObservedStop {
    fn get(
        &self,
        session: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        self.queue.get(session, id)
    }

    fn state(
        &self,
        session: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<RecordTaskQueueV1State, ApiError> {
        self.queue.state(session, id)
    }

    fn start(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<(), ApiError> {
        self.queue.start(session, id, cause)
    }

    fn stop(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<bool, ApiError> {
        self.entered
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(())
            .unwrap();
        self.queue.stop(session, id, cause)
    }
}

#[tokio::test]
async fn a_locked_queue_stop_does_not_stall_other_connections() {
    let mut bench = Bench::new("queue-stop-lock");
    bench.config = StorageConfig::from_toml_str("busy_timeout_ms = 60000").unwrap();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let f = bench
        .fixture(ObservedStop {
            queue: bench.open(),
            entered: Mutex::new(Some(entered)),
        })
        .await;
    let mut ws = authenticated(&f).await;
    let mut other = authenticated(&f).await;
    assert_eq!(
        exchange(&mut ws, &command("queue.start", bench.params())).await["result"]["accepted"],
        true
    );

    let mut writer = rusqlite::Connection::open(bench.db()).unwrap();
    let lock = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let stop = command("queue.stop", bench.params());
    let stop = tokio::spawn(async move { exchange(&mut ws, &stop).await });
    bounded(waiting).await.unwrap();

    let subscribe = command(
        "events.subscribe",
        json!({"stream": "session/absent", "after_seq": 0}),
    );
    let reply = bounded(exchange(&mut other, &subscribe)).await;
    assert_eq!(reply["result"]["accepted"], true, "{reply}");
    assert!(
        !stop.is_finished(),
        "the stop must still be waiting for the write lock"
    );
    lock.rollback().unwrap();
    assert_eq!(bounded(stop).await.unwrap()["result"]["accepted"], true);
    drop(writer);
    bench.finish(f).await;
}

#[tokio::test]
async fn a_failed_start_write_leaves_the_queue_stopped() {
    let bench = Bench::new("queue-failed-start");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let params = bench.params();
    bench.fail_writes(true);
    let reply = exchange(&mut ws, &command("queue.start", params.clone())).await;
    assert_eq!(reply["error"]["code"], -32603);
    assert_eq!(state(&mut ws, &params).await, "stopped");
    assert_eq!(bench.kinds(), ["created:2"]);
    bench.fail_writes(false);
    let reply = exchange(&mut ws, &command("queue.start", params.clone())).await;
    assert_eq!(reply["result"]["accepted"], true);
    assert_eq!(bench.kinds(), ["created:2", "enabled:1"]);
    bench.finish(f).await;
}

#[tokio::test]
async fn a_failed_stop_write_still_stops_and_is_recorded_before_the_next_start() {
    let bench = Bench::new("queue-failed-stop");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let params = bench.params();
    exchange(&mut ws, &command("queue.start", params.clone())).await;

    bench.fail_writes(true);
    let stop = command("queue.stop", params.clone());
    assert_eq!(exchange(&mut ws, &stop).await["error"]["code"], -32603);
    assert_eq!(
        state(&mut ws, &params).await,
        "stopped",
        "the service keeps serving"
    );
    assert_eq!(bench.kinds(), ["created:2", "enabled:1"]);

    bench.fail_writes(false);
    let restart = command("queue.start", params.clone());
    assert_eq!(
        exchange(&mut ws, &restart).await["result"]["accepted"],
        true
    );
    let events = bench.audit();
    assert_eq!(
        bench.kinds(),
        ["created:2", "enabled:1", "stopped:1", "enabled:1"]
    );
    assert_eq!(events[2]["cause"], stop["id"]);
    assert_eq!(events[2]["data"]["reason"], "owner");
    assert_eq!(events[3]["cause"], restart["id"]);
    bench.finish(f).await;
}

#[tokio::test]
async fn a_stop_left_unwritten_at_exit_is_recorded_as_a_restart() {
    let bench = Bench::new("queue-unwritten-stop");
    let f = bench.fixture(bench.open()).await;
    let mut ws = authenticated(&f).await;
    let params = bench.params();
    exchange(&mut ws, &command("queue.start", params.clone())).await;
    bench.fail_writes(true);
    let stop = command("queue.stop", params.clone());
    assert_eq!(exchange(&mut ws, &stop).await["error"]["code"], -32603);
    drop(ws);
    drop(f);
    bench.fail_writes(false);

    let f = bench.fixture(bench.reopen().await).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(state(&mut ws, &params).await, "stopped");
    let events = bench.audit();
    assert_eq!(bench.kinds(), ["created:2", "enabled:1", "stopped:1"]);
    assert_eq!(events[2]["actor"]["kind"], "daemon");
    assert_eq!(events[2]["data"]["reason"], "restart");
    assert_eq!(events[2]["cause"], Value::Null);
    bench.finish(f).await;
}
