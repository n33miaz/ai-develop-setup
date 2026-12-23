//! The approved moves of a plan without anything of the machine that made it, and their match
//! against a plan of another folder. Neither direction grants consent.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;

use ads_contracts::{
    ContractError, RecordOrganizePlanV1, RecordOrganizePortableV1,
    RecordOrganizePortableV1EntryName as Name, RecordOrganizePortableV1Items as Items,
    RecordOrganizePortableV1ItemsItem as Item, RecordOrganizePortableV1Version as Version,
};

use super::{Fence, OrganizePolicy, VerifyError, verify};

#[derive(Debug)]
pub enum PortableError {
    /// No item was approved, so there is nothing to carry.
    NoApproval,
    UnknownItem(String),
    /// The plan fails [`verify`] on this machine.
    Refused(VerifyError),
    Contract(ContractError),
}

impl fmt::Display for PortableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoApproval => f.write_str("no item was approved"),
            Self::UnknownItem(n) => write!(f, "no planned move for {n:?}"),
            Self::Refused(e) => e.fmt(f),
            Self::Contract(e) => e.fmt(f),
        }
    }
}

impl Error for PortableError {}

impl From<ContractError> for PortableError {
    fn from(e: ContractError) -> Self {
        Self::Contract(e)
    }
}

/// What a portable record finds in a plan of this machine.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Matched {
    /// Source names of the local plan that the record also approved, for the owner to consent.
    pub approvable: Vec<String>,
    /// Items of the record with no move of the same name and category in the local plan.
    pub unmatched: Vec<String>,
}

/// Keeps the name and category of the `approved` moves of a verified plan, and nothing else.
pub fn export(
    plan: &RecordOrganizePlanV1,
    policy: &OrganizePolicy,
    fence: &Fence<'_>,
    approved: &[&str],
) -> Result<RecordOrganizePortableV1, PortableError> {
    verify(plan, policy, fence).map_err(PortableError::Refused)?;
    if approved.is_empty() {
        return Err(PortableError::NoApproval);
    }
    let moves = plan.moves.as_slice();
    let planned: HashSet<&str> = moves.iter().map(|m| m.source.as_str()).collect();
    if let Some(unknown) = approved.iter().find(|name| !planned.contains(*name)) {
        return Err(PortableError::UnknownItem((*unknown).to_owned()));
    }
    let wanted: HashSet<&str> = approved.iter().copied().collect();
    let items = moves
        .iter()
        .filter(|m| wanted.contains(m.source.as_str()))
        .map(|m| {
            Ok(Item {
                source: Name::new(m.source.as_str())?,
                category: Name::new(m.category.as_str())?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    Ok(RecordOrganizePortableV1 {
        version: Version,
        items: Items::new(items)?,
    })
}

/// Matches the record against a plan made on this machine. The plan is only read. A record
/// source that collides with another record source under the case rule is never approvable:
/// its items are reported as unmatched, so a crafted record cannot probe categories.
pub fn matching(
    record: &RecordOrganizePortableV1,
    plan: &RecordOrganizePlanV1,
    policy: &OrganizePolicy,
) -> Matched {
    let key = |name: &str| {
        if policy.portable_match_case {
            name.to_owned()
        } else {
            name.to_lowercase()
        }
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut collided: HashSet<String> = HashSet::new();
    for item in record.items.as_slice() {
        let name = key(item.source.as_str());
        if !seen.insert(name.clone()) {
            collided.insert(name);
        }
    }
    let mut local: HashMap<String, (&str, String)> = plan
        .moves
        .as_slice()
        .iter()
        .map(|m| {
            let found = (m.source.as_str(), key(m.category.as_str()));
            (key(m.source.as_str()), found)
        })
        .collect();
    let mut matched = Matched::default();
    for item in record.items.as_slice() {
        let name = key(item.source.as_str());
        match local.get(&name) {
            Some((source, category))
                if !collided.contains(&name) && *category == key(item.category.as_str()) =>
            {
                matched.approvable.push((*source).to_owned());
                local.remove(&name);
            }
            _ => matched.unmatched.push(item.source.as_str().to_owned()),
        }
    }
    matched
}
