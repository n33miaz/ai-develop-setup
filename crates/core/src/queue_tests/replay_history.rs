use super::*;

#[test]
fn replay_requires_an_owner_policy_event_to_raise_the_ceiling() {
    let initial = policy();
    let raised = QueuePolicy {
        attempt_limit: ads_contracts::RecordQueueTaskV2AttemptLimit::new(3).unwrap(),
        ..policy()
    };
    let origin = serde_json::json!({"kind": "issue", "ref": 42});
    let stream = Stream::new().admit_by(DAEMON, "task-01", 3, Some(origin.clone()));
    assert_eq!(
        replay_events(&typed(stream.numbered()), &initial),
        Err(ReplayRefusal::Admission(AdmissionRefusal::AttemptCeiling))
    );

    let authorized = Stream::new()
        .policy_changed(&raised)
        .admit_by(DAEMON, "task-01", 3, Some(origin))
        .numbered();
    assert_eq!(
        replay_events(&typed(authorized.clone()), &initial)
            .unwrap()
            .policy,
        Some(raised)
    );

    let mut unauthorized = authorized;
    unauthorized[1]["actor"]["id"] = "device-02".into();
    assert_eq!(
        replay_events(&typed(unauthorized), &initial),
        Err(ReplayRefusal::NotOwnerDevice)
    );
}

#[test]
fn legacy_replay_preserves_task_limits_until_a_policy_is_recorded() {
    let stream = Stream::new().admit("task-01", 3);
    let legacy = replay_with_policy(&typed(stream.clone().numbered()), None).unwrap();
    assert_eq!(
        (legacy.state, legacy.attempts, legacy.policy),
        (Queued, 0, None)
    );

    let configured = policy();
    let events = stream.policy_changed(&configured).numbered();
    let restored = replay_with_policy(&typed(events), None).unwrap();
    assert_eq!(restored.policy, Some(configured));
}

#[test]
fn legacy_replay_rejects_a_repeated_origin_in_the_same_workspace() {
    let mut events = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .numbered();
    events[2]["data"]["origin"] = events[1]["data"]["origin"].clone();
    assert_eq!(
        replay_with_policy(&typed(events.clone()), None),
        Err(ReplayRefusal::Admission(AdmissionRefusal::OriginRepeated))
    );

    events[2]["data"]["workspace_alias"] = "site".into();
    assert!(replay_with_policy(&typed(events), None).is_ok());
}

#[test]
fn legacy_stream_rejects_an_unreadable_admission_timestamp_at_decode() {
    let mut events = Stream::new().admit("task-01", 2).numbered();
    let admission = events.pop().unwrap();
    assert!(
        replay_with_policy(&typed(vec![events.pop().unwrap(), admission.clone()]), None).is_ok()
    );

    let mut unreadable = admission;
    unreadable["ts"] = "2030-02-30T03:04:05Z".into();
    assert!(serde_json::from_value::<EventEnvelopeV1>(unreadable).is_err());
}

#[test]
fn manual_creation_v2_checks_the_owner_and_reserves_v1_origins() {
    let mut stream = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .numbered();
    stream[2]["type"] = "urn:ads:event:queue.task_created:2".into();
    assert_eq!(replay_values(stream.clone()), Ok((Queued, 0)));

    for kind in ["daemon", "agent"] {
        let mut unauthorized = stream.clone();
        unauthorized[1]["actor"] = serde_json::json!({"kind": kind, "id": "core-01"});
        assert_eq!(
            replay_values(unauthorized),
            Err(ReplayRefusal::NotOwnerDevice)
        );
    }

    stream[2]["data"]["origin"] = stream[1]["data"]["origin"].clone();
    let earlier: EventQueueTaskCreatedV1 = serde_json::from_value(stream[1].clone()).unwrap();
    let later: EventQueueTaskCreatedV2 = serde_json::from_value(stream[2].clone()).unwrap();
    let author = device("device-01", "owner-01", Tray);
    let context = AdmissionContext {
        policy: &policy(),
        now: &later.ts,
        queue_owner: &id("owner-01"),
        author: Some(&author),
        anchor: None,
    };
    assert_eq!(can_admit_creation((&later).into(), [], &context), Ok(()));
    let stranger = device("device-01", "owner-02", Tray);
    for author in [None, Some(&stranger)] {
        let context = AdmissionContext { author, ..context };
        assert_eq!(
            can_admit_creation((&later).into(), [], &context),
            Err(AdmissionRefusal::ManualNotOwnerDevice)
        );
    }
    assert_eq!(
        can_admit_creation((&later).into(), [(&earlier).into()], &context),
        Err(AdmissionRefusal::OriginRepeated)
    );
    assert_eq!(
        replay_values(stream),
        Err(ReplayRefusal::Admission(AdmissionRefusal::OriginRepeated))
    );
}

#[test]
fn creation_v3_reads_the_shared_origin_and_alias_alongside_older_versions() {
    let mut stream = Stream::new()
        .admit("task-01", 2)
        .admit("task-02", 2)
        .admit("task-03", 2)
        .numbered();
    stream[2]["type"] = "urn:ads:event:queue.task_created:2".into();
    stream[3]["type"] = "urn:ads:event:queue.task_created:3".into();
    assert_eq!(replay_values(stream.clone()), Ok((Queued, 0)));

    let mut foreign = stream.clone();
    foreign[3]["actor"] = serde_json::json!({"kind": "device", "id": "device-02"});
    assert_eq!(replay_values(foreign), Err(ReplayRefusal::NotOwnerDevice));

    let mut other_alias = stream.clone();
    other_alias[3]["data"]["origin"] = stream[2]["data"]["origin"].clone();
    other_alias[3]["data"]["workspace_alias"] = "site".into();
    assert_eq!(replay_values(other_alias), Ok((Queued, 0)));

    for earlier in [1, 2] {
        let mut repeated = stream.clone();
        repeated[3]["data"]["origin"] = stream[earlier]["data"]["origin"].clone();
        assert_eq!(
            replay_values(repeated.clone()),
            Err(ReplayRefusal::Admission(AdmissionRefusal::OriginRepeated)),
            "origin of the creation at seq {}",
            earlier + 1
        );
        let later: EventQueueTaskCreatedV3 = serde_json::from_value(repeated[3].clone()).unwrap();
        let author = device("device-01", "owner-01", Tray);
        let context = AdmissionContext {
            policy: &policy(),
            now: &later.ts,
            queue_owner: &id("owner-01"),
            author: Some(&author),
            anchor: None,
        };
        let events = typed(repeated[1..3].to_vec());
        let history = events
            .iter()
            .filter_map(|event| event.as_log().task_creation());
        assert_eq!(
            can_admit_creation((&later).into(), history, &context),
            Err(AdmissionRefusal::OriginRepeated)
        );
    }
}

#[test]
fn replay_recovers_a_running_task_after_limits_are_lowered() {
    let mut historical = windowed();
    historical.attempt_limit = ads_contracts::RecordQueueTaskV2AttemptLimit::new(3).unwrap();
    let lowered = one_manual();
    let stream = Stream::new()
        .policy_changed(&historical)
        .enabled(OWNER_DEVICE)
        .admit("task-01", 3)
        .admit("task-02", 2)
        .change(DAEMON, "queued", "running", 1)
        .restart()
        .policy_changed(&lowered);
    let events = typed(Stream(stream.0.clone()).numbered());
    let restored = replay_with_policy(&events, None).unwrap();
    assert_eq!((restored.state, restored.attempts), (Running, 1));
    assert_eq!(restored.policy, Some(lowered));

    let events = typed(stream.admit("task-03", 2).numbered());
    assert_eq!(
        replay_with_policy(&events, None),
        Err(ReplayRefusal::Admission(AdmissionRefusal::WindowFull))
    );
}

#[test]
fn replay_restores_the_owner_anchor_and_admission_after_restart() {
    let policy = policy();
    let jumped = "2031-01-02T03:04:02Z";
    let corrected = "2030-01-02T03:04:03Z";
    let first = manual_at("task-01", jumped, 2);
    let second = manual_at("task-02", corrected, 4);
    assert_eq!(
        admit_as_owner(&first, &[], &policy, &first.ts, None),
        Ok(())
    );
    assert_eq!(
        admit_as_owner(
            &second,
            std::slice::from_ref(&first),
            &policy,
            &second.ts,
            None
        ),
        Err(AdmissionRefusal::BehindLastAdmission)
    );

    let persisted = {
        let anchor = owner_anchor(corrected, 2);
        assert_eq!(
            admit_as_owner(
                &second,
                std::slice::from_ref(&first),
                &policy,
                &second.ts,
                Some(&anchor)
            ),
            Ok(())
        );
        let mut values = Stream::new()
            .admit("task-01", 2)
            .push(
                "clock_reanchored",
                OWNER_DEVICE,
                serde_json::to_value(anchor.event_data()).unwrap(),
            )
            .admit("task-02", 2)
            .restart()
            .numbered();
        values[1]["ts"] = jumped.into();
        values[2]["ts"] = anchor.at().as_str().into();
        values[3]["ts"] = corrected.into();
        serde_json::to_vec(&values).unwrap()
    };

    let values: Vec<serde_json::Value> = serde_json::from_slice(&persisted).unwrap();
    let mut missing = values.clone();
    missing.remove(2);
    for (index, value) in missing.iter_mut().enumerate().skip(2) {
        value["seq"] = (index + 1).into();
    }
    assert_eq!(
        replay_events(&typed(missing), &policy),
        Err(ReplayRefusal::Admission(
            AdmissionRefusal::BehindLastAdmission
        ))
    );
    let mut wrong_owner = values.clone();
    wrong_owner[2]["data"]["owner_id"] = "owner-02".into();
    assert_eq!(
        replay_events(&typed(wrong_owner), &policy),
        Err(ReplayRefusal::NotOwnerDevice)
    );
    let restored = replay_events(&typed(values), &policy).unwrap();
    assert_eq!((restored.state, restored.attempts), (Queued, 0));
    let third = manual_at("task-03", "2030-01-02T03:04:06Z", 6);
    let ahead = manual_at("task-03", "2030-01-02T03:04:09Z", 6);
    assert_eq!(
        admit_as_owner(
            &ahead,
            &[first.clone(), second.clone()],
            &policy,
            &ts(corrected),
            restored.anchor.as_ref()
        ),
        Err(AdmissionRefusal::AheadOfClock)
    );
    assert_eq!(
        admit_as_owner(
            &third,
            &[first, second],
            &policy,
            &third.ts,
            restored.anchor.as_ref()
        ),
        Ok(())
    );
}

#[test]
fn task_change_channel_rules_are_versioned() {
    let mut legacy = Stream::new()
        .started()
        .change(OWNER_DEVICE, "running", "cancelled", 1)
        .numbered();
    let mut cancelled = legacy[4].clone();
    legacy[4]["data"].as_object_mut().unwrap().remove("via");
    assert_eq!(replay_values(legacy.clone()), Ok((Cancelled, 1)));

    let parse = serde_json::from_value::<EventQueueTaskStateChangedV2>;
    let mut missing_channel = legacy[4].clone();
    missing_channel["type"] = EventQueueTaskStateChangedV2Type::VALUE.into();
    assert!(parse(missing_channel).is_err());

    cancelled["type"] = EventQueueTaskStateChangedV2Type::VALUE.into();
    let mut fields = parse(cancelled.clone()).unwrap().into_fields();
    fields.actor.kind = CommonActorV1Kind::Daemon;
    assert!(EventQueueTaskStateChangedV2::new(fields).is_err());

    legacy[4] = cancelled;
    assert_eq!(replay_values(legacy), Ok((Cancelled, 1)));
}

#[test]
fn every_queue_event_version_decodes_from_its_envelope() {
    let goldens = [
        include_str!("../../../../contracts/golden/event.queue.created.v1/valid/01-base.json"),
        include_str!("../../../../contracts/golden/event.queue.created.v2/valid/01-base.json"),
        include_str!("../../../../contracts/golden/event.queue.enabled.v1/valid/01-base.json"),
        include_str!("../../../../contracts/golden/event.queue.stopped.v1/valid/04-restart.json"),
        include_str!(
            "../../../../contracts/golden/event.queue.clock_reanchored.v1/valid/01-base.json"
        ),
        include_str!(
            "../../../../contracts/golden/event.queue.policy_changed.v1/valid/02-lowered-limits.json"
        ),
        include_str!("../../../../contracts/golden/event.queue.task_created.v1/valid/01-base.json"),
        include_str!("../../../../contracts/golden/event.queue.task_created.v2/valid/01-base.json"),
        include_str!("../../../../contracts/golden/event.queue.task_created.v3/valid/01-base.json"),
        include_str!("../../../../contracts/golden/event.queue.task_created.v4/valid/01-base.json"),
        include_str!(
            "../../../../contracts/golden/event.queue.task_state_changed.v1/valid/01-base.json"
        ),
        include_str!(
            "../../../../contracts/golden/event.queue.task_state_changed.v2/valid/01-start.json"
        ),
    ];
    for golden in goldens {
        let envelope: EventEnvelopeV1 = serde_json::from_str(golden).unwrap();
        let decoded = QueueStreamEvent::from_envelope(&envelope).unwrap();
        assert_eq!(decoded.as_log().stream(), envelope.stream.as_str());
        assert_eq!(decoded.as_log().seq(), envelope.seq.get());
    }

    let mut envelope: EventEnvelopeV1 = serde_json::from_str(goldens[0]).unwrap();
    envelope.r#type =
        ads_contracts::EventEnvelopeV1Type::new("urn:ads:event:queue.created:9").unwrap();
    assert_eq!(
        QueueStreamEvent::from_envelope(&envelope),
        Err(QueueEventRefusal::UnknownType)
    );
    let mut envelope: EventEnvelopeV1 = serde_json::from_str(goldens[0]).unwrap();
    envelope.data.remove("owner_id");
    assert_eq!(
        QueueStreamEvent::from_envelope(&envelope),
        Err(QueueEventRefusal::Invalid)
    );
    let mut envelope: EventEnvelopeV1 = serde_json::from_str(goldens[0]).unwrap();
    envelope.actor.kind = CommonActorV1Kind::Agent;
    assert_eq!(
        QueueStreamEvent::from_envelope(&envelope),
        Err(QueueEventRefusal::Invalid)
    );
}

/// The stream as the storage hands it back after a reopen: envelopes, replayed after decoding,
/// with the owner lowering the policy below what the history already holds.
#[test]
fn a_stored_queue_replays_after_the_policy_is_lowered() {
    let lowered = one_manual();
    let values = Stream::new()
        .policy_changed(&policy())
        .enabled(OWNER_DEVICE)
        .admit("task-01", 2)
        .admit("task-02", 2)
        .change(DAEMON, "queued", "running", 1)
        .policy_changed(&lowered)
        .numbered();
    let events: Vec<QueueStreamEvent> = values
        .into_iter()
        .map(|value| {
            let envelope: EventEnvelopeV1 = serde_json::from_value(value).unwrap();
            QueueStreamEvent::from_envelope(&envelope).unwrap()
        })
        .collect();
    let restored = replay_with_policy(&events, None).unwrap();
    assert_eq!((restored.state, restored.attempts), (Running, 1));
    assert_eq!(restored.policy, Some(lowered));
}
