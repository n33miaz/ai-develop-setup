use super::*;

#[test]
fn external_commitment_refuses_a_cut_tail_and_an_older_copy() {
    for restore_copy in [false, true] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let first = event("task/t1", 1, 1, serde_json::json!({}));
        let second = event("task/t1", 2, 2, serde_json::json!({}));
        let mut log = anchored(&path, &anchor).unwrap();
        log.append(&first).unwrap();
        drop(log);
        let old_file = std::fs::read(&path).unwrap();
        let mut log = anchored(&path, &anchor).unwrap();
        log.append(&second).unwrap();
        drop(log);
        if restore_copy {
            std::fs::write(&path, old_file).unwrap();
        } else {
            tamper(&path, "DELETE FROM event WHERE position = 2", None);
        }
        assert_eq!(open(&path).verify_chain(), Ok(1));
        assert_eq!(
            anchored(&path, &anchor).unwrap_err(),
            StorageError::AnchorMismatch
        );
    }
}

#[test]
fn external_commitment_refuses_a_registered_future_key_before_rotation() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    log.append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO cipher_key VALUES (?1, 'xchacha20poly1305', zeroblob(24), zeroblob(16))",
            ["key-b"],
        )
        .unwrap();
    assert_eq!(
        log.append(&event("task/t1", 2, 2, serde_json::json!({}))),
        Err(StorageError::AnchorMismatch)
    );
    let error = EventLog::open(
        &path,
        &StorageConfig::defaults(),
        keys("key-b", 2),
        Box::new(anchor),
    )
    .unwrap_err();
    assert_eq!(error, StorageError::AnchorMismatch);
}

#[test]
fn unavailable_anchor_blocks_open_and_rolls_back_append() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    anchor.0.lock().unwrap().read_error = Some(StorageError::AnchorUnavailable);
    assert_eq!(
        anchored(&path, &anchor).unwrap_err(),
        StorageError::AnchorUnavailable
    );
    assert!(!path.exists());
    anchor.0.lock().unwrap().read_error = None;
    let mut log = anchored(&path, &anchor).unwrap();
    let event = event("task/t1", 1, 1, serde_json::json!({}));
    for deny_reads in [true, false] {
        {
            let mut state = anchor.0.lock().unwrap();
            state.read_error = deny_reads.then_some(StorageError::AnchorUnavailable);
            state.deny_writes = !deny_reads;
        }
        assert_eq!(log.append(&event), Err(StorageError::AnchorUnavailable));
        assert_eq!(log.head(&event.stream), Ok(0));
    }
    anchor.0.lock().unwrap().deny_writes = false;
    assert_eq!(log.append(&event).unwrap().get(), 1);
    assert_eq!(anchored(&path, &anchor).unwrap().head(&event.stream), Ok(1));
}

#[test]
fn recovery_rechecks_the_confirmed_plan_and_never_silently_enrolls_history() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let config = StorageConfig::defaults();
    let key = || keys("key-a", 1);
    let plan = || EventLog::plan_reanchor(&path, &config, key(), &anchor).unwrap();
    let mut log = open(&path);
    log.append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    assert_eq!(
        anchored(&path, &anchor).unwrap_err(),
        StorageError::AnchorMissing
    );
    let stale = plan();
    assert_eq!(stale.summary().previous_position, None);
    assert_eq!(stale.summary().proposed_position, 1);
    log.append(&event("task/t1", 2, 2, serde_json::json!({})))
        .unwrap();
    assert_eq!(
        EventLog::reanchor(&path, &config, key(), &anchor, stale),
        Err(StorageError::AnchorMismatch)
    );
    EventLog::reanchor(&path, &config, key(), &anchor, plan()).unwrap();
    assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(2));
    let missing = fixture();
    assert_eq!(
        anchored(&missing, &anchor).unwrap_err(),
        StorageError::AnchorMismatch
    );
    assert!(!missing.exists());
}

#[test]
fn append_refuses_changed_history_on_an_open_connection() {
    for (sql, position) in [
        ("DELETE FROM event WHERE position = 2", 3),
        (
            "UPDATE event SET data_ct = zeroblob(length(data_ct)) WHERE position = 2",
            2,
        ),
    ] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut log = anchored(&path, &anchor).unwrap();
        for seq in 1..=3 {
            log.append(&event("task/t1", seq, seq, serde_json::json!({})))
                .unwrap();
        }
        drop(log);
        let mut log = anchored(&path, &anchor).unwrap();
        let before = anchor.0.lock().unwrap().commitment;
        tamper(&path, sql, None);

        let next = event("task/t1", 4, 4, serde_json::json!({}));
        for _ in 0..2 {
            assert_eq!(
                log.append(&next),
                Err(StorageError::HistoryChanged { position })
            );
            assert_eq!(anchor.0.lock().unwrap().commitment, before);
            assert_eq!(log.head(&next.stream), Ok(3));
        }
    }
}

#[test]
fn append_accepts_authenticated_history_from_another_connection() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut first = anchored(&path, &anchor).unwrap();
    let mut second = anchored(&path, &anchor).unwrap();
    first
        .append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    let next = event("task/t1", 2, 2, serde_json::json!({}));
    assert_eq!(second.append(&next).unwrap().get(), 2);
    assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(2));
}

#[test]
fn a_direct_file_write_is_refused_on_append_only_when_always() {
    for always in [false, true] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let config = if always {
            "verify_on_append = 'always'"
        } else {
            ""
        };
        let mut log = anchored_with(&path, &anchor, config);
        // One row per page, so the next append does not rewrite row 2's page.
        let filler = "x".repeat(2500);
        for seq in 1..=3 {
            log.append(&event(
                "task/t1",
                seq,
                seq,
                serde_json::json!({ "f": filler }),
            ))
            .unwrap();
        }
        drop(log);
        let wal = path.with_extension("db-wal");
        assert!(std::fs::metadata(&wal).map_or(true, |m| m.len() == 0));
        let blob = data_ct(&path, 2);
        // Opening verifies the chain, which also loads its pages into the cache.
        let mut log = anchored_with(&path, &anchor, config);
        let before = anchor.0.lock().unwrap().commitment;
        flip_in_file(&path, &blob);

        let next = event("task/t1", 4, 4, serde_json::json!({}));
        if always {
            for _ in 0..2 {
                assert_eq!(
                    log.append(&next),
                    Err(StorageError::HistoryChanged { position: 2 })
                );
                assert_eq!(anchor.0.lock().unwrap().commitment, before);
                assert_eq!(log.head(&next.stream), Ok(3));
            }
        } else {
            // The documented limit: the default mode lets this append through,
            // and the next anchored open is what refuses the history.
            assert_eq!(log.append(&next).unwrap().get(), 4);
            drop(log);
            assert_eq!(
                EventLog::open(
                    &path,
                    &StorageConfig::defaults(),
                    keys("key-a", 1),
                    Box::new(anchor.clone()),
                )
                .unwrap_err(),
                StorageError::ChainBroken { position: 2 }
            );
        }
    }
}

#[test]
fn append_refuses_a_schema_changed_on_an_open_connection() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    log.append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    let before = anchor.0.lock().unwrap().commitment;
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER event_no_update")
        .unwrap();
    let next = event("task/t1", 2, 2, serde_json::json!({}));
    assert_eq!(log.append(&next), Err(StorageError::UnsupportedSchema));
    assert_eq!(anchor.0.lock().unwrap().commitment, before);
    assert_eq!(log.head(&next.stream), Ok(1));
}

#[test]
fn append_reports_a_key_rotated_elsewhere_as_unavailable_not_as_tampering() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut first = anchored(&path, &anchor).unwrap();
    first
        .append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    let mut rotated = EventLog::open(
        &path,
        &StorageConfig::defaults(),
        Box::new(Keys {
            current: ("key-b", 3),
            older: vec![("key-a", 1)],
        }),
        Box::new(anchor.clone()),
    )
    .unwrap();
    rotated
        .append(&event("task/t1", 2, 2, serde_json::json!({})))
        .unwrap();
    let before = anchor.0.lock().unwrap().commitment;
    let next = event("task/t1", 3, 3, serde_json::json!({}));
    assert_eq!(first.append(&next), Err(StorageError::KeyUnavailable));
    assert_eq!(anchor.0.lock().unwrap().commitment, before);
}

#[test]
fn anchored_open_and_recovery_refuse_a_missing_middle_row() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    log.append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    log.append(&gate_event(
        "urn:ads:event:action.started:1",
        "action/a1",
        1,
        2,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&event("task/t1", 2, 3, serde_json::json!({})))
        .unwrap();
    drop(log);
    tamper(&path, "DELETE FROM event WHERE position = 2", None);

    let error = StorageError::ChainBroken { position: 3 };
    assert_eq!(anchored(&path, &anchor).unwrap_err(), error);
    assert_eq!(
        EventLog::plan_reanchor(&path, &StorageConfig::defaults(), keys("key-a", 1), &anchor)
            .unwrap_err(),
        error
    );
}

#[test]
fn failed_sqlite_commit_leaves_the_anchor_ahead_until_confirmed_recovery() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let config = StorageConfig::defaults();
    let mut log = anchored(&path, &anchor).unwrap();
    let first = event("task/t1", 1, 1, serde_json::json!({}));
    let second = event("task/t1", 2, 2, serde_json::json!({}));
    log.append(&first).unwrap();

    log.set_commit_hook(Some(|| true));
    assert_eq!(log.append(&second), Err(StorageError::Constraint));
    log.set_commit_hook(None);
    assert_eq!(log.head(&first.stream), Ok(1));
    assert_eq!(log.append(&second), Err(StorageError::AnchorMismatch));
    assert_eq!(
        anchored(&path, &anchor).unwrap_err(),
        StorageError::AnchorMismatch
    );

    let plan = EventLog::plan_reanchor(&path, &config, keys("key-a", 1), &anchor).unwrap();
    let summary = plan.summary();
    assert_eq!(
        summary,
        crate::anchor::ReanchorSummary {
            previous_id: Some(summary.proposed_id),
            proposed_id: summary.proposed_id,
            location_changed: None,
            previous_position: Some(2),
            proposed_position: 1,
            position_delta: Some(-1),
            same_genesis: Some(true),
            same_last_event: Some(false),
            same_keys_and_artifacts: Some(true),
        }
    );
    EventLog::reanchor(&path, &config, keys("key-a", 1), &anchor, plan).unwrap();
    assert_eq!(
        anchored(&path, &anchor)
            .unwrap()
            .append(&second)
            .unwrap()
            .get(),
        2
    );
}

#[test]
fn recovery_refuses_a_registered_key_without_an_event() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    log.append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    drop(log);
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO cipher_key VALUES (?1, 'xchacha20poly1305', zeroblob(24), zeroblob(16))",
            ["key-b"],
        )
        .unwrap();
    assert_eq!(
        EventLog::plan_reanchor(&path, &StorageConfig::defaults(), keys("key-a", 1), &anchor),
        Err(StorageError::AnchorMismatch)
    );
}
