//! How an event of the source becomes a record.

mod common;

use ads_adapter_memory_import::rules::{LeftOut, Rules};
use ads_adapter_memory_import::source::{ImportError, Settings, Source};
use ads_core::memory_event::MARK;
use ads_core::memory_layers::CaptureEvent;
use ads_memory::store::Record;
use common::{
    CODEX, CORP, FEBRUARY, Fixture, KEEP, NO_FOLDER, OPEN, error, left_out, policy, project,
    records, rules,
};
use std::collections::BTreeMap;
use std::num::NonZeroU32;

#[test]
fn an_event_becomes_a_record_with_ids_derived_from_the_source() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "first line", "first line\nsecond");
    fixture.event_at(2, CODEX, "post-tool-use", FEBRUARY, "shell", "ls");
    let records = records(&fixture.open(rules(&[])));
    let expected = Record {
        id: format!("import-{}00000001", "6f".repeat(12)),
        session: format!("import-{}00000001", "73".repeat(12)),
        tool: "claude".into(),
        kind: CaptureEvent::Prompt,
        time_ms: 1_769_903_999_999,
        imported: true,
        folder: Some("/dev/alpha".into()),
        title: "first line".into(),
        body: "first line\nsecond".into(),
    };
    assert!(records[0] == expected);
    assert_eq!(records[1].tool, "codex");
    assert_eq!(records[1].time_ms, 1_769_904_000_000);
    assert_eq!(records.len(), 2);
}

#[test]
fn each_kind_of_the_source_has_one_destination() {
    let mut fixture = Fixture::new();
    let known = [
        ("session-start", CaptureEvent::Start),
        ("user-prompt", CaptureEvent::Prompt),
        ("post-tool-use", CaptureEvent::Tool),
        ("stop", CaptureEvent::Stop),
        ("session-end", CaptureEvent::End),
    ];
    for (name, _) in known {
        fixture.event(OPEN, name, "", "");
    }
    let unknown = [
        "pre-tool-use",
        "pre-compact",
        "post-compaction",
        "notification",
        "other",
        "new-kind",
    ];
    for name in unknown {
        fixture.event(OPEN, name, "", "");
    }
    let source = fixture.open(rules(&[]));
    let kinds: Vec<_> = records(&source).iter().map(|record| record.kind).collect();
    assert_eq!(kinds, known.map(|(_, kind)| kind));
    let left_out = left_out(&source.plan().unwrap());
    assert_eq!(left_out, BTreeMap::from([(LeftOut::KindUnknown, 6)]));
}

#[test]
fn a_failed_tool_call_comes_in_as_a_failure() {
    let mut fixture = Fixture::new();
    let bodies = [
        ("tool_family: shell\noutcome: error\n---\nout", true),
        ("tool_family: shell\ntool_call_id: a\noutcome: error", true),
        (
            "tool_family: shell\noutcome: ok\n---\nx\noutcome: error",
            false,
        ),
        (
            "tool_family: shell\noutcome: ok\n---\nx\noutcome: error\n---\n",
            false,
        ),
        ("x\noutcome: error\n---\nout", false),
        ("x\noutcome: error", false),
    ];
    for (body, _) in bodies {
        fixture.event(OPEN, "post-tool-use", "shell", body);
    }
    fixture.event(OPEN, "user-prompt", "", bodies[0].0);
    let kinds = |rules| {
        let records = records(&fixture.open(rules));
        records.iter().map(|record| record.kind).collect::<Vec<_>>()
    };
    let mut expected: Vec<_> = bodies
        .iter()
        .map(|(_, failed)| match failed {
            true => CaptureEvent::Failure,
            false => CaptureEvent::Tool,
        })
        .collect();
    expected.push(CaptureEvent::Prompt);
    assert_eq!(kinds(rules(&[])), expected);
    let all = "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]";
    expected.retain(|kind| *kind != CaptureEvent::Failure);
    let without = all.replace("\"failure\", ", "");
    assert_eq!(kinds(rules(&[(all, &without)])), expected);
    let only = kinds(rules(&[(all, "events = [\"failure\"]")]));
    assert_eq!(only, [CaptureEvent::Failure; 2]);
}

#[test]
fn a_secret_never_comes_out() {
    let mut fixture = Fixture::new();
    let secret = "hunter2".repeat(3);
    let text = format!("password={secret}");
    fixture.event(OPEN, "user-prompt", &text, &format!("run {text} now"));
    fixture.event(NO_FOLDER, "stop", &text, &text);
    // The policy may switch redaction off for new events, not for imported ones.
    for changes in [vec![KEEP], vec![KEEP, ("redact = true", "redact = false")]] {
        let records = records(&fixture.open(rules(&changes)));
        assert_eq!(records.len(), 2);
        for record in &records {
            for text in [&record.title, &record.body] {
                assert!(!text.contains(&secret) && text.contains(MARK));
            }
        }
    }
}

#[test]
fn the_body_is_cut_and_the_text_of_the_assistant_is_optional() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", &"é".repeat(200));
    fixture.event(OPEN, "stop", "answer", "answer");
    let changes = [
        ("max_body_bytes = 16384", "max_body_bytes = 257"),
        ("assistant = true", "assistant = false"),
    ];
    let records = records(&fixture.open(rules(&changes)));
    assert_eq!(records[0].body.len(), 256);
    let answer = (records[1].title.as_str(), records[1].body.as_str());
    assert_eq!(answer, ("", ""));
}

#[test]
fn the_events_at_both_ends_of_the_rowid_range_are_read() {
    let mut fixture = Fixture::new();
    for body in ["first", "middle", "last"] {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    fixture.run(
        "UPDATE observations SET rowid = -9223372036854775808 WHERE body = 'first';
         UPDATE observations SET rowid = 9223372036854775807 WHERE body = 'last';",
    );
    for rows in [1, 500] {
        let settings = Settings {
            page_rows: NonZeroU32::new(rows).unwrap(),
            ..Settings::default()
        };
        let source = Source::open(&fixture.path, rules(&[]), &settings).unwrap();
        let plan = source.plan().unwrap();
        assert_eq!(project(&plan, "alpha").read, 3);
        let bodies: Vec<_> = records(&source).into_iter().map(|r| r.body).collect();
        assert_eq!(bodies, ["first", "middle", "last"]);
    }
}

#[test]
fn two_reads_and_any_page_size_give_the_same_answer() {
    let mut fixture = Fixture::new();
    for number in 0..25 {
        let session = [OPEN, CORP, CODEX, NO_FOLDER][number % 4];
        fixture.event(session, "user-prompt", "", &format!("event {number}"));
    }
    let whole = fixture.open(rules(&[]));
    let (plan, all) = (whole.plan().unwrap(), records(&whole));
    assert_eq!(all.len(), 13);
    assert!(records(&whole) == all && whole.plan().unwrap() == plan);
    for rows in [1, 4, 25] {
        let settings = Settings {
            page_rows: NonZeroU32::new(rows).unwrap(),
            ..Settings::default()
        };
        let paged = Source::open(&fixture.path, rules(&[]), &settings).unwrap();
        assert!(paged.plan().unwrap() == plan);
        let pages: Vec<_> = paged.records().map(Result::unwrap).collect();
        let sizes = pages.iter().map(Vec::len);
        assert!(
            sizes
                .clone()
                .all(|size| (1..=rows as usize).contains(&size))
        );
        assert!(pages.concat() == all);
    }
}

#[test]
fn names_that_show_a_folder_and_debug_carry_no_content() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "marker-title", "marker-body");
    for name in ["/dev/marker", "C:\\marker", "-corp-marker"] {
        fixture
            .connect()
            .execute("UPDATE projects SET name = ?1", [name])
            .unwrap();
        for changes in [
            vec![],
            vec![("enabled = true", "enabled = false")],
            vec![("drop_mentions = true", "drop_mentions = false")],
        ] {
            let plan = fixture.open(rules(&changes)).plan().unwrap();
            assert_eq!(plan[0].project, None);
        }
    }
    fixture.run("UPDATE projects SET name = 'marker-name'");
    let source = fixture.open(rules(&[]));
    let plan = source.plan().unwrap();
    assert_eq!(plan[0].project.as_deref(), Some("marker-name"));
    let debug = format!("{plan:?} {:?}", records(&source));
    for content in ["marker", "alpha", "/dev", "default"] {
        assert!(!debug.contains(content), "{debug}");
    }
    let invalid = policy(&[]).replace("'/corp'", "'marker'");
    assert_eq!(
        error(Rules::from_toml(&invalid)),
        ImportError::InvalidPolicy
    );
}
