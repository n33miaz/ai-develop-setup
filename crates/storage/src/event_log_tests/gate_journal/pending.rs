use super::*;

#[test]
fn pending_approvals_lists_only_undecided_requests_in_order() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    // Decided: requested and granted.
    let (granted, _) = approved(&mut log);
    // Planned only: nothing asked.
    let planned = Id::new("planned").unwrap();
    create(&mut log, &planned, 10);
    let mut asked = Vec::new();
    for (index, name) in ["waiting-1", "waiting-2", "waiting-3"].iter().enumerate() {
        let serial = 20 + 2 * index as u64;
        let action_id = Id::new(*name).unwrap();
        create(&mut log, &action_id, serial);
        JournalGate::new(&policy(), &mut log)
            .apply(
                &action_id,
                request(&Id::new(format!("approval-{name}")).unwrap()),
                meta(1, serial + 1),
            )
            .unwrap();
        asked.push(action_id);
    }
    let ids = |histories: Vec<GateHistory>| {
        histories
            .into_iter()
            .map(|history| history.plan.fields().action_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(log.pending_approvals(10, &mut |_| true).unwrap()),
        asked
    );
    assert_eq!(
        ids(log.pending_approvals(2, &mut |_| true).unwrap()),
        asked[..2]
    );
    let pending = log.pending_approvals(10, &mut |_| true).unwrap();
    assert!(pending.iter().all(|history| history.events.len() == 2));
    assert!(!ids(pending).contains(&granted));

    // A denial takes the action out of the list.
    let first = &asked[0];
    let history = log.load(first).unwrap();
    let policy = policy();
    JournalGate::new(&policy, &mut log)
        .apply(
            first,
            Command::Deny {
                action_id: first.clone(),
                approval_id: Id::new("approval-waiting-1").unwrap(),
                plan_hash: history.plan.fields().plan_hash.clone(),
                reason: None,
            },
            meta(2, 40),
        )
        .unwrap();
    assert_eq!(
        ids(log.pending_approvals(10, &mut |_| true).unwrap()),
        asked[1..]
    );

    // The limit counts what the caller keeps: skipped requests never fill the page.
    let last = asked[2].clone();
    let mut only_last = |history: &GateHistory| history.plan.fields().action_id == last;
    assert_eq!(
        ids(log.pending_approvals(1, &mut only_last).unwrap()),
        [asked[2].clone()]
    );
}

#[test]
fn a_request_outside_the_gate_format_does_not_break_the_list() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    // An ordinary row may carry an action id while the gate has none under it.
    log.append(&gate_event(
        "urn:ads:event:approval.requested:2",
        "approval/orphan-approval",
        1,
        1,
        serde_json::json!({ "action_id": "orphan", "approval_id": "orphan-approval" }),
    ))
    .unwrap();
    let waiting = ask(&mut log, "waiting", 10);
    assert_eq!(pending_ids(&log), [waiting]);
}

#[test]
fn a_diverging_anchor_refuses_the_pending_list() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    ask(&mut log, "first", 10);
    let older = anchor.0.lock().unwrap().commitment;
    ask(&mut log, "second", 20);
    anchor.0.lock().unwrap().commitment = older;
    assert_eq!(
        log.pending_approvals(10, &mut |_| true)
            .map(|pending| pending.len()),
        Err(StorageError::AnchorMismatch)
    );
}

#[test]
fn the_read_page_limit_caps_the_pending_list() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored_with(&path, &anchor, "read_page_limit = 1");
    let first = ask(&mut log, "first", 10);
    ask(&mut log, "second", 20);
    assert_eq!(pending_ids(&log), [first]);
}

#[test]
fn an_expiry_through_the_journal_takes_the_action_out_of_the_list() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = ask(&mut log, "first", 10);
    let second = ask(&mut log, "second", 20);
    let plan_hash = log.load(&first).unwrap().plan.fields().plan_hash.clone();
    let mut at_deadline = meta(2, 40);
    at_deadline.ts = Timestamp::new("2030-01-02T03:09:05Z").unwrap();
    JournalGate::new(&policy(), &mut log)
        .apply(
            &first,
            Command::Expire {
                action_id: first.clone(),
                approval_id: Id::new("approval-first").unwrap(),
                plan_hash,
            },
            at_deadline,
        )
        .unwrap();
    assert_eq!(pending_ids(&log), [second]);
}

#[test]
fn pending_candidates_are_visited_once_per_action_in_request_order() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = ask(&mut log, "first", 10);
    let second = ask(&mut log, "second", 20);
    let mut json = log.load(&first).unwrap().events[1].to_json();
    json["id"] = serde_json::json!("01J00000000000000000000030");
    json["stream"] = serde_json::json!("approval/another");
    json["data"]["approval_id"] = serde_json::json!("another");
    GateJournal::append(&mut log, &first, 2, &Event::from_json(json).unwrap()).unwrap();

    // Two open requests do not replay: the action is reported once, not listed.
    assert_eq!(
        visited(&log),
        ["unreadable first history_replay_failed", "ok second"]
    );
    assert_eq!(pending_ids(&log), [second]);
}

#[test]
fn an_unreadable_gate_history_is_reported_once_and_the_walk_goes_on() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let broken = ask(&mut log, "broken", 10);
    // More requests than a history holds: the gate never writes them, a newer core might.
    let requested = log.load(&broken).unwrap().events[1].to_json();
    for extra in 0..4u64 {
        let approval = format!("approval-extra-{extra}");
        let mut json = requested.clone();
        json["id"] = serde_json::json!(format!("01J{:023}", 50 + extra));
        json["stream"] = serde_json::json!(format!("approval/{approval}"));
        json["data"]["approval_id"] = serde_json::json!(approval);
        let event = Event::from_json(json).unwrap();
        GateJournal::append(&mut log, &broken, 2 + extra as usize, &event).unwrap();
    }
    let waiting = ask(&mut log, "waiting", 20);

    assert_eq!(
        visited(&log),
        ["unreadable broken history_undecodable", "ok waiting"]
    );
    assert_eq!(pending_ids(&log), [waiting]);
}

#[test]
fn the_visitor_stops_the_walk_before_the_next_history_is_read() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = ask(&mut log, "first", 10);
    ask(&mut log, "second", 20);
    let mut visits = 0;
    log.visit_pending_approvals(10, &mut |entry, reads, _| {
        visits += 1;
        let crate::Pending::History(history) = entry else {
            panic!("readable history expected");
        };
        assert_eq!(history.plan.fields().action_id, first);
        // The same transaction serves the streams around it, sizes before rows.
        let stream: EventEnvelopeV1Stream =
            serde_json::from_value(serde_json::json!("approval/approval-first")).unwrap();
        let sizes = reads.stream_sizes(&stream, 1, 10).unwrap();
        assert_eq!(sizes.len(), 1);
        assert_eq!(reads.read_stream(&stream, 1, 10).unwrap().len(), 1);
        crate::Visit::Stop
    })
    .unwrap();
    assert_eq!(visits, 1);
}
