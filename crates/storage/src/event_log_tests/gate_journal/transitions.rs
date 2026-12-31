use super::*;

struct RacingJournal<'a> {
    log: EventLog,
    barrier: &'a Barrier,
}

impl GateJournal for RacingJournal<'_> {
    fn load(&mut self, action_id: &Id) -> Result<GateHistory, JournalError> {
        let result = self.log.load(action_id);
        self.barrier.wait();
        result
    }

    fn create(&mut self, plan: &ActionPlanRecord, first: &Event) -> Result<(), JournalError> {
        self.log.create(plan, first)
    }

    fn append(
        &mut self,
        action_id: &Id,
        expected: usize,
        event: &Event,
    ) -> Result<(), JournalError> {
        GateJournal::append(&mut self.log, action_id, expected, event)
    }
}

#[test]
fn only_one_writer_spends_an_approval() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut first = anchored(&path, &anchor).unwrap();
    let (action_id, approval_id) = approved(&mut first);
    let second = anchored(&path, &anchor).unwrap();
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let [left, right] = [(first, 4), (second, 5)].map(|(log, serial)| {
            let action_id = &action_id;
            let barrier = &barrier;
            scope.spawn(move || {
                let mut journal = RacingJournal { log, barrier };
                JournalGate::new(&policy(), &mut journal).authorize(action_id, meta(2, serial))
            })
        });
        [left.join().unwrap(), right.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(JournalError::Conflict)))
            .count(),
        1
    );
    let mut reopened = anchored(&path, &anchor).unwrap();
    assert_eq!(reopened.verify_chain(), Ok(4));
    let next = Id::new("another-build").unwrap();
    create(&mut reopened, &next, 6);
    assert_eq!(
        JournalGate::new(&policy(), &mut reopened).apply(&next, request(&approval_id), meta(1, 7)),
        Err(JournalError::Conflict)
    );
}

#[test]
fn recovery_after_start_does_not_issue_a_second_permit() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let action_id;
    {
        let mut log = anchored(&path, &anchor).unwrap();
        (action_id, _) = approved(&mut log);
        let _started = JournalGate::new(&policy(), &mut log)
            .authorize(&action_id, meta(2, 4))
            .unwrap();
    }
    let mut log = anchored(&path, &anchor).unwrap();
    let policy = GatePolicy::from_toml_str(
        "quarantine_enabled = false",
        &HostFacts {
            user_home: "/home/test",
        },
    )
    .unwrap()
    .with_work_roots(vec![
        ads_core::gate::AbsPath::parse("/home/test/work").unwrap(),
    ]);
    let mut gate = JournalGate::new(&policy, &mut log);
    assert!(matches!(
        gate.inspect(&action_id).unwrap().state,
        State::Executing { .. }
    ));
    assert_eq!(
        gate.authorize(&action_id, meta(3, 5)),
        Err(JournalError::Transition)
    );
    gate.apply(
        &action_id,
        Command::Fail {
            error_code: ads_core::gate::ErrorCode::new("E_INTERRUPTED").unwrap(),
        },
        meta(3, 6),
    )
    .unwrap();
    drop(log);

    let mut log = anchored(&path, &anchor).unwrap();
    let snapshot = JournalGate::new(&policy, &mut log)
        .inspect(&action_id)
        .unwrap();
    assert_eq!(snapshot.state, State::Failed);
    assert_eq!(snapshot.policy_warning, Some(JournalError::PolicyChanged));
}

#[test]
fn an_authenticated_v4_log_keeps_its_anchor_after_migration() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = event("task/t1", 1, 9, serde_json::json!({}));
    log.append(&first).unwrap();
    drop(log);
    let old_anchor = anchor.0.lock().unwrap().commitment;
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(crate::migrate::DROP_HANDOFF_ARTIFACTS_SQL)
        .unwrap();
    connection
        .execute_batch(crate::migrate::DROP_QUEUE_BINDING_SQL)
        .unwrap();
    connection
        .execute_batch(crate::migrate::DROP_GATE_JOURNAL_SQL)
        .unwrap();
    connection.pragma_update(None, "user_version", 4).unwrap();
    drop(connection);

    let mut log = anchored(&path, &anchor).unwrap();
    assert_eq!(anchor.0.lock().unwrap().commitment, old_anchor);
    assert_eq!(
        log.read_stream(&first.stream, 1, 1).unwrap()[0].event,
        first
    );
    let version: i64 = Connection::open(&path)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let (action_id, _) = approved(&mut log);
    JournalGate::new(&policy(), &mut log)
        .authorize(&action_id, meta(2, 4))
        .unwrap();
}

#[test]
fn a_collision_on_an_altered_row_is_an_integrity_failure() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (action_id, _) = approved(&mut log);
    let (_, started) = JournalGate::new(&policy(), &mut log)
        .authorize(&action_id, meta(2, 4))
        .unwrap()
        .into_parts();
    assert_eq!(
        GateJournal::append(&mut log, &action_id, 4, &started),
        Err(JournalError::Conflict)
    );
    tamper(
        &path,
        "UPDATE event SET data_ct = zeroblob(length(data_ct)) WHERE position = 4",
        None,
    );
    assert_eq!(
        GateJournal::append(&mut log, &action_id, 4, &started),
        Err(JournalError::Integrity)
    );
}

#[test]
fn journal_distinguishes_integrity_errors_from_an_unavailable_vault() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (action_id, _) = approved(&mut log);
    anchor.0.lock().unwrap().read_error = Some(StorageError::AnchorUnavailable);
    assert!(matches!(
        log.load(&action_id),
        Err(JournalError::Unavailable)
    ));
    {
        let mut state = anchor.0.lock().unwrap();
        state.read_error = None;
        state.commitment = None;
    }
    assert!(matches!(log.load(&action_id), Err(JournalError::Integrity)));
    for error in [
        StorageError::DuplicateDatabaseIdentity,
        StorageError::NonCanonicalDatabase,
    ] {
        anchor.0.lock().unwrap().read_error = Some(error);
        assert!(
            matches!(log.load(&action_id), Err(JournalError::Integrity)),
            "{error:?}"
        );
    }
}

#[test]
fn journal_rejects_an_altered_record_even_with_an_open_connection() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (action_id, _) = approved(&mut log);
    tamper(
        &path,
        "UPDATE event SET data_ct = zeroblob(length(data_ct)) WHERE position = 1",
        None,
    );
    assert_eq!(
        JournalGate::new(&policy(), &mut log).authorize(&action_id, meta(2, 4)),
        Err(JournalError::Integrity)
    );
}

/// `event` under a new id and `seq`, with `change` applied to its JSON.
fn edited(
    event: &Event,
    serial: u64,
    seq: u64,
    change: impl FnOnce(&mut serde_json::Value),
) -> Event {
    let mut json = event.to_json();
    json["id"] = format!("01J{serial:023}").into();
    json["seq"] = seq.into();
    change(&mut json);
    Event::from_json(json).unwrap()
}

fn started(log: &mut EventLog) -> (Id, Event) {
    let (action_id, _) = approved(log);
    let (_, started) = JournalGate::new(&policy(), log)
        .authorize(&action_id, meta(2, 4))
        .unwrap()
        .into_parts();
    (action_id, started)
}

#[test]
fn a_second_start_with_a_free_sequence_is_refused() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (action_id, started) = started(&mut log);
    let again = edited(&started, 5, 3, |_| ());
    assert_eq!(
        GateJournal::append(&mut log, &action_id, 4, &again),
        Err(JournalError::Conflict)
    );
    assert_eq!(log.verify_chain(), Ok(4));
}

#[test]
fn an_approval_belongs_to_one_action_even_with_a_free_sequence() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (owner, _) = approved(&mut log);
    let requested = log.load(&owner).unwrap().events[1].clone();
    let other = Id::new("another-build").unwrap();
    create(&mut log, &other, 5);
    let stolen = edited(&requested, 6, 3, |json| {
        json["data"]["action_id"] = other.as_str().into();
    });
    assert_eq!(
        GateJournal::append(&mut log, &other, 1, &stolen),
        Err(JournalError::Conflict)
    );
    assert_eq!(log.verify_chain(), Ok(4));
}

#[test]
fn a_plain_append_cannot_write_into_a_journal_action() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (_, started) = started(&mut log);
    let again = edited(&started, 5, 3, |_| ());
    let envelope: EventEnvelopeV1 = serde_json::from_value(again.to_json()).unwrap();
    assert_eq!(log.append(&envelope), Err(StorageError::InvalidEvent));
    assert_eq!(log.verify_chain(), Ok(4));
}

#[test]
fn a_deleted_start_does_not_reopen_the_action() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (action_id, _) = started(&mut log);
    log.append(&event("task/t1", 1, 5, serde_json::json!({})))
        .unwrap();
    tamper(&path, "DELETE FROM event WHERE position = 4", None);
    let policy = policy();
    let mut gate = JournalGate::new(&policy, &mut log);
    assert_eq!(gate.inspect(&action_id), Err(JournalError::Integrity));
    assert_eq!(
        gate.authorize(&action_id, meta(2, 6)),
        Err(JournalError::Integrity)
    );
}

#[test]
fn each_transition_authenticates_the_chain_once() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let (action_id, _) = approved(&mut log);
    log.verifications = 0;
    let policy = policy();
    let mut gate = JournalGate::new(&policy, &mut log);
    let (permit, _) = gate.authorize(&action_id, meta(2, 4)).unwrap().into_parts();
    gate.apply(&action_id, Command::Executed { permit }, meta(3, 5))
        .unwrap();
    assert!(matches!(
        gate.inspect(&action_id).unwrap().state,
        State::Executed
    ));
    assert_eq!(log.verifications, 3);
    assert_eq!(log.verify_chain(), Ok(5));
}

#[test]
fn a_transition_still_checks_rows_of_other_streams() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    log.append(&event("task/t1", 1, 9, serde_json::json!({})))
        .unwrap();
    let (action_id, _) = approved(&mut log);
    tamper(
        &path,
        "UPDATE event SET ts = '2031-01-01T00:00:00Z' WHERE position = 1",
        None,
    );
    assert_eq!(
        JournalGate::new(&policy(), &mut log)
            .authorize(&action_id, meta(2, 4))
            .map(drop),
        Err(JournalError::Integrity)
    );
}

#[test]
fn concurrent_starts_through_the_log_issue_one_permit() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut first = anchored(&path, &anchor).unwrap();
    let (action_id, _) = approved(&mut first);
    let second = anchored(&path, &anchor).unwrap();
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let [left, right] = [(first, 4), (second, 5)].map(|(mut log, serial)| {
            let action_id = &action_id;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                JournalGate::new(&policy(), &mut log)
                    .authorize(action_id, meta(2, serial))
                    .map(drop)
            })
        });
        [left.join().unwrap(), right.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        results.contains(&Err(JournalError::Transition)),
        "{results:?}"
    );
    assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(4));
}

#[test]
fn queue_and_gate_events_share_one_anchored_log() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let queue = |seq: u64, n: u64, kind: &str, data: serde_json::Value| EventEnvelopeV1 {
        r#type: EventEnvelopeV1Type::new(format!("urn:ads:event:queue.{kind}")).unwrap(),
        ..event("queue/q1", seq, n, data)
    };
    let created = queue(
        1,
        20,
        "created:1",
        serde_json::json!({
            "queue_id": "q1", "owner_id": "owner-01", "via": "local_ui", "state": "stopped"
        }),
    );
    log.append(&created).unwrap();
    let (action_id, _) = approved(&mut log);
    let enabled = queue(
        2,
        21,
        "enabled:1",
        serde_json::json!({ "queue_id": "q1", "owner_id": "owner-01", "via": "local_ui" }),
    );
    log.append(&enabled).unwrap();
    JournalGate::new(&policy(), &mut log)
        .authorize(&action_id, meta(2, 4))
        .unwrap();
    let read: Vec<_> = log
        .read_queue(&CommonIdV1::new("q1").unwrap())
        .unwrap()
        .into_iter()
        .map(|stored| stored.event)
        .collect();
    assert_eq!(read, vec![created, enabled]);
    assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(6));
}
