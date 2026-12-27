use super::*;

#[test]
fn queue_changes_require_the_authenticated_owner_and_enable_is_local() {
    let owner = device("device-01", "owner-01", LocalUi);
    let remote = device("phone-01", "owner-01", RemoteDevice);
    let other = device("device-01", "owner-02", Tray);
    let queue = stopped_record(id("queue-01"), &owner);
    assert_eq!(queue.state, Stopped);
    assert_eq!(queue.owner_id, id("owner-01"));
    for (device, state, refusal) in [
        (None, Enabled, QueueRefusal::Unauthenticated),
        (Some(&other), Enabled, QueueRefusal::NotOwner),
        (Some(&remote), Enabled, QueueRefusal::RemoteEnable),
        (Some(&owner), Stopped, QueueRefusal::Unchanged),
    ] {
        assert_eq!(
            change_queue_state(&queue, device, state).err(),
            Some(refusal)
        );
    }
    let (enabled, event, actor) = change_queue_state(&queue, Some(&owner), Enabled).unwrap();
    assert_eq!(enabled.state, Enabled);
    assert_eq!(
        event,
        QueueStateEvent::Enabled(EventQueueEnabledV1Data {
            queue_id: id("queue-01"),
            owner_id: id("owner-01"),
            via: EventQueueEnabledV1DataVia::LocalUi,
        })
    );
    assert_eq!(actor.device_id(), &id("device-01"));
    assert_eq!(actor.owner_id(), &queue.owner_id);
    assert_eq!(actor.via(), LocalUi);
    assert_eq!(
        change_queue_state(&enabled, None, Stopped).err(),
        Some(QueueRefusal::Unauthenticated)
    );
    assert_eq!(
        change_queue_state(&enabled, Some(&other), Stopped).err(),
        Some(QueueRefusal::NotOwner)
    );
    let (stopped, event, by) = change_queue_state(&enabled, Some(&remote), Stopped).unwrap();
    assert_eq!(stopped.state, Stopped);
    assert_eq!(by.device_id(), &id("phone-01"));
    assert_eq!(
        event,
        QueueStateEvent::Stopped(EventQueueStoppedV1Data {
            queue_id: id("queue-01"),
            reason: EventQueueStoppedV1DataReason::Owner,
            owner_id: Some(id("owner-01")),
            via: Some(EventQueueStoppedV1DataVia::RemoteDevice),
        })
    );
}

#[test]
fn an_owner_stop_is_never_recorded_for_a_stopped_queue() {
    let owner = device("device-01", "owner-01", LocalUi);
    let stopped = stopped_record(id("queue-01"), &owner);
    for device in [&owner, &device("phone-01", "owner-01", RemoteDevice)] {
        assert_eq!(
            change_queue_state(&stopped, Some(device), Stopped).err(),
            Some(QueueRefusal::Unchanged)
        );
    }
}

#[test]
fn the_core_channel_maps_to_each_event_via() {
    assert_eq!(LocalUi.created_via(), EventQueueCreatedV2DataVia::LocalUi);
    assert_eq!(
        RemoteDevice.created_via(),
        EventQueueCreatedV2DataVia::RemoteDevice
    );
    assert_eq!(Tray.enabled_via(), Some(EventQueueEnabledV1DataVia::Tray));
    assert_eq!(RemoteDevice.enabled_via(), None);
    assert_eq!(Tray.stopped_via(), EventQueueStoppedV1DataVia::Tray);
    assert_eq!(
        RemoteDevice.task_via(),
        EventQueueTaskStateChangedV2DataVia::RemoteDevice
    );
}

#[test]
fn restart_and_automatic_stops_record_the_daemon_reason() {
    let owner = device("device-01", "owner-01", LocalUi);
    let stopped = stopped_record(id("queue-01"), &owner);
    let enabled = change_queue_state(&stopped, Some(&owner), Enabled)
        .unwrap()
        .0;
    let (restored, event) = restore_stopped(enabled.clone(), None);
    assert_eq!(restored.state, Stopped);
    let event = event.unwrap();
    assert_eq!(event.reason, EventQueueStoppedV1DataReason::Restart);
    assert_eq!(event.queue_id, enabled.id);
    assert_eq!((event.owner_id, event.via), (None, None));
    assert_eq!(
        restore_stopped(stopped.clone(), None),
        (stopped.clone(), None)
    );
    assert_eq!(
        restore_stopped(stopped.clone(), Some(Stopped)),
        (stopped.clone(), None)
    );
    let (after_crash, event) = restore_stopped(stopped.clone(), Some(Enabled));
    assert_eq!(after_crash.state, Stopped);
    assert_eq!(
        event.map(|data| data.reason),
        Some(EventQueueStoppedV1DataReason::Restart)
    );
    for (cause, reason) in [
        (AutomaticStop::Budget, EventQueueStoppedV1DataReason::Budget),
        (
            AutomaticStop::Resources,
            EventQueueStoppedV1DataReason::Resources,
        ),
    ] {
        let (after, event) = stop_automatically(&enabled, cause);
        assert_eq!(after.state, Stopped);
        assert_eq!(event.map(|data| data.reason), Some(reason));
    }
}

#[test]
fn task_transitions_cover_every_state_at_each_attempt_boundary() {
    let owner = device("device-01", "owner-01", LocalUi);
    let mut task = task();
    let stopped = stopped_record(task.queue_id.clone(), &owner);
    let queue = change_queue_state(&stopped, Some(&owner), Enabled)
        .unwrap()
        .0;
    let states = [Queued, Running, Review, Failed, Done, Cancelled];
    let transitions: [(CommonQueueTaskStateV1, &[_]); 6] = [
        (
            Queued,
            &[
                (Running, [Some(1), Some(2), None, None]),
                (Cancelled, [Some(0), Some(1), Some(2), Some(3)]),
            ],
        ),
        (
            Running,
            &[
                (Review, [None, Some(1), Some(2), None]),
                (Failed, [None, Some(1), Some(2), None]),
                (Cancelled, [Some(0), Some(1), Some(2), Some(3)]),
            ],
        ),
        (
            Review,
            &[
                (Done, [None, Some(1), Some(2), None]),
                (Failed, [None, Some(1), Some(2), None]),
                (Cancelled, [Some(0), Some(1), Some(2), Some(3)]),
            ],
        ),
        (
            Failed,
            &[
                (Queued, [None, Some(1), None, None]),
                (Cancelled, [Some(0), Some(1), Some(2), Some(3)]),
            ],
        ),
        (Done, &[]),
        (Cancelled, &[]),
    ];
    for (from, allowed) in transitions {
        task.state = from;
        for to in states {
            for index in 0..4 {
                task.attempts = RecordQueueTaskV2Attempts::new(index as u64).unwrap();
                let expected = allowed
                    .iter()
                    .find(|(state, _)| *state == to)
                    .and_then(|(_, counts)| counts[index]);
                assert_eq!(
                    next_attempt_count(&queue, &task, to, Some(&owner))
                        .map(RecordQueueTaskV2Attempts::get),
                    expected,
                    "{from:?} -> {to:?} with {index} attempts"
                );
            }
        }
    }
}

#[test]
fn starting_requires_the_enabled_queue_and_acceptance_requires_its_owner() {
    let owner = device("device-01", "owner-01", LocalUi);
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let other = device("device-01", "owner-02", LocalUi);
    let mut task = task();
    let stopped = stopped_record(task.queue_id.clone(), &owner);
    let mut enabled = change_queue_state(&stopped, Some(&owner), Enabled)
        .unwrap()
        .0;
    assert_eq!(next_attempt_count(&stopped, &task, Running, None), None);
    enabled.id = id("queue-02");
    assert_eq!(next_attempt_count(&enabled, &task, Running, None), None);
    task.state = Review;
    task.attempts = RecordQueueTaskV2Attempts::new(1).unwrap();
    assert_eq!(next_attempt_count(&stopped, &task, Done, None), None);
    assert_eq!(
        next_attempt_count(&stopped, &task, Done, Some(&other)),
        None
    );
    assert_eq!(
        next_attempt_count(&stopped, &task, Done, Some(&owner)),
        Some(task.attempts)
    );
    assert_eq!(
        next_attempt_count(&stopped, &task, Done, Some(&phone)),
        Some(task.attempts)
    );
    task.state = Running;
    for next in [Review, Failed, Cancelled] {
        assert_eq!(
            next_attempt_count(&stopped, &task, next, None),
            Some(task.attempts),
            "a running task finishes its attempt after the queue stops: {next:?}"
        );
    }
}

#[test]
fn the_local_owner_transition_matches_the_device_transition_on_the_local_channel() {
    let owner = device("device-01", "owner-01", LocalUi);
    let queue = stopped_record(id("queue-01"), &owner);
    for next in [Enabled, Stopped] {
        let mut from = queue.clone();
        from.state = if next == Enabled { Stopped } else { Enabled };
        let (by_device, device_event, _) = change_queue_state(&from, Some(&owner), next).unwrap();
        assert_eq!(
            change_local_queue_state(&from, &id("owner-01"), next).unwrap(),
            (by_device, device_event)
        );
    }
    assert_eq!(
        change_local_queue_state(&queue, &id("owner-02"), Enabled).err(),
        Some(QueueRefusal::NotOwner)
    );
    assert_eq!(
        change_local_queue_state(&queue, &id("owner-01"), Stopped).err(),
        Some(QueueRefusal::Unchanged)
    );
}
