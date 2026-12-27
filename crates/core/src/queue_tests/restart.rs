use super::*;

#[test]
fn a_running_task_waits_for_the_host_and_is_abandoned_after_the_deadline() {
    let mut task = task();
    task.state = Running;
    task.attempts = RecordQueueTaskV2Attempts::new(1).unwrap();
    let deadline = 17;
    let policy = QueuePolicy {
        host_confirm_seconds: NonZeroU64::new(deadline).unwrap(),
        ..policy()
    };
    for waited_seconds in [0, deadline - 1] {
        assert_eq!(
            restore_running_task(&task, HostProcess::Unconfirmed { waited_seconds }, &policy),
            RunningAfterRestart::AwaitHost,
        );
    }
    let RunningAfterRestart::Abandon(data) = restore_running_task(
        &task,
        HostProcess::Unconfirmed {
            waited_seconds: deadline,
        },
        &policy,
    ) else {
        panic!("the configured deadline abandons the task");
    };
    assert_eq!(
        (data.from, data.to, data.attempts.get()),
        (Running, Cancelled, 1)
    );
    assert_eq!(
        data.reason,
        Some(EventQueueTaskStateChangedV2DataReason::HostUnconfirmed)
    );
    let stream = Stream::new().started().restart().push(
        "task_state_changed",
        DAEMON,
        serde_json::to_value(&data).unwrap(),
    );
    let mut stream = stream;
    stream.0[5]["type"] = EventQueueTaskStateChangedV2Type::VALUE.into();
    let mut values = stream.restart().enabled(OWNER_DEVICE).numbered();
    let (state, attempts) = replay_values(values.clone()).unwrap();
    assert_eq!((state, attempts), (Cancelled, 1));
    task.state = state;
    let mut queue = stopped_record(id("queue-01"), &device("device-01", "owner-01", LocalUi));
    queue.state = Enabled;
    assert_eq!(next_attempt_count(&queue, &task, Queued, None), None);
    assert_eq!(next_attempt_count(&queue, &task, Running, None), None);
    assert_eq!(
        restore_running_task(&task, HostProcess::Kept, &policy),
        RunningAfterRestart::Keep
    );

    let mut retry = values[3].clone();
    retry["seq"] = 9.into();
    retry["data"]["from"] = "failed".into();
    retry["data"]["to"] = "queued".into();
    values.push(retry);
    assert_eq!(replay_values(values), Err(ReplayRefusal::InvalidChange));
}

#[test]
fn restart_uses_a_persisted_v1_snapshot_and_its_log() {
    let mut saved: RecordQueueTaskV1 = serde_json::from_str(include_str!(
        "../../../../contracts/golden/record.queue-task.v1/valid/01-base.json"
    ))
    .unwrap();
    let mut queue = stopped_record(id("queue-01"), &device("device-01", "owner-01", LocalUi));
    queue.state = Enabled;
    assert_eq!(
        next_attempt_count(&queue, &saved, Running, None)
            .unwrap()
            .get(),
        1
    );

    let (state, attempts) = Stream::new().started().restart().replay().unwrap();
    saved.state = state;
    saved.attempts = ads_contracts::RecordQueueTaskV1Attempts::new(attempts).unwrap();
    assert!(matches!(
        restore_running_task(&saved, HostProcess::Lost, &policy()),
        RunningAfterRestart::Fail(data) if data.from == Running && data.attempts.get() == 1
    ));
}

#[test]
fn a_restart_keeps_fails_or_cancels_the_running_task() {
    let mut task = task();
    task.state = Running;
    task.attempts = RecordQueueTaskV2Attempts::new(1).unwrap();
    assert_eq!(
        restore_running_task(&task, HostProcess::Kept, &policy()),
        RunningAfterRestart::Keep
    );
    let RunningAfterRestart::Fail(data) = restore_running_task(&task, HostProcess::Lost, &policy())
    else {
        panic!("a lost process fails the task");
    };
    assert_eq!((data.from, data.to), (Running, Failed));
    assert_eq!(data.attempts.get(), 1, "no new attempt");
    assert_eq!((&data.queue_id, &data.task_id), (&task.queue_id, &task.id));
    assert_eq!(data.via, None);

    let mut at_ceiling = task.clone();
    at_ceiling.attempts = RecordQueueTaskV2Attempts::new(2).unwrap();
    assert!(matches!(
        restore_running_task(&at_ceiling, HostProcess::Lost, &policy()),
        RunningAfterRestart::Fail(data) if data.attempts.get() == 2
    ));
    for (state, attempts) in [(Queued, 0), (Review, 1), (Failed, 1)] {
        let mut other = task.clone();
        other.state = state;
        other.attempts = RecordQueueTaskV2Attempts::new(attempts).unwrap();
        for host in [
            HostProcess::Kept,
            HostProcess::Lost,
            HostProcess::Unconfirmed { waited_seconds: 0 },
            HostProcess::Unconfirmed { waited_seconds: 60 },
        ] {
            assert_eq!(
                restore_running_task(&other, host, &policy()),
                RunningAfterRestart::Keep
            );
        }
    }
    for attempts in [0, 3] {
        let mut inconsistent = task.clone();
        inconsistent.attempts = RecordQueueTaskV2Attempts::new(attempts).unwrap();
        for host in [
            HostProcess::Kept,
            HostProcess::Lost,
            HostProcess::Unconfirmed { waited_seconds: 0 },
        ] {
            let RunningAfterRestart::Cancel(data) =
                restore_running_task(&inconsistent, host, &policy())
            else {
                panic!("an inconsistent count cancels the task: {attempts} {host:?}");
            };
            assert_eq!((data.from, data.to), (Running, Cancelled));
            assert_eq!(data.attempts.get(), attempts);
        }
    }

    let mut values = Stream::new().started().restart().numbered();
    let mut failed = values[3].clone();
    failed["seq"] = 6.into();
    failed["type"] = EventQueueTaskStateChangedV2Type::VALUE.into();
    failed["data"] = serde_json::to_value(&data).unwrap();
    values.push(failed);
    assert_eq!(replay_values(values), Ok((Failed, 1)));
}
