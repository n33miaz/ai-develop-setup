use ads_contracts::{CommonIdV1, CommonTimestampV1};
use ads_core::handoff::{DEFAULT_POLICY, HandoffPolicy};
use ads_core::handoff_check::{CheckFailure, check_size};
use ads_core::handoff_document::{HandoffDocument, HandoffInput, NextStep, generate};

fn id(value: &str) -> CommonIdV1 {
    CommonIdV1::new(value.to_owned()).unwrap()
}

fn input() -> HandoffInput {
    HandoffInput {
        lineage: id("project-a"),
        current_number: 1,
        previous_document_id: None,
        document_id: id("document-1"),
        created_at: CommonTimestampV1::new("2030-01-02T03:04:05Z".to_owned()).unwrap(),
        goal: "parser merged".to_owned(),
        open_work: vec!["finish the parser".to_owned()],
        next_step: NextStep {
            action: "run the tests".to_owned(),
            place: "crates/core".to_owned(),
            check: "they pass".to_owned(),
        },
        decisions: vec![],
        rules_in_force: vec![],
        locations: vec![],
        recovery: "resume in the source session".to_owned(),
    }
}

fn document() -> HandoffDocument {
    generate(&input()).unwrap().0
}

fn policy(extra: &str) -> Result<HandoffPolicy, impl std::fmt::Debug> {
    HandoffPolicy::from_toml(&format!(
        "mode = \"propose\"\ncontext_threshold_pct = 80\n{extra}"
    ))
}

#[test]
fn the_size_limit_counts_utf8_bytes_and_includes_the_boundary() {
    let mut document = document();
    document.markdown = "é".repeat(200);
    let exact = policy("max_state_document_bytes = 400").unwrap();
    assert_eq!(check_size(&document, &exact), Ok(()));
    let below = policy("max_state_document_bytes = 399").unwrap();
    assert_eq!(
        check_size(&document, &below),
        Err(CheckFailure::TooLarge {
            bytes: 400,
            max: 399
        })
    );
}

#[test]
fn the_size_limit_defaults_to_8192_and_is_bounded() {
    let shipped = HandoffPolicy::from_toml(DEFAULT_POLICY).unwrap();
    assert_eq!(shipped.max_state_document_bytes(), 8192);
    assert_eq!(policy("").unwrap().max_state_document_bytes(), 8192);
    for bytes in [255, 1_048_577] {
        assert!(policy(&format!("max_state_document_bytes = {bytes}")).is_err());
    }
}
