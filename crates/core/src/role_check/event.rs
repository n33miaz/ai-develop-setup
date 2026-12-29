//! Record of a call that matched a role rule, and the count of those records over some days.
//! Pure: the caller gives the time, and nothing is read or written here.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, de};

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
    /// The text of the command.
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

/// Serialized as one object of a line of the event log.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RoleEvent {
    /// Seconds since the Unix epoch.
    pub at: i64,
    pub role: Role,
    pub rule: Rule,
    pub mode: Mode,
    /// The plain start of a command, never all of it, or the kind of the edited file;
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

/// The whole words, within `max` characters, of the start of the command that has only ASCII
/// letters, digits, `-`, `_` and spaces. The same for every shell: nothing is parsed.
fn first_words(command: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    // Redaction first: half of a secret has no known shape.
    let command = redact(command);
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ');
    let end = command.find(|c| !is_plain(c)).unwrap_or(command.len());
    let mut words: Vec<&str> = command[..end].split_ascii_whitespace().collect();
    // The last word may be cut, or end the command.
    words.pop();
    // What follows one of these names a folder, also when it has no separator.
    if let Some((at, named)) = words
        .iter()
        .enumerate()
        .find_map(|(at, word)| Some((at, folder_word(word)?)))
    {
        words.truncate(at + usize::from(named == FolderWord::BeforeFolder));
    }
    let mut kept = String::new();
    for word in words {
        let space = usize::from(!kept.is_empty());
        if kept.len() + space + word.len() > max {
            break;
        }
        if space == 1 {
            kept.push(' ');
        }
        kept.push_str(word);
    }
    kept
}

/// How a word of a command names another folder than the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderWord {
    /// The folder comes in the words after it.
    BeforeFolder,
    /// The word itself holds the folder, as in `-Cfolder`.
    WithFolder,
}

/// `None` for any other word. A `C` in a group of short options counts too, as in `env -iCfolder`.
pub fn folder_word(word: &str) -> Option<FolderWord> {
    let options = ["--git-dir", "--work-tree", "--directory", "--chdir"];
    let commands = [
        "cd",
        "chdir",
        "pushd",
        "sl",
        "set-location",
        "push-location",
    ];
    let short = word.strip_prefix('-').filter(|rest| !rest.starts_with('-'));
    if let Some((_, folder)) = short.and_then(|rest| rest.split_once('C')) {
        return Some(if folder.is_empty() {
            FolderWord::BeforeFolder
        } else {
            FolderWord::WithFolder
        });
    }
    let named =
        options.contains(&word) || commands.iter().any(|name| word.eq_ignore_ascii_case(name));
    named.then_some(FolderWord::BeforeFolder)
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
