//! Records which installation steps finished, in an append-only file of a private folder.

use std::{
    fs::TryLockError,
    io::{self, Read, Write},
    path::Path,
};

use ads_private_dir::ControlDir;
use serde::{Deserialize, Serialize};

const SCHEMA_VERSION: u64 = 1;

/// One line of the journal.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    schema_version: u64,
    step: String,
}

/// Opens the folder of the journal, creating it private when its parent exists; one that
/// another account can use is refused.
pub(crate) fn open(folder: &Path) -> io::Result<ControlDir> {
    ControlDir::open_user_owned(folder, true)
}

/// The steps recorded in `file`, oldest first; none when the file does not exist. A file that
/// is not the user's own, is damaged or has another schema version is an error.
pub(crate) fn completed(dir: &ControlDir, file: &str) -> io::Result<Vec<String>> {
    let mut journal = match dir.open_private_file(file) {
        Ok(journal) => journal,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    journal.read_to_end(&mut bytes)?;
    parse(&dir.path().join(file), &bytes)
}

/// Adds `step` to the end of the journal and flushes it to disk. Earlier lines are never
/// rewritten, a recorded step is not added again, and a refused journal is left as it is.
pub(crate) fn append(dir: &ControlDir, file: &str, step: &str) -> io::Result<()> {
    if step.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an installation step needs an id",
        ));
    }
    // Checks owner and access before the file is opened for writing.
    let missing = match dir.open_private_file(file) {
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(error),
    };
    completed(dir, file)?;
    let mut journal = dir.lock_file(file)?;
    journal.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "another process is writing the installation journal",
        ),
        TryLockError::Error(error) => error,
    })?;
    // Read again under the lock; this also leaves the position at the end.
    let mut bytes = Vec::new();
    journal.read_to_end(&mut bytes)?;
    if parse(&dir.path().join(file), &bytes)?
        .iter()
        .any(|done| done == step)
    {
        return sync_duplicate(|| journal.sync_all());
    }
    let mut line = serde_json::to_vec(&Entry {
        schema_version: SCHEMA_VERSION,
        step: step.to_owned(),
    })?;
    line.push(b'\n');
    journal.write_all(&line)?;
    journal.sync_all().and_then(|()| {
        if missing {
            dir.sync_directory()
        } else {
            Ok(())
        }
    })
}

fn sync_duplicate(sync: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    sync()
}

/// The steps of `plan` not yet recorded, in plan order.
pub(crate) fn remaining<'a>(plan: &[&'a str], completed: &[String]) -> Vec<&'a str> {
    plan.iter()
        .copied()
        .filter(|step| !completed.iter().any(|done| done == step))
        .collect()
}

fn parse(path: &Path, bytes: &[u8]) -> io::Result<Vec<String>> {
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
    let mut steps: Vec<String> = Vec::new();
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
        if entry.step.is_empty() || steps.contains(&entry.step) {
            return Err(refuse(number, "is corrupt"));
        }
        steps.push(entry.step);
    }
    Ok(steps)
}

#[cfg(test)]
#[path = "journal_tests.rs"]
mod tests;
