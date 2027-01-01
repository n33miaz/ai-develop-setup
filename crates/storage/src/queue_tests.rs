use crate::{
    EventLog, StorageConfig, StorageError,
    event_log_tests::{MemoryAnchor, data_ct, flip_in_file, keys, tamper},
    log::{MAX_REMEMBERED_STREAMS, ROWS_READ},
    queue::queue_stream,
};
use ads_contracts::{CommonIdV1, EventEnvelopeV1};
use ads_core::gate::{GateJournal, Id, JournalError};
use rusqlite::{Connection, config::DbConfig};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// A database folder inside the repository's `.test-tmp`, removed file by file on drop.
pub(crate) struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.test-tmp");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        assert!(root.ends_with(".test-tmp"));
        loop {
            let dir = root.join(format!(
                "queue-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Self { dir },
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture directory: {error}"),
            }
        }
    }

    pub(crate) fn db(&self) -> PathBuf {
        self.dir.join("audit.db")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in [
            "audit.db",
            "audit.db-wal",
            "audit.db-shm",
            "audit.db-journal",
        ] {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}

pub(crate) fn open(
    path: &Path,
    anchor: &MemoryAnchor,
    config: &str,
) -> Result<EventLog, StorageError> {
    EventLog::open(
        path,
        &StorageConfig::from_toml_str(config).unwrap(),
        keys("key-a", 1),
        Box::new(anchor.clone()),
    )
}

fn queue_id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

fn envelope(seq: u64, kind: &str, actor: (&str, &str), data: serde_json::Value) -> EventEnvelopeV1 {
    serde_json::from_value(serde_json::json!({
        "id": format!("01ARZ3NDEKTSV4RR{seq:010}"),
        "type": format!("urn:ads:event:queue.{kind}"),
        "ts": format!("2030-01-02T03:04:{seq:02}Z"),
        "stream": "queue/queue-01",
        "seq": seq,
        "actor": { "kind": actor.0, "id": actor.1 },
        "cause": null,
        "data_class": "internal",
        "data": data,
    }))
    .unwrap()
}

fn policy(admission_limit: u64) -> serde_json::Value {
    serde_json::json!({
        "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui",
        "policy": {
            "attempt_limit": 2, "admission_limit": admission_limit, "window_seconds": 3600,
            "window_admissions": 10, "manual_window_admissions": 10,
            "bug_rule_window_admissions": 3, "clock_skew_seconds": 5,
            "clock_rewind_seconds": 300, "host_confirm_seconds": 60
        }
    })
}

const DEVICE: (&str, &str) = ("device", "device-01");

/// Queue created, policy, enabled, one manual task started, then the owner lowers the policy.
fn queue_events() -> Vec<EventEnvelopeV1> {
    vec![
        envelope(
            1,
            "created:1",
            DEVICE,
            serde_json::json!({
                "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui",
                "state": "stopped"
            }),
        ),
        envelope(2, "policy_changed:1", DEVICE, policy(1000)),
        envelope(
            3,
            "enabled:1",
            DEVICE,
            serde_json::json!({ "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui" }),
        ),
        envelope(
            4,
            "task_created:3",
            DEVICE,
            serde_json::json!({
                "queue_id": "queue-01", "task_id": "task-01", "attempt_limit": 2,
                "origin": { "kind": "manual", "request_id": "request-01" },
                "workspace_alias": "docs", "state": "queued", "attempts": 0
            }),
        ),
        envelope(
            5,
            "task_state_changed:2",
            ("daemon", "core-01"),
            serde_json::json!({
                "queue_id": "queue-01", "task_id": "task-01", "from": "queued",
                "to": "running", "attempts": 1
            }),
        ),
        envelope(6, "policy_changed:1", DEVICE, policy(1)),
    ]
}

fn read_back(log: &EventLog) -> Result<Vec<EventEnvelopeV1>, StorageError> {
    Ok(log
        .read_queue(&queue_id("queue-01"))?
        .into_iter()
        .map(|stored| stored.event)
        .collect())
}

#[test]
fn a_queue_is_written_and_read_back_after_reopening() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let events = queue_events();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    // Another queue interleaved, so the read follows the stream's own `seq`.
    for event in &events {
        let mut other = event.clone();
        other.id =
            ads_contracts::CommonUlidV1::new(format!("01ARZ3NDEKTSV4RS{:010}", event.seq)).unwrap();
        other.stream = queue_stream(&queue_id("queue-02"));
        other.data["queue_id"] = "queue-02".into();
        log.append(event).unwrap();
        log.append(&other).unwrap();
    }
    drop(log);

    // Pages of one event cross every page boundary of the stream.
    for config in ["", "read_page_limit = 1"] {
        let log = open(&fixture.db(), &anchor, config).unwrap();
        assert_eq!(read_back(&log).unwrap(), events, "{config}");
        assert_eq!(log.head(&queue_stream(&queue_id("queue-01"))), Ok(6));
        assert_eq!(log.read_queue(&queue_id("queue-02")).unwrap().len(), 6);
        assert!(log.read_queue(&queue_id("queue-03")).unwrap().is_empty());
    }
}

#[test]
fn queue_events_outside_their_queue_stream_are_refused() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    let created = queue_events().remove(0);

    let mut other_queue = created.clone();
    other_queue.data["queue_id"] = "queue-02".into();
    let mut no_queue = created.clone();
    no_queue.data.remove("queue_id");
    let mut other_family = created.clone();
    other_family.r#type =
        ads_contracts::EventEnvelopeV1Type::new("urn:ads:event:task.noted:1").unwrap();
    let mut other_stream = created.clone();
    other_stream.stream = ads_contracts::EventEnvelopeV1Stream::new("task/queue-01").unwrap();
    for event in [other_queue, no_queue, other_family, other_stream] {
        assert_eq!(log.append(&event), Err(StorageError::InvalidEvent));
    }
    assert_eq!(log.verify_chain(), Ok(0));
    log.append(&created).unwrap();
}

#[test]
fn a_tampered_queue_event_is_refused() {
    let events = queue_events();
    let cases: &[(&str, &str)] = &[
        (
            "ts",
            "UPDATE event SET ts = '2030-01-02T03:03:00Z' WHERE position = 4",
        ),
        (
            "actor",
            "UPDATE event SET actor_id = 'device-02' WHERE position = 4",
        ),
        ("data", ""),
        ("deleted", "DELETE FROM event WHERE position = 5"),
    ];
    for (what, sql) in cases {
        let fixture = Fixture::new();
        let anchor = MemoryAnchor::default();
        let mut log = open(&fixture.db(), &anchor, "").unwrap();
        for event in &events {
            log.append(event).unwrap();
        }
        drop(log);
        if *what == "data" {
            let mut bytes = data_ct(&fixture.db(), 4);
            bytes[0] ^= 1;
            tamper(
                &fixture.db(),
                "UPDATE event SET data_ct = ?1 WHERE position = 4",
                Some(bytes),
            );
        } else {
            tamper(&fixture.db(), sql, None);
        }
        let expected = if *what == "deleted" {
            StorageError::ChainBroken { position: 6 }
        } else {
            StorageError::ChainBroken { position: 4 }
        };
        assert_eq!(
            open(&fixture.db(), &anchor, "").unwrap_err(),
            expected,
            "{what}"
        );
        let unanchored =
            EventLog::open_unanchored(&fixture.db(), &StorageConfig::defaults(), keys("key-a", 1))
                .unwrap();
        // Without the anchor the queue read refuses; each row is still authenticated.
        assert_eq!(read_back(&unanchored), Err(StorageError::AnchorUnavailable));
        let read = unanchored
            .read_stream(&queue_stream(&queue_id("queue-01")), 1, u32::MAX)
            .unwrap_err();
        if *what == "deleted" {
            assert_eq!(read, StorageError::ChainBroken { position: 6 }, "{what}");
        } else {
            assert_eq!(read, StorageError::Tampered, "{what}");
        }
    }
}

#[test]
fn a_lowered_cap_keeps_the_queue_history_readable() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let events = queue_events();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    for event in &events {
        log.append(event).unwrap();
    }
    drop(log);

    let mut log = open(&fixture.db(), &anchor, "queue_max_events = 3").unwrap();
    assert_eq!(read_back(&log).unwrap(), events);
    let next = envelope(
        7,
        "stopped:1",
        ("daemon", "core-01"),
        serde_json::json!({ "queue_id": "queue-01", "reason": "restart" }),
    );
    let enabled = envelope(
        7,
        "enabled:1",
        DEVICE,
        serde_json::json!({ "queue_id": "queue-01", "owner_id": "owner-01", "via": "local_ui" }),
    );
    assert_eq!(log.append(&enabled), Err(StorageError::QueueFull));
    assert_eq!(log.verify_chain(), Ok(6));
    // A full queue can still be stopped, and nothing else enters after the stop.
    log.append(&next).unwrap();
    let mut after = enabled.clone();
    after.id = ads_contracts::CommonUlidV1::new("01ARZ3NDEKTSV4RR0000000008").unwrap();
    after.seq = std::num::NonZeroU64::new(8).unwrap();
    assert_eq!(log.append(&after), Err(StorageError::QueueFull));
    drop(log);

    let mut log = open(&fixture.db(), &anchor, "queue_max_events = 8").unwrap();
    log.append(&after).unwrap();
    let mut grown = events;
    grown.extend([next, after]);
    assert_eq!(read_back(&log).unwrap(), grown);
}

#[test]
fn over_the_cap_only_one_replayable_stop_enters() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let events = queue_events();
    let mut log = open(&fixture.db(), &anchor, "queue_max_events = 6").unwrap();
    for event in &events {
        log.append(event).unwrap();
    }
    let stop = |seq: u64, kind: &str| {
        let mut event = envelope(
            seq,
            kind,
            ("daemon", "core-01"),
            serde_json::json!({ "queue_id": "queue-01", "reason": "restart" }),
        );
        event.id = ads_contracts::CommonUlidV1::new(format!("01ARZ3NDEKTSV4RT{seq:010}")).unwrap();
        event
    };
    // A version the replay would refuse stays behind the cap.
    assert_eq!(
        log.append(&stop(7, "stopped:2")),
        Err(StorageError::QueueFull)
    );
    // A `seq` past the head is a conflict before the cap is looked at.
    assert_eq!(
        log.append(&stop(8, "stopped:1")),
        Err(StorageError::Conflict)
    );
    log.append(&stop(7, "stopped:1")).unwrap();
    // A second stop over the cap is refused: the storage bounds them, not the producer.
    assert_eq!(
        log.append(&stop(8, "stopped:1")),
        Err(StorageError::QueueFull)
    );
    assert_eq!(log.verify_chain(), Ok(7));
    assert_eq!(log.head(&queue_stream(&queue_id("queue-01"))), Ok(7));
}

/// Takes a current file back to `version` (5, before the database bound queue events, or 4,
/// also before the gate journal).
fn back_to_version(path: &Path, version: i64) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(crate::migrate::DROP_HANDOFF_ARTIFACTS_SQL)
        .unwrap();
    c.execute_batch(crate::migrate::DROP_QUEUE_BINDING_SQL)
        .unwrap();
    if version == 4 {
        c.execute_batch(crate::migrate::DROP_GATE_JOURNAL_SQL)
            .unwrap();
    }
    c.pragma_update(None, "user_version", version).unwrap();
    assert_eq!(
        crate::migrate::schema(&c).unwrap(),
        crate::migrate::expected_schema(version).unwrap()
    );
}

/// Copies the last row as the next one, in `stream` with `kind`; only the database checks it.
fn raw_append(path: &Path, kind: &str, stream: &str, seq: i64) -> Result<usize, String> {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "INSERT INTO event (position, format, id, type, ts, stream, seq, actor_kind, actor_id,
                cause, data_class, action_id, approval_id, key_id, nonce, data_ct, prev_chain, chain)
             SELECT position + 1, format, '01ARZ3NDEKTSV4RT' || printf('%010d', position + 1),
                ?1, ts, ?2, ?3, actor_kind, actor_id, cause, data_class, NULL, NULL, key_id,
                nonce, data_ct, chain, chain
             FROM event ORDER BY position DESC LIMIT 1",
            rusqlite::params![kind, stream, seq],
        )
        .map_err(|error| error.to_string())
}

fn user_version(path: &Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn older_queue_rows_migrate_and_the_database_binds_new_ones() {
    for version in [4, 5] {
        older_queue_rows_migrate_from(version);
    }
}

fn older_queue_rows_migrate_from(version: i64) {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let events = queue_events();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    for event in &events[..3] {
        log.append(event).unwrap();
    }
    drop(log);
    back_to_version(&fixture.db(), version);

    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    assert_eq!(user_version(&fixture.db()), crate::open::SCHEMA_VERSION);
    assert_eq!(log.verify_chain(), Ok(3));
    assert_eq!(read_back(&log).unwrap(), events[..3]);
    for event in &events[3..] {
        log.append(event).unwrap();
    }
    assert_eq!(read_back(&log).unwrap(), events);
    drop(log);

    let queue_type = "urn:ads:event:queue.enabled:1";
    // Each row is otherwise valid for the chain trigger, so only the binding refuses it.
    for (kind, stream, seq) in [
        (queue_type, "task/t1", 1),
        ("urn:ads:event:task.noted:1", "queue/queue-01", 7),
        (queue_type, "queue/", 1),
        // A NUL ends a text for `length()`; the binding measures the bytes and refuses it.
        (queue_type, "queue/q\0x", 1),
        (queue_type, &format!("queue/{}\0x", "q".repeat(61)), 1),
    ] {
        let error = raw_append(&fixture.db(), kind, stream, seq).unwrap_err();
        assert!(error.contains("queue"), "{kind} {stream}: {error}");
    }
    // The binding refuses only the family mismatch: the row below passes it (and the chain
    // trigger), and only the authenticated read would refuse its copied ciphertext.
    assert_eq!(
        raw_append(&fixture.db(), queue_type, "queue/queue-01", 7),
        Ok(1)
    );
}

#[test]
fn an_older_file_with_an_unbound_queue_row_is_left_as_it_was() {
    for version in [4, 5] {
        for stream in ["task/t1", "queue/q\0x"] {
            an_unbound_queue_row_is_left_from(version, stream);
        }
    }
}

fn an_unbound_queue_row_is_left_from(version: i64, stream: &str) {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    log.append(&queue_events()[0]).unwrap();
    drop(log);
    back_to_version(&fixture.db(), version);
    assert_eq!(
        raw_append(&fixture.db(), "urn:ads:event:queue.enabled:1", stream, 1),
        Ok(1)
    );

    let before = {
        let c = rusqlite::Connection::open(fixture.db()).unwrap();
        crate::migrate::schema(&c).unwrap()
    };
    assert!(matches!(
        open(&fixture.db(), &anchor, ""),
        Err(StorageError::UnsupportedSchema)
    ));
    assert_eq!(user_version(&fixture.db()), version);
    let c = rusqlite::Connection::open(fixture.db()).unwrap();
    assert_eq!(crate::migrate::schema(&c).unwrap(), before);
    assert_eq!(
        c.query_row("SELECT count(*) FROM log_genesis", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

/// The queue events, then a stop: the decisive state sits on the last row of the whole log.
fn stopped_queue(log: &mut EventLog) -> Vec<EventEnvelopeV1> {
    let mut events = queue_events();
    events.push(envelope(
        7,
        "stopped:1",
        ("daemon", "core-01"),
        serde_json::json!({ "queue_id": "queue-01", "reason": "restart" }),
    ));
    for event in &events {
        log.append(event).unwrap();
    }
    events
}

#[test]
fn reading_a_queue_refuses_a_cut_tail_on_an_open_log() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let log = &mut open(&fixture.db(), &anchor, "").unwrap();
    let events = stopped_queue(log);
    assert_eq!(read_back(log).unwrap(), events);

    // Without the stop the replay would see the queue still enabled.
    tamper(&fixture.db(), "DELETE FROM event WHERE position = 7", None);
    assert_eq!(read_back(log), Err(StorageError::AnchorMismatch));
}

#[test]
fn reading_a_queue_refuses_a_broken_chain_on_an_open_log() {
    // Rows of another queue, so the stream read alone would not see them.
    for (what, sql) in [
        ("deleted", "DELETE FROM event WHERE position = 4"),
        ("data", "UPDATE event SET data_ct = ?1 WHERE position = 4"),
    ] {
        let fixture = Fixture::new();
        let anchor = MemoryAnchor::default();
        let log = &mut open(&fixture.db(), &anchor, "").unwrap();
        for event in queue_events() {
            let mut other = event.clone();
            other.id =
                ads_contracts::CommonUlidV1::new(format!("01ARZ3NDEKTSV4RS{:010}", event.seq))
                    .unwrap();
            other.stream = queue_stream(&queue_id("queue-02"));
            other.data["queue_id"] = "queue-02".into();
            log.append(&event).unwrap();
            log.append(&other).unwrap();
        }
        let blob = (what == "data").then(|| {
            let mut bytes = data_ct(&fixture.db(), 4);
            bytes[0] ^= 1;
            bytes
        });
        tamper(&fixture.db(), sql, blob);
        let position = if what == "deleted" { 5 } else { 4 };
        assert_eq!(
            read_back(log),
            Err(StorageError::ChainBroken { position }),
            "{what}"
        );
    }
}

#[test]
fn reading_a_queue_requires_the_anchor() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    stopped_queue(&mut open(&fixture.db(), &anchor, "").unwrap());
    let unanchored =
        EventLog::open_unanchored(&fixture.db(), &StorageConfig::defaults(), keys("key-a", 1))
            .unwrap();
    assert_eq!(read_back(&unanchored), Err(StorageError::AnchorUnavailable));
}

/// An event of another stream, large enough to fill a page of its own.
fn other_event(seq: u64) -> EventEnvelopeV1 {
    serde_json::from_value(serde_json::json!({
        "id": format!("01ARZ3NDEKTSV4RV{seq:010}"),
        "type": "urn:ads:event:task.noted:1",
        "ts": "2030-01-02T03:04:05Z",
        "stream": "task/t1",
        "seq": seq,
        "actor": { "kind": "daemon", "id": "core-01" },
        "cause": null,
        "data_class": "internal",
        "data": { "f": "x".repeat(3000) },
    }))
    .unwrap()
}

/// The queue events in positions 1 to 6, then `others` events of another stream, reopened so
/// that every row is in the main file.
fn queue_before_others(fixture: &Fixture, anchor: &MemoryAnchor, others: u64) -> EventLog {
    let mut log = open(&fixture.db(), anchor, "").unwrap();
    for event in &queue_events() {
        log.append(event).unwrap();
    }
    for seq in 1..=others {
        log.append(&other_event(seq)).unwrap();
    }
    drop(log);
    open(&fixture.db(), anchor, "").unwrap()
}

fn rows_read<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = ROWS_READ.get();
    let value = run();
    (value, ROWS_READ.get() - before)
}

#[test]
fn a_queue_read_costs_the_rows_of_the_queue_and_not_of_the_log() {
    let mut costs = Vec::new();
    for others in [10, 200] {
        let fixture = Fixture::new();
        let anchor = MemoryAnchor::default();
        let mut log = queue_before_others(&fixture, &anchor, others);
        let events = queue_events();
        assert_eq!(read_back(&log).unwrap(), events);
        let (read, first) = rows_read(|| read_back(&log).unwrap());
        assert_eq!(read, events);
        // Events of this process, in the queue or not, keep the next read as short.
        log.append(&other_event(others + 1)).unwrap();
        let stop = envelope(
            7,
            "stopped:1",
            ("daemon", "core-01"),
            serde_json::json!({ "queue_id": "queue-01", "reason": "restart" }),
        );
        log.append(&stop).unwrap();
        let (read, second) = rows_read(|| read_back(&log).unwrap());
        assert_eq!(read.last(), Some(&stop));
        costs.push((first, second));
    }
    // Each row is read once to check its link and once to decrypt it.
    assert_eq!(costs, [(12, 14), (12, 14)]);
}

#[test]
fn a_commit_of_another_connection_makes_the_queue_read_check_the_whole_log() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let log = queue_before_others(&fixture, &anchor, 20);
    read_back(&log).unwrap();
    let mut other = open(&fixture.db(), &anchor, "").unwrap();
    let stop = envelope(
        7,
        "stopped:1",
        ("daemon", "core-01"),
        serde_json::json!({ "queue_id": "queue-01", "reason": "restart" }),
    );
    other.append(&stop).unwrap();
    let (read, rows) = rows_read(|| read_back(&log).unwrap());
    assert_eq!(read.last(), Some(&stop));
    assert_eq!(rows, 27 + 7);
    assert_eq!(rows_read(|| read_back(&log).unwrap()).1, 14);

    // A commit outside the queue counts too, and a damaged row there stops the read.
    other.append(&other_event(21)).unwrap();
    assert_eq!(rows_read(|| read_back(&log).unwrap()).1, 28 + 7);
    tamper(
        &fixture.db(),
        "UPDATE event SET ts = '2031-01-01T00:00:00Z' WHERE position = 10",
        None,
    );
    for _ in 0..2 {
        assert_eq!(
            read_back(&log),
            Err(StorageError::ChainBroken { position: 10 })
        );
    }
}

#[test]
fn verify_on_append_always_checks_the_whole_log_on_each_queue_read() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    drop(queue_before_others(&fixture, &anchor, 20));
    let blob = data_ct(&fixture.db(), 10);
    let log = open(&fixture.db(), &anchor, "verify_on_append = 'always'").unwrap();
    for _ in 0..2 {
        assert_eq!(rows_read(|| read_back(&log).unwrap()).1, 26 + 6);
    }
    flip_in_file(&fixture.db(), &blob);
    assert_eq!(
        read_back(&log),
        Err(StorageError::ChainBroken { position: 10 })
    );
}

#[test]
fn a_queue_row_damaged_in_the_file_stops_a_repeated_read() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    drop(queue_before_others(&fixture, &anchor, 20));
    let blob = data_ct(&fixture.db(), 4);
    let log = open(&fixture.db(), &anchor, "").unwrap();
    read_back(&log).unwrap();
    // Outside SQLite, so no commit announces it.
    flip_in_file(&fixture.db(), &blob);
    for _ in 0..2 {
        assert_eq!(
            read_back(&log),
            Err(StorageError::ChainBroken { position: 4 })
        );
    }
}

#[test]
fn a_missing_queue_row_stops_a_repeated_read() {
    // Position 6 is the last of the queue, so no later `seq` shows the gap.
    for position in [4, 6] {
        let fixture = Fixture::new();
        let anchor = MemoryAnchor::default();
        let log = queue_before_others(&fixture, &anchor, 20);
        read_back(&log).unwrap();
        tamper(
            &fixture.db(),
            &format!("DELETE FROM event WHERE position = {position}"),
            None,
        );
        for _ in 0..2 {
            assert_eq!(
                read_back(&log),
                Err(StorageError::ChainBroken {
                    position: position + 1
                })
            );
        }
    }
}

/// The bytes of the database after `change`, with the first page still counting the commits of
/// the original, so putting them in place announces nothing. The triggers are turned off, not
/// dropped: an open handle keeps the first page, so the schema pages must not move.
fn changed_copy(fixture: &Fixture, change: impl FnOnce(&Connection)) -> Vec<u8> {
    let copy = fixture.dir.join("copy.db");
    std::fs::copy(fixture.db(), &copy).unwrap();
    let c = Connection::open(&copy).unwrap();
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
        .unwrap();
    change(&c);
    c.close().unwrap();
    let mut bytes = std::fs::read(&copy).unwrap();
    std::fs::remove_file(&copy).unwrap();
    let whole = std::fs::read(fixture.db()).unwrap();
    bytes[..100].copy_from_slice(&whole[..100]);
    bytes
}

/// Overwrites the file outside SQLite.
fn write_in_place(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

#[test]
fn a_queue_tail_removed_in_the_file_stops_a_repeated_read() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    drop(queue_before_others(&fixture, &anchor, 20));
    let bytes = changed_copy(&fixture, |c| {
        let cut = c.execute("DELETE FROM event WHERE position = 6", []);
        assert_eq!(cut, Ok(1));
    });
    let log = open(&fixture.db(), &anchor, "").unwrap();
    read_back(&log).unwrap();
    write_in_place(&fixture.db(), &bytes);
    for _ in 0..2 {
        assert_eq!(
            read_back(&log),
            Err(StorageError::ChainBroken { position: 7 })
        );
    }
}

#[test]
fn a_failed_check_of_the_whole_log_stops_the_next_queue_read() {
    type Check = fn(&mut EventLog) -> Result<(), StorageError>;
    let checks: [(&str, Check); 2] = [
        ("verify_chain", |log| log.verify_chain().map(drop)),
        ("pending_approvals", |log| {
            log.pending_approvals(10, &mut |_| true).map(drop)
        }),
    ];
    for (what, check) in checks {
        let fixture = Fixture::new();
        let anchor = MemoryAnchor::default();
        drop(queue_before_others(&fixture, &anchor, 20));
        let blob = data_ct(&fixture.db(), 10);
        let mut log = open(&fixture.db(), &anchor, "").unwrap();
        read_back(&log).unwrap();
        // A row of another stream, outside SQLite: only a check of the whole log sees it.
        flip_in_file(&fixture.db(), &blob);
        // Drops the pages this connection still holds.
        read_back(&log).unwrap();
        let broken = StorageError::ChainBroken { position: 10 };
        assert_eq!(check(&mut log), Err(broken), "{what}");
        for _ in 0..2 {
            assert_eq!(read_back(&log), Err(broken), "{what}");
        }
    }
}

#[test]
fn a_queue_read_does_not_replace_the_check_of_the_next_append() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let mut log = queue_before_others(&fixture, &anchor, 20);
    let mut other = open(&fixture.db(), &anchor, "").unwrap();
    other.append(&other_event(21)).unwrap();
    read_back(&log).unwrap();
    let (appended, rows) = rows_read(|| log.append(&other_event(22)));
    appended.unwrap();
    assert_eq!(rows, 27);
    assert_eq!(rows_read(|| log.append(&other_event(23)).unwrap()).1, 0);
}

/// Changes one entry of an index straight in the file, the table untouched. `change` receives
/// the root page, a leaf here, and where the only copy of `key` starts in it.
fn change_index(path: &Path, index: &str, key: &[u8], change: impl FnOnce(&mut [u8], usize)) {
    let (root, size): (usize, usize) = {
        let c = rusqlite::Connection::open(path).unwrap();
        let root: i64 = c
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name = ?1",
                [index],
                |r| r.get(0),
            )
            .unwrap();
        let size: i64 = c
            .pragma_query_value(None, "page_size", |r| r.get(0))
            .unwrap();
        (root.try_into().unwrap(), size.try_into().unwrap())
    };
    let mut bytes = std::fs::read(path).unwrap();
    let page = &mut bytes[(root - 1) * size..root * size];
    assert_eq!(page[0], 0x0a, "a leaf index page");
    let found: Vec<usize> = (0..=size - key.len())
        .filter(|at| page[*at..].starts_with(key))
        .collect();
    assert_eq!(found.len(), 1);
    change(page, found[0]);
    write_in_place(path, &bytes);
}

/// The index entry of the last queue row, `(queue/queue-01, 6)`: under another stream, or
/// under `seq` 0 at the start of its stream.
fn change_last_queue_entry(path: &Path, renamed: bool) {
    let key = b"queue/queue-01\x06\x06";
    change_index(path, "sqlite_autoindex_event_2", key, |page, at| {
        if renamed {
            page[at + 13] = b'9';
            return;
        }
        page[at + 14] = 0;
        // Before the key: the payload size, then the record header of four bytes.
        let cell = u16::try_from(at - 5).unwrap().to_be_bytes();
        // The queue is the first stream of the index, so its entries lead the pointers.
        let pointers = &mut page[8..8 + 2 * 6];
        assert_eq!(pointers[10..], cell);
        pointers.rotate_right(2);
    });
}

#[test]
fn a_queue_read_refuses_an_index_that_disagrees_with_the_table() {
    for renamed in [false, true] {
        for (config, read_before) in [
            ("", true),
            ("", false),
            ("verify_on_append = 'always'", true),
        ] {
            let fixture = Fixture::new();
            let anchor = MemoryAnchor::default();
            drop(queue_before_others(&fixture, &anchor, 20));
            let log = open(&fixture.db(), &anchor, config).unwrap();
            if read_before {
                assert_eq!(read_back(&log).unwrap(), queue_events());
            }
            change_last_queue_entry(&fixture.db(), renamed);
            for _ in 0..2 {
                assert_eq!(
                    read_back(&log),
                    Err(StorageError::Corrupt),
                    "renamed: {renamed}, {config}, read before: {read_before}"
                );
            }
        }
    }
}

#[test]
fn a_queue_replaced_by_another_valid_copy_stops_a_repeated_read() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    for event in &queue_events()[..5] {
        log.append(event).unwrap();
    }
    drop(log);
    // The same log under the same key, with another sixth event.
    let fork = fixture.dir.join("fork.db");
    std::fs::copy(fixture.db(), &fork).unwrap();
    EventLog::open_unanchored(&fork, &StorageConfig::defaults(), keys("key-a", 1))
        .unwrap()
        .append(&envelope(6, "policy_changed:1", DEVICE, policy(2)))
        .unwrap();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    log.append(&queue_events()[5]).unwrap();
    for seq in 1..=20 {
        log.append(&other_event(seq)).unwrap();
    }
    drop(log);
    let bytes = changed_copy(&fixture, |c| {
        c.execute("ATTACH ?1 AS fork", [fork.to_str().unwrap()])
            .unwrap();
        let changed = c.execute(
            "UPDATE event SET (nonce, data_ct, chain) =
                     (SELECT nonce, data_ct, chain FROM fork.event WHERE position = 6)
                 WHERE position = 6",
            [],
        );
        assert_eq!(changed, Ok(1));
        c.execute("DETACH fork", []).unwrap();
    });
    std::fs::remove_file(&fork).unwrap();

    let log = open(&fixture.db(), &anchor, "").unwrap();
    assert_eq!(read_back(&log).unwrap(), queue_events());
    write_in_place(&fixture.db(), &bytes);
    for _ in 0..2 {
        assert_eq!(
            read_back(&log),
            Err(StorageError::ChainBroken { position: 7 })
        );
    }
}

#[test]
fn a_handle_remembers_a_bounded_number_of_queues() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    let id = |n: usize| queue_id(&format!("queue-{n:03}"));
    let queues = MAX_REMEMBERED_STREAMS + 1;
    for n in 0..queues {
        let mut created = queue_events().remove(0);
        created.id = ads_contracts::CommonUlidV1::new(format!("01ARZ3NDEKTSV4RW{n:010}")).unwrap();
        created.stream = queue_stream(&id(n));
        created.data["queue_id"] = id(n).as_str().into();
        log.append(&created).unwrap();
    }

    let always = open(&fixture.db(), &anchor, "verify_on_append = 'always'").unwrap();
    assert_eq!(always.read_queue(&id(0)).unwrap().len(), 1);
    assert_eq!(always.remembered_streams(), 0);

    assert!(log.read_queue(&queue_id("absent")).unwrap().is_empty());
    assert_eq!(log.remembered_streams(), 0);

    for n in 0..queues {
        assert_eq!(log.read_queue(&id(n)).unwrap().len(), 1);
        assert_eq!(
            log.remembered_streams(),
            (n + 1).min(MAX_REMEMBERED_STREAMS)
        );
    }
    // The last one stays short; the first one left, so it costs the whole log once more.
    let cost = |n: usize| rows_read(|| log.read_queue(&id(n)).unwrap()).1;
    assert_eq!(cost(queues - 1), 2);
    assert_eq!(cost(0), queues + 1);
    assert_eq!(cost(0), 2);
    assert_eq!(log.remembered_streams(), MAX_REMEMBERED_STREAMS);
}

#[test]
fn a_gate_read_refuses_an_index_that_disagrees_with_the_table() {
    type Read = fn(&mut EventLog) -> Result<(), StorageError>;
    let reads: [(&str, Read); 3] = [
        ("pending_approvals", |log| {
            log.pending_approvals(10, &mut |_| true).map(drop)
        }),
        ("closable_requests", |log| {
            log.closable_requests(&Id::new("action-01").unwrap(), 10)
                .map(drop)
        }),
        ("load", |log| {
            match log.load(&Id::new("action-01").unwrap()) {
                Err(JournalError::Integrity) => Err(StorageError::Corrupt),
                other => panic!("load: {:?}", other.map(drop)),
            }
        }),
    ];
    for (what, read) in reads {
        let fixture = Fixture::new();
        let anchor = MemoryAnchor::default();
        let mut log = queue_before_others(&fixture, &anchor, 1);
        let mut started = other_event(1);
        started.id = ads_contracts::CommonUlidV1::new("01ARZ3NDEKTSV4RX0000000001").unwrap();
        started.r#type =
            ads_contracts::EventEnvelopeV1Type::new("urn:ads:event:action.started:1").unwrap();
        started.stream = ads_contracts::EventEnvelopeV1Stream::new("action/action-01").unwrap();
        started.data.insert("action_id".into(), "action-01".into());
        log.append(&started).unwrap();
        drop(log);
        let mut log = open(&fixture.db(), &anchor, "").unwrap();
        change_index(
            &fixture.db(),
            "event_action_history",
            b"action-01",
            |page, at| page[at + 8] = b'2',
        );
        for _ in 0..2 {
            assert_eq!(read(&mut log), Err(StorageError::Corrupt), "{what}");
        }
    }
}
