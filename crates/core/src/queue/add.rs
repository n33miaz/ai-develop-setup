//! Admission of a manual task that the owner asks for.

use ads_contracts::{
    CommonActorV1, CommonActorV1Kind, CommonIdV1, CommonQueueTaskOriginV1,
    CommonQueueTaskOriginV1Manual, CommonQueueTaskTitleV1, CommonTimestampV1, CommonWorkdirAliasV1,
    EventQueueTaskCreatedV4Data, EventQueueTaskCreatedV4DataAttemptLimit,
    EventQueueTaskCreatedV4DataAttempts, EventQueueTaskCreatedV4DataState, RecordTaskQueueV1,
};

use super::{
    AdmissionContext, AdmissionRefusal, AuthenticatedDevice, Channel, DEFAULT_POLICY, QueuePolicy,
    QueueStreamEvent, TaskCreation, TaskOrigin, can_admit_creation, replay_queue,
};

/// What the owner asked for. `request_id` is the idempotency key of the command: it is the stable
/// origin of the task, so a repeated request never admits a second task.
pub struct ManualTaskRequest<'a> {
    pub queue: &'a RecordTaskQueueV1,
    /// The owner and the device the composition already authenticated on the local channel.
    pub owner_id: &'a CommonIdV1,
    pub device_id: &'a CommonIdV1,
    pub request_id: &'a CommonIdV1,
    pub task_id: &'a CommonIdV1,
    pub workspace_alias: &'a CommonWorkdirAliasV1,
    pub title: &'a CommonQueueTaskTitleV1,
    pub tool: &'a CommonIdV1,
}

/// The result of an accepted request.
#[derive(Debug, PartialEq, Eq)]
pub enum ManualTaskAdmission {
    /// Append `queue.task_created:4` with this data at `seq`, stamped with the `now` given.
    Created {
        seq: u64,
        data: EventQueueTaskCreatedV4Data,
    },
    /// The same request is already in the stream; nothing is written.
    Repeated,
}

/// Why a manual task is not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualTaskRefusal {
    /// The device does not belong to the owner of the queue.
    NotOwner,
    /// The stream does not read as a valid queue history.
    Unreadable,
    /// The origin was admitted before with another alias, title or tool, or by a version of the
    /// creation that did not record the title and tool, so the request cannot be proved the same.
    OriginConflict,
    /// The limits, windows or clock rules of the policy refuse the task.
    Admission(AdmissionRefusal),
}

/// Decides a manual task against the whole stream of the queue, whatever the state of the queue:
/// a stopped queue still takes tasks, because only running them needs it enabled. The policy is
/// the one in force in the stream; a queue created before policies were recorded uses the bundled
/// one. `now` must be the core clock and is the `ts` of the event the caller appends.
pub fn admit_manual_task(
    log: &[QueueStreamEvent],
    request: &ManualTaskRequest<'_>,
    now: &CommonTimestampV1,
) -> Result<ManualTaskAdmission, ManualTaskRefusal> {
    let owner = &request.queue.owner_id;
    if request.owner_id != owner {
        return Err(ManualTaskRefusal::NotOwner);
    }
    let replayed = replay_queue(log.iter().map(QueueStreamEvent::as_log), |_, _| {
        Some(owner.clone())
    })
    .map_err(|_| ManualTaskRefusal::Unreadable)?;
    let previous = replayed.tasks.iter().find(|task| {
        task.queue_id == request.queue.id
            && matches!(&task.origin, CommonQueueTaskOriginV1::Manual(CommonQueueTaskOriginV1Manual { request_id }) if request_id == request.request_id)
    });
    if let Some(task) = previous {
        let same = task.workspace_alias == *request.workspace_alias
            && task.title.as_ref() == Some(request.title)
            && task.tool.as_ref() == Some(request.tool);
        return if same {
            Ok(ManualTaskAdmission::Repeated)
        } else {
            Err(ManualTaskRefusal::OriginConflict)
        };
    }
    let policy = match replayed.policy {
        Some(policy) => policy,
        None => toml::from_str::<QueuePolicy>(DEFAULT_POLICY)
            .expect("the bundled queue policy is valid"),
    };
    let seq = log.last().map_or(1, |event| event.as_log().seq() + 1);
    let device = AuthenticatedDevice {
        device_id: request.device_id.clone(),
        owner_id: request.owner_id.clone(),
        via: Channel::LocalUi,
    };
    let actor = CommonActorV1 {
        kind: CommonActorV1Kind::Device,
        id: request.device_id.clone(),
    };
    let created = TaskCreation {
        queue_id: &request.queue.id,
        task_id: request.task_id,
        attempt_limit: policy.attempt_limit.get(),
        origin: TaskOrigin::Manual(request.request_id),
        workspace_alias: request.workspace_alias.as_str(),
        ts: now,
        seq,
        actor: &actor,
    };
    let context = AdmissionContext {
        policy: &policy,
        now,
        queue_owner: owner,
        author: Some(&device),
        anchor: replayed.anchor.as_ref(),
    };
    let history = log
        .iter()
        .filter_map(|event| event.as_log().task_creation());
    can_admit_creation(created, history, &context).map_err(ManualTaskRefusal::Admission)?;
    Ok(ManualTaskAdmission::Created {
        seq,
        data: EventQueueTaskCreatedV4Data {
            queue_id: request.queue.id.clone(),
            task_id: request.task_id.clone(),
            attempt_limit: EventQueueTaskCreatedV4DataAttemptLimit::new(created.attempt_limit)
                .expect("the policy keeps the attempt limit in range"),
            origin: CommonQueueTaskOriginV1::Manual(CommonQueueTaskOriginV1Manual {
                request_id: request.request_id.clone(),
            }),
            workspace_alias: request.workspace_alias.clone(),
            title: request.title.clone(),
            tool: request.tool.clone(),
            state: EventQueueTaskCreatedV4DataState,
            attempts: EventQueueTaskCreatedV4DataAttempts,
        },
    })
}

#[cfg(test)]
#[path = "add_tests.rs"]
mod tests;
