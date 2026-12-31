use super::*;

fn artifact(
    id: &str,
    user: &str,
    kind: crate::HandoffArtifactKind,
    body: &str,
) -> crate::HandoffArtifact {
    crate::HandoffArtifact {
        artifact_id: CommonIdV1::new(id.to_owned()).unwrap(),
        user_id: CommonIdV1::new(user.to_owned()).unwrap(),
        kind,
        created_at: CommonTimestampV1::new("2030-01-02T03:04:05Z".to_owned()).unwrap(),
        body: body.to_owned(),
    }
}

#[test]
fn artifact_pair_is_encrypted_atomic_and_isolated_by_user() {
    let path = fixture();
    let mut log = open(&path);
    let state = artifact(
        "state-a",
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# state",
    );
    let prompt = artifact(
        "prompt-a",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "read state-a",
    );
    log.store_handoff_artifacts(&state, &prompt).unwrap();
    let user_a = CommonIdV1::new("user-a".to_owned()).unwrap();
    let user_b = CommonIdV1::new("user-b".to_owned()).unwrap();
    assert_eq!(
        log.read_handoff_artifact(&state.artifact_id, &user_a)
            .unwrap(),
        Some(state)
    );
    assert_eq!(
        log.read_handoff_artifact(&prompt.artifact_id, &user_a)
            .unwrap(),
        Some(prompt)
    );
    assert_eq!(
        log.read_handoff_artifact(&CommonIdV1::new("state-a".to_owned()).unwrap(), &user_b)
            .unwrap(),
        None
    );

    let first = artifact(
        "state-b",
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# second",
    );
    let duplicate = artifact(
        "prompt-a",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "different",
    );
    assert_eq!(
        log.store_handoff_artifacts(&first, &duplicate),
        Err(StorageError::Constraint)
    );
    assert_eq!(
        log.read_handoff_artifact(&first.artifact_id, &user_a)
            .unwrap(),
        None
    );
}

#[test]
fn empty_artifact_is_rejected_without_writing_the_pair() {
    let path = fixture();
    let mut log = open(&path);
    let state = artifact(
        "state-empty",
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# valid",
    );
    let prompt = artifact(
        "prompt-empty",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "",
    );
    assert_eq!(
        log.store_handoff_artifacts(&state, &prompt),
        Err(StorageError::InvalidEvent)
    );
    let user = CommonIdV1::new("user-a".to_owned()).unwrap();
    assert_eq!(
        log.read_handoff_artifact(&state.artifact_id, &user)
            .unwrap(),
        None
    );
}

fn pair(n: u32) -> (crate::HandoffArtifact, crate::HandoffArtifact) {
    let state = artifact(
        &format!("state-{n}"),
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# state",
    );
    let prompt = artifact(
        &format!("prompt-{n}"),
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "read the state",
    );
    (state, prompt)
}

fn store(log: &mut EventLog, n: u32) -> Result<(), StorageError> {
    let (state, prompt) = pair(n);
    log.store_handoff_artifacts(&state, &prompt)
}

fn note(n: u64) -> EventEnvelopeV1 {
    event("task/t1", n, n, serde_json::json!({}))
}

/// Opens with `key-a`, `key-b` or `key-c` as the current key and the others for reading.
fn anchored_as(path: &Path, anchor: &MemoryAnchor, current: &str) -> EventLog {
    let (mut current, older): (Vec<_>, Vec<_>) = [("key-a", 1), ("key-b", 2), ("key-c", 3)]
        .into_iter()
        .partition(|(id, _)| *id == current);
    let keys = Keys {
        current: current.remove(0),
        older,
    };
    EventLog::open(
        path,
        &StorageConfig::defaults(),
        Box::new(keys),
        Box::new(anchor.clone()),
    )
    .unwrap()
}

#[test]
fn first_artifact_pair_of_an_empty_anchored_log_moves_the_anchor() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored_as(&path, &anchor, "key-a");
    store(&mut log, 1).unwrap();
    log.append(&note(1)).unwrap();
    drop(log);
    let mut log = anchored_as(&path, &anchor, "key-a");
    log.append(&note(2)).unwrap();
    assert_eq!(log.verify_chain(), Ok(2));

    let path = fixture();
    let anchor = MemoryAnchor::default();
    store(&mut anchored_as(&path, &anchor, "key-a"), 1).unwrap();
    let mut log = anchored_as(&path, &anchor, "key-a");
    log.append(&note(1)).unwrap();
}

#[test]
fn artifact_pair_under_a_rotated_key_moves_the_anchor() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    anchored_as(&path, &anchor, "key-a")
        .append(&note(1))
        .unwrap();
    store(&mut anchored_as(&path, &anchor, "key-b"), 1).unwrap();
    let mut log = anchored_as(&path, &anchor, "key-b");
    log.append(&note(2)).unwrap();
    drop(log);
    assert_eq!(anchored_as(&path, &anchor, "key-b").verify_chain(), Ok(2));
}

#[test]
fn a_key_used_only_by_artifacts_stays_active_until_the_next_rotation() {
    let path = fixture();
    let mut log = open(&path);
    log.append(&note(1)).unwrap();
    drop(log);
    let config = StorageConfig::defaults();
    let as_key = |id, byte| EventLog::open_unanchored(&path, &config, keys(id, byte)).unwrap();

    let mut log = as_key("key-b", 2);
    store(&mut log, 1).unwrap();
    store(&mut log, 2).unwrap();
    // key-a sealed the last event, but key-b replaced it.
    let mut old = as_key("key-a", 1);
    assert_eq!(old.append(&note(2)), Err(StorageError::WrongKey));
    assert_eq!(store(&mut old, 3), Err(StorageError::WrongKey));
    log.append(&note(2)).unwrap();
    store(&mut log, 3).unwrap();
    assert_eq!(old.append(&note(3)), Err(StorageError::WrongKey));
    assert_eq!(store(&mut old, 4), Err(StorageError::WrongKey));
}

#[test]
fn a_replaced_key_used_only_by_artifacts_is_retired() {
    let config = StorageConfig::defaults();
    for replaced_by_event in [true, false] {
        let path = fixture();
        let as_key = |id, byte| EventLog::open_unanchored(&path, &config, keys(id, byte)).unwrap();
        as_key("key-a", 1).append(&note(1)).unwrap();
        store(&mut as_key("key-b", 2), 1).unwrap();
        let mut newest = as_key("key-c", 3);
        if replaced_by_event {
            newest.append(&note(2)).unwrap();
        } else {
            store(&mut newest, 2).unwrap();
        }
        let next = if replaced_by_event { 3 } else { 2 };
        let mut old = as_key("key-b", 2);
        assert_eq!(old.append(&note(next)), Err(StorageError::WrongKey));
        assert_eq!(store(&mut old, 3), Err(StorageError::WrongKey));
        store(&mut newest, 3).unwrap();
        newest.append(&note(next)).unwrap();
    }
}

#[test]
fn artifacts_are_refused_when_the_log_and_the_anchor_differ() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored_as(&path, &anchor, "key-a");
    log.append(&note(1)).unwrap();
    let before = anchor.0.lock().unwrap().commitment;
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO cipher_key VALUES ('forged', 'xchacha20poly1305', zeroblob(24), zeroblob(16))",
            [],
        )
        .unwrap();
    assert_eq!(store(&mut log, 1), Err(StorageError::AnchorMismatch));
    assert_eq!(anchor.0.lock().unwrap().commitment, before);
}

#[test]
fn unavailable_anchor_rolls_back_the_artifact_pair() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored_as(&path, &anchor, "key-a");
    anchor.0.lock().unwrap().deny_writes = true;
    assert_eq!(store(&mut log, 1), Err(StorageError::AnchorUnavailable));
    let (state, _) = pair(1);
    assert_eq!(
        log.read_handoff_artifact(&state.artifact_id, &state.user_id),
        Ok(None)
    );
    anchor.0.lock().unwrap().deny_writes = false;
    store(&mut log, 1).unwrap();
}

#[test]
fn artifact_bodies_never_reach_database_wal_or_shm() {
    const DOCUMENT_MARKER: &str = "document-body-marker-3c71";
    const PROMPT_MARKER: &str = "prompt-body-marker-9e04";
    const CLEAR_ID: &str = "state-clear-marker-52ad";
    let path = fixture();
    let mut log = open(&path);
    let state = artifact(
        CLEAR_ID,
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        &format!("# state\n{DOCUMENT_MARKER}"),
    );
    let prompt = artifact(
        "prompt-a",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        &format!("read it: {PROMPT_MARKER}"),
    );
    let check = |moment: &str| {
        let all = files(&path);
        for (suffix, bytes) in &all {
            for marker in [DOCUMENT_MARKER, PROMPT_MARKER] {
                assert!(
                    !contains(bytes, marker.as_bytes()),
                    "{marker} in audit.db{suffix} {moment}"
                );
            }
        }
        // Positive control: the same scan finds the clear artifact id.
        assert!(
            all.iter()
                .any(|(_, bytes)| contains(bytes, CLEAR_ID.as_bytes())),
            "{moment}"
        );
        all.into_iter()
            .map(|(suffix, _)| suffix)
            .collect::<Vec<_>>()
    };
    log.store_handoff_artifacts(&state, &prompt).unwrap();
    assert_eq!(check("while open"), ["", "-wal", "-shm"]);
    drop(log);
    assert!(check("after closing").contains(&""));
    let log = open(&path);
    for expected in [state, prompt] {
        assert_eq!(
            log.read_handoff_artifact(&expected.artifact_id, &expected.user_id),
            Ok(Some(expected))
        );
    }
}

#[test]
fn artifact_rows_are_append_only_and_keep_their_order() {
    let path = fixture();
    let mut log = open(&path);
    log.append(&note(1)).unwrap();
    store(&mut log, 1).unwrap();
    drop(log);
    let c = Connection::open(&path).unwrap();
    let last = "(SELECT chain FROM handoff_artifact WHERE sequence = 2)";
    let copy = |verb: &str, sequence: &str, position: &str, id: &str, link: &str| {
        c.execute(
            &format!(
                "{verb} INTO handoff_artifact
                 SELECT {sequence}, {position}, {id}, user_id, kind, created_at, key_id, nonce,
                        encrypted_body, {link}, chain
                 FROM handoff_artifact WHERE sequence = 1"
            ),
            [],
        )
    };
    for sql in [
        "UPDATE handoff_artifact SET event_position = 0",
        "DELETE FROM handoff_artifact",
    ] {
        refused(c.execute(sql, []), sql);
    }
    for (verb, sequence, position, id) in [
        ("INSERT OR REPLACE", "1", "1", "'new'"),
        ("INSERT OR REPLACE", "3", "1", "artifact_id"),
        ("INSERT", "4", "1", "'new'"),
        ("INSERT", "3", "0", "'new'"),
        ("INSERT", "3", "2", "'new'"),
    ] {
        refused(
            copy(verb, sequence, position, id, last),
            &format!("{verb} {sequence} {position} {id}"),
        );
    }
    refused(copy("INSERT", "3", "1", "'new'", "prev_chain"), "link");
    // Control: the same copy with only valid values is accepted.
    assert_eq!(copy("INSERT", "3", "1", "'new'", last).unwrap(), 1);
}

#[test]
fn recovery_accepts_an_authentic_key_used_only_by_artifacts() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    anchored_as(&path, &anchor, "key-a")
        .append(&note(1))
        .unwrap();
    store(&mut anchored_as(&path, &anchor, "key-b"), 1).unwrap();
    let config = StorageConfig::defaults();
    let both = || {
        Box::new(Keys {
            current: ("key-b", 2),
            older: vec![("key-a", 1)],
        })
    };
    // The same key id under another secret does not authenticate the registration.
    let forged = Box::new(Keys {
        current: ("key-b", 9),
        older: vec![("key-a", 1)],
    });
    assert_eq!(
        EventLog::plan_reanchor(&path, &config, forged, &anchor).err(),
        Some(StorageError::WrongKey)
    );

    let plan = EventLog::plan_reanchor(&path, &config, both(), &anchor).unwrap();
    EventLog::reanchor(&path, &config, both(), &anchor, plan).unwrap();
    anchored_as(&path, &anchor, "key-b")
        .append(&note(2))
        .unwrap();
}

/// Copies the first artifact row to a new last row, changed by `change`, whatever the columns.
fn forge_row(path: &Path, change: &str) {
    tamper_with(path, |c| {
        c.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF;
             CREATE TEMP TABLE forged AS SELECT * FROM handoff_artifact WHERE sequence = 1;
             UPDATE forged SET artifact_id = 'forged',
                 sequence = (SELECT max(sequence) + 1 FROM handoff_artifact),
                 event_position = (SELECT coalesce(max(position), 0) FROM event);
             UPDATE forged SET {change};
             INSERT INTO handoff_artifact SELECT * FROM forged;"
        ))
        .unwrap();
    });
}

fn plan_as_key_b(
    path: &Path,
    anchor: &MemoryAnchor,
) -> Result<crate::anchor::ReanchorPlan, StorageError> {
    let keys = Keys {
        current: ("key-b", 2),
        older: vec![("key-a", 1)],
    };
    EventLog::plan_reanchor(path, &StorageConfig::defaults(), Box::new(keys), anchor)
}

/// An event and a pair under `key-a`, then an event under `key-b`.
fn rotated(path: &Path, anchor: &MemoryAnchor) {
    let mut log = anchored_as(path, anchor, "key-a");
    log.append(&note(1)).unwrap();
    store(&mut log, 1).unwrap();
    drop(log);
    anchored_as(path, anchor, "key-b").append(&note(2)).unwrap();
}

fn reopen(path: &Path, anchor: &MemoryAnchor) -> Result<EventLog, StorageError> {
    let keys = Keys {
        current: ("key-b", 2),
        older: vec![("key-a", 1)],
    };
    EventLog::open(
        path,
        &StorageConfig::defaults(),
        Box::new(keys),
        Box::new(anchor.clone()),
    )
}

#[test]
fn a_forged_artifact_row_cannot_bring_a_retired_key_back() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    rotated(&path, &anchor);
    forge_row(&path, "key_id = 'key-a'");
    assert_eq!(
        reopen(&path, &anchor).err(),
        Some(StorageError::AnchorMismatch)
    );
    assert_eq!(
        plan_as_key_b(&path, &anchor).err(),
        Some(StorageError::Tampered)
    );
}

/// Without this, a confirmed recovery would keep a state document whose prompt is gone.
#[test]
fn recovery_refuses_half_of_a_handoff_pair() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    rotated(&path, &anchor);
    tamper_with(&path, |c| {
        c.execute("DELETE FROM handoff_artifact WHERE sequence = 2", [])
            .unwrap();
    });
    assert_eq!(
        plan_as_key_b(&path, &anchor).err(),
        Some(StorageError::Tampered)
    );
}

#[test]
fn removed_artifact_rows_are_detected() {
    for removed in ["sequence = 2", "sequence >= 1"] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        rotated(&path, &anchor);
        let mut log = reopen(&path, &anchor).unwrap();
        tamper_with(&path, |c| {
            c.execute(&format!("DELETE FROM handoff_artifact WHERE {removed}"), [])
                .unwrap();
        });
        let (_, prompt) = pair(1);
        assert_eq!(
            log.read_handoff_artifact(&prompt.artifact_id, &prompt.user_id),
            Err(StorageError::AnchorMismatch)
        );
        assert_eq!(store(&mut log, 2), Err(StorageError::AnchorMismatch));
        assert_eq!(log.append(&note(3)), Err(StorageError::AnchorMismatch));
        drop(log);
        assert_eq!(
            reopen(&path, &anchor).err(),
            Some(StorageError::AnchorMismatch)
        );
    }
}

#[test]
fn a_changed_artifact_row_is_refused_by_every_check_of_the_log() {
    for change in [
        "event_position = 0",
        "artifact_id = 'other'",
        "user_id = 'user-b'",
        "kind = 'opening_prompt'",
        "created_at = '2031-01-02T03:04:05Z'",
        "key_id = 'key-b'",
        "nonce = zeroblob(24)",
        "encrypted_body = zeroblob(17)",
        "prev_chain = zeroblob(32)",
    ] {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        rotated(&path, &anchor);
        let log = reopen(&path, &anchor).unwrap();
        tamper(
            &path,
            &format!("UPDATE handoff_artifact SET {change} WHERE sequence = 1"),
            None,
        );
        assert_eq!(log.verify_chain(), Err(StorageError::Tampered), "{change}");
        drop(log);
        assert_eq!(
            reopen(&path, &anchor).err(),
            Some(StorageError::Tampered),
            "{change}"
        );
        assert_eq!(
            plan_as_key_b(&path, &anchor).err(),
            Some(StorageError::Tampered),
            "{change}"
        );
    }
}

#[test]
fn artifacts_are_refused_when_the_provider_disagrees_with_itself() {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = EventLog::open(
        &path,
        &StorageConfig::defaults(),
        Box::new(super::encryption::Flaky(flag.clone())),
        Box::new(anchor.clone()),
    )
    .unwrap();
    let before = anchor.0.lock().unwrap().commitment;
    flag.store(true, Ordering::SeqCst);
    assert_eq!(store(&mut log, 1), Err(StorageError::WrongKey));
    assert_eq!(anchor.0.lock().unwrap().commitment, before);
    flag.store(false, Ordering::SeqCst);
    store(&mut log, 1).unwrap();
}

#[test]
fn recovery_refuses_an_artifact_under_an_unregistered_key() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    rotated(&path, &anchor);
    forge_row(&path, "key_id = 'unregistered'");
    assert_eq!(
        plan_as_key_b(&path, &anchor).err(),
        Some(StorageError::Tampered)
    );
}

#[test]
fn reading_an_artifact_reports_another_secret_as_the_wrong_key() {
    let path = fixture();
    store(&mut open(&path), 1).unwrap();
    let keys = Keys {
        current: ("key-b", 2),
        older: vec![("key-a", 9)],
    };
    let log = EventLog::open_unanchored(&path, &StorageConfig::defaults(), Box::new(keys)).unwrap();
    let (state, _) = pair(1);
    assert_eq!(
        log.read_handoff_artifact(&state.artifact_id, &state.user_id),
        Err(StorageError::WrongKey)
    );
}

#[test]
fn a_log_that_holds_only_artifacts_is_not_empty() {
    let path = fixture();
    store(&mut open(&path), 1).unwrap();
    tamper_with(&path, |c| {
        c.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM cipher_key")
            .unwrap();
    });
    let anchor = MemoryAnchor::default();
    assert_eq!(
        anchored(&path, &anchor).err(),
        Some(StorageError::AnchorMissing)
    );
    assert_eq!(anchor.0.lock().unwrap().commitment, None);
}
