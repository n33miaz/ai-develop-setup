//! Exporting records for the owner, to a file of JSON lines that is **not encrypted**.

use crate::store::{Filter, MemoryError, ProjectKey, Record, Store};
use ads_core::memory_layers::{CaptureDecision, CaptureEvent, DropReason, MemoryLayersPolicy};
use ads_private_dir::{ControlDir, Identity, is_network_path};
use ads_storage::{StorageError, cipher::CipherError};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

/// The format of the file, with its version; the first line has it.
pub const FORMAT: &str = "urn:ads:memory:export:1";
/// Events decrypted at a time.
pub const DEFAULT_PAGE_EVENTS: NonZeroU32 = NonZeroU32::new(32).unwrap();

/// Sessions whose exclusion is remembered, so that memory does not grow with the store.
const SESSIONS_KEPT: usize = 4096;

/// Categories only: never a path, an id or how many events were left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportError {
    TargetExists,
    /// The target is in a folder of `isolation.work_folders`.
    TargetExcluded,
    Store(MemoryError),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetExists => f.write_str("export: the target already exists"),
            Self::TargetExcluded => f.write_str("export: the policy excludes the target folder"),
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

/// The original text may name the path, so only its category is kept.
impl From<io::Error> for ExportError {
    fn from(error: io::Error) -> Self {
        Self::Store(match error.kind() {
            io::ErrorKind::AlreadyExists => return Self::TargetExists,
            io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory => {
                MemoryError::NotPrivate
            }
            _ => StorageError::from(error).into(),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exported {
    /// Events in the file.
    pub events: u64,
    /// Events that match the filter and are not in the file, because of `isolation.work_folders`.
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
/// Events of a session that has an event in a folder of `isolation.work_folders` are left out
/// and counted. So are events whose folder is unknown or cannot be judged, when that list is not
/// empty. The target appears only when it is complete, and an existing one is never replaced.
/// Everything is read in one transaction, so what others write meanwhile is not in the file.
pub fn export(
    store: &Store,
    policy: &MemoryLayersPolicy,
    filter: &Filter,
    target: &Path,
    page_events: NonZeroU32,
) -> Result<Exported, ExportError> {
    let folder = hold_folder(policy, target)?;
    if fs::symlink_metadata(target).is_ok() {
        return Err(ExportError::TargetExists);
    }
    let (partial, file) = Partial::create(&folder)?;
    let mut out = BufWriter::new(file);
    let snapshot = store.connection.unchecked_transaction()?;
    // The widest counts keep the place of the first line, which is known only at the end.
    let place = header(filter, u64::MAX, u64::MAX)?.len();
    writeln!(out, "{:place$}", "")?;
    let exported = write_events(store, policy, filter, page_events.get(), &mut out)?;
    drop(snapshot);
    out.seek(SeekFrom::Start(0))?;
    let first = header(filter, exported.events, exported.left_out)?;
    write!(out, "{first:place$}")?;
    let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    file.sync_all()?;
    drop(file);
    partial.publish(&folder, target)?;
    Ok(exported)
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
    let excluded = excluded_projects(store, policy)?;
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
                    let entered = has_project(store, &record.session, &excluded)?;
                    if sessions.len() == SESSIONS_KEPT {
                        sessions.clear();
                    }
                    sessions.insert(record.session.clone(), entered);
                    entered
                }
            };
            if left_out || is_excluded(policy, record.folder.as_deref().unwrap_or_default()) {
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

/// The projects of the store whose folder the policy excludes, by one event of each.
fn excluded_projects(
    store: &Store,
    policy: &MemoryLayersPolicy,
) -> Result<Vec<ProjectKey>, ExportError> {
    let mut excluded = Vec::new();
    if !has_work_folders(policy) {
        return Ok(excluded);
    }
    let sql = "SELECT DISTINCT project FROM event WHERE project IS NOT NULL";
    let mut query = store.connection.prepare(sql)?;
    for key in query.query_map([], |row| row.get(0))? {
        let key = ProjectKey(key?);
        let of_project = Filter {
            project: Some(key),
            ..Filter::default()
        };
        let sample = store.page(&of_project, None, 1)?;
        let folder = sample.first().and_then(|record| record.folder.as_deref());
        if is_excluded(policy, folder.unwrap_or_default()) {
            excluded.push(key);
        }
    }
    Ok(excluded)
}

fn has_project(store: &Store, session: &str, projects: &[ProjectKey]) -> Result<bool, MemoryError> {
    for project in projects {
        let filter = Filter {
            session: Some(session.to_owned()),
            project: Some(*project),
            ..Filter::default()
        };
        if store.count(&filter)? > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// An unknown folder counts as inside only when the policy lists some folder.
fn has_work_folders(policy: &MemoryLayersPolicy) -> bool {
    policy.is_isolated("")
}

/// Whether the policy excludes the folder, or cannot tell that it does not.
fn is_excluded(policy: &MemoryLayersPolicy, folder: &str) -> bool {
    if !has_work_folders(policy) {
        return false;
    }
    let folder = folder.strip_prefix(r"\\?\").unwrap_or(folder);
    let by_capture = match policy.capture_decision(folder, "") {
        CaptureDecision::Drop(DropReason::WorkFolder) => true,
        // With the recorder off, the policy does not compare the mount forms of a drive.
        CaptureDecision::Drop(DropReason::RecorderOff) => may_name_a_drive(folder),
        _ => false,
    };
    by_capture || policy.is_isolated(folder)
}

/// Whether the path may be another form of a drive path, such as `/mnt/c/folder`.
fn may_name_a_drive(folder: &str) -> bool {
    let folder = folder.trim().to_ascii_lowercase();
    // `C:\folder` itself is compared by the policy.
    folder.starts_with(['/', '\\'])
        && folder
            .split(['/', '\\'])
            .find(|part| !matches!(*part, "" | "." | "?" | "mnt" | "cygdrive"))
            .is_some_and(|part| matches!(part.as_bytes(), [b'a'..=b'z'] | [b'a'..=b'z', b':']))
}

/// Holds the folder of `target` after the checks the store makes for its own, and refuses one
/// that the policy excludes, by its given path or by its real one. Creates nothing.
fn hold_folder(policy: &MemoryLayersPolicy, target: &Path) -> Result<ControlDir, ExportError> {
    let name = target.file_name().and_then(|name| name.to_str());
    // A colon would name a stream of another file on Windows.
    let name = name.filter(|name| !name.contains(':'));
    let folder = target.parent().filter(|_| target.is_absolute());
    let (Some(_), Some(folder)) = (name, folder) else {
        return Err(MemoryError::InvalidPath.into());
    };
    let given = folder.to_string_lossy();
    if given.replace('\\', "/").starts_with("//") || is_network_path(target) {
        return Err(MemoryError::NetworkPath.into());
    }
    if is_excluded(policy, &given) {
        return Err(ExportError::TargetExcluded);
    }
    let real = folder.canonicalize()?;
    if is_network_path(&real) {
        return Err(MemoryError::NetworkPath.into());
    }
    if is_excluded(policy, &real.to_string_lossy()) {
        return Err(ExportError::TargetExcluded);
    }
    if !Identity::current()?.creates_as_user() {
        return Err(MemoryError::ElevatedSession.into());
    }
    Ok(ControlDir::open_user_owned(folder, false)?)
}

/// The file while it is written, under a name of its own. Removed when dropped.
struct Partial(PathBuf);

impl Partial {
    fn create(folder: &ControlDir) -> Result<(Self, File), ExportError> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| MemoryError::from(CipherError::Random))?;
        let name = format!(".ads-export-{:032x}.tmp", u128::from_ne_bytes(random));
        let partial = Self(folder.path().join(&name));
        // Created private; the name is random, so the file is new.
        let file = folder.lock_file(&name)?;
        Ok((partial, file))
    }

    /// Gives the complete file its name. A link, unlike a rename, never replaces a file that
    /// appeared under that name meanwhile.
    fn publish(self, folder: &ControlDir, target: &Path) -> Result<(), ExportError> {
        fs::hard_link(&self.0, target)?;
        let finished = fs::remove_file(&self.0).and_then(|()| folder.sync_directory());
        if finished.is_err() {
            let _ = fs::remove_file(target);
        }
        Ok(finished?)
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
