//! Appends one event of the core for each call the role check denies or warns about, as a JSON
//! line in a private folder. Nothing of a restricted folder is written, and in doubt nothing is.

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ads_core::role_check::event::{Folder, RoleEvent, Subject};
use ads_private_dir::{ControlDir, Identity, is_network_path};

use crate::compaction_hook::{join, resolve, restricted_folders};
use crate::role_hook::{Answer, Settings, Target};

const FILE_NAME: &str = "role-events.jsonl";
/// Most words of a command looked up on the disk; a longer one is not recorded.
const MAX_WORDS: usize = 1000;
const ATTEMPTS: u32 = 40;
const PAUSE: Duration = Duration::from_millis(5);

#[derive(Default)]
pub(crate) struct LogOptions {
    pub(crate) folder: Option<String>,
    pub(crate) instructions: Option<String>,
}

/// Why an event was not written. It never carries the command or a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotLogged {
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
    // A short wait only: the tool waits for this program.
    let locked = (0..ATTEMPTS).any(|_| {
        let locked = file.try_lock().is_ok();
        if !locked {
            thread::sleep(PAUSE);
        }
        locked
    });
    if !locked {
        return Err(NotLogged::File);
    }
    let mut line = serde_json::to_string(event).or(Err(NotLogged::File))?;
    line.push('\n');
    file.seek(SeekFrom::End(0))
        .and_then(|_| file.write_all(line.as_bytes()))
        .or(Err(NotLogged::File))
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
    let cwd = resolve(Path::new(answer.cwd.as_deref()?))?.0;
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
            let named = folders
                .iter()
                .any(|folder| folder.last().is_none_or(|name| text.contains(name)));
            let words: Vec<&str> = command
                .split(|c: char| c.is_whitespace() || "\"'=;&|()<>".contains(c))
                .filter(|word| !word.is_empty())
                .collect();
            let reached = || {
                words.iter().any(|word| {
                    let path = join(&cwd, Path::new(word));
                    let found = path.and_then(|path| resolve(&path));
                    found.is_some_and(|(path, _)| inside(&path))
                })
            };
            Some(!named && words.len() <= MAX_WORDS && !reached())
        }
    }
}

/// The components in lower case: a case that differs only hides more.
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}
