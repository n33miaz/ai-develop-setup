use super::*;

#[test]
fn racing_connections_on_same_seq_let_exactly_one_in() {
    for attempt in 0..10u64 {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut first = anchored(&path, &anchor).unwrap();
        first
            .append(&event("task/race", 1, 1, serde_json::json!({})))
            .unwrap();
        let second = anchored(&path, &anchor).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = [first, second]
                .into_iter()
                .enumerate()
                .map(|(index, mut log)| {
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let e = event(
                            "task/race",
                            2,
                            10 + index as u64,
                            serde_json::json!({ "attempt": attempt }),
                        );
                        barrier.wait();
                        log.append(&e).map(|p| p.get())
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(
            results.iter().filter(|r| **r == Ok(2)).count(),
            1,
            "{results:?}"
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| **r == Err(StorageError::Conflict))
                .count(),
            1,
            "{results:?}"
        );
        let log = anchored(&path, &anchor).unwrap();
        assert_eq!(log.head(&stream("task/race")), Ok(2));
        assert_eq!(log.verify_chain(), Ok(2));
    }
}

#[test]
fn seq_gap_or_repeat_is_refused_by_api_and_database() {
    let path = fixture();
    let mut log = open(&path);
    log.append(&event("task/t1", 1, 1, serde_json::json!({})))
        .unwrap();
    for (name, seq) in [("task/t1", 1), ("task/t1", 3), ("task/new", 2)] {
        assert_eq!(
            log.append(&event(name, seq, 50 + seq, serde_json::json!({})))
                .unwrap_err(),
            StorageError::Conflict
        );
    }
    assert_eq!(log.head(&stream("task/t1")), Ok(1));
    assert_eq!(log.head(&stream("task/new")), Ok(0));
    drop(log);
    let c = Connection::open(&path).unwrap();
    // Copy of the last row, valid in every column except the one each case breaks.
    let insert = |id: &str, seq: &str, position: &str, prev: &str, verb: &str| {
        c.execute(
            &format!(
                "{verb} INTO event SELECT {position}, format, '{id}', type, ts, stream, {seq}, \
                 actor_kind, actor_id, cause, data_class, action_id, approval_id, key_id, \
                 nonce, data_ct, {prev}, chain \
                 FROM event WHERE position = (SELECT max(position) FROM event)"
            ),
            [],
        )
    };
    let constraint = |result: rusqlite::Result<usize>| match result {
        Err(rusqlite::Error::SqliteFailure(e, _)) => {
            assert_eq!(e.code, rusqlite::ErrorCode::ConstraintViolation)
        }
        other => panic!("not refused: {other:?}"),
    };
    let next = "position + 1";
    let new_id = "01J00000000000000000000077";
    constraint(insert(new_id, "seq + 2", next, "chain", "INSERT"));
    constraint(insert(new_id, "seq", next, "chain", "INSERT"));
    constraint(insert(new_id, "seq + 1", "position + 2", "chain", "INSERT"));
    constraint(insert(new_id, "seq + 1", "NULL", "chain", "INSERT"));
    constraint(insert(new_id, "seq + 1", next, "zeroblob(32)", "INSERT"));
    // Replacing an existing row would delete it without the delete trigger.
    constraint(insert(
        "01J00000000000000000000001",
        "seq + 1",
        next,
        "chain",
        "INSERT OR REPLACE",
    ));
    constraint(insert(
        new_id,
        "seq + 1",
        "position",
        "chain",
        "INSERT OR REPLACE",
    ));
    // Control: the same copy with only valid values is accepted.
    assert_eq!(
        insert(new_id, "seq + 1", next, "chain", "INSERT").unwrap(),
        1
    );
}

#[test]
fn update_and_delete_are_refused_by_database() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let c = Connection::open(&path).unwrap();
    for sql in [
        "UPDATE event SET ts = ts",
        "UPDATE event SET data_ct = data_ct WHERE position = 2",
        "DELETE FROM event WHERE position = 3",
        "DELETE FROM event",
        "UPDATE cipher_key SET key_check = key_check",
        "DELETE FROM cipher_key",
        "INSERT OR REPLACE INTO cipher_key SELECT * FROM cipher_key",
    ] {
        match c.execute(sql, []) {
            Err(rusqlite::Error::SqliteFailure(e, _)) => {
                assert_eq!(e.code, rusqlite::ErrorCode::ConstraintViolation, "{sql}")
            }
            other => panic!("not refused: {sql} {other:?}"),
        }
    }
    drop(c);
    let log = open(&path);
    assert_eq!(log.verify_chain(), Ok(3));
    assert_eq!(log.read_stream(&stream("task/t1"), 1, 10).unwrap().len(), 3);
}

#[test]
fn every_write_verb_that_could_replace_or_skip_is_refused() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let c = Connection::open(&path).unwrap();
    let last_id: String = c
        .query_row("SELECT id FROM event WHERE position = 3", [], |r| r.get(0))
        .unwrap();
    // A copy of the last row with a new id and the next position and link, but
    // the repeated (stream, seq) 3: REPLACE would delete the old row silently.
    let copy = |verb: &str, seq: &str, tail: &str| {
        c.execute(
            &format!(
                "{verb} INTO event SELECT position + 1, format, '01J00000000000000000000077', \
                 type, ts, stream, {seq}, actor_kind, actor_id, cause, data_class, action_id, \
                 approval_id, key_id, nonce, data_ct, chain, chain \
                 FROM event WHERE position = 3 {tail}"
            ),
            [],
        )
    };
    refused(copy("INSERT OR REPLACE", "seq", ""), "insert or replace");
    refused(copy("REPLACE", "seq", ""), "replace into");
    refused(copy("INSERT OR IGNORE", "seq + 2", ""), "insert or ignore");
    refused(
        copy(
            "INSERT",
            "seq",
            "ON CONFLICT (stream, seq) DO UPDATE SET ts = excluded.ts",
        ),
        "upsert update",
    );
    refused(
        copy("INSERT", "seq", "ON CONFLICT DO NOTHING"),
        "upsert nothing",
    );
    refused(
        c.execute("UPDATE OR REPLACE event SET seq = 2 WHERE position = 3", []),
        "update or replace",
    );
    let still: String = c
        .query_row(
            "SELECT id FROM event WHERE stream = 'task/t1' AND seq = 3",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(still, last_id);
    drop(c);
    assert_eq!(count(&path), 3);
    let log = open(&path);
    assert_eq!(log.verify_chain(), Ok(3));
    assert_eq!(log.read_stream(&stream("task/t1"), 1, 10).unwrap().len(), 3);
}

#[test]
fn held_write_lock_gives_busy_without_writing() {
    let path = fixture();
    let config = StorageConfig::from_toml_str("busy_timeout_ms = 0").unwrap();
    // Opened before the lock is taken: opening runs the migration under it.
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let first = event("task/t1", 1, 1, serde_json::json!({}));
    assert_eq!(log.append(&first).unwrap_err(), StorageError::Busy);
    assert_eq!(log.head(&stream("task/t1")), Ok(0));
    holder.execute_batch("COMMIT").unwrap();
    // Busy means retry the same event.
    assert_eq!(log.append(&first).unwrap().get(), 1);
}
