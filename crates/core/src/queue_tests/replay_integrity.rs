use super::*;

#[test]
fn the_registry_changes_the_owner_at_the_instant_itself() {
    for (device, at, owner) in [
        ("phone-01", "2030-01-02T03:04:06.999999Z", Some("owner-01")),
        ("phone-01", "2030-01-02T03:04:07Z", None),
        ("phone-01", "2030-01-02T03:04:07.0Z", None),
        ("phone-01", "2030-01-02T03:04:07.000001Z", None),
        ("moved-01", "2030-01-02T03:04:02.999999Z", Some("owner-02")),
        ("moved-01", "2030-01-02T03:04:03Z", Some("owner-01")),
        ("moved-01", "2030-01-02T03:04:03.0Z", Some("owner-01")),
        ("moved-01", "2030-01-02T03:04:03.000001Z", Some("owner-01")),
    ] {
        let found = registry(&id(device), &ts(at));
        assert_eq!(found, owner.map(id), "{device} {at}");
    }
}

#[test]
fn replay_rejects_reset_attempts_and_uses_the_creation_ceiling() {
    let start = || {
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 1)
            .change(DAEMON, "queued", "running", 1)
    };
    let failed = || start().change(DAEMON, "running", "failed", 1);
    assert_eq!(failed().replay(), Ok((Failed, 1)));
    assert_eq!(
        start().change(DAEMON, "running", "failed", 0).replay(),
        Err(ReplayRefusal::InvalidChange)
    );
    assert_eq!(
        failed().change(DAEMON, "failed", "queued", 1).replay(),
        Err(ReplayRefusal::InvalidChange)
    );
}

#[test]
fn replay_accepts_done_only_from_a_device_of_the_queue_owner() {
    for (actor, expected) in [
        (("device", "phone-01"), Ok((Done, 1))),
        (OWNER_DEVICE, Ok((Done, 1))),
        (("device", "device-02"), Err(ReplayRefusal::NotOwnerDevice)),
        (("device", "unknown-01"), Err(ReplayRefusal::NotOwnerDevice)),
    ] {
        let stream = Stream::new()
            .started()
            .change(DAEMON, "running", "review", 1)
            .change(actor, "review", "done", 1);
        assert_eq!(stream.replay(), expected, "{actor:?}");
    }
}

#[test]
fn replay_requires_the_enabled_queue_when_a_task_starts() {
    assert_eq!(Stream::new().started().replay(), Ok((Running, 1)));
    let never_enabled = Stream::new()
        .admit("task-01", 2)
        .change(DAEMON, "queued", "running", 1);
    assert_eq!(never_enabled.replay(), Err(ReplayRefusal::QueueStopped));
    let restarted = Stream::new()
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .restart()
        .change(DAEMON, "queued", "running", 1);
    assert_eq!(restarted.replay(), Err(ReplayRefusal::QueueStopped));
    let enabled_again = Stream::new()
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .restart()
        .enabled(OWNER_DEVICE)
        .change(DAEMON, "queued", "running", 1);
    assert_eq!(enabled_again.replay(), Ok((Running, 1)));
}

#[test]
fn replay_refuses_a_log_with_a_missing_event() {
    let mut values = Stream::new()
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .restart()
        .change(DAEMON, "queued", "running", 1)
        .numbered();
    assert_eq!(
        replay_values(values.clone()),
        Err(ReplayRefusal::QueueStopped)
    );
    values.remove(3);
    assert_eq!(replay_values(values), Err(ReplayRefusal::SeqGap));

    let mut repeated = Stream::new().started().numbered();
    repeated[3]["seq"] = 3.into();
    assert_eq!(replay_values(repeated), Err(ReplayRefusal::SeqGap));
    let mut late_start = Stream::new().started().numbered();
    for value in &mut late_start {
        value["seq"] = (value["seq"].as_u64().unwrap() + 1).into();
    }
    assert_eq!(
        replay_values(late_start),
        Err(ReplayRefusal::NotFromCreation)
    );
}

#[test]
fn replay_refuses_a_second_creation_and_a_missing_one() {
    let mut no_queue = Stream::new().started().numbered();
    no_queue.remove(0);
    assert_eq!(replay_values(no_queue), Err(ReplayRefusal::NotFromCreation));
    let twice = Stream::new().started().push(
        "created",
        OWNER_DEVICE,
        serde_json::json!({
            "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui", "state": "stopped"
        }),
    );
    assert_eq!(twice.replay(), Err(ReplayRefusal::NotFromCreation));
    assert_eq!(
        Stream::new().started().admit("task-01", 2).replay(),
        Err(ReplayRefusal::TaskCreation)
    );
    assert_eq!(
        Stream::new().enabled(OWNER_DEVICE).replay(),
        Err(ReplayRefusal::TaskCreation)
    );
    let unknown_task = Stream::new()
        .enabled(OWNER_DEVICE)
        .change(DAEMON, "queued", "running", 1);
    assert_eq!(unknown_task.replay(), Err(ReplayRefusal::TaskCreation));
}

#[test]
fn replay_refuses_events_of_another_queue_or_stream() {
    let mut other_queue = Stream::new().started().numbered();
    other_queue[2]["data"]["queue_id"] = "queue-02".into();
    other_queue[2]["stream"] = "queue/queue-02".into();
    assert_eq!(replay_values(other_queue), Err(ReplayRefusal::ForeignEvent));
    let mut other_stream = Stream::new().started().numbered();
    other_stream[1]["stream"] = "queue/queue-02".into();
    assert_eq!(
        replay_values(other_stream),
        Err(ReplayRefusal::ForeignEvent)
    );
    let mut created_elsewhere = Stream::new().started().numbered();
    created_elsewhere[0]["stream"] = "queue/queue-02".into();
    assert_eq!(
        replay_values(created_elsewhere),
        Err(ReplayRefusal::ForeignEvent)
    );
}

#[test]
fn replay_refuses_queue_changes_outside_the_owner_devices() {
    let base = || Stream::new().admit("task-01", 2);
    assert_eq!(
        base().enabled(("device", "device-02")).replay(),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    let mut foreign_owner = base().enabled(OWNER_DEVICE).numbered();
    foreign_owner[2]["data"]["owner_id"] = "owner-02".into();
    assert_eq!(
        replay_values(foreign_owner),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    assert_eq!(
        base()
            .owner_stop(("device", "device-02"), "owner-01")
            .replay(),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    assert_eq!(
        base().owner_stop(OWNER_DEVICE, "owner-02").replay(),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    assert_eq!(
        base().owner_stop(OWNER_DEVICE, "owner-01").replay(),
        Ok((Queued, 0))
    );
    let mut created_by_other = Stream::new().admit("task-01", 2).numbered();
    created_by_other[0]["actor"]["id"] = "device-02".into();
    assert_eq!(
        replay_values(created_by_other),
        Err(ReplayRefusal::NotOwnerDevice)
    );
}

#[test]
fn replay_refuses_a_task_change_by_a_device_of_another_owner() {
    let other = ("device", "device-02");
    assert_eq!(
        Stream::new()
            .started()
            .change(other, "running", "cancelled", 1)
            .replay(),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    let review = || {
        Stream::new()
            .started()
            .change(DAEMON, "running", "review", 1)
    };
    assert_eq!(
        review().change(other, "review", "failed", 1).replay(),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    assert_eq!(
        review()
            .change(("agent", "agent-01"), "review", "cancelled", 1)
            .replay(),
        Ok((Cancelled, 1))
    );
}

#[test]
fn replay_refuses_a_manual_request_outside_the_owner_devices() {
    let agent = ("agent", "agent-01");
    for actor in [DAEMON, agent, ("device", "device-02")] {
        let own = Stream::new().admit_by(actor, "task-01", 2, None);
        assert_eq!(
            own.replay(),
            Err(ReplayRefusal::NotOwnerDevice),
            "{actor:?}"
        );
        let other_task = Stream::new()
            .admit("task-01", 2)
            .admit_by(actor, "task-02", 2, None);
        assert_eq!(
            other_task.replay(),
            Err(ReplayRefusal::NotOwnerDevice),
            "{actor:?}"
        );
    }
    let from_issue = Stream::new().admit_by(
        DAEMON,
        "task-01",
        2,
        Some(serde_json::json!({ "kind": "issue", "ref": 1 })),
    );
    assert_eq!(from_issue.replay(), Ok((Queued, 0)));
}

#[test]
fn replay_reads_the_device_owner_at_the_instant_of_each_event() {
    // moved-01 belongs to owner-02 until 03:04:03, so its enable at seq 2 is refused.
    let early = Stream::new()
        .enabled(("device", "moved-01"))
        .admit("task-01", 2);
    assert_eq!(early.replay(), Err(ReplayRefusal::NotOwnerDevice));
    let late = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .enabled(("device", "moved-01"));
    assert_eq!(late.replay(), Ok((Queued, 0)));

    // phone-01 is revoked at 03:04:07: its acceptance at seq 6 stays valid, at seq 7 it is not.
    let accepted = |padding: bool| {
        let mut stream = Stream::new()
            .started()
            .change(DAEMON, "running", "review", 1);
        if padding {
            stream = stream.admit("task-02", 2);
        }
        stream
            .change(("device", "phone-01"), "review", "done", 1)
            .replay()
    };
    assert_eq!(accepted(false), Ok((Done, 1)));
    assert_eq!(accepted(true), Err(ReplayRefusal::NotOwnerDevice));
}

#[test]
fn replay_lets_a_kept_task_finish_after_a_restart() {
    let kept = Stream::new()
        .started()
        .restart()
        .change(DAEMON, "running", "review", 1);
    assert_eq!(kept.replay(), Ok((Review, 1)));
    let other_task = Stream::new()
        .started()
        .admit("task-02", 2)
        .change_of("task-02", DAEMON, "queued", "running", 1);
    assert_eq!(other_task.replay(), Ok((Running, 1)));
}

#[test]
fn replay_of_an_empty_log_or_a_log_without_tasks_is_refused_or_empty() {
    let none: Vec<Owned> = Vec::new();
    assert_eq!(
        replay_queue(none.iter().map(Owned::as_log), registry),
        Err(ReplayRefusal::NotFromCreation)
    );
    assert_eq!(
        replay_task(&id("task-01"), none.iter().map(Owned::as_log), registry).map(|t| t.state),
        Err(ReplayRefusal::NotFromCreation)
    );
    let created_only = typed(Stream::new().numbered());
    assert_eq!(
        replay_task(
            &id("task-01"),
            created_only.iter().map(Owned::as_log),
            registry
        )
        .map(|t| t.state),
        Err(ReplayRefusal::TaskCreation)
    );
    let enabled = typed(Stream::new().enabled(OWNER_DEVICE).numbered());
    let queue = replay_queue(enabled.iter().map(Owned::as_log), registry).unwrap();
    assert!(queue.tasks.is_empty());
}

#[test]
fn a_repeated_task_id_is_refused_even_with_the_same_request_or_after_the_task_ended() {
    let same_request = Stream::new()
        .admit("task-01", 2)
        .admit("task-01", 2)
        .numbered();
    assert_eq!(
        replay_queue(typed(same_request).iter().map(Owned::as_log), registry),
        Err(ReplayRefusal::TaskCreation)
    );
    let after_cancel = Stream::new()
        .admit("task-01", 2)
        .change(OWNER_DEVICE, "queued", "cancelled", 0)
        .admit("task-01", 2);
    assert_eq!(after_cancel.replay(), Err(ReplayRefusal::TaskCreation));
}

#[test]
fn stopping_the_queue_leaves_a_running_task_running_until_it_is_settled() {
    let stopped = Stream::new().started().owner_stop(OWNER_DEVICE, "owner-01");
    assert_eq!(stopped.clone().replay(), Ok((Running, 1)));
    let settled = stopped.clone().change(DAEMON, "running", "failed", 1);
    assert_eq!(settled.replay(), Ok((Failed, 1)));
    let retried = stopped
        .change(DAEMON, "running", "failed", 1)
        .change(DAEMON, "failed", "queued", 1)
        .change(DAEMON, "queued", "running", 2);
    assert_eq!(retried.replay(), Err(ReplayRefusal::QueueStopped));
}

#[test]
fn a_task_added_after_a_stop_waits_queued_until_the_queue_is_enabled_again() {
    let added = Stream::new()
        .enabled(OWNER_DEVICE)
        .owner_stop(OWNER_DEVICE, "owner-01")
        .admit("task-01", 2);
    assert_eq!(added.clone().replay(), Ok((Queued, 0)));
    let early = added.clone().change(DAEMON, "queued", "running", 1);
    assert_eq!(early.replay(), Err(ReplayRefusal::QueueStopped));
    let resumed = added
        .enabled(OWNER_DEVICE)
        .change(DAEMON, "queued", "running", 1);
    assert_eq!(resumed.replay(), Ok((Running, 1)));
}
