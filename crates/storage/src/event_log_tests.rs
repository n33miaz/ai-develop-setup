use crate::{
    AuditStore, EventLog, StorageConfig, StorageError,
    cipher::{CipherError, KeyId, KeyProvider, SecretKey},
    open::{APPLICATION_ID, SCHEMA_VERSION},
};
use ads_contracts::{
    CommonActorV1, CommonActorV1Kind, CommonDataClassV1, CommonIdV1, CommonTimestampV1,
    CommonUlidV1, EventEnvelopeV1, EventEnvelopeV1Stream, EventEnvelopeV1Type,
};
use rusqlite::Connection;
use std::{
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

mod gate_identifiers;
mod mutation;
mod recovery_plan;

const SENTINEL: &str = "private-sentinel-5f2e9c1d";
const CLEAR_MARKER: &str = "clear-actor-marker-81b3";

#[derive(Clone, Default)]
pub(crate) struct MemoryAnchor(std::sync::Arc<std::sync::Mutex<MemoryAnchorState>>);

#[derive(Default)]
struct MemoryAnchorState {
    commitment: Option<crate::anchor::Commitment>,
    read_error: Option<StorageError>,
    deny_writes: bool,
}

impl crate::anchor::AnchorStore for MemoryAnchor {
    fn can_create(&self) -> Result<bool, StorageError> {
        Ok(self.read([0; 32])?.is_none())
    }

    fn read(
        &self,
        _: crate::anchor::DatabaseId,
    ) -> Result<Option<crate::anchor::Commitment>, StorageError> {
        let state = self.0.lock().unwrap();
        if let Some(error) = state.read_error {
            return Err(error);
        }
        Ok(state.commitment)
    }

    fn store(
        &self,
        _: crate::anchor::DatabaseId,
        commitment: &crate::anchor::Commitment,
    ) -> Result<(), StorageError> {
        let mut state = self.0.lock().unwrap();
        if state.deny_writes {
            return Err(StorageError::AnchorUnavailable);
        }
        state.commitment = Some(*commitment);
        Ok(())
    }
}

fn anchored(path: &Path, anchor: &MemoryAnchor) -> Result<EventLog, StorageError> {
    EventLog::open(
        path,
        &StorageConfig::defaults(),
        keys("key-a", 1),
        Box::new(anchor.clone()),
    )
}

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

fn anchored_with(path: &Path, anchor: &MemoryAnchor, config: &str) -> EventLog {
    EventLog::open(
        path,
        &StorageConfig::from_toml_str(config).unwrap(),
        keys("key-a", 1),
        Box::new(anchor.clone()),
    )
    .unwrap()
}

/// Flips one byte of a stored blob straight in the file, outside SQLite. A page split can leave
/// a stale copy of the row in the file, so every copy changes.
pub(crate) fn flip_in_file(path: &Path, blob: &[u8]) {
    use std::io::{Seek, SeekFrom, Write};
    let bytes = std::fs::read(path).unwrap();
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    let mut copies = 0;
    for (start, window) in bytes.windows(blob.len()).enumerate() {
        if window == blob {
            let at = start + blob.len() / 2;
            file.seek(SeekFrom::Start(u64::try_from(at).unwrap()))
                .unwrap();
            file.write_all(&[bytes[at] ^ 0x01]).unwrap();
            copies += 1;
        }
    }
    assert!(copies > 0);
    file.sync_all().unwrap();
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
            same_registered_keys: Some(true),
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

fn fixture() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = crate::open::tests::test_directory();
    assert!(root.is_absolute());
    std::fs::create_dir_all(&root).unwrap();
    loop {
        let dir = root.join(format!(
            "event-log-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(dir.starts_with(&root));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir.join("audit.db"),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("fixture directory: {error}"),
        }
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

/// Current key plus older keys still available for reading.
pub(crate) struct Keys {
    current: (&'static str, u8),
    older: Vec<(&'static str, u8)>,
}

pub(crate) fn keys(id: &'static str, byte: u8) -> Box<Keys> {
    Box::new(Keys {
        current: (id, byte),
        older: vec![],
    })
}

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((
            KeyId::new(self.current.0)?,
            SecretKey::new(&[self.current.1; 32]),
        ))
    }
    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        std::iter::once(&self.current)
            .chain(&self.older)
            .find(|(name, _)| *name == id.as_str())
            .map(|(_, byte)| SecretKey::new(&[*byte; 32]))
            .ok_or(CipherError::KeyUnavailable)
    }
}

fn open(path: &Path) -> EventLog {
    EventLog::open_unanchored(path, &StorageConfig::defaults(), keys("key-a", 1)).unwrap()
}

fn stream(name: &str) -> EventEnvelopeV1Stream {
    EventEnvelopeV1Stream::new(name).unwrap()
}

fn event(stream_name: &str, seq: u64, n: u64, data: serde_json::Value) -> EventEnvelopeV1 {
    EventEnvelopeV1 {
        id: CommonUlidV1::new(format!("01J{n:023}")).unwrap(),
        r#type: EventEnvelopeV1Type::new("urn:ads:event:task.noted:1").unwrap(),
        ts: CommonTimestampV1::new("2026-11-19T12:00:00Z").unwrap(),
        stream: stream(stream_name),
        seq: NonZeroU64::new(seq).unwrap(),
        actor: CommonActorV1 {
            kind: CommonActorV1Kind::Device,
            id: CommonIdV1::new(CLEAR_MARKER).unwrap(),
        },
        cause: (n > 1).then(|| CommonUlidV1::new(format!("01J{:023}", n - 1)).unwrap()),
        data_class: CommonDataClassV1::Private,
        data: match data {
            serde_json::Value::Object(map) => map,
            _ => panic!("data must be an object"),
        },
    }
}

/// Three events of `task/t1`, the middle one carrying the sentinel.
fn three(log: &mut EventLog) -> Vec<EventEnvelopeV1> {
    let events: Vec<_> = (1..=3)
        .map(|n| {
            let text = if n == 2 { SENTINEL } else { "plain" };
            event("task/t1", n, n, serde_json::json!({ "text": text, "n": n }))
        })
        .collect();
    for (index, e) in events.iter().enumerate() {
        assert_eq!(log.append(e).unwrap().get(), index as i64 + 1);
    }
    events
}

#[test]
fn legacy_approval_without_a_cause_stays_as_written_among_identical_plans() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let hash = format!("sha256:{}", "ab".repeat(32));
    let mut append = |kind: &str, stream: &str, seq, n, data| {
        let mut row = event(stream, seq, n, data);
        row.r#type = EventEnvelopeV1Type::new(format!("urn:ads:event:{kind}")).unwrap();
        row.cause = None;
        log.append(&row).unwrap();
        row
    };
    for (n, id) in [(1, "first"), (2, "second")] {
        append(
            "action.planned:1",
            &format!("action/{id}"),
            1,
            n,
            serde_json::json!({
                "action_id":id,"plan_hash":hash,"risk":"medium","verb":"delete","needs_elevation":false
            }),
        );
    }
    let request = append(
        "approval.requested:1",
        "approval/shared",
        1,
        3,
        serde_json::json!({
            "approval_id":"shared","plan_hash":hash,"risk":"medium","summary":"Remove file",
            "expires_at":"2030-01-02T03:19:05Z","needs_elevation":false
        }),
    );
    let grant = append(
        "approval.granted:1",
        "approval/shared",
        2,
        4,
        serde_json::json!({
            "approval_id":"shared","plan_hash":hash,"via":"local_ui"
        }),
    );
    let read = |log: &EventLog, seq| {
        log.read_stream(&request.stream, seq, 1)
            .unwrap()
            .remove(0)
            .event
    };
    // Without a cause, no later start decides which plan the grant was for.
    let unchanged = |log: &EventLog| {
        assert_eq!(read(log, 1), request);
        assert_eq!(read(log, 2), grant);
    };
    unchanged(&log);
    for (n, id) in [(5, "second"), (6, "first")] {
        let mut start = event(
            &format!("action/{id}"),
            2,
            n,
            serde_json::json!({
                "action_id":id,"approval_id":"shared","plan_hash":hash
            }),
        );
        start.r#type = EventEnvelopeV1Type::new("urn:ads:event:action.started:1").unwrap();
        log.append(&start).unwrap();
        unchanged(&log);
    }
    assert_eq!(log.verify_chain(), Ok(6));
}

#[test]
fn legacy_denial_and_expiry_follow_the_request_cause_across_pages() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let hash = format!("sha256:{}", "ab".repeat(32));
    let mut plan = event(
        "action/owner",
        1,
        1,
        serde_json::json!({
            "action_id":"owner", "plan_hash":hash, "verb":"cache.clean", "risk":"medium", "needs_elevation":false
        }),
    );
    plan.r#type = EventEnvelopeV1Type::new("urn:ads:event:action.planned:1").unwrap();
    log.append(&plan).unwrap();
    for (n, decision) in [(2, "denied"), (4, "expired")] {
        let name = format!("approval/{decision}");
        let mut request = event(
            &name,
            1,
            n,
            serde_json::json!({
                "approval_id":decision, "plan_hash":hash, "risk":"medium", "summary":"Remove file",
                "expires_at":"2026-11-19T12:00:01Z", "needs_elevation":false
            }),
        );
        request.r#type = EventEnvelopeV1Type::new("urn:ads:event:approval.requested:1").unwrap();
        request.cause = Some(plan.id.clone());
        log.append(&request).unwrap();
        let mut closed = event(
            &name,
            2,
            n + 1,
            serde_json::json!({"approval_id":decision,"plan_hash":hash}),
        );
        closed.ts = CommonTimestampV1::new("2026-11-19T12:00:02Z").unwrap();
        closed.r#type =
            EventEnvelopeV1Type::new(format!("urn:ads:event:approval.{decision}:1")).unwrap();
        if decision == "denied" {
            closed.data.insert("reason".into(), serde_json::Value::Null);
        }
        log.append(&closed).unwrap();
        let migrated = log
            .read_stream(&request.stream, 2, 1)
            .unwrap()
            .remove(0)
            .event;
        assert_eq!(migrated.data["action_id"], "owner");
        assert_eq!(
            migrated.r#type.as_str(),
            format!("urn:ads:event:approval.{decision}:2")
        );
        assert_eq!(migrated.id, closed.id);
        assert_eq!(migrated.cause, closed.cause);

        // A later row that names this approval for another action does not move the owner.
        let mut start = event(
            &format!("action/other-{decision}"),
            1,
            n + 5,
            serde_json::json!({
                "action_id":format!("other-{decision}"),"approval_id":decision,
                "plan_hash":format!("sha256:{}", "cd".repeat(32))
            }),
        );
        start.r#type = EventEnvelopeV1Type::new("urn:ads:event:action.started:1").unwrap();
        log.append(&start).unwrap();
        for seq in [1, 2] {
            let read = log
                .read_stream(&request.stream, seq, 1)
                .unwrap()
                .remove(0)
                .event;
            assert_eq!(read.data["action_id"], "owner", "{decision} {seq}");
        }
    }
    assert_eq!(log.verify_chain(), Ok(7));
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Bytes of the database and its `-wal` and `-shm`, by suffix, for files present.
fn files(path: &Path) -> Vec<(&'static str, Vec<u8>)> {
    ["", "-wal", "-shm"]
        .into_iter()
        .filter_map(|suffix| {
            std::fs::read(sibling(path, suffix))
                .ok()
                .map(|bytes| (suffix, bytes))
        })
        .collect()
}

fn assert_no_sentinel(path: &Path) {
    let all = files(path);
    for (suffix, bytes) in &all {
        assert!(
            !contains(bytes, SENTINEL.as_bytes()),
            "plaintext in audit.db{suffix}"
        );
    }
    // Positive control: the scan finds clear columns in the same files.
    assert!(
        all.iter()
            .any(|(_, bytes)| contains(bytes, CLEAR_MARKER.as_bytes()))
    );
}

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

/// Runs `change` on a raw connection with every append-only trigger dropped,
/// then recreates them with identical text so the schema check still passes.
pub(crate) fn tamper_with(path: &Path, change: impl FnOnce(&Connection)) {
    let c = Connection::open(path).unwrap();
    let triggers: Vec<(String, String)> = c
        .prepare("SELECT name, sql FROM sqlite_schema WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(triggers.len(), 11);
    for (name, _) in &triggers {
        c.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    change(&c);
    for (_, sql) in &triggers {
        c.execute_batch(sql).unwrap();
    }
}

/// `tamper_with` for one statement that must change exactly one row.
pub(crate) fn tamper(path: &Path, sql: &str, blob: Option<Vec<u8>>) {
    tamper_with(path, |c| {
        match blob {
            Some(bytes) => assert_eq!(c.execute(sql, [bytes]).unwrap(), 1),
            None => assert_eq!(c.execute(sql, []).unwrap(), 1),
        };
    });
}

pub(crate) fn data_ct(path: &Path, position: i64) -> Vec<u8> {
    Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT data_ct FROM event WHERE position = ?1",
            [position],
            |r| r.get(0),
        )
        .unwrap()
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

#[test]
fn oversized_event_is_refused_without_writing_and_reads_are_paged() {
    let path = fixture();
    let config = StorageConfig::from_toml_str("max_event_bytes = 64\nread_page_limit = 2").unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    let big = event(
        "task/t1",
        1,
        1,
        serde_json::json!({ "text": "x".repeat(64) }),
    );
    assert_eq!(log.append(&big).unwrap_err(), StorageError::TooLarge);
    assert_eq!(log.head(&stream("task/t1")), Ok(0));
    for n in 1..=5 {
        log.append(&event("task/t1", n, n, serde_json::json!({ "n": n })))
            .unwrap();
    }
    let seqs = |from| -> Vec<u64> {
        log.read_stream(&stream("task/t1"), from, 100)
            .unwrap()
            .iter()
            .map(|s| s.event.seq.get())
            .collect()
    };
    assert_eq!(seqs(1), [1, 2]);
    assert_eq!(seqs(3), [3, 4]);
    assert_eq!(seqs(5), [5]);
    assert_eq!(seqs(6), Vec::<u64>::new());
}

fn count(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM event", [], |r| r.get(0))
        .unwrap()
}

fn refused(result: rusqlite::Result<usize>, what: &str) {
    match result {
        Err(rusqlite::Error::SqliteFailure(e, _)) => {
            assert_eq!(e.code, rusqlite::ErrorCode::ConstraintViolation, "{what}")
        }
        other => panic!("not refused: {what} {other:?}"),
    }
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
struct Flaky(std::sync::Arc<std::sync::atomic::AtomicBool>);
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

fn gate_event(
    kind: &str,
    stream_name: &str,
    seq: u64,
    n: u64,
    data: serde_json::Value,
) -> EventEnvelopeV1 {
    EventEnvelopeV1 {
        r#type: EventEnvelopeV1Type::new(kind).unwrap(),
        ..event(stream_name, seq, n, data)
    }
}

#[test]
fn gate_ids_are_clear_columns_bound_to_the_row() {
    let path = fixture();
    let mut log = open(&path);
    log.append(&gate_event(
        "urn:ads:event:action.planned:1",
        "action/a1",
        1,
        1,
        serde_json::json!({ "action_id": "a1" }),
    ))
    .unwrap();
    log.append(&gate_event(
        "urn:ads:event:approval.requested:2",
        "approval/ap1",
        1,
        2,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&gate_event(
        "urn:ads:event:action.started:1",
        "action/a1",
        2,
        3,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&event(
        "task/t1",
        1,
        4,
        serde_json::json!({ "action_id": "a1" }),
    ))
    .unwrap();
    // The id named by data must be the stream's own.
    assert_eq!(
        log.append(&gate_event(
            "urn:ads:event:action.executed:1",
            "action/a1",
            3,
            5,
            serde_json::json!({ "action_id": "a2", "approval_id": "ap1" }),
        ))
        .unwrap_err(),
        StorageError::InvalidEvent
    );
    drop(log);
    let c = Connection::open(&path).unwrap();
    let ids: Vec<(Option<String>, Option<String>)> = c
        .prepare("SELECT action_id, approval_id FROM event ORDER BY position")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(
        ids,
        [
            (some("a1"), None),
            (some("a1"), some("ap1")),
            (some("a1"), some("ap1")),
            (None, None),
        ]
    );
    // The database refuses an action row whose clear id is not its stream's.
    refused(
        c.execute(
            "INSERT INTO event SELECT 5, format, '01J00000000000000000000005', type, ts, \
             stream, 3, actor_kind, actor_id, cause, data_class, 'a2', approval_id, key_id, \
             nonce, data_ct, (SELECT chain FROM event WHERE position = 4), chain \
             FROM event WHERE position = 3",
            [],
        ),
        "action_id of another stream",
    );
    drop(c);
    for (sql, read) in [
        (
            "UPDATE event SET approval_id = NULL WHERE position = 3",
            "action/a1",
        ),
        (
            "UPDATE event SET action_id = 'a9' WHERE position = 2",
            "approval/ap1",
        ),
    ] {
        let copy = fixture();
        std::fs::copy(&path, &copy).unwrap();
        tamper(&copy, sql, None);
        let log = open(&copy);
        assert_eq!(
            log.read_stream(&stream(read), 1, 10).unwrap_err(),
            StorageError::Tampered,
            "{sql}"
        );
        assert!(
            matches!(log.verify_chain(), Err(StorageError::ChainBroken { .. })),
            "{sql}"
        );
    }
}

#[test]
fn type_and_stream_family_are_bounded() {
    let path = fixture();
    let mut log = open(&path);
    let kind = |n: usize| format!("urn:ads:event:task.{}:1", "a".repeat(n));
    // "urn:ads:event:task." is 19 bytes and ":1" two: 107 letters reach 128.
    let at_limit = gate_event(&kind(107), "task/t1", 1, 1, serde_json::json!({}));
    assert_eq!(at_limit.r#type.as_str().len(), 128);
    log.append(&at_limit).unwrap();
    assert_eq!(
        log.append(&gate_event(
            &kind(108),
            "task/t1",
            2,
            2,
            serde_json::json!({})
        ))
        .unwrap_err(),
        StorageError::InvalidEvent
    );
    let family = |n: usize| format!("{}/x", "f".repeat(n));
    log.append(&event(&family(32), 1, 3, serde_json::json!({})))
        .unwrap();
    assert_eq!(
        log.append(&event(&family(33), 1, 4, serde_json::json!({})))
            .unwrap_err(),
        StorageError::InvalidEvent
    );
    assert_eq!(log.verify_chain(), Ok(2));
}

#[test]
fn event_size_limit_is_inclusive_and_empty_reads_are_empty() {
    let path = fixture();
    let config = StorageConfig::from_toml_str("max_event_bytes = 64").unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    // The JSON around the text, {"t":""}, takes 8 bytes.
    let sized = |n: usize, seq| {
        event(
            "task/t1",
            seq,
            seq,
            serde_json::json!({ "t": "x".repeat(n) }),
        )
    };
    log.append(&sized(56, 1)).unwrap();
    assert_eq!(
        log.append(&sized(57, 2)).unwrap_err(),
        StorageError::TooLarge
    );
    assert_eq!(log.head(&stream("task/t1")), Ok(1));
    assert!(
        log.read_stream(&stream("task/t1"), 1, 0)
            .unwrap()
            .is_empty()
    );
    assert!(
        log.read_stream(&stream("task/none"), 1, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        log.read_stream(&stream("task/t1"), 2, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn page_stops_at_the_byte_budget_and_always_makes_progress() {
    let path = fixture();
    let config =
        StorageConfig::from_toml_str("max_event_bytes = 64\nread_page_max_bytes = 150").unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    // 50 bytes of JSON each, 66 of ciphertext: two fit in 150, three do not.
    for n in 1..=5 {
        log.append(&event(
            "task/t1",
            n,
            n,
            serde_json::json!({ "t": "y".repeat(42) }),
        ))
        .unwrap();
    }
    let seqs = |log: &EventLog, from| -> Vec<u64> {
        log.read_stream(&stream("task/t1"), from, 100)
            .unwrap()
            .iter()
            .map(|s| s.event.seq.get())
            .collect()
    };
    assert_eq!(seqs(&log, 1), [1, 2]);
    assert_eq!(seqs(&log, 3), [3, 4]);
    assert_eq!(seqs(&log, 5), [5]);
    drop(log);
    // A budget smaller than one row still returns that row alone.
    let tight =
        StorageConfig::from_toml_str("max_event_bytes = 64\nread_page_max_bytes = 64").unwrap();
    let log = EventLog::open_unanchored(&path, &tight, keys("key-a", 1)).unwrap();
    assert_eq!(seqs(&log, 1), [1]);
    assert_eq!(seqs(&log, 2), [2]);
}

#[test]
fn reading_numeric_arrays_measures_retained_event_memory() {
    use serde_json::Value;

    let path = fixture();
    let config =
        StorageConfig::from_toml_str("max_event_bytes = 20000\nread_page_max_bytes = 40000")
            .unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    for n in 1..=3 {
        log.append(&event(
            "task/t1",
            n,
            n,
            serde_json::json!({ "numbers": vec![0; 8192] }),
        ))
        .unwrap();
    }
    let page = log.read_stream(&stream("task/t1"), 1, 10).unwrap();
    assert_eq!(page.len(), 2);
    let row_bytes: u32 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT length(data_ct) FROM event WHERE position = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let page_slots = page.capacity() * std::mem::size_of::<crate::StoredEvent>();
    let mut array_bytes = 0;
    for event in &page {
        let Value::Array(numbers) = &event.event.data["numbers"] else {
            panic!("expected numeric array");
        };
        assert_eq!(numbers.len(), 8192);
        array_bytes += numbers.capacity() * std::mem::size_of::<Value>();
    }
    eprintln!(
        "ciphertext per event: {row_bytes} B; retained per event: {} B of array slots; page: {} B of array and event slots",
        array_bytes / page.len(),
        array_bytes + page_slots,
    );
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
    tamper_with(&path, |c| {
        c.execute_batch(
            "INSERT INTO cipher_key VALUES ('key-b', 'xchacha20poly1305', zeroblob(24), zeroblob(16));
             UPDATE event SET key_id = 'key-b' WHERE position = 2;
             UPDATE cipher_key SET key_check = zeroblob(16) WHERE key_id = 'key-a';",
        ).unwrap();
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

/// `action/a1`, `approval/ap1` and `task/t1`, one event each.
fn gate_log(path: &Path) {
    let mut log = open(path);
    log.append(&gate_event(
        "urn:ads:event:action.planned:1",
        "action/a1",
        1,
        1,
        serde_json::json!({ "action_id": "a1" }),
    ))
    .unwrap();
    log.append(&gate_event(
        "urn:ads:event:approval.requested:2",
        "approval/ap1",
        1,
        2,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&event("task/t1", 1, 3, serde_json::json!({})))
        .unwrap();
}

/// Plain INSERT, triggers intact: a copy of position 1 continuing the chain
/// and the stream, with the given stream, type and clear ids.
fn insert_copy(
    c: &Connection,
    stream_name: &str,
    kind: &str,
    action_id: Option<&str>,
    approval_id: Option<&str>,
) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO event SELECT (SELECT max(position) FROM event) + 1, format, \
         printf('01J%023d', (SELECT max(position) FROM event) + 100), ?2, ts, ?1, \
         coalesce((SELECT max(seq) FROM event WHERE stream = ?1), 0) + 1, actor_kind, \
         actor_id, cause, data_class, ?3, ?4, key_id, nonce, data_ct, \
         (SELECT chain FROM event ORDER BY position DESC LIMIT 1), chain \
         FROM event WHERE position = 1",
        rusqlite::params![stream_name, kind, action_id, approval_id],
    )
}

#[test]
fn database_binds_gate_ids_and_type_family_to_the_stream_family() {
    let path = fixture();
    gate_log(&path);
    let c = Connection::open(&path).unwrap();
    let planned = "urn:ads:event:action.planned:1";
    let granted = "urn:ads:event:approval.granted:2";
    let noted = "urn:ads:event:task.noted:1";
    for (stream_name, kind, action_id, approval_id, what) in [
        (
            "approval/ap1",
            granted,
            Some("a1"),
            None,
            "approval id missing",
        ),
        (
            "approval/ap1",
            granted,
            Some("a1"),
            Some("ap2"),
            "approval id of another stream",
        ),
        ("action/a1", planned, None, None, "action id missing"),
        (
            "task/x",
            noted,
            None,
            Some("ap1"),
            "approval id outside the gate",
        ),
        (
            "task/x",
            noted,
            Some("a1"),
            None,
            "action id outside the gate",
        ),
        (
            "task/x",
            "urn:ads:event:action.started:1",
            None,
            None,
            "action type on task",
        ),
        ("task/x", granted, None, None, "approval type on task"),
        ("action/a1", noted, Some("a1"), None, "task type on action"),
        (
            "approval/ap1",
            noted,
            None,
            Some("ap1"),
            "task type on approval",
        ),
        (
            "action/a1",
            granted,
            Some("a1"),
            None,
            "approval type on action",
        ),
        (
            "approval/ap1",
            planned,
            Some("a1"),
            Some("ap1"),
            "action type on approval",
        ),
    ] {
        refused(
            insert_copy(&c, stream_name, kind, action_id, approval_id),
            what,
        );
    }
    // Controls: the same copy with consistent columns is taken by the database.
    for (stream_name, kind, action_id, approval_id) in [
        ("task/x", noted, None, None),
        ("approval/ap1", granted, Some("a1"), Some("ap1")),
        ("action/a1", planned, Some("a1"), None),
    ] {
        assert_eq!(
            insert_copy(&c, stream_name, kind, action_id, approval_id).unwrap(),
            1,
            "{stream_name}"
        );
    }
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

#[test]
fn read_stream_refuses_a_missing_seq_inside_the_page() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    log.append(&event("task/t1", 4, 4, serde_json::json!({})))
        .unwrap();
    drop(log);
    tamper(&path, "DELETE FROM event WHERE position = 2", None);
    let log = open(&path);
    assert_eq!(
        log.read_stream(&stream("task/t1"), 1, 10).unwrap_err(),
        StorageError::ChainBroken { position: 3 }
    );
    // Starting at the missing seq is refused too.
    assert_eq!(
        log.read_stream(&stream("task/t1"), 2, 10).unwrap_err(),
        StorageError::ChainBroken { position: 3 }
    );
    // After the gap the rows still read.
    assert_eq!(log.read_stream(&stream("task/t1"), 3, 10).unwrap().len(), 2);
}

mod gate_journal {
    use super::*;
    use crate::log::GateAppend;
    use ads_contracts::{
        CommonActorV1, CommonActorV1Kind, CommonDataClassV1, CommonIdV1, CommonTimestampV1,
        CommonUlidV1, EventEnvelopeV1, EventEnvelopeV1Stream, EventEnvelopeV1Type,
    };
    use ads_core::gate::{
        ActionPlan, ActionPlanRecord, Actor, ActorKind, Command, DataClass, Event, EventMeta,
        GateHistory, GateJournal, GatePolicy, HostFacts, Id, JournalError, JournalGate,
        OperationRequest, PlanRequest, ShortText, State, TargetRequest, Timestamp, Ulid, Via,
    };
    use std::num::NonZeroU64;
    use std::sync::Barrier;

    const NOW: &str = "2030-01-02T03:04:05Z";

    fn meta(seq: u64, serial: u64) -> EventMeta {
        EventMeta {
            seq: NonZeroU64::new(seq).unwrap(),
            id: Ulid::new(format!("01J{serial:023}")).unwrap(),
            ts: Timestamp::new(NOW).unwrap(),
            actor: Actor {
                kind: ActorKind::Daemon,
                id: Id::new("daemon").unwrap(),
            },
            cause: None,
            data_class: DataClass::Internal,
        }
    }

    fn policy() -> GatePolicy {
        GatePolicy::defaults(&HostFacts {
            user_home: "/home/test",
        })
        .unwrap()
        .with_work_roots(vec![
            ads_core::gate::AbsPath::parse("/home/test/work").unwrap(),
        ])
    }

    fn create(log: &mut EventLog, action_id: &Id, serial: u64) {
        let plan = ActionPlan::normalize(&PlanRequest {
            operation: OperationRequest::DeleteRecursive,
            targets: vec![TargetRequest {
                path: "/home/test/work/build".into(),
                repo_root: false,
            }],
            work_root: "/home/test/work".into(),
            estimate: None,
        })
        .unwrap();
        JournalGate::new(&policy(), log)
            .plan(action_id.clone(), &plan, meta(1, serial))
            .unwrap();
    }

    fn request(approval_id: &Id) -> Command {
        Command::RequestApproval {
            approval_id: approval_id.clone(),
            summary: ShortText::new("Remove build").unwrap(),
            expires_at: Timestamp::new("2030-01-02T03:09:05Z").unwrap(),
        }
    }

    fn approved(log: &mut EventLog) -> (Id, Id) {
        let action_id = Id::new("build").unwrap();
        let approval_id = Id::new("approval-1").unwrap();
        create(log, &action_id, 1);
        let policy = policy();
        let mut gate = JournalGate::new(&policy, log);
        let request = gate
            .apply(&action_id, request(&approval_id), meta(1, 2))
            .unwrap();
        gate.apply(
            &action_id,
            Command::Grant {
                action_id: action_id.clone(),
                approval_id: approval_id.clone(),
                plan_hash: request.plan_hash,
                via: Via::LocalUi,
            },
            meta(2, 3),
        )
        .unwrap();
        (action_id, approval_id)
    }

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
            JournalGate::new(&policy(), &mut reopened).apply(
                &next,
                request(&approval_id),
                meta(1, 7)
            ),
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

    fn pending_ids(log: &EventLog) -> Vec<Id> {
        log.pending_approvals(10, &mut |_| true)
            .unwrap()
            .into_iter()
            .map(|history| history.plan.fields().action_id.clone())
            .collect()
    }

    fn ask(log: &mut EventLog, name: &str, serial: u64) -> Id {
        let action_id = Id::new(name).unwrap();
        create(log, &action_id, serial);
        JournalGate::new(&policy(), log)
            .apply(
                &action_id,
                request(&Id::new(format!("approval-{name}")).unwrap()),
                meta(1, serial + 1),
            )
            .unwrap();
        action_id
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

    fn visited(log: &EventLog) -> Vec<String> {
        let mut seen = Vec::new();
        log.visit_pending_approvals(10, &mut |entry, _, _| {
            seen.push(match entry {
                crate::Pending::History(history) => {
                    format!("ok {}", history.plan.fields().action_id.as_str())
                }
                crate::Pending::Unreadable(id, reason) => {
                    format!("unreadable {id} {}", reason.code())
                }
            });
            crate::Visit::Take
        })
        .unwrap();
        seen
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

    /// The denial `approval.close` writes for `request` of `action_id`.
    fn closing(
        kind: &str,
        action_id: &Id,
        request: &crate::OpenRequest,
        serial: u64,
    ) -> EventEnvelopeV1 {
        let mut data = serde_json::json!({
            "approval_id": request.approval_id,
            "action_id": action_id.as_str(),
            "plan_hash": request.plan_hash,
        });
        if kind.contains("denied") {
            data["reason"] = serde_json::json!("E_HISTORY_UNREADABLE");
        }
        let mut event = gate_event(
            kind,
            &format!("approval/{}", request.approval_id),
            request.next_seq,
            serial,
            data,
        );
        // An expiry is recorded from the deadline on, the first instant the gate accepts.
        if kind.contains("expired") {
            event.ts = CommonTimestampV1::new(&request.expires_at).unwrap();
        }
        event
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

    fn open_requests(log: &EventLog, action_id: &Id) -> Vec<crate::OpenRequest> {
        match log.closable_requests(action_id, 100).unwrap() {
            crate::Closable::Requests(open) => open,
            other => panic!("unreadable history expected: {other:?}"),
        }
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

    #[test]
    fn fail_open_actions_skips_history_that_fails_replay() {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut log = anchored(&path, &anchor).unwrap();

        // Create a valid open action (planned, needs approval, no terminal event)
        let valid_action_id = Id::new("valid-action").unwrap();
        create(&mut log, &valid_action_id, 1);

        // Create an invalid history that decodes but fails replay:
        // planned → requested(A) → requested(B) (second approval.requested in AwaitingApproval)
        let invalid_action_id = Id::new("invalid-action").unwrap();
        let approval_a = Id::new("approval-a").unwrap();
        let approval_b = Id::new("approval-b").unwrap();
        let plan_hash = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        // 1. action.planned:1 (using gate append so it has GATE_ROW_FORMAT)
        let plan = ActionPlan::normalize(&PlanRequest {
            operation: OperationRequest::DeleteRecursive,
            targets: vec![TargetRequest {
                path: "/home/test/work/build".into(),
                repo_root: false,
            }],
            work_root: "/home/test/work".into(),
            estimate: None,
        })
        .unwrap();
        JournalGate::new(&policy(), &mut log)
            .plan(invalid_action_id.clone(), &plan, meta(1, 10))
            .unwrap();

        // 2. approval.requested:2 for approval-a (using gate append)
        let policy = policy();
        let mut gate = JournalGate::new(&policy, &mut log);
        gate.apply(
            &invalid_action_id,
            Command::RequestApproval {
                approval_id: approval_a.clone(),
                summary: ShortText::new("Remove file").unwrap(),
                expires_at: Timestamp::new("2030-01-02T03:09:05Z").unwrap(),
            },
            meta(1, 11),
        )
        .unwrap();

        // 3. approval.requested:2 for approval-b (directly via append_inner with GateAppend)
        // This creates a second approval request while action is in AwaitingApproval,
        // which will fail replay but decrypts correctly.
        let approval_b_event = EventEnvelopeV1 {
            id: CommonUlidV1::new("01J00000000000000000000012").unwrap(),
            r#type: EventEnvelopeV1Type::new("urn:ads:event:approval.requested:2").unwrap(),
            ts: CommonTimestampV1::new("2030-01-02T03:04:05Z").unwrap(),
            stream: EventEnvelopeV1Stream::new(format!("approval/{}", approval_b)).unwrap(),
            seq: NonZeroU64::new(1).unwrap(),
            actor: CommonActorV1 {
                kind: CommonActorV1Kind::Daemon,
                id: CommonIdV1::new("daemon").unwrap(),
            },
            cause: Some(CommonUlidV1::new("01J00000000000000000000011").unwrap()),
            data_class: CommonDataClassV1::Internal,
            data: serde_json::json!({
                "approval_id": approval_b.as_str(),
                "action_id": invalid_action_id.as_str(),
                "plan_hash": plan_hash,
                "risk": "medium",
                "summary": "Remove file again",
                "expires_at": "2030-01-02T03:09:05Z",
                "needs_elevation": false
            })
            .as_object()
            .unwrap()
            .clone(),
        };
        log.append_inner(
            &approval_b_event,
            Some(GateAppend {
                action_id: &invalid_action_id,
                expected_events: 2, // planned + first approval.requested
                plan: None,
            }),
        )
        .unwrap();

        // Verify both actions are open (no terminal events in action streams)
        let open_before = log
            .read_stream(&stream("action/valid-action"), 1, 10)
            .unwrap();
        assert_eq!(open_before.len(), 1); // Only the planned event

        let open_invalid_before = log
            .read_stream(&stream("action/invalid-action"), 1, 10)
            .unwrap();
        assert_eq!(open_invalid_before.len(), 1); // Only the planned event (approvals are in approval streams)

        // Now call fail_open_actions
        let now = Timestamp::new("2030-01-02T03:10:00Z").unwrap();
        let mut serial = 100;
        log.fail_open_actions(now, || {
            let id = CommonUlidV1::new(format!("01J{serial:023}")).unwrap();
            serial += 1;
            Ok(id)
        })
        .unwrap();

        // Verify the valid action now has an action.failed event
        let valid_events = log
            .read_stream(&stream("action/valid-action"), 1, 10)
            .unwrap();
        assert_eq!(valid_events.len(), 2); // planned + failed
        let failed_event = &valid_events[1].event;
        assert_eq!(
            failed_event.r#type.as_str(),
            "urn:ads:event:action.failed:1"
        );
        let failed_data = failed_event
            .data
            .get("error_code")
            .unwrap()
            .as_str()
            .unwrap();
        assert_eq!(failed_data, "E_DAEMON_RESTARTED");

        // Verify the invalid action remains open (no terminal event added to its action stream)
        let invalid_events = log
            .read_stream(&stream("action/invalid-action"), 1, 10)
            .unwrap();
        assert_eq!(invalid_events.len(), 1); // Still only the planned event

        // Verify the chain is still valid
        // Events: valid planned (1) + invalid planned (1) + invalid approval requested x2 (2) + valid failed (1) = 5
        assert_eq!(log.verify_chain(), Ok(5));
    }

    /// An open action whose second open request decodes but does not replay.
    fn unreplayable(log: &mut EventLog, name: &str, serial: u64) -> Id {
        let action_id = ask(log, name, serial);
        let mut json = log.load(&action_id).unwrap().events[1].to_json();
        json["id"] = serde_json::json!(format!("01J{:023}", serial + 50));
        json["stream"] = serde_json::json!(format!("approval/approval-{name}-again"));
        json["data"]["approval_id"] = serde_json::json!(format!("approval-{name}-again"));
        GateJournal::append(log, &action_id, 2, &Event::from_json(json).unwrap()).unwrap();
        action_id
    }

    fn restart(
        log: &mut EventLog,
        ids: &[&str],
    ) -> Result<Vec<(String, crate::Unreadable)>, StorageError> {
        let mut ids = ids.iter();
        log.fail_open_actions(Timestamp::new("2030-01-02T03:10:00Z").unwrap(), || {
            Ok(CommonUlidV1::new(*ids.next().expect("an id per action")).unwrap())
        })
    }

    fn restarted(log: &EventLog, action_id: &Id) -> bool {
        let events = log
            .read_stream(&stream(&format!("action/{}", action_id.as_str())), 1, 10)
            .unwrap();
        events.last().unwrap().event.data.get("error_code")
            == Some(&serde_json::json!("E_DAEMON_RESTARTED"))
    }

    #[test]
    fn a_history_skipped_at_restart_is_reported_refused_and_closable() {
        for kind in [
            "urn:ads:event:approval.denied:2",
            "urn:ads:event:approval.expired:2",
        ] {
            let path = fixture();
            let anchor = MemoryAnchor::default();
            let mut log = anchored(&path, &anchor).unwrap();
            let broken = unreplayable(&mut log, "broken", 10);
            let valid = ask(&mut log, "valid", 20);

            // The action after the skipped one in the scan still closes.
            assert_eq!(
                restart(&mut log, &["01J00000000000000000000100"]),
                Ok(vec![("broken".to_owned(), crate::Unreadable::ReplayFailed)])
            );
            assert!(restarted(&log, &valid));
            assert!(!restarted(&log, &broken));
            assert_eq!(visited(&log), ["unreadable broken history_replay_failed"]);

            // No gate operation answers it.
            let hash = log.load(&broken).unwrap().plan.fields().plan_hash.clone();
            let grant = Command::Grant {
                action_id: broken.clone(),
                approval_id: Id::new("approval-broken-again").unwrap(),
                plan_hash: hash,
                via: Via::LocalUi,
            };
            assert_eq!(
                JournalGate::new(&policy(), &mut log)
                    .apply(&broken, grant, meta(2, 30))
                    .err(),
                Some(JournalError::Integrity)
            );
            assert_eq!(
                JournalGate::new(&policy(), &mut log).inspect(&broken).err(),
                Some(JournalError::Integrity)
            );
            assert_eq!(log.verify_chain(), Ok(6));

            let open = open_requests(&log, &broken);
            let approvals: Vec<_> = open.iter().map(|o| o.approval_id.as_str()).collect();
            assert_eq!(approvals, ["approval-broken", "approval-broken-again"]);
            for (index, request) in open.iter().enumerate() {
                log.close_unreadable_request(
                    &broken,
                    &closing(kind, &broken, request, 200 + index as u64),
                )
                .unwrap();
            }
            assert!(visited(&log).is_empty(), "{kind}");
            // Closed: a later restart neither reports nor writes anything for it.
            assert_eq!(restart(&mut log, &[]), Ok(Vec::new()));
            assert_eq!(anchored(&path, &anchor).unwrap().verify_chain(), Ok(8));
        }
    }

    #[test]
    fn a_restart_reports_a_skipped_history_while_a_request_stays_open() {
        let kind = "urn:ads:event:approval.denied:2";
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut log = anchored(&path, &anchor).unwrap();
        let broken = unreplayable(&mut log, "broken", 10);
        let skipped = Ok(vec![("broken".to_owned(), crate::Unreadable::ReplayFailed)]);
        assert_eq!(restart(&mut log, &[]), skipped);

        let open = open_requests(&log, &broken);
        log.close_unreadable_request(&broken, &closing(kind, &broken, &open[0], 200))
            .unwrap();
        assert_eq!(open_requests(&log, &broken).len(), 1);
        assert_eq!(restart(&mut log, &[]), skipped);
        assert_eq!(log.verify_chain(), Ok(4));

        log.close_unreadable_request(&broken, &closing(kind, &broken, &open[1], 201))
            .unwrap();
        assert_eq!(restart(&mut log, &[]), Ok(Vec::new()));
        assert_eq!(log.verify_chain(), Ok(5));
    }

    #[test]
    fn a_failed_commit_of_the_restart_pass_waits_for_confirmed_recovery() {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let config = StorageConfig::defaults();
        let mut log = anchored(&path, &anchor).unwrap();
        let first = ask(&mut log, "first", 10);

        // Like `append`: the anchor is ahead of the rolled back pass, never accepted as is.
        log.set_commit_hook(Some(|| true));
        assert_eq!(
            restart(&mut log, &["01J00000000000000000000100"]),
            Err(StorageError::Constraint)
        );
        log.set_commit_hook(None);
        assert!(!restarted(&log, &first));
        assert_eq!(
            restart(&mut log, &["01J00000000000000000000100"]),
            Err(StorageError::AnchorMismatch)
        );
        drop(log);
        assert_eq!(
            anchored(&path, &anchor).unwrap_err(),
            StorageError::AnchorMismatch
        );

        let plan = EventLog::plan_reanchor(&path, &config, keys("key-a", 1), &anchor).unwrap();
        assert_eq!(plan.summary().position_delta, Some(-1));
        EventLog::reanchor(&path, &config, keys("key-a", 1), &anchor, plan).unwrap();
        let mut log = anchored(&path, &anchor).unwrap();
        assert_eq!(
            restart(&mut log, &["01J00000000000000000000100"]),
            Ok(Vec::new())
        );
        assert!(restarted(&log, &first));
    }

    #[test]
    fn a_new_event_that_fails_aborts_the_whole_restart_pass() {
        // The second action gets the id of its own plan, then of the first action's plan.
        for (second_id, error) in [
            ("01J00000000000000000000020", StorageError::InvalidEvent),
            ("01J00000000000000000000010", StorageError::Conflict),
        ] {
            let path = fixture();
            let anchor = MemoryAnchor::default();
            let mut log = anchored(&path, &anchor).unwrap();
            let first = ask(&mut log, "first", 10);
            let second = ask(&mut log, "second", 20);
            assert_eq!(
                restart(&mut log, &["01J00000000000000000000100", second_id]),
                Err(error),
                "{second_id}"
            );
            assert!(!restarted(&log, &first));
            assert_eq!(log.verify_chain(), Ok(4));
            assert_eq!(
                restart(
                    &mut log,
                    &["01J00000000000000000000100", "01J00000000000000000000101"]
                ),
                Ok(Vec::new())
            );
            assert!(restarted(&log, &first) && restarted(&log, &second));
        }
    }

    #[test]
    fn an_id_generator_failure_aborts_the_whole_restart_pass() {
        let path = fixture();
        let anchor = MemoryAnchor::default();
        let mut log = anchored(&path, &anchor).unwrap();
        let first = ask(&mut log, "first", 10);
        ask(&mut log, "second", 20);
        let mut calls = 0;
        let outcome =
            log.fail_open_actions(Timestamp::new("2030-01-02T03:10:00Z").unwrap(), || {
                calls += 1;
                match calls {
                    1 => Ok(CommonUlidV1::new("01J00000000000000000000100").unwrap()),
                    _ => Err(StorageError::Busy),
                }
            });
        assert_eq!(outcome, Err(StorageError::Busy));
        assert!(!restarted(&log, &first));
        assert_eq!(log.verify_chain(), Ok(4));
    }
}
