//! What the exported file of JSON lines holds. Everything is synthetic.

mod export_support;

use ads_core::memory_layers::CaptureEvent;
use ads_memory::export::{ExportError, Exported, FORMAT, export};
use ads_memory::store::{Filter, MemoryError, Record};
use ads_storage::StorageError;
use export_support::*;
use rusqlite::Connection;
use serde_json::json;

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
