use super::*;

/// Turns the creation at `index` into `queue.task_created:4` with a title and a tool.
fn as_v4(values: &mut [serde_json::Value], index: usize, title: &str, tool: &str) {
    values[index]["type"] = "urn:ads:event:queue.task_created:4".into();
    values[index]["data"]["title"] = title.into();
    values[index]["data"]["tool"] = tool.into();
}

#[test]
fn replay_queue_rebuilds_every_task_record_in_one_pass() {
    let mut values = Stream::new()
        .policy_changed(&policy())
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .admit("task-02", 1)
        .admit("task-03", 2)
        .change_of("task-02", DAEMON, "queued", "running", 1)
        .change(DAEMON, "queued", "running", 1)
        .change_of("task-02", DAEMON, "running", "failed", 1)
        .change(DAEMON, "running", "review", 1)
        .change(OWNER_DEVICE, "review", "done", 1)
        .numbered();
    values[4]["type"] = "urn:ads:event:queue.task_created:3".into();
    as_v4(&mut values, 5, "Conferir documentação", "tool-a");
    let events = typed(values.clone());

    let queue = replay_queue(events.iter().map(Owned::as_log), registry).unwrap();
    let tasks = &queue.tasks;
    assert_eq!(
        tasks
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>(),
        ["task-01", "task-02", "task-03"]
    );
    let summary = |task: &RecordQueueTaskV3| {
        (
            task.state,
            task.attempts.get(),
            task.attempt_limit.get(),
            task.created_at.as_str().to_owned(),
            task.updated_at.as_str().to_owned(),
        )
    };
    let at = |seq: usize| values[seq - 1]["ts"].as_str().unwrap().to_owned();
    assert_eq!(summary(&tasks[0]), (Done, 1, 2, at(4), at(11)));
    assert_eq!(summary(&tasks[1]), (Failed, 1, 1, at(5), at(9)));
    assert_eq!(summary(&tasks[2]), (Queued, 0, 2, at(6), at(6)));

    // Only the fourth version records title and tool; older creations show them as absent.
    assert_eq!(
        (tasks[0].title.as_ref(), tasks[0].tool.as_ref()),
        (None, None)
    );
    assert_eq!(
        (tasks[1].title.as_ref(), tasks[1].tool.as_ref()),
        (None, None)
    );
    assert_eq!(
        tasks[2].title.as_ref().map(CommonQueueTaskTitleV1::as_str),
        Some("Conferir documentação")
    );
    assert_eq!(tasks[2].tool, Some(id("tool-a")));
    for (position, task) in tasks.iter().enumerate() {
        assert_eq!(task.queue_id, id("queue-01"));
        assert_eq!(task.workspace_alias.as_str(), "docs");
        assert!(task.branch.is_none() && task.pull_request.is_none());
        let json = serde_json::to_value(task).unwrap();
        // An older creation writes both keys as an explicit `null`, never leaves them out.
        for key in ["title", "tool"] {
            let value = json.get(key);
            if position < 2 {
                assert_eq!(value, Some(&serde_json::Value::Null), "{key}");
            } else {
                assert!(value.is_some_and(serde_json::Value::is_string), "{key}");
            }
        }
        assert_eq!(
            serde_json::from_value::<RecordQueueTaskV3>(json).unwrap(),
            *task
        );
    }
    assert_eq!(
        serde_json::to_value(&tasks[1]).unwrap()["origin"],
        serde_json::json!({ "kind": "manual", "request_id": "request-task-02" })
    );

    // The one pass agrees with the replay of each task on its own.
    for task in tasks {
        let alone = replay_task(&task.id, events.iter().map(Owned::as_log), registry).unwrap();
        assert_eq!(
            (alone.state, alone.attempts),
            (task.state, task.attempts.get())
        );
        assert_eq!(alone.policy, queue.policy);
        assert_eq!(alone.anchor, queue.anchor);
    }
}

#[test]
fn replay_queue_applies_the_task_checks_to_every_task() {
    let base = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .change_of("task-02", DAEMON, "queued", "running", 1)
        .numbered();
    let events = typed(base);
    // The single-task replay skips task-02; the one pass refuses its start on a stopped queue.
    assert_eq!(
        replay_events(&events, &policy()).map(|t| t.state),
        Ok(Queued)
    );
    assert_eq!(
        replay_queue(events.iter().map(Owned::as_log), registry),
        Err(ReplayRefusal::QueueStopped)
    );

    let never_created = typed(
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .change_of("task-09", DAEMON, "queued", "running", 1)
            .numbered(),
    );
    assert_eq!(
        replay_events(&never_created, &policy()).map(|t| t.state),
        Ok(Queued)
    );
    assert_eq!(
        replay_queue(never_created.iter().map(Owned::as_log), registry),
        Err(ReplayRefusal::TaskCreation)
    );

    let mut twice = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .numbered();
    twice[2]["data"]["task_id"] = "task-01".into();
    twice[2]["data"]["origin"]["request_id"] = "request-other".into();
    assert_eq!(
        replay_queue(typed(twice).iter().map(Owned::as_log), registry),
        Err(ReplayRefusal::TaskCreation)
    );

    // A task created twice under distinct requests refuses the stream for every task, also
    // when the replay follows another one.
    let mut twice = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .admit("task-03", 2)
        .numbered();
    twice[2]["data"]["task_id"] = "task-01".into();
    let twice = typed(twice);
    for task in ["task-01", "task-02", "task-03"] {
        assert_eq!(
            replay_task(&id(task), twice.iter().map(Owned::as_log), registry).map(|t| t.state),
            Err(ReplayRefusal::TaskCreation),
            "{task}"
        );
    }
    assert_eq!(
        replay_queue(twice.iter().map(Owned::as_log), registry),
        Err(ReplayRefusal::TaskCreation)
    );

    let empty = typed(Stream::new().numbered());
    let queue = replay_queue(empty.iter().map(Owned::as_log), registry).unwrap();
    assert!(queue.tasks.is_empty());
}

#[test]
fn a_clock_rewind_never_dates_the_record_update_before_its_creation() {
    // (creation ts, change ts, expected updated_at)
    for (created, changed, updated) in [
        (
            "2030-01-02T03:04:03Z",
            "2030-01-02T03:04:01Z",
            "2030-01-02T03:04:03Z",
        ),
        // A shorter text is not an earlier instant: `05Z` sorts after `05.5Z` as text.
        (
            "2030-01-02T03:04:03.5Z",
            "2030-01-02T03:04:03Z",
            "2030-01-02T03:04:03.5Z",
        ),
        (
            "2030-01-02T03:04:03.5Z",
            "2030-01-02T03:04:03.500001Z",
            "2030-01-02T03:04:03.500001Z",
        ),
    ] {
        let mut values = Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .change(DAEMON, "queued", "running", 1)
            .numbered();
        values[2]["ts"] = created.into();
        values[3]["ts"] = changed.into();
        let events = typed(values);
        let queue = replay_queue(events.iter().map(Owned::as_log), registry).unwrap();
        let task = &queue.tasks[0];
        assert_eq!(task.state, Running);
        assert_eq!(task.created_at.as_str(), created);
        assert_eq!(task.updated_at.as_str(), updated, "{created} {changed}");
    }
}

#[test]
fn updated_at_compares_timestamp_fractions_as_instants() {
    for (created, changed, updated) in [
        (
            "2030-01-02T03:04:05.5Z",
            "2030-01-02T03:04:05Z",
            "2030-01-02T03:04:05.5Z",
        ),
        (
            "2030-01-02T03:04:05.05Z",
            "2030-01-02T03:04:05.5Z",
            "2030-01-02T03:04:05.5Z",
        ),
    ] {
        let mut values = Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .change(DAEMON, "queued", "running", 1)
            .numbered();
        values[2]["ts"] = created.into();
        values[3]["ts"] = changed.into();
        let events = typed(values);
        let queue = replay_queue(events.iter().map(Owned::as_log), registry).unwrap();
        assert_eq!(
            queue.tasks[0].updated_at.as_str(),
            updated,
            "{created} {changed}"
        );
    }
}

#[test]
fn creation_v4_is_admitted_with_the_older_versions_and_a_v3_record_restores() {
    let mut values = Stream::new()
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .numbered();
    as_v4(&mut values, 2, "Corrigir issue 42", "tool-b");
    let events = typed(values.clone());
    let mut record = replay_queue(events.iter().map(Owned::as_log), registry)
        .unwrap()
        .tasks
        .remove(0);
    assert_eq!(record.tool, Some(id("tool-b")));

    let mut foreign = values;
    foreign[2]["actor"] = serde_json::json!({"kind": "agent", "id": "agent-01"});
    let envelope: EventEnvelopeV1 = serde_json::from_value(foreign[2].clone()).unwrap();
    assert_eq!(
        QueueStreamEvent::from_envelope(&envelope),
        Err(QueueEventRefusal::Invalid)
    );

    record.state = Running;
    record.attempts = RecordQueueTaskV3Attempts::new(1).unwrap();
    assert!(matches!(
        restore_running_task(&record, HostProcess::Lost, &policy()),
        RunningAfterRestart::Fail(data) if data.from == Running && data.attempts.get() == 1
    ));
}

fn replayed(stream: Stream) -> ReplayedQueue {
    let events = typed(stream.numbered());
    replay_queue(events.iter().map(Owned::as_log), registry).unwrap()
}

fn enabled_record() -> RecordTaskQueueV1 {
    let mut record = stopped_record(id("queue-01"), &device("device-01", "owner-01", LocalUi));
    record.state = RecordTaskQueueV1State::Enabled;
    record
}

#[test]
fn the_list_puts_what_still_runs_before_what_ended() {
    let queue = replayed(
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .admit("task-02", 2)
            .admit("task-03", 2)
            .admit("task-04", 2)
            .admit("task-05", 2)
            .change_of("task-01", DAEMON, "queued", "running", 1)
            .change_of("task-01", DAEMON, "running", "review", 1)
            .change_of("task-02", DAEMON, "queued", "running", 1)
            .change_of("task-02", DAEMON, "running", "failed", 1)
            .change_of("task-04", DAEMON, "queued", "running", 1),
    );
    let listed = |limit: u16| {
        let (tasks, more) = list_tasks(&queue, TaskListLimit::try_from(limit).unwrap());
        let ids: Vec<_> = tasks.iter().map(|task| task.id.as_str()).collect();
        (ids.join(" "), more)
    };
    let all = "task-04 task-03 task-05 task-02 task-01";
    assert_eq!(listed(5), (all.to_owned(), false));
    assert_eq!(
        listed(4),
        ("task-04 task-03 task-05 task-01".to_owned(), true)
    );
    assert_eq!(listed(1), ("task-04".to_owned(), true));
}

#[test]
fn a_cut_list_keeps_a_task_awaiting_review_over_newer_ended_ones() {
    let queue = replayed(
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .admit("task-02", 2)
            .admit("task-03", 2)
            .admit("task-04", 2)
            .change_of("task-01", DAEMON, "queued", "running", 1)
            .change_of("task-01", DAEMON, "running", "review", 1)
            .change_of("task-02", DAEMON, "queued", "running", 1)
            .change_of("task-02", DAEMON, "running", "review", 1)
            .change_of("task-02", OWNER_DEVICE, "review", "done", 1)
            .change_of("task-03", DAEMON, "queued", "running", 1)
            .change_of("task-03", DAEMON, "running", "failed", 1)
            .change_of("task-04", OWNER_DEVICE, "queued", "cancelled", 0),
    );
    let listed = |limit: u16| {
        let (tasks, more) = list_tasks(&queue, TaskListLimit::try_from(limit).unwrap());
        let ids: Vec<_> = tasks.iter().map(|task| task.id.as_str()).collect();
        (ids.join(" "), more)
    };
    assert_eq!(listed(1), ("task-01".to_owned(), true));
    assert_eq!(listed(2), ("task-04 task-01".to_owned(), true));
    assert_eq!(
        listed(4),
        ("task-04 task-03 task-02 task-01".to_owned(), false)
    );
}

#[test]
fn a_replayed_failure_keeps_its_reason_until_the_task_changes_again() {
    let mut failed = Stream::new()
        .started()
        .change_of("task-01", DAEMON, "running", "failed", 1);
    let change = failed.0.last_mut().unwrap();
    change["type"] = "urn:ads:event:queue.task_state_changed:2".into();
    change["data"]["failure"] = "task_text_not_sent".into();
    let reason = EventQueueTaskStateChangedV2DataFailure::TaskTextNotSent;
    let queue = replayed(failed.clone());
    assert_eq!(queue.failures.get(&id("task-01")), Some(&reason));
    let retried = failed.change_of("task-01", DAEMON, "failed", "queued", 1);
    assert!(replayed(retried).failures.is_empty());
}

#[test]
fn the_runner_picks_the_oldest_queued_task() {
    let queue = replayed(
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .admit("task-02", 2)
            .change_of("task-01", DAEMON, "queued", "running", 1)
            .change_of("task-01", DAEMON, "running", "review", 1)
            .admit("task-03", 2),
    );
    let next = next_dispatchable_task(&queue).unwrap();
    assert_eq!(next.id.as_str(), "task-02");
}

#[test]
fn the_runner_picks_nothing_while_a_task_runs_or_none_is_queued() {
    let running = replayed(
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .admit("task-02", 2)
            .change_of("task-01", DAEMON, "queued", "running", 1),
    );
    assert!(next_dispatchable_task(&running).is_none());

    let drained = replayed(
        Stream::new()
            .enabled(OWNER_DEVICE)
            .admit("task-01", 2)
            .change_of("task-01", DAEMON, "queued", "running", 1)
            .change_of("task-01", DAEMON, "running", "failed", 1),
    );
    assert!(next_dispatchable_task(&drained).is_none());
    assert!(next_dispatchable_task(&replayed(Stream::new())).is_none());
}

#[test]
fn the_runner_ignores_a_remotely_started_task_when_picking_local_work() {
    let mut stream = Stream::new()
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .admit("task-02", 2)
        .change_of("task-01", OWNER_DEVICE, "queued", "running", 1);
    stream.0[4]["type"] = "urn:ads:event:queue.task_state_changed:2".into();
    stream.0[4]["data"]["via"] = "remote_device".into();
    let queue = replayed(stream);
    assert_eq!(queue.leased_task_ids, HashSet::from([id("task-01")]));

    let next = next_dispatchable_task(&queue).unwrap();
    assert_eq!(next.id.as_str(), "task-02");
}

#[test]
fn the_runner_change_follows_the_queue_rules_and_replays() {
    let queue = replayed(Stream::new().enabled(OWNER_DEVICE).admit("task-01", 2));
    let task = &queue.tasks[0];

    let start = runner_task_change(&enabled_record(), task, Running, None).unwrap();
    assert_eq!(
        (start.from, start.to, start.attempts.get()),
        (Queued, Running, 1)
    );
    assert!(start.via.is_none());

    // A stopped queue starts nothing; a queued task cannot jump to review.
    let stopped = stopped_record(id("queue-01"), &device("device-01", "owner-01", LocalUi));
    assert!(runner_task_change(&stopped, task, Running, None).is_none());
    assert!(runner_task_change(&enabled_record(), task, Review, None).is_none());

    // The data the runner builds is accepted by the replay for both endings.
    for (end, state) in [(Review, "review"), (Failed, "failed")] {
        let running = replayed(
            Stream::new()
                .enabled(OWNER_DEVICE)
                .admit("task-01", 2)
                .change(DAEMON, "queued", "running", 1),
        );
        let change = runner_task_change(&enabled_record(), &running.tasks[0], end, None).unwrap();
        assert_eq!(
            (change.from, change.to, change.attempts.get()),
            (Running, end, 1)
        );
        let finished = Stream::new()
            .started()
            .change(DAEMON, "running", state, 1)
            .replay();
        assert_eq!(finished, Ok((end, 1)));

        // Only a failure names why it failed.
        let named = runner_task_change(
            &enabled_record(),
            &running.tasks[0],
            end,
            Some(EventQueueTaskStateChangedV2DataFailure::TaskTextNotSent),
        );
        assert_eq!(named.is_some(), end == Failed);
    }
}
