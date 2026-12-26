//! Cold check a state document must pass before its handoff is offered (ADR 0027).
//!
//! The reading starts from the rendered document only. Files are never opened here: the caller
//! answers for each cited reference within the user's authorized collection.

use crate::handoff::HandoffPolicy;
use crate::handoff_document::{HandoffDocument, Section};

/// What the caller found for a cited reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAccess {
    Readable,
    /// Not found in the authorized collection, or outside it.
    Unresolved,
    Unreadable,
}

/// A failed item. It never carries text of the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckFailure {
    TooLarge {
        bytes: usize,
        max: u32,
    },
    /// The seven sections are not there once each, in order, holding only list items.
    Layout,
    Blank(Section),
    /// The goal and the recovery action take exactly one item.
    Ambiguous(Section),
    /// The next first step needs its action, place and check.
    NextStepFormat,
    /// Positions of items and files count from 1.
    DecisionFormat {
        item: usize,
    },
    LocationFormat {
        item: usize,
    },
    TooManyFiles {
        files: usize,
        max: u8,
    },
    UnresolvedReference {
        file: usize,
    },
    UnreadableFile {
        file: usize,
    },
}

/// Refuse a document whose UTF-8 size is above `max_state_document_bytes`.
pub fn check_size(document: &HandoffDocument, policy: &HandoffPolicy) -> Result<(), CheckFailure> {
    let bytes = document.markdown.len();
    let max = policy.max_state_document_bytes();
    if bytes as u64 > u64::from(max) {
        return Err(CheckFailure::TooLarge { bytes, max });
    }
    Ok(())
}

/// Run the whole list and report every failed item. An oversized document is not read further,
/// and no reference is looked up when more files are cited than the limit allows.
pub fn cold_check(
    document: &HandoffDocument,
    policy: &HandoffPolicy,
    access: impl Fn(&str) -> FileAccess,
) -> Result<(), Vec<CheckFailure>> {
    check_size(document, policy).map_err(|failure| vec![failure])?;
    let sections = sections(&document.markdown).ok_or_else(|| vec![CheckFailure::Layout])?;
    let mut failures = Vec::new();
    let mut files: Vec<String> = Vec::new();
    for (section, items) in Section::ALL.into_iter().zip(sections) {
        let may_be_none = matches!(
            section,
            Section::OpenWork | Section::Decisions | Section::RulesInForce | Section::Locations
        );
        if may_be_none && items == ["none"] {
            continue;
        }
        if items.is_empty()
            || items
                .iter()
                .any(|item| blank(item) || (!may_be_none && *item == "none"))
        {
            failures.push(CheckFailure::Blank(section));
            continue;
        }
        match section {
            Section::Goal | Section::Recovery if items.len() != 1 => {
                failures.push(CheckFailure::Ambiguous(section));
            }
            Section::NextStep if !is_next_step(&items) => {
                failures.push(CheckFailure::NextStepFormat);
            }
            Section::Decisions => {
                for (index, item) in items.iter().enumerate() {
                    let parts: Vec<_> = item.splitn(3, " - ").collect();
                    if parts.len() != 3 || parts.into_iter().any(blank) {
                        failures.push(CheckFailure::DecisionFormat { item: index + 1 });
                    }
                }
            }
            Section::Locations => {
                for (index, item) in items.iter().enumerate() {
                    match item.split_once(": ") {
                        Some((label, place)) if !blank(label) && !blank(place) => {
                            let place = unescape(place);
                            if !files.contains(&place) {
                                files.push(place);
                            }
                        }
                        _ => failures.push(CheckFailure::LocationFormat { item: index + 1 }),
                    }
                }
            }
            _ => {}
        }
    }
    let max = policy.max_referenced_files();
    if files.len() > usize::from(max) {
        failures.push(CheckFailure::TooManyFiles {
            files: files.len(),
            max,
        });
    } else {
        for (index, place) in files.iter().enumerate() {
            let file = index + 1;
            match access(place) {
                FileAccess::Readable => {}
                FileAccess::Unresolved => {
                    failures.push(CheckFailure::UnresolvedReference { file });
                }
                FileAccess::Unreadable => failures.push(CheckFailure::UnreadableFile { file }),
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

/// The items of each section, still escaped, or `None` when the layout is not the expected one.
fn sections(markdown: &str) -> Option<Vec<Vec<&str>>> {
    let mut sections: Vec<Vec<&str>> = Vec::new();
    for line in markdown.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if Section::ALL.get(sections.len())?.title() != title {
                return None;
            }
            sections.push(Vec::new());
        } else if let Some(items) = sections.last_mut()
            && !line.is_empty()
        {
            items.push(line.strip_prefix("- ")?);
        }
    }
    (sections.len() == Section::ALL.len()).then_some(sections)
}

fn is_next_step(items: &[&str]) -> bool {
    let labels = ["Action: ", "Where: ", "Check: "];
    items.len() == labels.len()
        && items
            .iter()
            .zip(labels)
            .all(|(item, label)| item.strip_prefix(label).is_some_and(|text| !blank(text)))
}

fn blank(text: &str) -> bool {
    unescape(text).trim().is_empty()
}

/// Reverse of the literal encoding the generator applies to an item.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let text = match text.strip_prefix("&#32;") {
        Some(rest) => {
            out.push(' ');
            rest
        }
        None => text,
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(next) if c == '\\' && next.is_ascii_punctuation() => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}
