//! The memory store as a caller sees it. Every folder, key and text here is synthetic.

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_memory::schema::{APPLICATION_ID, SCHEMA_VERSION};
use ads_memory::store::{MemoryError, Normalize, Record, Store, Written, default_path};
use ads_private_dir::ControlDir;
use ads_storage::StorageError;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use rusqlite::Connection;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const FOLDER: &str = "/work/heron-folder-sentinel";
const TITLE: &str = "heron title sentinel";
const BODY: &str = "heron body sentinel";
const HELPER: &str = "ADS_MEMORY_TEST_WRITER";

struct Keys(&'static str, [u8; 32]);

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new(self.0)?, SecretKey::new(&self.1)))
    }
    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        if id.as_str() == self.0 {
            Ok(SecretKey::new(&self.1))
        } else {
            Err(CipherError::KeyUnavailable)
        }
    }
}

fn keys(byte: u8) -> Box<Keys> {
    Box::new(Keys("memory-1", [byte; 32]))
}

/// A new private folder below the test folder of the build.
fn private_folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("memory-{}-{stamp}-{next}", std::process::id()));
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder
}

fn database() -> PathBuf {
    private_folder().join("memory.db")
}

fn folder_names() -> Normalize {
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    Box::new(move |folder| policy.folder_name(folder))
}

const PATIENT: Duration = Duration::from_secs(5);

/// The private folder of the program, apart from the folder of the store.
fn home() -> ControlDir {
    ControlDir::open_user_owned(&private_folder(), false).unwrap()
}

fn open_with(path: &Path, key: u8) -> Result<Store, MemoryError> {
    Store::open(path, &home(), keys(key), folder_names(), PATIENT)
}

fn open(path: &Path) -> Store {
    open_with(path, 7).unwrap()
}

fn record(id: &str, session: &str, time_ms: i64) -> Record {
    Record {
        id: id.into(),
        session: session.into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms,
        imported: false,
        folder: Some(FOLDER.into()),
        title: TITLE.into(),
        body: BODY.into(),
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

/// Whether `needle` is in the database, its log or its shared memory.
fn on_disk(path: &Path, needle: &[u8]) -> bool {
    ["", "-wal", "-shm", "-journal"].iter().any(|suffix| {
        fs::read(sibling(path, suffix))
            .is_ok_and(|bytes| bytes.windows(needle.len()).any(|part| part == needle))
    })
}

#[test]
fn close_and_reopen_reads_the_same_data() {
    let path = database();
    let written = [
        record("e1", "s1", 10),
        Record {
            kind: CaptureEvent::Failure,
            imported: true,
            folder: None,
            title: String::new(),
            body: "açaí 🫐\0".into(),
            ..record("e2", "s1", 20)
        },
        record("other", "s2", 15),
    ];
    let mut store = open(&path);
    assert_eq!(store.write(&written).unwrap().added, 3);
    drop(store);

    let store = open(&path);
    let read = store.session("s1").unwrap();
    assert_eq!(read, written[..2]);
    assert!(store.session("absent").unwrap().is_empty());
}

#[test]
fn the_file_is_ours_in_write_ahead_mode_and_versioned() {
    let path = database();
    let _store = open(&path);
    let raw = Connection::open(&path).unwrap();
    let pragma = |name: &str| -> i64 { raw.pragma_query_value(None, name, |r| r.get(0)).unwrap() };
    assert_eq!(pragma("application_id"), APPLICATION_ID);
    assert_eq!(pragma("user_version"), SCHEMA_VERSION);
    let mode: String = raw
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[test]
fn a_wrong_key_is_refused_and_the_file_stays_unchanged() {
    let path = database();
    open(&path).write(&[record("e1", "s1", 1)]).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(open_with(&path, 8).unwrap_err(), MemoryError::WrongKey);
    let renamed = Box::new(Keys("memory-2", [7; 32]));
    assert_eq!(
        Store::open(&path, &home(), renamed, folder_names(), PATIENT).unwrap_err(),
        MemoryError::Storage(StorageError::KeyUnavailable)
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(open(&path).session("s1").unwrap().len(), 1);
}

#[test]
fn content_never_reaches_the_disk_in_clear() {
    let path = database();
    let mut store = open(&path);
    store
        .write(&[record("e1", "s1", 1), record("e2", "s2", 2)])
        .unwrap();
    let clean = |when: &str| {
        for text in ["heron-folder-sentinel", TITLE, BODY] {
            assert!(!on_disk(&path, text.as_bytes()), "{text} {when}");
            let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(!on_disk(&path, &wide), "{text} {when}, as UTF-16");
        }
    };
    assert!(on_disk(&path, b"tool-a"), "the scan sees clear columns");
    clean("while open");
    drop(store);
    clean("after closing");
}

#[test]
fn a_value_moved_to_another_row_or_column_does_not_open() {
    for change in [
        "UPDATE event SET body = (SELECT body FROM event WHERE id = 'e2') WHERE id = 'e1'",
        "UPDATE event SET title = body WHERE id = 'e1'",
        "UPDATE event SET origin = 'imported' WHERE id = 'e1'",
        "UPDATE event SET kind = 'heron' WHERE id = 'e1'",
        "UPDATE event SET project = zeroblob(32) WHERE id = 'e1'",
        "UPDATE event SET project = NULL WHERE id = 'e1'",
        "UPDATE event SET project = x'00' WHERE id = 'e1'",
        "UPDATE event SET size = size + 1 WHERE id = 'e1'",
    ] {
        let path = database();
        open(&path)
            // The first two differ only in the id.
            .write(&[
                record("e1", "s1", 1),
                record("e2", "s1", 1),
                record("e3", "s2", 1),
            ])
            .unwrap();
        let raw = Connection::open(&path).unwrap();
        assert_eq!(raw.execute(change, []).unwrap(), 1);
        drop(raw);
        let store = open(&path);
        assert_eq!(
            store.session("s1").unwrap_err(),
            MemoryError::Storage(StorageError::Tampered)
        );
        assert_eq!(store.session("s2").unwrap().len(), 1);
    }
}

#[test]
fn writing_the_same_id_again_changes_nothing() {
    let path = database();
    let mut store = open(&path);
    store.write(&[record("e1", "s1", 1)]).unwrap();
    let again = Record {
        body: "another text".into(),
        ..record("e1", "s9", 5)
    };
    let expected = Written {
        repeated: 1,
        ..Written::default()
    };
    assert_eq!(store.write(&[again]).unwrap(), expected);
    assert_eq!(store.session("s1").unwrap()[0].body, BODY);
    assert!(store.session("s9").unwrap().is_empty());
}

#[test]
#[ignore = "runs as a child of two_processes_writing_at_once_lose_nothing"]
fn writer_process() {
    let Ok(value) = std::env::var(HELPER) else {
        return;
    };
    let (name, path) = value.split_once('|').unwrap();
    // Both processes create the same files, one after the other.
    for index in 0..40 {
        drop(open(&sibling(Path::new(path), &format!("-new-{index}"))));
    }
    let mut store = open(Path::new(path));
    for index in 0..60 {
        let event = record(&format!("{name}-{index}"), name, index);
        let shared = record(&format!("shared-{index}"), "shared", index);
        store.write(&[event, shared]).unwrap();
    }
}

#[test]
fn two_processes_writing_at_once_lose_nothing() {
    let path = database();
    let children: Vec<_> = ["left", "right"]
        .iter()
        .map(|name| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "writer_process", "--ignored"])
                .env(HELPER, format!("{name}|{}", path.display()))
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let store = open(&path);
    for name in ["left", "right", "shared"] {
        assert_eq!(store.session(name).unwrap().len(), 60, "{name}");
    }
}

#[test]
fn stores_opened_at_once_in_one_process_lose_nothing() {
    let path = database();
    std::thread::scope(|scope| {
        for name in ["a", "b", "c", "d"] {
            let path = &path;
            scope.spawn(move || {
                for index in 0..15 {
                    let event = record(&format!("{name}-{index}"), "s1", index);
                    assert_eq!(open(path).write(&[event]).unwrap().added, 1);
                }
            });
        }
    });
    assert_eq!(open(&path).session("s1").unwrap().len(), 60);
}

#[test]
fn a_locked_file_reports_busy_after_the_timeout() {
    let path = database();
    let mut store = Store::open(
        &path,
        &home(),
        keys(7),
        folder_names(),
        Duration::from_millis(50),
    )
    .unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = std::time::Instant::now();
    let refused = store.write(&[record("e1", "s1", 1)]).unwrap_err();
    assert_eq!(refused, MemoryError::Storage(StorageError::Busy));
    let waited = start.elapsed().as_millis();
    assert!((40..4000).contains(&waited), "{waited} ms");
    raw.execute_batch("ROLLBACK").unwrap();
    assert_eq!(store.write(&[record("e1", "s1", 1)]).unwrap().added, 1);
}

#[test]
fn two_users_never_see_each_others_data() {
    let (first, second) = (database(), database());
    let mut one = open_with(&first, 1).unwrap();
    let mut two = open_with(&second, 2).unwrap();
    one.write(&[record("e1", "s1", 1)]).unwrap();
    two.write(&[record("e2", "s2", 1)]).unwrap();
    assert!(one.session("s2").unwrap().is_empty());
    assert!(two.session("s1").unwrap().is_empty());
    drop((one, two));
    assert_eq!(open_with(&first, 2).unwrap_err(), MemoryError::WrongKey);
    assert_eq!(open_with(&second, 1).unwrap_err(), MemoryError::WrongKey);
}

#[test]
fn a_newer_schema_is_refused_with_a_clear_message_and_never_changed() {
    let path = database();
    drop(open(&path));
    let raw = Connection::open(&path).unwrap();
    raw.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(raw);
    let before = fs::read(&path).unwrap();
    let error = open_with(&path, 7).unwrap_err();
    let expected = MemoryError::SchemaTooNew {
        found: SCHEMA_VERSION + 1,
        supported: SCHEMA_VERSION,
    };
    assert_eq!(error, expected);
    assert!(error.to_string().contains("update the program"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn files_of_something_else_are_refused_and_stay_unchanged() {
    let foreign = database();
    // Created private by the store, then replaced by an unrelated database.
    drop(open(&foreign));
    fs::write(&foreign, b"").unwrap();
    let raw = Connection::open(&foreign).unwrap();
    raw.execute_batch("CREATE TABLE notes (text)").unwrap();
    drop(raw);

    let garbage = database();
    drop(open(&garbage));
    fs::write(&garbage, "not a database ".repeat(100)).unwrap();

    for path in [foreign, garbage] {
        let before = fs::read(&path).unwrap();
        assert_eq!(
            open_with(&path, 7).unwrap_err(),
            MemoryError::NotAMemoryFile
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn network_and_relative_paths_are_refused() {
    for path in ["//server/share/memory.db", r"\\server\share\memory.db"] {
        let refused = open_with(Path::new(path), 7).unwrap_err();
        assert_eq!(refused, MemoryError::NetworkPath);
    }
    for path in ["memory.db", "folder/memory.db", ""] {
        let refused = open_with(Path::new(path), 7).unwrap_err();
        assert_eq!(refused, MemoryError::InvalidPath);
    }
}

/// SQLite would open another file than the one that was checked.
#[cfg(windows)]
#[test]
fn a_name_that_windows_reads_as_another_is_refused() {
    for name in ["memory.db.", "memory.db ", "nul", "NUL.db", "com1"] {
        let folder = private_folder();
        let refused = open_with(&folder.join(name), 7).map(drop);
        assert_eq!(refused, Err(MemoryError::InvalidPath), "{name:?}");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "{name:?}");
    }
    drop(open(&private_folder().join("memory .db")));
}

#[test]
fn a_folder_or_file_that_is_not_private_is_refused() {
    // A folder made without a private access list, as any program would.
    let shared = private_folder().join("shared");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o750)).unwrap();
        let path = database();
        drop(open(&path));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(open_with(&path, 7).unwrap_err(), MemoryError::NotPrivate);
        let link = private_folder().join("memory.db");
        std::os::unix::fs::symlink(database(), &link).unwrap();
        assert_eq!(open_with(&link, 7).unwrap_err(), MemoryError::NotPrivate);
    }
    #[cfg(windows)]
    {
        fs::create_dir(&shared).unwrap();
        // S-1-1-0 is every account of the machine.
        let changed = Command::new("icacls")
            .arg(&shared)
            .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
            .output()
            .unwrap();
        assert!(changed.status.success());
    }
    let path = shared.join("memory.db");
    assert_eq!(open_with(&path, 7).unwrap_err(), MemoryError::NotPrivate);
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn every_file_of_the_store_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let path = database();
    let mut store = open(&path);
    store.write(&[record("e1", "s1", 1)]).unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let mode = fs::metadata(sibling(&path, suffix))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{suffix}");
    }
}

#[test]
fn invalid_records_are_refused_whole() {
    let mut store = open(&database());
    let with_space = Record {
        tool: "two words".into(),
        ..record("e2", "s1", 1)
    };
    let cases = [
        (record("", "s1", 1), "id"),
        (record("e2", &"s".repeat(129), 1), "session"),
        (with_space, "tool"),
    ];
    for (invalid, field) in cases {
        let refused = store.write(&[record("e1", "s1", 1), invalid]).unwrap_err();
        assert_eq!(refused, MemoryError::InvalidField(field));
    }
    assert!(store.session("s1").unwrap().is_empty());
}

#[test]
fn errors_and_debug_output_carry_no_content() {
    let path = database();
    let mut store = open(&path);
    let event = record("e1", "s1", 1);
    store.write(std::slice::from_ref(&event)).unwrap();
    let refused = store.write(&[record("heron id", "s1", 1)]).unwrap_err();
    let read = store.session("s1").unwrap();
    let text = format!("{refused} {refused:?} {event:?} {read:?} {store:?}");
    assert!(!text.contains("heron"), "{text}");
    drop(store);
    let error = open_with(&path, 8).unwrap_err();
    let text = format!("{error} {error:?}");
    assert!(!text.contains("memory.db") && !text.contains("memory-1"));
}

#[test]
fn the_default_file_is_in_the_private_folder_of_the_user() {
    let base = private_folder();
    let variable = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "XDG_DATA_HOME"
    };
    let path = default_path(|name| (name == variable).then(|| base.clone().into())).unwrap();
    assert_eq!(path, base.join("ads").join("memory.db"));
    drop(open(&path));
    ControlDir::open_user_owned(&base.join("ads"), false).unwrap();
    for value in [None, Some("relative")] {
        let refused = default_path(|_| value.map(Into::into)).unwrap_err();
        assert_eq!(refused, MemoryError::InvalidPath);
    }
}

#[test]
fn an_origin_without_a_name_does_not_open() {
    for origin in ["heron", "", "Recorded"] {
        let path = database();
        open(&path).write(&[record("e1", "s1", 1)]).unwrap();
        let raw = Connection::open(&path).unwrap();
        let sql = "UPDATE event SET origin = ?1";
        assert_eq!(raw.execute(sql, [origin]).unwrap(), 1);
        drop(raw);
        assert_eq!(
            open(&path).session("s1").unwrap_err(),
            MemoryError::Storage(StorageError::Tampered),
            "{origin:?}"
        );
    }
}

/// Every file of the folder, with its bytes.
fn folder_of(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let entries = fs::read_dir(path.parent().unwrap()).unwrap();
    entries
        .map(|entry| entry.unwrap().path())
        .map(|path| (path.clone(), fs::read(&path).unwrap()))
        .collect()
}

/// Puts files with these suffixes in a new folder, private like the ones of the store.
fn plant(files: &[(&str, &[u8])]) -> PathBuf {
    let path = database();
    for (suffix, bytes) in files {
        let file = sibling(&path, suffix);
        fs::write(&file, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    path
}

fn assert_refused_untouched(what: &str, path: &Path) {
    let before = folder_of(path);
    let refused = Store::open(
        path,
        &home(),
        keys(7),
        folder_names(),
        Duration::from_millis(50),
    );
    assert_eq!(refused.unwrap_err(), MemoryError::NotAMemoryFile, "{what}");
    assert!(folder_of(path) == before, "{what}: the folder changed");
}

/// The database and the log of another program that stopped before its first checkpoint.
fn foreign_log() -> [Vec<u8>; 2] {
    let path = database();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "PRAGMA journal_mode = WAL; CREATE TABLE notes (text); INSERT INTO notes VALUES ('a');",
    )
    .unwrap();
    ["", "-wal"].map(|suffix| fs::read(sibling(&path, suffix)).unwrap())
}

/// The database and the journal of another program that stopped in the middle of a transaction.
fn foreign_journal() -> [Vec<u8>; 2] {
    let path = database();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "PRAGMA cache_size = 1;
         CREATE TABLE notes (text);
         WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50)
         INSERT INTO notes SELECT hex(zeroblob(1000)) FROM n;
         BEGIN EXCLUSIVE;
         UPDATE notes SET text = replace(text, '0', '1');",
    )
    .unwrap();
    ["", "-journal"].map(|suffix| fs::read(sibling(&path, suffix)).unwrap())
}

#[test]
fn another_program_with_a_pending_journal_is_refused_untouched() {
    let [main, journal] = foreign_journal();
    let path = plant(&[("", &main), ("-journal", &journal)]);
    assert_refused_untouched("a pending journal", &path);
    // The copy is one that SQLite itself would change.
    let raw = Connection::open(&path).unwrap();
    raw.query_row("SELECT count(*) FROM notes", [], |_| Ok(()))
        .unwrap();
    assert!(!sibling(&path, "-journal").exists());
    assert_ne!(fs::read(&path).unwrap(), main);
}

#[test]
fn another_program_with_only_a_log_is_refused_untouched() {
    let [main, log] = foreign_log();
    let path = plant(&[("", &main), ("-wal", &log)]);
    assert_refused_untouched("all in the log", &path);
}

#[test]
fn leftovers_that_sqlite_would_replay_or_delete_are_refused_untouched() {
    let path = database();
    open(&path).write(&[record("e1", "s1", 1)]).unwrap();
    let ours = fs::read(&path).unwrap();
    let [_, log] = foreign_log();
    let [_, journal] = foreign_journal();
    for (what, files) in [
        ("a log alone", &[("-wal", &log[..])][..]),
        ("an empty file and a log", &[("", b""), ("-wal", &log)]),
        ("a journal alone", &[("-journal", &journal)]),
        (
            "an empty file and a journal",
            &[("", b""), ("-journal", &journal)],
        ),
        (
            "our file and a journal",
            &[("", &ours), ("-journal", &journal)],
        ),
        ("our file and a foreign log", &[("", &ours), ("-wal", &log)]),
        (
            "our file and an unreadable log",
            &[("", &ours), ("-wal", &[1; 64])],
        ),
    ] {
        assert_refused_untouched(what, &plant(files));
    }
}

#[test]
#[ignore = "runs as a child of a_store_killed_before_its_first_checkpoint_opens"]
fn killed_process() {
    if let Ok(path) = std::env::var(HELPER) {
        let mut store = open(Path::new(&path));
        store.write(&[record("e1", "s1", 1)]).unwrap();
        std::process::abort();
    }
}

#[test]
fn a_store_killed_before_its_first_checkpoint_opens() {
    let path = database();
    let killed = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "killed_process", "--ignored"])
        .env(HELPER, &path)
        .output()
        .unwrap();
    assert!(!killed.status.success());
    let main = fs::read(&path).unwrap();
    assert_eq!(main[68..72], [0; 4], "the mark is only in the log");
    assert!(fs::metadata(sibling(&path, "-wal")).unwrap().len() > 0);
    assert_eq!(open(&path).session("s1").unwrap().len(), 1);
}

#[test]
fn a_journal_of_another_creator_is_waited_for() {
    let path = plant(&[("", b""), ("-journal", b"")]);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            fs::remove_file(sibling(&path, "-journal")).unwrap();
        });
        let start = std::time::Instant::now();
        drop(open(&path));
        assert!(start.elapsed() >= Duration::from_millis(90));
    });
}

/// The store is busy while `held` lives, and opens when it goes away within the time to retry.
#[cfg(windows)]
fn assert_waited_for(what: &str, path: &Path, held: fs::File) {
    let refused = Store::open(
        path,
        &home(),
        keys(7),
        folder_names(),
        Duration::from_millis(50),
    );
    let busy = MemoryError::Storage(StorageError::Busy);
    assert_eq!(refused.unwrap_err(), busy, "{what}");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        let opened = open_with(path, 7);
        assert!(opened.is_ok(), "{what}: {opened:?}");
    });
}

#[cfg(windows)]
#[test]
fn a_file_held_without_sharing_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    for suffix in ["", "-wal"] {
        let path = database();
        drop(open(&path));
        let file = sibling(&path, suffix);
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).share_mode(0);
        assert_waited_for(suffix, &path, options.open(file).unwrap());
    }
}

#[cfg(windows)]
#[test]
fn a_file_locked_by_another_handle_is_waited_for() {
    let path = database();
    drop(open(&path));
    let held = fs::File::open(&path).unwrap();
    held.lock().unwrap();
    assert_waited_for("locked", &path, held);
}

#[cfg(windows)]
#[test]
fn a_file_with_a_pending_deletion_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    for suffix in ["", "-wal", "-journal"] {
        let path = plant(&[(suffix, b"")]);
        let file = sibling(&path, suffix);
        let held = fs::File::open(&file).unwrap();
        let mut options = fs::OpenOptions::new();
        options.access_mode(DELETE).custom_flags(DELETE_ON_CLOSE);
        // The file goes away only when `held`, the last handle to it, is closed.
        drop(options.open(&file).unwrap());
        assert_waited_for(suffix, &path, held);
    }
}

#[cfg(windows)]
#[test]
fn a_folder_held_by_another_handle_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let path = database();
    drop(open(&path));
    let mut options = fs::OpenOptions::new();
    options.access_mode(DELETE).custom_flags(BACKUP_SEMANTICS);
    let held = options.open(path.parent().unwrap()).unwrap();
    assert_waited_for("folder", &path, held);
}

/// Whether this process has a lock on the file, as SQLite takes them. Asks each open file for its
/// own locks: `/proc/locks` comes in parts, and skips a held one when others go away in between.
#[cfg(target_os = "linux")]
fn is_locked(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let file = format!(":{} ", fs::metadata(path).unwrap().ino());
    fs::read_dir("/proc/self/fdinfo").unwrap().any(|open| {
        // Other tests close their files meanwhile.
        let info = fs::read_to_string(open.unwrap().path()).unwrap_or_default();
        info.lines().any(|line| {
            line.starts_with("lock:") && line.contains(" POSIX ") && line.contains(&file)
        })
    })
}

#[cfg(target_os = "linux")]
#[test]
fn opening_twice_keeps_the_locks_of_the_first() {
    let path = database();
    let _first = open(&path);
    assert!(is_locked(&path), "the first store holds the file");
    drop(open(&path));
    assert!(is_locked(&path), "after the second one");
    drop(fs::File::open(&path).unwrap());
    assert!(!is_locked(&path), "closing any handle releases them");
}

#[cfg(target_os = "linux")]
#[test]
fn a_held_lock_is_seen_while_others_are_released() {
    const THREADS: usize = 4;
    let ready = std::sync::Barrier::new(THREADS);
    let look = || {
        let path = database();
        let _store = open(&path);
        let others: Vec<_> = (0..32)
            .map(|index| fs::File::create(sibling(&path, &format!("-{index}"))).unwrap())
            .collect();
        ready.wait();
        let missed = (0..200).filter(|_| {
            others.iter().for_each(|other| other.lock().unwrap());
            others.iter().for_each(|other| other.unlock().unwrap());
            !is_locked(&path)
        });
        missed.count()
    };
    let missed: usize = std::thread::scope(|scope| {
        let looks: Vec<_> = (0..THREADS).map(|_| scope.spawn(look)).collect();
        looks.into_iter().map(|look| look.join().unwrap()).sum()
    });
    assert_eq!(missed, 0, "a held lock was not seen");
}

#[test]
fn damage_found_after_opening_is_reported_as_damage() {
    let path = database();
    let mut store = open(&path);
    let events: Vec<_> = (0..200)
        .map(|index| record(&format!("e{index}"), "s1", index))
        .collect();
    store.write(&events).unwrap();
    drop(store);
    // Every page after the first two, so that the file still opens.
    let mut bytes = fs::read(&path).unwrap();
    bytes[2 * 4096..].fill(0xff);
    fs::write(&path, bytes).unwrap();
    let store = open(&path);
    assert_eq!(
        store.session("s1").unwrap_err(),
        MemoryError::Storage(StorageError::Corrupt)
    );
}

#[test]
fn a_store_that_has_to_exist_is_never_created() {
    let existing =
        |path: &Path| Store::open_existing(path, &home(), keys(7), folder_names(), PATIENT);
    let folder = private_folder();
    let path = folder.join("memory.db");
    assert_eq!(existing(&path).unwrap_err(), MemoryError::NoStore);
    let missing = folder.join("missing");
    let refused = existing(&missing.join("memory.db"));
    assert_eq!(refused.unwrap_err(), MemoryError::NoStore);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

    let held = ControlDir::open_user_owned(&folder, false).unwrap();
    drop(held.lock_file("memory.db").unwrap());
    assert_eq!(existing(&path).unwrap_err(), MemoryError::NoStore);
    assert_eq!(path.metadata().unwrap().len(), 0);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);

    drop(open(&path));
    existing(&path).unwrap();
}

/// SQLite would take such a store for its own file beside `live.db`, and drop what is in it.
#[test]
fn a_store_does_not_take_the_name_of_a_file_of_another() {
    let folder = private_folder();
    let live = folder.join("live.db");
    drop(open(&live));
    for suffix in ["-journal", "-wal", "-shm"] {
        let path = folder.join(format!("live.db{suffix}"));
        for open in [Store::open, Store::open_existing] {
            let opened = open(&path, &home(), keys(7), folder_names(), PATIENT);
            assert_eq!(opened.err(), Some(MemoryError::ManagedName), "{suffix}");
            assert!(!path.exists(), "{suffix}");
        }
        open(&live).write(&[record(suffix, "s1", 1)]).unwrap();
    }
}
