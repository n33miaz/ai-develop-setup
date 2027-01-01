use super::*;

/// One queue of the local owner, persisted in the anchored log. At most one per queue id lives
/// in a process at a time.
pub struct LoggedQueue {
    inner: Mutex<Inner>,
}
pub(crate) struct Inner {
    log: Arc<Mutex<EventLog>>,
    busy_timeout: std::time::Duration,
    pub(crate) record: RecordTaskQueueV1,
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

    pub(crate) fn acquire(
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

    pub(crate) fn lock(&self, queue_id: &CommonIdV1) -> Result<MutexGuard<'_, Inner>, ApiError> {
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
    pub(crate) fn append(
        &mut self,
        kind: &str,
        by_device: bool,
        data: Value,
        cause: Option<&str>,
    ) -> Result<(), QueueOpenError> {
        self.append_at(None, kind, by_device, data, cause)
    }

    pub(crate) fn read_stream(&self) -> Result<Vec<QueueStreamEvent>, ApiError> {
        let stored = crate::audit::lock_with_timeout(&self.log, self.busy_timeout)
            .and_then(|log| log.read_queue(&self.record.id))
            .map_err(ApiError::from_storage)?;
        stored
            .iter()
            .map(|stored| QueueStreamEvent::from_envelope(&stored.event))
            .collect::<Result<_, _>>()
            .map_err(|_| ApiError::Storage)
    }

    pub(crate) fn replay(&self) -> Result<ReplayedQueue, ApiError> {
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
    pub(crate) fn append_task_change(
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
