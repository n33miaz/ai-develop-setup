//! Guards for fixed defects around the core clock moving ahead, back or standing still.

mod common;

use ads_contracts::{CommonIdV1, CommonTimestampV1, EventEnvelopeV1};
use ads_core::gate::{
    Action, Event, GateHistory, OperationRequest, State, TransitionError, Ulid, classify, replay,
};
use ads_core::queue::{AdmissionRefusal, QueueStreamEvent, ReplayRefusal, replay_queue};
use common::{POSIX_HOME, POSIX_ROOT, at, id, meta, plan, policy};
use serde_json::{Value, json};

const TARGET: &str = "/home/user-a/work/proj/build";

fn queue_event(seq: u64, kind: &str, ts: &str, actor: &str, data: Value) -> QueueStreamEvent {
    let envelope: EventEnvelopeV1 = serde_json::from_value(json!({
        "id": format!("01ARZ3NDEKTSV4RR{seq:010}"),
        "type": format!("urn:ads:event:queue.{kind}"),
        "ts": ts,
        "stream": "queue/queue-01",
        "seq": seq,
        "actor": { "kind": actor, "id": if actor == "device" { "device-01" } else { "core-01" } },
        "cause": null,
        "data_class": "internal",
        "data": data,
    }))
    .unwrap();
    QueueStreamEvent::from_envelope(&envelope).unwrap()
}

fn creation(seq: u64, ts: &str) -> QueueStreamEvent {
    let data = json!({
        "queue_id": "queue-01", "task_id": format!("task-{seq}"), "attempt_limit": 2,
        "origin": { "kind": "manual", "request_id": format!("request-{seq}") },
        "workspace_alias": "docs", "state": "queued", "attempts": 0
    });
    queue_event(seq, "task_created:1", ts, "device", data)
}

fn owner(device: &CommonIdV1, _: &CommonTimestampV1) -> Option<CommonIdV1> {
    (device.as_str() == "device-01").then(|| CommonIdV1::new("owner-01").unwrap())
}

/// Issue #132: a clock anchor moves only the creations stamped beyond the skew tolerance. One
/// exactly at the limit keeps its place, so a later creation behind it is still refused.
#[test]
fn clock_anchor_moves_only_creations_beyond_the_skew_tolerance() {
    let behind = Err(ReplayRefusal::Admission(
        AdmissionRefusal::BehindLastAdmission,
    ));
    // The earlier creation relative to a candidate stamped at 03:30:00, with 5 s of skew.
    for (earlier, expected) in [
        ("2030-01-02T03:29:59Z", Ok(2)),
        ("2030-01-02T03:30:00Z", Ok(2)),
        ("2030-01-02T03:30:05Z", behind),
        ("2030-01-02T03:30:06Z", Ok(2)),
        ("2031-01-02T03:30:00Z", Ok(2)),
    ] {
        let policy = json!({
            "attempt_limit": 2, "admission_limit": 1000, "window_seconds": 3600,
            "window_admissions": 10, "manual_window_admissions": 10,
            "bug_rule_window_admissions": 3, "clock_skew_seconds": 5,
            "clock_rewind_seconds": 0, "host_confirm_seconds": 60
        });
        let queue = json!({
            "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui",
            "state": "stopped", "policy": policy
        });
        let anchor = json!({ "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui" });
        let log = [
            queue_event(1, "created:2", "2030-01-02T03:00:00Z", "device", queue),
            creation(2, earlier),
            queue_event(
                3,
                "clock_reanchored:1",
                "2030-01-02T03:00:00Z",
                "device",
                anchor,
            ),
            creation(4, "2030-01-02T03:30:00Z"),
        ];
        let replayed = replay_queue(log.iter().map(QueueStreamEvent::as_log), owner)
            .map(|queue| queue.tasks.len());
        assert_eq!(replayed, expected, "earlier creation at {earlier}");
    }
}

/// Issue #203: the second written as `23:59:60` counts when a rewind crosses into the day before.
#[test]
fn gate_rewind_tolerance_counts_an_explicit_leap_second() {
    for (tolerance, expected) in [(4, Err(TransitionError::OutOfOrder)), (5, Ok(()))] {
        let overrides = format!("gate_clock_rewind_seconds = {tolerance}");
        let plan = plan(OperationRequest::Delete, POSIX_ROOT, &[TARGET]);
        let verdict = classify(&plan, &policy(POSIX_HOME, &overrides)).unwrap();
        let (action, ..) =
            Action::plan(id("action-1"), &verdict, meta("2030-01-01T00:00:04Z", 1)).unwrap();
        let started = action
            .authorize(verdict.plan(), meta("2029-12-31T23:59:60Z", 2))
            .map(|_| ())
            .map_err(|refused| refused.error);
        assert_eq!(started, expected, "tolerance of {tolerance} s");
    }
}

/// Issues #567 and #203: the failure recorded at restart is never dated before the last step,
/// even when the clock moved back while the daemon was down.
#[test]
fn restart_failure_is_never_dated_before_the_last_step() {
    const LAST: &str = "2030-01-02T03:04:05Z";
    for (clock, expected) in [
        ("2030-01-02T03:05:05Z", "2030-01-02T03:05:05Z"),
        (LAST, LAST),
        ("2030-01-02T03:03:05Z", LAST),
    ] {
        let plan = plan(OperationRequest::Delete, POSIX_ROOT, &[TARGET]);
        let verdict = classify(&plan, &policy(POSIX_HOME, "")).unwrap();
        let (_, first, record) = Action::plan(id("action-1"), &verdict, meta(LAST, 1)).unwrap();
        let mut history = GateHistory {
            plan: record,
            events: vec![first],
        };
        let restart_id = Ulid::new("01ARZ3NDEKTSV4RRFFQ69G5FAC").unwrap();
        let failure = history.restart_failure(restart_id, at(clock)).unwrap();
        assert!(matches!(failure, Event::ActionFailed(_)));
        assert_eq!(failure.ts(), &at(expected), "clock at {clock}");
        history.events.push(failure);
        assert_eq!(replay(&history.events).unwrap().state, State::Failed);
    }
}
