//! Exporting records for the owner, to a file of JSON lines that is **not encrypted**.

use crate::store::{Filter, MemoryError, ProjectKey, Record, Store, file_error};
use ads_core::memory_layers::{CaptureEvent, MemoryLayersPolicy};
use ads_private_dir::{
    ControlDir, Identity, LeftName, is_network_path, is_plain_name, lacks_hard_links, left_name,
};
use ads_storage::{StorageError, cipher::CipherError};
use rusqlite::Row;
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::num::NonZeroU32;
use std::path::Path;

/// The format of the file, with its version; the first line has it.
pub const FORMAT: &str = "urn:ads:memory:export:1";
/// Events decrypted at a time.
pub const DEFAULT_PAGE_EVENTS: NonZeroU32 = NonZeroU32::new(32).unwrap();

/// Sessions whose exclusion is remembered, so that memory does not grow with the store.
const SESSIONS_KEPT: usize = 4096;

/// Categories only: never a path, an id or how many events were left out. A `LeftName` is a name
/// that the removal made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportError {
    TargetExists,
    /// The target is in a folder of `isolation.work_folders`.
    TargetExcluded,
    /// The target is in the folder that the caller reserves, or below it.
    TargetReserved,
    /// The export failed, and a file of it could not be removed from the target folder. That file
    /// is not encrypted. The name is the one the removal left it under, when it renamed it.
    FileLeft(Option<LeftName>),
    Store(MemoryError),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetExists => f.write_str("export: the target already exists"),
            Self::TargetExcluded => f.write_str("export: the policy excludes the target folder"),
            Self::TargetReserved => {
                f.write_str("export: the private folder of the memory takes no exports")
            }
            Self::FileLeft(left) => {
                f.write_str("export: failed, and left a file that is not encrypted")?;
                match left {
                    Some(left) => write!(f, ": {left}, in the folder of the target"),
                    None => Ok(()),
                }
            }
            Self::Store(error) => write!(f, "export: {error}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<MemoryError> for ExportError {
    fn from(error: MemoryError) -> Self {
        Self::Store(error)
    }
}

impl From<rusqlite::Error> for ExportError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// The original text may name the path, so only its category is kept, as the store gives it.
impl From<io::Error> for ExportError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::AlreadyExists => Self::TargetExists,
            _ => Self::Store(file_error(error)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exported {
    /// Events in the file.
    pub events: u64,
    /// Events that match the filter and are not in the file, because of `isolation`.
    pub left_out: u64,
}

#[derive(Serialize)]
struct Header<'a> {
    format: &'static str,
    encrypted: bool,
    notice: &'static str,
    events: u64,
    left_out: u64,
    filter: FilterLine<'a>,
}

#[derive(Serialize)]
struct FilterLine<'a> {
    session: Option<&'a str>,
    project: Option<String>,
    tool: Option<&'a str>,
    kind: Option<&'static str>,
    from_ms: Option<i64>,
    until_ms: Option<i64>,
    imported: Option<bool>,
}

#[derive(Serialize)]
struct EventLine<'a> {
    id: &'a str,
    session: &'a str,
    tool: &'a str,
    kind: &'static str,
    time_ms: i64,
    imported: bool,
    folder: Option<&'a str>,
    title: &'a str,
    body: &'a str,
}

/// The names of the policy.
fn kind_name(kind: CaptureEvent) -> &'static str {
    match kind {
        CaptureEvent::Start => "start",
        CaptureEvent::Prompt => "prompt",
        CaptureEvent::Tool => "tool",
        CaptureEvent::Failure => "failure",
        CaptureEvent::Stop => "stop",
        CaptureEvent::End => "end",
    }
}

/// Writes the events that match `filter` to the new file `target`, one JSON object per line and
/// newest first, after a first line with the format, the counts and the filter.
///
/// **The file is not encrypted**: whoever reads it reads the prompts, commands and folders. Only
/// the user has access to it, and its folder must exist and be private in the same way.
///
/// With a non-empty `isolation.work_folders`, what is left out is counted, and does not depend on
/// the recorder being on:
/// - a session with any event in one of those folders, or in a folder that is unknown or cannot
///   be judged, is left out whole, also when the filter does not select that event. This includes
///   an imported session with a single event without a folder;
/// - with `isolation.drop_mentions`, an event whose title or body cites one of those folders is
///   left out alone, as it is not recorded either.
///
/// The target appears only when it is complete, and an existing one is never replaced. A failure
/// leaves no file, or is `FileLeft`.
/// Everything is read in one transaction, so what others write meanwhile is not in the file.
pub fn export(
    store: &Store,
    policy: &MemoryLayersPolicy,
    filter: &Filter,
    target: &Path,
    page_events: NonZeroU32,
) -> Result<Exported, ExportError> {
    export_outside(store, policy, filter, target, page_events, None)
}

/// As [`export`], but refuses a target in `reserved` or below it, by the real paths of both:
/// whoever owns that folder may replace or remove what is in it.
pub fn export_outside(
    store: &Store,
    policy: &MemoryLayersPolicy,
    filter: &Filter,
    target: &Path,
    page_events: NonZeroU32,
    reserved: Option<&ControlDir>,
) -> Result<Exported, ExportError> {
    let (folder, name) = hold_folder(policy, target, reserved)?;
    if folder.has_entry(name)? {
        return Err(ExportError::TargetExists);
    }
    let mut partial = Partial::create(&folder)?;
    let done = write_file(store, policy, filter, page_events, &partial.file)
        .and_then(|exported| partial.publish(name).map(|()| exported));
    if done.is_err()
        && let Err(error) = partial.remove()
    {
        return Err(match done {
            Err(named @ ExportError::FileLeft(Some(_))) => named,
            _ => file_left(error),
        });
    }
    done
}

fn file_left(error: io::Error) -> ExportError {
    ExportError::FileLeft(left_name(&error))
}

fn write_file(
    store: &Store,
    policy: &MemoryLayersPolicy,
    filter: &Filter,
    page_events: NonZeroU32,
    file: &File,
) -> Result<Exported, ExportError> {
    let mut out = BufWriter::new(file);
    let snapshot = store.connection.unchecked_transaction()?;
    // The widest counts keep the place of the first line, which is known only at the end.
    let place = header(filter, u64::MAX, u64::MAX)?.len();
    write_spaces(&mut out, place)?;
    out.write_all(b"\n")?;
    let exported = write_events(store, policy, filter, page_events.get(), &mut out)?;
    drop(snapshot);
    out.seek(SeekFrom::Start(0))?;
    let first = header(filter, exported.events, exported.left_out)?;
    out.write_all(first.as_bytes())?;
    write_spaces(&mut out, place - first.len())?;
    let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    file.sync_all()?;
    Ok(exported)
}

/// The width of a format counts characters, not bytes, and has a limit.
fn write_spaces(out: &mut impl Write, bytes: usize) -> io::Result<()> {
    io::copy(&mut io::repeat(b' ').take(bytes as u64), out).map(drop)
}

fn header(filter: &Filter, events: u64, left_out: u64) -> Result<String, ExportError> {
    let hex = |key: ProjectKey| key.0.iter().map(|byte| format!("{byte:02x}")).collect();
    let line = Header {
        format: FORMAT,
        encrypted: false,
        notice: "this file is not encrypted",
        events,
        left_out,
        filter: FilterLine {
            session: filter.session.as_deref(),
            project: filter.project.map(hex),
            tool: filter.tool.as_deref(),
            kind: filter.kind.map(kind_name),
            from_ms: filter.from_ms,
            until_ms: filter.until_ms,
            imported: filter.imported,
        },
    };
    Ok(serde_json::to_string(&line).map_err(io::Error::from)?)
}

fn write_events(
    store: &Store,
    policy: &MemoryLayersPolicy,
    filter: &Filter,
    page_events: u32,
    out: &mut impl Write,
) -> Result<Exported, ExportError> {
    let projects = Projects::judge(store, policy, page_events)?;
    let mut exported = Exported::default();
    let mut after: Option<(i64, String)> = None;
    let mut sessions = HashMap::new();
    loop {
        let from = after.as_ref().map(|(time_ms, id)| (*time_ms, id.as_str()));
        let page = store.page(filter, from, page_events)?;
        let Some(last) = page.last() else {
            return Ok(exported);
        };
        after = Some((last.time_ms, last.id.clone()));
        for record in &page {
            let left_out = match sessions.get(&record.session) {
                Some(entered) => *entered,
                None => {
                    let entered = projects.entered_by(&record.session)?;
                    if sessions.len() == SESSIONS_KEPT {
                        sessions.clear();
                    }
                    sessions.insert(record.session.clone(), entered);
                    entered
                }
            };
            if left_out || policy.drops_mention(&record.title) || policy.drops_mention(&record.body)
            {
                exported.left_out += 1;
                continue;
            }
            write_event(out, record)?;
            exported.events += 1;
        }
    }
}

fn write_event(out: &mut impl Write, record: &Record) -> io::Result<()> {
    let line = EventLine {
        id: &record.id,
        session: &record.session,
        tool: &record.tool,
        kind: kind_name(record.kind),
        time_ms: record.time_ms,
        imported: record.imported,
        folder: record.folder.as_deref(),
        title: &record.title,
        body: &record.body,
    };
    serde_json::to_writer(&mut *out, &line)?;
    out.write_all(b"\n")
}

/// What the policy says about the folders of each project. Folders that differ only by a `..`
/// have one project, and the policy may exclude one and not the other.
struct Projects<'a> {
    store: &'a Store,
    policy: &'a MemoryLayersPolicy,
    page_events: u32,
    /// Values of the column `project` whose folders are all excluded. A folder that is unknown or
    /// relative has none, and is excluded when the policy lists some folder.
    excluded: Vec<Option<[u8; 32]>>,
    /// Projects with folders of both answers: the events of each session tell.
    mixed: Vec<[u8; 32]>,
}

impl<'a> Projects<'a> {
    fn judge(
        store: &'a Store,
        policy: &'a MemoryLayersPolicy,
        page_events: u32,
    ) -> Result<Self, ExportError> {
        let mut projects = Self {
            store,
            policy,
            page_events,
            excluded: Vec::new(),
            mixed: Vec::new(),
        };
        if !policy.in_work_folder("") {
            return Ok(projects);
        }
        projects.excluded.push(None);
        let sql = "SELECT DISTINCT project FROM event";
        let mut query = store.connection.prepare(sql)?;
        for key in query.query_and_then([], project_of)? {
            let Some(key) = key? else { continue };
            if !projects.has_folder(None, key, true)? {
                continue;
            }
            if projects.has_folder(None, key, false)? {
                projects.mixed.push(key);
            } else {
                projects.excluded.push(Some(key));
            }
        }
        Ok(projects)
    }

    /// Whether the project, in one session or in all, has a folder that is excluded, or one that
    /// is not. Reads until it finds one.
    fn has_folder(
        &self,
        session: Option<&str>,
        key: [u8; 32],
        excluded: bool,
    ) -> Result<bool, MemoryError> {
        let filter = Filter {
            session: session.map(str::to_owned),
            project: Some(ProjectKey(key)),
            ..Filter::default()
        };
        let mut after: Option<(i64, String)> = None;
        loop {
            let from = after.as_ref().map(|(time_ms, id)| (*time_ms, id.as_str()));
            let page = self.store.page(&filter, from, self.page_events)?;
            let Some(last) = page.last() else {
                return Ok(false);
            };
            after = Some((last.time_ms, last.id.clone()));
            let folders = page.iter().map(|record| record.folder.as_deref());
            let mut answers = folders.map(|f| self.policy.in_work_folder(f.unwrap_or_default()));
            if answers.any(|answer| answer == excluded) {
                return Ok(true);
            }
        }
    }

    /// Whether some event of the session is in an excluded folder.
    fn entered_by(&self, session: &str) -> Result<bool, ExportError> {
        if self.excluded.is_empty() {
            return Ok(false);
        }
        let sql = "SELECT DISTINCT project FROM event WHERE session = ?1";
        let mut query = self.store.connection.prepare(sql)?;
        for project in query.query_and_then([session], project_of)? {
            let project = project?;
            let entered = match project.filter(|key| self.mixed.contains(key)) {
                Some(key) => self.has_folder(Some(session), key, true)?,
                None => self.excluded.contains(&project),
            };
            if entered {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The column `project`, with the error of the store for a value of another size.
fn project_of(row: &Row<'_>) -> Result<Option<[u8; 32]>, MemoryError> {
    row.get("project")
        .map_err(|_| StorageError::Tampered.into())
}

/// The name of the database whose journal would have this name.
fn journal_of(name: &str) -> Option<&str> {
    let (file, suffix) = name.rsplit_once('-')?;
    let mut journals = ["journal", "wal", "shm"].iter();
    let named = journals.any(|known| suffix.eq_ignore_ascii_case(known));
    (named && !file.is_empty()).then_some(file)
}

/// Holds the folder of `target` and gives the name of the file in it, after the checks the store
/// makes for its own. Refuses a folder that the policy excludes, by its given path or by its real
/// one. The real one is that of the folder already held, so a link that changes meanwhile does not
/// separate the two. Refuses the name of a journal of a file in that folder, such as the store.
/// Creates nothing.
fn hold_folder<'a>(
    policy: &MemoryLayersPolicy,
    target: &'a Path,
    reserved: Option<&ControlDir>,
) -> Result<(ControlDir, &'a str), ExportError> {
    let name = target.file_name().and_then(|name| name.to_str());
    // A colon would name a stream of another file on Windows.
    let name = name.filter(|name| !name.contains(':'));
    // `file_name` drops a final separator or `.`, and with either the target names a folder.
    let given = target.as_os_str().as_encoded_bytes();
    let name = name.filter(|name| given.ends_with(name.as_bytes()));
    let folder = target.parent().filter(|_| target.is_absolute());
    let (Some(name), Some(folder)) = (name, folder) else {
        return Err(MemoryError::InvalidPath.into());
    };
    #[cfg(windows)]
    ads_private_dir::check_child_name(name).map_err(|_| MemoryError::InvalidPath)?;
    let given = folder.to_string_lossy();
    if given.replace('\\', "/").starts_with("//") || is_network_path(target) {
        return Err(MemoryError::NetworkPath.into());
    }
    if policy.in_work_folder(&given) {
        return Err(ExportError::TargetExcluded);
    }
    if !Identity::current()?.creates_as_user() {
        return Err(MemoryError::ElevatedSession.into());
    }
    let held = ControlDir::open_user_owned(folder, false)?;
    let real = held.real_path()?;
    if is_network_path(&real) {
        return Err(MemoryError::NetworkPath.into());
    }
    if policy.in_work_folder(&real.to_string_lossy()) {
        return Err(ExportError::TargetExcluded);
    }
    if let Some(reserved) = reserved
        && real.starts_with(reserved.real_path()?)
    {
        return Err(ExportError::TargetReserved);
    }
    // A store does not open beside a journal that is not its own. The held folder tells whether the
    // file of that journal is there, so no path to the store is resolved again.
    if let Some(file) = journal_of(name)
        && has_file(&held, file)?
    {
        return Err(MemoryError::InvalidPath.into());
    }
    Ok((held, name))
}

/// Whether the folder has an entry with this name. Windows may hold one that ordinary programs do
/// not find under its name, such as `out.`, so such a name is looked for in the list of the folder.
fn has_file(folder: &ControlDir, name: &str) -> io::Result<bool> {
    if is_plain_name(name) {
        return folder.has_entry(name);
    }
    Ok(is_listed(&folder.names()?, name))
}

/// Windows does not tell capital letters apart.
fn is_listed(names: &[OsString], name: &str) -> bool {
    names.iter().any(|listed| match cfg!(windows) {
        true => listed.to_string_lossy().to_lowercase() == name.to_lowercase(),
        false => listed == name,
    })
}

/// The file while it is written, under a name of its own. Removed when dropped, unless published.
/// Every step is relative to the folder that was checked.
struct Partial<'a> {
    folder: &'a ControlDir,
    /// On Windows, the one handle that can rename or remove the file. Another program cannot open
    /// it in a way that refuses the removal.
    file: File,
    name: String,
    exists: bool,
}

impl<'a> Partial<'a> {
    fn create(folder: &'a ControlDir) -> Result<Self, ExportError> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| MemoryError::from(CipherError::Random))?;
        let name = format!(".ads-export-{:032x}.tmp", u128::from_ne_bytes(random));
        Ok(Self {
            folder,
            file: folder.create_new_file(&name)?,
            name,
            exists: true,
        })
    }

    /// Gives the complete file its name, and never replaces a file that appeared under that name
    /// meanwhile.
    fn publish(&mut self, name: &str) -> Result<(), ExportError> {
        let named = self.folder.name_new_file(&self.file, &self.name, name);
        // Only Unix makes a hard link here; the same answer to a rename has another cause.
        named.map_err(|error| match cfg!(unix) && lacks_hard_links(&error) {
            true => MemoryError::NoHardLink.into(),
            false => ExportError::from(error),
        })?;
        // Windows renamed it. On Unix the first name is still there.
        #[cfg(windows)]
        {
            self.exists = false;
        }
        #[cfg(unix)]
        {
            let finished = self.remove().and_then(|()| self.folder.sync_directory());
            if let Err(error) = finished {
                let removed = self.folder.remove_new_file(&self.file, name);
                if let Some(left) = left_name(&error) {
                    return Err(ExportError::FileLeft(Some(left)));
                }
                removed.map_err(file_left)?;
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn remove(&mut self) -> io::Result<()> {
        if self.exists {
            let removed = self.folder.remove_new_file(&self.file, &self.name);
            // What was left under another name is no longer there to be removed.
            self.exists = removed
                .as_ref()
                .is_err_and(|error| left_name(error).is_none());
            removed?;
        }
        Ok(())
    }
}

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_looked_for_as_the_folder_lists_it() {
        let names = ["out.", "memory.db"].map(OsString::from);
        assert!(is_listed(&names, "out."));
        assert_eq!(is_listed(&names, "OUT."), cfg!(windows));
        for free in ["out", "nul", "", ".", ".."] {
            assert!(!is_listed(&names, free), "{free:?}");
        }
    }

    #[test]
    fn a_file_error_is_the_one_of_the_store() {
        const ACCESS_DENIED: i32 = 5;
        const SHARING_VIOLATION: i32 = 32;
        const LOCK_VIOLATION: i32 = 33;
        const DELETE_PENDING: i32 = 303;
        let held = [
            ACCESS_DENIED,
            SHARING_VIOLATION,
            LOCK_VIOLATION,
            DELETE_PENDING,
        ];
        for code in held {
            let error = || io::Error::from_raw_os_error(code);
            let given = ExportError::from(error());
            assert_eq!(given, ExportError::Store(file_error(error())), "{code}");
            if cfg!(windows) {
                assert_eq!(given, ExportError::Store(StorageError::Busy.into()));
            }
        }
        // A refusal of the private folder has no code of the system.
        let refused = io::Error::from(io::ErrorKind::PermissionDenied);
        let not_private = ExportError::Store(MemoryError::NotPrivate);
        assert_eq!(ExportError::from(refused), not_private);
        let exists = io::Error::from(io::ErrorKind::AlreadyExists);
        assert_eq!(ExportError::from(exists), ExportError::TargetExists);
    }
}
