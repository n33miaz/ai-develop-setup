//! What the plan counts and why an event is left out.

mod common;

use ads_adapter_memory_import::rules::{LeftOut, Rules};
use ads_core::memory_layers::DEFAULT_POLICY;
use common::{
    CODEX, CORP, ELSEWHERE, FEBRUARY, Fixture, JANUARY, NO_FOLDER, OPEN, left_out, project,
    records, rules,
};
use std::collections::BTreeMap;

#[test]
fn the_plan_counts_by_project_tool_and_month() {
    let mut fixture = Fixture::new();
    fixture.event_at(1, OPEN, "user-prompt", JANUARY, "", "a");
    fixture.event_at(1, OPEN, "user-prompt", FEBRUARY, "", "b");
    fixture.event_at(1, OPEN, "stop", FEBRUARY, "", "c");
    fixture.event_at(1, CODEX, "stop", FEBRUARY, "", "d");
    fixture.event_at(1, OPEN, "other", FEBRUARY, "", "e");
    fixture.event_at(2, CODEX, "stop", JANUARY, "", "f");
    let plan = fixture.open(rules(&[])).plan().unwrap();
    let key = |tool: &str, month: &str| (tool.to_owned(), month.to_owned());
    let alpha = project(&plan, "alpha");
    assert_eq!(alpha.workspace.as_deref(), Some("default"));
    assert_eq!(alpha.read, 5);
    let incoming = [
        (key("claude", "2026-01"), 1),
        (key("claude", "2026-02"), 2),
        (key("codex", "2026-02"), 1),
    ];
    assert_eq!(alpha.incoming, BTreeMap::from(incoming));
    assert_eq!(alpha.left_out, BTreeMap::from([(LeftOut::KindUnknown, 1)]));
    let beta = project(&plan, "beta");
    assert_eq!((beta.read, beta.incoming_total()), (1, 1));
    assert_eq!(plan.len(), 2);
}

#[test]
fn each_reason_for_leaving_out_is_counted() {
    let mut fixture = Fixture::new();
    let mut expected = BTreeMap::new();
    let mut add = |reason, count: u64, event: &mut dyn FnMut()| {
        (0..count).for_each(|_| event());
        expected.insert(reason, count);
    };
    add(LeftOut::KindUnknown, 1, &mut || {
        fixture.event(OPEN, "notification", "", "")
    });
    add(LeftOut::KindOff, 2, &mut || {
        fixture.event(OPEN, "session-end", "", "")
    });
    add(LeftOut::FolderMissing, 3, &mut || {
        fixture.event(NO_FOLDER, "stop", "", "")
    });
    add(LeftOut::WorkFolder, 4, &mut || {
        fixture.event(CORP, "stop", "", "")
    });
    add(LeftOut::FolderNotAllowed, 5, &mut || {
        fixture.event(ELSEWHERE, "stop", "", "")
    });
    add(LeftOut::CitesWorkFolder, 6, &mut || {
        fixture.event(OPEN, "stop", "", "see /corp/app")
    });
    add(LeftOut::Unreadable, 7, &mut || {
        fixture.event_at(1, OPEN, "stop", i64::MAX, "", "")
    });
    fixture.event(OPEN, "stop", "", "kept");
    let events = (
        "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]",
        "events = [\"stop\"]",
    );
    let source = fixture.open(rules(&[events]));
    let plan = source.plan().unwrap();
    let alpha = project(&plan, "alpha");
    assert_eq!(alpha.left_out, expected);
    assert_eq!((alpha.read, alpha.incoming_total()), (29, 1));
    let records = records(&source);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].body, "kept");
}

#[test]
fn nothing_comes_in_with_the_recorder_off() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "stop", "", "");
    fixture.event(NO_FOLDER, "stop", "", "");
    let off = DEFAULT_POLICY.replace("\"skip\"", "\"keep\"");
    let source = fixture.open(Rules::from_toml(&off).unwrap());
    let left_out = left_out(&source.plan().unwrap());
    assert_eq!(left_out, BTreeMap::from([(LeftOut::RecorderOff, 2)]));
    assert!(records(&source).is_empty());
}

#[test]
fn a_text_that_is_not_valid_is_the_first_reason() {
    let mut fixture = Fixture::new();
    for kind in ["pre-tool-use", "stop", "session-end"] {
        fixture.event(OPEN, kind, "", "");
        fixture.event(OPEN, kind, "", "not Unicode");
    }
    fixture.run("UPDATE observations SET body = CAST(x'ff' AS TEXT) WHERE body = 'not Unicode'");
    let events = (
        "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]",
        "events = [\"stop\"]",
    );
    let left_out = left_out(&fixture.open(rules(&[events])).plan().unwrap());
    let expected = [
        (LeftOut::Unreadable, 3),
        (LeftOut::KindUnknown, 1),
        (LeftOut::KindOff, 1),
    ];
    assert_eq!(left_out, BTreeMap::from(expected));
}

#[test]
fn every_event_is_counted_even_without_its_session_or_project() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "stop", "", "");
    fixture.event(99, "stop", "", "");
    fixture.event_at(7, OPEN, "stop", JANUARY, "", "");
    fixture.event_at(1, OPEN, "stop", "yesterday".to_owned(), "", "");
    fixture.event(OPEN, "stop", "", "short id");
    fixture.event(OPEN, "stop", "", "not Unicode");
    fixture.run(
        "UPDATE observations SET id = x'01' WHERE body = 'short id';
         UPDATE observations SET body = CAST(x'ff' AS TEXT) WHERE body = 'not Unicode';",
    );
    let plan = fixture.open(rules(&[])).plan().unwrap();
    let alpha = project(&plan, "alpha");
    assert_eq!((alpha.read, alpha.incoming_total()), (5, 1));
    assert_eq!(alpha.left_out, BTreeMap::from([(LeftOut::Unreadable, 4)]));
    let unknown = plan.iter().find(|plan| plan.project.is_none());
    assert_eq!(unknown.unwrap().read, 1);
}
