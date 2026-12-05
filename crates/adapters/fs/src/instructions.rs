//! The managed block in the instructions file of an AI tool (ADR 0031): `plan` shows the change
//! of the block and writes nothing; `apply` writes only between the markers, after a copy, and
//! moves or removes a file only with an `Allowed` decision of the caller's gate for that step.
//!
//! Only the configured files are touched, each with the name the tool documents. The folder is
//! reached from the root of its volume, name by name, never through a link; it is never listed
//! nor created, and nothing in it but the instructions file, its copies and the temporary
//! files is opened. The text outside the block is kept byte for byte and never reaches the plan.

use std::fmt;
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use ads_core::gate::{AbsPath, Decision, PathStyle};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::disk::{Midway, Mutation, Probe};
use crate::sys::{self, Identity, Kind, Node};

const DEFAULTS_TOML: &str = include_str!("../../../../defaults/fs-instructions.toml");
const BEGIN: &str = "<!-- ads:begin instructions v";
const END: &str = "<!-- ads:end -->";
/// The folders the tools keep in the home folder. Only a target right inside one is accepted:
/// one below it would list it on Windows, and the tool keeps its login and settings there.
const TOOL_HOMES: [&str; 3] = [".claude", ".codex", ".gemini"];

/// The tools whose instructions file may be written, with the name each one documents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Claude,
    Codex,
    Antigravity,
}

impl Tool {
    pub const fn file_name(self) -> &'static str {
        match self {
            Tool::Claude => "CLAUDE.md",
            Tool::Codex => "AGENTS.md",
            Tool::Antigravity => "GEMINI.md",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub max_file_bytes: u64,
    pub max_backups: u32,
    pub max_diff_cells: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer {
    max_file_bytes: Option<u64>,
    max_backups: Option<u32>,
    max_diff_cells: Option<u64>,
}

impl Settings {
    pub fn defaults() -> Self {
        Self::from_toml_str("").expect("the shipped defaults are complete")
    }

    /// The shipped values with the keys of `layer` on top. Zero is refused.
    pub fn from_toml_str(layer: &str) -> Result<Self, Error> {
        let parse = |text| toml::from_str::<Layer>(text).map_err(|_| Error::BadSettings);
        let (shipped, user) = (parse(DEFAULTS_TOML)?, parse(layer)?);
        let settings = Self {
            max_file_bytes: user.max_file_bytes.or(shipped.max_file_bytes).unwrap_or(0),
            max_backups: user.max_backups.or(shipped.max_backups).unwrap_or(0),
            max_diff_cells: user.max_diff_cells.or(shipped.max_diff_cells).unwrap_or(0),
        };
        if settings.max_file_bytes == 0 || settings.max_backups == 0 || settings.max_diff_cells == 0
        {
            return Err(Error::BadSettings);
        }
        Ok(settings)
    }
}

#[derive(Debug)]
pub enum Error {
    /// A settings layer that is not TOML, has an unknown key or a zero.
    BadSettings,
    NotAbsolute,
    /// The path is not a local absolute path in plain form: a `..`, a network or device path,
    /// a short name, a variable, or a path of another system.
    BadPath,
    /// The file name is not the one the tool documents, letter by letter.
    WrongFileName,
    DuplicateTarget,
    /// The folder of a target is inside the folder of another: reaching it would list that
    /// folder on Windows, where every folder above is listed to check the spelling.
    NestedTarget,
    /// A folder above the folder of the target is a tool folder (`.claude`, `.codex`,
    /// `.gemini`, in any case): reaching the target would list it on Windows.
    InsideToolFolder,
    /// The path is not one of the configured targets.
    NotListed,
    /// The registered folder, or a folder above it, is missing, a link or not a folder, or
    /// (on Windows) is not spelled as its parent lists it.
    BadFolder,
    /// The target is a link, not a regular file, or has more than one hard link.
    NotPlainFile,
    TooLarge,
    NotText,
    /// The rendered text is not one managed block.
    BadRendered,
    /// The file has an unpaired, repeated or misplaced marker, or one inside a line.
    BadMarkers,
    /// The file has a block of a newer format than the rendered one.
    UnknownVersion,
    /// The file is not the one the plan read.
    Changed,
    BadDay,
    BackupsExhausted,
    /// What was read back after writing is not what was written.
    NotVerified,
    /// The gate did not answer `Allowed` for a move or a removal.
    NotAuthorized,
    /// The file was already created or replaced when a later step failed (the sync of the
    /// folder, the read back or its check, in `cause`): it may hold the new text. `backup` is
    /// the copy of the text before, `None` when the file was created.
    Unconfirmed {
        change: Change,
        backup: Option<PathBuf>,
        cause: Box<Error>,
    },
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<sys::Error> for Error {
    fn from(error: sys::Error) -> Self {
        match error {
            sys::Error::Changed => Self::Changed,
            other => Self::Io(io::Error::other(other)),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "instructions file: {error}"),
            Self::Unconfirmed {
                change,
                backup,
                cause,
            } => {
                write!(
                    f,
                    "instructions file changed ({change:?}), not confirmed: {cause}"
                )?;
                match backup {
                    Some(backup) => write!(f, "; copy before: {}", backup.display()),
                    None => write!(f, "; no copy, the file was created"),
                }
            }
            other => write!(f, "instructions file refused: {other:?}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Unconfirmed { cause, .. } => Some(cause.as_ref()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Create,
    Append,
    Replace,
    Unchanged,
}

/// What `apply` would do to one target. Holds the new content, so it has no `Debug` with it,
/// and its fields are private so a plan cannot be pointed at another target.
pub struct Plan {
    file: PathBuf,
    tool: Tool,
    change: Change,
    before: Option<[u8; 32]>,
    /// The object read, so a later file with the same bytes is not taken for it.
    read: Option<Identity>,
    diff: String,
    after: Vec<u8>,
}

impl Plan {
    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    pub fn change(&self) -> Change {
        self.change
    }

    /// SHA-256 of the file read, `None` when it is missing.
    pub fn before(&self) -> Option<[u8; 32]> {
        self.before
    }

    /// Line diff of the managed block only.
    pub fn diff(&self) -> &str {
        &self.diff
    }
}

impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("file", &self.file)
            .field("tool", &self.tool)
            .field("change", &self.change)
            .finish_non_exhaustive()
    }
}

/// A move or removal `apply` is about to make, for the caller's gate to decide. Nothing else
/// is moved or removed, and nothing is written before the move of the plan is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// A new temporary file of the same folder takes the place of `into`, replacing it if it
    /// exists.
    Move { into: &'a Path },
    /// The copy of `of`, written to a new temporary file of the same folder, takes the free
    /// name `into`. An existing entry is never replaced.
    Backup { of: &'a Path, into: &'a Path },
    /// The temporary file `temp`, written for `of`, is removed after a failure.
    RemoveTemp { of: &'a Path, temp: &'a Path },
}

#[derive(Debug)]
pub struct Applied {
    pub change: Change,
    pub backup: Option<PathBuf>,
}

/// The closed list of files the user registered. Empty, it refuses everything.
pub struct Targets {
    list: Vec<Target>,
    settings: Settings,
    probe: Mutex<Option<Box<dyn Probe + Send>>>,
}

struct Target {
    tool: Tool,
    file: PathBuf,
    path: AbsPath,
}

/// One registered file as the system is asked for it: the root of its volume and the names
/// of the folders down to it.
fn parse_target(file: &Path) -> Result<AbsPath, Error> {
    let path = AbsPath::parse(file.to_str().ok_or(Error::BadPath)?).map_err(|_| Error::BadPath)?;
    let native = match path.style() {
        PathStyle::Windows => cfg!(windows),
        PathStyle::Posix => !cfg!(windows),
    };
    if !native || path.is_root() {
        return Err(Error::BadPath);
    }
    Ok(path)
}

impl Targets {
    /// Two paths that name one file on this system are one target: on Windows the case of
    /// ASCII letters does not tell them apart. Two targets may share a folder, but a folder
    /// inside another, or below a tool folder, is refused.
    pub fn new(list: Vec<(Tool, PathBuf)>, settings: Settings) -> Result<Self, Error> {
        let mut targets: Vec<Target> = Vec::with_capacity(list.len());
        let mut folders: Vec<AbsPath> = Vec::with_capacity(list.len());
        for (tool, file) in list {
            if !file.is_absolute() || file.parent().is_none() {
                return Err(Error::NotAbsolute);
            }
            if file.file_name().and_then(|name| name.to_str()) != Some(tool.file_name()) {
                return Err(Error::WrongFileName);
            }
            let path = parse_target(&file)?;
            let above = file.parent().and_then(Path::parent).into_iter();
            let tool_home = above.flat_map(Path::components).any(|part| match part {
                Component::Normal(name) => name
                    .to_str()
                    .is_some_and(|name| TOOL_HOMES.iter().any(|h| name.eq_ignore_ascii_case(h))),
                _ => false,
            });
            if tool_home {
                return Err(Error::InsideToolFolder);
            }
            let same = |other: &Target| other.path.is_within(&path) && path.is_within(&other.path);
            if targets.iter().any(same) {
                return Err(Error::DuplicateTarget);
            }
            let folder = file.parent().and_then(|folder| folder.to_str());
            let folder =
                AbsPath::parse(folder.ok_or(Error::BadPath)?).map_err(|_| Error::BadPath)?;
            let nested = |other: &AbsPath| {
                folder.is_strictly_within(other) || other.is_strictly_within(&folder)
            };
            if folders.iter().any(nested) {
                return Err(Error::NestedTarget);
            }
            folders.push(folder);
            targets.push(Target { tool, file, path });
        }
        Ok(Self {
            list: targets,
            settings,
            probe: Mutex::new(None),
        })
    }

    /// Told, through [`Probe::midway`] with [`Midway::Moved`], when the new text has taken the
    /// name of the file: how a test fails `apply` or changes the file after that point.
    pub fn with_probe(self, probe: Box<dyn Probe + Send>) -> Self {
        Self {
            probe: Mutex::new(Some(probe)),
            ..self
        }
    }

    /// The change of the block of `file` to `rendered`. Reads that file and nothing else.
    pub fn plan(&self, file: &Path, rendered: &str) -> Result<Plan, Error> {
        let target = self.target_of(file)?;
        let block = rendered.trim_end_matches(['\r', '\n']);
        let version =
            block_version(block.lines().next().unwrap_or("")).ok_or(Error::BadRendered)?;
        if !matches!(locate(block, version), Ok(Some(range)) if range == (0..block.len())) {
            return Err(Error::BadRendered);
        }
        let folder = open_folder(&target.path)?;
        let (existing, read) = match folder.open_file(target.tool.file_name(), false) {
            Err(sys::Error::Missing(_)) => (None, None),
            other => {
                let (mut file, meta) = other?;
                (Some(self.read(&mut file, meta)?), Some(meta.id))
            }
        };
        let (change, after, old_block) = match &existing {
            None => (Change::Create, format!("{block}\n"), ""),
            Some(text) => match locate(text, version)? {
                None => {
                    let gap = match text.as_str() {
                        "" => "",
                        t if t.ends_with('\n') => "\n",
                        _ => "\n\n",
                    };
                    (Change::Append, format!("{text}{gap}{block}\n"), "")
                }
                Some(range) => {
                    let after = format!("{}{block}{}", &text[..range.start], &text[range.end..]);
                    let change = if after == *text {
                        Change::Unchanged
                    } else {
                        Change::Replace
                    };
                    (change, after, &text[range])
                }
            },
        };
        if after.len() as u64 > self.settings.max_file_bytes {
            return Err(Error::TooLarge);
        }
        Ok(Plan {
            file: file.to_owned(),
            tool: target.tool,
            change,
            diff: diff_limited(old_block, block, self.settings.max_diff_cells),
            before: existing.as_deref().map(|text| sha(text.as_bytes())),
            read,
            after: after.into_bytes(),
        })
    }

    /// Writes the plan if the file is still the object it read, with the same text, and the new
    /// text fits in `max_file_bytes`. `day` (`AAAA-MM-DD`) names the copy.
    /// `gate` decides each [`Step`]; only [`Decision::Allowed`] lets it run. The move is asked
    /// once the folder is open and the file is still the one of the plan, and before the copy
    /// or anything else is written; a plan without change asks nothing and writes nothing.
    pub fn apply(
        &self,
        plan: &Plan,
        day: &str,
        mut gate: impl FnMut(Step<'_>) -> Decision,
    ) -> Result<Applied, Error> {
        let target = self.target_of(&plan.file)?;
        if plan.after.len() as u64 > self.settings.max_file_bytes {
            return Err(Error::TooLarge);
        }
        let bytes = day.as_bytes();
        if bytes.len() != 10
            || bytes[4] != b'-'
            || bytes[7] != b'-'
            || bytes[..4]
                .iter()
                .chain(&bytes[5..7])
                .chain(&bytes[8..])
                .any(|byte| !byte.is_ascii_digit())
        {
            return Err(Error::BadDay);
        }
        let folder = open_folder(&target.path)?;
        let name = target.tool.file_name();
        let (temp, backup) = match plan.before {
            None => {
                match folder.listed(name) {
                    Err(sys::Error::Missing(_)) => {}
                    Ok(_) => return Err(Error::Changed),
                    Err(error) => return Err(error.into()),
                }
                allowed(&mut gate, Step::Move { into: &plan.file })?;
                let temp = self.write_temp(&folder, &plan.file, &plan.after, &mut gate)?;
                let moved = claim_temp(&folder, &temp).and_then(|claim| {
                    claim.move_to(&folder, name).map_err(|error| match error {
                        sys::Error::Exists(_) => Error::Changed,
                        other => other.into(),
                    })
                });
                if let Err(error) = moved {
                    discard(&folder, &mut gate, &plan.file, &temp);
                    return Err(error);
                }
                (temp, None)
            }
            Some(hash) => {
                let write = plan.change != Change::Unchanged;
                let (mut file, meta) =
                    folder.open_file(name, write).map_err(|error| match error {
                        sys::Error::Missing(_) => Error::Changed,
                        other => other.into(),
                    })?;
                if plan.read != Some(meta.id) {
                    return Err(Error::Changed);
                }
                let text = self.read(&mut file, meta)?;
                if sha(text.as_bytes()) != hash {
                    return Err(Error::Changed);
                }
                if plan.change == Change::Unchanged {
                    return Ok(Applied {
                        change: Change::Unchanged,
                        backup: None,
                    });
                }
                allowed(&mut gate, Step::Move { into: &plan.file })?;
                // Checked again after the gate, which may take long, so a file changed meanwhile
                // gets no copy.
                self.still(&folder, name, &mut file, meta, hash)?;
                let backup =
                    self.write_backup(&folder, &plan.file, day, text.as_bytes(), &mut gate)?;
                let temp = self.write_temp(&folder, &plan.file, &plan.after, &mut gate)?;
                // The name has to still be the object read: on Linux an editor that saves by
                // renaming leaves the open descriptor on the old, unlinked file.
                let still = self.still(&folder, name, &mut file, meta, hash);
                drop(file);
                // Replaced by name: an edit made after this last check is lost without notice
                // (docs/risks.md, "Bloco de instruções na pasta da ferramenta").
                let replaced = still.and_then(|()| {
                    claim_temp(&folder, &temp)?
                        .replace(&folder, name)
                        .map_err(Error::from)
                });
                if let Err(error) = replaced {
                    discard(&folder, &mut gate, &plan.file, &temp);
                    return Err(error);
                }
                (temp, Some(backup))
            }
        };
        if let Err(cause) = self.confirm(&folder, &plan.file, &temp, &plan.after) {
            return Err(Error::Unconfirmed {
                change: plan.change,
                backup,
                cause: Box::new(cause),
            });
        }
        Ok(Applied {
            change: plan.change,
            backup,
        })
    }

    /// After `temp` took the name of `file`: has the folder on disk and reads the file back,
    /// which has to be `temp` with the text `after`.
    fn confirm(&self, folder: &Node, file: &Path, temp: &Temp, after: &[u8]) -> Result<(), Error> {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::NotListed)?;
        if let Some(probe) = self
            .probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            let moved = Mutation::Rename {
                from: file.with_file_name(&temp.name),
                to: file.to_owned(),
            };
            probe.midway(&moved, Midway::Moved)?;
        }
        folder.sync()?;
        let (mut read, meta) = folder.open_file(name, false)?;
        if meta.id != temp.id || self.read(&mut read, meta)?.as_bytes() != after {
            return Err(Error::NotVerified);
        }
        Ok(())
    }

    fn target_of(&self, file: &Path) -> Result<&Target, Error> {
        let found = self.list.iter().find(|target| target.file == file);
        found.ok_or(Error::NotListed)
    }

    /// Whether the open `file` still has the text of `hash` and is still the entry `name`.
    fn still(
        &self,
        folder: &Node,
        name: &str,
        file: &mut std::fs::File,
        meta: sys::Meta,
        hash: [u8; 32],
    ) -> Result<(), Error> {
        file.rewind()?;
        let same = sha(self.read(file, meta)?.as_bytes()) == hash;
        if !same || !folder.holds(name, meta.id)? {
            return Err(Error::Changed);
        }
        Ok(())
    }

    fn read(&self, file: &mut std::fs::File, meta: sys::Meta) -> Result<String, Error> {
        if meta.kind != Some(Kind::File) || meta.links != 1 {
            return Err(Error::NotPlainFile);
        }
        let limit = self.settings.max_file_bytes;
        let mut bytes = Vec::new();
        Read::by_ref(file)
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(Error::TooLarge);
        }
        String::from_utf8(bytes).map_err(|_| Error::NotText)
    }

    /// Writes `bytes` to a temporary file and, only once it is complete and on disk, moves it
    /// to the first free name of the day, never replacing one. A copy that fails takes no name.
    fn write_backup(
        &self,
        folder: &Node,
        file: &Path,
        day: &str,
        bytes: &[u8],
        gate: &mut impl FnMut(Step<'_>) -> Decision,
    ) -> Result<PathBuf, Error> {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::NotListed)?;
        let copy_name = |n| match n {
            1 => format!("{name}.antes-{day}"),
            n => format!("{name}.antes-{day}-{n}"),
        };
        let (mut n, mut staged) = (1, None);
        loop {
            let copy = loop {
                if n > self.settings.max_backups {
                    if let Some(temp) = &staged {
                        discard(folder, gate, file, temp);
                    }
                    return Err(Error::BackupsExhausted);
                }
                match folder.listed(&copy_name(n)) {
                    Err(sys::Error::Missing(_)) => break copy_name(n),
                    Ok(_) => n += 1,
                    Err(error) => {
                        if let Some(temp) = &staged {
                            discard(folder, gate, file, temp);
                        }
                        return Err(error.into());
                    }
                }
            };
            let temp = match staged.take() {
                Some(temp) => temp,
                None => self.write_temp(folder, file, bytes, gate)?,
            };
            let into = file.with_file_name(&copy);
            let moved = allowed(
                gate,
                Step::Backup {
                    of: file,
                    into: &into,
                },
            )
            .and_then(|()| {
                claim_temp(folder, &temp)?
                    .move_to(folder, &copy)
                    .map(|()| true)
                    .or_else(|error| match error {
                        sys::Error::Exists(_) => Ok(false),
                        other => Err(other.into()),
                    })
            });
            match moved {
                Ok(true) => {
                    folder.sync()?;
                    return Ok(into);
                }
                Ok(false) => {
                    staged = Some(temp);
                    n += 1;
                }
                Err(error) => {
                    discard(folder, gate, file, &temp);
                    return Err(error);
                }
            }
        }
    }

    /// Writes `bytes` to a new temporary file of `folder`, private to its owner from the
    /// instant it exists, and keeps the identity of the object created. If writing it fails,
    /// it is removed only as [`discard`] does.
    fn write_temp(
        &self,
        folder: &Node,
        file: &Path,
        bytes: &[u8],
        gate: &mut impl FnMut(Step<'_>) -> Decision,
    ) -> Result<Temp, Error> {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::NotListed)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = format!(".{name}.tmp-{}-{sequence}", std::process::id());
            match folder.create_private_file(&temp) {
                Ok((mut out, meta)) => {
                    let temp = Temp {
                        name: temp,
                        id: meta.id,
                    };
                    let written = out
                        .write_all(bytes)
                        .and_then(|()| out.sync_all())
                        .and_then(|()| folder.sync());
                    if let Err(error) = written {
                        drop(out);
                        discard(folder, gate, file, &temp);
                        return Err(error.into());
                    }
                    return Ok(temp);
                }
                Err(sys::Error::Exists(_)) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a temporary instructions file",
        )))
    }
}

/// The temporary file of one `apply`: its name in the folder and the object created.
struct Temp {
    name: String,
    id: Identity,
}

/// The temporary file, taken for its move only if its name is still the regular file created.
fn claim_temp<'f>(folder: &'f Node, temp: &Temp) -> Result<sys::Claim<'f>, Error> {
    let claim = folder.claim(&temp.name, temp.id)?;
    let meta = claim.meta();
    if meta.kind != Some(Kind::File) || meta.links != 1 {
        return Err(Error::Changed);
    }
    Ok(claim)
}

/// Removes `temp`, written for `file`, if the gate allows it and its name is still the object
/// created; otherwise it stays.
fn discard(folder: &Node, gate: &mut impl FnMut(Step<'_>) -> Decision, file: &Path, temp: &Temp) {
    let path = file.with_file_name(&temp.name);
    if allowed(
        gate,
        Step::RemoveTemp {
            of: file,
            temp: &path,
        },
    )
    .is_ok()
    {
        let _ = folder.remove_own_file(&temp.name, temp.id);
    }
}

/// Opens the folder of `path` from the root of its volume, name by name, each one relative to
/// the folder opened before it and never through a link, as the fence does. Where the system
/// can (Windows), each folder is held in place as soon as it is open, so none of them can be
/// renamed or moved while the last one is open. Everywhere, the names are then walked again
/// and each one has to be the object of the first walk.
fn open_folder(path: &AbsPath) -> Result<Node, Error> {
    let text = path.to_string();
    let (root, rest, separator) = match path.style() {
        PathStyle::Windows => {
            let (drive, rest) = text.split_at_checked(2).ok_or(Error::BadPath)?;
            (format!("\\\\?\\{drive}\\"), rest, '\\')
        }
        PathStyle::Posix => ("/".to_owned(), text.as_str(), '/'),
    };
    let mut names: Vec<&str> = rest
        .split(separator)
        .filter(|name| !name.is_empty())
        .collect();
    names.pop();
    let bad = |_| Error::BadFolder;
    let anchor = || Node::anchor(Path::new(&root)).map_err(bad);
    let mut node = anchor()?;
    if sys::HOLDS {
        node = node.hold().map_err(bad)?;
    }
    let mut held = Vec::with_capacity(names.len());
    let mut ids = Vec::with_capacity(names.len());
    for name in &names {
        let child = node.child(name).map_err(|_| Error::BadFolder)?;
        let meta = child.meta().map_err(bad)?;
        if meta.kind != Some(Kind::Dir) {
            return Err(Error::BadFolder);
        }
        let child = if sys::HOLDS {
            let fixed = child.hold().map_err(bad)?;
            if !node.holds(name, meta.id).map_err(|_| Error::BadFolder)? {
                return Err(Error::BadFolder);
            }
            fixed
        } else {
            child
        };
        ids.push(meta.id);
        held.push(std::mem::replace(&mut node, child));
    }
    let mut again = anchor()?;
    for (name, id) in names.iter().zip(&ids) {
        again = again.child(name).map_err(|_| Error::BadFolder)?;
        let now = again.meta().map_err(bad)?;
        if now.id != *id || now.kind != Some(Kind::Dir) {
            return Err(Error::BadFolder);
        }
    }
    // The last handle keeps the folder and the ones above it in place on Windows.
    drop(held);
    Ok(node)
}

fn allowed(gate: &mut impl FnMut(Step<'_>) -> Decision, step: Step<'_>) -> Result<(), Error> {
    match gate(step) {
        Decision::Allowed => Ok(()),
        Decision::RequiresApproval | Decision::Denied => Err(Error::NotAuthorized),
    }
}

/// The UTC day of `now`, `AAAA-MM-DD`, for the name of the copy.
pub fn utc_day(now: SystemTime) -> String {
    let days = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn block_version(line: &str) -> Option<u32> {
    let digits = line.strip_prefix(BEGIN)?.strip_suffix(" -->")?;
    let all_digits = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    all_digits.then(|| digits.parse().ok()).flatten()
}

/// The byte range of the one managed block of `text`, from its begin marker to the end of
/// its end marker. Each marker has to be alone on its line.
fn locate(text: &str, newest: u32) -> Result<Option<std::ops::Range<usize>>, Error> {
    let (mut begin, mut end, mut offset) = (None, None, 0);
    for line in text.split_inclusive('\n') {
        let at = offset;
        offset += line.len();
        let content = line.trim_end_matches(['\r', '\n']);
        if !content.contains("<!-- ads:begin") && !content.contains("<!-- ads:end") {
            continue;
        }
        if content == END && begin.is_some() && end.is_none() {
            end = Some(at + content.len());
        } else if let (Some(version), None) = (block_version(content), begin) {
            if version > newest {
                return Err(Error::UnknownVersion);
            }
            begin = Some(at);
        } else {
            return Err(Error::BadMarkers);
        }
    }
    match (begin, end) {
        (None, None) => Ok(None),
        (Some(begin), Some(end)) => Ok(Some(begin..end)),
        _ => Err(Error::BadMarkers),
    }
}

/// `-`, `+` and ` ` lines from the longest common subsequence of the two blocks.
#[cfg(test)]
fn diff(old: &str, new: &str) -> String {
    diff_limited(old, new, 1_000_000)
}

fn diff_limited(old: &str, new: &str, max_cells: u64) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let cells = (a.len() as u64)
        .checked_add(1)
        .and_then(|rows| {
            (b.len() as u64)
                .checked_add(1)
                .and_then(|cols| rows.checked_mul(cols))
        })
        .unwrap_or(u64::MAX);
    if cells > max_cells {
        let mut out = String::new();
        for line in &a {
            out.push_str("- ");
            out.push_str(line);
            out.push('\n');
        }
        for line in &b {
            out.push_str("+ ");
            out.push_str(line);
            out.push('\n');
        }
        return out;
    }
    let mut common = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i][j] = if a[i] == b[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, String::new());
    while i < a.len() || j < b.len() {
        let (sign, line) = if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
            (' ', a[i - 1])
        } else if i < a.len() && (j == b.len() || common[i + 1][j] >= common[i][j + 1]) {
            i += 1;
            ('-', a[i - 1])
        } else {
            j += 1;
            ('+', b[j - 1])
        };
        out.extend([sign, ' ']);
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_day_counts_leap_years() {
        let at = |secs| utc_day(UNIX_EPOCH + std::time::Duration::from_secs(secs));
        assert_eq!(at(0), "1970-01-01");
        assert_eq!(at(951_782_400), "2000-02-29");
        assert_eq!(at(1_796_256_000 + 86_399), "2026-12-03");
    }

    #[test]
    fn a_marker_inside_a_line_is_refused() {
        let text = "x <!-- ads:end --> y\n";
        assert!(matches!(locate(text, 1), Err(Error::BadMarkers)));
    }

    #[test]
    fn the_diff_marks_removed_and_added_lines() {
        assert_eq!(diff("a\nb\nc", "a\nx\nc"), "  a\n- b\n+ x\n  c\n");
    }

    #[test]
    fn the_diff_falls_back_before_allocating_a_quadratic_table() {
        let old = (0..50_000).map(|_| "old").collect::<Vec<_>>().join("\n");
        let new = (0..50_000).map(|_| "new").collect::<Vec<_>>().join("\n");
        let limited = diff_limited(&old, &new, 1_000_000);
        assert!(limited.starts_with("- old\n"));
        assert!(limited.contains("+ new\n"));
        assert_eq!(limited.lines().count(), 100_000);
    }
}
