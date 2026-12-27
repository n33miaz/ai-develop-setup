use super::*;

/// An action whose history holds more requests than a history does: four extra approvals
/// beside its own, none decided.
fn broken(log: &mut EventLog, name: &str, serial: u64) -> Id {
    let action_id = ask(log, name, serial);
    let requested = log.load(&action_id).unwrap().events[1].to_json();
    for extra in 0..4u64 {
        let approval = format!("approval-{name}-extra-{extra}");
        let mut json = requested.clone();
        json["id"] = serde_json::json!(format!("01J{:023}", serial + 50 + extra));
        json["stream"] = serde_json::json!(format!("approval/{approval}"));
        json["data"]["approval_id"] = serde_json::json!(approval);
        let event = Event::from_json(json).unwrap();
        GateJournal::append(log, &action_id, 2 + extra as usize, &event).unwrap();
    }
    action_id
}

fn unreadable(log: &EventLog) -> Vec<String> {
    let mut seen = Vec::new();
    log.visit_pending_approvals(10, &mut |entry, _, _| {
        if let crate::Pending::Unreadable(id, _) = entry {
            seen.push(id);
        }
        crate::Visit::Skip
    })
    .unwrap();
    seen
}

#[test]
fn closing_every_open_request_takes_an_unreadable_history_out_of_the_pending() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let action = broken(&mut log, "broken", 10);
    let waiting = ask(&mut log, "waiting", 100);
    assert_eq!(unreadable(&log), ["broken"]);
    let open = open_requests(&log, &action);
    assert_eq!(open.len(), 5);
    let plan_hash = log.load(&waiting).unwrap().plan.fields().plan_hash.clone();
    assert!(
        open.iter()
            .all(|request| request.plan_hash == plan_hash.as_str())
    );

    let kinds = [
        "urn:ads:event:approval.denied:2",
        "urn:ads:event:approval.expired:2",
    ];
    for (index, request) in open.iter().enumerate() {
        let kind = kinds[index % 2];
        log.close_unreadable_request(
            &action,
            &closing(kind, &action, request, 200 + index as u64),
        )
        .unwrap();
    }
    assert!(unreadable(&log).is_empty());
    assert_eq!(pending_ids(&log), [waiting]);
    assert_eq!(
        log.closable_requests(&action, 100).unwrap(),
        crate::Closable::Requests(Vec::new())
    );
    // A request closed once is not closed again.
    assert_eq!(
        log.close_unreadable_request(&action, &closing(kinds[0], &action, &open[0], 300)),
        Err(StorageError::Conflict)
    );
    assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(13));
}

#[test]
fn an_unreadable_request_never_expires_before_its_deadline() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let action = broken(&mut log, "broken", 10);
    let open = open_requests(&log, &action);
    assert_eq!(open[0].expires_at, "2030-01-02T03:09:05Z");
    for early in ["2030-01-02T03:09:04.999999Z", "2026-11-19T12:00:00Z"] {
        let mut expiry = closing("urn:ads:event:approval.expired:2", &action, &open[0], 200);
        expiry.ts = CommonTimestampV1::new(early).unwrap();
        assert_eq!(
            log.close_unreadable_request(&action, &expiry),
            Err(StorageError::InvalidEvent),
            "{early}"
        );
    }
    assert_eq!(log.verify_chain(), Ok(6));
    assert_eq!(open_requests(&log, &action), open);
    // The same instant in another form is the deadline itself; a denial needs no deadline.
    let mut expiry = closing("urn:ads:event:approval.expired:2", &action, &open[0], 201);
    expiry.ts = CommonTimestampV1::new("2030-01-02T03:09:05.000Z").unwrap();
    log.close_unreadable_request(&action, &expiry).unwrap();
    let denial = closing("urn:ads:event:approval.denied:2", &action, &open[1], 202);
    assert_eq!(denial.ts.as_str(), "2026-11-19T12:00:00Z");
    log.close_unreadable_request(&action, &denial).unwrap();
    assert_eq!(open_requests(&log, &action), open[2..]);
}

#[test]
fn a_readable_history_is_never_closed_and_nothing_is_written() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let waiting = ask(&mut log, "waiting", 10);
    assert_eq!(
        log.closable_requests(&waiting, 100).unwrap(),
        crate::Closable::Readable
    );
    let history = log.load(&waiting).unwrap();
    let request = crate::OpenRequest {
        approval_id: "approval-waiting".into(),
        plan_hash: history.plan.fields().plan_hash.as_str().to_owned(),
        expires_at: "2030-01-02T03:09:05Z".into(),
        next_seq: 2,
    };
    assert_eq!(
        log.close_unreadable_request(
            &waiting,
            &closing("urn:ads:event:approval.denied:2", &waiting, &request, 30)
        ),
        Err(StorageError::Conflict)
    );
    assert_eq!(log.verify_chain(), Ok(2));
    assert_eq!(pending_ids(&log), [waiting]);
    assert_eq!(
        log.closable_requests(&Id::new("unknown").unwrap(), 100)
            .unwrap(),
        crate::Closable::Missing
    );
}

#[test]
fn closing_never_grants_and_never_names_another_request() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let action = broken(&mut log, "broken", 10);
    let other = broken(&mut log, "other", 100);
    let open = open_requests(&log, &action);
    let mut grant = closing("urn:ads:event:approval.granted:2", &action, &open[0], 300);
    grant
        .data
        .insert("via".into(), serde_json::json!("local_ui"));
    assert_eq!(
        log.close_unreadable_request(&action, &grant),
        Err(StorageError::InvalidEvent)
    );
    // A request of another action, under this one's id.
    let foreign = &open_requests(&log, &other)[0];
    assert_eq!(
        log.close_unreadable_request(
            &action,
            &closing("urn:ads:event:approval.denied:2", &other, foreign, 301)
        ),
        Err(StorageError::InvalidEvent)
    );
    let mut wrong_hash = closing("urn:ads:event:approval.denied:2", &action, &open[0], 302);
    wrong_hash.data.insert(
        "plan_hash".into(),
        serde_json::json!(format!("sha256:{}", "0".repeat(64))),
    );
    assert_eq!(
        log.close_unreadable_request(&action, &wrong_hash),
        Err(StorageError::InvalidEvent)
    );
    assert_eq!(log.verify_chain(), Ok(12));
    assert_eq!(unreadable(&log), ["broken", "other"]);
}
