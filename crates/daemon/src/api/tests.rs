use super::*;
use crate::queue::tests::{add_task, runner_queue, start_without_session};
use ads_contracts::EventQueueTaskStateChangedV2DataReason;
use futures_util::FutureExt;

#[test]
fn the_approval_list_ceiling_stays_within_the_desktop_frame() {
    let ceiling = |bytes: usize| {
        ApiConfig::from_toml_str(&format!("approval_list_max_bytes = {bytes}"))
            .map(|config| config.approval_list_max_bytes)
    };
    assert_eq!(ceiling(8_388_608), Ok(8_388_608));
    assert_eq!(ceiling(1_048_576), Ok(1_048_576));
    assert!(ceiling(8_388_609).is_err());
    assert!(ceiling(268_435_456).is_err());
    assert!(ceiling(1_048_575).is_err());
    let default = ApiConfig::from_toml_str("")
        .unwrap()
        .approval_list_max_bytes;
    assert!(default <= MAX_APPROVAL_LIST_BYTES);
}

#[test]
fn malformed_credentials_never_escape_validation_errors() {
    let token = Token::generate().unwrap();
    let url = token.launch_url("http://localhost:5173", 1234);
    let secret = url.split_once("&token=").unwrap().1;
    let terminal = "private-terminal-output-sentinel";
    let value = json!({"jsonrpc": "2.0", "id": "01ARZ3NDEKTSV4RRFFQ69G5FAB", "method": "auth.hello", "params": {"token": secret, "terminal": terminal, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}}});
    let error = validate_command(value).unwrap_err();
    let diagnostics = format!("{error:?} {error} {token:?}");
    assert!(!diagnostics.contains(secret));
    assert!(!diagnostics.contains(terminal));
}
#[tokio::test]
async fn transient_accept_errors_retry_with_delay() {
    let mut attempts = 0;
    let start = Instant::now();
    let value = retry_io(
        || {
            attempts += 1;
            std::future::ready(if attempts < 3 {
                Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted))
            } else {
                Ok(42)
            })
        },
        10,
        &Gate::default(),
    )
    .await;
    assert_eq!(value, 42);
    assert_eq!(attempts, 3);
    assert!(start.elapsed() >= Duration::from_millis(20));
}

#[test]
fn hello_is_consumed_before_the_connection_loop() {
    let mut hello = Some(json!({"id": "request", "params": {"token": "credential-sentinel"}}));
    assert_eq!(consume_hello(&mut hello).unwrap(), "request");
    assert!(hello.is_none());
}
pub(crate) async fn fake_service() -> (
    LocalApi,
    Arc<ads_ptyhost::FakeBackend>,
    Arc<ads_ptyhost::PtyHost>,
    tokio::task::JoinHandle<()>,
) {
    fake_service_with("max_sessions = 1").await
}
async fn fake_service_with(
    config: &str,
) -> (
    LocalApi,
    Arc<ads_ptyhost::FakeBackend>,
    Arc<ads_ptyhost::PtyHost>,
    tokio::task::JoinHandle<()>,
) {
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost};
    let backend = Arc::new(FakeBackend::new());
    let host = Arc::new(PtyHost::new(backend.clone(), HostConfig::defaults()).unwrap());
    let (api, peer) = service_on(&host, config).await;
    (api, backend, host, peer)
}
struct FakeLauncher;
impl Launcher for FakeLauncher {
    fn prepare(&self, request: &CommandSessionOpenV1Params) -> Result<OpenParams, ApiError> {
        serde_json::from_value(json!({"session_id": request.session_id, "cols": request.cols, "rows": request.rows, "program": "fake", "args": [], "env": {}, "cwd": null})).map_err(|_| ApiError::Invalid)
    }
}
/// A new daemon service on a host that may already hold sessions.
async fn service_on(
    host: &Arc<ads_ptyhost::PtyHost>,
    config: &str,
) -> (LocalApi, tokio::task::JoinHandle<()>) {
    let (near, far) = tokio::io::duplex(4096);
    let peer = tokio::spawn(ads_ptyhost::server::connection(host.clone(), far));
    (service_over(near, host, config).await, peer)
}
async fn service_over(
    near: tokio::io::DuplexStream,
    host: &ads_ptyhost::PtyHost,
    config: &str,
) -> LocalApi {
    use crate::pty_client::ClientConfig;
    let client = PtyClient::over(near, ClientConfig::recommended(host.config()))
        .await
        .unwrap();
    LocalApi::bind(
        ApiConfig::from_toml_str(config).unwrap(),
        client,
        Arc::new(FakeLauncher),
    )
    .await
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn confirmed_open_with_expired_setup_budget_schedules_cleanup() {
    let (mut api, backend, host, peer) = fake_service().await;
    let gate = api.service.before_setup.clone();
    gate.hold();
    let params = json!({"session_id": "session", "harness": "test", "workdir_alias": "workspace", "cols": 80, "rows": 24, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}});
    let budget = Duration::from_secs(5);
    let deadline = Instant::now() + budget;
    let (result, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(
            api.service.execute("session.open", &params, None, deadline),
            async {
                gate.reached.notified().await;
                assert_eq!(host.sessions().len(), 1);
                tokio::time::advance(budget).await;
                gate.release();
            }
        )
    })
    .await
    .unwrap();
    assert_eq!(result.map(|_| ()), Err(ApiError::SetupFailed));
    // Let the host serve anything already sent: the subscription never reached it.
    tokio::time::sleep(Duration::from_millis(1)).await;
    let id: SessionId = "session".to_owned().try_into().unwrap();
    assert_eq!(host.subscriber_count(&id), Ok(0));
    assert_eq!(api.service.retries.len(), 1);
    let mut other = params.clone();
    other["session_id"] = json!("other");
    assert_eq!(
        api.service
            .execute("session.open", &other, None, Instant::now() + budget)
            .await
            .map(|_| ()),
        Err(ApiError::Capacity)
    );
    api.service.retry_close().await.unwrap();
    assert!(backend.terminals()[0].was_killed());
    assert!(host.sessions().is_empty());
    assert!(api.service.sessions.is_empty());
    assert!(
        api.service
            .execute("session.open", &params, None, Instant::now() + budget)
            .await
            .is_ok()
    );
    assert_eq!(host.sessions().len(), 1);
    assert!(api.service.retries.is_empty());
    peer.abort();
}

async fn open_fake(api: &mut LocalApi) -> SessionId {
    let params = json!({"session_id": "session", "harness": "test", "workdir_alias": "workspace", "cols": 80, "rows": 24, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}});
    api.service
        .execute(
            "session.open",
            &params,
            None,
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
    "session".to_owned().try_into().unwrap()
}
fn reschedule(service: &mut Service) {
    service.release_ended(&"session".to_owned().try_into().unwrap());
}

#[tokio::test]
async fn rescheduling_during_a_refused_attempt_keeps_one_entry_and_its_budget() {
    let (mut api, _, _, peer) = fake_service().await;
    let id = open_fake(&mut api).await;
    api.service.release_ended(&id);
    api.service.during_attempt = Some(|service| {
        reschedule(service);
        Some(ApiError::Host(ErrorCode::InternalError))
    });
    let before = Instant::now();
    api.service.retry_close().await.unwrap();
    assert_eq!(api.service.retries.len(), 1);
    assert_eq!(api.service.retries[0].attempts, 1);
    assert!(
        api.service.retries[0].due
            >= before + Duration::from_millis(api.service.config.close_retry_ms)
    );
    // The remaining budget runs out with no other entry left behind.
    for _ in 1..api.service.config.close_retries {
        api.service.retry_close().await.unwrap();
    }
    assert!(api.service.retries.is_empty());
    assert!(api.service.in_flight.is_none());
    peer.abort();
}

#[tokio::test]
async fn rescheduling_during_a_confirmed_attempt_returns_one_slot() {
    let (mut api, backend, host, peer) = fake_service().await;
    let id = open_fake(&mut api).await;
    api.service.release_ended(&id);
    api.service.during_attempt = Some(|service| {
        reschedule(service);
        None
    });
    api.service.retry_close().await.unwrap();
    assert!(backend.terminals()[0].was_killed());
    assert!(host.sessions().is_empty());
    assert!(api.service.retries.is_empty());
    assert_eq!(api.service.released.len(), 1);
    assert!(api.service.sessions["session"].released);
    peer.abort();
}

#[tokio::test]
async fn one_pending_close_per_generation() {
    let (mut api, _, _, peer) = fake_service().await;
    let params = json!({"session_id": "session", "harness": "test", "workdir_alias": "workspace", "cols": 80, "rows": 24, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}});
    api.service
        .execute(
            "session.open",
            &params,
            None,
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
    let id: SessionId = "session".to_owned().try_into().unwrap();
    api.service.release_ended(&id);
    api.service.retries[0].attempts = 2;
    api.service.release_ended(&id);
    api.service.invalidate(id).await;
    assert_eq!(api.service.retries.len(), 1);
    // The attempt already queued keeps its budget.
    assert_eq!(api.service.retries[0].attempts, 2);
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn ready_host_call_is_not_polled_at_the_deadline() {
    let (mut api, _, _, peer) = fake_service().await;
    let deadline = Instant::now() + Duration::from_secs(5);
    let ready = || std::future::ready(Ok::<_, ClientError>(()));
    assert_eq!(api.service.wait_host(ready(), deadline).await, Ok(()));
    tokio::time::advance(Duration::from_secs(5)).await;
    let mut polls = 0;
    for _ in 0..32 {
        let response = std::future::poll_fn(|_| {
            polls += 1;
            std::task::Poll::Ready(Ok::<_, ClientError>(()))
        });
        assert_eq!(
            api.service.wait_host(response, deadline).await,
            Err(ApiError::HostTimeout)
        );
    }
    assert_eq!(polls, 0);
    peer.abort();
}

/// A service whose host side the test writes by hand; `host.hello` is already answered.
async fn hand_driven_service() -> (LocalApi, tokio::io::DuplexStream) {
    use crate::pty_client::ClientConfig;
    use ads_ptyhost::wire::{self, ResultBody};
    use tokio::io::AsyncWriteExt;
    let (near, mut far) = tokio::io::duplex(65536);
    let hello = async {
        let wire::Frame::Json(payload) = wire::read_frame(&mut far, 131072).await.unwrap().unwrap()
        else {
            panic!()
        };
        let hello = wire::Request::parse(&payload).unwrap();
        far.write_all(
            &wire::encode_json(&wire::Response {
                id: Some(hello.id),
                outcome: Ok(ResultBody::Hello(wire::HelloResult {
                    contract: Default::default(),
                })),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    };
    let config = ClientConfig {
        max_frame_bytes: 131072,
        queue_capacity: 8,
    };
    let (client, ()) = tokio::join!(PtyClient::over(near, config), hello);
    let api = LocalApi::bind(
        ApiConfig::from_toml_str("").unwrap(),
        client.unwrap(),
        Arc::new(DisabledLauncher),
    )
    .await
    .unwrap();
    (api, far)
}

#[tokio::test(start_paused = true)]
async fn ready_reply_wins_over_a_deadline_crossed_by_a_host_event() {
    use tokio::io::AsyncWriteExt;
    let (mut api, mut far) = hand_driven_service().await;
    api.service.sessions.insert(
        "session".to_owned(),
        Session {
            generation: 1,
            offset: 0,
            last_host_seq: 0,
            ended: false,
            closing: false,
            invalidated: false,
            released: false,
            failed_open: false,
            queue_id: None,
            self_released: false,
        },
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let (reply, answer) = oneshot::channel::<()>();
    let response = async { answer.await.map_err(|_| ClientError::Disconnected) };
    let log = api.service.log.clone();
    let (result, ()) = tokio::join!(api.service.wait_host(response, deadline), async {
        // The output handler waits for the log while the deadline passes and the reply arrives.
        let held = log.lock().await;
        let id = "session".to_owned().try_into().unwrap();
        far.write_all(&ads_ptyhost::wire::encode_output(&id, 1, b"terminal-sentinel").unwrap())
            .await
            .unwrap();
        // The clock only moves once every task waits: the handler is blocked on the log.
        tokio::time::sleep(Duration::from_millis(1)).await;
        tokio::time::advance(Duration::from_secs(5)).await;
        reply.send(()).unwrap();
        drop(held);
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        log.lock().await.after("session/session", 0).unwrap().len(),
        1
    );
}

#[tokio::test]
async fn failed_created_event_closes_the_opened_host_session() {
    let (mut api, backend, host, peer) = fake_service().await;
    api.service.log.lock().await.exhaust_sequence("session");
    let params = json!({"session_id": "session", "harness": "test", "workdir_alias": "workspace", "cols": 80, "rows": 24, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}});
    assert_eq!(
        api.service
            .execute(
                "session.open",
                &params,
                None,
                Instant::now() + Duration::from_secs(5)
            )
            .await
            .map(|_| ()),
        Err(ApiError::SetupFailed)
    );
    // The record stays until the queued close is confirmed by the host.
    assert!(!backend.terminals()[0].was_killed());
    assert_eq!(api.service.sessions.len(), 1);
    api.service.retry_close().await.unwrap();
    assert!(backend.terminals()[0].was_killed());
    assert!(host.sessions().is_empty());
    assert!(api.service.sessions.is_empty());
    assert!(
        api.service
            .log
            .lock()
            .await
            .after("session/session", 0)
            .unwrap()
            .is_empty()
    );
    peer.abort();
}
#[tokio::test]
async fn bounded_host_queue_survives_a_paused_consumer() {
    use crate::pty_client::ClientConfig;
    use ads_ptyhost::wire::{self, Call, ResultBody};
    use tokio::io::AsyncWriteExt;
    let (near, mut far) = tokio::io::duplex(4096);
    let (begin, ready) = oneshot::channel();
    let peer = tokio::spawn(async move {
        let wire::Frame::Json(payload) = wire::read_frame(&mut far, 131072).await.unwrap().unwrap()
        else {
            panic!()
        };
        let hello = wire::Request::parse(&payload).unwrap();
        far.write_all(
            &wire::encode_json(&wire::Response {
                id: Some(hello.id),
                outcome: Ok(ResultBody::Hello(wire::HelloResult {
                    contract: Default::default(),
                })),
            })
            .unwrap(),
        )
        .await
        .unwrap();
        ready.await.unwrap();
        let id = "unknown".to_owned().try_into().unwrap();
        for seq in 1..=40 {
            far.write_all(&wire::encode_output(&id, seq, b"terminal-sentinel").unwrap())
                .await
                .unwrap();
        }
        let wire::Frame::Json(payload) = wire::read_frame(&mut far, 131072).await.unwrap().unwrap()
        else {
            panic!()
        };
        let request = wire::Request::parse(&payload).unwrap();
        assert!(matches!(request.call, Call::List(_)));
        far.write_all(
            &wire::encode_json(&wire::Response {
                id: Some(request.id),
                outcome: Ok(ResultBody::SessionList(wire::SessionList {
                    sessions: vec![],
                })),
            })
            .unwrap(),
        )
        .await
        .unwrap();
        std::future::pending::<()>().await;
    });
    let client = PtyClient::over(
        near,
        ClientConfig {
            max_frame_bytes: 131072,
            queue_capacity: 2,
        },
    )
    .await
    .unwrap();
    let mut api = LocalApi::bind(
        ApiConfig::from_toml_str("").unwrap(),
        client,
        Arc::new(DisabledLauncher),
    )
    .await
    .unwrap();
    begin.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let host = api.service.host.commands();
    let result = timeout(
        Duration::from_secs(2),
        api.service
            .wait_host(host.list(), Instant::now() + Duration::from_secs(2)),
    )
    .await
    .unwrap();
    peer.abort();
    assert!(result.unwrap().sessions.is_empty());
}

pub(crate) async fn authenticate(
    port: u16,
    token: &str,
) -> tokio_tungstenite::WebSocketStream<TcpStream> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://127.0.0.1:{port}/")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:5173".parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    let hello = json!({"jsonrpc": "2.0", "id": "01ARZ3NDEKTSV4RRFFQ69G5FAB", "method": "auth.hello", "params": {"token": token, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}}});
    ws.send(Message::Text(hello.to_string().into()))
        .await
        .unwrap();
    let reply: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(reply["result"]["accepted"], true);
    ws
}

#[tokio::test]
async fn run_keeps_serving_while_accept_fails() {
    use crate::pty_client::ClientConfig;
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
    let host =
        Arc::new(PtyHost::new(Arc::new(FakeBackend::new()), HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(4096);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = PtyClient::over(near, ClientConfig::recommended(host.config()))
        .await
        .unwrap();
    let api = LocalApi::bind(
        ApiConfig::from_toml_str("accept_retry_ms = 20").unwrap(),
        client,
        Arc::new(DisabledLauncher),
    )
    .await
    .unwrap();
    let port = api.port().unwrap();
    let token = api
        .launch_url()
        .unwrap()
        .split_once("&token=")
        .unwrap()
        .1
        .to_owned();
    let hooks = api.test_hooks();
    let running = tokio::spawn(api.run());
    let mut first = timeout(Duration::from_secs(5), authenticate(port, &token))
        .await
        .unwrap();
    let start = Instant::now();
    hooks.accept_retry.hold();
    hooks.fail_accepts(25);
    // The accept already waiting takes this socket; the next ones hit the injected failures.
    let _armed = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let late = tokio::spawn({
        let token = token.clone();
        async move { authenticate(port, &token).await }
    });
    timeout(
        Duration::from_secs(5),
        hooks.accept_retry.reached.notified(),
    )
    .await
    .unwrap();
    assert_eq!(hooks.accept_faults_left(), 24);
    // The service answers while the next accept attempt is held.
    let subscribe = json!({"jsonrpc": "2.0", "id": "01ARZ3NDEKTSV4RRFFQ69G5FAC", "method": "events.subscribe", "params": {"stream": "session/none", "after_seq": 0, "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAC"}}});
    first
        .send(Message::Text(subscribe.to_string().into()))
        .await
        .unwrap();
    let reply = timeout(Duration::from_secs(5), first.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
    assert_eq!(reply["result"]["accepted"], true);
    assert_eq!(hooks.accept_faults_left(), 24);
    hooks.accept_retry.release();
    timeout(Duration::from_secs(5), late)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hooks.accept_faults_left(), 0);
    assert!(start.elapsed() >= Duration::from_millis(500));
    assert!(!running.is_finished());
    running.abort();
    peer.abort();
}

#[tokio::test]
async fn evicted_connections_still_count_against_the_pending_cap() {
    use crate::pty_client::ClientConfig;
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
    let host =
        Arc::new(PtyHost::new(Arc::new(FakeBackend::new()), HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(4096);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = PtyClient::over(near, ClientConfig::recommended(host.config()))
        .await
        .unwrap();
    let api = LocalApi::bind(
        ApiConfig::from_toml_str("max_pending_auth = 1\nauth_timeout_ms = 60000").unwrap(),
        client,
        Arc::new(DisabledLauncher),
    )
    .await
    .unwrap();
    let port = api.port().unwrap();
    let hooks = api.test_hooks();
    let pending = api.pending.clone();
    let running = tokio::spawn(api.run());
    let wait_live = |count: usize| {
        let hooks = hooks.clone();
        async move {
            timeout(Duration::from_secs(5), async {
                while hooks.pending().0 != count {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap()
        }
    };
    let mut oldest = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    wait_live(1).await;
    // The evicted task is held before it ends, so its slot is still taken.
    hooks.evicted_exit.hold();
    let _newest = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    timeout(
        Duration::from_secs(5),
        hooks.evicted_exit.reached.notified(),
    )
    .await
    .unwrap();
    assert_eq!(pending.available_permits(), 0);
    assert_eq!(hooks.pending().0, 1);
    assert_eq!(hooks.pending().1, 1);
    hooks.evicted_exit.release();
    use tokio::io::AsyncReadExt;
    let mut byte = [0u8; 1];
    let read = timeout(Duration::from_secs(5), oldest.read(&mut byte))
        .await
        .unwrap();
    assert!(matches!(read, Ok(0) | Err(_)));
    wait_live(1).await;
    assert_eq!(hooks.pending().1, 1);
    running.abort();
    peer.abort();
}

#[tokio::test]
async fn invalidation_during_a_batch_suspends_the_remaining_frames() {
    let log = Arc::new(Mutex::new(EventLog::new(8, 4)));
    let stream = {
        let mut log = log.lock().await;
        for _ in 0..3 {
            log.append(
                "s",
                "resized",
                json!({"session_id": "s", "cols": 80, "rows": 24}),
                None,
            )
            .unwrap();
        }
        log.subscribe("session/s", 0).unwrap()
    };
    let Poll::Events(events) = stream.poll(0) else {
        panic!("expected events")
    };
    assert_eq!(events.len(), 3);
    let sent = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (shared_log, shared_sent) = (log.clone(), sent.clone());
    // The first frame is still being sent when the session is invalidated.
    let mut sink = Box::pin(futures_util::sink::unfold(
        (),
        move |(), message: Message| {
            let (log, sent) = (shared_log.clone(), shared_sent.clone());
            async move {
                sent.lock()
                    .unwrap()
                    .push(message.to_text().unwrap().to_owned());
                log.lock().await.invalidate("s", Closing::Pending);
                Ok::<_, std::convert::Infallible>(())
            }
        },
    ));
    let mut after = 0;
    deliver(
        &mut sink,
        events,
        &mut after,
        &stream,
        &ApiConfig::from_toml_str("").unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert_eq!(after, 1);
    assert_eq!(stream.poll(after), Poll::Wait);
}

/// How a task of the stand-in queue ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    Outcome(TaskOutcome),
    /// The recovery after a restart ended it: the recorded state and reason.
    Recovery(
        CommonQueueTaskStateV1,
        Option<EventQueueTaskStateChangedV2DataReason>,
    ),
}

/// A queue that hands out its tasks oldest first, one running at a time, and records outcomes.
#[derive(Default)]
struct StubQueue {
    enabled: std::sync::atomic::AtomicBool,
    queued: std::sync::Mutex<VecDeque<ads_contracts::RecordQueueTaskV3>>,
    running: std::sync::Mutex<Option<RecordQueueTaskV3>>,
    ended: std::sync::Mutex<Vec<RecordQueueTaskV3>>,
    finished: std::sync::Mutex<Vec<(String, End)>>,
    /// Storage failures the next dispatches and outcome writes answer with, before they work.
    dispatch_failures: std::sync::atomic::AtomicUsize,
    finish_failures: std::sync::atomic::AtomicUsize,
    reconcile_failures: std::sync::atomic::AtomicUsize,
    restore_failures: std::sync::atomic::AtomicUsize,
    session_failures: std::sync::atomic::AtomicUsize,
    reconciled: std::sync::atomic::AtomicUsize,
    /// Errors outside storage the next dispatches and recovery reads answer with.
    broken_dispatches: std::sync::atomic::AtomicUsize,
    broken_recoveries: std::sync::atomic::AtomicUsize,
    /// While set, `start` waits for the test to drop the sender.
    start_gate: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    /// While set, each `add` waits for one message of the test.
    add_gate: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    /// Replaces the `host_confirm_seconds` of the default policy.
    host_confirm: Option<Duration>,
}
impl StubQueue {
    fn with_tasks(enabled: bool, tools: &[Option<&str>]) -> Arc<Self> {
        let queued = tools
            .iter()
            .enumerate()
            .map(|(n, tool)| {
                serde_json::from_value(json!({"version": 3, "id": format!("task-{n}"), "queue_id": "queue-01", "origin": {"kind": "manual", "request_id": format!("request-{n}")}, "title": "Check the docs", "workspace_alias": "docs", "tool": tool, "state": "queued", "attempts": 0, "attempt_limit": 2, "created_at": "2030-01-02T03:04:05Z", "updated_at": "2030-01-02T03:04:05Z"}))
                    .unwrap()
            })
            .collect();
        Arc::new(Self {
            enabled: enabled.into(),
            queued: std::sync::Mutex::new(queued),
            ..Self::default()
        })
    }
    fn queued(&self) -> usize {
        self.queued.lock().unwrap().len()
    }
    fn finished(&self) -> Vec<(String, End)> {
        self.finished.lock().unwrap().clone()
    }
    fn end(&self, task: &CommonIdV1, end: End) -> Result<bool, ApiError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self
            .finish_failures
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::StorageBusy);
        }
        let mut running = self.running.lock().unwrap();
        if running.as_ref().map(|running| &running.id) != Some(task) {
            return Ok(false);
        }
        let mut ended = running.take().unwrap();
        ended.state = match &end {
            End::Outcome(TaskOutcome::Succeeded) => CommonQueueTaskStateV1::Review,
            End::Outcome(_) => CommonQueueTaskStateV1::Failed,
            End::Recovery(state, _) => *state,
        };
        self.ended.lock().unwrap().push(ended);
        let mut finished = self.finished.lock().unwrap();
        finished.push((task.as_str().to_owned(), end));
        Ok(true)
    }
}
impl QueueControl for StubQueue {
    fn served_id(&self) -> Option<CommonIdV1> {
        Some(queue_01())
    }
    fn add(
        &self,
        _: &LocalSession,
        _: &CommandQueueAddV1Params,
        _: &str,
    ) -> Result<bool, ApiError> {
        if let Some(gate) = &*self.add_gate.lock().unwrap() {
            let _ = gate.recv();
        }
        Ok(true)
    }
    fn state(
        &self,
        _: &LocalSession,
        _: &CommonIdV1,
    ) -> Result<ads_contracts::RecordTaskQueueV1State, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    fn get(
        &self,
        _: &LocalSession,
        _: &CommonIdV1,
    ) -> Result<ads_contracts::CommandQueueGetResponseV3Result, ApiError> {
        Ok(serde_json::from_value(json!({"queue_id": "queue-01", "state": "enabled", "policy": null, "tasks": [], "more_tasks": false})).unwrap())
    }
    fn start(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        if let Some(gate) = self.start_gate.lock().unwrap().take() {
            let _ = gate.recv();
        }
        self.enabled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn stop(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<bool, ApiError> {
        Ok(self
            .enabled
            .swap(false, std::sync::atomic::Ordering::SeqCst))
    }
    fn dispatch_next(
        &self,
        _: &CommonIdV1,
    ) -> Result<Option<ads_contracts::RecordQueueTaskV3>, ApiError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self
            .dispatch_failures
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::StorageBusy);
        }
        if self
            .broken_dispatches
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::Invalid);
        }
        let mut running = self.running.lock().unwrap();
        if !self.enabled.load(SeqCst) || running.is_some() {
            return Ok(None);
        }
        let mut task = self.queued.lock().unwrap().pop_front();
        if let Some(task) = &mut task {
            task.state = ads_contracts::CommonQueueTaskStateV1::Running;
            task.attempts = ads_contracts::RecordQueueTaskV3Attempts::new(1).unwrap();
        }
        *running = task.clone();
        Ok(task)
    }
    fn is_enabled(&self, _: &CommonIdV1) -> Result<bool, ApiError> {
        Ok(self.enabled.load(std::sync::atomic::Ordering::SeqCst))
    }
    fn started_tasks(&self) -> Result<Vec<RecordQueueTaskV3>, ApiError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self
            .reconcile_failures
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::StorageBusy);
        }
        if self
            .broken_recoveries
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::Invalid);
        }
        self.reconciled.fetch_add(1, SeqCst);
        let mut tasks = self.ended.lock().unwrap().clone();
        tasks.extend(self.running.lock().unwrap().clone());
        Ok(tasks)
    }
    fn session_ids(&self) -> Result<HashMap<CommonIdV1, CommonIdV1>, ApiError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self
            .session_failures
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::StorageBusy);
        }
        // A readable id for the assertions; the real queue records a random one.
        let recorded = |task: &RecordQueueTaskV3| {
            let id = format!("queue:{}-{}", task.id.as_str(), task.attempts.get());
            (task.id.clone(), CommonIdV1::new(id).unwrap())
        };
        let mut ids: HashMap<_, _> = self.ended.lock().unwrap().iter().map(recorded).collect();
        ids.extend(self.running.lock().unwrap().iter().map(recorded));
        Ok(ids)
    }
    fn host_confirm(&self) -> Result<Duration, ApiError> {
        if let Some(limit) = self.host_confirm {
            return Ok(limit);
        }
        let policy: ads_core::queue::QueuePolicy =
            toml::from_str(ads_core::queue::DEFAULT_POLICY).unwrap();
        Ok(Duration::from_secs(policy.host_confirm_seconds.get()))
    }
    fn restore_task(
        &self,
        _: &CommonIdV1,
        task: &CommonIdV1,
        process: HostProcess,
    ) -> Result<RunningAfterRestart, ApiError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self
            .restore_failures
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ApiError::StorageBusy);
        }
        let policy = toml::from_str(ads_core::queue::DEFAULT_POLICY).unwrap();
        let running = self.running.lock().unwrap().clone().unwrap();
        let restored = ads_core::queue::restore_running_task(&running, process, &policy);
        if let RunningAfterRestart::Fail(change)
        | RunningAfterRestart::Abandon(change)
        | RunningAfterRestart::Cancel(change) = &restored
        {
            self.end(task, End::Recovery(change.to, change.reason))?;
        }
        Ok(restored)
    }
    fn finish_task(
        &self,
        _: &CommonIdV1,
        task: &CommonIdV1,
        outcome: TaskOutcome,
    ) -> Result<bool, ApiError> {
        self.end(task, End::Outcome(outcome))
    }
}

/// The end of a task whose host stayed silent until the limit of the recovery.
fn host_unconfirmed(task: &str) -> (String, End) {
    let reason = EventQueueTaskStateChangedV2DataReason::HostUnconfirmed;
    let end = End::Recovery(CommonQueueTaskStateV1::Cancelled, Some(reason));
    (task.to_owned(), end)
}

fn queue_01() -> CommonIdV1 {
    CommonIdV1::new("queue-01").unwrap()
}

/// Port and token a client of `api` connects with.
fn address(api: &LocalApi) -> (u16, String) {
    let url = api.launch_url().unwrap();
    let token = url.split_once("&token=").unwrap().1.to_owned();
    (api.port().unwrap(), token)
}

/// Sends `method` for the queue of the tests and returns the reply.
async fn queue_command(
    ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>,
    method: &str,
) -> Value {
    let id = new_id().unwrap();
    let mut command = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {"queue_id": "queue-01", "_meta": {"origin": "local", "idempotency_key": id}}});
    if method == "queue.add" {
        command["params"]["title"] = json!("Check the docs");
        command["params"]["workspace_alias"] = json!("docs");
        command["params"]["tool"] = json!("tool-a");
    }
    ws.send(Message::Text(command.to_string().into()))
        .await
        .unwrap();
    let reply = ws.next().await.unwrap().unwrap();
    serde_json::from_str(reply.to_text().unwrap()).unwrap()
}

/// The next request the daemon wrote to a hand-driven host.
async fn host_request(far: &mut tokio::io::DuplexStream) -> ads_ptyhost::wire::Request {
    use ads_ptyhost::wire::{Frame, Request, read_frame};
    let frame = timeout(Duration::from_secs(300), read_frame(far, 131072)).await;
    let Frame::Json(payload) = frame.expect("no request came").unwrap().unwrap() else {
        panic!("expected a request")
    };
    Request::parse(&payload).unwrap()
}

/// Answers a request of a hand-driven host.
async fn host_answer(
    far: &mut tokio::io::DuplexStream,
    id: std::num::NonZeroU64,
    outcome: Result<ads_ptyhost::wire::ResultBody, ErrorCode>,
) {
    use ads_ptyhost::wire::{ErrorBody, Response, encode_json};
    use tokio::io::AsyncWriteExt;
    let outcome = outcome.map_err(|code| ErrorBody {
        code,
        message: "refused".into(),
        data: None,
    });
    let answer = encode_json(&Response {
        id: Some(id),
        outcome,
    });
    far.write_all(&answer.unwrap()).await.unwrap();
}

/// The list of a host that holds the live sessions `ids`.
fn live_sessions(ids: &[&str]) -> ads_ptyhost::wire::ResultBody {
    let entry = |id| json!({"session_id": id, "running": true, "exit_code": null, "oldest_seq": 1, "next_seq": 1});
    let sessions: Vec<_> = ids.iter().map(entry).collect();
    ads_ptyhost::wire::ResultBody::SessionList(
        serde_json::from_value(json!({"sessions": sessions})).unwrap(),
    )
}

#[tokio::test]
async fn a_silent_host_holds_no_command_during_recovery() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, mut far) = hand_driven_service().await;
    let api = api.with_queue(queue.clone());
    let host_timeout = Duration::from_millis(api.service.config.host_timeout_ms);
    let (port, token) = address(&api);
    let service = tokio::spawn(api.run());
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, ads_ptyhost::wire::Call::List(_)));
    // The host never answers; the client is served before its deadline.
    let stopped = timeout(host_timeout / 2, async {
        let mut ws = authenticate(port, &token).await;
        queue_command(&mut ws, "queue.stop").await
    })
    .await
    .expect("the recovery holds the service");
    assert_eq!(stopped["result"]["accepted"], true);
    assert_eq!(stopped["result"]["replayed"], false);
    assert!(queue.finished().is_empty(), "the recovery still waits");
    assert!(!service.is_finished());
    service.abort();
}

#[tokio::test(start_paused = true)]
async fn a_silent_recovery_keeps_one_list_request_in_flight() {
    use ads_ptyhost::wire::{self, Call, ResultBody};
    use tokio::io::AsyncWriteExt;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.launcher = Arc::new(FakeLauncher);
    api.service.waiting_queues.push(queue_01());
    let service = tokio::spawn(api.run());
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)));
    until(|| !queue.finished().is_empty()).await;
    assert_eq!(queue.queued(), 1, "the old session may still be alive");
    // The one request, answered late, is all the queue needs to go on.
    let sessions = serde_json::from_value(json!({"sessions": []})).unwrap();
    let answer = wire::encode_json(&wire::Response {
        id: Some(asked.id),
        outcome: Ok(ResultBody::SessionList(sessions)),
    });
    far.write_all(&answer.unwrap()).await.unwrap();
    let next = timeout(Duration::from_secs(60), host_request(&mut far)).await;
    assert!(
        matches!(next.unwrap().call, Call::Open(_)),
        "a second list was asked while the first had no answer"
    );
    service.abort();
}

#[tokio::test]
async fn a_stop_read_after_a_failed_start_leaves_the_backlog_queued() {
    // No task names a tool, so none of their sessions opens.
    let queue = StubQueue::with_tasks(false, &[None; 5]);
    let (release, gate) = std::sync::mpsc::channel();
    *queue.start_gate.lock().unwrap() = Some(gate);
    let (api, _backend, _host, peer) = fake_service().await;
    let api = api.with_queue(queue.clone());
    let hooks = api.test_hooks();
    let (port, token) = address(&api);
    let service = tokio::spawn(api.run());
    timeout(Duration::from_secs(30), async {
        let mut owner = authenticate(port, &token).await;
        let mut other = authenticate(port, &token).await;
        // The stop waits behind the start when the first task of the backlog fails.
        let (started, stopped, ()) = tokio::join!(
            queue_command(&mut owner, "queue.start"),
            async {
                until(|| hooks.queued_commands() == 1).await;
                queue_command(&mut other, "queue.stop").await
            },
            async {
                until(|| hooks.queued_commands() == 2).await;
                drop(release);
            }
        );
        assert_eq!(started["result"]["accepted"], true);
        assert_eq!(stopped["result"]["replayed"], false);
    })
    .await
    .unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Failed))]
    );
    assert_eq!(queue.queued(), 4);
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn commands_that_keep_arriving_do_not_hold_the_next_task() {
    // No task names a tool, so none of their sessions opens.
    let queue = StubQueue::with_tasks(true, &[None; 8]);
    let (release, gate) = std::sync::mpsc::channel();
    *queue.add_gate.lock().unwrap() = Some(gate);
    let (api, _backend, _host, peer) = fake_service().await;
    let api = api.with_queue(queue.clone());
    let hooks = api.test_hooks();
    let (port, token) = address(&api);
    let service = tokio::spawn(api.run());
    let mut adds = VecDeque::new();
    for sent in 1..=5 {
        let mut ws = authenticate(port, &token).await;
        adds.push_back(tokio::spawn(async move {
            queue_command(&mut ws, "queue.add").await
        }));
        until(|| hooks.queued_commands() == sent).await;
        // The add before this one ends only now, so one command always waits.
        if sent > 1 {
            release.send(()).unwrap();
            let added = adds.pop_front().unwrap().await.unwrap();
            assert_eq!(added["result"]["accepted"], true);
        }
    }
    let next = timeout(
        Duration::from_secs(10),
        until(|| queue.finished().len() >= 2),
    );
    assert!(next.await.is_ok(), "the next task waits for later commands");
    assert!(!adds[0].is_finished(), "a command still waits");
    drop(release);
    service.abort();
    peer.abort();
}

/// Fails the first of two tasks with one place for sessions, and sends a `session.open` by hand
/// once the turn of the commands is counted. With `pending`, that turn has a `queue.add` whose
/// change lasts until the open had its chance. The second task takes the place.
async fn open_by_hand_after_the_turn_is_counted(pending: bool) {
    let queue = StubQueue::with_tasks(false, &[None, Some("tool-a")]);
    let (start, start_gate) = std::sync::mpsc::channel::<()>();
    let (add, add_gate) = std::sync::mpsc::channel::<()>();
    *queue.start_gate.lock().unwrap() = Some(start_gate);
    *queue.add_gate.lock().unwrap() = Some(add_gate);
    let (api, _backend, host, peer) = fake_service().await;
    let api = api.with_queue(queue.clone());
    let (hooks, turn) = (api.test_hooks(), api.service.turn_taken.clone());
    let (port, token) = address(&api);
    let service = tokio::spawn(api.run());
    let mut owner = authenticate(port, &token).await;
    let mut by_hand = authenticate(port, &token).await;
    turn.hold();
    // Every connection stays open: the end of one would be one more event of the loop.
    let started = tokio::spawn(async move {
        let reply = queue_command(&mut owner, "queue.start").await;
        (owner, reply)
    });
    until(|| hooks.queued_commands() == 1).await;
    let mut sent = 1;
    let mut added = None;
    if pending {
        let mut other = authenticate(port, &token).await;
        added = Some(tokio::spawn(async move {
            queue_command(&mut other, "queue.add").await
        }));
        sent += 1;
        until(|| hooks.queued_commands() == sent).await;
    }
    drop(start);
    let counted = timeout(Duration::from_secs(30), turn.reached.notified());
    counted.await.expect("the first task did not fail");
    let (_owner, started) = started.await.unwrap();
    assert_eq!(started["result"]["accepted"], true);
    let opened = tokio::spawn(async move {
        let id = new_id().unwrap();
        let open = json!({"jsonrpc": "2.0", "id": id, "method": "session.open", "params": open_by_hand("by-hand")});
        by_hand
            .send(Message::Text(open.to_string().into()))
            .await
            .unwrap();
        let reply = by_hand.next().await.unwrap().unwrap();
        serde_json::from_str::<Value>(reply.to_text().unwrap()).unwrap()
    });
    until(|| hooks.queued_commands() == sent + 1).await;
    // The waiting commands are the only ready event of the loop: if it may read the open, it does
    // so before the second task starts.
    turn.release();
    if let Some(added) = added {
        // The pending change keeps the turn from ending, so by the end of a login the loop has
        // read every command it may read, whichever it took first.
        authenticate(port, &token).await;
        assert!(!added.is_finished(), "the change is still pending");
        drop(add);
        assert_eq!(added.await.unwrap()["result"]["accepted"], true);
    }
    let opened = opened.await.unwrap();
    assert_eq!(
        session_ids(&host),
        ["queue:task-1-1"],
        "the open went first"
    );
    assert_eq!(opened["error"]["message"], "capacity exceeded");
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn an_open_after_an_empty_turn_waits_for_the_next_task() {
    open_by_hand_after_the_turn_is_counted(false).await;
}

#[tokio::test]
async fn an_open_after_a_turn_with_a_pending_change_waits_for_the_next_task() {
    open_by_hand_after_the_turn_is_counted(true).await;
}

#[tokio::test]
async fn a_stopped_queue_opens_no_session() {
    let (mut api, _backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(false, &[Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert!(host.sessions().is_empty());
    assert_eq!(queue.queued(), 1);
    assert!(queue.finished().is_empty());
    peer.abort();
}

#[tokio::test]
async fn an_enabled_queue_opens_one_session_for_its_oldest_task() {
    let (mut api, backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service
        .dispatch_queue(&queue_01(), Some("01ARZ3NDEKTSV4RRFFQ69G5FAB"))
        .await
        .unwrap();
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(host.sessions().len(), 1);
    assert_eq!(queue.queued(), 1, "a second dispatch starts nothing");
    let spec = backend.terminals()[0].spec();
    let config = ApiConfig::from_toml_str("").unwrap();
    assert_eq!(
        (spec.size.cols, spec.size.rows),
        (config.queue_session_cols, config.queue_session_rows)
    );
    let (session, run) = api.service.queue_runs.iter().next().unwrap();
    assert_eq!(run.1.as_str(), "task-0");
    let stream = api
        .service
        .log
        .lock()
        .await
        .subscribe(&format!("session/{session}"), 0)
        .unwrap();
    let Poll::Events(events) = stream.poll(0) else {
        panic!("expected events")
    };
    assert_eq!(events[0]["data"]["task_id"], "task-0");
    assert_eq!(events[0]["cause"], "01ARZ3NDEKTSV4RRFFQ69G5FAB");
    assert!(queue.finished().is_empty());
    peer.abort();
}

#[tokio::test]
async fn a_dispatch_that_fails_on_storage_is_tried_again() {
    let (mut api, _backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .dispatch_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert!(host.sessions().is_empty());
    assert_eq!(api.service.waiting_queues, [queue_01()]);
    assert!(api.service.queue_retry_due.is_some());
    // Nothing starts while the wait lasts; once it ends, the queue gets its session.
    api.service.settle_runs().await.unwrap();
    assert!(host.sessions().is_empty());
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert_eq!(host.sessions().len(), 1);
    assert_eq!(queue.queued(), 0);
    peer.abort();
}

#[tokio::test]
async fn a_task_whose_session_id_is_not_read_opens_later() {
    let (api, _backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .session_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert!(host.sessions().is_empty());
    assert!(queue.finished().is_empty(), "the attempt is kept");
    assert!(api.service.queue_retry_due.take().is_some());
    api.service.settle_runs().await.unwrap();
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    assert!(api.service.refused_opens.is_empty());
    peer.abort();
}

#[tokio::test]
async fn an_outcome_that_fails_on_storage_is_written_again() {
    let (mut api, _backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    let run = api.service.queue_runs.values().next().unwrap().clone();
    queue
        .finish_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api.service.finish_run(run, TaskOutcome::Succeeded).await;
    assert!(queue.finished().is_empty());
    assert_eq!(api.service.unrecorded.len(), 1);
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Succeeded))]
    );
    assert!(api.service.unrecorded.is_empty());
    peer.abort();
}

#[tokio::test]
async fn a_task_whose_session_does_not_open_is_finished_failed() {
    let (mut api, _backend, host, peer) = fake_service().await;
    // The first tasks name no tool, so the launcher cannot open their sessions.
    let queue = StubQueue::with_tasks(true, &[None, None, Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Failed))]
    );
    assert_eq!(queue.queued(), 2, "the loop reads the commands first");
    // With no command waiting, the loop goes on with the backlog by itself.
    let service = tokio::spawn(api.run());
    until(|| session_ids(&host) == ["queue:task-2-1"]).await;
    assert_eq!(
        queue.finished(),
        [
            ("task-0".to_owned(), End::Outcome(TaskOutcome::Failed)),
            ("task-1".to_owned(), End::Outcome(TaskOutcome::Failed))
        ]
    );
    assert_eq!(queue.queued(), 0);
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn a_task_session_that_exits_cleanly_is_finished_for_review() {
    let (mut api, backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    queue_text::type_text(&mut api).await;
    backend.terminals()[0].exit(0);
    timeout(Duration::from_secs(10), async {
        while api.service.ended_runs.is_empty() {
            let event = api.service.host.next().await.unwrap();
            api.service.event(event).await.unwrap();
        }
    })
    .await
    .unwrap();
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Succeeded))]
    );
    // The ended session keeps its slot until the host confirms the close.
    assert_eq!(queue.queued(), 1);
    api.service.retry_close().await.unwrap();
    api.service.settle_runs().await.unwrap();
    assert_eq!(queue.queued(), 0, "the freed slot starts the next task");
    peer.abort();
}

#[tokio::test]
async fn an_exited_task_session_holds_its_queue_until_released() {
    let (mut api, backend, host, peer) = fake_service_with("max_sessions = 2").await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    queue_text::type_text(&mut api).await;
    backend.terminals()[0].exit(0);
    timeout(Duration::from_secs(10), async {
        while api.service.ended_runs.is_empty() {
            let event = api.service.host.next().await.unwrap();
            api.service.event(event).await.unwrap();
        }
    })
    .await
    .unwrap();
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Succeeded))]
    );
    assert_eq!(queue.queued(), 1, "the first session is still on the host");
    assert_eq!(host.sessions().len(), 1);
    api.service.retry_close().await.unwrap();
    api.service.settle_runs().await.unwrap();
    assert_eq!(queue.queued(), 0);
    peer.abort();
}

#[tokio::test]
async fn a_failed_outcome_write_in_dispatch_keeps_the_queue_waiting() {
    let (mut api, _backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[None, Some("tool-a")]);
    queue
        .finish_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(api.service.waiting_queues, [queue_01()]);
    api.service.commands_first = false;
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Failed))]
    );
    assert_eq!(queue.queued(), 0);
    assert_eq!(host.sessions().len(), 1);
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn a_task_whose_setup_fails_is_finished_once_after_the_storage_wait() {
    let (mut api, _backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .finish_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    let gate = api.service.before_setup.clone();
    gate.hold();
    let budget = Duration::from_millis(api.service.config.host_timeout_ms);
    let queue_id = queue_01();
    let (result, ()) = timeout(Duration::from_secs(60), async {
        tokio::join!(api.service.dispatch_queue(&queue_id, None), async {
            gate.reached.notified().await;
            tokio::time::advance(budget).await;
            gate.release();
        })
    })
    .await
    .unwrap();
    result.unwrap();
    assert_eq!(api.service.unrecorded.len(), 1);
    assert!(
        api.service.ended_runs.is_empty(),
        "the failed open owns the outcome"
    );
    api.service.settle_runs().await.unwrap();
    assert!(
        queue.finished().is_empty(),
        "nothing is written while waiting"
    );
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Failed))]
    );
    assert!(api.service.unrecorded.is_empty());
    peer.abort();
}

#[tokio::test]
async fn ended_runs_wait_for_the_storage_retry() {
    let (mut api, _backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    queue_text::type_text(&mut api).await;
    let session = api.service.queue_runs.keys().next().unwrap().clone();
    api.service.run_ended(&session, true);
    api.service.arm_queue_retry();
    api.service.settle_runs().await.unwrap();
    assert!(
        queue.finished().is_empty(),
        "nothing is written while waiting"
    );
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Succeeded))]
    );
    peer.abort();
}

#[tokio::test]
async fn restart_recovery_is_tried_again_after_a_storage_error() {
    let (mut api, _backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[]);
    queue
        .reconcile_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api = api.with_queue(queue.clone());
    api.service.settle_runs().await.unwrap();
    assert!(api.service.reconcile_pending);
    assert!(api.service.queue_retry_due.is_some());
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert!(!api.service.reconcile_pending);
    assert_eq!(
        queue.reconciled.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    peer.abort();
}

#[tokio::test]
async fn a_dispatch_that_fails_outside_storage_is_tried_again() {
    let (mut api, _backend, host, peer) = fake_service_with("queue_retry_ms = 10").await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .broken_dispatches
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(api.service.waiting_queues, [queue_01()]);
    let service = tokio::spawn(api.run());
    until(|| session_ids(&host) == ["queue:task-0-1"]).await;
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn a_recovery_that_fails_outside_storage_is_tried_again() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    queue
        .broken_recoveries
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let (api, _backend, _host, peer) = fake_service_with("queue_retry_ms = 10").await;
    let mut api = api.with_queue(queue.clone());
    api.service.settle_runs().await.unwrap();
    assert!(api.service.reconcile_pending, "the task is not settled yet");
    let service = tokio::spawn(api.run());
    // The host never had its session: the recovery ends the running task.
    until(|| !queue.finished().is_empty()).await;
    service.abort();
    peer.abort();
}

/// `queue.get` until it shows halted work, and what it shows.
async fn halted_work(ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let reply = queue_command(ws, "queue.get").await;
            if let Some(halted) = reply["result"].get("halted") {
                return halted.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the work never halted")
}

const QUICK_FAILURES: &str =
    "queue_retry_ms = 1\nqueue_failure_retry_max_ms = 2\nqueue_failure_attempts = 3";

#[tokio::test]
async fn a_dispatch_that_keeps_failing_halts_until_the_queue_starts_again() {
    use std::sync::atomic::Ordering::SeqCst;
    let (api, _backend, host, peer) = fake_service_with(QUICK_FAILURES).await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue.broken_dispatches.store(100, SeqCst);
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    let (port, token) = address(&api);
    let service = tokio::spawn(api.run());
    let mut ws = authenticate(port, &token).await;
    let halted = halted_work(&mut ws).await;
    assert_eq!(
        halted,
        json!({"stage": "dispatch", "code": ApiError::Invalid.code()})
    );
    assert_eq!(queue.broken_dispatches.load(SeqCst), 97, "three attempts");
    queue_command(&mut ws, "queue.start").await;
    until(|| queue.broken_dispatches.load(SeqCst) == 94).await;
    assert_eq!(halted_work(&mut ws).await, halted);
    assert_eq!(
        queue.broken_dispatches.load(SeqCst),
        94,
        "three new attempts"
    );
    queue.broken_dispatches.store(0, SeqCst);
    queue_command(&mut ws, "queue.start").await;
    until(|| session_ids(&host) == ["queue:task-0-1"]).await;
    let reply = queue_command(&mut ws, "queue.get").await;
    assert!(reply["result"].get("halted").is_none(), "{reply}");
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn a_recovery_that_keeps_failing_halts_and_starts_nothing() {
    use std::sync::atomic::Ordering::SeqCst;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    queue.broken_recoveries.store(100, SeqCst);
    let (api, _backend, host, peer) = fake_service_with(QUICK_FAILURES).await;
    let api = api.with_queue(queue.clone());
    let (port, token) = address(&api);
    let service = tokio::spawn(api.run());
    let mut ws = authenticate(port, &token).await;
    let halted = halted_work(&mut ws).await;
    assert_eq!(
        halted,
        json!({"stage": "recovery", "code": ApiError::Invalid.code()})
    );
    assert_eq!(queue.broken_recoveries.load(SeqCst), 97, "three attempts");
    queue_command(&mut ws, "queue.start").await;
    until(|| queue.broken_recoveries.load(SeqCst) == 94).await;
    assert_eq!(halted_work(&mut ws).await, halted);
    assert_eq!(
        queue.broken_recoveries.load(SeqCst),
        94,
        "three new attempts"
    );
    assert!(queue.finished().is_empty() && host.sessions().is_empty());
    assert_eq!(queue.queued(), 1);
    queue.broken_recoveries.store(0, SeqCst);
    queue_command(&mut ws, "queue.start").await;
    until(|| !queue.finished().is_empty()).await;
    let reply = queue_command(&mut ws, "queue.get").await;
    assert!(reply["result"].get("halted").is_none(), "{reply}");
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn a_recovery_failure_before_any_task_is_read_logs_the_served_queue() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .broken_recoveries
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let (api, _backend, _host, peer) = fake_service().await;
    let mut api = api.with_queue(queue);
    api.service.reconcile().await.unwrap();
    let line = api.service.failures.1.lock().unwrap().clone();
    assert!(line.contains("queue=queue-01 task=- "), "{line}");
    peer.abort();
}

#[tokio::test]
async fn starting_the_queue_resets_a_recovery_that_is_due_again() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .broken_recoveries
        .store(100, std::sync::atomic::Ordering::SeqCst);
    let (api, _backend, _host, peer) = fake_service_with(QUICK_FAILURES).await;
    let mut api = api.with_queue(queue);
    let later = || Instant::now() + Duration::from_secs(60);
    api.service.reconcile().await.unwrap();
    api.service.failures.wake(later());
    api.service.retry_halted(&queue_01());
    for _ in 0..2 {
        api.service.reconcile().await.unwrap();
        api.service.failures.wake(later());
    }
    assert!(api.service.failures.halted(&queue_01()).is_none());
    api.service.reconcile().await.unwrap();
    assert!(api.service.failures.halted(&queue_01()).is_some());
    peer.abort();
}

#[tokio::test]
async fn closing_a_task_session_settles_its_run() {
    let (mut api, _backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    let session = api.service.queue_runs.keys().next().unwrap().clone();
    let params = SessionParams {
        session_id: SessionId::new(session).unwrap(),
    };
    api.service
        .close(params, Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    assert!(api.service.queue_runs.is_empty());
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Failed))]
    );
    peer.abort();
}

#[tokio::test]
async fn dispatch_waits_for_pending_restart_recovery() {
    let (mut api, _backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue
        .reconcile_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api = api.with_queue(queue.clone());
    api.service.settle_runs().await.unwrap();
    assert!(api.service.reconcile_pending);
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(queue.queued(), 1, "nothing starts before recovery ran");
    assert!(host.sessions().is_empty());
    assert_eq!(api.service.waiting_queues, [queue_01()]);
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert!(!api.service.reconcile_pending);
    assert_eq!(queue.queued(), 0);
    assert_eq!(host.sessions().len(), 1);
    peer.abort();
}

/// Runs the first task of `queue` on a daemon that then goes away, leaving the host behind.
async fn leave_a_running_task(
    queue: &Arc<StubQueue>,
) -> (Arc<ads_ptyhost::FakeBackend>, Arc<ads_ptyhost::PtyHost>) {
    let (api, backend, host, peer) = fake_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(host.sessions().len(), 1);
    drop(api);
    peer.abort();
    (backend, host)
}

/// One turn of the restart recovery: the request to the host and its answer.
async fn recover(api: &mut LocalApi) {
    api.service.settle_runs().await.unwrap();
    let answer = api.service.listing.join_next().await.unwrap().unwrap();
    api.service.host_listed(answer).await.unwrap();
}

#[tokio::test]
async fn a_restart_takes_over_the_session_the_host_kept() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (backend, host) = leave_a_running_task(&queue).await;
    let (api, peer) = service_on(&host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    recover(&mut api).await;
    assert!(!api.service.reconcile_pending);
    assert!(queue.finished().is_empty(), "the task is still running");
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(queue.queued(), 1, "no second tool beside the first");
    assert_eq!(host.sessions().len(), 1);
    api.service.active("queue:task-0-1").unwrap();
    let events = api
        .service
        .log
        .lock()
        .await
        .after("session/queue:task-0-1", 0);
    assert_eq!(events.unwrap()[0]["data"]["task_id"], "task-0");
    // Its real end decides the task and frees the queue.
    backend.terminals()[0].exit(0);
    timeout(Duration::from_secs(10), async {
        while api.service.ended_runs.is_empty() {
            let event = api.service.host.next().await.unwrap();
            api.service.event(event).await.unwrap();
        }
    })
    .await
    .unwrap();
    api.service.settle_runs().await.unwrap();
    assert_eq!(
        queue.finished(),
        [("task-0".to_owned(), End::Outcome(TaskOutcome::Succeeded))]
    );
    api.service.retry_close().await.unwrap();
    api.service.settle_runs().await.unwrap();
    assert_eq!(queue.queued(), 0);
    peer.abort();
}

#[tokio::test]
async fn an_open_by_hand_leaves_the_place_of_a_session_to_take_back() {
    // The second time the storage is busy, so the daemon does not know yet which tasks run.
    for storage_failures in [0, 1] {
        let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
        let (_backend, host) = leave_a_running_task(&queue).await;
        queue
            .reconcile_failures
            .store(storage_failures, std::sync::atomic::Ordering::SeqCst);
        let (api, peer) = service_on(&host, "max_sessions = 1").await;
        let mut api = api.with_queue(queue.clone());
        api.service.settle_runs().await.unwrap();
        let opened = execute_by_hand(&mut api, "by-hand").await;
        assert_eq!(opened, Err(ApiError::Capacity), "the last place was taken");
        if storage_failures > 0 {
            api.service.queue_retry_due = None;
        }
        recover(&mut api).await;
        api.service.active("queue:task-0-1").unwrap();
        assert_eq!(api.service.sessions.len(), 1);
        assert_eq!(session_ids(&host), ["queue:task-0-1"]);
        peer.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_list_is_looked_at_again_by_the_deadline() {
    use ads_ptyhost::wire::Call;
    let mut queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    Arc::get_mut(&mut queue).unwrap().host_confirm = Some(Duration::from_secs(1));
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.config.queue_retry_ms = 300_000;
    let started = Instant::now();
    let service = tokio::spawn(api.run());
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)));
    host_answer(&mut far, asked.id, Err(ErrorCode::InternalError)).await;
    let settled = timeout(
        Duration::from_secs(2),
        until(|| !queue.finished().is_empty()),
    );
    assert!(settled.await.is_ok(), "the task outlives the deadline");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(!service.is_finished());
    service.abort();
}

/// Checks on the paused clock that `done` turns true at `due`: not 1 ms before, the step of the
/// timers, and no later than 1 ms after, when all the work of `due` has run.
async fn turns_true_at(due: Instant, done: impl Fn() -> bool) {
    let step = Duration::from_millis(1);
    tokio::time::sleep_until(due - step).await;
    assert!(!done(), "before the due time");
    tokio::time::sleep_until(due + step).await;
    assert!(done(), "after the due time");
}

/// Recovers a task on a silent host, with a limit of 1 s and a retry of 300 s. Returns the running
/// service, the host side to keep open and the start.
async fn recover_on_a_silent_host(
    queue: &Arc<StubQueue>,
) -> (
    tokio::task::JoinHandle<Result<(), ApiError>>,
    tokio::io::DuplexStream,
    Instant,
) {
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.config.queue_retry_ms = 300_000;
    let started = Instant::now();
    (tokio::spawn(api.run()), far, started)
}

/// Lets 900 s more pass: the task ended once and the service still runs.
async fn stays_cancelled(
    queue: &StubQueue,
    service: tokio::task::JoinHandle<Result<(), ApiError>>,
) {
    tokio::time::sleep(Duration::from_secs(900)).await;
    assert_eq!(queue.finished(), [host_unconfirmed("task-0")]);
    assert!(!service.is_finished());
    service.abort();
}

#[tokio::test(start_paused = true)]
async fn a_silent_host_ends_the_wait_of_an_earlier_storage_error() {
    let mut queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let stub = Arc::get_mut(&mut queue).unwrap();
    stub.host_confirm = Some(Duration::from_secs(1));
    // The first access to the task, right after the request to the host.
    stub.restore_failures = 1.into();
    let (service, _far, started) = recover_on_a_silent_host(&queue).await;
    let silence = started + Duration::from_secs(1);
    turns_true_at(silence, || !queue.finished().is_empty()).await;
    assert_eq!(
        queue
            .restore_failures
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    stays_cancelled(&queue, service).await;
}

#[tokio::test(start_paused = true)]
async fn a_storage_error_after_the_silence_waits_for_the_retry() {
    let mut queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let stub = Arc::get_mut(&mut queue).unwrap();
    stub.host_confirm = Some(Duration::from_secs(1));
    // Only the write of the end meets it, and that one comes with the silence.
    stub.finish_failures = 1.into();
    let (service, _far, started) = recover_on_a_silent_host(&queue).await;
    let silence = started + Duration::from_secs(1);
    let failures = &queue.finish_failures;
    let failed = || failures.load(std::sync::atomic::Ordering::SeqCst) == 0;
    turns_true_at(silence, failed).await;
    let retry = silence + Duration::from_secs(300);
    turns_true_at(retry, || !queue.finished().is_empty()).await;
    stays_cancelled(&queue, service).await;
}

#[tokio::test(start_paused = true)]
async fn a_list_that_met_a_busy_storage_is_used_after_the_deadline() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let (_backend, host) = leave_a_running_task(&queue).await;
    let (api, peer) = service_on(&host, "max_sessions = 1").await;
    let mut api = api.with_queue(queue.clone());
    api.service.settle_runs().await.unwrap();
    let answer = api.service.listing.join_next().await.unwrap().unwrap();
    queue
        .restore_failures
        .store(1, std::sync::atomic::Ordering::SeqCst);
    api.service.host_listed(answer).await.unwrap();
    assert!(api.service.reconcile_pending);
    tokio::time::advance(Duration::from_secs(61)).await;
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert!(queue.finished().is_empty(), "the task is still running");
    assert!(!api.service.reconcile_pending);
    assert!(api.service.leftovers.is_empty());
    api.service.active("queue:task-0-1").unwrap();
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    peer.abort();
}

#[tokio::test]
async fn a_restart_fails_the_task_whose_session_ended_and_closes_it() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let (backend, host) = leave_a_running_task(&queue).await;
    backend.terminals()[0].exit(0);
    let id = SessionId::new("queue:task-0-1").unwrap();
    host.wait_exit(&id).await.unwrap();
    let (api, peer) = service_on(&host, "max_sessions = 1").await;
    let mut api = api.with_queue(queue.clone());
    recover(&mut api).await;
    assert_eq!(
        queue.finished(),
        [(
            "task-0".to_owned(),
            End::Recovery(CommonQueueTaskStateV1::Failed, None)
        )]
    );
    let ended = queue.started_tasks().unwrap().remove(0);
    assert_eq!(ended.state, CommonQueueTaskStateV1::Failed);
    let closed = api.service.leftovers.join_next().await;
    closed.unwrap().unwrap().unwrap();
    assert!(host.sessions().is_empty(), "its slot on the host is free");
    peer.abort();
}

#[tokio::test]
async fn the_session_id_of_a_running_task_is_not_opened_by_hand() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    // The host lost the session of the task, so nothing there holds its id.
    let (api, _backend, host, peer) = fake_service().await;
    let mut api = api.with_queue(queue.clone());
    let opened = execute_by_hand(&mut api, "queue:task-0-1").await;
    assert_eq!(opened, Err(ApiError::Conflict));
    assert!(host.sessions().is_empty());
    recover(&mut api).await;
    assert_eq!(
        queue.finished(),
        [(
            "task-0".to_owned(),
            End::Recovery(CommonQueueTaskStateV1::Failed, None)
        )]
    );
    assert!(!api.service.reconcile_pending);
    peer.abort();
}

/// Restarts the daemon on `host`, with every task ended, and waits for the end of the cleaning.
async fn restart_and_clean(
    host: &Arc<ads_ptyhost::PtyHost>,
    queue: &Arc<impl QueueControl>,
) -> (LocalApi, tokio::task::JoinHandle<()>) {
    let (api, peer) = service_on(host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    api.service.settle_runs().await.unwrap();
    let cleaned = api.service.leftovers.join_next().await;
    cleaned.unwrap().unwrap().unwrap();
    (api, peer)
}

#[tokio::test]
async fn a_restart_keeps_the_sessions_opened_by_hand_after_a_task_ended() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let (_backend, host) = leave_a_running_task(&queue).await;
    let task = queue.started_tasks().unwrap().remove(0);
    let id = queue.session_ids().unwrap().remove(&task.id).unwrap();
    host.close(&SessionId::new(id.as_str()).unwrap())
        .await
        .unwrap();
    queue
        .finish_task(&queue_01(), &task.id, TaskOutcome::Succeeded)
        .unwrap();
    let (mut api, peer) = restart_and_clean(&host, &queue).await;
    let reused = execute_by_hand(&mut api, id.as_str()).await;
    execute_by_hand(&mut api, "by-hand").await.unwrap();
    let opened = session_ids(&host);
    drop(api);
    peer.abort();
    let (_api, peer) = restart_and_clean(&host, &queue).await;
    assert_eq!(session_ids(&host), opened, "the restart closed a session");
    assert_eq!(reused, Err(ApiError::Conflict));
    assert_eq!(opened, ["by-hand"]);
    peer.abort();
}

#[tokio::test]
async fn a_restart_keeps_a_session_opened_outside_the_queue_under_its_prefix() {
    let (_folder, logged, queue_id, session) = runner_queue("queue-outside-session", true);
    let queue = Arc::new(logged);
    add_task(&queue, &session, &queue_id, "First");
    let task = queue.dispatch_next(&queue_id).unwrap().unwrap();
    queue
        .finish_task(&queue_id, &task.id, TaskOutcome::Failed)
        .unwrap();
    let (api, _backend, host, peer) = fake_service().await;
    drop(api);
    peer.abort();
    let outside = format!("queue:{}-1", task.id.as_str());
    host.open(&SessionId::new(&outside).unwrap(), &fake_program())
        .unwrap();
    let (_api, peer) = restart_and_clean(&host, &queue).await;
    assert_eq!(session_ids(&host), [outside], "the restart closed it");
    peer.abort();
}

#[tokio::test]
async fn a_restart_closes_the_recorded_session_of_an_ended_task() {
    let (_folder, logged, queue_id, session) = runner_queue("queue-recorded-session", true);
    let queue = Arc::new(logged);
    add_task(&queue, &session, &queue_id, "First");
    let (api, _backend, host, peer) = fake_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_id, None).await.unwrap();
    let (task, recorded) = queue.session_ids().unwrap().into_iter().next().unwrap();
    assert_eq!(session_ids(&host), [recorded.as_str()]);
    drop(api);
    peer.abort();
    queue
        .finish_task(&queue_id, &task, TaskOutcome::Failed)
        .unwrap();
    let outside = SessionId::new("by-hand").unwrap();
    host.open(&outside, &fake_program()).unwrap();
    let (_api, peer) = restart_and_clean(&host, &queue).await;
    assert_eq!(session_ids(&host), ["by-hand"]);
    peer.abort();
}

#[tokio::test]
async fn a_record_without_a_session_id_is_read_and_closes_nothing() {
    let (_folder, logged, queue_id, session) = runner_queue("queue-without-session", true);
    let queue = Arc::new(logged);
    add_task(&queue, &session, &queue_id, "First");
    let task = start_without_session(&queue, &queue_id);
    queue
        .finish_task(&queue_id, &task, TaskOutcome::Failed)
        .unwrap();
    assert_eq!(queue.started_tasks().unwrap()[0].id, task);
    let (api, _backend, host, peer) = fake_service_with("max_sessions = 2").await;
    let old = [
        format!("{}-1", task.as_str()),
        format!("queue:{}-1", task.as_str()),
    ];
    for id in &old {
        let id = SessionId::new(id).unwrap();
        host.open(&id, &fake_program()).unwrap();
    }
    let mut api = api.with_queue(queue);
    api.service.settle_runs().await.unwrap();
    assert!(!api.service.reconcile_pending);
    assert!(api.service.leftovers.is_empty(), "nothing to close");
    let mut open = session_ids(&host);
    open.sort();
    assert_eq!(open, old);
    peer.abort();
}

#[tokio::test]
async fn the_session_id_is_recorded_before_the_host_is_asked_to_open() {
    use ads_ptyhost::wire::Call;
    let (_folder, logged, queue_id, session) = runner_queue("queue-session-first", true);
    let queue = Arc::new(logged);
    add_task(&queue, &session, &queue_id, "First");
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.launcher = Arc::new(FakeLauncher);
    api.service.reconcile_pending = false;
    let (dispatched, ()) = tokio::join!(api.service.dispatch_queue(&queue_id, None), async {
        let asked = host_request(&mut far).await;
        let Call::Open(open) = &asked.call else {
            panic!("expected an open: {:?}", asked.call)
        };
        let recorded = queue.session_ids().unwrap();
        let recorded: Vec<_> = recorded.values().map(CommonIdV1::as_str).collect();
        assert_eq!(recorded, [open.session_id.as_str()]);
        host_answer(&mut far, asked.id, Err(ErrorCode::InternalError)).await;
    });
    dispatched.unwrap();
}

#[tokio::test]
async fn a_restart_closes_only_the_session_the_ended_task_left() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let (_backend, host) = leave_a_running_task(&queue).await;
    let task = queue.started_tasks().unwrap().remove(0);
    queue
        .finish_task(&queue_01(), &task.id, TaskOutcome::Failed)
        .unwrap();
    let (mut api, peer) = service_on(&host, "max_sessions = 2").await;
    execute_by_hand(&mut api, "by-hand").await.unwrap();
    assert_eq!(host.sessions().len(), 2);
    drop(api);
    peer.abort();
    let (_api, peer) = restart_and_clean(&host, &queue).await;
    assert_eq!(session_ids(&host), ["by-hand"]);
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn a_silent_host_holds_the_queue_until_the_deadline() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, _far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    let started = Instant::now();
    api.service.settle_runs().await.unwrap();
    assert!(api.service.reconcile_pending);
    assert!(queue.finished().is_empty());
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(queue.queued(), 1, "nothing starts while the host is silent");
    api.service.waiting_queues.clear();
    while api.service.reconcile_pending {
        tokio::time::sleep_until(api.service.queue_retry_due.unwrap()).await;
        api.service.queue_retry_due = None;
        api.service.settle_runs().await.unwrap();
    }
    assert!(started.elapsed() >= Duration::from_secs(60));
    assert_eq!(queue.finished(), [host_unconfirmed("task-0")]);
}

#[tokio::test(start_paused = true)]
async fn a_list_answer_that_arrived_in_time_is_used_after_the_deadline() {
    use ads_ptyhost::wire::{self, Call, Empty, ErrorBody, ResultBody};
    use tokio::io::AsyncWriteExt;
    let response = |id, outcome| {
        let id = Some(id);
        wire::encode_json(&wire::Response { id, outcome }).unwrap()
    };
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.launcher = Arc::new(FakeLauncher);
    let started = Instant::now();
    api.service.settle_runs().await.unwrap();
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)));
    tokio::time::sleep(Duration::from_secs(55)).await;
    // The open of the user holds the loop from before the deadline of 60 s until after it.
    let open = json!({"session_id": "manual", "harness": "fake", "workdir_alias": "docs", "cols": 80, "rows": 24, "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB", "origin": "local"}});
    let deadline = Instant::now() + Duration::from_millis(api.service.config.host_timeout_ms);
    let (opened, ()) = tokio::join!(
        api.service.execute("session.open", &open, None, deadline),
        async {
            let held = host_request(&mut far).await;
            assert!(matches!(held.call, Call::Open(_)));
            let entry = json!({"session_id": "queue:task-0-1", "running": true, "exit_code": null, "oldest_seq": 1, "next_seq": 1});
            let list = serde_json::from_value(json!({"sessions": [entry]})).unwrap();
            let answer = response(asked.id, Ok(ResultBody::SessionList(list)));
            far.write_all(&answer).await.unwrap();
            assert!(started.elapsed() < Duration::from_secs(60));
            tokio::time::sleep(Duration::from_secs(6)).await;
            let refusal = ErrorBody {
                code: ErrorCode::InternalError,
                message: "refused".into(),
                data: None,
            };
            far.write_all(&response(held.id, Err(refusal)))
                .await
                .unwrap();
        }
    );
    assert_eq!(
        opened.map(|_| ()),
        Err(ApiError::Host(ErrorCode::InternalError))
    );
    assert!(started.elapsed() > Duration::from_secs(60));
    // The retry timer wins the turn of the loop over the answer.
    api.service.queue_retry_due = None;
    let (settled, ()) = tokio::join!(api.service.settle_runs(), async {
        while let Ok(request) = timeout(Duration::from_secs(5), host_request(&mut far)).await {
            let result = match request.call {
                Call::Resize(_) => ResultBody::Empty(Empty {}),
                Call::Subscribe(_) => ResultBody::ReplayBounds(
                    serde_json::from_value(json!({"oldest_seq": 1, "next_seq": 1})).unwrap(),
                ),
                call => panic!("the session is not taken over: {call:?}"),
            };
            let answer = response(request.id, Ok(result));
            far.write_all(&answer).await.unwrap();
        }
    });
    settled.unwrap();
    assert!(queue.finished().is_empty(), "the task is still running");
    assert!(!api.service.reconcile_pending);
    assert!(api.service.leftovers.is_empty());
    api.service.active("queue:task-0-1").unwrap();
}

/// Runs `work` to its end while no other task of the runtime runs.
fn alone<T>(work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    loop {
        if let Some(done) = work.as_mut().now_or_never() {
            return done;
        }
        std::thread::yield_now();
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_read_at_the_deadline_only_closes_the_session() {
    use ads_ptyhost::wire::{Call, Closed, ResultBody};
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.settle_runs().await.unwrap();
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)));
    tokio::time::sleep(Duration::from_secs(59)).await;
    // The clock reaches the deadline of 60 s before the task that asked reads the answer.
    host_answer(&mut far, asked.id, Ok(live_sessions(&["queue:task-0-1"]))).await;
    let advanced = tokio::time::advance(Duration::from_secs(1)).now_or_never();
    assert!(advanced.is_none(), "another task ran");
    api.service.queue_retry_due = None;
    alone(api.service.settle_runs()).unwrap();
    assert!(queue.finished().is_empty(), "only the request decides");
    let answer = api.service.listing.join_next().await.unwrap().unwrap();
    assert!(matches!(answer, Ok(HostAnswer::Silent(_))), "it was late");
    api.service.host_listed(answer).await.unwrap();
    assert_eq!(queue.finished(), [host_unconfirmed("task-0")]);
    // The late list is the first of the cleaning: no other one is asked.
    let close = host_request(&mut far).await;
    assert_eq!(closed_session(&close.call), "queue:task-0-1");
    let closed = ResultBody::Closed(Closed { exit_code: None });
    host_answer(&mut far, close.id, Ok(closed)).await;
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_open_leaves_its_task_to_the_restart_recovery() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (api, _far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.launcher = Arc::new(FakeLauncher);
    api.service.reconcile_pending = false;
    let result = api.service.dispatch_queue(&queue_01(), None).await;
    assert_eq!(result, Err(ApiError::HostTimeout), "the service stops here");
    assert!(queue.finished().is_empty(), "the session may be open");
    assert_eq!(queue.started_tasks().unwrap()[0].id.as_str(), "task-0");
    drop(api);
}

#[tokio::test]
async fn a_restart_takes_over_the_session_of_an_unanswered_open() {
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost};
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.launcher = Arc::new(FakeLauncher);
    api.service.reconcile_pending = false;
    let host =
        Arc::new(PtyHost::new(Arc::new(FakeBackend::new()), HostConfig::defaults()).unwrap());
    // The host opens the terminal and the channel drops before its answer.
    let queue_id = queue_01();
    let (result, ()) = tokio::join!(api.service.dispatch_queue(&queue_id, None), async {
        use ads_ptyhost::wire::{Call, Frame, Request, read_frame};
        let Frame::Json(payload) = read_frame(&mut far, 131072).await.unwrap().unwrap() else {
            panic!("expected a request")
        };
        let Call::Open(open) = Request::parse(&payload).unwrap().call else {
            panic!("expected an open")
        };
        let size = ads_ptyhost::TerminalSize {
            rows: open.rows.get(),
            cols: open.cols.get(),
        };
        let spec = ads_ptyhost::SpawnSpec {
            program: "fake".into(),
            args: vec![],
            cwd: None,
            env: Default::default(),
            size,
        };
        host.open(&open.session_id, &spec).unwrap();
        drop(far);
    });
    assert_eq!(result, Err(ApiError::Unavailable));
    drop(api);
    let (api, peer) = service_on(&host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    recover(&mut api).await;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(host.sessions().len(), 1, "no second tool beside the first");
    assert_eq!(queue.queued(), 1);
    assert!(queue.finished().is_empty());
    api.service.active("queue:task-0-1").unwrap();
    peer.abort();
}

fn session_ids(host: &ads_ptyhost::PtyHost) -> Vec<String> {
    let ids = host.sessions();
    ids.iter().map(|s| s.id.as_str().to_owned()).collect()
}

async fn until(mut done: impl FnMut() -> bool) {
    timeout(Duration::from_secs(300), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_host_back_after_the_deadline_closes_the_old_session_first() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (_backend, host) = leave_a_running_task(&queue).await;
    // The requests of the daemon stop on the way to the host while `silent` is true.
    let (near, middle) = tokio::io::duplex(4096);
    let (relay, far) = tokio::io::duplex(4096);
    let (silent, mut held) = tokio::sync::watch::channel(false);
    let peer = tokio::spawn(ads_ptyhost::server::connection(host.clone(), far));
    let (mut from_daemon, mut to_daemon) = tokio::io::split(middle);
    let (mut from_host, mut to_host) = tokio::io::split(relay);
    let answers =
        tokio::spawn(async move { tokio::io::copy(&mut from_host, &mut to_daemon).await });
    let requests = tokio::spawn(async move {
        let mut buffer = [0; 4096];
        while let Ok(read @ 1..) = from_daemon.read(&mut buffer).await {
            held.wait_for(|silent| !silent).await.unwrap();
            to_host.write_all(&buffer[..read]).await.unwrap();
        }
    });
    let api = service_over(near, &host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    api.service.waiting_queues.push(queue_01());
    silent.send(true).unwrap();
    let service = tokio::spawn(api.run());
    until(|| !queue.finished().is_empty()).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(queue.queued(), 1, "the old session may still be alive");
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    assert!(!service.is_finished());
    silent.send(false).unwrap();
    until(|| queue.queued() == 0 && session_ids(&host) == ["queue:task-1-1"]).await;
    for task in [answers.abort_handle(), requests.abort_handle()] {
        task.abort();
    }
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn a_restart_closes_the_session_an_ended_task_left_on_the_host() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (_backend, host) = leave_a_running_task(&queue).await;
    // The previous run recorded the end and stopped before the host confirmed the close.
    let task = CommonIdV1::new("task-0").unwrap();
    queue
        .finish_task(&queue_01(), &task, TaskOutcome::Failed)
        .unwrap();
    let (api, peer) = service_on(&host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    api.service.waiting_queues.push(queue_01());
    let service = tokio::spawn(api.run());
    until(|| queue.queued() == 0 && !session_ids(&host).is_empty()).await;
    until(|| session_ids(&host).contains(&"queue:task-1-1".to_owned())).await;
    assert_eq!(session_ids(&host), ["queue:task-1-1"]);
    service.abort();
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn a_refused_close_of_a_leftover_session_is_tried_again() {
    use ads_ptyhost::wire::{self, Call, Closed, ResultBody};
    use tokio::io::AsyncWriteExt;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue.clone());
    api.service.launcher = Arc::new(FakeLauncher);
    api.service.waiting_queues.push(queue_01());
    let service = tokio::spawn(api.run());
    let mut closes = 0;
    loop {
        let frame = timeout(Duration::from_secs(60), wire::read_frame(&mut far, 131072)).await;
        let wire::Frame::Json(payload) = frame.unwrap().unwrap().unwrap() else {
            panic!("expected a request")
        };
        let request = wire::Request::parse(&payload).unwrap();
        let outcome = match request.call {
            Call::List(_) => {
                let entry = json!({"session_id": "queue:task-0-1", "running": false, "exit_code": 0, "oldest_seq": 1, "next_seq": 1});
                let sessions = if closes < 2 { vec![entry] } else { vec![] };
                Ok(ResultBody::SessionList(
                    serde_json::from_value(json!({"sessions": sessions})).unwrap(),
                ))
            }
            Call::Close(_) => {
                closes += 1;
                if closes == 1 {
                    Err(wire::ErrorBody {
                        code: ErrorCode::InternalError,
                        message: "refused".into(),
                        data: None,
                    })
                } else {
                    Ok(ResultBody::Closed(Closed { exit_code: None }))
                }
            }
            Call::Open(_) => break,
            _ => panic!("unexpected request"),
        };
        let id = Some(request.id);
        let answer = wire::encode_json(&wire::Response { id, outcome }).unwrap();
        far.write_all(&answer).await.unwrap();
    }
    assert_eq!(closes, 2, "nothing opens before the host confirms");
    service.abort();
}

/// A restart that cleans the sessions `ids`, of ended tasks, on a hand-driven host that lists them
/// and refuses to close the last one: the cleaning waits for its next round.
async fn cleaning_between_rounds(ids: &[&str]) -> (LocalApi, tokio::io::DuplexStream) {
    use ads_ptyhost::wire::{Call, Closed, ResultBody};
    let queue = StubQueue::with_tasks(true, &vec![Some("tool-a"); ids.len()]);
    for _ in ids {
        let task = queue.dispatch_next(&queue_01()).unwrap().unwrap();
        queue
            .finish_task(&queue_01(), &task.id, TaskOutcome::Failed)
            .unwrap();
    }
    let (api, mut far) = hand_driven_service().await;
    let mut api = api.with_queue(queue);
    api.service.launcher = Arc::new(FakeLauncher);
    api.service.settle_runs().await.unwrap();
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)));
    host_answer(&mut far, asked.id, Ok(live_sessions(ids))).await;
    for id in ids {
        let close = host_request(&mut far).await;
        assert_eq!(closed_session(&close.call), *id);
        let outcome = if Some(id) == ids.last() {
            Err(ErrorCode::InternalError)
        } else {
            Ok(ResultBody::Closed(Closed { exit_code: None }))
        };
        host_answer(&mut far, close.id, outcome).await;
    }
    (api, far)
}

/// The session a request closes; any other request fails the test.
fn closed_session(call: &ads_ptyhost::wire::Call) -> &str {
    let ads_ptyhost::wire::Call::Close(close) = call else {
        panic!("expected a close: {call:?}")
    };
    close.session_id.as_str()
}

/// The `session.open` of a user for `id`.
fn open_by_hand(id: &str) -> Value {
    json!({"session_id": id, "harness": "fake", "workdir_alias": "docs", "cols": 80, "rows": 24, "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB", "origin": "local"}})
}

async fn execute_by_hand(api: &mut LocalApi, id: &str) -> Result<(), ApiError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let open = open_by_hand(id);
    let opened = api.service.execute("session.open", &open, None, deadline);
    opened.await.map(|_| ())
}

#[tokio::test(start_paused = true)]
async fn an_id_the_cleaning_closed_is_not_opened_by_hand_between_its_rounds() {
    use ads_ptyhost::wire::{Call, Closed, ResultBody};
    let ids = ["queue:task-0-1", "queue:task-1-1"];
    let (mut api, mut far) = cleaning_between_rounds(&ids).await;
    // The host no longer holds the first session, and its id still belongs to the queue.
    let opened = execute_by_hand(&mut api, ids[0]).await;
    assert_eq!(opened, Err(ApiError::Conflict));
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)), "the open went out");
    host_answer(&mut far, asked.id, Ok(live_sessions(&ids[1..]))).await;
    let close = host_request(&mut far).await;
    assert_eq!(closed_session(&close.call), ids[1]);
    let closed = ResultBody::Closed(Closed { exit_code: None });
    host_answer(&mut far, close.id, Ok(closed)).await;
    let asked = host_request(&mut far).await;
    host_answer(&mut far, asked.id, Ok(live_sessions(&[]))).await;
    let cleaned = api.service.leftovers.join_next().await;
    cleaned.unwrap().unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_cleaning_that_waits_for_a_place_closes_the_old_session_after_a_refused_open() {
    use ads_ptyhost::wire::{Call, Closed, ResultBody};
    let (mut api, mut far) = hand_driven_service().await;
    api.service.launcher = Arc::new(FakeLauncher);
    let ids = HashSet::from(["queue:task-0-1".to_owned()]);
    let host = api.service.host.commands();
    let retry = Duration::from_secs(1);
    let mut cleaning = Box::pin(close_leftovers(host.clone(), ids, retry, Listing::new()));
    assert!(cleaning.as_mut().now_or_never().is_none());
    let asked = host_request(&mut far).await;
    host_answer(&mut far, asked.id, Ok(live_sessions(&["queue:task-0-1"]))).await;
    // The answer has arrived once the runtime is idle.
    tokio::time::sleep(Duration::from_millis(1)).await;
    // Eight commands fill the queue, so the cleaning waits for a place.
    let mut queued: Vec<_> = (0..8).map(|_| Box::pin(host.list())).collect();
    for command in &mut queued {
        assert!(command.as_mut().now_or_never().is_none());
    }
    assert!(cleaning.as_mut().now_or_never().is_none());
    for _ in 0..8 {
        let asked = host_request(&mut far).await;
        assert!(matches!(asked.call, Call::List(_)));
        host_answer(&mut far, asked.id, Ok(live_sessions(&[]))).await;
    }
    // Idle again: no command is in flight, so the client has room for the close.
    tokio::time::sleep(Duration::from_millis(1)).await;
    let opened = execute_by_hand(&mut api, "queue:task-0-1").await;
    assert_eq!(opened, Err(ApiError::Conflict));
    let (cleaned, ()) = tokio::join!(cleaning, async {
        let close = host_request(&mut far).await;
        assert_eq!(closed_session(&close.call), "queue:task-0-1");
        let closed = ResultBody::Closed(Closed { exit_code: None });
        host_answer(&mut far, close.id, Ok(closed)).await;
        let asked = host_request(&mut far).await;
        assert!(matches!(asked.call, Call::List(_)));
        host_answer(&mut far, asked.id, Ok(live_sessions(&[]))).await;
    });
    cleaned.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_refused_open_by_hand_leaves_the_old_session_to_the_cleaning() {
    use ads_ptyhost::wire::Call;
    let (mut api, mut far) = cleaning_between_rounds(&["queue:task-0-1"]).await;
    let opened = execute_by_hand(&mut api, "queue:task-0-1").await;
    assert_eq!(opened, Err(ApiError::Conflict));
    let service = tokio::spawn(api.run());
    let asked = host_request(&mut far).await;
    assert!(matches!(asked.call, Call::List(_)), "the open went out");
    host_answer(&mut far, asked.id, Ok(live_sessions(&["queue:task-0-1"]))).await;
    let close = host_request(&mut far).await;
    assert_eq!(closed_session(&close.call), "queue:task-0-1");
    service.abort();
}

/// A host with one slot, taken by a session the daemon does not know.
fn full_host() -> (Arc<ads_ptyhost::PtyHost>, SessionId) {
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost};
    let config = HostConfig::from_toml_str("max_sessions = 1").unwrap();
    let host = Arc::new(PtyHost::new(Arc::new(FakeBackend::new()), config).unwrap());
    let other = SessionId::new("other").unwrap();
    host.open(&other, &fake_program()).unwrap();
    (host, other)
}

fn fake_program() -> ads_ptyhost::SpawnSpec {
    ads_ptyhost::SpawnSpec {
        program: "fake".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_full_host_keeps_the_task_until_a_slot_is_free() {
    let (host, other) = full_host();
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"); 3]);
    let (api, peer) = service_on(&host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    for _ in 0..3 {
        assert!(queue.finished().is_empty(), "no tool ran");
        assert_eq!(queue.queued(), 2, "the backlog stays in the queue");
        assert_eq!(session_ids(&host), ["other"]);
        assert!(api.service.queue_retry_due.take().is_some());
        api.service.settle_runs().await.unwrap();
    }
    host.close(&other).await.unwrap();
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    api.service.active("queue:task-0-1").unwrap();
    assert!(queue.finished().is_empty());
    assert_eq!(queue.queued(), 2);
    peer.abort();
}

#[tokio::test]
async fn a_task_a_full_host_refused_does_not_open_while_the_queue_is_stopped() {
    use std::sync::atomic::Ordering::SeqCst;
    let (host, other) = full_host();
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (api, peer) = service_on(&host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    queue.enabled.store(false, SeqCst);
    host.close(&other).await.unwrap();
    api.service.queue_retry_due = None;
    api.service.settle_runs().await.unwrap();
    assert!(host.sessions().is_empty(), "a stopped queue opens nothing");
    assert!(queue.finished().is_empty());
    // Enabled again, the queue goes on with the same task and the same attempt.
    queue.enabled.store(true, SeqCst);
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    assert_eq!(queue.queued(), 1);
    peer.abort();
}

/// Terminals that are created only once the test drops the sender of `gate`.
struct HeldBackend {
    inner: ads_ptyhost::FakeBackend,
    entered: Arc<Notify>,
    gate: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}
impl ads_ptyhost::PtyBackend for HeldBackend {
    fn spawn(
        &self,
        spec: &ads_ptyhost::SpawnSpec,
    ) -> Result<ads_ptyhost::PtyParts, ads_ptyhost::PtyError> {
        self.entered.notify_one();
        let _ = self.gate.lock().unwrap().recv();
        self.inner.spawn(spec)
    }
}
type Opening = tokio::task::JoinHandle<Result<(), ads_ptyhost::PtyError>>;

/// Leaves the first task of `queue` running and its session still being created on the host.
async fn leave_a_session_being_opened(
    queue: &StubQueue,
) -> (
    Arc<ads_ptyhost::PtyHost>,
    std::sync::mpsc::Sender<()>,
    Opening,
) {
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost};
    let entered = Arc::new(Notify::new());
    let (release, gate) = std::sync::mpsc::channel();
    let backend = HeldBackend {
        inner: FakeBackend::new(),
        entered: entered.clone(),
        gate: std::sync::Mutex::new(gate),
    };
    let host = Arc::new(PtyHost::new(Arc::new(backend), HostConfig::defaults()).unwrap());
    let task = queue.dispatch_next(&queue_01()).unwrap().unwrap();
    let id = &queue.session_ids().unwrap()[&task.id];
    let id = SessionId::new(id.as_str()).unwrap();
    let opener = host.clone();
    let opening = tokio::task::spawn_blocking(move || opener.open(&id, &fake_program()));
    entered.notified().await;
    (host, release, opening)
}

#[tokio::test(start_paused = true)]
async fn a_restart_waits_for_a_session_still_being_opened() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (host, release, opening) = leave_a_session_being_opened(&queue).await;
    let (api, peer) = service_on(&host, "max_sessions = 2").await;
    let mut api = api.with_queue(queue.clone());
    for _ in 0..2 {
        recover(&mut api).await;
        assert!(queue.finished().is_empty(), "its session is on the way");
        api.service.dispatch_queue(&queue_01(), None).await.unwrap();
        assert_eq!(queue.queued(), 1, "no second tool beside the first");
        // The host answers each time, so its silence never adds up to the limit.
        tokio::time::advance(Duration::from_secs(61)).await;
        api.service.queue_retry_due = None;
    }
    drop(release);
    opening.await.unwrap().unwrap();
    recover(&mut api).await;
    assert!(!api.service.reconcile_pending);
    api.service.active("queue:task-0-1").unwrap();
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    assert_eq!(queue.queued(), 1);
    assert!(queue.finished().is_empty());
    peer.abort();
}

#[tokio::test]
async fn a_leftover_session_still_being_opened_is_closed_first() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
    let (host, release, opening) = leave_a_session_being_opened(&queue).await;
    let task = CommonIdV1::new("task-0").unwrap();
    queue
        .finish_task(&queue_01(), &task, TaskOutcome::Failed)
        .unwrap();
    let (api, peer) = service_on(&host, "max_sessions = 2\nqueue_retry_ms = 10").await;
    let mut api = api.with_queue(queue.clone());
    api.service.waiting_queues.push(queue_01());
    let service = tokio::spawn(api.run());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(queue.queued(), 1, "the old session is on the way");
    assert!(!service.is_finished());
    drop(release);
    opening.await.unwrap().unwrap();
    until(|| queue.queued() == 0 && session_ids(&host) == ["queue:task-1-1"]).await;
    service.abort();
    peer.abort();
}

mod queue_text;

/// Lists an entry that the server-message contract refuses.
struct RefusedApprovals;
impl ApprovalControl for RefusedApprovals {
    fn pending(&self, _: &LocalSession) -> Result<crate::approvals::Pending, ApiError> {
        Ok(crate::approvals::Pending {
            approvals: vec![json!({"private": "payload-sentinel"})],
            more: false,
            unreadable: 0,
        })
    }
    fn answer(
        &self,
        _: &LocalSession,
        _: &ads_contracts::CommandApprovalAnswerV1Params,
        _: &str,
    ) -> Result<bool, ApiError> {
        Err(ApiError::ApprovalNotConfigured)
    }
    fn close(
        &self,
        _: &LocalSession,
        _: &ads_contracts::CommandApprovalCloseV1Params,
        _: &str,
    ) -> Result<bool, ApiError> {
        Err(ApiError::ApprovalNotConfigured)
    }
}

// The single-thread runtime keeps the connection tasks on this thread, where `seen` reads.
#[tokio::test]
async fn a_connection_ending_with_an_error_is_logged_without_its_payload() {
    let (api, _backend, _host, peer) = fake_service().await;
    let api = api.with_approvals(Arc::new(RefusedApprovals));
    let port = api.port().unwrap();
    let token = api
        .launch_url()
        .unwrap()
        .split_once("&token=")
        .unwrap()
        .1
        .to_owned();
    let running = tokio::spawn(api.run());
    let list = json!({"jsonrpc": "2.0", "id": "01ARZ3NDEKTSV4RRFFQ69G5FAC", "method": "approval.list", "params": {"_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAC"}}});
    for _ in 0..2 {
        let mut ws = authenticate(port, &token).await;
        ws.send(Message::Text(list.to_string().into()))
            .await
            .unwrap();
        let end = timeout(Duration::from_secs(5), ws.next()).await.unwrap();
        assert!(!matches!(end, Some(Ok(Message::Text(_)))), "{end:?}");
    }
    let expected = |count| {
        format!(
            "local connection failed: Invalid; contract urn:ads:contract:local-api.server-message:14; method approval.list; count {count}"
        )
    };
    timeout(Duration::from_secs(5), async {
        while crate::diagnostic::seen().len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("no record of the failed connections");
    assert_eq!(crate::diagnostic::seen(), [expected(1), expected(2)]);
    running.abort();
    peer.abort();
}

/// The first golden request of `method`, as a paired device would send it.
fn remote_request(method: &str) -> Value {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../contracts/golden/command.{method}.v1/valid"));
    let first = std::fs::read_dir(&folder)
        .unwrap_or_else(|error| panic!("{method}: {error}"))
        .map(|entry| entry.unwrap().path())
        .min()
        .unwrap();
    let mut request: Value = serde_json::from_slice(&std::fs::read(first).unwrap()).unwrap();
    request["params"]["_meta"]["origin"] = json!("remote");
    request["params"]["_meta"]["remote"] = json!({"device_id": "other", "signature": STANDARD.encode([0; 64]), "nonce": STANDARD.encode([0; 16]), "counter": 1, "expires_at": "2030-01-01T00:00:00Z"});
    validate_command(request.clone()).unwrap_or_else(|error| panic!("{method}: {error}"));
    request
}

#[tokio::test]
async fn every_method_with_a_remote_origin_is_refused_before_dispatch() {
    let (api, backend, _host, peer) = fake_service().await;
    let port = api.port().unwrap();
    let hooks = api.test_hooks();
    let token = api
        .launch_url()
        .unwrap()
        .split_once("&token=")
        .unwrap()
        .1
        .to_owned();
    let running = tokio::spawn(api.run());
    let mut ws = authenticate(port, &token).await;
    // `auth.hello` has no reply after the handshake: it ends the connection, so it goes last.
    let (hello, methods) = METHODS.split_first().unwrap();
    assert_eq!(*hello, "auth.hello");
    for method in methods {
        let request = remote_request(method);
        ws.send(Message::Text(request.to_string().into()))
            .await
            .unwrap();
        let reply = timeout(Duration::from_secs(5), ws.next()).await.unwrap();
        let reply: Value =
            serde_json::from_str(reply.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            reply,
            response(&request["id"], Err(ApiError::Remote)),
            "{method}"
        );
        assert_eq!(hooks.queued_commands(), 0, "{method} reached the service");
    }
    ws.send(Message::Text(remote_request(hello).to_string().into()))
        .await
        .unwrap();
    let end = timeout(Duration::from_secs(5), ws.next()).await.unwrap();
    assert!(!matches!(end, Some(Ok(Message::Text(_)))), "{end:?}");
    assert!(backend.terminals().is_empty());
    running.abort();
    peer.abort();
}
