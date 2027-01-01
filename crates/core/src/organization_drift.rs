//! Which organization rules of an exported file differ from those of this machine, one item
//! per rule, for the owner to consent to each, and the policy the consented ones make. Pure:
//! nothing is written and no file is moved.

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

/// Why the accepted changes make no policy.
#[derive(Debug, PartialEq, Eq)]
pub enum AcceptError {
    Drift(DriftError),
    /// Not a change offered now: a side differs from what the owner saw.
    NotOffered(Rule),
    /// The accepted rules are not valid without others, or clash with a local one.
    Invalid,
}

impl fmt::Display for AcceptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Drift(e) => e.fmt(f),
            Self::NotOffered(_) => f.write_str("an accepted change is no longer offered"),
            Self::Invalid => f.write_str("the accepted changes do not make valid rules"),
        }
    }
}

impl Error for AcceptError {}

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

/// `local` with only the `accepted` changes of [`detect`], given the same inputs. Each one
/// must still be offered with the same values, and none brings another one with it.
pub fn accept(
    local: &OrganizePolicy,
    incoming: &[u8],
    last_sync: Option<&[u8]>,
    accepted: &[Change],
) -> Result<OrganizePolicy, AcceptError> {
    let offered = detect(local, incoming, last_sync).map_err(AcceptError::Drift)?;
    let mut flat = flatten(local).map_err(|e| AcceptError::Drift(DriftError::Local(e)))?;
    for change in accepted {
        if !offered.contains(change) {
            return Err(AcceptError::NotOffered(change.rule.clone()));
        }
        match &change.incoming {
            Some(value) => flat.insert(change.rule.clone(), value.clone()),
            None => flat.remove(&change.rule),
        };
    }

    policy_of(local, &flat).ok_or(AcceptError::Invalid)
}

/// The policy of `local` with exactly the rules of `flat`, if they make a valid one.
fn policy_of(local: &OrganizePolicy, flat: &Flat) -> Option<OrganizePolicy> {
    let mut categories: BTreeMap<String, Vec<String>> = flat
        .keys()
        .filter_map(|rule| match rule {
            Rule::Folder(name) => Some((name.clone(), Vec::new())),
            _ => None,
        })
        .collect();
    for (rule, folder) in flat {
        if let Rule::Extension(extension) = rule {
            categories.get_mut(folder)?.push(extension.clone());
        }
    }
    let on = |rule| flat.get(&rule).is_some_and(|value| value == "true");
    rules::combine(
        local,
        flat.get(&Rule::OtherFolder).cloned()?,
        on(Rule::SkipHidden),
        on(Rule::PortableMatchCase),
        categories,
    )
    .ok()
}

/// The rules text to keep as the `last_sync` of the next [`detect`], once `local` holds what
/// was accepted of `incoming`. A rule on which both sides agree takes that value; any other
/// keeps the one of `previous`, so a change not accepted is offered again. Without `previous`
/// it takes the local value. `None` when that mix makes no valid rules: keep no last sync
/// then, and every difference is offered.
pub fn last_sync(
    local: &OrganizePolicy,
    incoming: &[u8],
    previous: Option<&[u8]>,
) -> Result<Option<String>, DriftError> {
    let read = |bytes: &[u8]| rules::parse(bytes, local).and_then(|p| flatten(&p));
    let ours = flatten(local).map_err(DriftError::Local)?;
    let theirs = read(incoming).map_err(DriftError::Incoming)?;
    let base = previous
        .map(read)
        .transpose()
        .map_err(DriftError::LastSync)?;

    let mut agreed = base.unwrap_or_else(|| ours.clone());
    let all: BTreeSet<&Rule> = ours
        .keys()
        .chain(theirs.keys())
        .chain(agreed.keys())
        .collect();
    let settled: Vec<Rule> = all
        .into_iter()
        .filter(|rule| ours.get(rule) == theirs.get(rule))
        .cloned()
        .collect();
    for rule in settled {
        match ours.get(&rule) {
            Some(value) => agreed.insert(rule, value.clone()),
            None => agreed.remove(&rule),
        };
    }
    Ok(policy_of(local, &agreed).and_then(|policy| rules::render(&policy).ok()))
}
