//! Record of a call that matched a role rule, and the count of those records over some days.
//! Pure: the caller gives the time, and nothing is read or written here.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, de};

use super::policy::{Decision, Mode, Role, Rule};
use crate::memory_event::redact;

const DAY_SECONDS: i64 = 86_400;
/// Ceiling of `EventSettings::fragment_chars`, in characters.
const MAX_FRAGMENT_CHARS: usize = 200;
/// Longest extension kept, in characters.
const MAX_KIND_CHARS: usize = 8;

/// The `[events]` table of the role policy.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct EventSettings {
    /// Longest fragment, in characters; zero keeps none, and above `MAX_FRAGMENT_CHARS` counts
    /// as that ceiling.
    #[serde(deserialize_with = "fragment_chars")]
    pub fragment_chars: usize,
    /// Days a summary covers.
    #[serde(deserialize_with = "summary_days")]
    pub summary_days: u32,
}

impl Default for EventSettings {
    fn default() -> Self {
        EventSettings {
            fragment_chars: 40,
            summary_days: 7,
        }
    }
}

fn fragment_chars<'de, D: Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    let value = usize::deserialize(d)?;
    if value > MAX_FRAGMENT_CHARS {
        return Err(de::Error::custom(format!(
            "fragment_chars must be at most {MAX_FRAGMENT_CHARS}"
        )));
    }
    Ok(value)
}

fn summary_days<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let value = u32::deserialize(d)?;
    if !(1..=3650).contains(&value) {
        return Err(de::Error::custom("summary_days must be between 1 and 3650"));
    }
    Ok(value)
}

/// What the check looked at.
#[derive(Clone, Copy)]
pub enum Subject<'a> {
    Command(&'a str),
    /// The path of the edited file.
    Edit(&'a str),
}

/// Whether the call touches a restricted folder, as the caller judged it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Open,
    Restricted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleEvent {
    /// Seconds since the Unix epoch.
    pub at: i64,
    pub role: Role,
    pub rule: Rule,
    pub mode: Mode,
    /// The first plain words of a command, never all of it, or the kind of the edited file;
    /// may be empty.
    pub fragment: String,
}

impl RoleEvent {
    /// `None` when no rule acted on the call or the folder is restricted.
    pub fn new(
        settings: &EventSettings,
        at: i64,
        role: Role,
        decision: Decision,
        subject: Subject<'_>,
        folder: Folder,
    ) -> Option<Self> {
        let (rule, mode) = match decision {
            Decision::Allow => return None,
            Decision::Warn { rule, .. } => (rule, Mode::Warn),
            Decision::Deny { rule, .. } => (rule, Mode::Deny),
        };
        if folder == Folder::Restricted {
            return None;
        }
        let max = settings.fragment_chars.min(MAX_FRAGMENT_CHARS);
        Some(RoleEvent {
            at,
            role,
            rule,
            mode,
            fragment: match subject {
                Subject::Command(command) => first_words(command, max),
                Subject::Edit(path) => file_kind(path, max),
            },
        })
    }
}

/// The leading plain words within `max` characters, always without the last plain word of the
/// command. Ends before the first word that is not plain, such as a path or a masked value.
/// Only a space, a tab or a new line splits words, as in a shell.
fn first_words(command: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    // Redaction first: half of a secret has no known shape.
    let command = redact(command);
    // The words of a comment do not count as the last word.
    let words: Vec<&str> = command
        .split([' ', '\t', '\n'])
        .filter(|word| !word.is_empty())
        .take_while(|word| !starts_comment(word))
        .collect();
    let last = words
        .iter()
        .rposition(|word| is_plain(word) && word.contains(char::is_alphanumeric))
        .unwrap_or(0);
    let mut kept = String::new();
    let mut left = max;
    for word in words[..last].iter().take_while(|word| is_plain(word)) {
        let needed = word.chars().count() + usize::from(!kept.is_empty());
        if needed > left {
            break;
        }
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(word);
        left -= needed;
    }
    kept
}

/// Whether a `#` begins the word or comes right after a separator; `<#` opens a block comment
/// in PowerShell.
fn starts_comment(word: &str) -> bool {
    word.match_indices('#')
        .any(|(at, _)| at == 0 || word[..at].ends_with([';', '&', '|', '(', ')', '<']))
}

/// Letters, digits, `-` and `_` only.
fn is_plain(word: &str) -> bool {
    word.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
}

/// `*.rs` for a Rust file: folders and names of files may identify someone. Empty when the
/// extension, in lowercase, is not up to `MAX_KIND_CHARS` ASCII letters and digits.
fn file_kind(path: &str, max: usize) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, kind))
            if !stem.is_empty()
                && (1..=MAX_KIND_CHARS).contains(&kind.len())
                && kind.chars().all(|c| c.is_ascii_alphanumeric())
                && kind.len() + 2 <= max =>
        {
            format!("*.{}", kind.to_ascii_lowercase())
        }
        _ => String::new(),
    }
}

/// How many events each role, rule and mode had in the `days` that end at `now`, in seconds
/// since the Unix epoch. An event dated after `now` is left out. A window that would start before
/// the first time an `i64` holds has no start.
pub fn summarize<'a>(
    events: impl IntoIterator<Item = &'a RoleEvent>,
    now: i64,
    days: u32,
) -> BTreeMap<(Role, Rule, Mode), u64> {
    let start = now.checked_sub(i64::from(days) * DAY_SECONDS);
    let mut counts = BTreeMap::new();
    for event in events {
        if start.is_none_or(|start| event.at > start) && event.at <= now {
            *counts
                .entry((event.role, event.rule, event.mode))
                .or_default() += 1;
        }
    }
    counts
}
