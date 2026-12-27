use super::*;
use crate::test_timestamp::is_before;
use Channel::{LocalUi, RemoteDevice, Tray};
use ads_contracts::{CommonUlidV1, EventQueueTaskStateChangedV2Type};

#[path = "queue_tests/admission.rs"]
mod admission;
#[path = "queue_tests/clock_anchor.rs"]
mod clock_anchor;
#[path = "queue_tests/policy_limits.rs"]
mod policy_limits;
#[path = "queue_tests/records.rs"]
mod records;
#[path = "queue_tests/replay_history.rs"]
mod replay_history;
#[path = "queue_tests/replay_integrity.rs"]
mod replay_integrity;
#[path = "queue_tests/restart.rs"]
mod restart;
#[path = "queue_tests/transitions.rs"]
mod transitions;

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

fn device(device: &str, owner: &str, via: Channel) -> AuthenticatedDevice {
    AuthenticatedDevice {
        device_id: id(device),
        owner_id: id(owner),
        via,
    }
}

fn policy() -> QueuePolicy {
    toml::from_str(DEFAULT_POLICY).unwrap()
}

fn task() -> RecordQueueTaskV2 {
    serde_json::from_str(include_str!(
        "../../../contracts/golden/record.queue-task.v2/valid/01-base.json"
    ))
    .unwrap()
}

/// The golden manual request, created by device-01 of owner-01.
fn creation() -> EventQueueTaskCreatedV1 {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/golden/event.queue.task_created.v1/valid/01-base.json"
    ))
    .unwrap();
    value["actor"] = serde_json::json!({ "kind": "device", "id": "device-01" });
    serde_json::from_value(value).unwrap()
}

/// Admission asked by device-01 of owner-01, the owner of every queue in these tests.
fn admit_as_owner<'a>(
    candidate: &EventQueueTaskCreatedV1,
    history: impl IntoIterator<Item = &'a EventQueueTaskCreatedV1>,
    policy: &QueuePolicy,
    now: &CommonTimestampV1,
    anchor: Option<&ClockAnchor>,
) -> Result<(), AdmissionRefusal> {
    let author = device("device-01", "owner-01", LocalUi);
    let owner = id("owner-01");
    let context = AdmissionContext {
        policy,
        now,
        queue_owner: &owner,
        author: Some(&author),
        anchor,
    };
    can_admit_task(candidate, history, &context)
}

fn ts(text: &str) -> CommonTimestampV1 {
    CommonTimestampV1::new(text).unwrap()
}

const DAEMON: (&str, &str) = ("daemon", "core-01");
const OWNER_DEVICE: (&str, &str) = ("device", "device-01");

fn stopped_record(id: CommonIdV1, owner: &AuthenticatedDevice) -> RecordTaskQueueV1 {
    new_stopped(id, owner, &policy()).0
}

type Owned = QueueStreamEvent;

/// The stream of queue-01 owned by owner-01, as JSON until `numbered` gives each event its
/// `seq` (from 1) and an instant `seq` seconds after 03:04:00.
#[derive(Clone)]
struct Stream(Vec<serde_json::Value>);

impl Stream {
    fn new() -> Self {
        Self(Vec::new()).push(
            "created",
            OWNER_DEVICE,
            serde_json::json!({
                "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui", "state": "stopped"
            }),
        )
    }

    fn push(mut self, kind: &str, actor: (&str, &str), data: serde_json::Value) -> Self {
        self.0.push(serde_json::json!({
            "id": "01ARZ3NDEKTSV4RRFFQ69G5FAB",
            "type": format!("urn:ads:event:queue.{kind}:1"),
            "stream": "queue/queue-01",
            "actor": { "kind": actor.0, "id": actor.1 },
            "cause": null,
            "data_class": "internal",
            "data": data,
        }));
        self
    }

    fn enabled(self, actor: (&str, &str)) -> Self {
        self.push(
            "enabled",
            actor,
            serde_json::json!({ "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui" }),
        )
    }

    fn policy_changed(self, policy: &QueuePolicy) -> Self {
        self.policy_changed_by(&device("device-01", "owner-01", LocalUi), None, policy)
    }

    /// `current` is the policy in force, which a remote device may only tighten.
    fn policy_changed_by(
        self,
        author: &AuthenticatedDevice,
        current: Option<&QueuePolicy>,
        policy: &QueuePolicy,
    ) -> Self {
        let seq = self.0.len() as u64;
        let data = change_queue_policy(
            &stopped_record(id("queue-01"), author),
            Some(author),
            current,
            policy,
            seq,
            seq,
        )
        .unwrap();
        self.push(
            "policy_changed",
            ("device", author.device_id.as_str()),
            serde_json::to_value(data).unwrap(),
        )
    }

    fn restart(self) -> Self {
        self.push(
            "stopped",
            DAEMON,
            serde_json::json!({ "queue_id": "queue-01", "reason": "restart" }),
        )
    }

    fn owner_stop(self, actor: (&str, &str), owner: &str) -> Self {
        self.push(
            "stopped",
            actor,
            serde_json::json!({
                "queue_id": "queue-01", "reason": "owner", "owner_id": owner, "via": "tray"
            }),
        )
    }

    /// Manual request of the owner.
    fn admit(self, task: &str, limit: u64) -> Self {
        self.admit_by(OWNER_DEVICE, task, limit, None)
    }

    fn admit_by(
        self,
        actor: (&str, &str),
        task: &str,
        limit: u64,
        origin: Option<serde_json::Value>,
    ) -> Self {
        let mut data = serde_json::to_value(creation()).unwrap()["data"].clone();
        data["task_id"] = task.into();
        data["origin"]["request_id"] = format!("request-{task}").into();
        if let Some(origin) = origin {
            data["origin"] = origin;
        }
        data["attempt_limit"] = limit.into();
        self.push("task_created", actor, data)
    }

    fn change(self, actor: (&str, &str), from: &str, to: &str, attempts: u64) -> Self {
        self.change_of("task-01", actor, from, to, attempts)
    }

    fn change_of(
        self,
        task: &str,
        actor: (&str, &str),
        from: &str,
        to: &str,
        attempts: u64,
    ) -> Self {
        let mut data = serde_json::json!({
            "queue_id": "queue-01", "task_id": task, "from": from, "to": to, "attempts": attempts
        });
        if actor.0 == "device" {
            data["via"] = "tray".into();
        }
        self.push("task_state_changed", actor, data)
    }

    fn started(self) -> Self {
        self.enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .change(DAEMON, "queued", "running", 1)
    }

    fn numbered(self) -> Vec<serde_json::Value> {
        let mut values = self.0;
        for (index, value) in values.iter_mut().enumerate() {
            let seq = index as u64 + 1;
            value["id"] = stream_event_id(seq).as_str().into();
            value["seq"] = seq.into();
            value["ts"] = format!("2030-01-02T03:{:02}:{:02}Z", 4 + seq / 60, seq % 60).into();
        }
        values
    }

    fn replay(self) -> Result<(CommonQueueTaskStateV1, u64), ReplayRefusal> {
        replay_values(self.numbered())
    }
}

fn typed(values: Vec<serde_json::Value>) -> Vec<Owned> {
    values
        .into_iter()
        .map(|value| {
            let envelope: EventEnvelopeV1 = serde_json::from_value(value).unwrap();
            QueueStreamEvent::from_envelope(&envelope).unwrap()
        })
        .collect()
}

fn replay_values(
    values: Vec<serde_json::Value>,
) -> Result<(CommonQueueTaskStateV1, u64), ReplayRefusal> {
    let events = typed(values);
    replay_events(&events, &policy()).map(|task| (task.state, task.attempts))
}

fn stream_event_id(seq: u64) -> CommonUlidV1 {
    CommonUlidV1::new(format!("01ARZ3NDEKTSV4RR{seq:010}")).unwrap()
}

fn replay_events(events: &[Owned], policy: &QueuePolicy) -> Result<ReplayedTask, ReplayRefusal> {
    replay_with_policy(events, Some(policy))
}

fn replay_with_policy(
    events: &[Owned],
    policy: Option<&QueuePolicy>,
) -> Result<ReplayedTask, ReplayRefusal> {
    let mut recorded = events.iter().map(Owned::as_log).peekable();
    if let (Some(policy), Some(QueueLogEvent::Created(created))) =
        (policy, recorded.peek().copied())
    {
        let mut envelope = serde_json::to_value(created).unwrap();
        envelope["type"] = "urn:ads:event:queue.created:2".into();
        envelope["data"]["policy"] = serde_json::to_value(policy.event_data()).unwrap();
        let first = typed(vec![envelope]).pop().unwrap();
        recorded.next();
        return replay_task(
            &id("task-01"),
            std::iter::once(first.as_log()).chain(recorded),
            registry,
        );
    }
    replay_task(&id("task-01"), recorded, registry)
}

/// device-01 belongs to owner-01; phone-01 too, until it is revoked at 03:04:07; device-02
/// belongs to owner-02; moved-01 moves from owner-02 to owner-01 at 03:04:03.
fn registry(device: &CommonIdV1, at: &CommonTimestampV1) -> Option<CommonIdV1> {
    let before = |limit| is_before(at, limit);
    match device.as_str() {
        "device-01" => Some(id("owner-01")),
        "phone-01" if before("2030-01-02T03:04:07Z") => Some(id("owner-01")),
        "device-02" => Some(id("owner-02")),
        "moved-01" if before("2030-01-02T03:04:03Z") => Some(id("owner-02")),
        "moved-01" => Some(id("owner-01")),
        _ => None,
    }
}

/// Admission of `task` at `at`; a manual request comes from device-01, any other origin from
/// the daemon.
fn admitted(task: &str, origin: serde_json::Value, at: &str) -> EventQueueTaskCreatedV1 {
    let mut value = serde_json::to_value(creation()).unwrap();
    if origin["kind"] != "manual" {
        value["actor"] = serde_json::json!({ "kind": "daemon", "id": "core-01" });
    }
    value["data"]["task_id"] = task.into();
    value["data"]["origin"] = origin;
    value["ts"] = at.into();
    serde_json::from_value(value).unwrap()
}

fn with_seq(event: EventQueueTaskCreatedV1, seq: u64) -> EventQueueTaskCreatedV1 {
    let mut value = serde_json::to_value(event).unwrap();
    value["seq"] = seq.into();
    serde_json::from_value(value).unwrap()
}

fn rule(rule: &str, target: &str) -> serde_json::Value {
    serde_json::json!({ "kind": "bug_rule", "rule_id": rule, "target_id": target })
}

fn manual(request: &str) -> serde_json::Value {
    serde_json::json!({ "kind": "manual", "request_id": request })
}

fn issue(number: u64) -> serde_json::Value {
    serde_json::json!({ "kind": "issue", "ref": number })
}

fn windowed() -> QueuePolicy {
    QueuePolicy {
        window_seconds: NonZeroU64::new(3600).unwrap(),
        window_admissions: NonZeroUsize::new(3).unwrap(),
        manual_window_admissions: NonZeroUsize::new(2).unwrap(),
        bug_rule_window_admissions: NonZeroUsize::new(2).unwrap(),
        ..policy()
    }
}

/// Admits at the candidate's own instant, as a producer stamping with the core clock does.
fn admit_now(
    candidate: &EventQueueTaskCreatedV1,
    history: &[EventQueueTaskCreatedV1],
) -> Result<(), AdmissionRefusal> {
    admit_as_owner(candidate, history, &windowed(), &candidate.ts, None)
}

fn manual_at(task: &str, at: &str, seq: u64) -> EventQueueTaskCreatedV1 {
    with_seq(admitted(task, manual(&format!("request-{task}")), at), seq)
}

fn one_manual() -> QueuePolicy {
    QueuePolicy {
        manual_window_admissions: NonZeroUsize::new(1).unwrap(),
        ..windowed()
    }
}

/// owner-01 re-anchors queue-01 from device-01 at `at`, through `seq`, the last of the stream.
fn owner_anchor(at: &str, seq: u64) -> ClockAnchor {
    let owner = device("device-01", "owner-01", Tray);
    let queue = stopped_record(id("queue-01"), &owner);
    reanchor_admission_clock(&queue, Some(&owner), &ts(at), seq, seq).unwrap()
}

/// Admits at the candidate's own instant with `anchor`.
fn admit_anchored(
    candidate: &EventQueueTaskCreatedV1,
    history: &[EventQueueTaskCreatedV1],
    policy: &QueuePolicy,
    anchor: &ClockAnchor,
) -> Result<(), AdmissionRefusal> {
    admit_as_owner(candidate, history, policy, &candidate.ts, Some(anchor))
}
