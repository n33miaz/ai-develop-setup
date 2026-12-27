//! Discovery of the configured queue while other work is blocked.

// Each test binary uses its own share of the helpers.
#[allow(dead_code)]
#[path = "common/queue_api.rs"]
mod support;

use ads_contracts::{CommandQueueGetResponseV3Result, CommonIdV1, RecordTaskQueueV1State};
use ads_daemon::api::ApiError;
use ads_daemon::auth::LocalSession;
use ads_daemon::queue::QueueControl;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{
    Bench, HeldWrite, authenticated, bounded, command, exchange, fixture, id, remote, valid,
};

const DISCOVERY_RELEASE_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn the_configured_queue_id_is_told_before_and_after_creation() {
    let bench = Bench::new("queue-configured");
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut ws = authenticated(&f).await;
    let ask = || command("queue.configured", json!({}));
    let expected = json!({"queue_id": bench.queue});
    let reply = exchange(&mut ws, &ask()).await;
    assert!(valid("urn:ads:command:queue.configured.response:1", &reply));
    assert_eq!(reply["result"], expected);

    let create = command("queue.create", bench.params());
    assert_eq!(exchange(&mut ws, &create).await["result"]["accepted"], true);
    assert_eq!(exchange(&mut ws, &ask()).await["result"], expected);

    let reply = exchange(&mut ws, &remote(ask())).await;
    assert_eq!(reply["error"]["code"], -32010);
    let forged = command("queue.configured", json!({"queue_id": "queue-elsewhere"}));
    assert_eq!(exchange(&mut ws, &forged).await["error"]["code"], -32602);
    assert_eq!(bench.kinds(), ["created:2"]);
    bench.finish(f).await;
}

#[tokio::test(flavor = "current_thread")]
async fn queue_discovery_answers_while_a_start_holds_the_write() {
    let bench = Bench::new("queue-configured-wait");
    let f = bench.fixture(bench.bind_or_pending()).await;
    let mut writer = authenticated(&f).await;
    let mut ws = authenticated(&f).await;
    let create = command("queue.create", bench.params());
    assert_eq!(
        exchange(&mut writer, &create).await["result"]["accepted"],
        true
    );

    // The anchor write hook signals `entered` only after `queue.start` has acquired the queue
    // write lock (the queue mutex) and called into anchor storage. Awaiting the `writing`
    // oneshot via `bounded(writing).await` guarantees that the write lock is already held
    // through `hold_write` in the anchor before `queue.configured` executes.
    let (entered, writing) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    *bench.anchor.hold_write.lock().unwrap() = Some(HeldWrite {
        entered,
        release: held,
    });
    let start = command("queue.start", bench.params());
    let start = tokio::spawn(async move { exchange(&mut writer, &start).await });
    bounded(writing).await.unwrap();

    let reply = bounded(exchange(&mut ws, &command("queue.configured", json!({})))).await;
    assert_eq!(reply["result"], json!({"queue_id": bench.queue}), "{reply}");
    // The `!start.is_finished()` assertion confirms that the write operation remained held
    // throughout the queue discovery response, proving discovery does not block on write locks.
    assert!(!start.is_finished(), "the start must still hold the write");
    release.send(()).unwrap();
    let reply = bounded(start).await.unwrap();
    assert_eq!(reply["result"]["accepted"], true, "{reply}");
    bench.finish(f).await;
}

/// Discovery that blocks its thread until released, to prove the API runs it off the runtime.
struct BlockingDiscovery {
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl QueueControl for BlockingDiscovery {
    fn configured(&self, _: &LocalSession) -> Result<CommonIdV1, ApiError> {
        if let Some(entered) = self.entered.lock().unwrap().take() {
            entered.send(()).unwrap();
        }
        // Allow time for the other request. If discovery blocks the runtime thread,
        // only this synchronous timeout can wake it while the release sender is alive.
        let released = self
            .release
            .lock()
            .unwrap()
            .recv_timeout(DISCOVERY_RELEASE_TIMEOUT);
        released.map_err(|_| ApiError::Storage)?;
        Ok(id("queue-blocked"))
    }
    fn get(
        &self,
        _: &LocalSession,
        _: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        Err(ApiError::QueueNotFound)
    }
    fn state(&self, _: &LocalSession, _: &CommonIdV1) -> Result<RecordTaskQueueV1State, ApiError> {
        Err(ApiError::QueueNotFound)
    }
    fn start(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        Err(ApiError::QueueNotFound)
    }
    fn stop(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<bool, ApiError> {
        Err(ApiError::QueueNotFound)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_blocking_queue_discovery_does_not_stall_other_requests() {
    let (entered, discovering) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let f = fixture(Some(Arc::new(BlockingDiscovery {
        entered: Mutex::new(Some(entered)),
        release: Mutex::new(held),
    })))
    .await;
    let mut ws = authenticated(&f).await;
    let mut other = authenticated(&f).await;

    let ask = command("queue.configured", json!({}));
    let ask = tokio::spawn(async move { exchange(&mut ws, &ask).await });
    bounded(discovering).await.unwrap();
    let subscribe = command(
        "events.subscribe",
        json!({"stream": "session/absent", "after_seq": 0}),
    );
    let reply = exchange(&mut other, &subscribe).await;
    assert_eq!(reply["result"]["accepted"], true, "{reply}");
    assert!(!ask.is_finished(), "discovery must still be blocked");
    release.send(()).unwrap();

    let reply = bounded(ask).await.unwrap();
    assert_eq!(reply["result"], json!({"queue_id": "queue-blocked"}));
}
