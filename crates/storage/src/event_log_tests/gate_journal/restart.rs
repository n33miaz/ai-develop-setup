use super::*;

#[test]
fn fail_open_actions_skips_history_that_fails_replay() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();

    // Create a valid open action (planned, needs approval, no terminal event)
    let valid_action_id = Id::new("valid-action").unwrap();
    create(&mut log, &valid_action_id, 1);

    // Create an invalid history that decodes but fails replay:
    // planned → requested(A) → requested(B) (second approval.requested in AwaitingApproval)
    let invalid_action_id = Id::new("invalid-action").unwrap();
    let approval_a = Id::new("approval-a").unwrap();
    let approval_b = Id::new("approval-b").unwrap();
    let plan_hash = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    // 1. action.planned:1 (using gate append so it has GATE_ROW_FORMAT)
    let plan = ActionPlan::normalize(&PlanRequest {
        operation: OperationRequest::DeleteRecursive,
        targets: vec![TargetRequest {
            path: "/home/test/work/build".into(),
            repo_root: false,
        }],
        work_root: "/home/test/work".into(),
        estimate: None,
    })
    .unwrap();
    JournalGate::new(&policy(), &mut log)
        .plan(invalid_action_id.clone(), &plan, meta(1, 10))
        .unwrap();

    // 2. approval.requested:2 for approval-a (using gate append)
    let policy = policy();
    let mut gate = JournalGate::new(&policy, &mut log);
    gate.apply(
        &invalid_action_id,
        Command::RequestApproval {
            approval_id: approval_a.clone(),
            summary: ShortText::new("Remove file").unwrap(),
            expires_at: Timestamp::new("2030-01-02T03:09:05Z").unwrap(),
        },
        meta(1, 11),
    )
    .unwrap();

    // 3. approval.requested:2 for approval-b (directly via append_inner with GateAppend)
    // This creates a second approval request while action is in AwaitingApproval,
    // which will fail replay but decrypts correctly.
    let approval_b_event = EventEnvelopeV1 {
        id: CommonUlidV1::new("01J00000000000000000000012").unwrap(),
        r#type: EventEnvelopeV1Type::new("urn:ads:event:approval.requested:2").unwrap(),
        ts: CommonTimestampV1::new("2030-01-02T03:04:05Z").unwrap(),
        stream: EventEnvelopeV1Stream::new(format!("approval/{}", approval_b)).unwrap(),
        seq: NonZeroU64::new(1).unwrap(),
        actor: CommonActorV1 {
            kind: CommonActorV1Kind::Daemon,
            id: CommonIdV1::new("daemon").unwrap(),
        },
        cause: Some(CommonUlidV1::new("01J00000000000000000000011").unwrap()),
        data_class: CommonDataClassV1::Internal,
        data: serde_json::json!({
            "approval_id": approval_b.as_str(),
            "action_id": invalid_action_id.as_str(),
            "plan_hash": plan_hash,
            "risk": "medium",
            "summary": "Remove file again",
            "expires_at": "2030-01-02T03:09:05Z",
            "needs_elevation": false
        })
        .as_object()
        .unwrap()
        .clone(),
    };
    log.append_inner(
        &approval_b_event,
        Some(GateAppend {
            action_id: &invalid_action_id,
            expected_events: 2, // planned + first approval.requested
            plan: None,
        }),
    )
    .unwrap();

    // Verify both actions are open (no terminal events in action streams)
    let open_before = log
        .read_stream(&stream("action/valid-action"), 1, 10)
        .unwrap();
    assert_eq!(open_before.len(), 1); // Only the planned event

    let open_invalid_before = log
        .read_stream(&stream("action/invalid-action"), 1, 10)
        .unwrap();
    assert_eq!(open_invalid_before.len(), 1); // Only the planned event (approvals are in approval streams)

    // Now call fail_open_actions
    let now = Timestamp::new("2030-01-02T03:10:00Z").unwrap();
    let mut serial = 100;
    log.fail_open_actions(now, || {
        let id = CommonUlidV1::new(format!("01J{serial:023}")).unwrap();
        serial += 1;
        Ok(id)
    })
    .unwrap();

    // Verify the valid action now has an action.failed event
    let valid_events = log
        .read_stream(&stream("action/valid-action"), 1, 10)
        .unwrap();
    assert_eq!(valid_events.len(), 2); // planned + failed
    let failed_event = &valid_events[1].event;
    assert_eq!(
        failed_event.r#type.as_str(),
        "urn:ads:event:action.failed:1"
    );
    let failed_data = failed_event
        .data
        .get("error_code")
        .unwrap()
        .as_str()
        .unwrap();
    assert_eq!(failed_data, "E_DAEMON_RESTARTED");

    // Verify the invalid action remains open (no terminal event added to its action stream)
    let invalid_events = log
        .read_stream(&stream("action/invalid-action"), 1, 10)
        .unwrap();
    assert_eq!(invalid_events.len(), 1); // Still only the planned event

    // Verify the chain is still valid
    // Events: valid planned (1) + invalid planned (1) + invalid approval requested x2 (2) + valid failed (1) = 5
    assert_eq!(log.verify_chain(), Ok(5));
}

/// An open action whose second open request decodes but does not replay.
fn unreplayable(log: &mut EventLog, name: &str, serial: u64) -> Id {
    let action_id = ask(log, name, serial);
    let mut json = log.load(&action_id).unwrap().events[1].to_json();
    json["id"] = serde_json::json!(format!("01J{:023}", serial + 50));
    json["stream"] = serde_json::json!(format!("approval/approval-{name}-again"));
    json["data"]["approval_id"] = serde_json::json!(format!("approval-{name}-again"));
    GateJournal::append(log, &action_id, 2, &Event::from_json(json).unwrap()).unwrap();
    action_id
}

fn restart(
    log: &mut EventLog,
    ids: &[&str],
) -> Result<Vec<(String, crate::Unreadable)>, StorageError> {
    let mut ids = ids.iter();
    log.fail_open_actions(Timestamp::new("2030-01-02T03:10:00Z").unwrap(), || {
        Ok(CommonUlidV1::new(*ids.next().expect("an id per action")).unwrap())
    })
}

fn restarted(log: &EventLog, action_id: &Id) -> bool {
    let events = log
        .read_stream(&stream(&format!("action/{}", action_id.as_str())), 1, 10)
        .unwrap();
    events.last().unwrap().event.data.get("error_code")
        == Some(&serde_json::json!("E_DAEMON_RESTARTED"))
}

#[test]
fn a_history_skipped_at_restart_is_reported_refused_and_closable() {
    for kind in [
        "urn:ads:event:approval.denied:2",
        "urn:ads:event:approval.expired:2",
    ] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut log = anchored(&path, &anchor).unwrap();
        let broken = unreplayable(&mut log, "broken", 10);
        let valid = ask(&mut log, "valid", 20);

        // The action after the skipped one in the scan still closes.
        assert_eq!(
            restart(&mut log, &["01J00000000000000000000100"]),
            Ok(vec![("broken".to_owned(), crate::Unreadable::ReplayFailed)])
        );
        assert!(restarted(&log, &valid));
        assert!(!restarted(&log, &broken));
        assert_eq!(visited(&log), ["unreadable broken history_replay_failed"]);

        // No gate operation answers it.
        let hash = log.load(&broken).unwrap().plan.fields().plan_hash.clone();
        let grant = Command::Grant {
            action_id: broken.clone(),
            approval_id: Id::new("approval-broken-again").unwrap(),
            plan_hash: hash,
            via: Via::LocalUi,
        };
        assert_eq!(
            JournalGate::new(&policy(), &mut log)
                .apply(&broken, grant, meta(2, 30))
                .err(),
            Some(JournalError::Integrity)
        );
        assert_eq!(
            JournalGate::new(&policy(), &mut log).inspect(&broken).err(),
            Some(JournalError::Integrity)
        );
        assert_eq!(log.verify_chain(), Ok(6));

        let open = open_requests(&log, &broken);
        let approvals: Vec<_> = open.iter().map(|o| o.approval_id.as_str()).collect();
        assert_eq!(approvals, ["approval-broken", "approval-broken-again"]);
        for (index, request) in open.iter().enumerate() {
            log.close_unreadable_request(
                &broken,
                &closing(kind, &broken, request, 200 + index as u64),
            )
            .unwrap();
        }
        assert!(visited(&log).is_empty(), "{kind}");
        // Closed: a later restart neither reports nor writes anything for it.
        assert_eq!(restart(&mut log, &[]), Ok(Vec::new()));
        assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(8));
    }
}

#[test]
fn a_restart_reports_a_skipped_history_while_a_request_stays_open() {
    let kind = "urn:ads:event:approval.denied:2";
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let broken = unreplayable(&mut log, "broken", 10);
    let skipped = Ok(vec![("broken".to_owned(), crate::Unreadable::ReplayFailed)]);
    assert_eq!(restart(&mut log, &[]), skipped);

    let open = open_requests(&log, &broken);
    log.close_unreadable_request(&broken, &closing(kind, &broken, &open[0], 200))
        .unwrap();
    assert_eq!(open_requests(&log, &broken).len(), 1);
    assert_eq!(restart(&mut log, &[]), skipped);
    assert_eq!(log.verify_chain(), Ok(4));

    log.close_unreadable_request(&broken, &closing(kind, &broken, &open[1], 201))
        .unwrap();
    assert_eq!(restart(&mut log, &[]), Ok(Vec::new()));
    assert_eq!(log.verify_chain(), Ok(5));
}

#[test]
fn a_failed_commit_of_the_restart_pass_waits_for_confirmed_recovery() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let config = StorageConfig::defaults();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = ask(&mut log, "first", 10);

    // Like `append`: the anchor is ahead of the rolled back pass, never accepted as is.
    log.set_commit_hook(Some(|| true));
    assert_eq!(
        restart(&mut log, &["01J00000000000000000000100"]),
        Err(StorageError::Constraint)
    );
    log.set_commit_hook(None);
    assert!(!restarted(&log, &first));
    assert_eq!(
        restart(&mut log, &["01J00000000000000000000100"]),
        Err(StorageError::AnchorMismatch)
    );
    drop(log);
    assert_eq!(
        anchored(&path, &anchor).unwrap_err(),
        StorageError::AnchorMismatch
    );

    let plan = EventLog::plan_reanchor(&path, &config, keys("key-a", 1), &anchor).unwrap();
    assert_eq!(plan.summary().position_delta, Some(-1));
    EventLog::reanchor(&path, &config, keys("key-a", 1), &anchor, plan).unwrap();
    let mut log = anchored(&path, &anchor).unwrap();
    assert_eq!(
        restart(&mut log, &["01J00000000000000000000100"]),
        Ok(Vec::new())
    );
    assert!(restarted(&log, &first));
}

#[test]
fn a_new_event_that_fails_aborts_the_whole_restart_pass() {
    // The second action gets the id of its own plan, then of the first action's plan.
    for (second_id, error) in [
        ("01J00000000000000000000020", StorageError::InvalidEvent),
        ("01J00000000000000000000010", StorageError::Conflict),
    ] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut log = anchored(&path, &anchor).unwrap();
        let first = ask(&mut log, "first", 10);
        let second = ask(&mut log, "second", 20);
        assert_eq!(
            restart(&mut log, &["01J00000000000000000000100", second_id]),
            Err(error),
            "{second_id}"
        );
        assert!(!restarted(&log, &first));
        assert_eq!(log.verify_chain(), Ok(4));
        assert_eq!(
            restart(
                &mut log,
                &["01J00000000000000000000100", "01J00000000000000000000101"]
            ),
            Ok(Vec::new())
        );
        assert!(restarted(&log, &first) && restarted(&log, &second));
    }
}

#[test]
fn an_id_generator_failure_aborts_the_whole_restart_pass() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = ask(&mut log, "first", 10);
    ask(&mut log, "second", 20);
    let mut calls = 0;
    let outcome = log.fail_open_actions(Timestamp::new("2030-01-02T03:10:00Z").unwrap(), || {
        calls += 1;
        match calls {
            1 => Ok(CommonUlidV1::new("01J00000000000000000000100").unwrap()),
            _ => Err(StorageError::Busy),
        }
    });
    assert_eq!(outcome, Err(StorageError::Busy));
    assert!(!restarted(&log, &first));
    assert_eq!(log.verify_chain(), Ok(4));
}
