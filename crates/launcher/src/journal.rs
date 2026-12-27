//! Records the result of each installation step in an append-only file of a private folder.

use std::{
    fmt,
    fs::{File, TryLockError},
    io::{self, Read, Seek, Write},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
};

use ads_private_dir::ControlDir;
use serde::{Deserialize, Serialize};

const SCHEMA_VERSION: u64 = 1;

#[cfg(test)]
std::thread_local! {
    pub(crate) static SYNC_FILE_FAILURE: std::cell::Cell<Option<io::Error>> =
        const { std::cell::Cell::new(None) };
    /// The next append writes only half of its line and then fails with this error.
    pub(crate) static PARTIAL_WRITE_FAILURE: std::cell::Cell<Option<io::Error>> =
        const { std::cell::Cell::new(None) };
}

#[derive(Debug)]
pub(crate) struct FileSyncError(io::Error);

impl fmt::Display for FileSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "file sync failed: {}", self.0)
    }
}

impl std::error::Error for FileSyncError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Done,
    AlreadyDone,
    SkippedNeedsBackup,
    Failed,
}

impl Outcome {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::AlreadyDone => "already_done",
            Self::SkippedNeedsBackup => "skipped_needs_backup",
            Self::Failed => "failed",
        }
    }

    fn completes(self) -> bool {
        matches!(self, Self::Done | Self::AlreadyDone)
    }
}

/// One line of the journal.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    schema_version: u64,
    step: String,
    outcome: Outcome,
    detail: Option<String>,
}

/// Opens the folder of the journal, which must exist; one that another account can use is
/// refused. The journal never creates the folder its steps are meant to create.
pub(crate) fn open(folder: &Path) -> io::Result<ControlDir> {
    ControlDir::open_user_owned(folder, false)
}

/// The journal as it was read. Its file stays open, so that a removal can be given its identity.
pub(crate) struct Journal {
    pub(crate) file: File,
    path: PathBuf,
    bytes: Vec<u8>,
}

impl Journal {
    /// `None` when the file does not exist; one that is not the user's own is an error.
    pub(crate) fn read(dir: &ControlDir, file: &str) -> io::Result<Option<Self>> {
        let mut journal = match dir.open_shared_file(file) {
            Ok(journal) => journal,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        journal.read_to_end(&mut bytes)?;
        Ok(Some(Self {
            file: journal,
            path: dir.path().join(file),
            bytes,
        }))
    }

    /// See `completed`.
    pub(crate) fn completed(&self) -> io::Result<Vec<String>> {
        let steps = parse(&self.path, &self.bytes)?;
        Ok(steps.into_iter().map(|entry| entry.step).collect())
    }

    /// See `completion_details`.
    pub(crate) fn completion_details(&self, step: &str) -> io::Result<Vec<String>> {
        activation_history(&self.path, &self.bytes, step)
    }
}

/// The steps whose latest result in `file` is `done` or `already_done`, in the order they first
/// completed; none when the file does not exist. A file that is not the user's own, is damaged
/// or has another schema version is an error.
pub(crate) fn completed(dir: &ControlDir, file: &str) -> io::Result<Vec<String>> {
    Journal::read(dir, file)?.map_or_else(|| Ok(Vec::new()), |journal| journal.completed())
}

/// The details `step` completed with, oldest first, one per completion, with a repeat of the
/// previous detail dropped. A failure naming the same detail cancels the preceding completion.
/// Without a detail or a file there is nothing to report. An invalid or unowned file is refused.
pub(crate) fn completion_details(
    dir: &ControlDir,
    file: &str,
    step: &str,
) -> io::Result<Vec<String>> {
    let journal = Journal::read(dir, file)?;
    journal.map_or_else(
        || Ok(Vec::new()),
        |journal| journal.completion_details(step),
    )
}

fn activation_history(path: &Path, bytes: &[u8], step: &str) -> io::Result<Vec<String>> {
    let mut details: Vec<String> = Vec::new();
    for entry in lines(path, bytes)? {
        if entry.step != step {
            continue;
        }
        if let Some(detail) = entry.detail {
            if entry.outcome.completes() && details.last() != Some(&detail) {
                details.push(detail);
            } else if entry.outcome == Outcome::Failed && details.last() == Some(&detail) {
                details.pop();
            }
        }
    }
    Ok(details)
}

/// Adds the result of `step` to the end of the journal and flushes it to disk. Earlier lines are
/// never rewritten, every attempt gets its own line, and a refused journal is left as it is. A
/// line whose flush failed stays in the file and counts, although the call returns the error; one
/// that was only partly written is removed.
pub(crate) fn append(
    dir: &ControlDir,
    file: &str,
    step: &str,
    outcome: Outcome,
    detail: Option<&str>,
) -> io::Result<()> {
    if step.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an installation step needs an id",
        ));
    }
    Locked::open(dir, file)?.append(step, outcome, detail)
}

/// The journal file while this process holds its lock; dropping it releases the lock.
struct LockedFile(File);

impl Deref for LockedFile {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl DerefMut for LockedFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

impl Drop for LockedFile {
    // Closing is not enough: a child process started meanwhile may still hold a copy of the
    // handle, and the lock would last as long as that copy.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

// Only the Windows shortcut step reads what a locked journal recorded.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Locked<'a> {
    dir: &'a ControlDir,
    path: PathBuf,
    file: LockedFile,
    completed: Vec<Entry>,
    receipts: Vec<(String, String)>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl<'a> Locked<'a> {
    pub(crate) fn open(dir: &'a ControlDir, file: &str) -> io::Result<Self> {
        // Checks owner and access before the file is opened for writing; its content is read only
        // under the lock, since Windows refuses to read bytes another writer has locked.
        match dir.open_private_file(file) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let journal = dir.lock_file(file)?;
        journal.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                "another process is writing the installation journal",
            ),
            TryLockError::Error(error) => error,
        })?;
        let mut journal = LockedFile(journal);
        // Read again under the lock; this also leaves the position at the end.
        let mut bytes = Vec::new();
        journal.read_to_end(&mut bytes)?;
        let path = dir.path().join(file);
        let completed = parse(&path, &bytes)?;
        Ok(Self {
            dir,
            path,
            file: journal,
            completed,
            receipts: receipts(&bytes),
        })
    }

    /// `None` when `step` is not completed; `Some(detail)` with the latest completion's detail.
    pub(crate) fn completed_detail(&self, step: &str) -> Option<Option<&str>> {
        self.completed
            .iter()
            .find(|entry| entry.step == step)
            .map(|entry| entry.detail.as_deref())
    }

    pub(crate) fn completion_details(&mut self, step: &str) -> io::Result<Vec<String>> {
        self.file.rewind()?;
        let mut bytes = Vec::new();
        self.file.read_to_end(&mut bytes)?;
        activation_history(&self.path, &bytes, step)
    }

    /// The details `step` completed with, latest first. A later failure keeps them, since it does
    /// not undo what was created; a completion without a detail discards them.
    pub(crate) fn receipts<'s>(&'s self, step: &'s str) -> impl Iterator<Item = &'s str> {
        self.receipts
            .iter()
            .rev()
            .filter(move |(recorded, _)| recorded == step)
            .map(|(_, detail)| detail.as_str())
    }

    pub(crate) fn append(
        mut self,
        step: &str,
        outcome: Outcome,
        detail: Option<&str>,
    ) -> io::Result<()> {
        self.append_entry(step, outcome, detail)
    }

    /// Appends while the caller retains the lock across multiple entries.
    pub(crate) fn append_entry(
        &mut self,
        step: &str,
        outcome: Outcome,
        detail: Option<&str>,
    ) -> io::Result<()> {
        if step.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an installation step needs an id",
            ));
        }
        let journal = &mut self.file;
        let mut line = serde_json::to_vec(&Entry {
            schema_version: SCHEMA_VERSION,
            step: step.to_owned(),
            outcome,
            detail: detail.map(str::to_owned),
        })?;
        line.push(b'\n');
        let start = journal.stream_position()?;
        let write_line = |file: &mut File| file.write_all(&line);
        #[cfg(test)]
        let write_line = |file: &mut File| match PARTIAL_WRITE_FAILURE.take() {
            Some(error) => file.write_all(&line[..line.len() / 2]).and(Err(error)),
            None => write_line(file),
        };
        if let Err(error) = write_line(journal) {
            // Half a line would make every later read refuse the whole journal.
            return Err(match truncate(journal, start) {
                Ok(()) => error,
                Err(undo) => io::Error::new(
                    error.kind(),
                    format!("{error}; the incomplete line could not be removed: {undo}"),
                ),
            });
        }
        let sync_file = || journal.sync_all();
        #[cfg(test)]
        let sync_file = || SYNC_FILE_FAILURE.take().map_or_else(sync_file, Err);
        sync_file().map_err(|error| io::Error::new(error.kind(), FileSyncError(error)))?;
        // Every append, not only the one that created the file: an earlier flush may have failed.
        self.dir.sync_directory()
    }
}

/// Cuts the locked journal back to `end`, where the next line will be written.
fn truncate(journal: &mut File, end: u64) -> io::Result<()> {
    journal.set_len(end)?;
    journal.seek(io::SeekFrom::Start(end))?;
    journal.sync_all()
}

/// The steps of `plan` not yet completed, in plan order.
pub(crate) fn remaining<'a>(plan: &[&'a str], completed: &[String]) -> Vec<&'a str> {
    plan.iter()
        .copied()
        .filter(|step| !completed.iter().any(|done| done == step))
        .collect()
}

/// Reads the history of a journal that `parse` already accepted.
fn receipts(bytes: &[u8]) -> Vec<(String, String)> {
    let mut receipts = Vec::new();
    for entry in bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Entry>(line).ok())
        .filter(|entry| entry.outcome.completes())
    {
        match entry.detail {
            Some(detail) => receipts.push((entry.step, detail)),
            None => receipts.retain(|(step, _)| *step != entry.step),
        }
    }
    receipts
}

fn parse(path: &Path, bytes: &[u8]) -> io::Result<Vec<Entry>> {
    let mut steps: Vec<Entry> = Vec::new();
    for entry in lines(path, bytes)? {
        let known = steps.iter().position(|done| done.step == entry.step);
        match (entry.outcome.completes(), known) {
            (true, None) => steps.push(entry),
            (true, Some(index)) => steps[index] = entry,
            (false, Some(index)) => {
                steps.remove(index);
            }
            _ => {}
        }
    }
    Ok(steps)
}

/// Every line of the journal in order, each checked; an unusable line refuses the whole file.
fn lines(path: &Path, bytes: &[u8]) -> io::Result<Vec<Entry>> {
    let refuse = |line: usize, reason: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "installation journal {} line {line} {reason}; nothing was skipped: move the \
                 file elsewhere to run every step again",
                path.display()
            ),
        )
    };
    let mut entries = Vec::new();
    // An empty file is what an interrupted first append leaves: no step is recorded.
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let number = index + 1;
        let Some(line) = line.strip_suffix(b"\n") else {
            return Err(refuse(number, "is incomplete"));
        };
        let value: serde_json::Value =
            serde_json::from_slice(line).map_err(|_| refuse(number, "is corrupt"))?;
        match value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
        {
            Some(SCHEMA_VERSION) => {}
            Some(_) => return Err(refuse(number, "has an unknown schema version")),
            None => return Err(refuse(number, "is corrupt")),
        }
        // Parsed from the bytes again so that a repeated field is refused.
        let entry: Entry =
            serde_json::from_slice(line).map_err(|_| refuse(number, "is corrupt"))?;
        if entry.step.is_empty() {
            return Err(refuse(number, "is corrupt"));
        }
        entries.push(entry);
    }
    Ok(entries)
}

#[cfg(test)]
#[path = "journal_tests.rs"]
mod tests;
