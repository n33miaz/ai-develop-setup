//! Record of a call that matched a role rule, and the count of those records over some days.
//! Pure: the caller gives the time, and nothing is read or written here.

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Deserializer, de};

use super::policy::{Decision, Mode, Role, Rule};
use super::shell::{Dialect, word_ranges};
use crate::memory_event::redact;

const DAY_SECONDS: i64 = 86_400;
/// Ceiling of `EventSettings::fragment_chars`, in characters.
const MAX_FRAGMENT_CHARS: usize = 200;
/// Longest extension kept, in characters.
const MAX_KIND_CHARS: usize = 8;
/// Substitutions nested deeper than this make the command incomplete.
const DEPTH: u32 = 8;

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
    /// The command and the dialect of its shell, when it is known.
    Command(&'a str, Option<Dialect>),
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
                Subject::Command(command, dialect) => first_words(command, dialect, max),
                Subject::Edit(path) => file_kind(path, max),
            },
        })
    }
}

/// The leading plain words within `max` characters. Without a known dialect, the shorter of the
/// answers of both.
fn first_words(command: &str, dialect: Option<Dialect>, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    // Redaction first: half of a secret has no known shape.
    let command = redact(command);
    match dialect {
        Some(dialect) => words_in(&command, dialect, max),
        None => {
            let posix = words_in(&command, Dialect::Posix, max);
            let powershell = words_in(&command, Dialect::Powershell, max);
            if powershell.len() < posix.len() {
                powershell
            } else {
                posix
            }
        }
    }
}

/// Always without the last plain word of the command, and at most one word of an incomplete one.
/// Ends before the first word that is not plain, such as a path or a masked value, and before
/// anything between two words that is not blank, such as a redirection.
fn words_in(command: &str, dialect: Dialect, max: usize) -> String {
    let (words, incomplete) = word_ranges(command, dialect, DEPTH);
    // A word that touches a separator, as in `push;`, is not plain either.
    let plain = |word: &Range<usize>| {
        is_plain(&command[word.clone()])
            && !command[word.end..].starts_with(|c: char| !c.is_whitespace())
    };
    let last = words
        .iter()
        .rposition(|word| plain(word) && command[word.clone()].contains(char::is_alphanumeric))
        .unwrap_or(0);
    let last = if incomplete { last.min(1) } else { last };
    let mut kept = String::new();
    let mut left = max;
    let mut end = 0;
    for word in &words[..last] {
        let text = &command[word.clone()];
        let needed = text.chars().count() + usize::from(!kept.is_empty());
        if !plain(word) || !command[end..word.start].trim().is_empty() || needed > left {
            break;
        }
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(text);
        left -= needed;
        end = word.end;
    }
    kept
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
