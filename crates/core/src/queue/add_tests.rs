use super::*;
use serde_json::json;

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

fn event(value: serde_json::Value) -> QueueStreamEvent {
    let envelope = serde_json::from_value(value).unwrap();
    QueueStreamEvent::from_envelope(&envelope).unwrap()
}

fn created(manual_window: u64) -> QueueStreamEvent {
    event(json!({
        "id": "01ARZ3NDEKTSV4RRFFQ69G5FAB", "type": "urn:ads:event:queue.created:2",
        "ts": "2030-01-02T03:04:05Z", "stream": "queue/queue-01", "seq": 1,
        "actor": {"kind": "device", "id": "device-01"}, "cause": null, "data_class": "internal",
        "data": {
            "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui", "state": "stopped",
            "policy": {
                "attempt_limit": 2, "admission_limit": 1000, "window_seconds": 3600,
                "window_admissions": 10, "manual_window_admissions": manual_window,
                "bug_rule_window_admissions": 3, "clock_skew_seconds": 5,
                "clock_rewind_seconds": 300, "host_confirm_seconds": 60
            }
        }
    }))
}

fn queue() -> RecordTaskQueueV1 {
    serde_json::from_value(json!({
        "version": 1, "id": "queue-01", "owner_id": "owner-01", "state": "stopped"
    }))
    .unwrap()
}

fn now(text: &str) -> CommonTimestampV1 {
    CommonTimestampV1::new(text).unwrap()
}

struct Ask {
    request: CommonIdV1,
    task: CommonIdV1,
    alias: CommonWorkdirAliasV1,
    title: CommonQueueTaskTitleV1,
    tool: CommonIdV1,
}

fn ask(request: &str, title: &str) -> Ask {
    Ask {
        request: id(request),
        task: id(&format!("task-{request}")),
        alias: CommonWorkdirAliasV1::new("docs").unwrap(),
        title: CommonQueueTaskTitleV1::try_from(title.to_owned()).unwrap(),
        tool: id("claude"),
    }
}

fn admit(
    log: &[QueueStreamEvent],
    owner: &str,
    ask: &Ask,
    at: &str,
) -> Result<ManualTaskAdmission, ManualTaskRefusal> {
    let queue = queue();
    let (owner, device) = (id(owner), id("device-01"));
    let request = ManualTaskRequest {
        queue: &queue,
        owner_id: &owner,
        device_id: &device,
        request_id: &ask.request,
        task_id: &ask.task,
        workspace_alias: &ask.alias,
        title: &ask.title,
        tool: &ask.tool,
    };
    admit_manual_task(log, &request, &now(at))
}

fn stored(admission: ManualTaskAdmission, at: &str) -> QueueStreamEvent {
    let ManualTaskAdmission::Created { seq, data } = admission else {
        panic!("a task was expected");
    };
    event(json!({
        "id": "01ARZ3NDEKTSV4RRFFQ69G5FAC", "type": "urn:ads:event:queue.task_created:4",
        "ts": at, "stream": "queue/queue-01", "seq": seq,
        "actor": {"kind": "device", "id": "device-01"}, "cause": null, "data_class": "internal",
        "data": serde_json::to_value(data).unwrap()
    }))
}

#[test]
fn a_manual_task_is_admitted_with_the_policy_ceiling_and_the_next_seq() {
    let first = ask("request-1", "Fix the parser");
    let Ok(ManualTaskAdmission::Created { seq, data }) =
        admit(&[created(10)], "owner-01", &first, "2030-01-02T03:05:00Z")
    else {
        panic!("admitted");
    };
    assert_eq!(seq, 2);
    assert_eq!(data.attempt_limit.get(), 2);
    assert_eq!(data.tool, id("claude"));
    assert_eq!(data.task_id, id("task-request-1"));
}

#[test]
fn the_same_request_repeats_without_a_second_task() {
    let first = ask("request-1", "Fix the parser");
    let at = "2030-01-02T03:05:00Z";
    let log = [
        created(10),
        stored(admit(&[created(10)], "owner-01", &first, at).unwrap(), at),
    ];
    let again = Ask {
        task: id("task-other"),
        ..ask("request-1", "Fix the parser")
    };
    assert_eq!(
        admit(&log, "owner-01", &again, "2030-01-02T03:06:00Z"),
        Ok(ManualTaskAdmission::Repeated)
    );
    let changed = ask("request-1", "Another title");
    assert_eq!(
        admit(&log, "owner-01", &changed, "2030-01-02T03:06:00Z"),
        Err(ManualTaskRefusal::OriginConflict)
    );
}

#[test]
fn a_request_recorded_without_title_and_tool_never_reads_as_repeated() {
    let legacy = event(json!({
        "id": "01ARZ3NDEKTSV4RRFFQ69G5FAC", "type": "urn:ads:event:queue.task_created:3",
        "ts": "2030-01-02T03:05:00Z", "stream": "queue/queue-01", "seq": 2,
        "actor": {"kind": "device", "id": "device-01"}, "cause": null, "data_class": "internal",
        "data": {
            "queue_id": "queue-01", "task_id": "task-request-1", "attempt_limit": 2,
            "origin": {"kind": "manual", "request_id": "request-1"},
            "workspace_alias": "docs", "state": "queued", "attempts": 0
        }
    }));
    assert_eq!(
        admit(
            &[created(10), legacy],
            "owner-01",
            &ask("request-1", "Fix the parser"),
            "2030-01-02T03:06:00Z",
        ),
        Err(ManualTaskRefusal::OriginConflict)
    );
}

#[test]
fn a_reused_request_with_another_alias_conflicts_instead_of_admitting() {
    let first = ask("request-1", "Fix the parser");
    let at = "2030-01-02T03:05:00Z";
    let log = [
        created(10),
        stored(admit(&[created(10)], "owner-01", &first, at).unwrap(), at),
    ];
    let moved = Ask {
        alias: CommonWorkdirAliasV1::new("other").unwrap(),
        ..ask("request-1", "Fix the parser")
    };
    assert_eq!(
        admit(&log, "owner-01", &moved, "2030-01-02T03:06:00Z"),
        Err(ManualTaskRefusal::OriginConflict)
    );
}

#[test]
fn a_device_of_another_owner_is_refused() {
    assert_eq!(
        admit(
            &[created(10)],
            "owner-02",
            &ask("request-1", "Fix the parser"),
            "2030-01-02T03:05:00Z"
        ),
        Err(ManualTaskRefusal::NotOwner)
    );
}

#[test]
fn the_manual_window_of_the_recorded_policy_limits_new_requests() {
    let at = "2030-01-02T03:05:00Z";
    let log = [
        created(1),
        stored(
            admit(
                &[created(1)],
                "owner-01",
                &ask("request-1", "First task"),
                at,
            )
            .unwrap(),
            at,
        ),
    ];
    assert_eq!(
        admit(
            &log,
            "owner-01",
            &ask("request-2", "Second task"),
            "2030-01-02T03:06:00Z"
        ),
        Err(ManualTaskRefusal::Admission(AdmissionRefusal::WindowFull))
    );
    assert!(matches!(
        admit(
            &log,
            "owner-01",
            &ask("request-2", "Second task"),
            "2030-01-02T04:06:00Z"
        ),
        Ok(ManualTaskAdmission::Created { seq: 3, .. })
    ));
}

#[test]
fn a_queue_without_a_recorded_policy_uses_the_bundled_one() {
    let legacy = event(json!({
        "id": "01ARZ3NDEKTSV4RRFFQ69G5FAB", "type": "urn:ads:event:queue.created:1",
        "ts": "2030-01-02T03:04:05Z", "stream": "queue/queue-01", "seq": 1,
        "actor": {"kind": "device", "id": "device-01"}, "cause": null, "data_class": "internal",
        "data": {
            "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui", "state": "stopped"
        }
    }));
    let Ok(ManualTaskAdmission::Created { data, .. }) = admit(
        &[legacy],
        "owner-01",
        &ask("request-1", "Fix the parser"),
        "2030-01-02T03:05:00Z",
    ) else {
        panic!("admitted");
    };
    assert_eq!(data.attempt_limit.get(), 2);
}

#[test]
fn an_unreadable_stream_is_refused() {
    assert_eq!(
        admit(
            &[],
            "owner-01",
            &ask("request-1", "Fix the parser"),
            "2030-01-02T03:05:00Z"
        ),
        Err(ManualTaskRefusal::Unreadable)
    );
}
