//! The text of a queue task on its way to the terminal.

use super::*;
use crate::api::queue_text::typed;
use ads_ptyhost::{FakeBackend, HostConfig, PtyBackend, PtyError, PtyHost, PtyParts, SpawnSpec};
use std::sync::atomic::Ordering::SeqCst;

/// Far past every wait of the default settings.
const LATER: Duration = Duration::from_secs(600);

/// Serves `api` with `queue` waiting to start its next task.
fn serve(api: LocalApi, queue: &Arc<StubQueue>) -> tokio::task::JoinHandle<Result<(), ApiError>> {
    let mut api = api.with_queue(queue.clone());
    api.service.waiting_queues.push(queue_01());
    tokio::spawn(api.run())
}

fn input(backend: &FakeBackend, terminal: usize) -> String {
    let terminals = backend.terminals();
    let input = terminals.get(terminal).map(|terminal| terminal.input());
    String::from_utf8(input.unwrap_or_default()).unwrap()
}

/// Types the text of the only task that waits for it, without its wait.
pub(super) async fn type_text(api: &mut LocalApi) {
    assert_eq!(api.service.queue_texts.len(), 1);
    api.service.send_queue_text().await.unwrap();
    assert!(api.service.queue_texts.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_task_text_is_typed_once_and_only_into_its_session() {
    let (mut api, backend, _host, peer) = fake_service_with("max_sessions = 2").await;
    open_fake(&mut api).await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let service = serve(api, &queue);
    until(|| !input(&backend, 1).is_empty()).await;
    tokio::time::sleep(LATER).await;
    assert_eq!(input(&backend, 1), "Check the docs", "Enter is the owner's");
    assert_eq!(input(&backend, 0), "", "another session gets nothing");
    assert!(queue.finished().is_empty(), "the task goes on");
    service.abort();
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn enter_follows_the_text_once_when_configured() {
    let config = "max_sessions = 1\nqueue_text_submit = true";
    let (api, backend, _host, peer) = fake_service_with(config).await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let service = serve(api, &queue);
    until(|| input(&backend, 0).ends_with('\r')).await;
    tokio::time::sleep(LATER).await;
    assert_eq!(input(&backend, 0), "Check the docs\r");
    assert!(queue.finished().is_empty());
    service.abort();
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn the_text_waits_for_a_quiet_session_up_to_the_limit() {
    let config = "max_sessions = 1\nqueue_text_quiet_ms = 1000\nqueue_text_max_wait_ms = 2500";
    let (api, backend, _host, peer) = fake_service_with(config).await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    let start = Instant::now();
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
    let wait = |api: &LocalApi| api.service.queue_text_due().unwrap() - start;
    assert_eq!(wait(&api), Duration::from_millis(2500), "a silent tool");
    // Each output starts the quiet time again, never past the limit.
    for (at, due) in [(500, 1500), (1200, 2200), (2000, 2500)] {
        tokio::time::sleep_until(start + Duration::from_millis(at)).await;
        backend.terminals()[0].emit(b"loading");
        while wait(&api) != Duration::from_millis(due) {
            let event = api.service.host.next().await.unwrap();
            api.service.event(event).await.unwrap();
        }
    }
    assert_eq!(input(&backend, 0), "");
    peer.abort();
}

#[test]
fn line_breaks_never_submit_a_part_of_the_text() {
    assert_eq!(
        typed("Fix the parser\r\nand the docs\u{2028}then\u{85}stop\n"),
        "Fix the parser and the docs then stop"
    );
}

#[test]
fn control_characters_and_escape_sequences_never_reach_the_terminal() {
    let hostile = "a\x1b[201~\rb\x1b]0;title\x07c\u{9b}31md\x7f\x00\x03";
    let safe = typed(hostile);
    assert_eq!(safe, "a [201~ b ]0;title c 31md");
    assert!(!safe.contains(char::is_control));
    assert_eq!(typed("Conferir documentação"), "Conferir documentação");
}

/// Terminals whose input breaks at the write number `broken`, counted over all of them.
struct BrokenInput {
    inner: Arc<FakeBackend>,
    writes: Arc<AtomicUsize>,
    broken: usize,
}
struct BrokenWriter {
    inner: Box<dyn std::io::Write + Send>,
    writes: Arc<AtomicUsize>,
    broken: usize,
}
impl std::io::Write for BrokenWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.writes.fetch_add(1, SeqCst) == self.broken {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.inner.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
impl PtyBackend for BrokenInput {
    fn spawn(&self, spec: &SpawnSpec) -> Result<PtyParts, PtyError> {
        let mut parts = self.inner.spawn(spec)?;
        parts.writer = Box::new(BrokenWriter {
            inner: parts.writer,
            writes: self.writes.clone(),
            broken: self.broken,
        });
        Ok(parts)
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_write_fails_the_task_with_its_reason_and_is_not_repeated() {
    // The text itself, then the Enter after it.
    for (submit, broken, reached) in [(false, 0, ""), (true, 1, "Check the docs")] {
        let (inner, writes) = (Arc::new(FakeBackend::new()), Arc::new(AtomicUsize::new(0)));
        let backend = BrokenInput {
            inner: inner.clone(),
            writes: writes.clone(),
            broken,
        };
        let host = Arc::new(PtyHost::new(Arc::new(backend), HostConfig::defaults()).unwrap());
        let config = format!("max_sessions = 1\nqueue_text_submit = {submit}");
        let (api, peer) = service_on(&host, &config).await;
        let queue = StubQueue::with_tasks(true, &[Some("tool-a"), Some("tool-a")]);
        let service = serve(api, &queue);
        until(|| input(&inner, 1).starts_with("Check the docs")).await;
        tokio::time::sleep(LATER).await;
        assert_eq!(
            queue.finished(),
            [("task-0".to_owned(), End::Outcome(TaskOutcome::TextNotSent))]
        );
        assert_eq!(input(&inner, 0), reached);
        assert!(inner.terminals()[0].was_killed(), "its session is closed");
        assert_eq!(session_ids(&host), ["queue:task-1-1"], "the queue goes on");
        assert_eq!(writes.load(SeqCst), if submit { 4 } else { 2 });
        service.abort();
        peer.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn a_restart_never_types_the_text_again() {
    let (api, backend, host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let service = serve(api, &queue);
    until(|| !input(&backend, 0).is_empty()).await;
    service.abort();
    peer.abort();
    let (api, peer) = service_on(&host, "max_sessions = 1").await;
    let service = serve(api, &queue);
    tokio::time::sleep(LATER).await;
    assert!(!service.is_finished());
    assert_eq!(input(&backend, 0), "Check the docs");
    assert_eq!(
        session_ids(&host),
        ["queue:task-0-1"],
        "the session goes on"
    );
    assert!(queue.finished().is_empty());
    service.abort();
    peer.abort();
}

#[tokio::test(start_paused = true)]
async fn a_restart_before_the_text_was_typed_leaves_the_session_to_the_owner() {
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let (backend, host) = leave_a_running_task(&queue).await;
    let (api, peer) = service_on(&host, "max_sessions = 1").await;
    let service = serve(api, &queue);
    tokio::time::sleep(LATER).await;
    assert_eq!(input(&backend, 0), "");
    assert_eq!(session_ids(&host), ["queue:task-0-1"]);
    assert!(queue.finished().is_empty());
    service.abort();
    peer.abort();
}

#[tokio::test]
async fn a_session_that_ends_before_its_text_fails_the_task() {
    let (api, backend, _host, peer) = fake_service().await;
    let queue = StubQueue::with_tasks(true, &[Some("tool-a")]);
    let mut api = api.with_queue(queue.clone());
    api.service.reconcile_pending = false;
    api.service.dispatch_queue(&queue_01(), None).await.unwrap();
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
        [("task-0".to_owned(), End::Outcome(TaskOutcome::TextNotSent))]
    );
    peer.abort();
}

#[test]
fn the_text_settings_are_checked() {
    let parse = ApiConfig::from_toml_str;
    let default = parse("").unwrap();
    assert!(!default.queue_text_submit);
    for key in [
        "queue_text_quiet_ms",
        "queue_text_max_wait_ms",
        "queue_text_submit_delay_ms",
    ] {
        assert!(parse(&format!("{key} = 0")).is_err());
        assert!(parse(&format!("{key} = 300001")).is_err());
    }
    assert!(parse("queue_text_quiet_ms = 10\nqueue_text_max_wait_ms = 10").is_ok());
    assert!(parse("queue_text_quiet_ms = 11\nqueue_text_max_wait_ms = 10").is_err());
    assert!(parse("queue_text_submit = 1").is_err());
}
