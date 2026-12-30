//! What an export leaves out for the excluded folders.

mod export_support;

use ads_memory::export::{ExportError, Exported, export};
use ads_memory::store::{Filter, Record};
use export_support::*;
use serde_json::json;
use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

fn ids(records: &[Record]) -> Vec<&str> {
    records.iter().map(|record| record.id.as_str()).collect()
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
