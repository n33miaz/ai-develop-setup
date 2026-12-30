use ads_contracts::{CommonIdV1, CommonTimestampV1};
use ads_core::handoff_document::{HandoffDocument, HandoffInput, Location, NextStep, generate};

/// Closes session `number`; it cites one file and passes the cold check when that is readable.
pub fn state_document(number: u64, previous: Option<&str>, document: &str) -> HandoffDocument {
    let id = |text: &str| CommonIdV1::new(text).unwrap();
    let input = HandoffInput {
        lineage: id("project-a"),
        current_number: number,
        previous_document_id: previous.map(id),
        document_id: id(document),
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
        locations: vec![Location {
            label: "notes".to_owned(),
            place: "notes.md".to_owned(),
        }],
        recovery: "resume in the source session".to_owned(),
    };
    generate(&input).unwrap().0
}
