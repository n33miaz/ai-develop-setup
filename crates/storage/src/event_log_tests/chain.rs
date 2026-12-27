use super::*;

#[test]
fn verify_chain_points_to_first_altered_or_missing_row() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    assert_eq!(log.verify_chain(), Ok(3));
    drop(log);
    let mut bytes = data_ct(&path, 2);
    bytes[0] ^= 1;
    tamper(
        &path,
        "UPDATE event SET data_ct = ?1 WHERE position = 2",
        Some(bytes),
    );
    assert_eq!(
        open(&path).verify_chain(),
        Err(StorageError::ChainBroken { position: 2 })
    );
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    tamper(&path, "DELETE FROM event WHERE position = 2", None);
    assert_eq!(
        open(&path).verify_chain(),
        Err(StorageError::ChainBroken { position: 3 })
    );
}

#[test]
fn reordered_rows_break_the_chain() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    tamper_with(&path, |c| {
        c.execute_batch(
            "UPDATE event SET position = 100 WHERE position = 2;
             UPDATE event SET position = 2 WHERE position = 3;
             UPDATE event SET position = 3 WHERE position = 100;",
        )
        .unwrap();
    });
    assert_eq!(
        open(&path).verify_chain(),
        Err(StorageError::ChainBroken { position: 2 })
    );
}

#[test]
fn cut_tail_passes_but_a_forged_row_does_not() {
    // Known limit: without an anchor outside the file, a cut tail is a valid chain.
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    tamper(&path, "DELETE FROM event WHERE position = 3", None);
    assert_eq!(open(&path).verify_chain(), Ok(2));
    // A plain INSERT, no trigger removed, with every clear column right but a link
    // computed without the key: the database takes it, the chain refuses it.
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let c = Connection::open(&path).unwrap();
    assert_eq!(
        c.execute(
            "INSERT INTO event SELECT 4, format, '01J00000000000000000000004', type, ts, \
             stream, 4, actor_kind, actor_id, NULL, data_class, action_id, approval_id, key_id, \
             randomblob(24), randomblob(40), chain, randomblob(32) \
             FROM event WHERE position = 3",
            [],
        )
        .unwrap(),
        1
    );
    drop(c);
    let log = open(&path);
    assert_eq!(
        log.verify_chain(),
        Err(StorageError::ChainBroken { position: 4 })
    );
    assert_eq!(
        log.read_stream(&stream("task/t1"), 4, 1).unwrap_err(),
        StorageError::Tampered
    );
}

#[test]
fn external_connection_cannot_modify_genesis() {
    let path = fixture();
    drop(open(&path));
    let connection = Connection::open(&path).unwrap();
    for sql in [
        "UPDATE log_genesis SET link = zeroblob(32)",
        "DELETE FROM log_genesis",
        "INSERT OR REPLACE INTO log_genesis VALUES (1, zeroblob(32))",
        "INSERT INTO log_genesis VALUES (1, zeroblob(32)) ON CONFLICT(singleton) DO UPDATE SET link = excluded.link",
    ] {
        let error = connection.execute(sql, []).unwrap_err();
        assert!(
            matches!(error, rusqlite::Error::SqliteFailure(_, Some(message)) if message == "append-only")
        );
    }
    connection
        .execute_batch("DROP TRIGGER log_genesis_no_delete")
        .unwrap();
    assert_eq!(
        AuditStore::open(&path, &StorageConfig::defaults()).unwrap_err(),
        StorageError::UnsupportedSchema
    );
}

#[test]
fn missing_genesis_breaks_the_chain_at_position_one() {
    let path = fixture();
    drop(open(&path));
    let connection = Connection::open(&path).unwrap();
    let trigger: Option<String> = connection
        .query_row(
            "SELECT (SELECT sql FROM sqlite_schema WHERE name = 'log_genesis_no_delete')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute_batch("DROP TRIGGER IF EXISTS log_genesis_no_delete; DELETE FROM log_genesis")
        .unwrap();
    if let Some(sql) = trigger {
        connection.execute_batch(&sql).unwrap();
    }
    drop(connection);
    let mut log = open(&path);
    let error = StorageError::ChainBroken { position: 1 };
    assert_eq!(log.verify_chain(), Err(error));
    assert_eq!(
        log.append(&event("task/t1", 1, 1, serde_json::json!({}))),
        Err(error)
    );
}

#[test]
fn genesis_is_distinct_per_database_and_binds_the_first_row() {
    let first_link = |path: &Path| {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT prev_chain FROM event WHERE position = 1", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .unwrap()
    };
    let first = fixture();
    let second = fixture();
    for path in [&first, &second] {
        let mut log = open(path);
        three(&mut log);
        assert_eq!(log.verify_chain(), Ok(3));
    }
    assert_ne!(first_link(&first), [0; 32]);
    assert_ne!(first_link(&first), first_link(&second));
    let other = first_link(&second);
    tamper(
        &first,
        "UPDATE event SET prev_chain = ?1 WHERE position = 1",
        Some(other),
    );
    assert_eq!(
        open(&first).verify_chain(),
        Err(StorageError::ChainBroken { position: 1 })
    );
}

#[test]
fn verify_chain_reports_the_position_of_rows_it_cannot_link() {
    // A row under a key id registered by the forger: the provider has no key.
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let c = Connection::open(&path).unwrap();
    c.execute(
        "INSERT INTO cipher_key VALUES ('zz', 'xchacha20poly1305', zeroblob(24), zeroblob(16))",
        [],
    )
    .unwrap();
    c.execute(
        "INSERT INTO event SELECT 4, format, '01J00000000000000000000004', type, ts, stream, \
         4, actor_kind, actor_id, NULL, data_class, action_id, approval_id, 'zz', nonce, \
         data_ct, chain, randomblob(32) FROM event WHERE position = 3",
        [],
    )
    .unwrap();
    drop(c);
    assert_eq!(
        open(&path).verify_chain(),
        Err(StorageError::ChainBroken { position: 4 })
    );
    // A row of a format this build does not know.
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let c = Connection::open(&path).unwrap();
    c.execute(
        "INSERT INTO event SELECT 4, 2, '01J00000000000000000000004', type, ts, stream, 4, \
         actor_kind, actor_id, NULL, data_class, action_id, approval_id, key_id, nonce, \
         data_ct, chain, chain FROM event WHERE position = 3",
        [],
    )
    .unwrap();
    drop(c);
    assert_eq!(
        open(&path).verify_chain(),
        Err(StorageError::ChainBroken { position: 4 })
    );
}

#[test]
fn tampering_right_after_a_key_rotation_breaks_the_chain_there() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let rotated = || {
        Box::new(Keys {
            current: ("key-b", 3),
            older: vec![("key-a", 1)],
        })
    };
    let mut log = EventLog::open_unanchored(&path, &StorageConfig::defaults(), rotated()).unwrap();
    log.append(&event("task/t1", 4, 4, serde_json::json!({ "n": 4 })))
        .unwrap();
    log.append(&event("task/t1", 5, 5, serde_json::json!({ "n": 5 })))
        .unwrap();
    assert_eq!(log.verify_chain(), Ok(5));
    drop(log);
    tamper(
        &path,
        "UPDATE event SET ts = '2026-11-19T12:00:09Z' WHERE position = 4",
        None,
    );
    let log = EventLog::open_unanchored(&path, &StorageConfig::defaults(), rotated()).unwrap();
    assert_eq!(
        log.verify_chain(),
        Err(StorageError::ChainBroken { position: 4 })
    );
}
