use std::cell::Cell;

use ads_contracts::{
    CommonIdV1, CommonTimestampV1, EventSessionHandoffProposedV2DataNumber as Number,
    RecordSessionHandoffV2,
};
use ads_core::handoff::{DEFAULT_POLICY, HandoffPolicy};
use ads_core::handoff_check::FileAccess;
use ads_core::handoff_document::{HandoffDocument, HandoffInput, NextStep, generate};
use ads_core::handoff_proposal::ProposalError;
use ads_daemon::events::{Closing, EventLog};
use ads_daemon::handoff::{ContextWatch, WatchError};
use serde_json::{Value, json};

const STREAM: &str = "session/session-1";

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text.to_owned()).unwrap()
}

fn policy() -> HandoffPolicy {
    HandoffPolicy::from_toml(DEFAULT_POLICY).unwrap()
}

fn watch() -> ContextWatch {
    ContextWatch::new(id("session-1"), Number::new(1).unwrap(), None)
}

fn log() -> EventLog {
    let mut log = EventLog::new(16, 4);
    log.append(
        "session-1",
        "created",
        json!({"session_id": "session-1", "task_id": null, "harness": "claude",
            "mode": "interactive", "cols": 80, "rows": 24, "workdir_alias": "default"}),
        None,
    )
    .unwrap();
    log
}

fn status(used: u64) -> Vec<u8> {
    json!({"session_id": "tool-side-id", "transcript_path": "/never/opened.jsonl",
        "context_window": {"context_window_size": 200_000, "current_usage": used}})
    .to_string()
    .into_bytes()
}

fn document() -> Option<HandoffDocument> {
    let input = HandoffInput {
        lineage: id("project-a"),
        current_number: 1,
        previous_document_id: None,
        document_id: id("document-next"),
        created_at: CommonTimestampV1::new("2030-01-02T03:04:05Z".to_owned()).unwrap(),
        goal: "parser merged".to_owned(),
        open_work: vec![],
        next_step: NextStep {
            action: "run the tests".to_owned(),
            place: "crates/core".to_owned(),
            check: "they pass".to_owned(),
        },
        decisions: vec![],
        rules_in_force: vec![],
        locations: vec![],
        recovery: "resume in the source session".to_owned(),
    };
    Some(generate(&input).unwrap().0)
}

fn observe(watch: &mut ContextWatch, log: &mut EventLog, used: u64) -> Result<bool, WatchError> {
    watch.observe(&policy(), log, &status(used), document, |_| {
        FileAccess::Readable
    })
}

fn proposals(log: &EventLog) -> Vec<Value> {
    let events = log.after(STREAM, 0).unwrap();
    events
        .into_iter()
        .filter(|event| event["type"] == "urn:ads:event:session.handoff_proposed:2")
        .collect()
}

#[test]
fn a_reported_context_over_the_threshold_raises_the_proposal() {
    let (mut watch, mut log) = (watch(), log());
    assert!(!observe(&mut watch, &mut log, 159_999).unwrap());
    assert!(proposals(&log).is_empty());

    assert!(observe(&mut watch, &mut log, 166_000).unwrap());
    let events = proposals(&log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["seq"], 2);
    assert_eq!(
        events[0]["data"],
        json!({"session_id": "session-1", "threshold_pct": 80, "context_pct": 83,
            "number": 1, "previous_document_id": null})
    );
}

#[test]
fn the_proposal_repeats_only_after_the_context_shrinks() {
    let (mut watch, mut log) = (watch(), log());
    assert!(observe(&mut watch, &mut log, 170_000).unwrap());
    assert!(!observe(&mut watch, &mut log, 190_000).unwrap());
    let unmeasured = watch.observe(&policy(), &mut log, b"{}", document, |_| {
        FileAccess::Readable
    });
    assert!(!unmeasured.unwrap());
    assert!(!observe(&mut watch, &mut log, 190_000).unwrap());
    assert!(!observe(&mut watch, &mut log, 40_000).unwrap());
    assert!(observe(&mut watch, &mut log, 170_000).unwrap());
    assert_eq!(proposals(&log).len(), 2);
}

#[test]
fn a_withheld_proposal_is_tried_again() {
    let (mut watch, mut log) = (watch(), log());
    let missing = watch.observe(
        &policy(),
        &mut log,
        &status(170_000),
        || None,
        |_| FileAccess::Readable,
    );
    assert!(matches!(
        missing,
        Err(WatchError::Withheld(ProposalError::MissingDocument))
    ));
    assert!(proposals(&log).is_empty());
    assert!(observe(&mut watch, &mut log, 170_000).unwrap());
}

#[test]
fn nothing_is_raised_with_handoffs_off() {
    let (mut watch, mut log) = (watch(), log());
    let off = HandoffPolicy::from_toml("mode = \"off\"\ncontext_threshold_pct = 80").unwrap();
    let asked = Cell::new(false);
    let raised = watch.observe(
        &off,
        &mut log,
        &status(200_000),
        || {
            asked.set(true);
            document()
        },
        |_| FileAccess::Readable,
    );
    assert!(!raised.unwrap());
    assert!(!asked.get());
    assert!(proposals(&log).is_empty());
}

#[test]
fn a_session_without_an_open_stream_gets_no_proposal() {
    let mut never_opened = EventLog::new(16, 4);
    never_opened.subscribe(STREAM, 0).unwrap();
    let mut closing = log();
    closing.invalidate("session-1", Closing::Pending);
    let mut retired = log();
    retired.retire("session-1");
    for log in [&mut never_opened, &mut closing, &mut retired] {
        assert!(matches!(
            observe(&mut watch(), log, 170_000),
            Err(WatchError::UnknownSession)
        ));
    }
    assert!(never_opened.after(STREAM, 0).unwrap().is_empty());
}

#[test]
fn a_watched_session_links_to_the_handoff_that_opened_it() {
    let record: RecordSessionHandoffV2 = serde_json::from_str(include_str!(
        "../../../contracts/golden/record.session-handoff.v2/valid/01.json"
    ))
    .unwrap();
    let chain = [record.clone()];
    let mut watch = ContextWatch::in_chain(record.target_session_id.clone(), &chain)
        .unwrap()
        .unwrap();
    let session = record.target_session_id.as_str();
    let stream = format!("session/{session}");
    let mut log = EventLog::new(16, 4);
    log.append(
        session,
        "created",
        json!({"session_id": session, "task_id": null, "harness": "claude",
            "mode": "interactive", "cols": 80, "rows": 24, "workdir_alias": "default"}),
        None,
    )
    .unwrap();
    let document = generate(&HandoffInput {
        lineage: record.lineage.clone(),
        current_number: record.number.get(),
        previous_document_id: Some(record.state_document_id.clone()),
        document_id: id("document-next"),
        created_at: record.created_at.clone(),
        goal: "parser merged".to_owned(),
        open_work: vec![],
        next_step: NextStep {
            action: "run the tests".to_owned(),
            place: "crates/core".to_owned(),
            check: "they pass".to_owned(),
        },
        decisions: vec![],
        rules_in_force: vec![],
        locations: vec![],
        recovery: "resume in the source session".to_owned(),
    })
    .unwrap()
    .0;

    let raised = watch
        .observe(
            &policy(),
            &mut log,
            &status(180_000),
            || Some(document),
            |_| FileAccess::Readable,
        )
        .unwrap();

    assert!(raised);
    let events = log.after(&stream, 0).unwrap();
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["number"], record.number.get());
    assert_eq!(
        data["previous_document_id"],
        record.state_document_id.as_str()
    );
    assert!(
        ContextWatch::in_chain(id("session-elsewhere"), &chain)
            .unwrap()
            .is_none()
    );
}
