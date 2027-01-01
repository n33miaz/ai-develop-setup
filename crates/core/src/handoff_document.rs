//! State document and opening prompt for a session handoff.
//!
//! Pure generation from a structured input the caller supplies: nothing here reads files,
//! profile folders or credentials.

use std::fmt::Write as _;

use ads_contracts::{CommonIdV1, CommonTimestampV1};

use crate::handoff::{PredecessorError, validate_predecessor};
use crate::handoff_chain::{ChainError, next_session_name};
use crate::session_name::{NameError, SessionNaming};

pub const MAX_ITEMS: usize = 50;
pub const MAX_ITEM_CHARS: usize = 500;

/// Everything the document says, provided by the caller. Items are single-line text.
#[derive(Clone, Debug)]
pub struct HandoffInput {
    pub lineage: CommonIdV1,
    /// Number of the session being closed; the new session is `current_number + 1`.
    pub current_number: u64,
    /// Document that opened the session being closed; `None` only for the first session.
    pub previous_document_id: Option<CommonIdV1>,
    pub document_id: CommonIdV1,
    pub created_at: CommonTimestampV1,
    /// The result the session must reach and how to recognize it.
    pub goal: String,
    pub open_work: Vec<String>,
    pub next_step: NextStep,
    pub decisions: Vec<Decision>,
    pub rules_in_force: Vec<String>,
    pub locations: Vec<Location>,
    /// What to do, and where to resume safely, if a check fails.
    pub recovery: String,
}

/// The first concrete action of the new session.
#[derive(Clone, Debug)]
pub struct NextStep {
    pub action: String,
    pub place: String,
    pub check: String,
}

/// A decision taken without the user, rendered as `what - why - cost if wrong`.
#[derive(Clone, Debug)]
pub struct Decision {
    pub what: String,
    pub why: String,
    pub cost_if_wrong: String,
}

#[derive(Clone, Debug)]
pub struct Location {
    pub label: String,
    pub place: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Goal,
    OpenWork,
    NextStep,
    Decisions,
    RulesInForce,
    Locations,
    Recovery,
}

impl Section {
    /// In the order the document renders them.
    pub const ALL: [Self; 7] = [
        Self::Goal,
        Self::OpenWork,
        Self::NextStep,
        Self::Decisions,
        Self::RulesInForce,
        Self::Locations,
        Self::Recovery,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Goal => "Goal",
            Self::OpenWork => "Open work",
            Self::NextStep => "Next first step",
            Self::Decisions => "Decisions",
            Self::RulesInForce => "Rules in force",
            Self::Locations => "Where things are",
            Self::Recovery => "Recovery",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentError {
    Chain(ChainError),
    /// The naming pattern does not accept the lineage or the date.
    Name(NameError),
    /// A session after the first must link to the document that opened it.
    MissingPrevious,
    /// The first session has no previous document.
    UnexpectedPrevious,
    /// A document cannot link to itself.
    SelfLink,
    EmptyItem(Section),
    /// Multi-line or control characters would let an item forge another section.
    InvalidCharacters(Section),
    ItemTooLong(Section),
    TooManyItems(Section),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffDocument {
    pub session_name: String,
    pub number: u64,
    pub document_id: CommonIdV1,
    pub previous_document_id: Option<CommonIdV1>,
    pub markdown: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpeningPrompt(pub String);

/// Build the document and the opening prompt of the next session, with the default session name.
pub fn generate(input: &HandoffInput) -> Result<(HandoffDocument, OpeningPrompt), DocumentError> {
    let session_name = next_session_name(&input.lineage, input.current_number, &input.created_at)
        .map_err(DocumentError::Chain)?;
    build(input, session_name)
}

/// Like [`generate`], naming the session with the configured pattern.
pub fn generate_named(
    input: &HandoffInput,
    naming: &SessionNaming,
) -> Result<(HandoffDocument, OpeningPrompt), DocumentError> {
    // Zero is not a session, so it must not name the next one `n1`.
    let number = Some(input.current_number)
        .filter(|current| *current > 0)
        .and_then(|current| current.checked_add(1))
        .ok_or(DocumentError::Chain(ChainError::Number))?;
    let date = &input.created_at.as_str()[..10];
    let session_name = naming
        .name(input.lineage.as_str(), number, date)
        .map_err(DocumentError::Name)?;
    build(input, session_name)
}

fn build(
    input: &HandoffInput,
    session_name: String,
) -> Result<(HandoffDocument, OpeningPrompt), DocumentError> {
    validate_predecessor(input.current_number, input.previous_document_id.as_ref()).map_err(
        |error| match error {
            PredecessorError::Unexpected => DocumentError::UnexpectedPrevious,
            PredecessorError::Missing => DocumentError::MissingPrevious,
        },
    )?;
    if input.previous_document_id.as_ref() == Some(&input.document_id) {
        return Err(DocumentError::SelfLink);
    }
    let step = &input.next_step;
    check(Section::Goal, [&input.goal])?;
    check(Section::OpenWork, &input.open_work)?;
    check(Section::NextStep, [&step.action, &step.place, &step.check])?;
    if input.decisions.len() > MAX_ITEMS {
        return Err(DocumentError::TooManyItems(Section::Decisions));
    }
    let mut decisions = Vec::with_capacity(input.decisions.len());
    let mut rendered_decisions = Vec::with_capacity(input.decisions.len());
    for decision in &input.decisions {
        let parts = [&decision.what, &decision.why, &decision.cost_if_wrong];
        check(Section::Decisions, parts)?;
        decisions.push(parts.map(String::as_str).join(" - "));
        rendered_decisions.push(format!(
            "{} - {} - {}",
            escape_markdown(&decision.what, true),
            escape_markdown(&decision.why, false),
            escape_markdown(&decision.cost_if_wrong, false)
        ));
    }
    check(Section::Decisions, &decisions)?;
    check(Section::RulesInForce, &input.rules_in_force)?;
    if input.locations.len() > MAX_ITEMS {
        return Err(DocumentError::TooManyItems(Section::Locations));
    }
    let mut places = Vec::with_capacity(input.locations.len());
    let mut rendered_places = Vec::with_capacity(input.locations.len());
    for location in &input.locations {
        check(Section::Locations, [&location.label, &location.place])?;
        places.push(format!("{}: {}", location.label, location.place));
        rendered_places.push(format!(
            "{}: {}",
            escape_markdown(&location.label, true),
            escape_markdown(&location.place, false)
        ));
    }
    check(Section::Locations, &places)?;
    check(Section::Recovery, [&input.recovery])?;

    // The pattern is free text, so the heading is encoded like any item.
    let mut markdown = format!("# {}\n\n", escape_markdown(&session_name, true));
    match &input.previous_document_id {
        Some(previous) => writeln!(markdown, "Previous handoff document: {}", previous.as_str()),
        None => writeln!(markdown, "Previous handoff document: none (first handoff)"),
    }
    .expect("writing to a String cannot fail");
    let next_step = [
        ("Action", &step.action),
        ("Where", &step.place),
        ("Check", &step.check),
    ]
    .map(|(label, text)| format!("{label}: {}", escape_markdown(text, false)));
    for (section, items) in Section::ALL.into_iter().zip([
        vec![escape_markdown(&input.goal, true)],
        rendered(&input.open_work),
        next_step.to_vec(),
        rendered_decisions,
        rendered(&input.rules_in_force),
        rendered_places,
        vec![escape_markdown(&input.recovery, true)],
    ]) {
        let title = section.title();
        write!(markdown, "\n## {title}\n\n").expect("writing to a String cannot fail");
        if items.is_empty() {
            markdown.push_str("- none\n");
        }
        for item in &items {
            writeln!(markdown, "- {item}").expect("writing to a String cannot fail");
        }
    }

    let prompt = format!(
        "You are continuing work as session \"{session_name}\". {}",
        opening_instruction(&input.document_id)
    );
    Ok((
        HandoffDocument {
            session_name,
            number: input.current_number + 1,
            document_id: input.document_id.clone(),
            previous_document_id: input.previous_document_id.clone(),
            markdown,
        },
        OpeningPrompt(prompt),
    ))
}

/// What every opening prompt ends with. The session name before it is free text, so only this
/// ending says which document the session is told to read.
pub fn opening_instruction(document_id: &CommonIdV1) -> String {
    format!(
        "Before anything else, read the handoff document `{}` kept by the product, then confirm \
         the goal, the open work, the next first step, the decisions and the rules in force before \
         changing anything. Do not assume anything the document does not say.",
        document_id.as_str()
    )
}

fn rendered(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| escape_markdown(item, true))
        .collect()
}

/// Encode text as literal CommonMark so an item can never become structure (heading, list,
/// quote, code, link or HTML). `line_start` also guards markers that only count at line start.
fn escape_markdown(text: &str, line_start: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let text = if line_start && let Some(rest) = text.strip_prefix(' ') {
        // Keep leading spaces as text without letting the block parser consume them.
        out.push_str("&#32;");
        rest
    } else {
        text
    };
    for c in text.chars() {
        let at_start = line_start && out.is_empty();
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '&' | '|' | '~' | '!'
        ) || (at_start && matches!(c, '+' | '-' | '='))
        {
            out.push('\\');
        }
        out.push(c);
    }
    if line_start {
        let digits = out.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && matches!(out[digits..].chars().next(), Some('.' | ')')) {
            out.insert(digits, '\\');
        }
    }
    out
}

fn check<S: AsRef<str>>(
    section: Section,
    items: impl IntoIterator<Item = S, IntoIter: ExactSizeIterator>,
) -> Result<(), DocumentError> {
    let items = items.into_iter();
    if items.len() > MAX_ITEMS {
        return Err(DocumentError::TooManyItems(section));
    }
    for item in items {
        let item = item.as_ref();
        if item.trim().is_empty() {
            return Err(DocumentError::EmptyItem(section));
        }
        if item.chars().any(char::is_control) {
            return Err(DocumentError::InvalidCharacters(section));
        }
        if item.chars().count() > MAX_ITEM_CHARS {
            return Err(DocumentError::ItemTooLong(section));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> CommonIdV1 {
        CommonIdV1::new(value.to_owned()).unwrap()
    }

    fn input(current: u64, previous: Option<&str>) -> HandoffInput {
        HandoffInput {
            lineage: id("project-a"),
            current_number: current,
            previous_document_id: previous.map(id),
            document_id: id("document-3"),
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

    #[test]
    fn a_document_cannot_link_to_itself() {
        assert_eq!(
            generate(&input(2, Some("document-3"))).unwrap_err(),
            DocumentError::SelfLink
        );
        assert!(generate(&input(2, Some("document-2"))).is_ok());
    }

    fn headings(markdown: &str) -> Vec<&str> {
        markdown
            .lines()
            .filter(|line| line.trim_start().starts_with('#'))
            .collect()
    }

    #[test]
    fn items_cannot_forge_structure() {
        let mut forged = input(1, None);
        forged.rules_in_force = vec!["## Rules in force".to_owned(), "# Title".to_owned()];
        forged.open_work = vec!["> quote".to_owned(), "1. step".to_owned(), "---".to_owned()];
        forged.goal = "# goal".to_owned();
        forged.next_step.action = "## action".to_owned();
        forged.recovery = "---".to_owned();
        forged.decisions = vec![Decision {
            what: "`code` <b>x</b> [a](http://x)".to_owned(),
            why: "# why".to_owned(),
            cost_if_wrong: "> cost".to_owned(),
        }];
        forged.locations = vec![Location {
            label: "## label".to_owned(),
            place: "# place".to_owned(),
        }];
        let (doc, _) = generate(&forged).unwrap();
        assert_eq!(
            headings(&doc.markdown),
            [
                "# project-a n2 · 2030-01-02",
                "## Goal",
                "## Open work",
                "## Next first step",
                "## Decisions",
                "## Rules in force",
                "## Where things are",
                "## Recovery",
            ]
        );
        for line in doc.markdown.lines().filter(|l| l.starts_with("- ")) {
            let body = &line[2..];
            assert!(
                !body.starts_with(['#', '>', '-']) && !body.starts_with("1."),
                "{line}"
            );
        }
        assert!(doc.markdown.contains("- \\#\\# Rules in force\n"));
    }
}
