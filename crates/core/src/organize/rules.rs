//! The organization rules and folder layout as a versioned TOML file. It carries no file
//! name, path or folder of the machine.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde::Serialize;

use super::OrganizePolicy;
use crate::memory_event::redact;

/// Version of the exported file.
pub const VERSION: u32 = 1;

/// Longest extension that is exported.
const MAX_EXTENSION: usize = 16;

#[derive(Serialize)]
struct RulesFile<'a> {
    version: u32,
    other_folder: &'a str,
    backup_dir: &'a str,
    skip_hidden: bool,
    portable_match_case: bool,
    categories: BTreeMap<&'a str, Vec<&'a str>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RulesError {
    /// A category name or extension that may be a secret, an address or a path. The value
    /// is not kept, so it cannot reach a log.
    Unsafe,
    Syntax,
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsafe => "a rule may hold a secret or personal data",
            Self::Syntax => "the rules could not be written as TOML",
        })
    }
}

impl Error for RulesError {}

fn plain_extension(extension: &str) -> bool {
    extension.len() <= MAX_EXTENSION
        && extension
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+'))
}

/// The text of the rules file for `policy`, the same for the same rules. `dry_run` and
/// `max_entries` are safety settings of each machine and are left out.
pub fn render(policy: &OrganizePolicy) -> Result<String, RulesError> {
    let mut categories: BTreeMap<&str, Vec<&str>> = policy
        .categories
        .iter()
        .map(|name| (name.as_str(), Vec::new()))
        .collect();
    for (extension, category) in &policy.by_extension {
        if !plain_extension(extension) {
            return Err(RulesError::Unsafe);
        }
        categories.entry(category).or_default().push(extension);
    }
    for extensions in categories.values_mut() {
        extensions.sort_unstable();
    }
    let folders = [&policy.other_folder, &policy.backup_dir]
        .into_iter()
        .chain(&policy.categories);
    for name in folders {
        if name.contains('@') || redact(name) != name.as_str() {
            return Err(RulesError::Unsafe);
        }
    }
    toml::to_string(&RulesFile {
        version: VERSION,
        other_folder: &policy.other_folder,
        backup_dir: &policy.backup_dir,
        skip_hidden: policy.skip_hidden,
        portable_match_case: policy.portable_match_case,
        categories,
    })
    .map_err(|_| RulesError::Syntax)
}
