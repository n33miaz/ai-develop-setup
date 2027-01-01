//! Whether the main machine grants a task to a worker and accepts its result (ADR 0038).
//!
//! Pure decisions over the state the caller rebuilt from its log. The caller verifies the
//! signature, nonce, counter and expiry of the command first, and records what is decided here in
//! the same log operation, before it answers.

use std::collections::HashSet;
use std::num::NonZeroUsize;

use ads_contracts::{
    CommandWorkerClaimResponseV1ResultLease, CommandWorkerClaimResponseV1ResultLeaseBaseCommit,
    CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds, CommandWorkerClaimV1,
    CommandWorkerClaimV1Params, CommandWorkerRefusalV1, CommandWorkerResultV1,
    CommandWorkerResultV1ParamsOutcome, CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit,
    CommonIdV1, CommonQueueTaskStateV1, CommonUlidV1, CommonWorkdirAliasV1,
    RecordQueueTaskV2Attempts, RecordQueueTaskV3, RecordTaskQueueV1,
};
use serde::Deserialize;

use crate::queue::next_attempt_count;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/worker.toml");

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkerPolicy {
    pub enabled: bool,
    /// The contract type keeps the range.
    pub lease_seconds: CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds,
    pub max_leases: NonZeroUsize,
}

impl WorkerPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }
}

/// A device the owner enrolled as a worker, and all it may be granted. Device ids are unique.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worker {
    pub device_id: CommonIdV1,
    pub owner_id: CommonIdV1,
    pub revoked: bool,
    pub queues: Vec<CommonIdV1>,
    pub workspace_aliases: Vec<CommonWorkdirAliasV1>,
    pub tools: Vec<CommonIdV1>,
    /// `None` uses the value of the policy.
    pub max_leases: Option<NonZeroUsize>,
}

/// One attempt at a task, handed to one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub device_id: CommonIdV1,
    pub queue_id: CommonIdV1,
    pub task_id: CommonIdV1,
    /// What the claim offered under `claim_key`, to tell a retry from a reused key.
    pub claim_key: CommonUlidV1,
    pub offered_aliases: Vec<CommonWorkdirAliasV1>,
    pub offered_tools: Vec<CommonIdV1>,
    /// When the main machine recorded the lease, in seconds since the epoch.
    pub granted_at_secs: u64,
    /// The answer to the claim, repeated as is to a retry.
    pub granted: CommandWorkerClaimResponseV1ResultLease,
    pub ended: Option<LeaseEnd>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseEnd {
    /// The one result accepted for the lease, under this idempotency key.
    Result {
        key: CommonUlidV1,
        outcome: CommandWorkerResultV1ParamsOutcome,
    },
    /// Ended without a result: the device was revoked or the task left `running` another way.
    Withdrawn,
    /// Ran out without a result. Once recorded, a clock set back does not revive the lease.
    Expired,
}

impl Lease {
    pub fn is_expired(&self, now_secs: u64) -> bool {
        self.ended == Some(LeaseEnd::Expired)
            || now_secs.saturating_sub(self.granted_at_secs)
                >= self.granted.lease_seconds.get().into()
    }

    /// Still holds its task.
    pub fn is_live(&self, now_secs: u64) -> bool {
        self.ended.is_none() && !self.is_expired(now_secs)
    }
}

/// What the main machine knows when a command arrives.
#[derive(Clone, Copy, Debug)]
pub struct MainState<'a> {
    pub policy: &'a WorkerPolicy,
    pub workers: &'a [Worker],
    /// The queue the command is about, with its tasks in creation order; `None` when unknown.
    pub queue: Option<(&'a RecordTaskQueueV1, &'a [RecordQueueTaskV3])>,
    /// Every lease of the main machine, over all queues, in the order granted.
    pub leases: &'a [Lease],
    pub now_secs: u64,
}

/// What a new lease needs besides the state.
pub struct GrantInputs<'a, F> {
    /// Fresh for each attempt.
    pub lease_id: &'a CommonUlidV1,
    /// Tools registered on the main machine.
    pub registered_tools: &'a [CommonIdV1],
    /// Commit a task of the alias starts from; `None` keeps the task in the queue.
    pub base_commit: F,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimDecision {
    /// Record the lease and the move of its task to `running` with this attempt count.
    Granted {
        lease: Box<Lease>,
        attempts: RecordQueueTaskV2Attempts,
    },
    /// The same claim again: answer with the same lease and record nothing.
    Replayed(CommandWorkerClaimResponseV1ResultLease),
    /// No task this worker can take now.
    NoTask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultDecision {
    /// Record `end` on the lease, then take the next step.
    Accepted {
        task_id: CommonIdV1,
        end: LeaseEnd,
        next: NextStep,
    },
    /// The same result again: record nothing.
    Replayed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextStep {
    /// Check the delivered branch: the task goes to `review` if it matches, else to `failed`.
    CheckBranch,
    /// Nothing changed in the repository: the task goes to `review`.
    Review,
    /// The task goes to `failed`.
    Fail,
}

/// A lease that is over with no result, for the caller to record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseEnding {
    pub lease_id: CommonUlidV1,
    pub end: LeaseEnd,
    pub task_id: CommonIdV1,
    /// Where its task goes, in the same log operation; `None` when the lease no longer holds it.
    pub task_to: Option<CommonQueueTaskStateV1>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerRefusal {
    RoleDisabled,
    /// The signer is not enrolled, or the command names another device.
    UnknownWorker,
    RevokedWorker,
    /// Unknown, of another owner or outside the enrollment: one answer for the three, so a worker
    /// does not learn which queues exist.
    QueueUnavailable,
    /// The idempotency key was used for something else, or the lease already has a result.
    Conflict,
    /// The caller gave the id of an earlier lease to a new one.
    LeaseIdInUse,
    /// The device does not hold this lease; also the answer when the lease does not exist.
    NotHolder,
    LeaseExpired,
    LeaseEnded,
}

pub fn refusal_code(refusal: WorkerRefusal) -> CommandWorkerRefusalV1 {
    use CommandWorkerRefusalV1 as Code;
    match refusal {
        WorkerRefusal::RoleDisabled => Code::RoleDisabled,
        WorkerRefusal::UnknownWorker => Code::UnknownWorker,
        WorkerRefusal::RevokedWorker => Code::RevokedWorker,
        WorkerRefusal::QueueUnavailable => Code::QueueUnavailable,
        WorkerRefusal::Conflict => Code::Conflict,
        WorkerRefusal::LeaseIdInUse => Code::LeaseIdInUse,
        WorkerRefusal::NotHolder => Code::NotHolder,
        WorkerRefusal::LeaseExpired => Code::LeaseExpired,
        WorkerRefusal::LeaseEnded => Code::LeaseEnded,
    }
}

/// The branch a lease delivers to. It comes from the lease, so a result cannot name another one.
pub fn delivery_branch(lease_id: &CommonUlidV1) -> String {
    format!("worker/{}", lease_id.as_str())
}

/// What the main machine saw after it fetched the delivery branch into a separate ref.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchedBranch<'a> {
    pub tip: &'a str,
    /// The tip descends from the base commit of the lease.
    pub descends_from_base: bool,
}

/// Where the task of an accepted commit goes ([`NextStep::CheckBranch`]); `None` when the branch
/// could not be fetched.
pub fn check_branch(
    head_commit: &CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit,
    fetched: Option<FetchedBranch<'_>>,
) -> CommonQueueTaskStateV1 {
    let head = head_commit.to_string();
    match fetched {
        Some(branch) if branch.tip == head && branch.descends_from_base => {
            CommonQueueTaskStateV1::Review
        }
        _ => CommonQueueTaskStateV1::Failed,
    }
}

/// `signer` is the device whose key verified the signature of `claim`.
pub fn decide_claim<F>(
    state: &MainState<'_>,
    signer: &CommonIdV1,
    claim: &CommandWorkerClaimV1,
    inputs: &GrantInputs<'_, F>,
) -> Result<ClaimDecision, WorkerRefusal>
where
    F: Fn(&CommonWorkdirAliasV1) -> Option<CommandWorkerClaimResponseV1ResultLeaseBaseCommit>,
{
    let params = &claim.params;
    let named = params.meta.remote.as_ref().map(|remote| &remote.device_id);
    let worker = state.authorized_worker(signer, named)?;
    let key = &params.meta.idempotency_key;
    if let Some((position, lease)) = state.lease_with_key(signer, key) {
        return replay_claim(state, worker, position, lease, params);
    }
    let (queue, tasks) = state
        .queue
        .filter(|(queue, _)| {
            queue.id == params.queue_id
                && queue.owner_id == worker.owner_id
                && worker.queues.contains(&queue.id)
        })
        .ok_or(WorkerRefusal::QueueUnavailable)?;
    let is_new = |lease: &Lease| lease.granted.lease_id != *inputs.lease_id;
    if !state.leases.iter().all(is_new) {
        return Err(WorkerRefusal::LeaseIdInUse);
    }

    let live = || {
        let leases = state.leases.iter().enumerate();
        leases
            .filter(|(position, l)| l.is_live(state.now_secs) && !state.is_superseded(*position, l))
            .map(|(_, l)| l)
    };
    let max_leases = worker.max_leases.unwrap_or(state.policy.max_leases);
    if live().filter(|l| l.device_id == *signer).count() >= max_leases.get() {
        return Ok(ClaimDecision::NoTask);
    }

    let grant = |task: &RecordQueueTaskV3| {
        let alias = &task.workspace_alias;
        let tool = task.tool.as_ref()?;
        let allowed = params.workspace_aliases.as_slice().contains(alias)
            && worker.workspace_aliases.contains(alias)
            && params.tools.as_slice().contains(tool)
            && worker.tools.contains(tool)
            && inputs.registered_tools.contains(tool)
            && !live().any(|l| l.queue_id == task.queue_id && l.task_id == task.id);
        if !allowed {
            return None;
        }
        // Only a `queued` task with an attempt left, in an enabled queue, may start.
        let attempts = next_attempt_count(queue, task, CommonQueueTaskStateV1::Running, None)?;
        let granted = CommandWorkerClaimResponseV1ResultLease {
            lease_id: inputs.lease_id.clone(),
            title: task.title.clone()?,
            workspace_alias: alias.clone(),
            tool: tool.clone(),
            base_commit: (inputs.base_commit)(alias)?,
            lease_seconds: state.policy.lease_seconds,
        };
        let lease = Box::new(Lease {
            device_id: signer.clone(),
            queue_id: queue.id.clone(),
            task_id: task.id.clone(),
            claim_key: key.clone(),
            offered_aliases: params.workspace_aliases.as_slice().to_vec(),
            offered_tools: params.tools.as_slice().to_vec(),
            granted_at_secs: state.now_secs,
            granted,
            ended: None,
        });
        Some(ClaimDecision::Granted { lease, attempts })
    };
    Ok(tasks
        .iter()
        .find_map(grant)
        .unwrap_or(ClaimDecision::NoTask))
}

/// `signer` is the device whose key verified the signature of `result`. A stopped queue still takes
/// the result of a live lease.
pub fn decide_result(
    state: &MainState<'_>,
    signer: &CommonIdV1,
    result: &CommandWorkerResultV1,
) -> Result<ResultDecision, WorkerRefusal> {
    let params = &result.params;
    let named = params.meta.remote.as_ref().map(|remote| &remote.device_id);
    let worker = state.authorized_worker(signer, named)?;
    let (position, lease) = state
        .leases
        .iter()
        .enumerate()
        .find(|(_, lease)| lease.granted.lease_id == params.lease_id && lease.device_id == *signer)
        .ok_or(WorkerRefusal::NotHolder)?;

    let key = &params.meta.idempotency_key;
    match &lease.ended {
        Some(LeaseEnd::Result { key: used, outcome }) => {
            return if used == key && *outcome == params.outcome {
                Ok(ResultDecision::Replayed)
            } else {
                Err(WorkerRefusal::Conflict)
            };
        }
        Some(LeaseEnd::Withdrawn) => return Err(WorkerRefusal::LeaseEnded),
        Some(LeaseEnd::Expired) | None => {}
    }
    if state.lease_with_key(signer, key).is_some() {
        return Err(WorkerRefusal::Conflict);
    }
    if lease.is_expired(state.now_secs) {
        return Err(WorkerRefusal::LeaseExpired);
    }
    if state.is_superseded(position, lease) {
        return Err(WorkerRefusal::LeaseEnded);
    }

    let (next, to) = match &params.outcome {
        CommandWorkerResultV1ParamsOutcome::Succeeded(done) if done.head_commit.is_some() => {
            (NextStep::CheckBranch, CommonQueueTaskStateV1::Review)
        }
        CommandWorkerResultV1ParamsOutcome::Succeeded(_) => {
            (NextStep::Review, CommonQueueTaskStateV1::Review)
        }
        CommandWorkerResultV1ParamsOutcome::Failed(_) => {
            (NextStep::Fail, CommonQueueTaskStateV1::Failed)
        }
    };
    let (queue, task) = state.running_task(worker, lease)?;
    next_attempt_count(queue, task, to, None).ok_or(WorkerRefusal::LeaseEnded)?;
    Ok(ResultDecision::Accepted {
        task_id: lease.task_id.clone(),
        end: LeaseEnd::Result {
            key: key.clone(),
            outcome: params.outcome.clone(),
        },
        next,
    })
}

/// The leases of the queue in `state` that are over and not yet recorded as such: past their
/// duration, of a device that is no longer an enrolled worker of the owner, or whose task left
/// `running`. Applies with the role disabled and the queue stopped too, so no task stays held.
///
/// `leased_task_ids` are the tasks whose current run was handed to a worker
/// ([`crate::queue::ReplayedQueue`]), so a run of the main machine is never ended here.
pub fn leases_to_end(
    state: &MainState<'_>,
    leased_task_ids: &HashSet<CommonIdV1>,
) -> Vec<LeaseEnding> {
    let Some((queue, tasks)) = state.queue else {
        return Vec::new();
    };
    let ending = |(position, lease): (usize, &Lease)| {
        if lease.ended.is_some() || lease.queue_id != queue.id {
            return None;
        }
        let held = tasks.iter().find(|task| {
            task.id == lease.task_id
                && task.state == CommonQueueTaskStateV1::Running
                && leased_task_ids.contains(&task.id)
                && !state.is_superseded(position, lease)
        });
        let enrolled = state.workers.iter().any(|worker| {
            worker.device_id == lease.device_id
                && worker.owner_id == queue.owner_id
                && !worker.revoked
        });
        let end = if lease.is_expired(state.now_secs) {
            LeaseEnd::Expired
        } else if !enrolled || held.is_none() {
            LeaseEnd::Withdrawn
        } else {
            return None;
        };
        // A task with an inconsistent count cannot fail; cancelling it is what a restart does.
        let task_to = held.map(|task| {
            let failed = CommonQueueTaskStateV1::Failed;
            next_attempt_count(queue, task, failed, None)
                .map_or(CommonQueueTaskStateV1::Cancelled, |_| failed)
        });
        Some(LeaseEnding {
            lease_id: lease.granted.lease_id.clone(),
            end,
            task_id: lease.task_id.clone(),
            task_to,
        })
    };
    state.leases.iter().enumerate().filter_map(ending).collect()
}

impl<'a> MainState<'a> {
    fn authorized_worker(
        &self,
        signer: &CommonIdV1,
        named: Option<&CommonIdV1>,
    ) -> Result<&'a Worker, WorkerRefusal> {
        if !self.policy.enabled {
            return Err(WorkerRefusal::RoleDisabled);
        }
        let worker = self
            .workers
            .iter()
            .find(|worker| worker.device_id == *signer && named == Some(signer))
            .ok_or(WorkerRefusal::UnknownWorker)?;
        if worker.revoked {
            return Err(WorkerRefusal::RevokedWorker);
        }
        Ok(worker)
    }

    /// The lease this device already used the key for, to claim it or to end it.
    fn lease_with_key(
        &self,
        device: &CommonIdV1,
        key: &CommonUlidV1,
    ) -> Option<(usize, &'a Lease)> {
        self.leases.iter().enumerate().find(|(_, lease)| {
            let ended_with = match &lease.ended {
                Some(LeaseEnd::Result { key, .. }) => Some(key),
                _ => None,
            };
            lease.device_id == *device && (lease.claim_key == *key || ended_with == Some(key))
        })
    }

    /// The task of the lease at `position` was granted again. A clock set back can make the
    /// earlier, expired lease look live.
    fn is_superseded(&self, position: usize, lease: &Lease) -> bool {
        self.leases[position + 1..]
            .iter()
            .any(|later| later.queue_id == lease.queue_id && later.task_id == lease.task_id)
    }

    /// The task the lease holds, while it is still `running` in a queue of the worker's owner.
    fn running_task(
        &self,
        worker: &Worker,
        lease: &Lease,
    ) -> Result<(&'a RecordTaskQueueV1, &'a RecordQueueTaskV3), WorkerRefusal> {
        let (queue, tasks) = self
            .queue
            .filter(|(queue, _)| queue.id == lease.queue_id && queue.owner_id == worker.owner_id)
            .ok_or(WorkerRefusal::QueueUnavailable)?;
        let task = tasks
            .iter()
            .find(|task| task.id == lease.task_id && task.state == CommonQueueTaskStateV1::Running)
            .ok_or(WorkerRefusal::LeaseEnded)?;
        Ok((queue, task))
    }
}

/// A retry neither spends an attempt nor extends the lease, and never reopens one that is over.
fn replay_claim(
    state: &MainState<'_>,
    worker: &Worker,
    position: usize,
    lease: &Lease,
    params: &CommandWorkerClaimV1Params,
) -> Result<ClaimDecision, WorkerRefusal> {
    let same = lease.claim_key == params.meta.idempotency_key
        && lease.queue_id == params.queue_id
        && lease.offered_aliases == params.workspace_aliases.as_slice()
        && lease.offered_tools == params.tools.as_slice();
    if !same {
        return Err(WorkerRefusal::Conflict);
    }
    if matches!(
        lease.ended,
        Some(LeaseEnd::Result { .. } | LeaseEnd::Withdrawn)
    ) {
        return Err(WorkerRefusal::LeaseEnded);
    }
    if lease.is_expired(state.now_secs) {
        return Err(WorkerRefusal::LeaseExpired);
    }
    if state.is_superseded(position, lease) {
        return Err(WorkerRefusal::LeaseEnded);
    }
    state.running_task(worker, lease)?;
    Ok(ClaimDecision::Replayed(lease.granted.clone()))
}
