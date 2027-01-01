//! The organization rules and folder layout as a versioned TOML file. It carries no file
//! name, path or folder of the machine. A file being read back is untrusted input.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::{OrganizePolicy, RawPolicy};
use crate::memory_event::redact;

/// Version of the exported file.
pub const VERSION: u32 = 1;

/// Longest rules file that is read.
pub const MAX_BYTES: usize = 64 * 1024;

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedFile {
    #[serde(rename = "version")]
    _version: u32,
    other_folder: String,
    #[serde(rename = "backup_dir")]
    _backup_dir: String,
    skip_hidden: bool,
    portable_match_case: bool,
    categories: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RulesError {
    /// A category name or extension that may be a secret, an address or a path. The value
    /// is not kept, so it cannot reach a log.
    Unsafe,
    /// Not the TOML of a rules file: not text, or a key missing or unknown.
    Syntax,
    TooLarge,
    Version,
    /// A folder name or extension the organize policy does not accept.
    Refused,
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsafe => "a rule may hold a secret or personal data",
            Self::Syntax => "the rules are not the TOML of a rules file",
            Self::TooLarge => "the rules file is too large",
            Self::Version => "the version of the rules file is not supported",
            Self::Refused => "the rules file names a folder or extension that is not allowed",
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

/// The policy of this machine with the rules of an exported file. `dry_run`, `max_entries`
/// and `backup_dir` stay those of `local`, and the file cannot turn `skip_hidden` off.
/// No error carries a value of the file.
pub fn parse(bytes: &[u8], local: &OrganizePolicy) -> Result<OrganizePolicy, RulesError> {
    if bytes.len() > MAX_BYTES {
        return Err(RulesError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| RulesError::Syntax)?;
    let table: toml::Table = toml::from_str(text).map_err(|_| RulesError::Syntax)?;
    // Judged before the keys, so a later version is named as such.
    if table.get("version").and_then(toml::Value::as_integer) != Some(VERSION.into()) {
        return Err(RulesError::Version);
    }
    let file: ImportedFile = toml::from_str(text).map_err(|_| RulesError::Syntax)?;
    combine(
        local,
        file.other_folder,
        file.skip_hidden,
        file.portable_match_case,
        file.categories,
    )
}

/// The policy of this machine with these rules, under every check of an import.
pub(crate) fn combine(
    local: &OrganizePolicy,
    other_folder: String,
    skip_hidden: bool,
    portable_match_case: bool,
    categories: BTreeMap<String, Vec<String>>,
) -> Result<OrganizePolicy, RulesError> {
    let policy = OrganizePolicy::from_raw(RawPolicy {
        dry_run: local.dry_run,
        backup_dir: local.backup_dir.clone(),
        other_folder,
        skip_hidden: skip_hidden || local.skip_hidden,
        portable_match_case,
        max_entries: local.max_entries,
        categories,
    })
    .map_err(|_| RulesError::Refused)?;
    // What this machine would not export, it does not take either.
    render(&policy)?;
    Ok(policy)
}
