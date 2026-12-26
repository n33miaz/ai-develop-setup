//! Record of a call that matched a role rule, and the count of those records over some days.
//! Pure: the caller gives the time, and nothing is read or written here.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, de};

use super::policy::{Decision, Mode, Role, Rule};
use crate::memory_event::{MARK, redact};

const DAY_SECONDS: i64 = 86_400;

/// The `[events]` table of the role policy.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct EventSettings {
    /// Longest fragment, in characters; zero keeps none.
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
    if value > 200 {
        return Err(de::Error::custom("fragment_chars must be at most 200"));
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
    /// Never the full command or path; may be empty.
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
        let max = settings.fragment_chars;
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

/// The first whole words within `max` characters, always without the last word of the command.
/// Ends right after the first mask, even inside a word: what follows may belong to the same value.
fn first_words(command: &str, max: usize) -> String {
    // Redaction first: half of a secret has no known shape.
    let command = redact(command);
    let mut words = command
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .peekable();
    let mut kept = String::new();
    let mut left = max;
    while let Some(word) = words.next() {
        let masked = word.find(MARK).map(|at| &word[..at + MARK.len()]);
        let word = masked.unwrap_or(word);
        let needed = word.chars().count() + usize::from(!kept.is_empty());
        if words.peek().is_none() || needed > left {
            break;
        }
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(word);
        if masked.is_some() {
            break;
        }
        left -= needed;
    }
    kept
}

/// `*.rs` for a Rust file: folders and names of files may identify someone.
fn file_kind(path: &str, max: usize) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, kind))
            if !stem.is_empty()
                && !kind.is_empty()
                && kind.chars().all(char::is_alphanumeric)
                && kind.chars().count() + 2 <= max =>
        {
            format!("*.{kind}")
        }
        _ => String::new(),
    }
}

/// How many events each role, rule and mode had in the `days` that end at `now`, in seconds
/// since the Unix epoch. An event dated after `now` is left out.
pub fn summarize<'a>(
    events: impl IntoIterator<Item = &'a RoleEvent>,
    now: i64,
    days: u32,
) -> BTreeMap<(Role, Rule, Mode), u64> {
    let start = now.saturating_sub(i64::from(days) * DAY_SECONDS);
    let mut counts = BTreeMap::new();
    for event in events {
        if event.at > start && event.at <= now {
            *counts
                .entry((event.role, event.rule, event.mode))
                .or_default() += 1;
        }
    }
    counts
}
