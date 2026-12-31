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

mod anchoring;
mod append_only;
mod chain;
mod encryption;
mod file_format;
mod gate_columns;
mod gate_identifiers;
mod gate_journal;
mod handoff_artifacts;
mod legacy_causes;
mod limits_and_paging;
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
    assert_eq!(triggers.len(), 14);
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
