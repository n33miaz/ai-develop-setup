//! Which organization rules of an exported file differ from those of this machine, one item
//! per rule, for the owner to consent to each. Pure: nothing is written and nothing applied.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use serde::Deserialize;

use crate::organize::OrganizePolicy;
use crate::organize::rules::{self, RulesError};

/// What a change is about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// A category folder, by name.
    Folder(String),
    /// The category an extension goes to.
    Extension(String),
    OtherFolder,
    SkipHidden,
    PortableMatchCase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Only the file has the rule.
    Added,
    /// Only this machine has the rule.
    Removed,
    Changed,
    /// Both sides changed the rule since the last sync, each in its own way.
    Conflict,
}

/// One rule to consent to. A missing value means that side does not have the rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub rule: Rule,
    pub kind: ChangeKind,
    pub local: Option<String>,
    pub incoming: Option<String>,
}

/// Which of the three inputs could not be read as rules.
#[derive(Debug, PartialEq, Eq)]
pub enum DriftError {
    Local(RulesError),
    Incoming(RulesError),
    LastSync(RulesError),
}

impl fmt::Display for DriftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (side, error) = match self {
            Self::Local(e) => ("local rules", e),
            Self::Incoming(e) => ("incoming rules", e),
            Self::LastSync(e) => ("rules of the last sync", e),
        };
        write!(f, "{side}: {error}")
    }
}

impl Error for DriftError {}

#[derive(Deserialize)]
struct Rendered {
    other_folder: String,
    skip_hidden: bool,
    portable_match_case: bool,
    categories: BTreeMap<String, Vec<String>>,
}

type Flat = BTreeMap<Rule, String>;

fn flatten(policy: &OrganizePolicy) -> Result<Flat, RulesError> {
    let text = rules::render(policy)?;
    let file: Rendered = toml::from_str(&text).map_err(|_| RulesError::Syntax)?;
    let mut flat = Flat::from([
        (Rule::OtherFolder, file.other_folder),
        (Rule::SkipHidden, file.skip_hidden.to_string()),
        (
            Rule::PortableMatchCase,
            file.portable_match_case.to_string(),
        ),
    ]);
    for (folder, extensions) in file.categories {
        for extension in extensions {
            flat.insert(Rule::Extension(extension), folder.clone());
        }
        flat.insert(Rule::Folder(folder.clone()), folder);
    }
    Ok(flat)
}

/// The changes the exported file `incoming` offers to `local`, ordered by rule. `last_sync`
/// is the rules text both sides last agreed on: a rule only this machine changed since then
/// is not offered. Without it every difference is offered and none is a conflict.
///
/// Both texts are read as [`rules::parse`] reads an import, so what an import would keep of
/// this machine (the backup folder, `skip_hidden` turned on) is never offered.
pub fn detect(
    local: &OrganizePolicy,
    incoming: &[u8],
    last_sync: Option<&[u8]>,
) -> Result<Vec<Change>, DriftError> {
    let read = |bytes: &[u8]| rules::parse(bytes, local).and_then(|p| flatten(&p));
    let ours = flatten(local).map_err(DriftError::Local)?;
    let theirs = read(incoming).map_err(DriftError::Incoming)?;
    let base = last_sync
        .map(read)
        .transpose()
        .map_err(DriftError::LastSync)?;

    let all: BTreeSet<&Rule> = ours.keys().chain(theirs.keys()).collect();
    let changes = all.into_iter().filter_map(|rule| {
        let (local, incoming) = (ours.get(rule), theirs.get(rule));
        if local == incoming {
            return None;
        }
        let before = base.as_ref().map(|flat| flat.get(rule));
        if before == Some(incoming) {
            return None;
        }
        let kind = match (before, local, incoming) {
            (Some(before), ..) if before != local => ChangeKind::Conflict,
            (_, None, _) => ChangeKind::Added,
            (_, _, None) => ChangeKind::Removed,
            _ => ChangeKind::Changed,
        };
        Some(Change {
            rule: rule.clone(),
            kind,
            local: local.cloned(),
            incoming: incoming.cloned(),
        })
    });
    Ok(changes.collect())
}
