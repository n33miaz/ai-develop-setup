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

fn folder_names() -> Normalize {
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    Box::new(move |folder| policy.folder_name(folder))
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
    Store::open(
        &path,
        &ControlDir::open_user_owned(folder, false).unwrap(),
        Box::new(keys),
        folder_names(),
        Duration::from_secs(10),
    )
    .unwrap()
}

fn open(folder: &Path) -> Store {
    open_with(folder, Keys::default())
}

fn policy(enabled: bool, work_folders: &[&str]) -> MemoryLayersPolicy {
    policy_with(enabled, work_folders, true)
}

fn policy_with(enabled: bool, work_folders: &[&str], drop_mentions: bool) -> MemoryLayersPolicy {
    let list: Vec<_> = work_folders.iter().map(|f| format!("'{f}'")).collect();
    let text = DEFAULT_POLICY
        .replacen("enabled = false", &format!("enabled = {enabled}"), 1)
        .replacen("directory = \"\"", "directory = \"/backup\"", 1)
        .replacen(
            "work_folders = []",
            &format!("work_folders = [{}]", list.join(", ")),
            1,
        )
        .replacen(
            "drop_mentions = true",
            &format!("drop_mentions = {drop_mentions}"),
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

/// Makes `link` lead to the folder `to`. On Windows it is a junction, which needs no privilege.
fn point(link: &Path, to: &Path) {
    #[cfg(unix)]
    {
        let _ = fs::remove_file(link);
        std::os::unix::fs::symlink(to, link).unwrap();
    }
    #[cfg(windows)]
    {
        let _ = fs::remove_dir(link);
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// Two private folders, each with a private `sub`, and a link that leads to the first one.
fn two_folders_and_a_link(folder: &Path) -> [PathBuf; 3] {
    let [first, second, link] = ["first", "second", "link"].map(|name| folder.join(name));
    for path in [&first, &second] {
        ControlDir::open_user_owned(path, true).unwrap();
        ControlDir::open_user_owned(&path.join("sub"), true).unwrap();
    }
    point(&link, &first);
    [first, second, link]
}

/// The checks and the file are of one folder, whatever the link in the way becomes.
#[test]
fn a_link_that_changes_before_the_folder_is_opened_does_not_hide_an_excluded_one() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let [first, second, link] = two_folders_and_a_link(&folder);
    let policy = policy(true, &[second.to_str().unwrap()]);
    let target = link.join("sub/out.jsonl");
    let to = second.clone();
    ads_private_dir::BEFORE_OPEN.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || point(&link, &to)));
    });
    let done = export(&store, &policy, &Filter::default(), &target, PAGE);
    assert_eq!(done, Err(ExportError::TargetExcluded));
    for path in [first, second] {
        assert!(names(&path.join("sub")).is_empty(), "{path:?}");
    }
}

/// The file is published, or removed, in the folder that was checked.
#[test]
fn a_link_that_changes_during_the_export_does_not_move_the_file() {
    for damaged in [false, true] {
        let folder = folder();
        let keys = Keys::default();
        let mut store = open_with(&folder, keys.clone());
        store.write(&many()).unwrap();
        if damaged {
            let raw = Connection::open(folder.join("memory.db")).unwrap();
            let sql = "UPDATE event SET title = zeroblob(64) WHERE id = 'e00'";
            assert_eq!(raw.execute(sql, []).unwrap(), 1);
        }
        let [first, second, link] = two_folders_and_a_link(&folder);
        let target = link.join("sub/out.jsonl");
        let (checked, to) = (first.join("sub"), second.clone());
        let act = move || {
            assert!(partial_file(&checked).is_some(), "the export is running");
            point(&link, &to);
        };
        *keys.0.lock().unwrap() = Some((60, Box::new(act)));
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert!(keys.0.lock().unwrap().is_none(), "the link changed");
        let expected: &[&str] = if damaged {
            let tampered = MemoryError::Storage(StorageError::Tampered);
            assert_eq!(done, Err(ExportError::Store(tampered)));
            &[]
        } else {
            assert_eq!(done.unwrap().events, 40);
            assert_eq!(read_back(&first.join("sub/out.jsonl")).1.len(), 40);
            &["out.jsonl"]
        };
        assert_eq!(names(&first.join("sub")), expected);
        assert!(names(&second.join("sub")).is_empty());
    }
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

/// Every form of a folder that the policy knows, for `C:\corp`, and whether it is left out.
const FOLDERS: [(&str, bool); 28] = [
    (r"C:\corp\app", true),
    ("c:/CORP", true),
    ("C:/corp/./app/.", true),
    ("/c/corp/app", true),
    ("/c/.//corp", true),
    ("/mnt/c/corp", true),
    ("/cygdrive/c/corp", true),
    (r"\\?\C:\corp", true),
    (r"\\?\UNC\server\share", true),
    ("//?/UNC/server/share", true),
    (r"\\localhost\c$\corp", true),
    (r"\\server\share", true),
    ("//server/share", true),
    (r"\\.\Volume{0}\corp", true),
    (r"\\?\Volume{0}\corp", true),
    (r"\??\UNC\server\share", true),
    ("/home/u/.tool/projects/C--corp-app", true),
    ("C--corp-app", true),
    ("/work/link/../x", true),
    ("D:/work/link/../x", true),
    ("/..", true),
    ("..", true),
    ("work/heron", true),
    ("C:/corporate", false),
    (r"\\?\C:\corporate", false),
    ("/mnt/c/corp-old", false),
    ("/m/other", false),
    ("/home/u/.tool/projects/D--corp", false),
];

#[test]
fn every_spelling_has_one_answer_with_the_recorder_on_and_off() {
    let folder = folder();
    let mut store = open(&folder);
    let id = |at: usize| format!("e{at:02}");
    let one = |(at, (name, _)): (usize, &(&str, bool))| {
        record(&id(at), &format!("s{at}"), Some(*name), at as i64)
    };
    let events: Vec<_> = FOLDERS.iter().enumerate().map(one).collect();
    store.write(&events).unwrap();
    let entries = [r"C:\corp", r"\\?\C:\corp", "//?/c:/CORP/", "/mnt/c/corp"];
    let cases = entries
        .iter()
        .flat_map(|entry| [(entry, true), (entry, false)]);
    for (case, (entry, enabled)) in cases.enumerate() {
        let policy = policy(enabled, &[entry]);
        let target = folder.join(format!("{case}.jsonl"));
        export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
        let events = read_back(&target).1;
        for (at, (name, left_out)) in FOLDERS.iter().enumerate() {
            let exported = ids(&events).contains(&id(at).as_str());
            assert_eq!(exported, !left_out, "event, {entry}, {enabled}, {name}");
            // None of these folders exists, so the others are refused for that.
            let target = Path::new(name).join("ads-export-absent/out.jsonl");
            let done = export(&store, &policy, &Filter::default(), &target, PAGE);
            let network = name.replace('\\', "/").starts_with("//");
            if target.is_absolute() && !network {
                let excluded = done == Err(ExportError::TargetExcluded);
                assert_eq!(excluded, *left_out, "target, {entry}, {enabled}, {name}");
            }
            assert!(done.is_err(), "target, {entry}, {enabled}, {name}");
        }
    }
}

/// Both have the same project, whose name resolves the `..`; the folder of each event is judged.
#[test]
fn an_event_is_judged_by_its_own_folder_and_not_only_by_its_project() {
    let folder = folder();
    let mut store = open(&folder);
    let events = [
        record("dotted", "s1", Some("/work/link/../heron"), 1),
        record("plain", "s2", Some(HERON), 2),
    ];
    store.write(&events).unwrap();
    let target = folder.join("out.jsonl");
    let policy = policy(false, &[EGRET]);
    let done = export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
    assert_eq!((done.events, done.left_out), (1, 1));
    assert_eq!(ids(&read_back(&target).1), ["plain"]);
}

/// One session has both folders of one project, and the other only the plain one.
fn export_two_folders_of_a_project(dotted_ms: i64, plain_ms: i64) {
    let folder = folder();
    let mut store = open(&folder);
    let events = [
        record("dotted", "both", Some("/work/link/../heron"), dotted_ms),
        record("plain", "both", Some(HERON), plain_ms),
        record("other", "clean", Some(HERON), 2),
    ];
    store.write(&events).unwrap();
    for enabled in [true, false] {
        let target = folder.join(format!("{enabled}.jsonl"));
        let policy = policy(enabled, &[EGRET]);
        let done = export(
            &store,
            &policy,
            &Filter::default(),
            &target,
            NonZeroU32::MIN,
        )
        .unwrap();
        assert_eq!(ids(&read_back(&target).1), ["other"]);
        assert_eq!((done.events, done.left_out), (1, 2));
    }
}

#[test]
fn a_session_is_judged_by_every_folder_when_the_dotted_one_is_newer() {
    export_two_folders_of_a_project(3, 1);
}

#[test]
fn a_session_is_judged_by_every_folder_when_the_plain_one_is_newer() {
    export_two_folders_of_a_project(1, 3);
}

/// The session shows its answer in the first page, so its other events are not read for it.
#[test]
fn a_session_is_read_only_until_its_answer_is_known() {
    let folder = folder();
    let keys = Keys::default();
    let mut store = open_with(&folder, keys.clone());
    let dotted = Some("/work/link/../heron");
    let mut events: Vec<_> = (1..=50)
        .map(|at| record(&format!("e{at}"), "long", dotted, at))
        .collect();
    events.push(record("plain", "other", Some(HERON), 0));
    store.write(&events).unwrap();
    let values_read = |session: &str| {
        const MANY: u32 = 1_000_000;
        *keys.0.lock().unwrap() = Some((MANY, Box::new(|| ())));
        let filter = Filter {
            session: Some(session.into()),
            from_ms: Some(50),
            ..Filter::default()
        };
        let target = folder.join(session);
        let done = export(&store, &policy(true, &[EGRET]), &filter, &target, PAGE).unwrap();
        assert_eq!(done.events, 0);
        MANY - keys.0.lock().unwrap().take().unwrap().0
    };
    // Three values to an event: the one that the filter selects and one page of the session.
    let judging = values_read("absent");
    assert_eq!(values_read("long") - judging, 3 * (1 + PAGE.get()));
}

/// An event without a known folder may have been in the excluded one, so its session is too.
#[test]
fn a_session_with_an_event_of_unknown_folder_is_left_out_whole() {
    let folder = folder();
    let mut store = open(&folder);
    let mut events = Vec::new();
    for (session, name) in [("dashed", Some("C--corp-app")), ("none", None)] {
        for (at, name) in [Some(HERON), name, Some(HERON)].into_iter().enumerate() {
            events.push(record(&format!("{session}{at}"), session, name, at as i64));
        }
    }
    events.push(record("other", "clean", Some(HERON), 9));
    store.write(&events).unwrap();
    let project = Filter {
        project: store.project_key(HERON),
        ..Filter::default()
    };
    for enabled in [true, false] {
        for (filter, left_out) in [(&Filter::default(), 6), (&project, 4)] {
            let target = folder.join(format!("{enabled}-{left_out}.jsonl"));
            let policy = policy(enabled, &[r"C:\corp"]);
            let done = export(&store, &policy, filter, &target, PAGE).unwrap();
            assert_eq!((done.events, done.left_out), (1, left_out));
            assert_eq!(ids(&read_back(&target).1), ["other"]);
        }
    }
    // With no listed folder there is nothing to protect.
    let target = folder.join("all.jsonl");
    let done = export(&store, &policy(false, &[]), &project, &target, PAGE).unwrap();
    assert_eq!((done.events, done.left_out), (5, 0));
}

#[test]
fn an_event_whose_text_cites_an_excluded_folder_is_left_out_alone() {
    let folder = folder();
    let mut store = open(&folder);
    let mut events: Vec<_> = (0..5)
        .map(|at| record(&format!("e{at}"), "s", Some(HERON), at))
        .collect();
    events[1].body = r"see C:\corp\app.txt".into();
    events[2].title = "list /mnt/c/corp".into();
    events[3].body = r"see C:\corporate".into();
    store.write(&events).unwrap();
    for enabled in [true, false] {
        for (drop_mentions, expected) in [
            (true, &["e4", "e3", "e0"][..]),
            (false, &["e4", "e3", "e2", "e1", "e0"][..]),
        ] {
            let target = folder.join(format!("{enabled}-{drop_mentions}.jsonl"));
            let policy = policy_with(enabled, &[r"C:\corp"], drop_mentions);
            let done = export(&store, &policy, &Filter::default(), &target, PAGE).unwrap();
            assert_eq!(ids(&read_back(&target).1), expected);
            assert_eq!(done.left_out, 5 - expected.len() as u64);
        }
    }
}

/// The place of the first line is in bytes, and these letters have more than one.
#[test]
fn a_filter_outside_ascii_keeps_the_first_line_in_its_place() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let filter = Filter {
        session: Some("sessão-é-日本語-🦩".into()),
        tool: Some("ferramenta-ç".into()),
        ..Filter::default()
    };
    let target = folder.join("out.jsonl");
    export(&store, &policy(true, &[]), &filter, &target, PAGE).unwrap();
    let lines = lines(&target);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["filter"]["session"], "sessão-é-日本語-🦩");
    assert_eq!(lines[0]["filter"]["tool"], "ferramenta-ç");
}

#[test]
fn a_long_filter_value_is_written_in_the_first_line() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let long = "x".repeat(70_000);
    let filter = Filter {
        session: Some(long.clone()),
        ..Filter::default()
    };
    let target = folder.join("out.jsonl");
    export(&store, &policy(true, &[]), &filter, &target, PAGE).unwrap();
    let lines = lines(&target);
    assert_eq!(lines.len(), 1);
    assert!(lines[0]["filter"]["session"] == *long);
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

#[test]
fn a_damaged_project_is_reported_as_tampered() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let raw = Connection::open(folder.join("memory.db")).unwrap();
    let sql = "UPDATE event SET project = x'00' WHERE id = 'e00'";
    assert_eq!(raw.execute(sql, []).unwrap(), 1);
    for work_folders in [&[][..], &[EGRET]] {
        let policy = policy(true, work_folders);
        let target = folder.join("out.jsonl");
        let done = export(&store, &policy, &Filter::default(), &target, PAGE);
        let tampered = MemoryError::Storage(StorageError::Tampered);
        assert_eq!(done, Err(ExportError::Store(tampered)));
        assert!(names(&folder).is_empty());
    }
}

fn partial_file(folder: &Path) -> Option<PathBuf> {
    let name = names(folder)
        .into_iter()
        .find(|name| name.ends_with(".tmp"))?;
    Some(folder.join(name))
}

/// The handle does not let others remove the file, as those of some backup and scan programs.
#[cfg(windows)]
#[test]
fn a_reader_of_the_temporary_file_does_not_make_it_stay_unnoticed() {
    use std::os::windows::fs::OpenOptionsExt;
    for damaged in [false, true] {
        let folder = folder();
        let keys = Keys::default();
        let mut store = open_with(&folder, keys.clone());
        store.write(&many()).unwrap();
        if damaged {
            let raw = Connection::open(folder.join("memory.db")).unwrap();
            let sql = "UPDATE event SET title = zeroblob(64) WHERE id = 'e00'";
            assert_eq!(raw.execute(sql, []).unwrap(), 1);
        }
        let reader = Arc::new(Mutex::new(None));
        let (kept, inside) = (reader.clone(), folder.clone());
        let act = move || {
            let path = partial_file(&inside).expect("the export is running");
            let opened = fs::OpenOptions::new().read(true).share_mode(3).open(path);
            *kept.lock().unwrap() = Some(opened);
        };
        *keys.0.lock().unwrap() = Some((0, Box::new(act)));
        let target = folder.join("out.jsonl");
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert!(reader.lock().unwrap().is_some(), "the reader tried");
        let stayed = partial_file(&folder).is_some();
        assert_eq!(stayed, done == Err(ExportError::FileLeft(None)), "{done:?}");
        assert_eq!(target.exists(), done.is_ok());
        assert_eq!(done.is_ok(), !damaged && !stayed);
    }
}

/// Linux answers EPERM on such a disk, which is not a refusal of the private folder.
#[cfg(unix)]
#[test]
fn a_disk_without_hard_links_is_reported_as_one() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let target = folder.join("out.jsonl");
    let run = |code| {
        let failure = std::io::Error::from_raw_os_error(code);
        ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert!(names(&folder).is_empty(), "{code}");
        done
    };
    const NOT_PERMITTED: i32 = 1;
    const ACCESS_DENIED: i32 = 13;
    let no_link = ExportError::Store(MemoryError::NoHardLink);
    assert_eq!(run(NOT_PERMITTED), Err(no_link));
    let not_private = ExportError::Store(MemoryError::NotPrivate);
    assert_eq!(run(ACCESS_DENIED), Err(not_private));
}

/// A folder in the place of the temporary file can be neither published nor removed as a file.
#[cfg(unix)]
#[test]
fn a_temporary_file_that_cannot_be_removed_is_reported() {
    let folder = folder();
    let keys = Keys::default();
    let mut store = open_with(&folder, keys.clone());
    store.write(&many()).unwrap();
    let inside = folder.clone();
    let act = move || {
        let path = partial_file(&inside).expect("the export is running");
        fs::remove_file(&path).unwrap();
        fs::create_dir(path).unwrap();
    };
    *keys.0.lock().unwrap() = Some((0, Box::new(act)));
    let target = folder.join("out.jsonl");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    assert_eq!(done, Err(ExportError::FileLeft(None)));
    assert!(partial_file(&folder).is_some() && !target.exists());
}

/// Another program may take the temporary name after the file under it was checked. What it put
/// there stays.
#[cfg(unix)]
#[test]
fn a_file_that_takes_the_temporary_name_during_the_removal_is_kept() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let inside = folder.clone();
    let act = move || {
        let path = partial_file(&inside).expect("the export is running");
        fs::remove_file(&path).unwrap();
        fs::write(path, "other").unwrap();
    };
    ads_private_dir::AFTER_CHECK.with(|next| *next.borrow_mut() = Some(Box::new(act)));
    let target = folder.join("out.jsonl");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    assert_eq!(done, Err(ExportError::FileLeft(None)));
    let kept = partial_file(&folder).expect("the other file was removed");
    assert_eq!(fs::read_to_string(kept).unwrap(), "other");
    assert!(!target.exists());
}

/// The removal renames the file first, so a failure after that leaves it under a name that only
/// the error can tell.
#[cfg(unix)]
#[test]
fn a_temporary_file_that_is_left_under_another_name_is_named() {
    // The temporary name is removed after the file has its own, or after a failed export.
    for publish_fails in [false, true] {
        let folder = folder();
        let mut store = open(&folder);
        store.write(&many()).unwrap();
        if publish_fails {
            let failure = std::io::Error::from_raw_os_error(13);
            ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        }
        let failure = std::io::ErrorKind::PermissionDenied.into();
        ads_private_dir::ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        let target = folder.join("out.jsonl");
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        let Err(error @ ExportError::FileLeft(Some(left))) = done else {
            panic!("{publish_fails}: {done:?}");
        };
        let left = left.to_string();
        assert!(folder.join(&left).is_file(), "{publish_fails}");
        assert!(error.to_string().contains(&left), "{publish_fails}");
        assert!(!target.exists(), "{publish_fails}");
    }
}

/// The cleanup that follows a failed export must not replace the name it already has.
#[cfg(unix)]
#[test]
fn a_failed_cleanup_keeps_the_name_that_was_left() {
    use ads_private_dir::{AFTER_CHECK, ASIDE_FAILURE, RENAME_FAILURE};
    fn fail_the_rename() {
        let failure = std::io::ErrorKind::PermissionDenied.into();
        RENAME_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    }
    fn at_the_next_removal(act: impl FnOnce() + 'static) {
        AFTER_CHECK.with(|next| *next.borrow_mut() = Some(Box::new(act)));
    }
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    // The temporary name is not removed; the target is set aside and stays; then the cleanup of
    // the temporary name fails again.
    fail_the_rename();
    let failure = std::io::ErrorKind::PermissionDenied.into();
    ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    at_the_next_removal(|| at_the_next_removal(|| at_the_next_removal(fail_the_rename)));
    let target = folder.join("out.jsonl");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    let Err(ExportError::FileLeft(Some(left))) = done else {
        panic!("{done:?}");
    };
    assert!(folder.join(left.to_string()).is_file());
    assert!(!target.exists());
}

/// Windows drops a final dot or space from a path, and takes some names as devices, so the file
/// would not be at the path that was given.
#[cfg(windows)]
#[test]
fn a_target_name_that_windows_reads_as_another_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    for name in ["out.jsonl.", "out.jsonl ", "nul", "NUL.jsonl", "com1"] {
        let target = folder.join(name);
        let done = export(
            &store,
            &policy(true, &[]),
            &Filter::default(),
            &target,
            PAGE,
        );
        assert_eq!(
            done,
            Err(ExportError::Store(MemoryError::InvalidPath)),
            "{name:?}"
        );
        assert!(names(&folder).is_empty(), "{name:?}");
    }
}

#[test]
fn a_target_written_as_a_folder_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let before = names(&folder);
    for end in ["/", "//", "/."] {
        let mut target = folder.join("out.jsonl").into_os_string();
        target.push(end);
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, Path::new(&target), PAGE);
        assert_eq!(done, Err(MemoryError::InvalidPath.into()), "{end}");
        assert_eq!(names(&folder), before, "{end}");
    }
}

/// Windows renames the file, so no answer of that step is about hard links.
#[cfg(windows)]
#[test]
fn a_failed_rename_is_not_reported_as_a_disk_without_hard_links() {
    const INVALID_FUNCTION: i32 = 1;
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let before = names(&folder);
    let failure = std::io::Error::from_raw_os_error(INVALID_FUNCTION);
    ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &folder.join("out.jsonl"), PAGE);
    assert!(
        matches!(done, Err(ExportError::Store(MemoryError::Storage(_)))),
        "{done:?}"
    );
    assert_eq!(names(&folder), before);
}

#[test]
fn a_target_with_the_name_of_a_journal_of_the_store_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    for suffix in ["-journal", "-wal", "-shm"] {
        let target = folder.join(format!("memory.db{suffix}"));
        let done = export(
            &store,
            &policy(true, &[]),
            &Filter::default(),
            &target,
            PAGE,
        );
        assert_eq!(
            done,
            Err(ExportError::Store(MemoryError::InvalidPath)),
            "{suffix}"
        );
    }
    drop(store);
    assert_eq!(open(&folder).count(&Filter::default()).unwrap(), 40);
    // In another folder the name means nothing.
    let other = folder.join("other");
    ControlDir::open_user_owned(&other, true).unwrap();
    let target = other.join("memory.db-journal");
    export(
        &open(&folder),
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    )
    .unwrap();
}

/// Without its suffix each name is one that no file can have.
#[test]
fn a_journal_name_of_a_file_that_cannot_exist_is_free() {
    let names: &[&str] = if cfg!(windows) {
        &["nul-wal", "com1-shm", "out.-journal", "out -wal"]
    } else {
        &[".-wal", "..-journal", ".-shm"]
    };
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    for name in names {
        let target = folder.join(name);
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert_eq!(done.map(|done| done.events), Ok(40), "{name:?}");
        assert!(target.exists(), "{name:?}");
    }
}

/// Windows keeps such a name when it is given with the prefix that turns its path rules off.
#[cfg(windows)]
#[test]
fn a_journal_name_of_a_file_that_ordinary_programs_do_not_find_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let literal = folder.canonicalize().unwrap().join("out.");
    std::fs::write(&literal, "mine").unwrap();
    for name in ["out.-journal", "OUT.-wal"] {
        let target = folder.join(name);
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert_eq!(done, Err(MemoryError::InvalidPath.into()), "{name}");
        assert!(!target.exists(), "{name}");
    }
    std::fs::remove_file(&literal).unwrap();
}

/// The store is where it was opened, whatever the link in the way becomes.
#[test]
fn a_link_that_changes_after_the_store_opens_does_not_free_the_name_of_a_journal() {
    for other_store in [false, true] {
        let folder = folder();
        let [first, second, link] = two_folders_and_a_link(&folder);
        if other_store {
            drop(open(&second.join("sub")));
        }
        let mut store = open(&link.join("sub"));
        store.write(&many()).unwrap();
        point(&link, &second);
        for suffix in ["-journal", "-wal", "-shm"] {
            let target = first.join(format!("sub/memory.db{suffix}"));
            let (policy, all) = (policy(true, &[]), Filter::default());
            let done = export(&store, &policy, &all, &target, PAGE);
            let refused = ExportError::Store(MemoryError::InvalidPath);
            assert_eq!(done, Err(refused), "{suffix} {other_store}");
        }
    }
}

/// The store goes with its folder, and another one may take the old path. Windows refuses to
/// rename a folder with open files.
#[cfg(unix)]
#[test]
fn a_store_folder_that_moves_keeps_the_names_of_its_journals() {
    let folder = folder();
    let [first, second, _] = two_folders_and_a_link(&folder);
    let mut store = open(&first.join("sub"));
    store.write(&many()).unwrap();
    let moved = folder.join("moved");
    fs::rename(&first, &moved).unwrap();
    fs::rename(&second, &first).unwrap();
    drop(open(&first.join("sub")));
    let target = moved.join("sub/memory.db-journal");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    assert_eq!(done, Err(ExportError::Store(MemoryError::InvalidPath)));
    assert!(!target.exists());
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
    // Three values to an event. The folders of 27 events are judged first; then the first page is
    // read and the last ones are not.
    *keys.0.lock().unwrap() = Some((126, Box::new(act)));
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
