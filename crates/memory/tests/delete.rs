//! Deleting from the memory store, and reading it by its clear columns. Everything is synthetic.

use ads_core::memory_layers::{CaptureEvent, MemoryLayersPolicy};
use ads_memory::delete::Selection;
use ads_memory::store::{Filter, MemoryError, Normalize, Record, Store, Written};
use ads_private_dir::ControlDir;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const SENTINEL: &str = "heron-sentinel-phrase";
const HERON: &str = "/work/heron-sentinel-phrase";
/// The same folder, written in another way.
const HERON_AGAIN: &str = r"\Work\.\x\..\Heron-sentinel-phrase\";
const EGRET: &str = "/work/egret";
const HELPER: &str = "ADS_MEMORY_TEST_DELETE";
const NOW: i64 = 1_000_000;

struct Keys(u8);

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[self.0; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[self.0; 32]))
    }
}

/// A table of answers instead of a second normalization;
/// `the_test_table_agrees_with_the_policy` compares it with the real one.
fn table() -> Normalize {
    Box::new(|folder| {
        let name = match folder {
            HERON | HERON_AGAIN => "heron-sentinel-phrase",
            EGRET => "egret",
            _ => return None,
        };
        Some(["/", "work", name].map(str::to_owned).to_vec())
    })
}

fn database() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("delete-{}-{stamp}-{next}", std::process::id()));
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder.join("memory.db")
}

fn open(path: &Path) -> Store {
    Store::open(path, Box::new(Keys(7)), table(), Duration::from_secs(10)).unwrap()
}

fn record(id: &str, session: &str, time_ms: i64) -> Record {
    Record {
        id: id.into(),
        session: session.into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms,
        imported: false,
        folder: Some(HERON.into()),
        title: SENTINEL.into(),
        body: SENTINEL.repeat(400),
    }
}

fn session(name: &str) -> Selection {
    Selection::Session(name.into())
}

fn delete(store: &mut Store, selection: &Selection) -> u64 {
    let preview = store.preview(selection).unwrap();
    let deleted = store.delete(selection, &preview.code, NOW).unwrap();
    assert_eq!(deleted.events, preview.events);
    deleted.events
}

/// The database, its log and its shared memory, in one piece each.
fn files(path: &Path) -> Vec<Vec<u8>> {
    let read = |suffix: &&str| {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        fs::read(name).unwrap_or_default()
    };
    ["", "-wal", "-shm"].iter().map(read).collect()
}

fn on_disk(path: &Path, needle: &[u8]) -> bool {
    let holds = |bytes: &Vec<u8>| bytes.windows(needle.len()).any(|part| part == needle);
    files(path).iter().any(holds)
}

fn ids(records: &[Record]) -> Vec<&str> {
    records.iter().map(|record| record.id.as_str()).collect()
}

fn all_ids(store: &Store) -> Vec<String> {
    let page = store.page(&Filter::default(), None, 1000).unwrap();
    page.into_iter().map(|record| record.id).collect()
}

/// Ids and times of the marks, read without the store.
fn marks(path: &Path) -> Vec<(String, i64)> {
    let raw = Connection::open(path).unwrap();
    let mut query = raw.prepare("SELECT * FROM tombstone ORDER BY id").unwrap();
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    rows.unwrap().map(Result::unwrap).collect()
}

#[test]
fn deleted_content_leaves_every_file_even_encrypted() {
    let path = database();
    let mut store = open(&path);
    let events = [
        record("gone-1", "session-gone", 1),
        record("gone-2", "session-gone", 2),
        record("kept", "session-kept", 3),
    ];
    store.write(&events).unwrap();
    let raw = Connection::open(&path).unwrap();
    let sql = "SELECT folder, title, body FROM event WHERE session = 'session-gone'";
    let sealed: Vec<Vec<u8>> = {
        let mut query = raw.prepare(sql).unwrap();
        let rows = query.query_map([], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]));
        let rows: Vec<[Vec<u8>; 3]> = rows.unwrap().map(Result::unwrap).collect();
        // A body spans pages, so the start of each value is enough and always whole.
        rows.concat().iter().map(|v| v[..24].to_vec()).collect()
    };
    drop(raw);
    assert_eq!(sealed.len(), 6);
    assert!(sealed.iter().all(|value| on_disk(&path, value)));
    let selection = session("session-gone");
    let code = store.preview(&selection).unwrap().code;
    assert!(store.delete(&selection, &code, NOW).unwrap().log_truncated);
    assert!(files(&path)[1].is_empty(), "the log is empty");
    let clean = |when: &str| {
        assert!(!on_disk(&path, SENTINEL.as_bytes()), "{when}");
        assert!(!on_disk(&path, b"session-gone"), "{when}");
        assert!(!sealed.iter().any(|value| on_disk(&path, value)), "{when}");
        assert!(on_disk(&path, b"session-kept"), "{when}");
    };
    clean("while open");
    drop(store);
    clean("after closing");
}

#[test]
fn a_deleted_session_does_not_return() {
    let path = database();
    let events = [record("e1", "s1", 1), record("e2", "s1", 2)];
    let mut store = open(&path);
    store.write(&events).unwrap();
    store.write(&[record("stays", "s2", 1)]).unwrap();
    assert_eq!(delete(&mut store, &session("s1")), 2);
    let again = [
        events[0].clone(),
        events[1].clone(),
        record("stays", "s2", 1),
    ];
    let expected = Written {
        added: 0,
        repeated: 1,
        deleted_before: 2,
    };
    assert_eq!(store.write(&again).unwrap(), expected);
    drop(store);
    let mut store = open(&path);
    assert_eq!(store.write(&again).unwrap(), expected);
    assert_eq!(all_ids(&store), ["stays"]);
    let marked = [("e1".to_owned(), NOW), ("e2".to_owned(), NOW)];
    assert_eq!(marks(&path), marked);
}

#[test]
fn a_code_confirms_only_the_selection_it_was_given_for() {
    let path = database();
    let mut store = open(&path);
    store
        .write(&[record("e1", "s1", 1), record("e2", "s2", 2)])
        .unwrap();
    let code = store.preview(&session("s1")).unwrap().code;
    let period = |from_ms, until_ms| Selection::Period { from_ms, until_ms };
    // The first period holds exactly the events of the session.
    for (other, code) in [
        (period(0, 2), code.as_str()),
        (session("s2"), &code),
        (session("absent"), &code),
        (session("s1"), ""),
        (session("s1"), &code[..15]),
    ] {
        let refused = store.delete(&other, code, NOW).unwrap_err();
        assert_eq!(refused, MemoryError::CodeRefused);
    }
    store.write(&[record("e3", "s1", 3)]).unwrap();
    let refused = store.delete(&session("s1"), &code, NOW).unwrap_err();
    assert_eq!(refused, MemoryError::CodeRefused);
    assert_eq!(all_ids(&store).len(), 3);
    assert!(marks(&path).is_empty());

    // An event of another session does not change this selection.
    let preview = store.preview(&session("s1")).unwrap();
    store.write(&[record("e4", "s2", 4)]).unwrap();
    let deleted = store.delete(&session("s1"), &preview.code, NOW).unwrap();
    assert_eq!((preview.events, deleted.events), (2, 2));
}

#[test]
fn a_preview_changes_nothing_in_the_files() {
    let path = database();
    let mut store = open(&path);
    store.write(&[record("e1", "s1", 1)]).unwrap();
    // The shared memory also holds the marks of the readers, which are not data.
    let before = files(&path)[..2].to_vec();
    for selection in [
        session("s1"),
        Selection::Folder(HERON.into()),
        Selection::Period {
            from_ms: 0,
            until_ms: 9,
        },
    ] {
        let preview = store.preview(&selection).unwrap();
        assert_eq!(preview.events, 1);
        assert_eq!(preview.code, store.preview(&selection).unwrap().code);
    }
    assert_eq!(files(&path)[..2], before);
}

/// Work folder of a policy: a folder is the same as another when each is inside the other.
fn same_in_the_policy(one: &str, other: &str) -> bool {
    let inside = |folder: &str, cwd: &str| {
        let text = ads_core::memory_layers::DEFAULT_POLICY
            .replace("work_folders = []", &format!("work_folders = ['{folder}']"));
        MemoryLayersPolicy::from_toml(&text)
            .unwrap()
            .is_isolated(cwd)
    };
    inside(one, other) && inside(other, one)
}

#[test]
fn the_test_table_agrees_with_the_policy() {
    assert!(same_in_the_policy(HERON, HERON_AGAIN));
    assert!(!same_in_the_policy(HERON, EGRET));
}

#[test]
fn deleting_a_project_leaves_the_others() {
    let path = database();
    let mut store = open(&path);
    let in_folder = |id: &str, folder: Option<&str>| Record {
        folder: folder.map(Into::into),
        ..record(id, "s1", 1)
    };
    let events = [
        in_folder("heron-1", Some(HERON)),
        in_folder("heron-2", Some(HERON_AGAIN)),
        in_folder("egret-1", Some(EGRET)),
        in_folder("egret-2", Some(EGRET)),
        in_folder("none", None),
        in_folder("relative", Some("work/heron")),
    ];
    store.write(&events).unwrap();
    let heron = store.project_key(HERON).unwrap();
    assert_eq!(store.project_key(HERON_AGAIN), Some(heron));
    assert_ne!(store.project_key(EGRET), Some(heron));
    assert_eq!(store.project_key("work/heron"), None);
    // The spelling of each record is kept as it came.
    let read = store.session("s1").unwrap();
    assert_eq!(read, events);

    assert_eq!(delete(&mut store, &Selection::Project(heron)), 2);
    let left = ["relative", "none", "egret-2", "egret-1"];
    assert_eq!(all_ids(&store), left);
    assert_eq!(delete(&mut store, &Selection::Folder(EGRET.into())), 2);
    assert_eq!(all_ids(&store), left[..2]);
    let relative = Selection::Folder("work/heron".into());
    let refused = store.preview(&relative).unwrap_err();
    assert_eq!(refused, MemoryError::InvalidField("folder"));
}

#[test]
fn the_project_key_depends_on_the_memory_key() {
    let (one, two) = (database(), database());
    let other = Store::open(&two, Box::new(Keys(8)), table(), Duration::from_secs(5)).unwrap();
    assert_ne!(open(&one).project_key(HERON), other.project_key(HERON));
}

#[test]
fn a_period_includes_its_start_and_not_its_end() {
    let mut store = open(&database());
    let events = [9, 10, 19, 20].map(|time| record(&format!("e{time}"), "s1", time));
    store.write(&events).unwrap();
    let period = |from_ms, until_ms| Selection::Period { from_ms, until_ms };
    for empty in [period(5, 5), period(6, 5)] {
        let refused = store.preview(&empty).unwrap_err();
        assert_eq!(refused, MemoryError::InvalidField("period"));
    }
    assert_eq!(delete(&mut store, &period(10, 20)), 2);
    assert_eq!(all_ids(&store), ["e20", "e9"]);
}

#[test]
fn a_deletion_that_fails_in_the_middle_changes_nothing() {
    for (table, step) in [("event", "DELETE"), ("tombstone", "INSERT")] {
        let path = database();
        let mut store = open(&path);
        let events = ["e1", "e2", "e3"].map(|id| record(id, "s1", 1));
        store.write(&events).unwrap();
        let raw = Connection::open(&path).unwrap();
        let row = if step == "DELETE" { "OLD" } else { "NEW" };
        raw.execute_batch(&format!(
            "CREATE TRIGGER fail BEFORE {step} ON {table} WHEN {row}.id = 'e2'
             BEGIN SELECT RAISE(ABORT, 'heron'); END"
        ))
        .unwrap();
        let code = store.preview(&session("s1")).unwrap().code;
        let error = store.delete(&session("s1"), &code, NOW).unwrap_err();
        assert!(matches!(error, MemoryError::Storage(_)), "{error:?}");
        assert!(!format!("{error} {error:?}").contains("heron"));
        assert_eq!(store.session("s1").unwrap(), events);
        assert!(marks(&path).is_empty());
        // The same code still works once the cause is gone.
        raw.execute_batch("DROP TRIGGER fail").unwrap();
        assert_eq!(store.delete(&session("s1"), &code, NOW).unwrap().events, 3);
    }
}

#[test]
fn a_held_log_is_reported_and_can_be_truncated_later() {
    let path = database();
    let brief = Duration::from_millis(50);
    let mut store = Store::open(&path, Box::new(Keys(7)), table(), brief).unwrap();
    store.write(&[record("e1", "s1", 1)]).unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("BEGIN; SELECT count(*) FROM event;")
        .unwrap();
    let code = store.preview(&session("s1")).unwrap().code;
    let deleted = store.delete(&session("s1"), &code, NOW).unwrap();
    assert_eq!((deleted.events, deleted.log_truncated), (1, false));
    assert!(all_ids(&store).is_empty());
    raw.execute_batch("ROLLBACK").unwrap();
    assert!(store.truncate_log().unwrap());
    assert!(files(&path)[1].is_empty());
}

const SHARED: i64 = 80;

#[test]
#[ignore = "runs as a child of writing_and_deleting_at_once_leaves_no_event_unmarked"]
fn deleting_process() {
    let Ok(value) = std::env::var(HELPER) else {
        return;
    };
    let (role, path) = value.split_once('|').unwrap();
    let mut store = open(Path::new(path));
    if role == "write" {
        while store.session("ready").unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(2));
        }
        // The second pass repeats every id, also the ones deleted meanwhile.
        for index in (0..SHARED).chain(0..SHARED) {
            let event = record(&format!("e{index}"), "s1", index);
            store.write(&[event]).unwrap();
        }
        store.write(&[record("done", "s2", 1)]).unwrap();
        return;
    }
    store.write(&[record("ready", "ready", 1)]).unwrap();
    let mut deletions = 0;
    let mut last = false;
    while !last {
        // Looked at before deleting, so there is always a deletion after the last write.
        last = !store.session("s2").unwrap().is_empty();
        let preview = store.preview(&session("s1")).unwrap();
        match store.delete(&session("s1"), &preview.code, NOW) {
            Ok(deleted) => deletions += deleted.events,
            Err(error) => assert_eq!(error, MemoryError::CodeRefused),
        }
    }
    assert!(deletions > 0);
}

#[test]
fn writing_and_deleting_at_once_leaves_no_event_unmarked() {
    let path = database();
    drop(open(&path));
    let children = ["write", "delete"].map(|role| {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "deleting_process", "--ignored"])
            .env(HELPER, format!("{role}|{}", path.display()))
            .spawn()
            .unwrap()
    });
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let mut store = open(&path);
    // Each id is either stored or marked, never both and never neither.
    let stored = store.session("s1").unwrap().len();
    assert_eq!(stored + marks(&path).len(), SHARED as usize);
    for record in store.session("s1").unwrap() {
        assert!(!marks(&path).iter().any(|(id, _)| *id == record.id));
    }
    delete(&mut store, &session("s1"));
    assert_eq!(marks(&path).len(), SHARED as usize);
    assert!(store.session("s1").unwrap().is_empty());
}

#[test]
fn events_are_counted_and_listed_by_each_clear_column() {
    let mut store = open(&database());
    let events = [
        record("a", "s1", 1),
        Record {
            tool: "tool-b".into(),
            ..record("b", "s1", 2)
        },
        Record {
            kind: CaptureEvent::Failure,
            ..record("c", "s2", 3)
        },
        Record {
            imported: true,
            ..record("d", "s2", 4)
        },
        Record {
            folder: Some(EGRET.into()),
            ..record("e", "s2", 5)
        },
    ];
    store.write(&events).unwrap();
    let all = Filter::default;
    let cases = [
        (all(), "edcba"),
        (
            Filter {
                session: Some("s1".into()),
                ..all()
            },
            "ba",
        ),
        (
            Filter {
                project: store.project_key(EGRET),
                ..all()
            },
            "e",
        ),
        (
            Filter {
                tool: Some("tool-b".into()),
                ..all()
            },
            "b",
        ),
        (
            Filter {
                kind: Some(CaptureEvent::Failure),
                ..all()
            },
            "c",
        ),
        (
            Filter {
                imported: Some(true),
                ..all()
            },
            "d",
        ),
        (
            Filter {
                from_ms: Some(2),
                until_ms: Some(4),
                ..all()
            },
            "cb",
        ),
        (
            Filter {
                session: Some("s2".into()),
                imported: Some(false),
                until_ms: Some(5),
                ..all()
            },
            "c",
        ),
    ];
    for (filter, expected) in cases {
        let page = store.page(&filter, None, 10).unwrap();
        assert_eq!(ids(&page).concat(), expected);
        assert_eq!(store.count(&filter).unwrap(), expected.len() as u64);
    }
    assert_eq!(store.page(&all(), None, 1).unwrap(), events[4..]);
}

#[test]
fn pages_follow_each_other_without_gaps_or_repeats() {
    let mut store = open(&database());
    // Three events share each time, so the id decides inside a page and between pages.
    let events: Vec<_> = (0..20)
        .map(|index| record(&format!("e{index:02}"), "s1", index / 3))
        .collect();
    store.write(&events).unwrap();
    let mut seen: Vec<Record> = Vec::new();
    while seen.len() <= events.len() {
        let after = seen.last().map(|last| (last.time_ms, last.id.as_str()));
        let page = store.page(&Filter::default(), after, 7).unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 7);
        seen.extend(page);
    }
    seen.reverse();
    assert_eq!(seen, events);
    assert!(store.page(&Filter::default(), None, 0).unwrap().is_empty());
}

#[test]
fn errors_and_debug_output_carry_no_content() {
    let mut store = open(&database());
    store.write(&[record("e1", "heron-session", 1)]).unwrap();
    let selection = session("heron-session");
    let refused = store.delete(&selection, "heron-code", NOW).unwrap_err();
    let folder = Selection::Folder("heron/relative".into());
    let invalid = store.preview(&folder).unwrap_err();
    let filter = Filter {
        session: Some("heron-session".into()),
        ..Filter::default()
    };
    let key = store.project_key(HERON).unwrap();
    let text = format!("{refused} {refused:?} {invalid} {invalid:?} {selection:?} {filter:?}");
    assert!(!text.contains("heron"), "{text}");
    assert_eq!(format!("{key:?}"), "ProjectKey { .. }");
}
