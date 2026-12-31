use super::*;

#[test]
fn sentinel_never_reaches_database_wal_or_shm() {
    let path = fixture();
    let mut log = open(&path);
    let events = three(&mut log);
    let suffixes: Vec<_> = files(&path).into_iter().map(|(s, _)| s).collect();
    assert_eq!(suffixes, ["", "-wal", "-shm"]);
    assert_no_sentinel(&path);
    drop(log);
    assert_no_sentinel(&path);
    let log = open(&path);
    let read = log.read_stream(&stream("task/t1"), 1, 10).unwrap();
    assert_eq!(
        read.iter().map(|s| s.event.clone()).collect::<Vec<_>>(),
        events
    );
    assert_no_sentinel(&path);
    let diagnostic = format!("{read:?} {log:?}");
    assert!(!diagnostic.contains(SENTINEL));
    drop(log);
    assert_eq!(
        EventLog::open_unanchored(&path, &StorageConfig::defaults(), keys("key-a", 2)).unwrap_err(),
        StorageError::WrongKey
    );
    // A new current key cannot read rows written under a different key-a.
    let rotated = Box::new(Keys {
        current: ("key-b", 3),
        older: vec![("key-a", 2)],
    });
    let log = EventLog::open_unanchored(&path, &StorageConfig::defaults(), rotated).unwrap();
    assert_eq!(
        log.read_stream(&stream("task/t1"), 1, 10).unwrap_err(),
        StorageError::WrongKey
    );
}

#[test]
fn rotation_reads_old_rows_with_older_key() {
    let path = fixture();
    let mut log = open(&path);
    let first = three(&mut log);
    drop(log);
    let rotated = Box::new(Keys {
        current: ("key-b", 3),
        older: vec![("key-a", 1)],
    });
    let mut log = EventLog::open_unanchored(&path, &StorageConfig::defaults(), rotated).unwrap();
    let fourth = event("task/t1", 4, 4, serde_json::json!({ "text": "after" }));
    log.append(&fourth).unwrap();
    let read: Vec<_> = log
        .read_stream(&stream("task/t1"), 1, 10)
        .unwrap()
        .into_iter()
        .map(|s| s.event)
        .collect();
    assert_eq!(read[..3], first[..]);
    assert_eq!(read[3], fourth);
    assert_eq!(log.verify_chain(), Ok(4));
}

#[test]
fn altered_clear_column_or_ciphertext_is_refused_on_read() {
    let cases: &[(&str, &str)] = &[
        (
            "id",
            "UPDATE event SET id = '01J99999999999999999999999' WHERE position = 2",
        ),
        (
            "type",
            "UPDATE event SET type = 'urn:ads:event:task.other:1' WHERE position = 2",
        ),
        (
            "ts",
            "UPDATE event SET ts = '2026-11-19T12:00:01Z' WHERE position = 2",
        ),
        (
            "stream",
            "UPDATE event SET stream = 'task/moved' WHERE position = 2",
        ),
        ("seq", "UPDATE event SET seq = 4 WHERE position = 3"),
        (
            "position",
            "UPDATE event SET position = 9 WHERE position = 3",
        ),
        (
            "actor_kind",
            "UPDATE event SET actor_kind = 'agent' WHERE position = 2",
        ),
        (
            "actor_id",
            "UPDATE event SET actor_id = 'someone-else' WHERE position = 2",
        ),
        (
            "cause set",
            "UPDATE event SET cause = '01J00000000000000000000009' WHERE position = 1",
        ),
        (
            "cause cleared",
            "UPDATE event SET cause = NULL WHERE position = 2",
        ),
        (
            "data_class",
            "UPDATE event SET data_class = 'public' WHERE position = 2",
        ),
        (
            "prev_chain",
            "UPDATE event SET prev_chain = zeroblob(32) WHERE position = 2",
        ),
        (
            "key_id",
            "UPDATE event SET key_id = 'key-b' WHERE position = 2",
        ),
        (
            "nonce",
            "UPDATE event SET nonce = zeroblob(24) WHERE position = 2",
        ),
    ];
    for (column, sql) in cases {
        let path = fixture();
        let mut log = open(&path);
        three(&mut log);
        // A row of another stream, and a second registered key, for the swaps.
        log.append(&event("task/t2", 1, 4, serde_json::json!({ "x": 1 })))
            .unwrap();
        drop(log);
        let rotated = Box::new(Keys {
            current: ("key-b", 5),
            older: vec![("key-a", 1)],
        });
        let mut log =
            EventLog::open_unanchored(&path, &StorageConfig::defaults(), rotated).unwrap();
        log.append(&event("task/t3", 1, 5, serde_json::json!({ "x": 2 })))
            .unwrap();
        drop(log);
        tamper(&path, sql, None);
        let read = if *column == "stream" {
            "task/moved"
        } else {
            "task/t1"
        };
        let rotated = Box::new(Keys {
            current: ("key-b", 5),
            older: vec![("key-a", 1)],
        });
        let log = EventLog::open_unanchored(&path, &StorageConfig::defaults(), rotated).unwrap();
        assert_eq!(
            log.read_stream(&stream(read), 1, 10).unwrap_err(),
            if *column == "key_id" {
                StorageError::ChainBroken { position: 2 }
            } else {
                StorageError::Tampered
            },
            "{column}"
        );
        assert!(
            matches!(log.verify_chain(), Err(StorageError::ChainBroken { .. })),
            "{column}"
        );
    }
    for flip in [0usize, 20] {
        let path = fixture();
        let mut log = open(&path);
        three(&mut log);
        drop(log);
        let mut bytes = data_ct(&path, 2);
        let at = flip.min(bytes.len() - 1);
        bytes[at] ^= 1;
        tamper(
            &path,
            "UPDATE event SET data_ct = ?1 WHERE position = 2",
            Some(bytes),
        );
        let log = open(&path);
        assert_eq!(
            log.read_stream(&stream("task/t1"), 1, 10).unwrap_err(),
            StorageError::Tampered
        );
        assert_eq!(log.read_stream(&stream("task/t1"), 3, 10).unwrap().len(), 1);
    }
}

#[test]
fn ciphertext_swapped_between_rows_is_refused() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    tamper(
        &path,
        "UPDATE event SET (nonce, data_ct) = \
         (SELECT nonce, data_ct FROM event WHERE position = 3) WHERE position = 2",
        None,
    );
    let log = open(&path);
    assert_eq!(
        log.read_stream(&stream("task/t1"), 2, 1).unwrap_err(),
        StorageError::Tampered
    );
    assert_eq!(
        log.verify_chain(),
        Err(StorageError::ChainBroken { position: 2 })
    );
}

#[test]
fn tampered_key_check_is_wrong_key() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    tamper(
        &path,
        "UPDATE cipher_key SET key_check = ?1 WHERE key_id = 'key-a'",
        Some(vec![7; 16]),
    );
    assert_eq!(
        EventLog::open_unanchored(&path, &StorageConfig::defaults(), keys("key-a", 1)).unwrap_err(),
        StorageError::WrongKey
    );
}

/// Provider whose `current()` can be made to disagree with its own `by_id`.
pub(super) struct Flaky(pub(super) std::sync::Arc<std::sync::atomic::AtomicBool>);

impl KeyProvider for Flaky {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let byte = if self.0.load(Ordering::SeqCst) { 9 } else { 1 };
        Ok((KeyId::new("key-a")?, SecretKey::new(&[byte; 32])))
    }
    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        match id.as_str() {
            "key-a" => Ok(SecretKey::new(&[1; 32])),
            _ => Err(CipherError::KeyUnavailable),
        }
    }
}

#[test]
fn provider_whose_current_and_by_id_disagree_is_refused_before_writing() {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let path = fixture();
    assert_eq!(
        EventLog::open_unanchored(
            &path,
            &StorageConfig::defaults(),
            Box::new(Flaky(flag.clone()))
        )
        .unwrap_err(),
        StorageError::WrongKey
    );
    flag.store(false, Ordering::SeqCst);
    let mut log = EventLog::open_unanchored(
        &path,
        &StorageConfig::defaults(),
        Box::new(Flaky(flag.clone())),
    )
    .unwrap();
    flag.store(true, Ordering::SeqCst);
    let e = event("task/t1", 1, 1, serde_json::json!({}));
    assert_eq!(log.append(&e).unwrap_err(), StorageError::WrongKey);
    assert_eq!(count(&path), 0);
    flag.store(false, Ordering::SeqCst);
    log.append(&e).unwrap();
    assert_eq!(log.read_stream(&stream("task/t1"), 1, 1).unwrap().len(), 1);
}

#[test]
fn an_authenticated_chain_cannot_return_to_an_older_key() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let config = StorageConfig::defaults();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-b", 2)).unwrap();
    log.append(&event("task/t1", 4, 4, serde_json::json!({})))
        .unwrap();
    drop(log);
    let mut log = open(&path);
    let before = files(&path);
    assert_eq!(
        log.append(&event("task/t1", 5, 5, serde_json::json!({}))),
        Err(StorageError::WrongKey)
    );
    assert_eq!(files(&path), before);
    let log = EventLog::open_unanchored(
        &path,
        &config,
        Box::new(Keys {
            current: ("key-b", 2),
            older: vec![("key-a", 1)],
        }),
    )
    .unwrap();
    assert_eq!(log.verify_chain(), Ok(4));
}

#[test]
fn read_stream_checks_alternative_registrations_within_budget() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let cipher = "xchacha20poly1305";
    tamper_with(&path, |c| {
        c.execute_batch(&format!(
            "INSERT INTO cipher_key VALUES ('key-b', '{cipher}', zeroblob(24), zeroblob(16));
             UPDATE event SET key_id = 'key-b' WHERE position = 2;
             UPDATE cipher_key SET key_check = zeroblob(16) WHERE key_id = 'key-a';",
        ))
        .unwrap();
    });
    for n in 0..12 {
        Connection::open(&path).unwrap().execute(
            "INSERT INTO cipher_key VALUES (?1, 'xchacha20poly1305', zeroblob(24), zeroblob(16))",
            [format!("other-{n:02}")],
        ).unwrap();
    }
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let config = StorageConfig::from_toml_str("read_key_candidates = 2").unwrap();
    // Open under a fresh id so the read, rather than open, checks both registrations.
    struct ReaderKeys(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl KeyProvider for ReaderKeys {
        fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
            Ok((KeyId::new("reader")?, SecretKey::new(&[3; 32])))
        }

        fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
            if id.as_str() != "reader" {
                self.0.lock().unwrap().push(id.as_str().to_owned());
            }
            let byte = match id.as_str() {
                "key-a" => 1,
                "key-b" => 2,
                "reader" => 3,
                _ => return Err(CipherError::KeyUnavailable),
            };
            Ok(SecretKey::new(&[byte; 32]))
        }
    }
    let log =
        EventLog::open_unanchored(&path, &config, Box::new(ReaderKeys(calls.clone()))).unwrap();
    assert_eq!(
        log.read_stream(&stream("task/t1"), 2, 1).unwrap_err(),
        StorageError::WrongKey
    );
    assert_eq!(*calls.lock().unwrap(), ["key-b", "key-a", "other-00"]);
}

#[test]
fn read_stream_reports_the_position_of_a_forged_key_id() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    tamper_with(&path, |c| {
        c.pragma_update(None, "foreign_keys", 0).unwrap();
        c.execute("UPDATE event SET key_id = 'forged' WHERE position = 2", [])
            .unwrap();
    });
    assert_eq!(
        open(&path)
            .read_stream(&stream("task/t1"), 1, 10)
            .unwrap_err(),
        StorageError::ChainBroken { position: 2 }
    );
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO cipher_key VALUES ('forged', 'xchacha20poly1305', zeroblob(24), zeroblob(16))",
            [],
        )
        .unwrap();
    let config = StorageConfig::from_toml_str("read_key_candidates = 0").unwrap();
    let log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    assert_eq!(
        log.read_stream(&stream("task/t1"), 1, 10).unwrap_err(),
        StorageError::ChainBroken { position: 2 }
    );
    assert_eq!(
        log.verify_chain(),
        Err(StorageError::ChainBroken { position: 2 })
    );
}

#[test]
fn altered_format_and_lost_old_key() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let copy = fixture();
    std::fs::copy(&path, &copy).unwrap();
    tamper(
        &copy,
        "UPDATE event SET format = 2 WHERE position = 2",
        None,
    );
    let log = open(&copy);
    assert_eq!(
        log.read_stream(&stream("task/t1"), 2, 1).unwrap_err(),
        StorageError::UnsupportedSchema
    );
    assert_eq!(
        log.verify_chain(),
        Err(StorageError::ChainBroken { position: 2 })
    );
    // A missing historical key makes row 1 unverifiable from both entry points.
    let lost =
        EventLog::open_unanchored(&path, &StorageConfig::defaults(), keys("key-b", 3)).unwrap();
    assert_eq!(
        lost.read_stream(&stream("task/t1"), 1, 1).unwrap_err(),
        StorageError::ChainBroken { position: 1 }
    );
    assert_eq!(
        lost.verify_chain(),
        Err(StorageError::ChainBroken { position: 1 })
    );
}

/// Provider whose `current()` hands out other key material from call `flip` on,
/// while `by_id` stays the same: the material changes in the middle of a call.
struct Drifting {
    calls: std::sync::Arc<AtomicU64>,
    flip: u64,
}

impl KeyProvider for Drifting {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let byte = if call >= self.flip { 9 } else { 1 };
        Ok((KeyId::new("key-a")?, SecretKey::new(&[byte; 32])))
    }
    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        match id.as_str() {
            "key-a" => Ok(SecretKey::new(&[1; 32])),
            _ => Err(CipherError::KeyUnavailable),
        }
    }
}

#[test]
fn provider_changing_during_append_never_leaves_an_unreadable_row() {
    for flip in 0..8 {
        let path = fixture();
        let calls = std::sync::Arc::new(AtomicU64::new(0));
        let provider = Box::new(Drifting {
            calls: calls.clone(),
            flip,
        });
        let Ok(mut log) = EventLog::open_unanchored(&path, &StorageConfig::defaults(), provider)
        else {
            continue;
        };
        let opened = calls.load(Ordering::SeqCst);
        for n in 1..=3 {
            let e = event("task/t1", n, n, serde_json::json!({ "n": n }));
            match log.append(&e) {
                Ok(_) => {}
                Err(error) => {
                    assert_eq!(error, StorageError::WrongKey, "flip {flip}");
                    break;
                }
            }
        }
        // Whatever was written reads back and links, wherever the flip landed.
        let head = log.head(&stream("task/t1")).unwrap();
        assert_eq!(
            log.read_stream(&stream("task/t1"), 1, 10).unwrap().len() as u64,
            head,
            "flip {flip} after {opened}"
        );
        assert_eq!(log.verify_chain(), Ok(head), "flip {flip}");
    }
}
