//! Bench, fixture and wire helpers shared by the `queue_api_*` tests.

#[path = "temp.rs"]
mod temp;

use ads_contracts::{
    CommandQueueAddV1Params, CommandQueueGetResponseV3Result, CommandQueueGetResponseV3ResultState,
    CommandQueueGetResponseV3ResultTasks, CommonIdV1, RecordQueueTaskV3, RecordTaskQueueV1State,
};
use ads_core::queue::{DEFAULT_POLICY, QueuePolicy, new_local_stopped};
use ads_daemon::api::{ApiConfig, ApiError, DisabledLauncher, LocalApi};
use ads_daemon::auth::LocalSession;
use ads_daemon::events::new_id;
use ads_daemon::pty_client::{ClientConfig, PtyClient};
use ads_daemon::queue::{
    LocalQueue, LoggedQueue, QueueControl, QueueOpenError, QueueOwner, TaskOutcome,
};
use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
use ads_storage::{
    EventLog, StorageConfig, StorageError,
    anchor::{AnchorStore, Commitment, DatabaseId},
    cipher::{CipherError, KeyId, KeyProvider, SecretKey},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use temp::Scratch;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

pub type Socket = WebSocketStream<TcpStream>;

pub struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("key-a")?, SecretKey::new(&[1; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[1; 32]))
    }
}

/// The vault slot, with controls for delaying or failing writes.
#[derive(Clone, Default)]
pub struct Anchor {
    pub commitment: Arc<Mutex<Option<Commitment>>>,
    pub fail_writes: Arc<AtomicBool>,
    pub hold_write: Arc<Mutex<Option<HeldWrite>>>,
}

pub struct HeldWrite {
    pub entered: tokio::sync::oneshot::Sender<()>,
    pub release: std::sync::mpsc::Receiver<()>,
}

impl AnchorStore for Anchor {
    fn can_create(&self) -> Result<bool, StorageError> {
        Ok(self.commitment.lock().unwrap().is_none())
    }
    fn read(&self, _: DatabaseId) -> Result<Option<Commitment>, StorageError> {
        Ok(*self.commitment.lock().unwrap())
    }
    fn store(&self, _: DatabaseId, commitment: &Commitment) -> Result<(), StorageError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(StorageError::AnchorUnavailable);
        }
        let hold = self.hold_write.lock().unwrap().take();
        if let Some(hold) = hold {
            hold.entered
                .send(())
                .map_err(|_| StorageError::AnchorUnavailable)?;
            hold.release
                .recv_timeout(Duration::from_secs(15))
                .map_err(|_| StorageError::AnchorUnavailable)?;
        }
        *self.commitment.lock().unwrap() = Some(*commitment);
        Ok(())
    }
}

pub fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

/// A database, its vault slot and a queue id of its own: queue ids are held per process.
pub struct Bench {
    pub scratch: Arc<Scratch>,
    pub anchor: Anchor,
    pub queue: String,
    pub config: StorageConfig,
}

impl Bench {
    pub fn new(name: &str) -> Self {
        let run = new_id().unwrap();
        Self {
            scratch: Arc::new(Scratch::with_files(
                &format!("{name}-{run}"),
                &[
                    "audit.db",
                    "audit.db-wal",
                    "audit.db-shm",
                    "audit.db-journal",
                ],
            )),
            anchor: Anchor::default(),
            queue: name.to_owned(),
            config: StorageConfig::defaults(),
        }
    }
    pub fn db(&self) -> PathBuf {
        self.scratch.path().join("audit.db")
    }
    pub fn open_log(&self) -> EventLog {
        EventLog::open(
            &self.db(),
            &self.config,
            Box::new(Keys),
            Box::new(self.anchor.clone()),
        )
        .unwrap()
    }
    pub async fn finish(mut self, fixture: Fixture) {
        fixture.close().await;
        // Cancellation can leave API tasks holding the log. Clean up on the test task.
        bounded(async {
            while Arc::get_mut(&mut self.scratch).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
    }
    pub async fn fixture(&self, queue: impl QueueControl) -> Fixture {
        self.fixture_running(queue, false).await
    }
    /// With `runs`, the API also starts and finishes the queue's tasks.
    pub async fn fixture_running(&self, queue: impl QueueControl, runs: bool) -> Fixture {
        fixture(Some(Arc::new(QueueWithScratch {
            queue,
            runs,
            _scratch: self.scratch.clone(),
        })))
        .await
    }
    pub fn bind_or_pending(&self) -> LocalQueue {
        self.try_bind_or_pending().unwrap()
    }

    pub fn try_bind_or_pending(&self) -> Result<LocalQueue, QueueOpenError> {
        self.bind_shared(Arc::new(Mutex::new(self.open_log())))
    }

    pub fn bind_shared(&self, log: Arc<Mutex<EventLog>>) -> Result<LocalQueue, QueueOpenError> {
        LocalQueue::bind_or_pending(
            log,
            id(&self.queue),
            QueueOwner {
                owner_id: id("owner-01"),
                device_id: id("device-01"),
            },
            Duration::from_millis(self.config.busy_timeout_ms().into()),
        )
    }
    pub fn open_as(&self, owner_id: &str) -> Result<LoggedQueue, QueueOpenError> {
        LoggedQueue::bind(
            Arc::new(Mutex::new(self.open_log())),
            id(&self.queue),
            QueueOwner {
                owner_id: id(owner_id),
                device_id: id("device-01"),
            },
            Duration::from_millis(self.config.busy_timeout_ms().into()),
        )
    }
    /// Binds the queue, first writing its creation by the owner's device when the stream is empty.
    pub fn open(&self) -> LoggedQueue {
        if self.audit().is_empty() {
            let policy: QueuePolicy = toml::from_str(DEFAULT_POLICY).unwrap();
            let (_, created) = new_local_stopped(id(&self.queue), &id("owner-01"), &policy);
            self.seed(1, "created:2", serde_json::to_value(created).unwrap());
        }
        self.open_as("owner-01").unwrap()
    }
    /// Appends an event by the owner's device straight to the log.
    pub fn seed(&self, seq: u64, kind: &str, data: Value) {
        let event = serde_json::from_value(json!({
            "id": new_id().unwrap(),
            "type": format!("urn:ads:event:queue.{kind}"),
            "ts": "2030-01-02T03:04:05Z",
            "stream": format!("queue/{}", self.queue),
            "seq": seq,
            "actor": {"kind": "device", "id": "device-01"},
            "cause": null,
            "data_class": "internal",
            "data": data,
        }))
        .unwrap();
        self.open_log().append(&event).unwrap();
    }
    /// Opens again once the previous handle, held by aborted API tasks, is gone.
    pub async fn reopen(&self) -> LoggedQueue {
        wait_for_queue(|| self.open_as("owner-01")).await
    }
    pub fn fail_writes(&self, fail: bool) {
        self.anchor.fail_writes.store(fail, Ordering::SeqCst);
    }
    /// Every event of the queue stream as JSON, read through a second connection.
    pub fn audit(&self) -> Vec<Value> {
        self.open_log()
            .read_queue(&id(&self.queue))
            .unwrap()
            .into_iter()
            .map(|stored| serde_json::to_value(stored.event).unwrap())
            .collect()
    }
    pub fn kinds(&self) -> Vec<String> {
        self.audit()
            .iter()
            .map(|e| e["type"].as_str().unwrap()["urn:ads:event:queue.".len()..].to_owned())
            .collect()
    }
    pub fn params(&self) -> Value {
        json!({"queue_id": self.queue})
    }
}

pub struct QueueWithScratch<Q> {
    // Connections and blocking jobs share this wrapper, which drops the queue first.
    pub queue: Q,
    pub runs: bool,
    pub _scratch: Arc<Scratch>,
}

impl<Q: QueueControl> QueueControl for QueueWithScratch<Q> {
    fn configured(&self, session: &LocalSession) -> Result<CommonIdV1, ApiError> {
        self.queue.configured(session)
    }

    fn create(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<(), ApiError> {
        self.queue.create(session, id, cause)
    }

    fn state(
        &self,
        session: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<RecordTaskQueueV1State, ApiError> {
        self.queue.state(session, id)
    }

    fn get(
        &self,
        session: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        self.queue.get(session, id)
    }

    fn add(
        &self,
        session: &LocalSession,
        add: &CommandQueueAddV1Params,
        cause: &str,
    ) -> Result<bool, ApiError> {
        self.queue.add(session, add, cause)
    }

    fn start(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<(), ApiError> {
        self.queue.start(session, id, cause)
    }

    fn stop(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<bool, ApiError> {
        self.queue.stop(session, id, cause)
    }

    fn dispatch_next(&self, id: &CommonIdV1) -> Result<Option<RecordQueueTaskV3>, ApiError> {
        if !self.runs {
            return Err(ApiError::QueueNotConfigured);
        }
        self.queue.dispatch_next(id)
    }

    fn finish_task(
        &self,
        id: &CommonIdV1,
        task: &CommonIdV1,
        outcome: TaskOutcome,
    ) -> Result<bool, ApiError> {
        self.queue.finish_task(id, task, outcome)
    }
}

pub struct Fixture {
    pub port: u16,
    pub token: String,
    pub api: tokio::task::JoinHandle<Result<(), ApiError>>,
    pub peer: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.api.abort();
        self.peer.abort();
    }
}

impl Fixture {
    pub async fn close(mut self) {
        self.api.abort();
        self.peer.abort();
        let _ = (&mut self.api).await;
        let _ = (&mut self.peer).await;
    }
}

pub const ASYNC_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(ASYNC_TIMEOUT, future)
        .await
        .expect("test timeout")
}

pub async fn fixture(queue: Option<Arc<dyn QueueControl>>) -> Fixture {
    let backend = Arc::new(FakeBackend::with_echo());
    let host = Arc::new(PtyHost::new(backend, HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(262144);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = bounded(PtyClient::over(
        near,
        ClientConfig::recommended(host.config()),
    ))
    .await
    .unwrap();
    let mut api = LocalApi::bind(
        ApiConfig::from_toml_str("").unwrap(),
        client,
        Arc::new(DisabledLauncher),
    )
    .await
    .unwrap();
    if let Some(queue) = queue {
        api = api.with_queue(queue);
    }
    let port = api.port().unwrap();
    let url = api.launch_url().unwrap();
    let token = url.split_once("&token=").unwrap().1.to_owned();
    Fixture {
        port,
        token,
        api: tokio::spawn(api.run()),
        peer,
    }
}

pub async fn connect(f: &Fixture) -> Socket {
    let mut request = format!("ws://127.0.0.1:{}/", f.port)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:5173".parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
    bounded(tokio_tungstenite::client_async(request, stream))
        .await
        .unwrap()
        .0
}

pub fn command(method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({"idempotency_key": new_id().unwrap(), "origin": "local"});
    json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "method": method, "params": params})
}

pub fn remote(mut value: Value) -> Value {
    value["params"]["_meta"]["origin"] = json!("remote");
    value["params"]["_meta"]["remote"] = json!({"device_id": "other", "signature": STANDARD.encode([0;64]), "nonce": STANDARD.encode([0;16]), "counter": 1, "expires_at": "2030-01-01T00:00:00Z"});
    value
}

pub fn valid(schema: &str, value: &Value) -> bool {
    ads_contracts::reencode(schema, value.clone())
        .unwrap()
        .is_ok()
}

pub async fn exchange(ws: &mut Socket, value: &Value) -> Value {
    bounded(ws.send(Message::Text(value.to_string().into())))
        .await
        .unwrap();
    let Message::Text(text) = bounded(ws.next()).await.unwrap().unwrap() else {
        panic!("expected text")
    };
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert!(
        valid("urn:ads:contract:local-api.server-message:14", &reply),
        "{reply}"
    );
    if let Some(code) = reply["error"].get("code") {
        assert!(
            valid("urn:ads:contract:local-api.error-code:6", code),
            "{reply}"
        );
    }
    assert_eq!(reply["id"], value["id"]);
    reply
}

pub async fn authenticated(f: &Fixture) -> Socket {
    let mut ws = connect(f).await;
    let hello = exchange(&mut ws, &command("auth.hello", json!({"token": f.token}))).await;
    assert_eq!(hello["result"]["accepted"], true);
    ws
}

pub async fn queue_result(ws: &mut Socket, params: &Value) -> Value {
    let reply = exchange(ws, &command("queue.get", params.clone())).await;
    assert!(
        valid("urn:ads:command:queue.get.response:3", &reply),
        "{reply}"
    );
    reply["result"].clone()
}

pub async fn state(ws: &mut Socket, params: &Value) -> Value {
    queue_result(ws, params).await["state"].clone()
}

/// Counts every call, and apart the task dispatches, to prove refused commands never reach the
/// queue.
#[derive(Default)]
pub struct Counting(pub AtomicUsize, pub AtomicUsize);

impl QueueControl for Counting {
    fn get(
        &self,
        _: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(CommandQueueGetResponseV3Result {
            queue_id: id.clone(),
            state: CommandQueueGetResponseV3ResultState::Stopped,
            policy: None,
            running_session_id: None,
            halted: None,
            tasks: CommandQueueGetResponseV3ResultTasks::new(Vec::new()).unwrap(),
            more_tasks: false,
        })
    }

    fn create(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn state(&self, _: &LocalSession, _: &CommonIdV1) -> Result<RecordTaskQueueV1State, ApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(RecordTaskQueueV1State::Stopped)
    }
    fn add(
        &self,
        _: &LocalSession,
        _: &CommandQueueAddV1Params,
        _: &str,
    ) -> Result<bool, ApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
    fn start(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn stop(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<bool, ApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(false)
    }
    fn dispatch_next(&self, _: &CommonIdV1) -> Result<Option<RecordQueueTaskV3>, ApiError> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }
}

pub async fn wait_for_queue<T>(mut bind: impl FnMut() -> Result<T, QueueOpenError>) -> T {
    for _ in 0..200 {
        match bind() {
            Err(QueueOpenError::AlreadyOpen) => tokio::time::sleep(Duration::from_millis(10)).await,
            other => return other.unwrap(),
        }
    }
    panic!("the previous handle was never released")
}

pub fn add_params(queue: &str, title: &str) -> Value {
    json!({"queue_id": queue, "title": title, "workspace_alias": "docs", "tool": "claude"})
}
