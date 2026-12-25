//! Exporting the memory store to a file of JSON lines. Everything is synthetic.

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_memory::export::{DEFAULT_PAGE_EVENTS, ExportError, Exported, FORMAT, export};
use ads_memory::store::{Filter, MemoryError, Normalize, Record, Store};
use ads_private_dir::ControlDir;
use ads_storage::StorageError;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Mutex},
    time::Duration,
};

const HERON: &str = "/work/heron";
const EGRET: &str = "/work/egret";
const PAGE: NonZeroU32 = NonZeroU32::new(7).unwrap();

type Hook = Arc<Mutex<Option<(u32, Box<dyn FnOnce() + Send>)>>>;

/// Runs the hook after a number of values were decrypted, to act in the middle of an export.
#[derive(Clone, Default)]
struct Keys(Hook);

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        let mut hook = self.0.lock().unwrap();
        match hook.take() {
            Some((0, act)) => act(),
            Some((left, act)) => *hook = Some((left - 1, act)),
            None => {}
        }
        Ok(SecretKey::new(&[7; 32]))
    }
}

/// Answers for the synthetic folders, instead of a second normalization.
fn table() -> Normalize {
    Box::new(|folder| {
        let folder = folder.strip_prefix('/')?;
        Some(folder.split('/').map(str::to_owned).collect())
    })
}

/// A new private folder, with the store and the exports of one test.
fn folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("export-{}-{stamp}-{next}", std::process::id()));
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder
}

fn open_with(folder: &Path, keys: Keys) -> Store {
    let path = folder.join("memory.db");
    Store::open(&path, Box::new(keys), table(), Duration::from_secs(10)).unwrap()
}

fn open(folder: &Path) -> Store {
    open_with(folder, Keys::default())
}

fn policy(enabled: bool, work_folders: &[&str]) -> MemoryLayersPolicy {
    let list: Vec<_> = work_folders.iter().map(|f| format!("'{f}'")).collect();
    let text = DEFAULT_POLICY
        .replacen("enabled = false", &format!("enabled = {enabled}"), 1)
        .replacen("directory = \"\"", "directory = \"/backup\"", 1)
        .replacen(
            "work_folders = []",
            &format!("work_folders = [{}]", list.join(", ")),
            1,
        );
    MemoryLayersPolicy::from_toml(&text).unwrap()
}

fn record(id: &str, session: &str, folder: Option<&str>, time_ms: i64) -> Record {
    Record {
        id: id.into(),
        session: session.into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms,
        imported: false,
        folder: folder.map(str::to_owned),
        title: format!("title of {id}"),
        body: format!("body of {id}"),
    }
}

/// 40 events, several to a millisecond, so that pages end between equal times.
fn many() -> Vec<Record> {
    let kinds = [
        CaptureEvent::Start,
        CaptureEvent::Prompt,
        CaptureEvent::Tool,
        CaptureEvent::Failure,
        CaptureEvent::Stop,
        CaptureEvent::End,
    ];
    let one = |i: usize| Record {
        tool: ["tool-a", "tool-b"][i % 2].into(),
        kind: kinds[i % 6],
        imported: i.is_multiple_of(5),
        ..record(
            &format!("e{i:02}"),
            &format!("s{}", i % 3),
            [Some(HERON), Some(EGRET), None][i % 3],
            (i / 4) as i64,
        )
    };
    (0..40).map(one).collect()
}

fn lines(target: &Path) -> Vec<Value> {
    let text = fs::read_to_string(target).unwrap();
    assert!(text.ends_with('\n'));
    let parse = |line| serde_json::from_str(line).unwrap();
    text.lines().map(parse).collect()
}

fn read_back(target: &Path) -> (Value, Vec<Record>) {
    let mut lines = lines(target);
    let header = lines.remove(0);
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let event = |line: Value| Record {
        id: text(&line["id"]),
        session: text(&line["session"]),
        tool: text(&line["tool"]),
        kind: serde_json::from_value(line["kind"].clone()).unwrap(),
        time_ms: line["time_ms"].as_i64().unwrap(),
        imported: line["imported"].as_bool().unwrap(),
        folder: line["folder"].as_str().map(str::to_owned),
        title: text(&line["title"]),
        body: text(&line["body"]),
    };
    (header, lines.into_iter().map(event).collect())
}

fn ids(records: &[Record]) -> Vec<&str> {
    records.iter().map(|record| record.id.as_str()).collect()
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let name = |entry: std::io::Result<fs::DirEntry>| entry.unwrap().file_name();
    let mut names: Vec<_> = entries
        .map(|entry| name(entry).into_string().unwrap())
        .filter(|name| !name.starts_with("memory.db"))
        .collect();
    names.sort();
    names
}

#[test]
fn several_pages_are_read_back_equal_with_and_without_a_filter() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let all = Filter::default();
    let key = store.project_key(HERON);
    let filters = [
        all.clone(),
        Filter {
            session: Some("s1".into()),
            ..all.clone()
        },
        Filter {
            project: key,
            ..all.clone()
        },
        Filter {
            tool: Some("tool-b".into()),
            kind: Some(CaptureEvent::Prompt),
            ..all.clone()
        },
        Filter {
            from_ms: Some(2),
            until_ms: Some(7),
            imported: Some(false),
            ..all.clone()
        },
        Filter {
            session: Some("absent".into()),
            ..all
        },
    ];
    for (at, filter) in filters.iter().enumerate() {
        let target = folder.join(format!("{at}.jsonl"));
        let done = export(&store, &policy(true, &[]), filter, &target, PAGE).unwrap();
        let (header, events) = read_back(&target);
        let count = store.count(filter).unwrap();
        let expected = Exported {
            events: count,
            left_out: 0,
        };
        assert_eq!(done, expected);
        assert_eq!(header["events"], count);
        assert_eq!(events.len() as u64, count);
        assert!(events == store.page(filter, None, 1000).unwrap());
    }
    assert_eq!(store.count(&filters[0]).unwrap(), 40);
    assert_eq!(names(&folder).len(), filters.len(), "no other file is left");
}

#[test]
fn the_first_line_has_the_format_the_counts_the_filter_and_the_warning() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let target = folder.join("out.jsonl");
    let plain = Filter::default();
    export(&store, &policy(true, &[]), &plain, &target, PAGE).unwrap();
    let expected = json!({
        "format": FORMAT,
        "encrypted": false,
        "notice": "this file is not encrypted",
        "events": 40,
        "left_out": 0,
        "filter": {
            "session": null, "project": null, "tool": null, "kind": null,
            "from_ms": null, "until_ms": null, "imported": null,
        },
    });
    assert_eq!(lines(&target)[0], expected);
    let key = store.project_key(HERON).unwrap();
    let filter = Filter {
        session: Some("s0".into()),
        project: Some(key),
        tool: Some("tool-a".into()),
        kind: Some(CaptureEvent::Start),
        from_ms: Some(-5),
        until_ms: Some(9),
        imported: Some(true),
    };
    let target = folder.join("filtered.jsonl");
    export(&store, &policy(true, &[]), &filter, &target, PAGE).unwrap();
    let hex: String = key.0.iter().map(|byte| format!("{byte:02x}")).collect();
    let expected = json!({
        "session": "s0", "project": hex, "tool": "tool-a", "kind": "start",
        "from_ms": -5, "until_ms": 9, "imported": true,
    });
    assert_eq!(lines(&target)[0]["filter"], expected);
}

#[test]
fn difficult_text_is_one_line_and_comes_back_equal() {
    let folder = folder();
    let mut store = open(&folder);
    let controls: String = (0..0x20).map(char::from).collect();
    let bodies = [
        "ação, coração, ÀÉÎÕÜ, 日本語, 🦩".to_owned(),
        r#""quoted" and \"escaped\" and C:\temp\new"#.to_owned(),
        "one\ntwo\r\nthree\rfour\u{2028}five\u{2029}six\u{85}seven\n".to_owned(),
        format!("{controls}\u{7f}\u{feff}"),
        String::new(),
        "long ".repeat(50_000),
    ];
    let one = |(at, body): (usize, &String)| Record {
        title: body.chars().rev().collect(),
        body: body.clone(),
        ..record(&format!("e{at}"), "s", Some("/work/ação \"x\""), at as i64)
    };
    let mut events: Vec<_> = bodies.iter().enumerate().map(one).collect();
    store.write(&events).unwrap();
    let target = folder.join("out.jsonl");
    let done = export(
        &store,
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert_eq!(done.unwrap().events, events.len() as u64);
    events.reverse();
    assert!(read_back(&target).1 == events);
}

#[test]
fn an_existing_target_is_refused_and_stays_as_it_was() {
    let folder = folder();
    let store = open(&folder);
    let target = folder.join("out.jsonl");
    fs::write(&target, "mine").unwrap();
    let run = |target: &Path| {
        let (policy, filter) = (policy(true, &[]), Filter::default());
        export(&store, &policy, &filter, target, DEFAULT_PAGE_EVENTS)
    };
    assert_eq!(run(&target), Err(ExportError::TargetExists));
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    assert_eq!(names(&folder), ["out.jsonl"]);
    #[cfg(unix)]
    {
        let link = folder.join("link.jsonl");
        std::os::unix::fs::symlink(folder.join("nowhere"), &link).unwrap();
        assert_eq!(run(&link), Err(ExportError::TargetExists));
        assert_eq!(names(&folder), ["link.jsonl", "out.jsonl"]);
    }
}

#[test]
fn a_target_that_appears_during_the_export_is_not_replaced() {
    let folder = folder();
    let keys = Keys::default();
    let mut store = open_with(&folder, keys.clone());
    store.write(&many()).unwrap();
    let target = folder.join("out.jsonl");
    let other = target.clone();
    let act = Box::new(move || fs::write(other, "mine").unwrap());
    *keys.0.lock().unwrap() = Some((60, act));
    let done = export(
        &store,
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert_eq!(done, Err(ExportError::TargetExists));
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    assert_eq!(names(&folder), ["out.jsonl"]);
}

#[test]
fn a_target_in_an_excluded_folder_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let inside = folder.join("inside");
    ControlDir::open_user_owned(&inside, true).unwrap();
    for enabled in [true, false] {
        let policy = policy(enabled, &[folder.to_str().unwrap()]);
        for target in [folder.join("out.jsonl"), inside.join("out.jsonl")] {
            let done = export(&store, &policy, &Filter::default(), &target, PAGE);
            assert_eq!(done, Err(ExportError::TargetExcluded));
        }
    }
    assert_eq!(names(&folder), ["inside"]);
    assert!(names(&inside).is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_does_not_hide_an_excluded_target() {
    let folder = folder();
    let store = open(&folder);
    let real = folder.join("real");
    ControlDir::open_user_owned(&real, true).unwrap();
    ControlDir::open_user_owned(&real.join("sub"), true).unwrap();
    std::os::unix::fs::symlink(&real, folder.join("link")).unwrap();
    let policy = policy(true, &[real.to_str().unwrap()]);
    let target = folder.join("link/sub/out.jsonl");
    let done = export(&store, &policy, &Filter::default(), &target, PAGE);
    assert_eq!(done, Err(ExportError::TargetExcluded));
    assert!(names(&real.join("sub")).is_empty());
}

#[cfg(unix)]
#[test]
fn the_folder_must_be_private_and_the_file_is() {
    use std::os::unix::fs::PermissionsExt;
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let shared = folder.join("shared");
    ControlDir::open_user_owned(&shared, true).unwrap();
    let access = |mode| fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
    let target = shared.join("out.jsonl");
    let run = || {
        let (policy, filter) = (policy(true, &[]), Filter::default());
        export(&store, &policy, &filter, &target, PAGE)
    };
    for mode in [0o755, 0o770, 0o701] {
        access(mode);
        assert_eq!(run(), Err(ExportError::Store(MemoryError::NotPrivate)));
        assert!(names(&shared).is_empty(), "{mode:o}");
    }
    access(0o700);
    run().unwrap();
    let mode = fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_target_without_an_absolute_existing_folder_is_refused() {
    let folder = folder();
    let store = open(&folder);
    let run = |target: &Path| {
        let (policy, filter) = (policy(true, &[]), Filter::default());
        export(&store, &policy, &filter, target, PAGE)
    };
    for bad in [Path::new("out.jsonl"), Path::new("/")] {
        let refused = Err(ExportError::Store(MemoryError::InvalidPath));
        assert_eq!(run(bad), refused);
    }
    assert!(run(&folder.join("missing/out.jsonl")).is_err());
    assert!(names(&folder).is_empty(), "no folder is created");
}

/// The recorder may be off when the owner exports what an earlier version recorded.
#[test]
fn events_of_an_excluded_folder_are_left_out_and_counted() {
    let folder = folder();
    let mut store = open(&folder);
    let events = [
        record("open", "s1", Some(HERON), 1),
        record("exact", "s2", Some(EGRET), 2),
        record("below", "s3", Some("/work/egret/app"), 3),
        record("longer-name", "s4", Some("/work/egrets"), 4),
        record("relative", "s5", Some("work/heron"), 5),
        record("unknown", "s6", None, 6),
    ];
    store.write(&events).unwrap();
    for enabled in [true, false] {
        let target = folder.join(format!("{enabled}.jsonl"));
        let policy = policy(enabled, &[EGRET]);
        let done = export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
        let expected = Exported {
            events: 2,
            left_out: 4,
        };
        assert_eq!(done, expected);
        let (header, events) = read_back(&target);
        assert_eq!(ids(&events), ["longer-name", "open"]);
        assert_eq!(
            (&header["events"], &header["left_out"]),
            (&json!(2), &json!(4))
        );
        let text = fs::read_to_string(&target).unwrap();
        assert!(!text.contains("egret/") && !text.contains("egret\""));
    }
}

#[test]
fn other_spellings_of_an_excluded_folder_are_left_out() {
    let folder = folder();
    let mut store = open(&folder);
    let spellings = [
        r"C:\corp\app",
        "c:/CORP",
        "/c/corp/app",
        "/mnt/c/corp",
        "/cygdrive/c/corp",
        r"\\?\C:\corp",
        "C--corp-app",
    ];
    let one = |(at, folder): (usize, &&str)| {
        record(
            &format!("e{at}"),
            &format!("s{at}"),
            Some(*folder),
            at as i64,
        )
    };
    let mut events: Vec<_> = spellings.iter().enumerate().map(one).collect();
    events.push(record("kept", "kept", Some(r"C:\corporate"), 99));
    store.write(&events).unwrap();
    for enabled in [true, false] {
        let target = folder.join(format!("{enabled}.jsonl"));
        let policy = policy(enabled, &[r"C:\corp"]);
        export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
        assert_eq!(ids(&read_back(&target).1), ["kept"], "{enabled}");
    }
}

/// A session that entered an excluded folder is left out whole, also when the filter does not
/// select the event that shows it.
#[test]
fn a_session_that_entered_an_excluded_folder_is_left_out_whole() {
    let folder = folder();
    let mut store = open(&folder);
    let events = [
        record("before", "mixed", Some(HERON), 1),
        record("within", "mixed", Some(EGRET), 2),
        record("after", "mixed", Some(HERON), 3),
        record("other", "clean", Some(HERON), 4),
    ];
    store.write(&events).unwrap();
    let project = Filter {
        project: store.project_key(HERON),
        ..Filter::default()
    };
    for (name, filter, left_out) in [("all", Filter::default(), 3), ("project", project, 2)] {
        let target = folder.join(name);
        let one = NonZeroU32::MIN;
        let done = export(&store, &policy(true, &[EGRET]), &filter, &target, one).unwrap();
        assert_eq!((done.events, done.left_out), (1, left_out));
        assert_eq!(ids(&read_back(&target).1), ["other"]);
    }
}

#[test]
fn a_record_that_does_not_open_leaves_no_file() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let raw = Connection::open(folder.join("memory.db")).unwrap();
    // The oldest event, so earlier pages were already written.
    let sql = "UPDATE event SET title = zeroblob(64) WHERE id = 'e00'";
    assert_eq!(raw.execute(sql, []).unwrap(), 1);
    let target = folder.join("out.jsonl");
    let done = export(
        &store,
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    let tampered = MemoryError::Storage(StorageError::Tampered);
    assert_eq!(done, Err(ExportError::Store(tampered)));
    assert!(names(&folder).is_empty());
}

const LIMITED: &str = "ADS_MEMORY_TEST_EXPORT_LIMITED";

/// The process below runs with a limit on the size of a file, so a real write fails half way.
#[cfg(unix)]
#[test]
fn a_write_that_fails_in_the_middle_leaves_no_file() {
    let folder = folder();
    let big = |i: i64| Record {
        body: "x".repeat(64 * 1024),
        ..record(&format!("e{i:02}"), "s", Some(HERON), i)
    };
    let mut store = open(&folder);
    store.write(&(0..40).map(big).collect::<Vec<_>>()).unwrap();
    drop(store);
    // The limit is in blocks of 512 or 1024 bytes: at most 1 MiB, for 2.5 MiB of bodies.
    let script = "trap '' XFSZ; ulimit -f 1024; exec \"$0\" --exact limited_process --nocapture";
    let output = std::process::Command::new("sh")
        .args(["-c", script])
        .arg(std::env::current_exe().unwrap())
        .env(LIMITED, &folder)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("refused half way"),
        "{text}"
    );
    assert!(names(&folder).is_empty());
    // Without the limit, the same export works.
    let target = folder.join("out.jsonl");
    let done = export(
        &open(&folder),
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert_eq!(done.unwrap().events, 40);
}

/// Does nothing unless the test above starts it.
#[test]
fn limited_process() {
    let Some(folder) = std::env::var_os(LIMITED).map(PathBuf::from) else {
        return;
    };
    let target = folder.join("out.jsonl");
    let store = open(&folder);
    let done = export(
        &store,
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert!(matches!(
        done,
        Err(ExportError::Store(MemoryError::Storage(_)))
    ));
    println!("refused half way");
}

#[test]
fn another_connection_does_not_change_an_export_that_started() {
    let folder = folder();
    let keys = Keys::default();
    let mut store = open_with(&folder, keys.clone());
    store.write(&many()).unwrap();
    let before = store.page(&Filter::default(), None, 1000).unwrap();
    let other = folder.clone();
    let act = move || {
        let mut second = open(&other);
        let old = record("written-old", "s0", Some(HERON), -1);
        let new = record("written-new", "s0", Some(HERON), 1000);
        // It would also exclude the whole session, if it were seen.
        let excluded = record("written-out", "s1", Some("/work/ibis"), -2);
        assert_eq!(second.write(&[old, new, excluded]).unwrap().added, 3);
        let raw = Connection::open(other.join("memory.db")).unwrap();
        let sql = "DELETE FROM event WHERE id = 'e01'";
        assert_eq!(raw.execute(sql, []).unwrap(), 1);
    };
    // Three values to an event: the first page is read and the last ones are not.
    *keys.0.lock().unwrap() = Some((45, Box::new(act)));
    let target = folder.join("out.jsonl");
    let policy = policy(true, &["/work/ibis"]);
    let done = export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
    assert!(keys.0.lock().unwrap().is_none(), "the other one wrote");
    let known = |record: &Record| record.folder.is_some();
    let expected: Vec<_> = before.into_iter().filter(known).collect();
    let (header, events) = read_back(&target);
    assert!(events == expected);
    assert_eq!(header["events"], events.len());
    assert_eq!(done.events, events.len() as u64);
    assert_eq!(done.events + done.left_out, 40);
    // The next export sees the store as it is now.
    let target = folder.join("next.jsonl");
    let done = export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
    assert_eq!(done.events + done.left_out, 42);
}
