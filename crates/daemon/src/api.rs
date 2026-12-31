//! Composição dos comandos da API local autenticada com o host de terminais.

use crate::approvals::{ApprovalControl, DisabledApprovals};
use crate::audit::HeldLock;
use crate::auth::{LocalSession, Token, permits_upgrade};
use crate::events::{Closing, EventLog, Poll, Stream, new_id};
use crate::organize::{OrganizeService, Refusal};
use crate::pty_client::{ClientError, ErrorCode, Event, PtyClient, PtyCommands, SessionList};
use crate::queue::{DisabledQueue, QUEUE_SESSION_PREFIX, QueueControl, TaskOutcome};
use ads_contracts::{
    CommandApprovalAnswerV1Params, CommandApprovalCloseV1Params, CommandQueueAddV1Params,
    CommandQueueGetResponseV3ResultHalted, CommandQueueGetResponseV3ResultHaltedCode,
    CommandQueueGetResponseV3ResultHaltedStage, CommandSessionOpenV1Params,
    CommandSessionOpenV1ParamsCols, CommandSessionOpenV1ParamsRows, CommonIdV1,
    CommonQueueTaskStateV1,
    ContractLocalApiErrorCodeV6ApprovalAlreadyAnswered as ApprovalAlreadyAnswered,
    ContractLocalApiErrorCodeV6ApprovalNotApprovable as ApprovalNotApprovable,
    ContractLocalApiErrorCodeV6ApprovalNotConfigured as ApprovalNotConfigured,
    ContractLocalApiErrorCodeV6ApprovalNotFound as ApprovalNotFound,
    ContractLocalApiErrorCodeV6ApprovalOutOfOrder as ApprovalOutOfOrder,
    ContractLocalApiErrorCodeV6ApprovalPolicyChanged as ApprovalPolicyChanged,
    ContractLocalApiErrorCodeV6ApprovalReadable as ApprovalReadable,
    ContractLocalApiErrorCodeV6ApprovalStale as ApprovalStale,
    ContractLocalApiErrorCodeV6CapacityExceeded as CapacityExceeded,
    ContractLocalApiErrorCodeV6Conflict as Conflict,
    ContractLocalApiErrorCodeV6HarnessNotConfigured as HarnessNotConfigured,
    ContractLocalApiErrorCodeV6InternalError as InternalError,
    ContractLocalApiErrorCodeV6InvalidParams as InvalidParams,
    ContractLocalApiErrorCodeV6MethodNotFound as MethodNotFound,
    ContractLocalApiErrorCodeV6QueueAlreadyCreated as QueueAlreadyCreated,
    ContractLocalApiErrorCodeV6QueueAlreadyEnabled as QueueAlreadyEnabled,
    ContractLocalApiErrorCodeV6QueueNotConfigured as QueueNotConfigured,
    ContractLocalApiErrorCodeV6QueueNotCreated as QueueNotCreated,
    ContractLocalApiErrorCodeV6QueueNotFound as QueueNotFound,
    ContractLocalApiErrorCodeV6RemoteOriginRefused as RemoteOriginRefused,
    ContractLocalApiErrorCodeV6SessionClosePending as SessionClosePending,
    ContractLocalApiErrorCodeV6SessionSetupFailed as SessionSetupFailed,
    ContractLocalApiErrorCodeV6SubscriptionReplayUnavailable as SubscriptionReplayUnavailable,
    RecordQueueTaskV3,
};
use ads_core::queue::{HostProcess, RunningAfterRestart};
use ads_ptyhost::wire::{
    Notification, OpenParams, ResizeParams, SessionId, SessionParams, WriteParams,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use failures::{ConnectionError, Failures};
use futures_util::{SinkExt, StreamExt};
pub use inbox::{DisabledInbox, InboxFile, InboxSource};
use queue_failure::{Limits, QueueFailures, Work};
use queue_text::PendingText;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc, oneshot};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};
pub use usage::{
    DisabledUsage, UsageBudget, UsageProfile, UsageQuota, UsageSnapshot, UsageSource, UsageTool,
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiError {
    Invalid,
    Method,
    Remote,
    HarnessNotConfigured,
    Capacity,
    Conflict,
    Replay,
    Unavailable,
    ClosePending,
    /// A preparação de um `session.open` já aberto no host falhou; o fechamento fica agendado.
    SetupFailed,
    /// Prazo do host esgotado num comando; o efeito é incerto e o serviço encerra.
    HostTimeout,
    Host(ErrorCode),
    /// The queue controls did not start: no queue is bound to the audit log.
    QueueNotConfigured,
    /// A queue id other than the configured one.
    QueueNotFound,
    /// The configured queue has not been created yet.
    QueueNotCreated,
    QueueAlreadyEnabled,
    QueueAlreadyCreated,
    /// The audit log refused a queue or gate record; unlike `Unavailable`, the service keeps running.
    Storage,
    StorageBusy,
    /// The usage source produced a snapshot outside the `usage.get` response contract; nothing is sent.
    UsageInvalid,
    /// No gate bound to the audit log.
    ApprovalNotConfigured,
    /// No action of a gate served here with that id, or no approval asked for it.
    ApprovalNotFound,
    /// The action no longer waits for an answer.
    ApprovalAlreadyAnswered,
    /// Another approval or plan hash than the action's, or a validity that is over.
    ApprovalStale,
    /// The policy or the clock tolerance changed since the plan; an approval became a denial.
    ApprovalPolicyChanged,
    /// The core clock is before the last step of the action; nothing was decided.
    ApprovalOutOfOrder,
    /// The record does not fix the concrete effect of the plan: the API does not approve it.
    ApprovalNotApprovable,
    /// `approval.close` named an action whose history reads: it is answered by
    /// `approval.answer` only.
    ApprovalReadable,
}
impl ApiError {
    pub(crate) fn from_storage(error: ads_storage::StorageError) -> Self {
        match error {
            ads_storage::StorageError::Busy => Self::StorageBusy,
            _ => Self::Storage,
        }
    }

    pub fn code(self) -> i64 {
        match self {
            Self::Invalid => InvalidParams::VALUE,
            Self::Method => MethodNotFound::VALUE,
            Self::Remote => RemoteOriginRefused::VALUE,
            Self::HarnessNotConfigured => HarnessNotConfigured::VALUE,
            Self::Capacity => CapacityExceeded::VALUE,
            Self::Conflict => Conflict::VALUE,
            Self::QueueAlreadyCreated => QueueAlreadyCreated::VALUE,
            Self::Replay => SubscriptionReplayUnavailable::VALUE,
            Self::ClosePending => SessionClosePending::VALUE,
            Self::SetupFailed => SessionSetupFailed::VALUE,
            Self::Unavailable
            | Self::HostTimeout
            | Self::Storage
            | Self::StorageBusy
            | Self::UsageInvalid => InternalError::VALUE,
            Self::QueueNotConfigured => QueueNotConfigured::VALUE,
            Self::QueueNotFound => QueueNotFound::VALUE,
            Self::QueueNotCreated => QueueNotCreated::VALUE,
            Self::QueueAlreadyEnabled => QueueAlreadyEnabled::VALUE,
            Self::ApprovalNotConfigured => ApprovalNotConfigured::VALUE,
            Self::ApprovalNotFound => ApprovalNotFound::VALUE,
            Self::ApprovalAlreadyAnswered => ApprovalAlreadyAnswered::VALUE,
            Self::ApprovalStale => ApprovalStale::VALUE,
            Self::ApprovalPolicyChanged => ApprovalPolicyChanged::VALUE,
            Self::ApprovalOutOfOrder => ApprovalOutOfOrder::VALUE,
            Self::ApprovalNotApprovable => ApprovalNotApprovable::VALUE,
            Self::ApprovalReadable => ApprovalReadable::VALUE,
            Self::Host(code) => code.number(),
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid => "invalid command",
            Self::Method => "unknown method",
            Self::Remote => "remote origin refused",
            Self::HarnessNotConfigured => "harness not configured",
            Self::Capacity => "capacity exceeded",
            Self::Conflict => "idempotency key conflict",
            Self::QueueAlreadyCreated => "queue already created",
            Self::Replay => "replay unavailable",
            Self::Unavailable => "service unavailable",
            Self::ClosePending => "session close pending",
            Self::SetupFailed => "session setup failed",
            Self::HostTimeout => "service unavailable",
            Self::Host(_) => "host refused command",
            Self::QueueNotConfigured => "queue not configured",
            Self::QueueNotFound => "queue not found",
            Self::QueueNotCreated => "queue not created",
            Self::QueueAlreadyEnabled => "queue already enabled",
            Self::Storage => "service unavailable",
            Self::StorageBusy => "audit log busy",
            Self::UsageInvalid => "usage data invalid",
            Self::ApprovalNotConfigured => "approvals not configured",
            Self::ApprovalNotFound => "approval not found",
            Self::ApprovalAlreadyAnswered => "approval already answered",
            Self::ApprovalStale => "approval stale",
            Self::ApprovalPolicyChanged => "policy changed since the plan",
            Self::ApprovalOutOfOrder => "clock before the last step",
            Self::ApprovalNotApprovable => "approval not allowed for this plan",
            Self::ApprovalReadable => "approval history readable; answer it instead",
        }
    }
}
impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}
impl std::error::Error for ApiError {}

const SERVER_MESSAGE_CONTRACT: &str = "urn:ads:contract:local-api.server-message:14";
const ULID_CONTRACT: &str = "urn:ads:common:ulid:1";

pub(crate) fn checked(schema: &str, value: Value) -> Result<Value, ApiError> {
    ads_contracts::reencode(schema, value)
        .ok_or(ApiError::Invalid)?
        .map_err(|_| ApiError::Invalid)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiConfig {
    pub ui_base_url: String,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    #[serde(skip)]
    desktop: bool,
    pub auth_timeout_ms: u64,
    pub max_sessions: usize,
    pub max_write_bytes: usize,
    pub events_per_stream: usize,
    pub idempotency_keys: usize,
    pub command_queue: usize,
    pub max_connections: usize,
    pub max_pending_auth: usize,
    pub accept_retry_ms: u64,
    pub max_message_bytes: usize,
    pub send_timeout_ms: u64,
    pub host_timeout_ms: u64,
    pub retired_sessions: usize,
    pub subscription_ids_per_stream: usize,
    pub close_retries: usize,
    pub close_retry_ms: u64,
    /// The ceiling, in bytes, of one `approval.list` response.
    pub approval_list_max_bytes: usize,
    /// Terminal size of the session a queue task runs in.
    pub queue_session_cols: u16,
    pub queue_session_rows: u16,
    /// Wait, in milliseconds, before a queue dispatch or outcome write that failed on storage
    /// is tried again.
    pub queue_retry_ms: u64,
    /// Attempts at a queue dispatch or restart recovery that fails outside storage; after the last
    /// one it stays halted. The wait starts at `queue_retry_ms` and doubles up to this ceiling.
    pub queue_failure_attempts: u32,
    pub queue_failure_retry_max_ms: u64,
    /// The task text is typed once the session's output has been quiet for this long, in
    /// milliseconds, and at the latest `queue_text_max_wait_ms` after its opening began.
    pub queue_text_quiet_ms: u64,
    pub queue_text_max_wait_ms: u64,
    /// Whether the daemon presses Enter after typing the task text, and the wait before it does.
    pub queue_text_submit: bool,
    pub queue_text_submit_delay_ms: u64,
    /// The counts file the owner inbox publishes: absolute, `~/` for the user's folder or empty
    /// for none.
    pub inbox_counts_file: String,
    /// Older counts are served as unavailable.
    pub inbox_counts_max_age_minutes: u32,
}

/// The highest `approval_list_max_bytes`: half of the 16 MiB frame the desktop client takes,
/// so that a page, and the oldest action listed even when it passes the ceiling, still reach it.
const MAX_APPROVAL_LIST_BYTES: usize = 8_388_608;
impl ApiConfig {
    pub fn for_desktop(mut self) -> Self {
        self.desktop = true;
        self
    }

    pub fn from_toml_str(overrides: &str) -> Result<Self, ApiError> {
        let mut base: toml::Value = toml::from_str(include_str!("../../../defaults/daemon.toml"))
            .map_err(|_| ApiError::Invalid)?;
        let over: toml::Value = toml::from_str(overrides).map_err(|_| ApiError::Invalid)?;
        base.as_table_mut()
            .ok_or(ApiError::Invalid)?
            .extend(over.as_table().ok_or(ApiError::Invalid)?.clone());
        let mut config: Self = base.try_into().map_err(|_| ApiError::Invalid)?;
        if config.allowed_origins.is_empty() {
            config
                .allowed_origins
                .push(config.ui_base_url.trim_end_matches('/').to_owned());
        }
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> Result<(), ApiError> {
        let positive = [
            self.max_sessions,
            self.max_write_bytes,
            self.events_per_stream,
            self.idempotency_keys,
            self.command_queue,
            self.max_connections,
            self.max_pending_auth,
            self.max_message_bytes,
            self.retired_sessions,
            self.subscription_ids_per_stream,
            self.close_retries,
        ];
        if positive.iter().any(|n| *n == 0 || *n > 1_048_576)
            || self.max_write_bytes > 65536
            || self.max_message_bytes < 1024
            || !(1_048_576..=MAX_APPROVAL_LIST_BYTES).contains(&self.approval_list_max_bytes)
            || [
                self.accept_retry_ms,
                self.auth_timeout_ms,
                self.send_timeout_ms,
                self.host_timeout_ms,
                self.close_retry_ms,
                self.queue_retry_ms,
                self.queue_failure_retry_max_ms,
                self.queue_text_quiet_ms,
                self.queue_text_max_wait_ms,
                self.queue_text_submit_delay_ms,
            ]
            .iter()
            .any(|n| *n == 0 || *n > 300_000)
            || self.queue_text_quiet_ms > self.queue_text_max_wait_ms
            || !(1..=100).contains(&self.queue_failure_attempts)
            || !valid_ui_base(&self.ui_base_url)
            || !inbox::valid_path(&self.inbox_counts_file)
            || !(1..=525_600).contains(&self.inbox_counts_max_age_minutes)
            || CommandSessionOpenV1ParamsCols::new(self.queue_session_cols).is_err()
            || CommandSessionOpenV1ParamsRows::new(self.queue_session_rows).is_err()
            || self.allowed_origins.is_empty()
            || self.allowed_origins.iter().any(|s| {
                let Ok(uri) = s.parse::<tokio_tungstenite::tungstenite::http::Uri>() else {
                    return true;
                };
                !(s.starts_with("http://") || s.starts_with("https://"))
                    || !matches!(uri.scheme_str(), Some("http" | "https"))
                    || uri
                        .authority()
                        .is_none_or(|a| a.as_str().contains(['*', '@']))
                    || uri.path_and_query().is_some_and(|p| p.as_str() != "/")
                    || s.ends_with('/')
            })
        {
            return Err(ApiError::Invalid);
        }
        Ok(())
    }
}

fn valid_ui_base(base: &str) -> bool {
    let Ok(uri) = base.parse::<tokio_tungstenite::tungstenite::http::Uri>() else {
        return false;
    };
    // O navegador manda a origem em minúsculas; esquema em outra caixa nunca casaria com ela.
    base.starts_with("http://")
        && uri.scheme_str() == Some("http")
        && matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"))
        && uri
            .authority()
            .is_some_and(|a| !a.as_str().contains(['*', '@']))
        && uri.path_and_query().is_none_or(|p| p.as_str() == "/")
        && !base.contains('#')
}
fn host_error(error: ClientError) -> ApiError {
    match error {
        ClientError::Host { code, .. } => ApiError::Host(code),
        ClientError::Capacity => ApiError::Capacity,
        ClientError::SequenceOverflow | ClientError::InvalidConfig => ApiError::Invalid,
        _ => ApiError::Unavailable,
    }
}

type ListRequest = Pin<Box<dyn Future<Output = Result<SessionList, ClientError>> + Send>>;
/// What the recovery learns from the host.
enum HostAnswer {
    Listed(SessionList),
    /// The time limit passed first; the request stays open for a late answer.
    Silent(ListRequest),
}
/// At most one `session.list` in flight, waited for in the background.
type Listing = tokio::task::JoinSet<Result<HostAnswer, ClientError>>;

/// Asks for the sessions of the host. Only this wait decides that the host is silent: an answer
/// it reads at `deadline` or after is late. A lost host is an error at any time.
async fn ask_host(host: PtyCommands, deadline: Instant) -> Result<HostAnswer, ClientError> {
    let mut request: ListRequest = Box::pin(async move { host.list().await });
    let Ok(answer) = timeout_at(deadline, &mut request).await else {
        return Ok(HostAnswer::Silent(request));
    };
    let lost = |error: &ClientError| host_error(error.clone()) == ApiError::Unavailable;
    if Instant::now() < deadline || answer.as_ref().is_err_and(lost) {
        return answer.map(HostAnswer::Listed);
    }
    Ok(HostAnswer::Silent(Box::pin(std::future::ready(answer))))
}

/// Closes the sessions in `ids` that the host still lists, until it lists none. Each request
/// waits for its answer without a deadline, so a silent host never piles them up; one still in
/// flight in `listing` is the first. Only a lost host is an error.
async fn close_leftovers(
    host: PtyCommands,
    ids: HashSet<String>,
    retry: Duration,
    mut listing: Listing,
) -> Result<(), ApiError> {
    let mut reported = false;
    loop {
        let listed = match listing.join_next().await {
            Some(answer) => match answer.map_err(|_| ApiError::Unavailable)? {
                Ok(HostAnswer::Listed(list)) => Ok(list),
                Ok(HostAnswer::Silent(request)) => request.await,
                Err(error) => Err(error),
            },
            None => host.list().await,
        };
        let refused = match listed.map_err(host_error) {
            Ok(list) => {
                let mut alive = list.sessions;
                alive.retain(|entry| ids.contains(entry.session_id.as_str()));
                if alive.is_empty() {
                    return Ok(());
                }
                let mut refused = false;
                for entry in alive {
                    let close = host.close(SessionParams {
                        session_id: entry.session_id,
                    });
                    match close.await.map_err(host_error) {
                        Ok(_) => (),
                        Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
                        // Unknown though listed: its terminal is still being created.
                        Err(_) => refused = true,
                    }
                }
                refused
            }
            Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
            Err(_) => true,
        };
        if refused {
            if !std::mem::replace(&mut reported, true) {
                eprintln!("ads-daemon: leftover queue session not closed; retrying");
            }
            tokio::time::sleep(retry).await;
        }
    }
}

/// What `harness.list` answers: names only, never programs, arguments, environment or paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HarnessCatalog {
    pub harnesses: Vec<String>,
    pub workdir_aliases: Vec<String>,
    pub missing_workdir_aliases: Vec<String>,
}

pub trait Launcher: Send + Sync + 'static {
    fn prepare(&self, request: &CommandSessionOpenV1Params) -> Result<OpenParams, ApiError>;
    /// Read once when the API binds; restart the daemon to change the configuration.
    fn catalog(&self) -> HarnessCatalog {
        HarnessCatalog::default()
    }
}
pub struct DisabledLauncher;
impl Launcher for DisabledLauncher {
    fn prepare(&self, _: &CommandSessionOpenV1Params) -> Result<OpenParams, ApiError> {
        Err(ApiError::HarnessNotConfigured)
    }
}

struct Request {
    command: Value,
    /// Proof that the connection passed `auth.hello`; the queue controls require it.
    session: Arc<LocalSession>,
    reply: oneshot::Sender<Result<Reply, ApiError>>,
}
struct PendingMutation {
    job: tokio::task::JoinHandle<Result<bool, ApiError>>,
    entry: Option<Entry>,
    reply: oneshot::Sender<Result<Reply, ApiError>>,
    /// Queue and command id of a local `queue.start` or `queue.add`: once accepted, the queue may
    /// start its next task.
    dispatch: Option<(CommonIdV1, String)>,
    /// A `queue.start`: once accepted, halted work is tried again.
    restarts: bool,
}

impl PendingMutation {
    // Preserve mutation order and hold requests that depend on the pending result or audit lock.
    fn defers(&self, command: &Value) -> bool {
        matches!(
            command["method"].as_str(),
            Some(
                "queue.create"
                    | "queue.add"
                    | "queue.start"
                    | "queue.stop"
                    | "approval.answer"
                    | "approval.close"
            )
        ) || self.entry.as_ref().is_some_and(|entry| {
            command["params"]["_meta"]["idempotency_key"] == entry.key.as_str()
        })
    }
}

struct Reply {
    replayed: bool,
    /// Encarnação do stream assinado; a conexão só entrega eventos dela.
    stream: Option<Arc<Stream>>,
}
struct Session {
    generation: u64,
    offset: u64,
    last_host_seq: u64,
    ended: bool,
    closing: bool,
    invalidated: bool,
    released: bool,
    /// Queue whose task this session runs; the queue starts nothing else until the session is released.
    queue_id: Option<CommonIdV1>,
    /// O `open` falhou depois de chegar ao host: o fechamento confirmado remove o registro e devolve o id.
    failed_open: bool,
    /// Terminou sozinha e o daemon devolveu a vaga: um `session.close` depois disso é aceito sem efeito.
    self_released: bool,
}
struct Entry {
    key: String,
    digest: [u8; 32],
}
struct Retry {
    id: SessionId,
    generation: u64,
    attempts: usize,
    due: Instant,
}
struct Service {
    #[cfg(test)]
    before_setup: Arc<Gate>,
    /// After the loop counted the commands that go before the next queue task.
    #[cfg(test)]
    turn_taken: Arc<Gate>,
    /// Roda com a tentativa automática em curso; `Some` substitui a resposta do host.
    #[cfg(test)]
    during_attempt: Option<fn(&mut Service) -> Option<ApiError>>,
    hooks: Arc<TestHooks>,
    /// Sessão e geração da tentativa automática que está fora da fila, em execução.
    in_flight: Option<(SessionId, u64)>,
    host: PtyClient,
    launcher: Arc<dyn Launcher>,
    queue: Arc<dyn QueueControl>,
    approvals: Arc<dyn ApprovalControl>,
    organize: Option<Arc<OrganizeService>>,
    usage: Arc<dyn UsageSource>,
    inbox: Arc<dyn InboxSource>,
    config: ApiConfig,
    log: Arc<Mutex<EventLog>>,
    sessions: HashMap<String, Session>,
    keys: VecDeque<Entry>,
    retries: VecDeque<Retry>,
    released: VecDeque<SessionId>,
    generations: u64,
    /// Queue and task each session opened for the queue runs, by session id.
    queue_runs: HashMap<String, (CommonIdV1, CommonIdV1)>,
    /// Task text, or the Enter after it, those sessions still have to receive, by session id.
    queue_texts: HashMap<String, PendingText>,
    /// Queue tasks whose session ended, and how; the loop records them.
    ended_runs: VecDeque<((CommonIdV1, CommonIdV1), TaskOutcome)>,
    /// Task named in the `created` record of the `session.open` the queue makes.
    opening_task: Option<CommonIdV1>,
    /// Queue that owns the session the `session.open` in progress creates.
    opening_queue: Option<CommonIdV1>,
    /// The restart recovery of `running` tasks has not succeeded yet.
    reconcile_pending: bool,
    /// Places kept for the sessions of those tasks until each is taken back; they count only while
    /// the recovery is pending.
    held_places: usize,
    /// Until when the host may stay silent about the sessions of those tasks, a refusal included;
    /// each list it answers starts a new limit.
    recovery_deadline: Option<Instant>,
    /// The request of the recovery for the sessions of the host; the loop takes its answer.
    listing: Listing,
    /// Its answer, kept until the recovery settles with it or needs a newer one.
    host_answer: Option<HostAnswer>,
    /// Closing, in the background, the sessions of ended tasks that the host may still hold;
    /// no queue task starts before the host confirms.
    leftovers: tokio::task::JoinSet<Result<(), ApiError>>,
    /// Queues that may start a task once a session slot is free.
    waiting_queues: Vec<CommonIdV1>,
    /// A queue task did not open: the commands that wait at that moment go before another one starts.
    commands_first: bool,
    /// Tasks already `running` in the log whose session the host had no room for, or whose session
    /// id could not be read, at most one per queue: the same attempt opens later.
    refused_opens: Vec<RecordQueueTaskV3>,
    /// Outcomes whose write failed on storage; each is written again after `queue_retry_ms`.
    unrecorded: Vec<((CommonIdV1, CommonIdV1), TaskOutcome)>,
    /// Earliest moment the queue work above is tried again; `None` when nothing waits for storage
    /// or for the host.
    queue_retry_due: Option<Instant>,
    /// Queue work that failed outside storage: its attempts, next wait or halt.
    failures: QueueFailures,
    /// Queue and task the recovery is settling, for the log of its failure.
    recovering: Option<(CommonIdV1, CommonIdV1)>,
}
impl Service {
    /// Starts the oldest queued task of `queue_id` in a tool session, through the same launcher
    /// and host as `session.open`. The queue decides eligibility under its lock; nothing is
    /// claimed without a free session slot. A task the host has no room for keeps its claim and
    /// opens later; one whose session does not open for another reason finishes as failed and the
    /// queue waits for its next turn in the loop.
    async fn dispatch_queue(
        &mut self,
        queue_id: &CommonIdV1,
        cause: Option<&str>,
    ) -> Result<(), ApiError> {
        // One task per queue: the previous session keeps running or draining until released.
        if self.commands_first
            || self.reconcile_pending
            || !self.leftovers.is_empty()
            || !self.free_slot()
            || self.queue_busy(queue_id)
            || self.failures.holds(&Work::Dispatch(queue_id.clone()))
        {
            self.wait_for_dispatch(queue_id);
            return Ok(());
        }
        let (queue, id) = (self.queue.clone(), queue_id.clone());
        let refused = self.refused_opens.iter().find(|task| task.queue_id == id);
        let (refused, again) = (refused.cloned(), refused.is_some());
        let refused_id = refused.as_ref().map(|task| task.id.clone());
        let claim = move || {
            let task = match refused {
                Some(task) => queue.is_enabled(&id)?.then_some(task),
                None => queue.dispatch_next(&id)?,
            };
            Ok(task.map(|task| {
                let session = queue.session_ids().map(|mut ids| ids.remove(&task.id));
                (task, session)
            }))
        };
        let (task, session) = match tokio::task::spawn_blocking(claim).await {
            Ok(Ok(Some(claimed))) => claimed,
            Ok(Ok(None)) | Ok(Err(ApiError::QueueNotConfigured)) => {
                self.failures.clear(&Work::Dispatch(queue_id.clone()));
                return Ok(());
            }
            Ok(Err(ApiError::Storage | ApiError::StorageBusy)) => {
                // Recoverable: the queue keeps its place and is tried again later.
                eprintln!("ads-daemon: queue dispatch deferred");
                self.wait_for_dispatch(queue_id);
                self.arm_queue_retry();
                return Ok(());
            }
            failed => {
                // A claim that panicked carries no error of its own.
                let error = match failed {
                    Ok(Err(error)) => error,
                    _ => ApiError::Invalid,
                };
                let limits = self.failure_limits();
                let work = Work::Dispatch(queue_id.clone());
                let task = refused_id.as_ref();
                self.failures
                    .record(work, error, Some(queue_id), task, limits);
                self.wait_for_dispatch(queue_id);
                return Ok(());
            }
        };
        self.failures.clear(&Work::Dispatch(queue_id.clone()));
        self.refused_opens.retain(|refused| refused.id != task.id);
        if matches!(session, Err(ApiError::Storage | ApiError::StorageBusy)) {
            // Claimed and not opened: the same attempt opens once its record is read.
            eprintln!("ads-daemon: queue dispatch deferred");
            self.refused_opens.push(task);
            self.wait_for_dispatch(queue_id);
            self.arm_queue_retry();
            return Ok(());
        }
        let run = (queue_id.clone(), task.id.clone());
        let session = session.and_then(|id| id.ok_or(ApiError::Invalid));
        let opened = match (session, new_id()) {
            (Ok(session_id), Ok(key)) => {
                let session_id = session_id.as_str().to_owned();
                let params = json!({"session_id": session_id, "harness": task.tool, "workdir_alias": task.workspace_alias, "cols": self.config.queue_session_cols, "rows": self.config.queue_session_rows, "_meta": {"idempotency_key": key, "origin": "local"}});
                // Mapped before the open: the session may end while its setup still runs.
                self.queue_runs.insert(session_id.clone(), run.clone());
                // A task without a recorded text has nothing to type: the empty write is refused.
                let text = task.title.as_ref().map_or("", |title| title.as_str());
                let pending = PendingText::new(text, self.config.queue_text_max_wait_ms);
                self.queue_texts.insert(session_id.clone(), pending);
                self.opening_task = Some(task.id.clone());
                self.opening_queue = Some(queue_id.clone());
                let deadline = Instant::now() + Duration::from_millis(self.config.host_timeout_ms);
                let opened = self.execute("session.open", &params, cause, deadline).await;
                self.opening_task = None;
                self.opening_queue = None;
                if opened.is_err() {
                    // A failed open owns the outcome: drop any end already queued for this run.
                    self.queue_runs.remove(&session_id);
                    self.queue_texts.remove(&session_id);
                    self.ended_runs.retain(|(ended, _)| *ended != run);
                }
                opened.map(|_| ())
            }
            (Err(error), _) | (_, Err(error)) => Err(error),
        };
        let Err(error) = opened else {
            return Ok(());
        };
        if matches!(error, ApiError::Unavailable | ApiError::HostTimeout) {
            // The host may have opened it: the task stays `running` for the restart recovery.
            return Err(error);
        }
        if matches!(
            error,
            ApiError::Capacity | ApiError::Host(ErrorCode::TooManySessions)
        ) {
            // Nothing was opened: failing the task here would drain the whole backlog.
            if !again {
                eprintln!("ads-daemon: no room on the terminal host; queue task waits");
            }
            self.refused_opens.push(task);
            self.wait_for_dispatch(queue_id);
            self.arm_queue_retry();
            return Ok(());
        }
        self.finish_run(run, TaskOutcome::Failed).await;
        // The next task starts from the loop, after the commands that wait: a `queue.stop` among
        // them keeps the rest of the backlog.
        self.commands_first = true;
        self.wait_for_dispatch(queue_id);
        Ok(())
    }
    fn wait_for_dispatch(&mut self, queue_id: &CommonIdV1) {
        if !self.waiting_queues.contains(queue_id) {
            self.waiting_queues.push(queue_id.clone());
        }
    }
    /// Records how a queue task ended. A write that fails on storage is kept and tried again
    /// later; one that cannot be recorded at all is left `running` for restart recovery.
    async fn finish_run(&mut self, run: (CommonIdV1, CommonIdV1), outcome: TaskOutcome) {
        let queue = self.queue.clone();
        let (queue_id, task_id) = run.clone();
        let finished =
            tokio::task::spawn_blocking(move || queue.finish_task(&queue_id, &task_id, outcome))
                .await;
        match finished {
            Ok(Ok(_)) => (),
            Ok(Err(ApiError::Storage | ApiError::StorageBusy)) => {
                eprintln!("ads-daemon: queue task outcome deferred");
                self.unrecorded.push((run, outcome));
                self.arm_queue_retry();
            }
            failed => {
                let error = match failed {
                    Ok(Err(error)) => error,
                    _ => ApiError::Invalid,
                };
                eprintln!(
                    "ads-daemon: queue task outcome not recorded: error={error:?} code={} queue={} task={}",
                    error.code(),
                    run.0.as_str(),
                    run.1.as_str()
                );
            }
        }
    }
    fn queue_busy(&self, queue_id: &CommonIdV1) -> bool {
        self.sessions
            .values()
            .any(|s| !s.released && s.queue_id.as_ref() == Some(queue_id))
    }
    /// Settles the tasks a previous run left `running`; what the storage or a silent host leaves
    /// open is tried again later. Only a lost host is an error.
    async fn reconcile(&mut self) -> Result<(), ApiError> {
        if self.failures.holds(&Work::Recovery) {
            return Ok(());
        }
        self.recovering = None;
        match self.recover_running().await {
            Ok(settled) => {
                self.failures.clear(&Work::Recovery);
                self.reconcile_pending = !settled;
                // An answer that did not settle every task is out of date: the host is asked again.
                if self.host_answer.take().is_some() {
                    self.recovery_deadline = None;
                }
            }
            Err(ApiError::Storage | ApiError::StorageBusy) => {
                eprintln!("ads-daemon: queue recovery after restart deferred");
            }
            Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
            Err(error) => {
                // Stays pending: nothing is dispatched over a task left unsettled.
                let limits = self.failure_limits();
                let (queue, task) = self.recovering.as_ref().map(|r| (&r.0, &r.1)).unzip();
                // A failure before any task is read still names the queue.
                let served = self.queue.served_id();
                let queue = queue.or(served.as_ref());
                self.failures
                    .record(Work::Recovery, error, queue, task, limits);
                return Ok(());
            }
        }
        if self.reconcile_pending {
            self.arm_queue_retry();
        }
        Ok(())
    }
    /// Takes the answer to the request of the recovery. A refusal is asked again at the next retry,
    /// or at the deadline of the recovery when that comes first.
    async fn host_listed(
        &mut self,
        answer: Result<HostAnswer, ClientError>,
    ) -> Result<(), ApiError> {
        match answer.map_err(host_error) {
            Ok(answer) if self.reconcile_pending => {
                // The timer may also wait for the storage: that write is then tried earlier, and a
                // failure arms the timer again.
                self.queue_retry_due = None;
                self.host_answer = Some(answer);
                self.reconcile().await
            }
            Err(ApiError::Unavailable) => Err(ApiError::Unavailable),
            Err(_) if self.reconcile_pending => {
                self.queue_retry_due = self.queue_retry_due.min(self.recovery_deadline);
                Ok(())
            }
            _ => Ok(()),
        }
    }
    /// The host outlives the daemon, so it says which sessions of the previous run still live:
    /// those go on under this daemon, the others end their task. Without its
    /// answer in `host_answer`, takes one that has arrived, or asks once in the background. False
    /// while that request waits.
    async fn recover_running(&mut self) -> Result<bool, ApiError> {
        let queue = self.queue.clone();
        let read = move || Ok((queue.started_tasks()?, queue.session_ids()?));
        // Until the log is read, one task may be running: a daemon serves one queue.
        self.held_places = self.held_places.max(1);
        let (started, mut session_ids) = tokio::task::spawn_blocking(read)
            .await
            .map_err(|_| ApiError::Invalid)??;
        let (tasks, ended): (Vec<_>, Vec<_>) = started
            .into_iter()
            .partition(|task| task.state == CommonQueueTaskStateV1::Running);
        let to_take_back = |task: &&RecordQueueTaskV3| {
            let id = session_ids.get(&task.id);
            id.is_some_and(|id| !self.sessions.contains_key(id.as_str()))
        };
        self.held_places = tasks.iter().filter(to_take_back).count();
        // An earlier run may have ended a task without the host confirming its session closed.
        let mut leftovers: Vec<_> = ended
            .iter()
            .filter_map(|task| session_ids.remove(&task.id))
            .filter(|id| !self.sessions.contains_key(id.as_str()))
            .collect();
        if tasks.is_empty() {
            self.close_leftovers(leftovers);
            return Ok(true);
        }
        if self.host_answer.is_none()
            && let Some(answer) = self.listing.try_join_next()
        {
            self.host_answer = match answer
                .map_err(|_| ApiError::Unavailable)?
                .map_err(host_error)
            {
                Ok(answer) => Some(answer),
                Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
                Err(_) => None,
            };
        }
        if self.host_answer.is_none() && self.listing.is_empty() {
            let deadline = match self.recovery_deadline {
                Some(deadline) => deadline,
                None => {
                    let queue = self.queue.clone();
                    let limit = tokio::task::spawn_blocking(move || queue.host_confirm())
                        .await
                        .map_err(|_| ApiError::Invalid)??;
                    // The policy has no maximum, and the clock does.
                    Instant::now() + limit.min(Duration::from_secs(u32::MAX.into()))
                }
            };
            self.recovery_deadline = Some(deadline);
            self.listing.spawn(ask_host(self.host.commands(), deadline));
        }
        let mut settled = true;
        for task in tasks {
            let session_id = session_ids.remove(&task.id);
            // Adopted by an earlier attempt that stopped at another task.
            if session_id
                .as_ref()
                .is_some_and(|id| self.sessions.contains_key(id.as_str()))
            {
                continue;
            }
            let sessions = match &self.host_answer {
                Some(HostAnswer::Listed(list)) => list.sessions.as_slice(),
                _ => &[],
            };
            let entry = sessions.iter().find(|entry| {
                session_id.as_ref().map(CommonIdV1::as_str) == Some(entry.session_id.as_str())
            });
            let entry = entry.cloned();
            let process = match (&self.host_answer, &entry) {
                (None, _) => HostProcess::Unconfirmed { waited_seconds: 0 },
                // The request already waited for the limit of the policy.
                (Some(HostAnswer::Silent(_)), _) => HostProcess::Unconfirmed {
                    waited_seconds: u64::MAX,
                },
                (_, Some(entry)) if entry.running => HostProcess::Kept,
                _ => HostProcess::Lost,
            };
            let (queue, run) = (self.queue.clone(), (task.queue_id.clone(), task.id.clone()));
            self.recovering = Some(run.clone());
            let restored =
                tokio::task::spawn_blocking(move || queue.restore_task(&run.0, &run.1, process))
                    .await
                    .map_err(|_| ApiError::Invalid)??;
            match (restored, entry) {
                (RunningAfterRestart::AwaitHost, _) => settled = false,
                (RunningAfterRestart::Keep, Some(entry)) => {
                    settled &= self.adopt(&task, entry.session_id).await?;
                }
                (RunningAfterRestart::Keep, None) => (),
                // The task is over, but the host holds its session or did not say.
                _ => leftovers.extend(session_id),
            }
        }
        if settled {
            self.close_leftovers(leftovers);
        }
        Ok(settled)
    }
    /// Starts the cleaning of `ids`, if there is any.
    fn close_leftovers(&mut self, ids: Vec<CommonIdV1>) {
        if !ids.is_empty() {
            let retry = Duration::from_millis(self.config.queue_retry_ms);
            if let Some(HostAnswer::Silent(request)) = self.host_answer.take() {
                self.listing
                    .spawn(async move { request.await.map(HostAnswer::Listed) });
            }
            let listing = std::mem::take(&mut self.listing);
            let ids = ids.iter().map(|id| id.as_str().to_owned()).collect();
            self.leftovers
                .spawn(close_leftovers(self.host.commands(), ids, retry, listing));
        }
    }
    /// Takes over the live session of a task the previous run started: its end settles the task.
    /// False while the host is still creating its terminal: the next list tells whether it opened.
    async fn adopt(&mut self, task: &RecordQueueTaskV3, id: SessionId) -> Result<bool, ApiError> {
        let host = self.host.commands();
        let deadline = Instant::now() + Duration::from_millis(self.config.host_timeout_ms);
        let (cols, rows) = (
            self.config.queue_session_cols,
            self.config.queue_session_rows,
        );
        // The host does not tell the current size: set the one the stream announces.
        let resized =
            match serde_json::from_value(json!({"session_id": id, "cols": cols, "rows": rows})) {
                Ok(resize) => self.wait_host(host.resize(resize), deadline).await,
                Err(_) => Err(ApiError::Invalid),
            };
        if resized == Err(ApiError::Host(ErrorCode::UnknownSession)) {
            return Ok(false);
        }
        self.generations += 1;
        self.held_places = self.held_places.saturating_sub(1);
        self.sessions.insert(
            id.as_str().to_owned(),
            Session {
                generation: self.generations,
                failed_open: false,
                offset: 0,
                last_host_seq: 0,
                ended: false,
                closing: false,
                invalidated: false,
                released: false,
                queue_id: Some(task.queue_id.clone()),
                self_released: false,
            },
        );
        self.queue_runs.insert(
            id.as_str().to_owned(),
            (task.queue_id.clone(), task.id.clone()),
        );
        let setup = async {
            resized?;
            self.log.lock().await.append(id.as_str(), "created", json!({"session_id": id, "task_id": task.id, "harness": task.tool, "mode": "interactive", "cols": cols, "rows": rows, "workdir_alias": task.workspace_alias}), None)?;
            // The stream restarts at the oldest output the host still holds.
            let bounds = self.wait_host(host.subscribe(id.clone(), None), deadline).await?;
            if let Some(session) = self.sessions.get_mut(id.as_str()) {
                session.last_host_seq = bounds.oldest_seq.get() - 1;
            }
            Ok(())
        }
        .await;
        match setup {
            Err(ApiError::Unavailable) => Err(ApiError::Unavailable),
            Err(_) => {
                // Without its output the end cannot be told: close it and record the task as failed.
                eprintln!("ads-daemon: leftover queue session not taken over");
                self.invalidate(id).await;
                Ok(true)
            }
            Ok(()) => Ok(true),
        }
    }
    fn failure_limits(&self) -> Limits {
        Limits {
            attempts: self.config.queue_failure_attempts,
            first_wait: Duration::from_millis(self.config.queue_retry_ms),
            max_wait: Duration::from_millis(self.config.queue_failure_retry_max_ms),
        }
    }
    /// The owner started the queue again: halted work gets a new set of attempts.
    fn retry_halted(&mut self, queue_id: &CommonIdV1) {
        self.failures.clear(&Work::Dispatch(queue_id.clone()));
        if self.reconcile_pending && self.failures.has(&Work::Recovery) {
            self.failures.clear(&Work::Recovery);
            // What the host answered before the halt is out of date.
            self.host_answer = None;
            self.recovery_deadline = None;
        }
    }
    fn arm_queue_retry(&mut self) {
        self.queue_retry_due =
            Some(Instant::now() + Duration::from_millis(self.config.queue_retry_ms));
    }
    /// The only count of places: the live sessions and those the recovery may still take back. The
    /// service opens one session at a time, so no other opening is on its way when this is asked.
    fn free_slot(&self) -> bool {
        let live = self.sessions.values().filter(|s| !s.released).count();
        let held = if self.reconcile_pending {
            self.held_places
        } else {
            0
        };
        live + held < self.config.max_sessions
    }
    /// Records the queue tasks whose session ended; once a slot is free, starts the next task of
    /// each queue that waits for one.
    async fn settle_runs(&mut self) -> Result<(), ApiError> {
        let waiting_for_storage = self.queue_retry_due.is_some();
        if self.reconcile_pending && !waiting_for_storage {
            self.reconcile().await?;
        }
        let waiting_for_storage = self.queue_retry_due.is_some();
        if !waiting_for_storage {
            for (run, outcome) in std::mem::take(&mut self.unrecorded) {
                self.finish_run(run, outcome).await;
            }
        }
        while self.queue_retry_due.is_none()
            && let Some((run, outcome)) = self.ended_runs.pop_front()
        {
            self.wait_for_dispatch(&run.0);
            self.finish_run(run, outcome).await;
        }
        if !self.waiting_queues.is_empty() && self.free_slot() && self.queue_retry_due.is_none() {
            let mut queues = std::mem::take(&mut self.waiting_queues);
            while let Some(queue_id) = queues.pop() {
                if let Err(error) = self.dispatch_queue(&queue_id, None).await {
                    self.waiting_queues.extend(queues);
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    fn run_ended(&mut self, id: &str, succeeded: bool) {
        // A session closed by command failed for that, whether or not its text was still to come.
        let closed = |s: &Session| s.closing || s.released;
        let unsent =
            self.queue_texts.remove(id).is_some() && !self.sessions.get(id).is_some_and(closed);
        if let Some(run) = self.queue_runs.remove(id) {
            let outcome = if unsent {
                TaskOutcome::TextNotSent
            } else if succeeded {
                TaskOutcome::Succeeded
            } else {
                TaskOutcome::Failed
            };
            self.ended_runs.push_back((run, outcome));
        }
    }
    fn idempotency(&self, method: &str, params: &Value) -> Result<Option<Entry>, ApiError> {
        let key = params["_meta"]["idempotency_key"]
            .as_str()
            .ok_or(ApiError::Invalid)?;
        let digest: [u8; 32] = Sha256::digest(
            serde_json::to_vec(&json!([method, params])).map_err(|_| ApiError::Invalid)?,
        )
        .into();
        match self.keys.iter().find(|entry| entry.key == key) {
            Some(entry) if entry.digest == digest => Ok(None),
            Some(_) => Err(ApiError::Conflict),
            None => Ok(Some(Entry {
                key: key.to_owned(),
                digest,
            })),
        }
    }

    fn remember(&mut self, entry: Entry) {
        self.keys.push_back(entry);
        while self.keys.len() > self.config.idempotency_keys {
            self.keys.pop_front();
        }
    }

    fn dispatch_mutation(&self, request: Request) -> Option<PendingMutation> {
        let Request {
            command,
            session,
            reply,
        } = request;
        let params = &command["params"];
        let method = command["method"].as_str().expect("audit mutation");
        let stop = method == "queue.stop";
        let create = method == "queue.create";
        let prepare = || {
            if params["_meta"]["origin"] != "local" {
                return Err(ApiError::Remote);
            }
            // Repeating a stop must still stop a queue that has started again.
            let entry = if stop {
                None
            } else if let Some(entry) = self.idempotency(method, params)? {
                Some(entry)
            } else {
                return Ok(None);
            };
            let cause = command["id"].as_str().ok_or(ApiError::Invalid)?.to_owned();
            // Only reached with a local origin: a remote command never starts a task.
            let dispatch = match method {
                "queue.start" | "queue.add" => Some((queue_id(params)?, cause.clone())),
                _ => None,
            };
            let restarts = method == "queue.start";
            let job = if method == "approval.answer" {
                // A key this cache no longer holds may still be in the log.
                let answer: CommandApprovalAnswerV1Params =
                    serde_json::from_value(params.clone()).map_err(|_| ApiError::Invalid)?;
                let approvals = self.approvals.clone();
                tokio::task::spawn_blocking(move || approvals.answer(&session, &answer, &cause))
            } else if method == "approval.close" {
                let close: CommandApprovalCloseV1Params =
                    serde_json::from_value(params.clone()).map_err(|_| ApiError::Invalid)?;
                let approvals = self.approvals.clone();
                tokio::task::spawn_blocking(move || approvals.close(&session, &close, &cause))
            } else if method == "queue.add" {
                let add: CommandQueueAddV1Params =
                    serde_json::from_value(params.clone()).map_err(|_| ApiError::Invalid)?;
                let queue = self.queue.clone();
                tokio::task::spawn_blocking(move || {
                    queue.add(&session, &add, &cause).map(|written| !written)
                })
            } else {
                let id = queue_id(params)?;
                let queue = self.queue.clone();
                tokio::task::spawn_blocking(move || {
                    if stop {
                        queue.stop(&session, &id, &cause).map(|stopped| !stopped)
                    } else if create {
                        queue.create(&session, &id, &cause).map(|()| false)
                    } else {
                        queue.start(&session, &id, &cause).map(|()| false)
                    }
                })
            };
            Ok(Some((entry, job, dispatch, restarts)))
        };
        match prepare() {
            Ok(Some((entry, job, dispatch, restarts))) => Some(PendingMutation {
                job,
                entry,
                reply,
                dispatch,
                restarts,
            }),
            outcome => {
                let _ = reply.send(outcome.map(|_| Reply {
                    replayed: true,
                    stream: None,
                }));
                None
            }
        }
    }

    async fn command(&mut self, command: &Value, deadline: Instant) -> Result<Reply, ApiError> {
        let method = command["method"].as_str().ok_or(ApiError::Invalid)?;
        let params = &command["params"];
        if params["_meta"]["origin"] != "local" {
            return Err(ApiError::Remote);
        }
        let entry = self.idempotency(method, params)?;
        let replayed = entry.is_none();
        let mut stream = None;
        if let Some(entry) = entry {
            stream = self
                .execute(method, params, command["id"].as_str(), deadline)
                .await?;
            self.remember(entry);
        } else if method == "events.subscribe" {
            // Assinar não tem efeito; a repetição confere o stream atual como uma assinatura nova.
            stream = self.execute(method, params, None, deadline).await?;
        }
        Ok(Reply { replayed, stream })
    }
    async fn execute(
        &mut self,
        method: &str,
        params: &Value,
        cause: Option<&str>,
        deadline: Instant,
    ) -> Result<Option<Arc<Stream>>, ApiError> {
        let host = self.host.commands();
        let mut host_params = params.clone();
        host_params
            .as_object_mut()
            .ok_or(ApiError::Invalid)?
            .remove("_meta");
        let id = params["session_id"].as_str().unwrap_or("");
        match method {
            "session.open" => {
                let task_id = self.opening_task.take();
                let queue_id = self.opening_queue.take();
                if queue_id.is_none() && id.starts_with(QUEUE_SESSION_PREFIX) {
                    return Err(ApiError::Conflict);
                }
                if !self.free_slot() {
                    return Err(ApiError::Capacity);
                }
                // Um id podado nesta execução não volta: um assinante atrasado misturaria os dois streams.
                if self.sessions.contains_key(id)
                    || self.log.lock().await.is_retired(&format!("session/{id}"))
                {
                    return Err(ApiError::Conflict);
                }
                let request: CommandSessionOpenV1Params =
                    serde_json::from_value(params.clone()).map_err(|_| ApiError::Invalid)?;
                let open = self.launcher.prepare(&request)?;
                if open.session_id != request.session_id
                    || open.cols.get() != request.cols.get()
                    || open.rows.get() != request.rows.get()
                {
                    return Err(ApiError::Invalid);
                }
                self.wait_host(host.open(open), deadline).await?;
                self.generations += 1;
                self.sessions.insert(
                    id.to_owned(),
                    Session {
                        generation: self.generations,
                        failed_open: false,
                        offset: 0,
                        last_host_seq: 0,
                        ended: false,
                        closing: false,
                        invalidated: false,
                        released: false,
                        queue_id,
                        self_released: false,
                    },
                );
                let setup = async {
                    #[cfg(test)]
                    self.before_setup.pass().await;
                    self.log.lock().await.append(id, "created", json!({"session_id": id, "task_id": task_id, "harness": params["harness"], "mode": "interactive", "cols": params["cols"], "rows": params["rows"], "workdir_alias": params["workdir_alias"]}), cause)?;
                    self.wait_host(host.subscribe(request.session_id.clone(), Some(0)), deadline).await?;
                    Ok(())
                }.await;
                if let Err(error) = setup {
                    // Qualquer falha aqui, inclusive o prazo, tem o mesmo desfecho: registro guardado e fechamento
                    // agendado. Só o host perdido continua derrubando o serviço.
                    let error = if error == ApiError::Unavailable {
                        error
                    } else {
                        ApiError::SetupFailed
                    };
                    // O host já abriu o terminal: o fechamento segue pela fila, com prazo próprio por tentativa,
                    // e o registro fica até o host confirmar. Esperar aqui deixaria o prazo do comando derrubar o serviço.
                    if let Some(session) = self.sessions.get_mut(id) {
                        session.failed_open = true;
                    }
                    self.invalidate(request.session_id).await;
                    return Err(error);
                }
            }
            "session.write" => {
                self.active(id)?;
                let write: WriteParams =
                    serde_json::from_value(host_params).map_err(|_| ApiError::Invalid)?;
                let bytes = STANDARD
                    .decode(params["data"].as_str().ok_or(ApiError::Invalid)?)
                    .map_err(|_| ApiError::Invalid)?;
                if bytes.is_empty() || bytes.len() > self.config.max_write_bytes {
                    return Err(ApiError::Capacity);
                }
                self.wait_host(host.write(write), deadline).await?;
            }
            "session.resize" => {
                self.active(id)?;
                let resize: ResizeParams =
                    serde_json::from_value(host_params).map_err(|_| ApiError::Invalid)?;
                self.wait_host(host.resize(resize), deadline).await?;
                self.log.lock().await.append(
                    id,
                    "resized",
                    json!({"session_id": id, "cols": params["cols"], "rows": params["rows"]}),
                    cause,
                )?;
            }
            "session.close" => {
                let close: SessionParams =
                    serde_json::from_value(host_params).map_err(|_| ApiError::Invalid)?;
                self.close(close, deadline).await?;
            }
            "events.subscribe" => {
                return self
                    .log
                    .lock()
                    .await
                    .subscribe(
                        params["stream"].as_str().ok_or(ApiError::Invalid)?,
                        params["after_seq"].as_u64().ok_or(ApiError::Invalid)?,
                    )
                    .map(Some);
            }
            _ => return Err(ApiError::Method),
        }
        Ok(None)
    }
    async fn close(&mut self, params: SessionParams, deadline: Instant) -> Result<(), ApiError> {
        let id = params.session_id.clone();
        let session = self
            .sessions
            .get_mut(id.as_str())
            .ok_or(ApiError::Invalid)?;
        if session.released && (session.invalidated || session.self_released) {
            return Ok(());
        }
        // Uma sessão encerrada segue no host com a vaga e possíveis filhos vivos até o fechamento.
        if session.closing || session.released {
            return Err(ApiError::Invalid);
        }
        session.closing = true;
        let host = self.host.commands();
        let result = self.wait_host(host.close(params), deadline).await;
        let session = self
            .sessions
            .get_mut(id.as_str())
            .ok_or(ApiError::Invalid)?;
        session.closing = false;
        if result.is_ok() || result == Err(ApiError::Host(ErrorCode::UnknownSession)) {
            // Nenhuma tentativa antiga sobrevive à liberação: um id reaberto nunca recebe trabalho velho.
            self.retries.retain(|r| r.id != id);
            let mut log = self.log.lock().await;
            if session.failed_open {
                self.sessions.remove(id.as_str());
                log.remove(id.as_str());
                return result.map(|_| ());
            }
            if result.is_err() && !session.ended && !session.invalidated {
                // O host não conhece a sessão: nenhum outro evento vai encerrar o stream na interface.
                session.ended = true;
                // Só falha com a sequência esgotada; a vaga é devolvida mesmo assim.
                let _ = log.append(
                    id.as_str(),
                    "ended",
                    json!({"session_id": id.as_str(), "reason": "error", "exit_code": null}),
                    None,
                );
                if let Some(run) = self.queue_runs.remove(id.as_str()) {
                    self.ended_runs.push_back((run, TaskOutcome::Failed));
                }
            }
            if session.invalidated {
                log.invalidate(id.as_str(), Closing::Closed);
            }
            session.released = true;
            // The close may be confirmed before the host reports the end: settle the run now.
            if let Some(run) = self.queue_runs.remove(id.as_str()) {
                self.ended_runs.push_back((run, TaskOutcome::Failed));
            }
            self.released.push_back(id);
            if self.released.len() > self.config.max_sessions
                && let Some(expired) = self.released.pop_front()
            {
                self.sessions.remove(expired.as_str());
                log.retire(expired.as_str());
            }
        }
        result.map(|_| ())
    }
    /// Repete, com limite, o fechamento automático de sessão invalidada ou de `open` que falhou.
    async fn retry_close(&mut self) -> Result<(), ApiError> {
        let Some(index) = (0..self.retries.len()).min_by_key(|i| self.retries[*i].due) else {
            return Ok(());
        };
        let Some(mut retry) = self.retries.remove(index) else {
            return Ok(());
        };
        // Só a mesma instância da sessão, ainda no host, recebe a tentativa.
        if !self
            .sessions
            .get(retry.id.as_str())
            .is_some_and(|s| s.generation == retry.generation && !s.released)
        {
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_millis(self.config.host_timeout_ms);
        // Enquanto a tentativa está fora da fila, um novo agendamento da mesma geração a reconhece.
        self.in_flight = Some((retry.id.clone(), retry.generation));
        #[cfg(test)]
        let injected = self.during_attempt.and_then(|during| during(self));
        #[cfg(not(test))]
        let injected: Option<ApiError> = None;
        let outcome = match injected {
            Some(error) => Err(error),
            None => {
                self.hooks.automatic_closes.fetch_add(1, Ordering::AcqRel);
                self.close(
                    SessionParams {
                        session_id: retry.id.clone(),
                    },
                    deadline,
                )
                .await
            }
        };
        self.in_flight = None;
        match outcome {
            // Liberada, já fechada pelo cliente ou podada: nada mais a fazer.
            Ok(()) | Err(ApiError::Invalid | ApiError::Host(ErrorCode::UnknownSession)) => {
                if let Some(session) = self.sessions.get_mut(retry.id.as_str())
                    && session.generation == retry.generation
                    && session.released
                    && !session.invalidated
                {
                    session.self_released = true;
                }
                return Ok(());
            }
            Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
            // Fechar de novo é seguro: se o pedido sem resposta chegou, o host responde UnknownSession.
            Err(ApiError::HostTimeout) => {
                if let Some(session) = self.sessions.get_mut(retry.id.as_str()) {
                    session.closing = false;
                }
            }
            Err(_) => (),
        }
        retry.attempts += 1;
        if retry.attempts < self.config.close_retries {
            eprintln!("ads-daemon: automatic session close failed; retrying");
            retry.due = Instant::now() + Duration::from_millis(self.config.close_retry_ms);
            self.retries.push_back(retry);
        } else {
            eprintln!("ads-daemon: automatic session close failed; session.close is required");
            // Uma sessão que só terminou guarda o stream inteiro; o `session.close` do cliente segue aceito.
            if self
                .sessions
                .get(retry.id.as_str())
                .is_some_and(|s| s.invalidated)
            {
                self.log
                    .lock()
                    .await
                    .invalidate(retry.id.as_str(), Closing::Failed);
            }
        }
        Ok(())
    }
    /// Uma sessão que terminou sozinha devolve a vaga pela mesma fila do fechamento automático.
    /// Vale também com um `session.close` em andamento: se o host o recusar, a tentativa já está na fila;
    /// se confirmar, o fechamento descarta a tentativa.
    fn release_ended(&mut self, id: &SessionId) {
        if let Some(session) = self.sessions.get(id.as_str())
            && !session.released
            && !session.invalidated
        {
            let generation = session.generation;
            self.schedule_close(id, generation);
        }
    }
    /// Uma entrada por geração, na fila ou em execução: a tentativa existente mantém saldo e prazo.
    fn schedule_close(&mut self, id: &SessionId, generation: u64) {
        let running = self
            .in_flight
            .as_ref()
            .is_some_and(|(r, g)| r == id && *g == generation);
        if !running
            && !self
                .retries
                .iter()
                .any(|r| r.id == *id && r.generation == generation)
        {
            self.retries.push_back(Retry {
                id: id.clone(),
                generation,
                attempts: 0,
                due: Instant::now(),
            });
        }
    }
    async fn invalidate(&mut self, id: SessionId) {
        if let Some(session) = self.sessions.get_mut(id.as_str())
            && !session.invalidated
        {
            session.invalidated = true;
            // A broken stream hides how the task ended: it is recorded as failed.
            if let Some(run) = self.queue_runs.remove(id.as_str()) {
                self.ended_runs.push_back((run, TaskOutcome::Failed));
            }
            // A invalidação pode ocorrer enquanto o daemon espera outra resposta do host.
            let closing = if session.released {
                Closing::Closed
            } else {
                let generation = session.generation;
                self.schedule_close(&id, generation);
                Closing::Pending
            };
            self.log.lock().await.invalidate(id.as_str(), closing);
        }
    }
    /// Espera o host até `deadline`, o prazo único do comando ou da tentativa em curso.
    async fn wait_host<T>(
        &mut self,
        future: impl Future<Output = Result<T, ClientError>>,
        deadline: Instant,
    ) -> Result<T, ApiError> {
        // Só a primeira sondagem confere o prazo: uma chamada nunca começa depois dele.
        if Instant::now() >= deadline {
            return Err(ApiError::HostTimeout);
        }
        tokio::pin!(future);
        let expired = tokio::time::sleep_until(deadline);
        tokio::pin!(expired);
        loop {
            // A resposta pronta vence o prazo, e o prazo vence os eventos, que não podem adiá-lo.
            tokio::select! {
                biased;
                result = &mut future => return result.map_err(host_error),
                _ = &mut expired => return Err(ApiError::HostTimeout),
                event = self.host.next() => self.event(event.map_err(host_error)?).await?,
            }
        }
    }
    fn active(&self, id: &str) -> Result<(), ApiError> {
        if self
            .sessions
            .get(id)
            .is_some_and(|s| !s.ended && !s.closing && !s.invalidated && !s.released)
        {
            Ok(())
        } else {
            Err(ApiError::Invalid)
        }
    }
    async fn event(&mut self, event: Event) -> Result<(), ApiError> {
        match event {
            Event::Output { header, bytes } => {
                let id = header.session_id.as_str();
                let Some(session) = self.sessions.get_mut(id) else {
                    return Ok(());
                };
                if session.ended || session.invalidated {
                    return Ok(());
                }
                if header.seq.get() != session.last_host_seq + 1 {
                    self.invalidate(header.session_id).await;
                    return Ok(());
                }
                self.log.lock().await.append(id, "output", json!({"session_id": id, "offset": session.offset, "length": bytes.len(), "encoding": "base64", "payload": STANDARD.encode(&bytes)}), None)?;
                session.offset = session
                    .offset
                    .checked_add(bytes.len() as u64)
                    .ok_or(ApiError::Capacity)?;
                session.last_host_seq = header.seq.get();
                if let Some(pending) = self.queue_texts.get_mut(id) {
                    pending.output_seen(self.config.queue_text_quiet_ms);
                }
            }
            Event::Notification(Notification::SessionExited(exit)) => {
                let id = exit.session_id.as_str();
                let Some(session) = self.sessions.get_mut(id) else {
                    return Ok(());
                };
                if session.ended || session.invalidated {
                    return Ok(());
                }
                if exit.last_seq != session.last_host_seq {
                    self.invalidate(exit.session_id).await;
                    return Ok(());
                }
                session.ended = true;
                let killed = session.closing || session.released;
                self.log.lock().await.append(id, "ended", json!({"session_id": id, "reason": if killed { "killed" } else if exit.exit_code.is_some() { "exit" } else { "error" }, "exit_code": exit.exit_code}), None)?;
                self.run_ended(id, !killed && exit.exit_code == Some(0));
                self.release_ended(&exit.session_id);
            }
            Event::Notification(Notification::SubscriptionClosed(closed))
                if closed.reason == ads_ptyhost::wire::CloseReason::SessionClosed =>
            {
                let id = closed.session_id.as_str();
                let Some(session) = self.sessions.get_mut(id) else {
                    return Ok(());
                };
                if !session.ended && !session.invalidated {
                    if closed.last_seq != session.last_host_seq {
                        self.invalidate(closed.session_id).await;
                        return Ok(());
                    }
                    session.ended = true;
                    self.log.lock().await.append(
                        id,
                        "ended",
                        json!({"session_id": id, "reason": "killed", "exit_code": null}),
                        None,
                    )?;
                    self.run_ended(id, false);
                    self.release_ended(&closed.session_id);
                }
            }
            Event::ResubscribeFailed { session_id, error }
                if self
                    .sessions
                    .get(session_id.as_str())
                    .is_some_and(|s| !s.ended) =>
            {
                self.invalidate(session_id).await;
                if host_error(error) == ApiError::Unavailable {
                    return Err(ApiError::Unavailable);
                }
            }
            _ => (),
        }
        Ok(())
    }
}

pub struct LocalApi {
    listener: TcpListener,
    token: Token,
    config: ApiConfig,
    catalog: Value,
    service: Service,
    pending: Arc<Semaphore>,
    hooks: Arc<TestHooks>,
    runtime_lock: Option<HeldLock>,
}

/// Ponto de espera que só um teste fecha; aberto, `pass` retorna na hora.
#[derive(Default)]
pub struct Gate {
    closed: AtomicBool,
    /// Passagens liberadas uma a uma com o portão fechado.
    passes: AtomicUsize,
    opened: Notify,
    #[cfg(test)]
    reached: Notify,
}
impl Gate {
    pub fn hold(&self) {
        self.closed.store(true, Ordering::Release);
    }
    pub fn release(&self) {
        self.closed.store(false, Ordering::Release);
        self.opened.notify_waiters();
    }
    /// Deixa passar uma espera, atual ou futura, sem abrir o portão.
    pub fn admit_one(&self) {
        self.passes.fetch_add(1, Ordering::AcqRel);
        self.opened.notify_waiters();
    }
    async fn pass(&self) {
        loop {
            let opened = self.opened.notified();
            tokio::pin!(opened);
            opened.as_mut().enable();
            if !self.closed.load(Ordering::Acquire)
                || self
                    .passes
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                    .is_ok()
            {
                return;
            }
            #[cfg(test)]
            self.reached.notify_one();
            opened.await;
        }
    }
}

/// Barreiras e medidas para os testes; inertes fora deles e fora do alcance do socket e da configuração.
#[doc(hidden)]
#[derive(Default)]
pub struct TestHooks {
    accept_faults: AtomicUsize,
    accept_retry: Gate,
    /// Depois do upgrade, antes do `auth.hello`.
    pub after_upgrade: Gate,
    /// Na tarefa expulsa, antes de ela terminar e devolver a vaga.
    pub evicted_exit: Gate,
    /// Antes de cada entrega a uma conexão com assinaturas.
    pub before_delivery: Gate,
    /// Antes de cada tentativa automática de fechamento, sem parar o resto do serviço.
    pub automatic_close: Gate,
    queued_closes: AtomicUsize,
    queued_commands: AtomicUsize,
    pending_live: AtomicUsize,
    pending_peak: AtomicUsize,
    waiting_peak: AtomicUsize,
    automatic_closes: AtomicUsize,
}
impl TestHooks {
    pub fn fail_accepts(&self, count: usize) {
        self.accept_faults.store(count, Ordering::Release);
    }
    /// Closes the daemon sent to the host on its own, without a client command.
    pub fn automatic_closes(&self) -> usize {
        self.automatic_closes.load(Ordering::Acquire)
    }
    /// Commands the connections have handed to the service so far.
    pub fn queued_commands(&self) -> usize {
        self.queued_commands.load(Ordering::Acquire)
    }
    /// Automatic closes still queued when the last command was answered.
    pub fn queued_closes(&self) -> usize {
        self.queued_closes.load(Ordering::Acquire)
    }
    pub fn accept_faults_left(&self) -> usize {
        self.accept_faults.load(Ordering::Acquire)
    }
    /// Pending connection tasks alive now, the most seen at once, and the longest the eviction queue grew.
    pub fn pending(&self) -> (usize, usize, usize) {
        (
            self.pending_live.load(Ordering::Acquire),
            self.pending_peak.load(Ordering::Acquire),
            self.waiting_peak.load(Ordering::Acquire),
        )
    }
}
/// A vaga pendente vive até a tarefa autenticar ou terminar, mesmo depois da expulsão.
struct PendingSlot {
    _permit: tokio::sync::OwnedSemaphorePermit,
    hooks: Arc<TestHooks>,
}
impl Drop for PendingSlot {
    fn drop(&mut self) {
        self.hooks.pending_live.fetch_sub(1, Ordering::AcqRel);
    }
}
const BEFORE_UPGRADE: u8 = 0;
const UPGRADED: u8 = 1;
const EVICTED: u8 = 2;
struct Waiting {
    evict: oneshot::Sender<()>,
    state: Arc<AtomicU8>,
}
struct Admission {
    stream: TcpStream,
    evicted: oneshot::Receiver<()>,
    state: Arc<AtomicU8>,
    slot: PendingSlot,
}
struct Admitter<'a> {
    listener: &'a TcpListener,
    config: &'a ApiConfig,
    pending: Arc<Semaphore>,
    waiting: std::sync::Mutex<VecDeque<Waiting>>,
    hooks: Arc<TestHooks>,
}
impl Admitter<'_> {
    /// Fila cheia: expulsa a pendente mais antiga que ainda não fez upgrade e espera a vaga dela voltar.
    /// Conexão que já fez upgrade conserva a vaga até autenticar ou vencer o prazo; se todas fizeram, a nova é recusada.
    async fn admit(&self) -> Admission {
        loop {
            let (stream, _) =
                accept_retry(self.listener, self.config.accept_retry_ms, &self.hooks).await;
            let permit = match self.pending.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    if !self.evict_oldest() {
                        continue;
                    }
                    match timeout(
                        Duration::from_millis(self.config.auth_timeout_ms),
                        self.pending.clone().acquire_owned(),
                    )
                    .await
                    {
                        Ok(Ok(permit)) => permit,
                        _ => continue,
                    }
                }
            };
            let live = self.hooks.pending_live.fetch_add(1, Ordering::AcqRel) + 1;
            self.hooks.pending_peak.fetch_max(live, Ordering::AcqRel);
            let (evict, evicted) = oneshot::channel();
            let state = Arc::new(AtomicU8::new(BEFORE_UPGRADE));
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            // Quem já saiu da fase de upgrade larga o receptor; limpar antes de inserir mantém a fila no tamanho da cota.
            waiting.retain(|w| !w.evict.is_closed());
            waiting.push_back(Waiting {
                evict,
                state: state.clone(),
            });
            self.hooks
                .waiting_peak
                .fetch_max(waiting.len(), Ordering::AcqRel);
            drop(waiting);
            return Admission {
                stream,
                evicted,
                state,
                slot: PendingSlot {
                    _permit: permit,
                    hooks: self.hooks.clone(),
                },
            };
        }
    }
    fn evict_oldest(&self) -> bool {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        waiting.retain(|w| !w.evict.is_closed());
        let chosen = waiting.iter().position(|w| {
            w.state
                .compare_exchange(BEFORE_UPGRADE, EVICTED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        });
        match chosen.and_then(|index| waiting.remove(index)) {
            Some(oldest) => {
                let _ = oldest.evict.send(());
                true
            }
            None => false,
        }
    }
}
impl LocalApi {
    pub async fn bind(
        config: ApiConfig,
        host: PtyClient,
        launcher: Arc<dyn Launcher>,
    ) -> Result<Self, ApiError> {
        config.validate()?;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| ApiError::Unavailable)?;
        host.enable_backpressure();
        let token = Token::generate()?;
        let hooks = Arc::new(TestHooks::default());
        let catalog = launcher.catalog();
        let mut result =
            json!({"harnesses": catalog.harnesses, "workdir_aliases": catalog.workdir_aliases});
        if !catalog.missing_workdir_aliases.is_empty() {
            result["missing_workdir_aliases"] = json!(catalog.missing_workdir_aliases);
        }
        let log = Arc::new(Mutex::new(EventLog::new(
            config.events_per_stream,
            config.retired_sessions,
        )));
        let service = Service {
            #[cfg(test)]
            before_setup: Arc::default(),
            #[cfg(test)]
            turn_taken: Arc::default(),
            #[cfg(test)]
            during_attempt: None,
            hooks: hooks.clone(),
            in_flight: None,
            host,
            launcher,
            queue: Arc::new(DisabledQueue),
            approvals: Arc::new(DisabledApprovals),
            organize: None,
            usage: Arc::new(DisabledUsage),
            inbox: Arc::new(DisabledInbox),
            config: config.clone(),
            log,
            sessions: HashMap::new(),
            keys: VecDeque::new(),
            retries: VecDeque::new(),
            released: VecDeque::new(),
            generations: 0,
            queue_runs: HashMap::new(),
            queue_texts: HashMap::new(),
            ended_runs: VecDeque::new(),
            opening_task: None,
            opening_queue: None,
            reconcile_pending: true,
            held_places: 0,
            recovery_deadline: None,
            listing: Listing::new(),
            host_answer: None,
            leftovers: tokio::task::JoinSet::new(),
            waiting_queues: Vec::new(),
            commands_first: false,
            refused_opens: Vec::new(),
            unrecorded: Vec::new(),
            queue_retry_due: None,
            failures: QueueFailures::default(),
            recovering: None,
        };
        Ok(Self {
            listener,
            token,
            pending: Arc::new(Semaphore::new(config.max_pending_auth)),
            config,
            catalog: result,
            service,
            hooks,
            runtime_lock: None,
        })
    }
    /// Serves the queue commands from `queue`; without it they answer
    /// `QUEUE_NOT_CONFIGURED`, `queue.configured` included.
    pub fn with_queue(mut self, queue: Arc<dyn QueueControl>) -> Self {
        self.service.queue = queue;
        self
    }
    /// Serves `approval.list`, `approval.answer` and `approval.close` from `approvals`; without it they answer
    /// `APPROVAL_NOT_CONFIGURED`.
    pub fn with_approvals(mut self, approvals: Arc<dyn ApprovalControl>) -> Self {
        self.service.approvals = approvals;
        self
    }
    /// Serves `organize.plan` and `organize.apply` from `organize`; without it they answer
    /// `METHOD_NOT_FOUND`.
    pub fn with_organize(mut self, organize: Arc<OrganizeService>) -> Self {
        self.service.organize = Some(organize);
        self
    }

    /// Serves `usage.get` from `usage`; without it the answer has no tools and no budget.
    pub fn with_usage(mut self, usage: Arc<dyn UsageSource>) -> Self {
        self.service.usage = usage;
        self
    }
    /// Serves `inbox.get` from `inbox`; without it the answer has no counts.
    pub fn with_inbox(mut self, inbox: Arc<dyn InboxSource>) -> Self {
        self.service.inbox = inbox;
        self
    }
    /// Keeps `lock` until the service ends, for a daemon that runs without its persistent controls.
    pub(crate) fn with_runtime_lock(mut self, lock: HeldLock) -> Self {
        self.runtime_lock = Some(lock);
        self
    }
    #[doc(hidden)]
    pub fn test_hooks(&self) -> Arc<TestHooks> {
        self.hooks.clone()
    }
    pub fn port(&self) -> Result<u16, ApiError> {
        self.listener
            .local_addr()
            .map(|a| a.port())
            .map_err(|_| ApiError::Unavailable)
    }
    pub fn desktop_bootstrap(&self) -> Result<String, ApiError> {
        Ok(self.token.desktop_bootstrap(self.port()?))
    }
    pub fn launch_url(&self) -> Result<String, ApiError> {
        Ok(self
            .token
            .launch_url(&self.config.ui_base_url, self.port()?))
    }
    pub async fn run(self) -> Result<(), ApiError> {
        let Self {
            listener,
            token,
            config,
            catalog,
            mut service,
            pending,
            hooks,
            runtime_lock: _runtime_lock,
        } = self;
        let token = Arc::new(token);
        let catalog = Arc::new(catalog);
        let config = Arc::new(config);
        let port = listener
            .local_addr()
            .map_err(|_| ApiError::Unavailable)?
            .port();
        let log = service.log.clone();
        let queue_failures = service.failures.clone();
        let queue = service.queue.clone();
        let approvals = service.approvals.clone();
        let organize = service.organize.clone();
        let usage = service.usage.clone();
        let inbox = service.inbox.clone();
        let permits = Arc::new(Semaphore::new(config.max_connections));
        let admitter = Admitter {
            listener: &listener,
            config: &config,
            pending,
            waiting: std::sync::Mutex::new(VecDeque::new()),
            hooks: hooks.clone(),
        };
        let (commands, mut incoming) = mpsc::channel::<Request>(config.command_queue);
        let mut connections = tokio::task::JoinSet::new();
        let mut failures = Failures::default();
        let mut accepting = Box::pin(admitter.admit());
        let mut pending_mutation: Option<PendingMutation> = None;
        let mut deferred: VecDeque<Request> = VecDeque::new();
        // After a failed start, how many commands are still to be read before the next queue task.
        // At zero no other one is read until that task had its turn.
        let mut turn: Option<usize> = None;
        loop {
            if turn == Some(0) && pending_mutation.is_none() && deferred.is_empty() {
                turn = None;
                service.commands_first = false;
            }
            if let Err(ApiError::Unavailable | ApiError::HostTimeout) = service.settle_runs().await
            {
                return Err(ApiError::Unavailable);
            }
            if service.commands_first && turn.is_none() {
                turn = Some(incoming.len());
                #[cfg(test)]
                service.turn_taken.pass().await;
            }
            let retry_due = service.retries.iter().map(|r| r.due).min();
            let queue_retry_due = service.queue_retry_due;
            let queue_text_due = service.queue_text_due();
            let failure_due = service.failures.next_due();
            let mutation_idle = pending_mutation.is_none();
            let next_deferred = mutation_idle && !deferred.is_empty();
            tokio::select! {
                _ = tokio::time::sleep_until(queue_retry_due.unwrap_or_else(Instant::now)), if queue_retry_due.is_some() => {
                    service.queue_retry_due = None;
                },
                _ = tokio::time::sleep_until(failure_due.unwrap_or_else(Instant::now)), if failure_due.is_some() => {
                    service.failures.wake(Instant::now());
                },
                _ = tokio::time::sleep_until(queue_text_due.unwrap_or_else(Instant::now)), if queue_text_due.is_some() => {
                    service.send_queue_text().await?;
                },
                // The turn is over: the other events get a pass, and the next one starts a task.
                _ = tokio::task::yield_now(), if turn == Some(0) && mutation_idle && !next_deferred => (),
                Some(answer) = service.listing.join_next(), if !service.listing.is_empty() => {
                    service.host_listed(answer.map_err(|_| ApiError::Unavailable)?).await?;
                },
                Some(closed) = service.leftovers.join_next(), if !service.leftovers.is_empty() => {
                    closed.map_err(|_| ApiError::Unavailable)??;
                },
                _ = async {
                    tokio::time::sleep_until(retry_due.unwrap_or_else(Instant::now)).await;
                    hooks.automatic_close.pass().await;
                }, if retry_due.is_some() => {
                    service.retry_close().await?;
                },
                event = service.host.next() => {
                    if service.event(event.map_err(host_error)?).await == Err(ApiError::Unavailable) { return Err(ApiError::Unavailable); }
                },
                replayed = async {
                    let pending = pending_mutation.as_mut().expect("audit mutation is pending");
                    (&mut pending.job).await.unwrap_or(Err(ApiError::Storage))
                }, if !mutation_idle => {
                    let pending = pending_mutation.take().expect("audit mutation completed");
                    if matches!(replayed, Err(ApiError::Unavailable | ApiError::HostTimeout)) {
                        let _ = pending.reply.send(Err(ApiError::Unavailable));
                        return Err(ApiError::Unavailable);
                    }
                    let dispatch = pending.dispatch.filter(|_| replayed.is_ok());
                    if replayed.is_ok() && let Some(entry) = pending.entry {
                        service.remember(entry);
                    }
                    let _ = pending.reply.send(replayed.map(|replayed| Reply { replayed, stream: None }));
                    if let Some((queue_id, cause)) = dispatch
                        && { if pending.restarts { service.retry_halted(&queue_id); } true }
                        && let Err(ApiError::Unavailable | ApiError::HostTimeout) = service.dispatch_queue(&queue_id, Some(&cause)).await
                    {
                        return Err(ApiError::Unavailable);
                    }
                }
                Some(request) = async {
                    if next_deferred {
                        return deferred.pop_front();
                    }
                    let request = incoming.recv().await?;
                    turn = turn.map(|left| left - 1);
                    Some(request)
                }, if next_deferred || turn != Some(0) && deferred.len() < config.command_queue => {
                    if let Some(pending) = &pending_mutation && pending.defers(&request.command) {
                        deferred.push_back(request);
                        continue;
                    }
                    if matches!(request.command["method"].as_str(), Some("queue.create" | "queue.add" | "queue.start" | "queue.stop" | "approval.answer" | "approval.close")) {
                        pending_mutation = service.dispatch_mutation(request);
                        continue;
                    }
                    let deadline = Instant::now() + Duration::from_millis(config.host_timeout_ms);
                    let result = service.command(&request.command, deadline).await;
                    // Um comando sem resposta do host pode ter executado; encerrar impede repetir efeito incerto.
                    if let Err(ApiError::Unavailable | ApiError::HostTimeout) = result {
                        let _ = request.reply.send(Err(ApiError::Unavailable));
                        return Err(ApiError::Unavailable);
                    }
                    hooks.queued_closes.store(service.retries.len(), Ordering::Release);
                    let _ = request.reply.send(result);
                }
                admission = &mut accepting => {
                    accepting.set(admitter.admit());
                    let (token, config, commands, log, hooks, catalog, queue, approvals, organize, usage, inbox) = (token.clone(), config.clone(), commands.clone(), log.clone(), hooks.clone(), catalog.clone(), queue.clone(), approvals.clone(), organize.clone(), usage.clone(), inbox.clone());
                    let queue_failures = queue_failures.clone();
                    let authenticated = permits.clone();
                    connections.spawn(async move {
                        let mut method = "auth.hello";
                        connection(admission, port, token, config, commands, log, (authenticated, hooks, catalog, queue, approvals, organize, usage, inbox, queue_failures), &mut method)
                            .await
                            .map_err(|failure| (failure, method))
                    });
                }
                Some(ended) = connections.join_next(), if !connections.is_empty() => {
                    if let Ok(Err((failure, method))) = ended {
                        failures.record(failure, method);
                    }
                }
            }
        }
    }
}

async fn retry_io<T, F, Fut>(mut operation: F, delay_ms: u64, retry: &Gate) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::io::Result<T>>,
{
    loop {
        match operation().await {
            Ok(value) => return value,
            Err(_) => {
                eprintln!("ads-daemon: local accept failed; retrying");
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                retry.pass().await;
            }
        }
    }
}
async fn accept_retry(
    listener: &TcpListener,
    delay_ms: u64,
    hooks: &TestHooks,
) -> (TcpStream, std::net::SocketAddr) {
    retry_io(
        || async {
            if hooks
                .accept_faults
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted));
            }
            listener.accept().await
        },
        delay_ms,
        &hooks.accept_retry,
    )
    .await
}

/// The `result.halted` of `queue.get`.
fn halted((work, error): (Work, ApiError)) -> Option<CommandQueueGetResponseV3ResultHalted> {
    use CommandQueueGetResponseV3ResultHaltedStage as Stage;
    Some(CommandQueueGetResponseV3ResultHalted {
        stage: match work {
            Work::Recovery => Stage::Recovery,
            Work::Dispatch(_) => Stage::Dispatch,
        },
        code: CommandQueueGetResponseV3ResultHaltedCode::new(error.code()).ok()?,
    })
}

fn response(id: &Value, result: Result<bool, ApiError>) -> Value {
    match result {
        Ok(replayed) => {
            json!({"jsonrpc": "2.0", "id": id, "result": {"accepted": true, "replayed": replayed}})
        }
        Err(error) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": error.code(), "message": error.message()}})
        }
    }
}
fn queue_id(params: &Value) -> Result<ads_contracts::CommonIdV1, ApiError> {
    serde_json::from_value(params["queue_id"].clone()).map_err(|_| ApiError::Invalid)
}
const METHODS: [&str; 20] = [
    "auth.hello",
    "session.open",
    "session.write",
    "session.resize",
    "session.close",
    "events.subscribe",
    "harness.list",
    "queue.get",
    "queue.configured",
    "queue.create",
    "queue.add",
    "queue.start",
    "queue.stop",
    "approval.list",
    "approval.answer",
    "approval.close",
    "organize.plan",
    "organize.apply",
    "usage.get",
    "inbox.get",
];
/// The method as a fixed string; anything else a client sends is "unknown".
fn known_method(method: &Value) -> &'static str {
    METHODS
        .into_iter()
        .find(|known| method.as_str() == Some(known))
        .unwrap_or("unknown")
}
fn validate_command(value: Value) -> Result<Value, ApiError> {
    let method = value["method"].as_str().ok_or(ApiError::Invalid)?;
    if !METHODS.contains(&method) {
        return Err(ApiError::Method);
    }
    checked(&format!("urn:ads:command:{method}:1"), value)
}

fn consume_hello(hello: &mut Option<Value>) -> Result<Value, ApiError> {
    let mut value = hello.take().ok_or(ApiError::Invalid)?;
    let id = value["id"].take();
    if let Value::String(secret) = value["params"]["token"].take() {
        drop(Zeroizing::new(secret));
    }
    Ok(id)
}

/// What every connection shares: the authenticated slots, the hooks, the catalog and the owner controls.
type Shared = (
    Arc<Semaphore>,
    Arc<TestHooks>,
    Arc<Value>,
    Arc<dyn QueueControl>,
    Arc<dyn ApprovalControl>,
    Option<Arc<OrganizeService>>,
    Arc<dyn UsageSource>,
    Arc<dyn InboxSource>,
    QueueFailures,
);

// A assinatura do callback é definida pela biblioteca WebSocket.
#[allow(clippy::result_large_err, clippy::too_many_arguments)]
async fn connection(
    admission: Admission,
    port: u16,
    token: Arc<Token>,
    config: Arc<ApiConfig>,
    commands: mpsc::Sender<Request>,
    log: Arc<Mutex<EventLog>>,
    (authenticated, hooks, catalog, queue, approvals, organize, usage, inbox, queue_failures): Shared,
    method: &mut &'static str,
) -> Result<(), ConnectionError> {
    use tokio_tungstenite::tungstenite::handshake::server::{Request as HttpRequest, Response};
    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(config.max_message_bytes))
        .max_frame_size(Some(config.max_message_bytes));
    let Admission {
        stream,
        evicted,
        state,
        slot,
    } = admission;
    let endpoints = if config.desktop {
        Some((
            stream.peer_addr().map_err(|_| ApiError::Unavailable)?,
            stream.local_addr().map_err(|_| ApiError::Unavailable)?,
        ))
    } else {
        None
    };
    let deadline = Instant::now() + Duration::from_millis(config.auth_timeout_ms);
    let upgrade = async {
        let ws = timeout_at(
            deadline,
            tokio_tungstenite::accept_hdr_async_with_config(
                stream,
                |request: &HttpRequest, mut response: Response| {
                    // A troca para UPGRADED acontece antes de o 101 sair: depois dele a conexão não pode ser expulsa.
                    if permits_upgrade(
                        request,
                        port,
                        (!config.desktop).then_some(config.allowed_origins.as_slice()),
                    ) && state
                        .compare_exchange(
                            BEFORE_UPGRADE,
                            UPGRADED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        if let Some((client, server)) = endpoints {
                            let nonce = &request.headers()["sec-websocket-key"];
                            let proof = token.desktop_proof(nonce.as_bytes(), client, server);
                            response.headers_mut().insert(
                                ads_contracts::desktop_proof::HEADER,
                                proof.parse().expect("base64url header"),
                            );
                        }
                        Ok(response)
                    } else {
                        Err(tokio_tungstenite::tungstenite::http::Response::builder()
                            .status(403)
                            .body(None)
                            .expect("static response"))
                    }
                },
                Some(ws_config),
            ),
        )
        .await
        .map_err(|_| ApiError::Unavailable)?
        .map_err(|_| ApiError::Invalid)?;
        // O 101 já saiu, mas a expulsão ainda é ouvida até aqui: a troca de estado no callback é o que protege.
        hooks.after_upgrade.pass().await;
        Ok::<_, ApiError>(ws)
    };
    // Só a fase antes do upgrade pode ser expulsa; quem perder a disputa pela troca de estado sai.
    let mut ws = tokio::select! {
        biased;
        _ = evicted => {
            hooks.evicted_exit.pass().await;
            return Err(ApiError::Capacity.into());
        }
        result = upgrade => result?,
    };
    let hello = async {
        let first = timeout_at(deadline, ws.next()).await;
        let hello = match first {
            Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| validate_command(v).ok()),
            _ => None,
        };
        let session = hello
            .as_ref()
            .filter(|v| v["method"] == "auth.hello" && v["params"]["_meta"]["origin"] == "local")
            .and_then(|v| v["params"]["token"].as_str())
            .and_then(|s| token.open_session(s));
        let Some(session) = session else {
            let _ = timeout(
                Duration::from_millis(config.send_timeout_ms),
                ws.close(None),
            )
            .await;
            return Err(ApiError::Invalid);
        };
        Ok::<_, ApiError>((hello, Arc::new(session)))
    };
    let (mut hello, session) = hello.await?;
    let id = consume_hello(&mut hello)?;
    let _authenticated = authenticated
        .try_acquire_owned()
        .map_err(|_| ApiError::Capacity)?;
    drop(slot);
    send(&mut ws, response(&id, Ok(false)), &config).await?;
    let mut changed = log.lock().await.watch();
    // Por stream: cursor, ids das assinaturas e a encarnação assinada.
    let mut subscriptions = HashMap::<String, (u64, Vec<Value>, Arc<Stream>)>::new();
    loop {
        let message = tokio::select! {
            message = ws.next() => Some(message),
            result = changed.changed() => { result.map_err(|_| ApiError::Unavailable)?; None }
        };
        if let Some(message) = message {
            *method = "unknown";
            let value = match message {
                Some(Ok(Message::Text(text))) => {
                    serde_json::from_str::<Value>(&text).map_err(|_| ApiError::Invalid)?
                }
                Some(Ok(Message::Ping(bytes))) => {
                    timeout(
                        Duration::from_millis(config.send_timeout_ms),
                        ws.send(Message::Pong(bytes)),
                    )
                    .await
                    .map_err(|_| ApiError::Unavailable)?
                    .map_err(|_| ApiError::Unavailable)?;
                    continue;
                }
                Some(Ok(Message::Pong(_))) => continue,
                _ => return Ok(()),
            };
            *method = known_method(&value["method"]);
            let id = value["id"].clone();
            checked(ULID_CONTRACT, id.clone())
                .map_err(|error| ConnectionError::refused(error, ULID_CONTRACT))?;
            match validate_command(value) {
                Err(error) => send(&mut ws, response(&id, Err(error)), &config).await?,
                Ok(command) => {
                    if command["method"] == "auth.hello" {
                        return Err(ApiError::Invalid.into());
                    }
                    if command["method"] == "harness.list" {
                        // Só leitura: fora da cache de idempotência, que guardaria só `replayed`.
                        let reply = if command["params"]["_meta"]["origin"] == "local" {
                            json!({"jsonrpc": "2.0", "id": id, "result": *catalog})
                        } else {
                            response(&id, Err(ApiError::Remote))
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    if command["method"] == "usage.get" {
                        // Só leitura, como harness.list: fora da cache de idempotência, origem conferida aqui.
                        let result = if command["params"]["_meta"]["origin"] == "local" {
                            let (usage, id) = (usage.clone(), id.clone());
                            tokio::task::spawn_blocking(move || {
                                usage
                                    .snapshot()
                                    .result()
                                    .map(|result| json!({"jsonrpc": "2.0", "id": id, "result": result}))
                                    .and_then(|reply| ads_contracts::reencode("urn:ads:command:usage.get.response:1", reply))
                                    .and_then(Result::ok)
                                    .ok_or(ApiError::UsageInvalid)
                            })
                            .await
                            .unwrap_or(Err(ApiError::Storage))
                        } else {
                            Err(ApiError::Remote)
                        };
                        let reply = match result {
                            Ok(reply) => reply,
                            Err(error) => response(&id, Err(error)),
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    if command["method"] == "inbox.get" {
                        // Só leitura, como usage.get: sem contagem que valha, a resposta é null, não um erro.
                        let result = if command["params"]["_meta"]["origin"] == "local" {
                            let inbox = inbox.clone();
                            tokio::task::spawn_blocking(move || inbox.counts())
                                .await
                                .map_err(|_| ApiError::Storage)
                        } else {
                            Err(ApiError::Remote)
                        };
                        let reply = match result {
                            Ok(counts) => {
                                json!({"jsonrpc": "2.0", "id": id, "result": {"counts": counts}})
                            }
                            Err(error) => response(&id, Err(error)),
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    if command["method"] == "queue.get" {
                        // Só leitura, como harness.list; a origem é conferida aqui porque não passa pelo serviço.
                        let queue_id = command["params"]["queue_id"].clone();
                        let result = if command["params"]["_meta"]["origin"] == "local" {
                            match serde_json::from_value(queue_id) {
                                Ok(id) => {
                                    let (queue, session) = (queue.clone(), session.clone());
                                    let asked: CommonIdV1 = id;
                                    let queue_id = asked.clone();
                                    tokio::task::spawn_blocking(move || {
                                        queue.get(&session, &queue_id)
                                    })
                                    .await
                                    .unwrap_or(Err(ApiError::Storage))
                                    .map(|mut result| {
                                        result.halted =
                                            queue_failures.halted(&asked).and_then(halted);
                                        result
                                    })
                                }
                                Err(_) => Err(ApiError::Invalid),
                            }
                        } else {
                            Err(ApiError::Remote)
                        };
                        let reply = match result {
                            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                            Err(error) => response(&id, Err(error)),
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    if command["method"] == "queue.configured" {
                        // Só leitura, como queue.get: fora da cache de idempotência, origem conferida aqui.
                        let result = if command["params"]["_meta"]["origin"] == "local" {
                            // Fora do runtime async: a consulta pode tocar o armazenamento da fila.
                            let (queue, session) = (queue.clone(), session.clone());
                            tokio::task::spawn_blocking(move || queue.configured(&session))
                                .await
                                .unwrap_or(Err(ApiError::Storage))
                        } else {
                            Err(ApiError::Remote)
                        };
                        let reply = match result {
                            Ok(queue_id) => {
                                json!({"jsonrpc": "2.0", "id": id, "result": {"queue_id": queue_id}})
                            }
                            Err(error) => response(&id, Err(error)),
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    if command["method"] == "approval.list" {
                        // Só leitura, como queue.get: fora da cache de idempotência, origem conferida aqui.
                        let pending = if command["params"]["_meta"]["origin"] == "local" {
                            let (approvals, session) = (approvals.clone(), session.clone());
                            tokio::task::spawn_blocking(move || approvals.pending(&session))
                                .await
                                .unwrap_or(Err(ApiError::Storage))
                        } else {
                            Err(ApiError::Remote)
                        };
                        let reply = match pending {
                            Ok(page) => {
                                json!({"jsonrpc": "2.0", "id": id, "result": {"approvals": page.approvals, "more": page.more, "unreadable": page.unreadable}})
                            }
                            Err(error) => response(&id, Err(error)),
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    if let Some(method @ ("organize.plan" | "organize.apply")) =
                        command["method"].as_str()
                    {
                        // Fora da cache de idempotência: a resposta traz o resultado, não só `replayed`;
                        // repetir uma aplicação é recusado porque a pasta mudou. Origem conferida aqui.
                        let outcome =
                            match (&organize, command["params"]["_meta"]["origin"] == "local") {
                                (_, false) => Err(Refusal::from(ApiError::Remote)),
                                (None, _) => Err(Refusal::from(ApiError::Method)),
                                (Some(organize), true) => {
                                    let (organize, params, apply) = (
                                        organize.clone(),
                                        command["params"].clone(),
                                        method == "organize.apply",
                                    );
                                    tokio::task::spawn_blocking(move || {
                                        organize.rpc(apply, &params)
                                    })
                                    .await
                                    .unwrap_or(Err(Refusal::from(ApiError::Unavailable)))
                                }
                            };
                        let reply = match outcome {
                            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                            Err(refusal) => refusal.response(&id),
                        };
                        send(&mut ws, reply, &config).await?;
                        continue;
                    }
                    let subscribe = command["method"] == "events.subscribe";
                    let stream = command["params"]["stream"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    // Ids de uma encarnação já terminada saem na próxima entrega e não contam.
                    let ids = subscriptions
                        .values()
                        .filter(|s| !s.2.ended())
                        .map(|s| s.1.len())
                        .sum::<usize>();
                    if subscribe
                        && ((!subscriptions.contains_key(&stream)
                            && subscriptions.len() >= config.max_sessions)
                            || ids
                                >= config
                                    .subscription_ids_per_stream
                                    .saturating_mul(config.max_sessions))
                    {
                        send(&mut ws, response(&id, Err(ApiError::Capacity)), &config).await?;
                        continue;
                    }
                    let after = command["params"]["after_seq"].as_u64().unwrap_or(0);
                    let (reply, answer) = oneshot::channel();
                    commands
                        .send(Request {
                            command,
                            session: session.clone(),
                            reply,
                        })
                        .await
                        .map_err(|_| ApiError::Unavailable)?;
                    hooks.queued_commands.fetch_add(1, Ordering::AcqRel);
                    let outcome = answer.await.map_err(|_| ApiError::Unavailable)?;
                    let replayed = outcome.as_ref().map(|r| r.replayed).map_err(|e| *e);
                    if subscribe
                        && let Ok(Reply {
                            stream: Some(handle),
                            ..
                        }) = &outcome
                        && let Some((cursor, mut ids, current)) = subscriptions.remove(&stream)
                    {
                        if Arc::ptr_eq(&current, handle) {
                            // A mesma encarnação de novo: um cursor só, e o resultado final vai a cada id.
                            if !ids.contains(&id) {
                                ids.push(id.clone());
                            }
                            subscriptions.insert(stream.clone(), (cursor.min(after), ids, current));
                        } else {
                            // A encarnação anterior já terminou: o fim dela sai antes da confirmação da nova.
                            let error = match current.poll(cursor) {
                                Poll::End(error) | Poll::Fatal(error) => error,
                                Poll::Events(_) | Poll::Wait => ApiError::Replay,
                            };
                            for old in &ids {
                                send(&mut ws, response(old, Err(error)), &config).await?;
                            }
                        }
                    }
                    send(&mut ws, response(&id, replayed), &config).await?;
                    if subscribe
                        && let Ok(Reply {
                            stream: Some(handle),
                            ..
                        }) = outcome
                        && !subscriptions.contains_key(&stream)
                    {
                        subscriptions.insert(stream, (after, vec![id], handle));
                    }
                }
            }
        }
        if !subscriptions.is_empty() {
            hooks.before_delivery.pass().await;
        }
        if !subscriptions.is_empty() {
            *method = "events.subscribe";
        }
        let mut finished = Vec::new();
        for (name, (after, subscription_ids, stream)) in &mut subscriptions {
            let events = match stream.poll(*after) {
                // Fechamento automático em curso: a entrega espera o resultado final.
                Poll::Wait => continue,
                // Encarnação podada, removida ou com o fechamento resolvido: termina só esta assinatura.
                Poll::End(error) => {
                    for subscription_id in subscription_ids.iter() {
                        send(&mut ws, response(subscription_id, Err(error)), &config).await?;
                    }
                    finished.push(name.clone());
                    continue;
                }
                Poll::Events(events) => events,
                Poll::Fatal(error) => {
                    for subscription_id in subscription_ids.iter() {
                        send(&mut ws, response(subscription_id, Err(error)), &config).await?;
                    }
                    let _ = timeout(
                        Duration::from_millis(config.send_timeout_ms),
                        ws.close(None),
                    )
                    .await;
                    return Err(error.into());
                }
            };
            deliver(&mut ws, events, after, stream, &config).await?;
        }
        for name in finished {
            subscriptions.remove(&name);
        }
    }
}

/// Envia um lote em ordem; uma invalidação no meio dele suspende o resto e o cursor fica no último quadro enviado.
async fn deliver<S>(
    ws: &mut S,
    events: Vec<Value>,
    after: &mut u64,
    stream: &Stream,
    config: &ApiConfig,
) -> Result<(), ConnectionError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    for event in events {
        if !stream.deliverable() {
            break;
        }
        *after = event["seq"].as_u64().ok_or(ApiError::Unavailable)?;
        send(ws, event, config).await?;
    }
    Ok(())
}

async fn send<S>(ws: &mut S, value: Value, config: &ApiConfig) -> Result<(), ConnectionError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let value = checked(SERVER_MESSAGE_CONTRACT, value)
        .map_err(|error| ConnectionError::refused(error, SERVER_MESSAGE_CONTRACT))?;
    timeout(
        Duration::from_millis(config.send_timeout_ms),
        ws.send(Message::Text(value.to_string().into())),
    )
    .await
    .map_err(|_| ApiError::Unavailable)?
    .map_err(|_| ApiError::Unavailable.into())
}

mod failures;
mod inbox;
mod queue_failure;
mod queue_text;
mod usage;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{authenticate, fake_service};
