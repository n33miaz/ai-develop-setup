use super::*;

#[test]
fn version_one_database_with_data_migrates_keeping_meta() {
    let path = fixture();
    let c = Connection::open(&path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT, WITHOUT ROWID;
         INSERT INTO meta VALUES ('kept', x'0a0b');",
    )
    .unwrap();
    c.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    c.pragma_update(None, "user_version", 1).unwrap();
    drop(c);
    let mut log = open(&path);
    three(&mut log);
    drop(log);
    let c = Connection::open(&path).unwrap();
    let kept: Vec<u8> = c
        .query_row("SELECT value FROM meta WHERE key = 'kept'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(kept, [10, 11]);
    let version: i64 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    drop(c);
    // A version 1 file with an object version 1 never had is not migrated.
    let path = fixture();
    let c = Connection::open(&path).unwrap();
    c.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT, WITHOUT ROWID;
         CREATE TABLE event (x);",
    )
    .unwrap();
    c.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    c.pragma_update(None, "user_version", 1).unwrap();
    drop(c);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        AuditStore::open(&path, &StorageConfig::defaults()).unwrap_err(),
        StorageError::UnsupportedSchema
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn reopen_preserves_events_head_and_chain() {
    let path = fixture();
    let mut log = open(&path);
    let events = three(&mut log);
    drop(log);
    let mut log = open(&path);
    assert_eq!(log.head(&stream("task/t1")), Ok(3));
    let fourth = event("task/t1", 4, 4, serde_json::json!({}));
    assert_eq!(log.append(&fourth).unwrap().get(), 4);
    drop(log);
    let log = open(&path);
    let read: Vec<_> = log
        .read_stream(&stream("task/t1"), 2, 10)
        .unwrap()
        .into_iter()
        .map(|s| (s.position.get(), s.event))
        .collect();
    assert_eq!(
        read,
        [(2, events[1].clone()), (3, events[2].clone()), (4, fourth)]
    );
    assert_eq!(log.verify_chain(), Ok(4));
}

#[test]
fn schema_with_removed_or_changed_trigger_is_refused_on_open() {
    for sql in [
        "DROP TRIGGER event_no_update",
        "DROP TRIGGER event_append_order",
        "DROP TRIGGER cipher_key_no_delete",
        "DROP TRIGGER event_no_delete; \
         CREATE TRIGGER event_no_delete BEFORE DELETE ON event BEGIN SELECT 1; END",
        "CREATE INDEX extra ON event(stream)",
    ] {
        let path = fixture();
        let mut log = open(&path);
        three(&mut log);
        drop(log);
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        assert_eq!(
            EventLog::open_unanchored(&path, &StorageConfig::defaults(), keys("key-a", 1))
                .unwrap_err(),
            StorageError::UnsupportedSchema,
            "{sql}"
        );
    }
}

/// Version 1 file: `meta` only, marked by the product.
fn version_one(path: &Path) {
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT, WITHOUT ROWID",
    )
    .unwrap();
    c.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    c.pragma_update(None, "user_version", 1).unwrap();
}

#[test]
fn concurrent_openers_of_a_version_one_file_both_succeed() {
    for _ in 0..5 {
        let path = fixture();
        version_one(&path);
        let barrier = std::sync::Barrier::new(2);
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (barrier, path) = (&barrier, &path);
                    scope.spawn(move || {
                        barrier.wait();
                        AuditStore::open(path, &StorageConfig::defaults()).map(drop)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results, [Ok(()), Ok(())]);
        let mut log = open(&path);
        three(&mut log);
        assert_eq!(log.verify_chain(), Ok(3));
    }
}

/// The pre-release version 2 event table, kept only to prove such files are refused.
const RETIRED_EVENT_TABLE: &str = "CREATE TABLE event (
  position INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, type TEXT NOT NULL,
  ts TEXT NOT NULL, stream TEXT NOT NULL, seq INTEGER NOT NULL, actor_kind TEXT NOT NULL,
  actor_id TEXT NOT NULL, cause TEXT, data_class TEXT NOT NULL, key_id TEXT NOT NULL,
  nonce BLOB NOT NULL, data_ct BLOB NOT NULL, prev_chain BLOB NOT NULL, chain BLOB NOT NULL,
  UNIQUE (stream, seq)) STRICT";

#[test]
fn retired_version_two_and_meta_only_current_files_are_refused_unchanged() {
    for (extra, version, expected) in [
        (RETIRED_EVENT_TABLE, 2, StorageError::RetiredSchema),
        ("", 2, StorageError::RetiredSchema),
        ("", SCHEMA_VERSION, StorageError::UnsupportedSchema),
    ] {
        let path = fixture();
        version_one(&path);
        let c = Connection::open(&path).unwrap();
        if !extra.is_empty() {
            c.execute_batch(extra).unwrap();
        }
        c.pragma_update(None, "user_version", version).unwrap();
        c.pragma_update(None, "wal_checkpoint", "TRUNCATE").unwrap();
        drop(c);
        let before = std::fs::read(&path).unwrap();
        assert_eq!(
            EventLog::open_unanchored(&path, &StorageConfig::defaults(), keys("key-a", 1))
                .unwrap_err(),
            expected,
            "{version} {}",
            extra.len()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        if version == 2 {
            assert_eq!(
                std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
                1
            );
        }
    }
}

#[test]
fn refused_identity_in_pending_wal_never_reaches_main_file() {
    for (pragma, value, error) in [
        ("user_version", 2, StorageError::RetiredSchema),
        (
            "user_version",
            SCHEMA_VERSION + 1,
            StorageError::SchemaTooNew,
        ),
        (
            "application_id",
            APPLICATION_ID + 1,
            StorageError::ForeignApplication,
        ),
    ] {
        assert_pending_wal_refusal(&[(pragma, value)], error);
    }
}

#[test]
fn product_wal_cannot_clear_the_database_identity() {
    assert_pending_wal_refusal(
        &[("application_id", 0), ("user_version", 0)],
        StorageError::ForeignApplication,
    );
}

fn assert_pending_wal_refusal(pragmas: &[(&str, i64)], error: StorageError) {
    let source = fixture();
    version_one(&source);
    let mut writer = Connection::open(&source).unwrap();
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    let tx = writer.transaction().unwrap();
    for &(pragma, value) in pragmas {
        tx.pragma_update(None, pragma, value).unwrap();
    }
    tx.commit().unwrap();
    let path = fixture();
    let wal_path = path.with_file_name("audit.db-wal");
    let main = std::fs::read(&source).unwrap();
    let wal = std::fs::read(source.with_file_name("audit.db-wal")).unwrap();
    assert_eq!(i32::from_be_bytes(main[60..64].try_into().unwrap()), 1);
    std::fs::write(&path, &main).unwrap();
    std::fs::write(&wal_path, &wal).unwrap();
    assert_eq!(
        AuditStore::open(&path, &StorageConfig::defaults()).unwrap_err(),
        error
    );
    assert_eq!(std::fs::read(&path).unwrap(), main);
    assert_eq!(std::fs::read(&wal_path).unwrap(), wal);
    assert!(!path.with_file_name("audit.db-shm").exists());
}
