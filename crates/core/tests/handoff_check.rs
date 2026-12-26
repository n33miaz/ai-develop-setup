use ads_contracts::{CommonIdV1, CommonTimestampV1};
use ads_core::handoff::{DEFAULT_POLICY, HandoffPolicy};
use ads_core::handoff_check::{CheckFailure, FileAccess, check_size, cold_check};
use ads_core::handoff_document::{
    Decision, HandoffDocument, HandoffInput, Location, NextStep, Section, generate,
};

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

fn shipped() -> HandoffPolicy {
    HandoffPolicy::from_toml(DEFAULT_POLICY).unwrap()
}

fn location(label: &str, place: &str) -> Location {
    Location {
        label: label.to_owned(),
        place: place.to_owned(),
    }
}

fn check(document: &HandoffDocument) -> Result<(), Vec<CheckFailure>> {
    cold_check(document, &shipped(), |_| FileAccess::Readable)
}

fn edited(from: &str, to: &str) -> HandoffDocument {
    let mut document = document();
    assert!(document.markdown.contains(from), "{from}");
    document.markdown = document.markdown.replace(from, to);
    document
}

#[test]
fn a_generated_document_passes_and_its_references_are_read_back_literally() {
    let mut input = input();
    input.decisions = vec![Decision {
        what: "- keep it".to_owned(),
        why: "`callers` rely on it".to_owned(),
        cost_if_wrong: "one #version".to_owned(),
    }];
    input.locations = vec![
        location("tests", r" a_b\[1]*.rs"),
        location("again", r" a_b\[1]*.rs"),
    ];
    let document = generate(&input).unwrap().0;
    let seen = std::cell::RefCell::new(Vec::new());
    let result = cold_check(&document, &shipped(), |place| {
        seen.borrow_mut().push(place.to_owned());
        FileAccess::Readable
    });
    assert_eq!(result, Ok(()));
    assert_eq!(seen.into_inner(), [r" a_b\[1]*.rs"]);
}

#[test]
fn an_oversized_document_fails_the_cold_check() {
    let mut document = document();
    document.markdown.push_str(&"\n".repeat(8192));
    assert!(matches!(
        check(&document).unwrap_err()[..],
        [CheckFailure::TooLarge { max: 8192, .. }]
    ));
}

#[test]
fn missing_or_extra_structure_fails() {
    for (from, to) in [
        ("## Recovery", "## Notes"),
        ("\n## Recovery\n\n- resume in the source session\n", ""),
        ("- parser merged", "parser merged"),
        (
            "- resume in the source session\n",
            "- resume in the source session\n## Goal\n",
        ),
    ] {
        assert_eq!(
            check(&edited(from, to)),
            Err(vec![CheckFailure::Layout]),
            "{to}"
        );
    }
}

#[test]
fn every_failed_item_is_reported_without_document_text() {
    let mut document = edited("- parser merged", "- none");
    document.markdown = document
        .markdown
        .replace("- Check: they pass\n", "")
        .replace(
            "## Decisions\n\n- none",
            "## Decisions\n\n- a - b - c\n- a - b",
        )
        .replace(
            "## Where things are\n\n- none",
            "## Where things are\n\n- notes.md",
        )
        .replace(
            "- resume in the source session",
            "- resume here\n- or there",
        );
    assert_eq!(
        check(&document),
        Err(vec![
            CheckFailure::Blank(Section::Goal),
            CheckFailure::NextStepFormat,
            CheckFailure::DecisionFormat { item: 2 },
            CheckFailure::LocationFormat { item: 1 },
            CheckFailure::Ambiguous(Section::Recovery),
        ])
    );
}

#[test]
fn distinct_files_are_limited_before_any_is_looked_up() {
    let mut input = input();
    input.locations = ["a.md", "b.md", "c.md"]
        .map(|place| location("notes", place))
        .to_vec();
    let document = generate(&input).unwrap().0;
    assert_eq!(
        cold_check(&document, &shipped(), |_| panic!("over the limit")),
        Err(vec![CheckFailure::TooManyFiles { files: 3, max: 2 }])
    );
    let wider = policy("max_referenced_files = 3").unwrap();
    assert_eq!(
        cold_check(&document, &wider, |_| FileAccess::Readable),
        Ok(())
    );
}

#[test]
fn each_reference_must_resolve_and_be_readable() {
    let mut input = input();
    input.locations = vec![location("a", "a.md"), location("b", "b.md")];
    let document = generate(&input).unwrap().0;
    let result = cold_check(&document, &shipped(), |place| match place {
        "a.md" => FileAccess::Unresolved,
        _ => FileAccess::Unreadable,
    });
    assert_eq!(
        result,
        Err(vec![
            CheckFailure::UnresolvedReference { file: 1 },
            CheckFailure::UnreadableFile { file: 2 },
        ])
    );
}

#[test]
fn the_file_limit_defaults_to_two_and_is_bounded() {
    assert_eq!(shipped().max_referenced_files(), 2);
    assert_eq!(policy("").unwrap().max_referenced_files(), 2);
    assert!(policy("max_referenced_files = 51").is_err());
}
