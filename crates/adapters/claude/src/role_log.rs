//! Appends one event of the core for each call the role check denies or warns about, as a JSON
//! line in a private folder. Nothing of a restricted folder is written, and in doubt nothing is.

use std::fs::{File, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ads_core::role_check::event::{Folder, RoleEvent, Subject, folder_word, summarize};
use ads_core::role_check::policy::{Mode, Role, Rule};
use ads_private_dir::{ControlDir, Identity, is_network_path};
use serde::Serialize;

use crate::compaction_hook::{join, resolve, restricted_folders};
use crate::role_hook::{Answer, Settings, Target};

const FILE_NAME: &str = "role-events.jsonl";
/// Most words of a command looked up on the disk; a longer one is not recorded.
const MAX_WORDS: usize = 1000;
const ATTEMPTS: u32 = 40;
const PAUSE: Duration = Duration::from_millis(5);
const MAX_SUMMARY_BYTES: u64 = 8 << 20;

/// The bounded counts for one role, rule and mode in a summary window.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RoleEventCount {
    pub role: Role,
    pub rule: Rule,
    pub mode: Mode,
    pub count: u64,
}

/// A summary of the event log over the requested number of days.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RoleEventSummary {
    pub days: u32,
    pub counts: Vec<RoleEventCount>,
    pub skipped_records: u64,
}

/// Why a summary could not be read. It never carries a path or event contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryError {
    Folder,
    File,
    TooLarge,
    InvalidEvent,
}

/// Reads and summarizes the private event log without allowing an unbounded read.
pub fn summarize_dir(folder: &Path, now: i64, days: u32) -> Result<RoleEventSummary, SummaryError> {
    if !(1..=3650).contains(&days) || !folder.is_absolute() || is_network_path(folder) {
        return Err(SummaryError::Folder);
    }
    let empty = RoleEventSummary {
        days,
        counts: Vec::new(),
        skipped_records: 0,
    };
    let local = Identity::current().map_err(|_| SummaryError::Folder)?;
    let folder = match ControlDir::open_existing(folder, &local) {
        Ok(folder) => folder,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty),
        Err(_) => return Err(SummaryError::Folder),
    };
    let file = match folder.open_private_file(FILE_NAME) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty),
        Err(_) => return Err(SummaryError::File),
    };
    // An event may be half written while another process holds the file.
    if !patiently(|| file.try_lock_shared()) {
        return Err(SummaryError::File);
    }
    if file.metadata().map_err(|_| SummaryError::File)?.len() > MAX_SUMMARY_BYTES {
        return Err(SummaryError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(MAX_SUMMARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SummaryError::File)?;
    if bytes.len() as u64 > MAX_SUMMARY_BYTES {
        return Err(SummaryError::TooLarge);
    }
    summarize_bytes(&bytes, now, days)
}

fn summarize_bytes(bytes: &[u8], now: i64, days: u32) -> Result<RoleEventSummary, SummaryError> {
    let mut events = Vec::new();
    let mut skipped_records = 0;
    for line in bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        match serde_json::from_slice::<RoleEvent>(line) {
            Ok(event) => events.push(event),
            Err(_) => skipped_records += 1,
        }
    }
    let counts = summarize(&events, now, days)
        .into_iter()
        .map(|((role, rule, mode), count)| RoleEventCount {
            role,
            rule,
            mode,
            count,
        })
        .collect();
    Ok(RoleEventSummary {
        days,
        counts,
        skipped_records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_recorded_lines_within_the_window() {
        let recent = RoleEvent {
            at: 950_000,
            role: Role::Worker,
            rule: Rule::Publish,
            mode: Mode::Deny,
            fragment: String::new(),
        };
        let old = RoleEvent {
            at: 0,
            ..recent.clone()
        };
        let bytes = format!(
            "{}\n{}\n",
            serde_json::to_string(&recent).unwrap(),
            serde_json::to_string(&old).unwrap()
        );
        let summary = summarize_bytes(bytes.as_bytes(), 1_000_000, 1).unwrap();
        assert_eq!(summary.days, 1);
        assert_eq!(
            summary.counts,
            [RoleEventCount {
                role: Role::Worker,
                rule: Rule::Publish,
                mode: Mode::Deny,
                count: 1
            }]
        );
    }

    #[test]
    fn summarizes_valid_records_after_an_incomplete_record() {
        let event = RoleEvent {
            at: 950_000,
            role: Role::Worker,
            rule: Rule::Publish,
            mode: Mode::Deny,
            fragment: String::new(),
        };
        let bytes = format!("{{\"at\":1\n{}\n", serde_json::to_string(&event).unwrap());

        let summary = summarize_bytes(bytes.as_bytes(), 1_000_000, 1).unwrap();

        assert_eq!(summary.counts[0].count, 1);
        assert_eq!(summary.skipped_records, 1);
    }
}

#[derive(Default)]
pub(crate) struct LogOptions {
    pub(crate) folder: Option<String>,
    pub(crate) instructions: Option<String>,
    /// One of the two options is repeated or has no value.
    pub(crate) invalid: bool,
}

/// Why an event was not written. It never carries the command or a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotLogged {
    /// An option of the log is repeated or has no value.
    Arguments,
    /// The restricted folders are unknown, so no call can be told from one of theirs.
    Instructions,
    /// The folder of the log is not an absolute private one that can be used.
    Folder,
    /// The log cannot be opened, locked or written.
    File,
}

/// Does nothing without `--events`, and for a call of a restricted folder.
pub fn record(answer: &Answer, settings: &Settings) -> Result<(), NotLogged> {
    let options = settings.log();
    if options.invalid {
        return Err(NotLogged::Arguments);
    }
    let Some(folder) = &options.folder else {
        return Ok(());
    };
    let restricted = options
        .instructions
        .as_deref()
        .and_then(|file| restricted_folders(file).ok())
        .ok_or(NotLogged::Instructions)?;
    let subject = match &answer.target {
        Target::Command(command) => Subject::Command(command),
        Target::File(path) => Subject::Edit(path),
    };
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    let event = RoleEvent::new(
        settings.policy().events(),
        at,
        settings.role(),
        answer.decision,
        subject,
        folder_of(answer, &restricted),
    );
    match event {
        Some(event) => append(Path::new(folder), &event),
        None => Ok(()),
    }
}

fn append(folder: &Path, event: &RoleEvent) -> Result<(), NotLogged> {
    if !folder.is_absolute() || is_network_path(folder) {
        return Err(NotLogged::Folder);
    }
    let folder = Identity::current()
        .and_then(|local| ControlDir::open(folder, &local))
        .or(Err(NotLogged::Folder))?;
    let mut file = folder.lock_file(FILE_NAME).or(Err(NotLogged::File))?;
    if !patiently(|| file.try_lock()) {
        return Err(NotLogged::File);
    }
    let mut line = serde_json::to_string(event).or(Err(NotLogged::File))?;
    line.push('\n');
    // A write that failed halfway leaves a line without its end.
    if is_cut(&mut file).or(Err(NotLogged::File))? {
        line.insert(0, '\n');
    }
    file.seek(SeekFrom::End(0))
        .and_then(|_| file.write_all(line.as_bytes()))
        .or(Err(NotLogged::File))
}

/// Whether the lock was taken. A short wait only: the tool waits for this program.
fn patiently(attempt: impl Fn() -> Result<(), TryLockError>) -> bool {
    (0..ATTEMPTS).any(|_| {
        let locked = attempt().is_ok();
        if !locked {
            thread::sleep(PAUSE);
        }
        locked
    })
}

fn is_cut(file: &mut File) -> io::Result<bool> {
    if file.seek(SeekFrom::End(0))? == 0 {
        return Ok(false);
    }
    let mut last = [0];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last != *b"\n")
}

fn folder_of(answer: &Answer, restricted: &[String]) -> Folder {
    if restricted.is_empty() || is_open(answer, restricted) == Some(true) {
        Folder::Open
    } else {
        Folder::Restricted
    }
}

/// `None` when it cannot be told.
fn is_open(answer: &Answer, restricted: &[String]) -> Option<bool> {
    let folders: Vec<Vec<String>> = restricted
        .iter()
        .map(|folder| parts(Path::new(folder)))
        .collect();
    let inside = |path: &Path| {
        let path = parts(path);
        folders.iter().any(|folder| path.starts_with(folder))
    };
    // A relative or missing folder cannot be placed for certain.
    let cwd = Path::new(answer.cwd.as_deref()?);
    let (cwd, exists) = resolve(cwd.is_absolute().then_some(cwd)?)?;
    if !exists {
        return None;
    }
    if inside(&cwd) {
        return Some(false);
    }
    match &answer.target {
        Target::File(path) => {
            let path = resolve(&join(&cwd, Path::new(path))?)?.0;
            Some(!inside(&path))
        }
        Target::Command(command) => {
            // By name, so that a relative or differently written path counts too.
            let text = command.replace('\\', "/").to_lowercase();
            // A shell also reads a name with escapes as the name without them: the backtick of
            // PowerShell, then also the backslash of the others.
            let unticked = command.replace('`', "");
            let unescaped = unticked.replace('\\', "");
            let slashed = unticked.replace('\\', "/").to_lowercase();
            let plain = unescaped.to_lowercase();
            let named = folders.iter().any(|folder| {
                folder.last().is_none_or(|name| {
                    [&text, &slashed, &plain]
                        .iter()
                        .any(|form| form.contains(name))
                })
            });
            let words = words(command);
            let read = [self::words(&unticked), self::words(&unescaped)].concat();
            let moved = words
                .iter()
                .chain(&read)
                .any(|word| folder_word(word).is_some());
            if named || words.len() > MAX_WORDS || moved {
                return Some(false);
            }
            let found = |word: &str| {
                let path = join(&cwd, Path::new(word));
                path.and_then(|path| resolve(&path))
                    .map(|(path, _)| inside(&path))
            };
            // A word that cannot be looked up may be inside; without its escapes a Windows path
            // is no longer one, so only what is found counts there.
            let reached = words
                .iter()
                .any(|word| *word != "/dev/null" && found(word).unwrap_or(true))
                || read.iter().any(|word| found(word) == Some(true));
            Some(!reached)
        }
    }
}

fn words(command: &str) -> Vec<&str> {
    command
        .split(|c: char| c.is_whitespace() || "\"'=;&|()<>".contains(c))
        .filter(|word| !word.is_empty())
        .collect()
}

/// The components in lower case: a case that differs only hides more.
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}
