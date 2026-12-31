//! Owner control of the task queue for the local API: the state in memory and the `queue/<id>`
//! stream of the anchored audit log.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use ads_contracts::{
    CommandQueueAddV1Params, CommandQueueGetResponseV3Result, CommandQueueGetResponseV3ResultTasks,
    CommandQueueGetResponseV3ResultTasksItem, CommandQueueGetResponseV3ResultTasksItemFailure,
    CommandQueueGetResponseV3ResultTasksItemFields, CommonIdV1, CommonQueuePolicyV1,
    CommonQueueTaskStateV1, CommonTimestampV1, EventEnvelopeV1,
    EventQueueTaskStateChangedV2DataFailure, RecordQueueTaskV3, RecordQueueTaskV3Attempts,
    RecordTaskQueueV1, RecordTaskQueueV1State, RecordTaskQueueV1Version,
};
use ads_core::queue::{
    AdmissionRefusal, DEFAULT_POLICY, HostProcess, ManualTaskAdmission, ManualTaskRefusal,
    ManualTaskRequest, QueuePolicy, QueueRefusal, QueueStateEvent, QueueStreamEvent, ReplayedQueue,
    RunningAfterRestart, TaskListLimit, admit_manual_task, change_local_queue_state, list_tasks,
    new_local_stopped, next_dispatchable_task, replay_queue, restore_running_task, restore_stopped,
    runner_task_change,
};
use ads_storage::{EventLog, StorageError, queue::queue_stream};
use serde_json::{Value, json};

use crate::api::{ApiError, checked};
use crate::auth::LocalSession;
use crate::events::{new_id, now_ts};

use RecordTaskQueueV1State::{Enabled, Stopped};

/// How the session of a queue task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskOutcome {
    Succeeded,
    Failed,
    /// The task text did not reach its session whole.
    TextNotSent,
}

/// What the local API asks of the queue. Each call takes the proof that the connection passed
/// the token check; the owner and the device come from the implementation, never the request.
pub trait QueueControl: Send + Sync + 'static {
    /// The id of the queue this core serves, created or not.
    fn configured(&self, _: &LocalSession) -> Result<CommonIdV1, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    /// The same id for the daemon's own logs, which have no connection.
    fn served_id(&self) -> Option<CommonIdV1> {
        None
    }
    fn create(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    /// Records a manual task in the queue stream, stopped or enabled, and opens no session.
    /// Returns whether this call wrote it; a repeated request writes nothing. `cause` is the
    /// command id.
    fn add(
        &self,
        _: &LocalSession,
        _: &CommandQueueAddV1Params,
        _: &str,
    ) -> Result<bool, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    fn state(
        &self,
        session: &LocalSession,
        queue_id: &CommonIdV1,
    ) -> Result<RecordTaskQueueV1State, ApiError>;
    fn get(
        &self,
        session: &LocalSession,
        queue_id: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError>;
    /// Records `queue.enabled` and only then admits tasks. `cause` is the command id.
    fn start(
        &self,
        session: &LocalSession,
        queue_id: &CommonIdV1,
        cause: &str,
    ) -> Result<(), ApiError>;
    /// Always leaves the queue stopped, stopping it before the event is written. Returns whether
    /// this call stopped it; an already stopped queue gets no event.
    fn stop(
        &self,
        session: &LocalSession,
        queue_id: &CommonIdV1,
        cause: &str,
    ) -> Result<bool, ApiError>;
    /// Task runner start: when the queue is enabled and no task runs, moves the oldest queued
    /// task to `running` in the queue stream and returns it. The change is made under the lock of
    /// the queue, so a task is handed out once; `None` when nothing may start.
    fn dispatch_next(&self, _: &CommonIdV1) -> Result<Option<RecordQueueTaskV3>, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    /// Whether the queue is enabled: a task already handed out whose session the host had no room
    /// for opens later only while it is.
    fn is_enabled(&self, _: &CommonIdV1) -> Result<bool, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    /// Task runner end: moves the running `task_id` to `review` when it succeeded, else to
    /// `failed`, with the reason when there is one. Returns whether this call wrote the change; a
    /// task that is not running gets none.
    fn finish_task(
        &self,
        _: &CommonIdV1,
        _: &CommonIdV1,
        _: TaskOutcome,
    ) -> Result<bool, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    /// Tasks of the queue stream that are `running` or had an attempt. On daemon start they come
    /// from a previous run.
    fn started_tasks(&self) -> Result<Vec<RecordQueueTaskV3>, ApiError> {
        Ok(Vec::new())
    }
    /// The recorded session id of the last attempt of each task, by task id. A task whose record
    /// has none is left out.
    fn session_ids(&self) -> Result<HashMap<CommonIdV1, CommonIdV1>, ApiError> {
        Ok(HashMap::new())
    }
    /// Daemon start: how long the terminal host may stay silent about the session of a task before
    /// the task is given up, from the policy of the queue.
    fn host_confirm(&self) -> Result<Duration, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    /// Daemon start: decides a task left `running` from what the terminal host says of its
    /// session, and records the change, if any.
    fn restore_task(
        &self,
        _: &CommonIdV1,
        _: &CommonIdV1,
        _: HostProcess,
    ) -> Result<RunningAfterRestart, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
}

/// Starts the id of every session the queue opens, and of no other session.
pub(crate) const QUEUE_SESSION_PREFIX: &str = "queue:";

/// The session of an attempt is named after the event that starts it: that id is random and in the
/// stream before the host is asked for the session. The last start of a task decides, and version 1
/// of the event names no session.
fn recorded_sessions(
    events: &[QueueStreamEvent],
) -> Result<HashMap<CommonIdV1, CommonIdV1>, ApiError> {
    let mut sessions = HashMap::new();
    for event in events {
        match event {
            QueueStreamEvent::TaskStateChangedV2(start)
                if start.data.to == CommonQueueTaskStateV1::Running =>
            {
                let id = format!("{QUEUE_SESSION_PREFIX}{}", start.id.as_str());
                let id = CommonIdV1::new(id).map_err(|_| ApiError::Storage)?;
                sessions.insert(start.data.task_id.clone(), id);
            }
            QueueStreamEvent::TaskStateChanged(start)
                if start.data.to == CommonQueueTaskStateV1::Running =>
            {
                sessions.remove(&start.data.task_id);
            }
            _ => {}
        }
    }
    Ok(sessions)
}

/// The recorded policy, or the bundled one for a queue created before any was recorded.
fn restart_policy(recorded: Option<QueuePolicy>) -> Result<QueuePolicy, ApiError> {
    recorded.map_or_else(
        || toml::from_str(DEFAULT_POLICY).map_err(|_| ApiError::Storage),
        Ok,
    )
}

/// The tasks `queue.get` shows, with the recorded reason of each failure.
fn listed_tasks(
    queue: &ReplayedQueue,
    limit: TaskListLimit,
) -> Result<(CommandQueueGetResponseV3ResultTasks, bool), ApiError> {
    let (tasks, more) = list_tasks(queue, limit);
    let tasks = tasks
        .into_iter()
        .map(|task| {
            CommandQueueGetResponseV3ResultTasksItem::new(
                CommandQueueGetResponseV3ResultTasksItemFields {
                    id: task.id.clone(),
                    title: task.title.clone(),
                    workspace_alias: task.workspace_alias.clone(),
                    tool: task.tool.clone(),
                    state: task.state,
                    failure: queue.failures.get(&task.id).map(|failure| match failure {
                        EventQueueTaskStateChangedV2DataFailure::TaskTextNotSent => {
                            CommandQueueGetResponseV3ResultTasksItemFailure::TaskTextNotSent
                        }
                    }),
                },
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(CommandQueueGetResponseV3ResultTasks::new)
        .map_err(|_| ApiError::Storage)?;
    Ok((tasks, more))
}

/// No queue bound to the audit log: every queue command is refused.
pub struct DisabledQueue;
impl QueueControl for DisabledQueue {
    fn get(
        &self,
        _: &LocalSession,
        _: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }

    fn state(&self, _: &LocalSession, _: &CommonIdV1) -> Result<RecordTaskQueueV1State, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    fn start(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
    fn stop(&self, _: &LocalSession, _: &CommonIdV1, _: &str) -> Result<bool, ApiError> {
        Err(ApiError::QueueNotConfigured)
    }
}

/// The owner of the queue and the device id the local interface acts as, from the core's own
/// configuration. Plain data: creating and acting on the queue still take a [`LocalSession`].
#[derive(Debug, Clone)]
pub struct QueueOwner {
    pub owner_id: CommonIdV1,
    pub device_id: CommonIdV1,
}

/// Why a queue stream could not be bound.
#[derive(Debug)]
pub enum QueueOpenError {
    Storage(StorageError),
    /// The stream was created by another owner.
    ForeignOwner,
    /// The stream does not start with `queue.created` or holds a type this core does not read.
    Unreadable,
    /// An event could not be built against its contract.
    Contract,
    /// This process already holds the queue; share that handle instead.
    AlreadyOpen,
    AlreadyCreated,
    /// The stream is empty and the caller gave no session proof to create the queue.
    NotCreated,
}
impl From<StorageError> for QueueOpenError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

/// Queues held by this process. Two handles would keep two states for one stream.
fn held() -> MutexGuard<'static, HashSet<String>> {
    static HELD: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    HELD.get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// One queue of the local owner, persisted in the anchored log. At most one per queue id lives
/// in a process at a time.
pub struct LoggedQueue {
    inner: Mutex<Inner>,
}
struct Inner {
    log: Arc<Mutex<EventLog>>,
    busy_timeout: std::time::Duration,
    record: RecordTaskQueueV1,
    owner: QueueOwner,
    /// Most tasks `queue.get` lists.
    task_list_limit: TaskListLimit,
    /// Id of the stop command whose event could not be written; the event is written later
    /// with this cause, before any other change by this process.
    pending_stop: Option<String>,
}

impl Drop for LoggedQueue {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        held().remove(inner.record.id.as_str());
    }
}

enum Opening<'a> {
    Bind(std::time::Duration),
    Open(&'a QueuePolicy),
    Create {
        policy: &'a QueuePolicy,
        cause: &'a str,
        timeout: std::time::Duration,
    },
}

impl LoggedQueue {
    /// Binds a queue whose stream already exists, restoring it stopped and recording the restart
    /// when the log last said enabled. An empty stream is refused with `NotCreated` and nothing is
    /// written: creating the queue is an owner act and takes a [`LocalSession`].
    /// Supply the log's configured busy timeout to bound the initial lock wait.
    pub fn bind(
        log: Arc<Mutex<EventLog>>,
        queue_id: CommonIdV1,
        owner: QueueOwner,
        busy_timeout: std::time::Duration,
    ) -> Result<Self, QueueOpenError> {
        Self::acquire(log, queue_id, owner, Opening::Bind(busy_timeout))
    }

    /// Like [`Self::open_with_policy`], with the bundled policy for a new queue.
    ///
    /// Creating a queue as the owner's device takes the session proof, so this does not compile:
    ///
    /// ```compile_fail
    /// use ads_contracts::CommonIdV1;
    /// use ads_daemon::queue::{LoggedQueue, QueueOwner};
    /// fn create(log: std::sync::Arc<std::sync::Mutex<ads_storage::EventLog>>, id: CommonIdV1, owner: QueueOwner) {
    ///     let _ = LoggedQueue::open(log, id, owner);
    /// }
    /// ```
    ///
    /// The same call with the proof compiles:
    ///
    /// ```
    /// use ads_contracts::CommonIdV1;
    /// use ads_daemon::{auth::LocalSession, queue::{LoggedQueue, QueueOwner}};
    /// fn create(s: &LocalSession, log: std::sync::Arc<std::sync::Mutex<ads_storage::EventLog>>, id: CommonIdV1, owner: QueueOwner) {
    ///     let _ = LoggedQueue::open(s, log, id, owner);
    /// }
    /// ```
    pub fn open(
        session: &LocalSession,
        log: Arc<Mutex<EventLog>>,
        queue_id: CommonIdV1,
        owner: QueueOwner,
    ) -> Result<Self, QueueOpenError> {
        let policy = toml::from_str(DEFAULT_POLICY).expect("bundled queue policy is valid");
        Self::open_with_policy(session, log, queue_id, owner, &policy)
    }

    /// Binds the queue, creating it stopped with `initial_policy` when its stream is empty. The
    /// creation is recorded as an act of the owner's device, so it takes the same session proof
    /// as starting and stopping the queue.
    ///
    /// ```compile_fail
    /// use ads_contracts::CommonIdV1;
    /// use ads_core::queue::QueuePolicy;
    /// use ads_daemon::queue::{LoggedQueue, QueueOwner};
    /// fn create(log: std::sync::Arc<std::sync::Mutex<ads_storage::EventLog>>, id: CommonIdV1, owner: QueueOwner, p: &QueuePolicy) {
    ///     let _ = LoggedQueue::open_with_policy(log, id, owner, p);
    /// }
    /// ```
    ///
    /// ```
    /// use ads_contracts::CommonIdV1;
    /// use ads_core::queue::QueuePolicy;
    /// use ads_daemon::{auth::LocalSession, queue::{LoggedQueue, QueueOwner}};
    /// fn create(
    ///     s: &LocalSession,
    ///     log: std::sync::Arc<std::sync::Mutex<ads_storage::EventLog>>,
    ///     id: CommonIdV1,
    ///     owner: QueueOwner,
    ///     p: &QueuePolicy,
    /// ) {
    ///     let _ = LoggedQueue::open_with_policy(s, log, id, owner, p);
    /// }
    /// ```
    pub fn open_with_policy(
        _: &LocalSession,
        log: Arc<Mutex<EventLog>>,
        queue_id: CommonIdV1,
        owner: QueueOwner,
        initial_policy: &QueuePolicy,
    ) -> Result<Self, QueueOpenError> {
        Self::acquire(log, queue_id, owner, Opening::Open(initial_policy))
    }

    fn acquire(
        log: Arc<Mutex<EventLog>>,
        queue_id: CommonIdV1,
        owner: QueueOwner,
        opening: Opening<'_>,
    ) -> Result<Self, QueueOpenError> {
        if !held().insert(queue_id.as_str().to_owned()) {
            return Err(QueueOpenError::AlreadyOpen);
        }
        let release = |error| {
            held().remove(queue_id.as_str());
            error
        };
        let inner = Inner {
            record: RecordTaskQueueV1 {
                version: RecordTaskQueueV1Version,
                id: queue_id.clone(),
                owner_id: owner.owner_id.clone(),
                state: Stopped,
            },
            log,
            busy_timeout: std::time::Duration::ZERO,
            owner,
            task_list_limit: match &opening {
                Opening::Open(policy) | Opening::Create { policy, .. } => policy.task_list_limit,
                Opening::Bind(_) => TaskListLimit::default(),
            },
            pending_stop: None,
        };
        let inner = Self::restore(inner, opening).map_err(release)?;
        Ok(Self {
            inner: Mutex::new(inner),
        })
    }

    fn restore(mut inner: Inner, opening: Opening<'_>) -> Result<Inner, QueueOpenError> {
        let stored = {
            let log = match opening {
                Opening::Bind(timeout) | Opening::Create { timeout, .. } => {
                    crate::audit::lock_with_timeout(&inner.log, timeout)?
                }
                Opening::Open(_) => inner.log.lock().map_err(|_| StorageError::Unavailable)?,
            };
            inner.busy_timeout = std::time::Duration::from_millis(log.busy_timeout_ms().into());
            log.read_queue(&inner.record.id)?
        };
        if stored.is_empty() {
            let (initial_policy, cause) = match opening {
                Opening::Bind(_) => return Err(QueueOpenError::NotCreated),
                Opening::Open(policy) => (policy, None),
                Opening::Create { policy, cause, .. } => (policy, Some(cause)),
            };
            let (record, created) = new_local_stopped(
                inner.record.id.clone(),
                &inner.owner.owner_id,
                initial_policy,
            );
            let data = serde_json::to_value(created).map_err(|_| QueueOpenError::Contract)?;
            inner.append_at(Some(1), "created:2", true, data, cause)?;
            inner.record = record;
            return Ok(inner);
        }
        if matches!(opening, Opening::Create { .. }) {
            return Err(QueueOpenError::AlreadyCreated);
        }
        let mut last = None;
        for (index, stored) in stored.iter().enumerate() {
            match QueueStreamEvent::from_envelope(&stored.event) {
                Ok(QueueStreamEvent::Created(created)) if index == 0 => {
                    if created.data.owner_id != inner.record.owner_id {
                        return Err(QueueOpenError::ForeignOwner);
                    }
                }
                Ok(QueueStreamEvent::CreatedV2(created)) if index == 0 => {
                    if created.data.owner_id != inner.record.owner_id {
                        return Err(QueueOpenError::ForeignOwner);
                    }
                }
                Ok(QueueStreamEvent::Created(_) | QueueStreamEvent::CreatedV2(_)) | Err(_) => {
                    return Err(QueueOpenError::Unreadable);
                }
                _ if index == 0 => return Err(QueueOpenError::Unreadable),
                Ok(QueueStreamEvent::Enabled(_)) => last = Some(Enabled),
                Ok(QueueStreamEvent::Stopped(_)) => last = Some(Stopped),
                Ok(_) => {}
            }
        }
        let (record, stop) = restore_stopped(inner.record.clone(), last);
        inner.record = record;
        if let Some(data) = stop {
            let data = serde_json::to_value(data).map_err(|_| QueueOpenError::Contract)?;
            inner.append("stopped:1", false, data, None)?;
        }
        Ok(inner)
    }

    fn lock(&self, queue_id: &CommonIdV1) -> Result<MutexGuard<'_, Inner>, ApiError> {
        // A panic while holding the lock leaves the state readable; stopping must still work.
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.record.id != *queue_id {
            return Err(ApiError::QueueNotFound);
        }
        Ok(inner)
    }
}

impl Inner {
    fn recorded_policy(
        &self,
        events: &[QueueStreamEvent],
    ) -> Result<Option<CommonQueuePolicyV1>, ApiError> {
        for event in events.iter().rev() {
            match event {
                QueueStreamEvent::PolicyChanged(changed) => {
                    if changed.data.owner_id != self.record.owner_id {
                        return Err(ApiError::Storage);
                    }
                    return Ok(Some(changed.data.policy.clone()));
                }
                QueueStreamEvent::CreatedV2(created) => {
                    return Ok(Some(created.data.policy.clone()));
                }
                QueueStreamEvent::Created(_) => return Ok(None),
                _ => {}
            }
        }
        Err(ApiError::Storage)
    }

    /// Appends at the next `seq` of the queue stream; the storage refuses a stale one.
    fn append(
        &mut self,
        kind: &str,
        by_device: bool,
        data: Value,
        cause: Option<&str>,
    ) -> Result<(), QueueOpenError> {
        self.append_at(None, kind, by_device, data, cause)
    }

    fn read_stream(&self) -> Result<Vec<QueueStreamEvent>, ApiError> {
        let stored = crate::audit::lock_with_timeout(&self.log, self.busy_timeout)
            .and_then(|log| log.read_queue(&self.record.id))
            .map_err(ApiError::from_storage)?;
        stored
            .iter()
            .map(|stored| QueueStreamEvent::from_envelope(&stored.event))
            .collect::<Result<_, _>>()
            .map_err(|_| ApiError::Storage)
    }

    fn replay(&self) -> Result<ReplayedQueue, ApiError> {
        self.replay_events(&self.read_stream()?)
    }

    fn replay_events(&self, events: &[QueueStreamEvent]) -> Result<ReplayedQueue, ApiError> {
        let (device, owner) = (&self.owner.device_id, &self.owner.owner_id);
        replay_queue(events.iter().map(QueueStreamEvent::as_log), |id, _| {
            (id == device).then(|| owner.clone())
        })
        .map_err(|_| ApiError::Storage)
    }

    /// The runner is the daemon itself, so the change carries the daemon actor and no channel.
    fn append_task_change(
        &mut self,
        change: ads_contracts::EventQueueTaskStateChangedV2Data,
    ) -> Result<(), ApiError> {
        let data = serde_json::to_value(change).map_err(|_| ApiError::Storage)?;
        self.append("task_state_changed:2", false, data, None)
            .map_err(|error| match error {
                QueueOpenError::Storage(error) => ApiError::from_storage(error),
                _ => ApiError::Storage,
            })
    }

    /// Decides and writes under the one lock of the queue: the candidate is checked with the
    /// `seq` and the `ts` it is appended with, and the storage refuses a stale `seq`.
    fn add_task(&mut self, add: &CommandQueueAddV1Params, cause: &str) -> Result<bool, ApiError> {
        self.settle_stop()?;
        let log = self.read_stream()?;
        let now = now_ts()?;
        let now_stamp = CommonTimestampV1::new(now.clone()).map_err(|_| ApiError::Storage)?;
        let task_id = CommonIdV1::new(new_id()?).map_err(|_| ApiError::Storage)?;
        let request_id =
            CommonIdV1::new(add.meta.idempotency_key.as_str()).map_err(|_| ApiError::Invalid)?;
        let request = ManualTaskRequest {
            queue: &self.record,
            owner_id: &self.owner.owner_id,
            device_id: &self.owner.device_id,
            request_id: &request_id,
            task_id: &task_id,
            workspace_alias: &add.workspace_alias,
            title: &add.title,
            tool: &add.tool,
        };
        match admit_manual_task(&log, &request, &now_stamp).map_err(refused)? {
            ManualTaskAdmission::Repeated => Ok(false),
            ManualTaskAdmission::Created { seq, data } => {
                let data = serde_json::to_value(data).map_err(|_| ApiError::Storage)?;
                self.append_stamped(
                    Some(seq),
                    "task_created:4",
                    true,
                    data,
                    Some(cause),
                    Some(now),
                )
                .map_err(|error| match error {
                    QueueOpenError::Storage(error) => ApiError::from_storage(error),
                    _ => ApiError::Storage,
                })?;
                Ok(true)
            }
        }
    }

    fn append_at(
        &mut self,
        seq: Option<u64>,
        kind: &str,
        by_device: bool,
        data: Value,
        cause: Option<&str>,
    ) -> Result<(), QueueOpenError> {
        self.append_stamped(seq, kind, by_device, data, cause, None)
    }

    fn append_stamped(
        &mut self,
        seq: Option<u64>,
        kind: &str,
        by_device: bool,
        data: Value,
        cause: Option<&str>,
        ts: Option<String>,
    ) -> Result<(), QueueOpenError> {
        let stream = queue_stream(&self.record.id);
        let actor = if by_device {
            json!({"kind": "device", "id": self.owner.device_id})
        } else {
            json!({"kind": "daemon", "id": "core"})
        };
        let schema = format!("urn:ads:event:queue.{kind}");
        let mut log = crate::audit::lock_with_timeout(&self.log, self.busy_timeout)?;
        let seq = match seq {
            Some(seq) => seq,
            None => log.head(&stream)? + 1,
        };
        let value = json!({
            "id": new_id().map_err(|_| QueueOpenError::Contract)?, "type": schema,
            "ts": match ts { Some(ts) => ts, None => now_ts().map_err(|_| QueueOpenError::Contract)? },
            "stream": stream.as_str(),
            "seq": seq, "actor": actor, "cause": cause, "data_class": "internal", "data": data
        });
        let value = checked(&schema, value).map_err(|_| QueueOpenError::Contract)?;
        let event: EventEnvelopeV1 =
            serde_json::from_value(value).map_err(|_| QueueOpenError::Contract)?;
        log.append(&event)?;
        Ok(())
    }

    fn change(
        &self,
        next: RecordTaskQueueV1State,
    ) -> Result<(RecordTaskQueueV1, QueueStateEvent), QueueRefusal> {
        change_local_queue_state(&self.record, &self.owner.owner_id, next)
    }

    fn append_change(&mut self, event: QueueStateEvent, cause: &str) -> Result<(), ApiError> {
        let (kind, data) = match event {
            QueueStateEvent::Enabled(data) => ("enabled:1", serde_json::to_value(data)),
            QueueStateEvent::Stopped(data) => ("stopped:1", serde_json::to_value(data)),
        };
        let data = data.map_err(|_| ApiError::Storage)?;
        self.append(kind, true, data, Some(cause))
            .map_err(|error| match error {
                QueueOpenError::Storage(error) => ApiError::from_storage(error),
                _ => ApiError::Storage,
            })
    }

    /// Writes the owner stop that an earlier failure left out of the stream.
    fn settle_stop(&mut self) -> Result<(), ApiError> {
        let Some(cause) = self.pending_stop.clone() else {
            return Ok(());
        };
        let mut enabled = self.record.clone();
        enabled.state = Enabled;
        let (_, event) = change_local_queue_state(&enabled, &self.owner.owner_id, Stopped)
            .map_err(|_| ApiError::QueueNotConfigured)?;
        self.append_change(event, &cause)?;
        self.pending_stop = None;
        Ok(())
    }
}

/// Repeating a request with other content and reusing an origin are conflicts; every other limit
/// or window the policy sets reads as no room for another task.
fn refused(refusal: ManualTaskRefusal) -> ApiError {
    match refusal {
        ManualTaskRefusal::OriginConflict
        | ManualTaskRefusal::Admission(
            AdmissionRefusal::OriginRepeated | AdmissionRefusal::TaskIdUsed,
        ) => ApiError::Conflict,
        ManualTaskRefusal::Admission(_) => ApiError::Capacity,
        ManualTaskRefusal::NotOwner | ManualTaskRefusal::Unreadable => ApiError::Storage,
    }
}

/// One configured queue, bound on startup or awaiting an authenticated create command.
pub struct LocalQueue {
    log: Arc<Mutex<EventLog>>,
    id: CommonIdV1,
    owner: QueueOwner,
    bound: Mutex<Option<LoggedQueue>>,
    busy_timeout: std::time::Duration,
}

impl LocalQueue {
    /// Uses the log's configured busy timeout to bind the stream or detect that it is empty.
    pub fn bind_or_pending(
        log: Arc<Mutex<EventLog>>,
        id: CommonIdV1,
        owner: QueueOwner,
        busy_timeout: std::time::Duration,
    ) -> Result<Self, QueueOpenError> {
        let bound = match LoggedQueue::bind(log.clone(), id.clone(), owner.clone(), busy_timeout) {
            Ok(queue) => Some(queue),
            Err(QueueOpenError::NotCreated) => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            log,
            id,
            owner,
            bound: Mutex::new(bound),
            busy_timeout,
        })
    }

    fn lock(&self, id: &CommonIdV1) -> Result<MutexGuard<'_, Option<LoggedQueue>>, ApiError> {
        if self.id != *id {
            return Err(ApiError::QueueNotFound);
        }
        // A poisoned lock read as `Storage` would be retried forever and never halt the queue.
        Ok(self.bound.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl QueueControl for LocalQueue {
    fn configured(&self, _: &LocalSession) -> Result<CommonIdV1, ApiError> {
        Ok(self.id.clone())
    }

    fn served_id(&self) -> Option<CommonIdV1> {
        Some(self.id.clone())
    }

    fn create(&self, _: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<(), ApiError> {
        let mut bound = self.lock(id)?;
        if bound.is_some() {
            return Err(ApiError::QueueAlreadyCreated);
        }
        let policy = toml::from_str(DEFAULT_POLICY).expect("bundled queue policy is valid");
        let queue = LoggedQueue::acquire(
            self.log.clone(),
            id.clone(),
            self.owner.clone(),
            Opening::Create {
                policy: &policy,
                cause,
                timeout: self.busy_timeout,
            },
        )
        .map_err(|error| match error {
            QueueOpenError::AlreadyCreated => ApiError::QueueAlreadyCreated,
            QueueOpenError::Storage(error) => ApiError::from_storage(error),
            _ => ApiError::Storage,
        })?;
        *bound = Some(queue);
        Ok(())
    }

    fn add(
        &self,
        session: &LocalSession,
        add: &CommandQueueAddV1Params,
        cause: &str,
    ) -> Result<bool, ApiError> {
        self.lock(&add.queue_id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .add(session, add, cause)
    }

    fn state(
        &self,
        session: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<RecordTaskQueueV1State, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .state(session, id)
    }

    fn get(
        &self,
        session: &LocalSession,
        id: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .get(session, id)
    }

    fn start(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<(), ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .start(session, id, cause)
    }

    fn stop(&self, session: &LocalSession, id: &CommonIdV1, cause: &str) -> Result<bool, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .stop(session, id, cause)
    }

    fn dispatch_next(&self, id: &CommonIdV1) -> Result<Option<RecordQueueTaskV3>, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .dispatch_next(id)
    }

    fn is_enabled(&self, id: &CommonIdV1) -> Result<bool, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .is_enabled(id)
    }

    fn finish_task(
        &self,
        id: &CommonIdV1,
        task_id: &CommonIdV1,
        outcome: TaskOutcome,
    ) -> Result<bool, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .finish_task(id, task_id, outcome)
    }

    fn started_tasks(&self) -> Result<Vec<RecordQueueTaskV3>, ApiError> {
        match self.lock(&self.id)?.as_ref() {
            Some(queue) => queue.started_tasks(),
            None => Ok(Vec::new()),
        }
    }

    fn session_ids(&self) -> Result<HashMap<CommonIdV1, CommonIdV1>, ApiError> {
        match self.lock(&self.id)?.as_ref() {
            Some(queue) => queue.session_ids(),
            None => Ok(HashMap::new()),
        }
    }

    fn host_confirm(&self) -> Result<Duration, ApiError> {
        self.lock(&self.id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .host_confirm()
    }

    fn restore_task(
        &self,
        id: &CommonIdV1,
        task_id: &CommonIdV1,
        host: HostProcess,
    ) -> Result<RunningAfterRestart, ApiError> {
        self.lock(id)?
            .as_ref()
            .ok_or(ApiError::QueueNotCreated)?
            .restore_task(id, task_id, host)
    }
}

impl QueueControl for LoggedQueue {
    fn configured(&self, _: &LocalSession) -> Result<CommonIdV1, ApiError> {
        Ok(self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record
            .id
            .clone())
    }

    fn served_id(&self) -> Option<CommonIdV1> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Some(inner.record.id.clone())
    }

    fn create(&self, _: &LocalSession, id: &CommonIdV1, _: &str) -> Result<(), ApiError> {
        drop(self.lock(id)?);
        Err(ApiError::QueueAlreadyCreated)
    }

    fn add(
        &self,
        _: &LocalSession,
        add: &CommandQueueAddV1Params,
        cause: &str,
    ) -> Result<bool, ApiError> {
        self.lock(&add.queue_id)?.add_task(add, cause)
    }

    fn state(
        &self,
        _: &LocalSession,
        queue_id: &CommonIdV1,
    ) -> Result<RecordTaskQueueV1State, ApiError> {
        Ok(self.lock(queue_id)?.record.state)
    }

    fn get(
        &self,
        _: &LocalSession,
        queue_id: &CommonIdV1,
    ) -> Result<CommandQueueGetResponseV3Result, ApiError> {
        use ads_contracts::CommandQueueGetResponseV3ResultState;

        let inner = self.lock(queue_id)?;
        let state = match inner.record.state {
            Stopped => CommandQueueGetResponseV3ResultState::Stopped,
            Enabled => CommandQueueGetResponseV3ResultState::Enabled,
        };
        let events = inner.read_stream()?;
        let queue = inner.replay_events(&events)?;
        let (tasks, more_tasks) = listed_tasks(&queue, inner.task_list_limit)?;
        let mut sessions = recorded_sessions(&events)?;
        Ok(CommandQueueGetResponseV3Result {
            queue_id: queue_id.clone(),
            state,
            policy: inner.recorded_policy(&events)?,
            running_session_id: queue
                .tasks
                .iter()
                .find(|task| task.state == CommonQueueTaskStateV1::Running)
                .and_then(|task| sessions.remove(&task.id)),
            tasks,
            more_tasks,
            halted: None,
        })
    }

    fn start(&self, _: &LocalSession, queue_id: &CommonIdV1, cause: &str) -> Result<(), ApiError> {
        let mut inner = self.lock(queue_id)?;
        inner.settle_stop()?;
        let (updated, event) = inner.change(Enabled).map_err(|refusal| match refusal {
            QueueRefusal::Unchanged => ApiError::QueueAlreadyEnabled,
            _ => ApiError::QueueNotConfigured,
        })?;
        inner.append_change(event, cause)?;
        inner.record = updated;
        Ok(())
    }

    fn stop(&self, _: &LocalSession, queue_id: &CommonIdV1, cause: &str) -> Result<bool, ApiError> {
        let mut inner = self.lock(queue_id)?;
        if inner.record.state == Stopped {
            inner.settle_stop()?;
            return Ok(false);
        }
        let (updated, _) = inner
            .change(Stopped)
            .map_err(|_| ApiError::QueueNotConfigured)?;
        // Stopped before the write: a failed append never leaves the queue admitting tasks.
        inner.record = updated;
        inner.pending_stop = Some(cause.to_owned());
        inner.settle_stop()?;
        Ok(true)
    }

    fn dispatch_next(&self, queue_id: &CommonIdV1) -> Result<Option<RecordQueueTaskV3>, ApiError> {
        let mut inner = self.lock(queue_id)?;
        inner.settle_stop()?;
        if inner.record.state != Enabled {
            return Ok(None);
        }
        let queue = inner.replay()?;
        let Some(task) = next_dispatchable_task(&queue) else {
            return Ok(None);
        };
        let Some(change) =
            runner_task_change(&inner.record, task, CommonQueueTaskStateV1::Running, None)
        else {
            return Ok(None);
        };
        let mut started = task.clone();
        started.state = CommonQueueTaskStateV1::Running;
        started.attempts =
            RecordQueueTaskV3Attempts::new(change.attempts.get()).map_err(|_| ApiError::Storage)?;
        inner.append_task_change(change)?;
        Ok(Some(started))
    }

    fn is_enabled(&self, queue_id: &CommonIdV1) -> Result<bool, ApiError> {
        Ok(self.lock(queue_id)?.record.state == Enabled)
    }

    fn finish_task(
        &self,
        queue_id: &CommonIdV1,
        task_id: &CommonIdV1,
        outcome: TaskOutcome,
    ) -> Result<bool, ApiError> {
        let mut inner = self.lock(queue_id)?;
        let queue = inner.replay()?;
        let Some(task) = queue
            .tasks
            .iter()
            .find(|task| task.id == *task_id && task.state == CommonQueueTaskStateV1::Running)
        else {
            return Ok(false);
        };
        let (next, failure) = match outcome {
            TaskOutcome::Succeeded => (CommonQueueTaskStateV1::Review, None),
            TaskOutcome::Failed => (CommonQueueTaskStateV1::Failed, None),
            TaskOutcome::TextNotSent => (
                CommonQueueTaskStateV1::Failed,
                Some(EventQueueTaskStateChangedV2DataFailure::TaskTextNotSent),
            ),
        };
        let Some(change) = runner_task_change(&inner.record, task, next, failure) else {
            return Ok(false);
        };
        inner.append_task_change(change)?;
        Ok(true)
    }

    fn started_tasks(&self) -> Result<Vec<RecordQueueTaskV3>, ApiError> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let replayed = inner.replay()?;
        let leased_task_ids = replayed.leased_task_ids;
        let mut tasks = replayed.tasks;
        tasks.retain(|task| {
            (task.state == CommonQueueTaskStateV1::Running && !leased_task_ids.contains(&task.id))
                || (task.state != CommonQueueTaskStateV1::Running && task.attempts.get() > 0)
        });
        Ok(tasks)
    }

    fn session_ids(&self) -> Result<HashMap<CommonIdV1, CommonIdV1>, ApiError> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        recorded_sessions(&inner.read_stream()?)
    }

    fn host_confirm(&self) -> Result<Duration, ApiError> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let policy = restart_policy(inner.replay()?.policy)?;
        Ok(Duration::from_secs(policy.host_confirm_seconds.get()))
    }

    fn restore_task(
        &self,
        queue_id: &CommonIdV1,
        task_id: &CommonIdV1,
        host: HostProcess,
    ) -> Result<RunningAfterRestart, ApiError> {
        let mut inner = self.lock(queue_id)?;
        let queue = inner.replay()?;
        let policy = restart_policy(queue.policy)?;
        let Some(task) = queue.tasks.iter().find(|task| task.id == *task_id) else {
            return Ok(RunningAfterRestart::Keep);
        };
        let restored = restore_running_task(task, host, &policy);
        if let RunningAfterRestart::Fail(change)
        | RunningAfterRestart::Abandon(change)
        | RunningAfterRestart::Cancel(change) = &restored
        {
            inner.append_task_change(change.clone())?;
        }
        Ok(restored)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::auth::Token;
    use ads_storage::StorageConfig;
    use ads_storage::anchor::{AnchorStore, Commitment, DatabaseId};
    use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct Keys;
    impl KeyProvider for Keys {
        fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
            Ok((KeyId::new("key-a")?, SecretKey::new(&[1; 32])))
        }
        fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
            Ok(SecretKey::new(&[1; 32]))
        }
    }

    #[derive(Clone, Default)]
    struct Anchor(Arc<Mutex<Option<Commitment>>>);
    impl AnchorStore for Anchor {
        fn can_create(&self) -> Result<bool, StorageError> {
            Ok(self.0.lock().unwrap().is_none())
        }
        fn read(&self, _: DatabaseId) -> Result<Option<Commitment>, StorageError> {
            Ok(*self.0.lock().unwrap())
        }
        fn store(&self, _: DatabaseId, commitment: &Commitment) -> Result<(), StorageError> {
            *self.0.lock().unwrap() = Some(*commitment);
            Ok(())
        }
    }

    /// A database inside the repository's `.test-tmp`, removed file by file on drop.
    pub(crate) struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.test-tmp");
            std::fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            assert!(root.ends_with(".test-tmp"));
            let dir = root.join(format!("{name}-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn log(&self, anchor: &Anchor) -> EventLog {
            EventLog::open(
                &self.0.join("audit.db"),
                &StorageConfig::defaults(),
                Box::new(Keys),
                Box::new(anchor.clone()),
            )
            .unwrap()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            for name in [
                "audit.db",
                "audit.db-wal",
                "audit.db-shm",
                "audit.db-journal",
            ] {
                let _ = std::fs::remove_file(self.0.join(name));
            }
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    fn id(text: &str) -> CommonIdV1 {
        CommonIdV1::new(text).unwrap()
    }

    fn owner() -> QueueOwner {
        QueueOwner {
            owner_id: id("owner-01"),
            device_id: id("device-01"),
        }
    }

    fn session(token: &Token) -> LocalSession {
        assert!(token.open_session("forged").is_none());
        token.open_session(&token_text(token)).unwrap()
    }

    fn policy(text: &str) -> QueuePolicy {
        toml::from_str(text).unwrap()
    }

    /// Every key differs from `defaults/queue.toml`.
    const CHOSEN: &str = "attempt_limit = 5\nadmission_limit = 77\nwindow_seconds = 1800\n\
        window_admissions = 4\nmanual_window_admissions = 6\nbug_rule_window_admissions = 2\n\
        clock_skew_seconds = 7\nclock_rewind_seconds = 120\nhost_confirm_seconds = 30\n";

    fn stored(folder: &Folder, anchor: &Anchor, queue: &CommonIdV1) -> Vec<Value> {
        folder
            .log(anchor)
            .read_queue(queue)
            .unwrap()
            .into_iter()
            .map(|stored| serde_json::to_value(stored.event).unwrap())
            .collect()
    }

    #[test]
    fn a_panic_under_the_local_queue_lock_leaves_the_queue_usable() {
        let folder = Folder::new("queue-unit-panic");
        let log = folder.log(&Anchor::default());
        let busy_timeout = std::time::Duration::from_millis(log.busy_timeout_ms().into());
        let queue = id("queue-unit-panic");
        let local = LocalQueue::bind_or_pending(
            Arc::new(Mutex::new(log)),
            queue.clone(),
            owner(),
            busy_timeout,
        )
        .unwrap();
        let token = Token::generate().unwrap();
        let cause = new_id().unwrap();
        local.create(&session(&token), &queue, &cause).unwrap();

        std::thread::scope(|scope| {
            let call = scope.spawn(|| {
                let _bound = local.lock(&queue);
                panic!("a queue call that panics");
            });
            assert!(call.join().is_err());
        });

        assert!(local.started_tasks().unwrap().is_empty());
        assert!(local.dispatch_next(&queue).unwrap().is_none());
    }

    #[test]
    fn only_a_session_creates_the_queue_and_records_its_policy() {
        let folder = Folder::new("queue-unit-create");
        let anchor = Anchor::default();
        let queue = id("queue-unit-create");
        let bind = || {
            let log = folder.log(&anchor);
            let busy_timeout = std::time::Duration::from_millis(log.busy_timeout_ms().into());
            LoggedQueue::bind(
                Arc::new(Mutex::new(log)),
                queue.clone(),
                owner(),
                busy_timeout,
            )
        };
        assert!(matches!(bind(), Err(QueueOpenError::NotCreated)));
        assert!(stored(&folder, &anchor, &queue).is_empty());

        let token = Token::generate().unwrap();
        let session = session(&token);
        let open = |policy: &QueuePolicy| {
            LoggedQueue::open_with_policy(
                &session,
                Arc::new(Mutex::new(folder.log(&anchor))),
                queue.clone(),
                owner(),
                policy,
            )
            .unwrap()
        };
        drop(open(&policy(CHOSEN)));
        let events = stored(&folder, &anchor, &queue);
        let [event] = &events[..] else {
            panic!("expected only the creation");
        };
        assert_eq!(event["type"], "urn:ads:event:queue.created:2");
        assert_eq!(event["actor"], json!({"kind": "device", "id": "device-01"}));
        assert_eq!(
            event["data"]["policy"],
            json!({
                "attempt_limit": 5, "admission_limit": 77, "window_seconds": 1800,
                "window_admissions": 4, "manual_window_admissions": 6,
                "bug_rule_window_admissions": 2, "clock_skew_seconds": 7,
                "clock_rewind_seconds": 120, "host_confirm_seconds": 30
            })
        );

        // An existing stream keeps its creation, whatever policy the reopening offers.
        drop(bind().unwrap());
        drop(open(&policy("attempt_limit = 9\nadmission_limit = 5\n")));
        drop(
            LoggedQueue::open(
                &session,
                Arc::new(Mutex::new(folder.log(&anchor))),
                queue.clone(),
                owner(),
            )
            .unwrap(),
        );
        assert_eq!(stored(&folder, &anchor, &queue), events);
    }

    #[test]
    fn open_creates_a_new_queue_with_the_bundled_policy() {
        let folder = Folder::new("queue-unit-bundled");
        let anchor = Anchor::default();
        let queue = id("queue-unit-bundled");
        let token = Token::generate().unwrap();
        let opened = LoggedQueue::open(
            &session(&token),
            Arc::new(Mutex::new(folder.log(&anchor))),
            queue.clone(),
            owner(),
        );
        drop(opened.unwrap());
        let mut bundled: toml::Table = toml::from_str(DEFAULT_POLICY).unwrap();
        // Only shapes what `queue.get` shows, so the stream does not record it.
        assert!(bundled.remove("task_list_limit").is_some());
        let events = stored(&folder, &anchor, &queue);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0]["data"]["policy"],
            serde_json::to_value(bundled).unwrap()
        );
    }

    #[test]
    fn a_lowered_policy_on_reopening_keeps_the_admitted_task_and_the_stored_policy() {
        let folder = Folder::new("queue-unit-lowered");
        let anchor = Anchor::default();
        let queue = id("queue-unit-lowered");
        let token = Token::generate().unwrap();
        let session = session(&token);
        let initial = policy("attempt_limit = 3\nadmission_limit = 1000\n");
        let lowered = policy("attempt_limit = 1\nadmission_limit = 1\n");
        let open = |policy: &QueuePolicy| {
            LoggedQueue::open_with_policy(
                &session,
                Arc::new(Mutex::new(folder.log(&anchor))),
                queue.clone(),
                owner(),
                policy,
            )
            .unwrap()
        };
        drop(open(&initial));
        let task = serde_json::from_value(json!({
            "id": new_id().unwrap(), "type": "urn:ads:event:queue.task_created:1",
            "ts": now_ts().unwrap(), "stream": queue_stream(&queue).as_str(), "seq": 2,
            "actor": {"kind": "device", "id": "device-01"}, "cause": null,
            "data_class": "internal",
            "data": {
                "queue_id": queue.as_str(), "task_id": "task-01", "attempt_limit": 3,
                "origin": {"kind": "manual", "request_id": "request-01"},
                "workspace_alias": "docs", "state": "queued", "attempts": 0
            }
        }))
        .unwrap();
        folder.log(&anchor).append(&task).unwrap();
        let before = stored(&folder, &anchor, &queue);

        drop(open(&lowered));
        assert_eq!(stored(&folder, &anchor, &queue), before);
        let events: Vec<_> = folder
            .log(&anchor)
            .read_queue(&queue)
            .unwrap()
            .iter()
            .map(|stored| QueueStreamEvent::from_envelope(&stored.event).unwrap())
            .collect();
        let owner_at = |device: &CommonIdV1, _: &ads_contracts::CommonTimestampV1| {
            (device.as_str() == "device-01").then(|| id("owner-01"))
        };
        let replayed =
            ads_core::queue::replay_queue(events.iter().map(QueueStreamEvent::as_log), owner_at)
                .unwrap();
        assert_eq!(replayed.policy, Some(initial));
        let [task] = &replayed.tasks[..] else {
            panic!("expected one task");
        };
        assert_eq!(task.attempt_limit.get(), 3);
    }

    pub(crate) fn runner_queue(
        name: &str,
        enabled: bool,
    ) -> (Folder, LoggedQueue, CommonIdV1, LocalSession) {
        let folder = Folder::new(name);
        let anchor = Anchor::default();
        let queue = id(name);
        let token = Token::generate().unwrap();
        let session = session(&token);
        let logged = LoggedQueue::open(
            &session,
            Arc::new(Mutex::new(folder.log(&anchor))),
            queue.clone(),
            owner(),
        )
        .unwrap();
        if enabled {
            logged.start(&session, &queue, &new_id().unwrap()).unwrap();
        }
        (folder, logged, queue, session)
    }

    pub(crate) fn add_task(
        logged: &LoggedQueue,
        session: &LocalSession,
        queue: &CommonIdV1,
        title: &str,
    ) {
        let params = serde_json::from_value(json!({
            "queue_id": queue.as_str(), "title": title, "workspace_alias": "docs",
            "tool": "tool-a",
            "_meta": {"idempotency_key": new_id().unwrap(), "origin": "local"}
        }))
        .unwrap();
        assert!(logged.add(session, &params, &new_id().unwrap()).unwrap());
    }

    /// Records the start of a queued task as version 1 of the event, which names no session.
    pub(crate) fn start_without_session(logged: &LoggedQueue, queue: &CommonIdV1) -> CommonIdV1 {
        let mut inner = logged.lock(queue).unwrap();
        let task = inner.replay().unwrap().tasks.remove(0);
        let data = json!({"queue_id": queue, "task_id": task.id, "from": "queued", "to": "running", "attempts": task.attempts.get() + 1});
        inner
            .append("task_state_changed:1", false, data, None)
            .unwrap();
        task.id
    }

    fn task_states(
        logged: &LoggedQueue,
        queue: &CommonIdV1,
    ) -> Vec<(String, CommonQueueTaskStateV1)> {
        let replayed = logged.lock(queue).unwrap().replay().unwrap();
        replayed
            .tasks
            .iter()
            .map(|task| (task.id.as_str().to_owned(), task.state))
            .collect()
    }

    #[test]
    fn the_runner_starts_nothing_while_the_queue_is_disabled_or_stopped() {
        assert_eq!(
            DisabledQueue
                .dispatch_next(&id("queue-run-off"))
                .unwrap_err(),
            ApiError::QueueNotConfigured
        );
        assert_eq!(
            DisabledQueue
                .finish_task(&id("queue-run-off"), &id("task-01"), TaskOutcome::Succeeded)
                .unwrap_err(),
            ApiError::QueueNotConfigured
        );

        let (_folder, logged, queue, session) = runner_queue("queue-run-stopped", false);
        // A stopped queue admits no task, so the queue holds none; the runner still starts none.
        assert!(logged.dispatch_next(&queue).unwrap().is_none());
        logged.start(&session, &queue, &new_id().unwrap()).unwrap();
        add_task(&logged, &session, &queue, "First");
        assert!(logged.is_enabled(&queue).unwrap());
        logged.stop(&session, &queue, &new_id().unwrap()).unwrap();
        assert!(!logged.is_enabled(&queue).unwrap());
        assert!(logged.dispatch_next(&queue).unwrap().is_none());
        assert_eq!(
            task_states(&logged, &queue)[0].1,
            CommonQueueTaskStateV1::Queued
        );
    }

    #[test]
    fn the_runner_hands_out_the_oldest_task_once() {
        let (_folder, logged, queue, session) = runner_queue("queue-run-once", true);
        add_task(&logged, &session, &queue, "First");
        add_task(&logged, &session, &queue, "Second");
        let first_id = task_states(&logged, &queue)[0].0.clone();

        let started = logged.dispatch_next(&queue).unwrap().unwrap();
        assert_eq!(started.id.as_str(), first_id);
        assert_eq!(started.state, CommonQueueTaskStateV1::Running);
        // A second call while the task runs hands out nothing, and writes nothing.
        let events = logged.lock(&queue).unwrap().read_stream().unwrap().len();
        assert!(logged.dispatch_next(&queue).unwrap().is_none());
        assert_eq!(
            logged.lock(&queue).unwrap().read_stream().unwrap().len(),
            events
        );
        let states = task_states(&logged, &queue);
        assert_eq!(states[0].1, CommonQueueTaskStateV1::Running);
        assert_eq!(states[1].1, CommonQueueTaskStateV1::Queued);
    }

    #[test]
    fn completion_and_failure_free_the_runner_for_the_next_task() {
        let (_folder, logged, queue, session) = runner_queue("queue-run-finish", true);
        add_task(&logged, &session, &queue, "First");
        add_task(&logged, &session, &queue, "Second");
        let first = logged.dispatch_next(&queue).unwrap().unwrap();

        // Nothing runs under another id, and an unfinished task cannot finish twice.
        assert!(
            !logged
                .finish_task(&queue, &id("task-other"), TaskOutcome::Succeeded)
                .unwrap()
        );
        assert!(
            logged
                .finish_task(&queue, &first.id, TaskOutcome::Succeeded)
                .unwrap()
        );
        assert!(
            !logged
                .finish_task(&queue, &first.id, TaskOutcome::Succeeded)
                .unwrap()
        );
        assert_eq!(
            task_states(&logged, &queue)[0].1,
            CommonQueueTaskStateV1::Review
        );

        let second = logged.dispatch_next(&queue).unwrap().unwrap();
        assert_ne!(second.id, first.id);
        assert!(
            logged
                .finish_task(&queue, &second.id, TaskOutcome::Failed)
                .unwrap()
        );
        let states = task_states(&logged, &queue);
        assert_eq!(states[1].1, CommonQueueTaskStateV1::Failed);
        assert!(logged.dispatch_next(&queue).unwrap().is_none());
    }

    #[test]
    fn a_task_whose_text_was_not_sent_records_the_reason() {
        let (_folder, logged, queue, session) = runner_queue("queue-run-unsent", true);
        add_task(&logged, &session, &queue, "First");
        let task = logged.dispatch_next(&queue).unwrap().unwrap();
        assert!(
            logged
                .finish_task(&queue, &task.id, TaskOutcome::TextNotSent)
                .unwrap()
        );
        let events = logged.lock(&queue).unwrap().read_stream().unwrap();
        let Some(QueueStreamEvent::TaskStateChangedV2(change)) = events.last() else {
            panic!("expected the change of the task");
        };
        assert_eq!(change.data.to, CommonQueueTaskStateV1::Failed);
        assert_eq!(
            change.data.failure,
            Some(EventQueueTaskStateChangedV2DataFailure::TaskTextNotSent)
        );
        // The stream still replays, and the task is over.
        assert_eq!(
            task_states(&logged, &queue)[0].1,
            CommonQueueTaskStateV1::Failed
        );
        assert!(logged.dispatch_next(&queue).unwrap().is_none());
    }

    #[test]
    fn a_restart_decides_the_running_task_by_what_the_host_says() {
        let (_folder, logged, queue, session) = runner_queue("queue-run-restart", true);
        for title in ["First", "Second", "Third"] {
            add_task(&logged, &session, &queue, title);
        }
        let silent = |waited_seconds| HostProcess::Unconfirmed { waited_seconds };
        let first = logged.dispatch_next(&queue).unwrap().unwrap();
        let first_session = logged.session_ids().unwrap();
        let started = logged.started_tasks().unwrap();
        assert_eq!(started.len(), 1, "a task never started has no session");
        assert_eq!(started[0].id, first.id);
        assert_eq!(logged.host_confirm().unwrap(), Duration::from_secs(60));
        for (host, expected) in [
            (HostProcess::Kept, RunningAfterRestart::Keep),
            (silent(0), RunningAfterRestart::AwaitHost),
        ] {
            let restored = logged.restore_task(&queue, &first.id, host).unwrap();
            assert_eq!(restored, expected);
            assert!(logged.dispatch_next(&queue).unwrap().is_none());
        }
        logged
            .restore_task(&queue, &first.id, HostProcess::Lost)
            .unwrap();
        let ended = logged.started_tasks().unwrap();
        assert_eq!(ended[0].state, CommonQueueTaskStateV1::Failed);
        assert_eq!(
            logged.session_ids().unwrap(),
            first_session,
            "an ended task still names the session of its last attempt"
        );
        let second = logged.dispatch_next(&queue).unwrap().unwrap();
        logged
            .restore_task(&queue, &second.id, silent(3600))
            .unwrap();
        let states = task_states(&logged, &queue);
        assert_eq!(states[0].1, CommonQueueTaskStateV1::Failed);
        assert_eq!(states[1].1, CommonQueueTaskStateV1::Cancelled);
        assert!(logged.dispatch_next(&queue).unwrap().is_some());
    }

    #[test]
    fn a_restart_does_not_recover_a_task_running_on_a_remote_device() {
        let (_folder, logged, queue, session) = runner_queue("queue-run-remote-restart", true);
        add_task(&logged, &session, &queue, "Local");
        add_task(&logged, &session, &queue, "Leased");
        let local = logged.dispatch_next(&queue).unwrap().unwrap();
        let leased = logged
            .lock(&queue)
            .unwrap()
            .replay()
            .unwrap()
            .tasks
            .into_iter()
            .find(|task| {
                task.title
                    .as_ref()
                    .is_some_and(|title| title.as_str() == "Leased")
            })
            .unwrap();
        logged
            .lock(&queue)
            .unwrap()
            .append(
                "task_state_changed:2",
                true,
                json!({
                    "queue_id": queue,
                    "task_id": leased.id,
                    "from": "queued",
                    "to": "running",
                    "attempts": 1,
                    "via": "remote_device"
                }),
                None,
            )
            .unwrap();

        let started = logged.started_tasks().unwrap();
        assert_eq!(
            started
                .iter()
                .map(|task| task.id.clone())
                .collect::<Vec<_>>(),
            [local.id]
        );
    }

    #[test]
    fn get_names_the_session_of_the_running_task_only() {
        let (_folder, logged, queue, session) = runner_queue("queue-run-session", true);
        add_task(&logged, &session, &queue, "First");
        let shown = || logged.get(&session, &queue).unwrap().running_session_id;
        assert_eq!(shown(), None);
        let task = logged.dispatch_next(&queue).unwrap().unwrap();
        let events = logged.lock(&queue).unwrap().read_stream().unwrap();
        let Some(QueueStreamEvent::TaskStateChangedV2(start)) = events.last() else {
            panic!("expected the start of the task");
        };
        assert_eq!(
            shown().unwrap().as_str(),
            format!("queue:{}", start.id.as_str())
        );
        logged
            .finish_task(&queue, &task.id, TaskOutcome::Succeeded)
            .unwrap();
        assert_eq!(shown(), None);
    }

    #[test]
    fn a_start_that_names_no_session_replaces_the_recorded_one() {
        let (_folder, logged, queue, session) = runner_queue("queue-last-start", true);
        add_task(&logged, &session, &queue, "First");
        let first = logged.dispatch_next(&queue).unwrap().unwrap();
        assert!(logged.session_ids().unwrap().contains_key(&first.id));
        logged
            .finish_task(&queue, &first.id, TaskOutcome::Failed)
            .unwrap();
        {
            let mut inner = logged.lock(&queue).unwrap();
            let failed = inner.replay().unwrap().tasks.remove(0);
            let retry =
                runner_task_change(&inner.record, &failed, CommonQueueTaskStateV1::Queued, None);
            inner.append_task_change(retry.unwrap()).unwrap();
        }
        assert_eq!(start_without_session(&logged, &queue), first.id);
        let shown = logged.get(&session, &queue).unwrap().running_session_id;
        let recorded = logged.session_ids().unwrap();
        assert_eq!((shown, recorded.get(&first.id)), (None, None));
    }

    #[test]
    fn get_lists_the_tasks_up_to_the_limit_of_the_opening() {
        let folder = Folder::new("queue-list-limit");
        let queue = id("queue-list-limit");
        let token = Token::generate().unwrap();
        let session = session(&token);
        let logged = LoggedQueue::open_with_policy(
            &session,
            Arc::new(Mutex::new(folder.log(&Anchor::default()))),
            queue.clone(),
            owner(),
            &policy("attempt_limit = 2\nadmission_limit = 9\ntask_list_limit = 2\n"),
        )
        .unwrap();
        logged.start(&session, &queue, &new_id().unwrap()).unwrap();
        let shown = || {
            let shown = serde_json::to_value(logged.get(&session, &queue).unwrap()).unwrap();
            (shown["tasks"].clone(), shown["more_tasks"] == true)
        };
        assert_eq!(shown(), (json!([]), false));
        add_task(&logged, &session, &queue, "First");
        let first = logged.dispatch_next(&queue).unwrap().unwrap();
        logged
            .finish_task(&queue, &first.id, TaskOutcome::TextNotSent)
            .unwrap();
        let failed = json!({
            "id": first.id.as_str(), "title": "First", "workspace_alias": "docs",
            "tool": "tool-a", "state": "failed", "failure": "task_text_not_sent"
        });
        assert_eq!(shown(), (json!([failed]), false));
        add_task(&logged, &session, &queue, "Second");
        add_task(&logged, &session, &queue, "Third");
        let (tasks, more) = shown();
        assert_eq!(tasks.as_array().unwrap().len(), 2);
        assert_eq!(tasks[0]["title"], "Second");
        assert_eq!(tasks[1]["title"], "Third");
        assert_eq!(tasks[1].get("failure"), None);
        assert!(more, "the ended task gives way to the queued ones");
    }

    /// Prints the median time of each command; the times vary by machine, so nothing is asserted.
    /// `cargo test --release -p ads-daemon --lib -- --ignored --nocapture queue_command_times`
    #[test]
    #[ignore = "measurement, run by hand"]
    fn queue_command_times() {
        println!("| events | queue events | list | add | claim | finish |");
        println!("|---|---|---|---|---|---|");
        for events in [100, 10_000, 100_000_u64] {
            let name = format!("queue-times-{events}");
            let folder = Folder::new(&name);
            let queue = id(&name);
            let token = Token::generate().unwrap();
            let session = session(&token);
            let log = Arc::new(Mutex::new(folder.log(&Anchor::default())));
            let logged = LoggedQueue::open_with_policy(
                &session,
                log.clone(),
                queue.clone(),
                owner(),
                &policy(
                    "attempt_limit = 2\nadmission_limit = 5000\nmanual_window_admissions = 5000\n",
                ),
            )
            .unwrap();
            logged.start(&session, &queue, &new_id().unwrap()).unwrap();
            let rows = || log.lock().unwrap().head(&queue_stream(&queue)).unwrap();
            while rows() + 3 <= events / 100 {
                add_task(&logged, &session, &queue, "Past");
                let task = logged.dispatch_next(&queue).unwrap().unwrap();
                logged
                    .finish_task(&queue, &task.id, TaskOutcome::Succeeded)
                    .unwrap();
            }
            let queue_rows = rows();
            for seq in 1..=events - queue_rows {
                let filler = serde_json::from_value(json!({
                    "id": new_id().unwrap(), "type": "urn:ads:event:task.noted:1",
                    "ts": now_ts().unwrap(), "stream": "task/other", "seq": seq,
                    "actor": {"kind": "daemon", "id": "core"}, "cause": null,
                    "data_class": "internal", "data": {"note": "x".repeat(200)}
                }))
                .unwrap();
                log.lock().unwrap().append(&filler).unwrap();
            }
            let mut times: [Vec<std::time::Duration>; 4] = Default::default();
            for _ in 0..5 {
                let clock = std::time::Instant::now();
                logged.get(&session, &queue).unwrap();
                times[0].push(clock.elapsed());
                let clock = std::time::Instant::now();
                add_task(&logged, &session, &queue, "Timed");
                times[1].push(clock.elapsed());
                let clock = std::time::Instant::now();
                let task = logged.dispatch_next(&queue).unwrap().unwrap();
                times[2].push(clock.elapsed());
                let clock = std::time::Instant::now();
                logged
                    .finish_task(&queue, &task.id, TaskOutcome::Succeeded)
                    .unwrap();
                times[3].push(clock.elapsed());
            }
            let cells = times.map(|mut times| {
                times.sort();
                format!("{:.2} ms", times[2].as_secs_f64() * 1000.0)
            });
            println!("| {events} | {queue_rows} | {} |", cells.join(" | "));
        }
    }

    /// The run token as the UI receives it, read back from the launch URL.
    fn token_text(token: &Token) -> String {
        let url = token.launch_url("http://127.0.0.1:5173", 1);
        url.rsplit("token=").next().unwrap().to_owned()
    }
}
