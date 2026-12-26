//! The managed block in the instructions file of an AI tool (ADR 0031): `plan` shows the change
//! of the block and writes nothing; `apply` writes only between the markers, after a copy, and
//! writes the file or its copy only with an `Allowed` decision of the caller's gate for that step.
//!
//! Only the configured files are touched, each with the name the tool documents. The folder is
//! reached from the root of its volume, name by name, never through a link; it is never listed
//! nor created, and nothing in it but the instructions file and its copies is opened, created or
//! written; nothing is removed. The text outside the block is kept byte for byte and never
//! reaches the plan.

use std::fmt;
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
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
/// The folders the tools keep in the home folder. Only the target of that tool, right inside
/// it, is accepted: one below it would list it on Windows, and the tool keeps its login and
/// settings there.
const TOOL_HOMES: [(&str, Tool); 3] = [
    (".claude", Tool::Claude),
    (".codex", Tool::Codex),
    (".gemini", Tool::Antigravity),
];

/// The tool that keeps the folder `name` in the home folder, in any case.
pub(crate) fn home_of(name: &str) -> Option<Tool> {
    let home = TOOL_HOMES
        .iter()
        .find(|(home, _)| name.eq_ignore_ascii_case(home));
    home.map(|(_, tool)| *tool)
}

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
    pub max_block_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer {
    max_file_bytes: Option<u64>,
    max_backups: Option<u32>,
    max_diff_cells: Option<u64>,
    max_block_bytes: Option<u64>,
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
            max_block_bytes: user
                .max_block_bytes
                .or(shipped.max_block_bytes)
                .unwrap_or(0),
        };
        if [
            settings.max_file_bytes,
            u64::from(settings.max_backups),
            settings.max_diff_cells,
            settings.max_block_bytes,
        ]
        .contains(&0)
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
    /// The folder of a target is the folder of another, by its path as the system compares names
    /// or by the identity of the open folder: ADR 0031 allows one instructions file per folder.
    SharedFolder,
    /// The folder of another target could not be opened or identified (no access, a link, a name
    /// in another case), so it is not known to be a different folder.
    UnknownFolder,
    /// The folder of a target is inside the folder of another: reaching it would list that
    /// folder on Windows, where every folder above is listed to check the spelling.
    NestedTarget,
    /// A folder above the folder of the target is a tool folder (`.claude`, `.codex`,
    /// `.gemini`, in any case): reaching the target would list it on Windows.
    InsideToolFolder,
    /// The folder of the target is the tool folder (`.claude`, `.codex`, `.gemini`, in any case)
    /// of another tool: the file and its copies would be created among that tool's files.
    OtherToolFolder,
    /// The path is not one of the configured targets.
    NotListed,
    /// The registered folder, or a folder above it, is missing, a link or not a folder, or
    /// (on Windows) is not spelled as its parent lists it.
    BadFolder,
    /// The target is a link, not a regular file, or has more than one hard link.
    NotPlainFile,
    TooLarge,
    /// The managed block, from the opening to the closing marker, is over `max_block_bytes`.
    BlockTooLarge {
        bytes: u64,
        cap: u64,
    },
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
    /// The gate did not answer `Allowed` for a write or a copy.
    NotAuthorized,
    /// The file was already created or opened to be rewritten when a later step failed (the
    /// write, the sync, the read back or its check, in `cause`): it may hold the new text or
    /// part of it. `backup` is the copy of the text before, `None` when the file was created.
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
    block_bytes: u64,
    max_block_bytes: u64,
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

    /// Size of the managed block, from the opening to the closing marker.
    pub fn block_bytes(&self) -> u64 {
        self.block_bytes
    }

    /// The cap the block was checked against.
    pub fn max_block_bytes(&self) -> u64 {
        self.max_block_bytes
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
            .field("block_bytes", &self.block_bytes)
            .field("max_block_bytes", &self.max_block_bytes)
            .finish_non_exhaustive()
    }
}

/// A write `apply` is about to make, for the caller's gate to decide. Nothing else is written,
/// nothing is moved or removed, and nothing is written before the write of the plan is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// The file `into` is rewritten in place, or created if the plan found it missing.
    Write { into: &'a Path },
    /// The copy of `of` is created at the free name `into`. An existing entry is never
    /// replaced.
    Backup { of: &'a Path, into: &'a Path },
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
pub(crate) fn parse_target(file: &Path) -> Result<AbsPath, Error> {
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
    /// ASCII letters does not tell them apart. A folder holds one target (ADR 0031); a folder
    /// shared with another target, inside another, below a tool folder or kept by another tool
    /// is refused.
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
                Component::Normal(name) => name.to_str().and_then(home_of).is_some(),
                _ => false,
            });
            if tool_home {
                return Err(Error::InsideToolFolder);
            }
            let own = file.parent().and_then(Path::file_name);
            let owner = own.and_then(|name| name.to_str()).and_then(home_of);
            if owner.is_some_and(|owner| owner != tool) {
                return Err(Error::OtherToolFolder);
            }
            let same = |other: &Target| other.path.is_within(&path) && path.is_within(&other.path);
            if targets.iter().any(same) {
                return Err(Error::DuplicateTarget);
            }
            let folder = file.parent().and_then(|folder| folder.to_str());
            let folder =
                AbsPath::parse(folder.ok_or(Error::BadPath)?).map_err(|_| Error::BadPath)?;
            let shared = |other: &AbsPath| folder.is_within(other) && other.is_within(&folder);
            if folders.iter().any(shared) {
                return Err(Error::SharedFolder);
            }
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

    /// Told, through [`Probe::midway`] with [`Midway::Written`], when the new text has been
    /// written over the file: how a test fails `apply` or changes the file after that point.
    pub fn with_probe(self, probe: Box<dyn Probe + Send>) -> Self {
        Self {
            probe: Mutex::new(Some(probe)),
            ..self
        }
    }

    fn check_block(&self, bytes: u64) -> Result<(), Error> {
        let cap = self.settings.max_block_bytes;
        if bytes > cap {
            return Err(Error::BlockTooLarge { bytes, cap });
        }
        Ok(())
    }

    /// The folder of `target`, open. Refused when the folder of another target is the same
    /// object, reached by another path (a bind mount, a mapped drive), or cannot be told from it.
    fn folder_of(&self, target: &Target) -> Result<Node, Error> {
        let folder = open_folder(&target.path)?;
        let own = folder.meta().map_err(|_| Error::BadFolder)?.id;
        for other in self.list.iter().filter(|other| other.file != target.file) {
            // `folder` stays open, so its identity cannot pass to another object meanwhile.
            let other = find_folder(&other.path).and_then(|found| match found {
                Some(node) => Ok(Some(node.meta()?.id)),
                None => Ok(None),
            });
            check_distinct(own, other)?;
        }
        Ok(folder)
    }

    /// The change of the block of `file` to `rendered`. Reads that file and no other; the folders
    /// of the other targets are opened, not listed, to tell them from the folder of `file`.
    pub fn plan(&self, file: &Path, rendered: &str) -> Result<Plan, Error> {
        let target = self.target_of(file)?;
        let block = rendered.trim_end_matches(['\r', '\n']);
        let version =
            block_version(block.lines().next().unwrap_or("")).ok_or(Error::BadRendered)?;
        if !matches!(locate(block, version), Ok(Some(range)) if range == (0..block.len())) {
            return Err(Error::BadRendered);
        }
        let block_bytes = block.len() as u64;
        self.check_block(block_bytes)?;
        let folder = self.folder_of(target)?;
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
        self.check_size(after.as_bytes())?;
        Ok(Plan {
            file: file.to_owned(),
            tool: target.tool,
            change,
            diff: diff_limited(old_block, block, self.settings.max_diff_cells),
            before: existing.as_deref().map(|text| sha(text.as_bytes())),
            read,
            after: after.into_bytes(),
            block_bytes,
            max_block_bytes: self.settings.max_block_bytes,
        })
    }

    /// Writes the plan if the file is still the object it read, with the same text, and the new
    /// text fits in `max_file_bytes`. `day` (`AAAA-MM-DD`) names the copy.
    /// `gate` decides each [`Step`]; only [`Decision::Allowed`] lets it run. The write is asked
    /// once the folder is open and the file is still the one of the plan, and before the copy
    /// or anything else is written; a plan without change asks nothing and writes nothing.
    pub fn apply(
        &self,
        plan: &Plan,
        day: &str,
        mut gate: impl FnMut(Step<'_>) -> Decision,
    ) -> Result<Applied, Error> {
        let target = self.target_of(&plan.file)?;
        self.check_size(&plan.after)?;
        self.check_block(plan.block_bytes)?;
        check_day(day)?;
        let folder = self.folder_of(target)?;
        let name = target.tool.file_name();
        let (file, id, backup) = match plan.before {
            None => {
                match folder.listed(name) {
                    Err(sys::Error::Missing(_)) => {}
                    Ok(_) => return Err(Error::Changed),
                    Err(error) => return Err(error.into()),
                }
                allowed(&mut gate, Step::Write { into: &plan.file })?;
                let (file, meta) =
                    folder
                        .create_private_file(name)
                        .map_err(|error| match error {
                            sys::Error::Exists(_) => Error::Changed,
                            other => other.into(),
                        })?;
                (file, meta.id, None)
            }
            Some(hash) => {
                let read = plan.read.ok_or(Error::Changed)?;
                if plan.change == Change::Unchanged {
                    self.reopen(&folder, name, false, read, hash)?;
                    return Ok(Applied {
                        change: Change::Unchanged,
                        backup: None,
                    });
                }
                let (file, backup) =
                    self.open_to_rewrite(&folder, &plan.file, read, hash, day, &mut gate)?;
                (file, read, Some(backup))
            }
        };
        if let Err(cause) = self.write_and_confirm(&folder, &plan.file, file, id, &plan.after) {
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

    /// Refuses a text to be written that `read` would refuse afterwards.
    pub(crate) fn check_size(&self, after: &[u8]) -> Result<(), Error> {
        if after.len() as u64 > self.settings.max_file_bytes {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    /// Opens the entry `name` again: it has to be the object `read` with the text of `hash`.
    pub(crate) fn reopen(
        &self,
        folder: &Node,
        name: &str,
        write: bool,
        read: Identity,
        hash: [u8; 32],
    ) -> Result<(std::fs::File, sys::Meta, String), Error> {
        let (mut file, meta) = folder.open_file(name, write).map_err(|error| match error {
            sys::Error::Missing(_) => Error::Changed,
            other => other.into(),
        })?;
        if read != meta.id {
            return Err(Error::Changed);
        }
        let text = self.read(&mut file, meta)?;
        if sha(text.as_bytes()) != hash {
            return Err(Error::Changed);
        }
        Ok((file, meta, text))
    }

    /// The file at `path`, still the object `read` with the text of `hash`, open to be
    /// rewritten, and the copy made of it. Both the write and the copy are asked to `gate`.
    pub(crate) fn open_to_rewrite(
        &self,
        folder: &Node,
        path: &Path,
        read: Identity,
        hash: [u8; 32],
        day: &str,
        gate: &mut impl FnMut(Step<'_>) -> Decision,
    ) -> Result<(std::fs::File, PathBuf), Error> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::NotListed)?;
        let (mut file, meta, text) = self.reopen(folder, name, true, read, hash)?;
        allowed(gate, Step::Write { into: path })?;
        // Checked again after the gate, which may take long, so a file changed meanwhile
        // gets no copy.
        self.still(folder, name, &mut file, meta, hash)?;
        let backup = self.write_backup(folder, path, day, text.as_bytes(), gate)?;
        // The name has to still be the object read: on Linux an editor that saves by
        // renaming leaves the open descriptor on the old, unlinked file. An edit made
        // after this last check is lost without notice (docs/risks.md, "Bloco de
        // instruções na pasta da ferramenta").
        self.still(folder, name, &mut file, meta, hash)?;
        Ok((file, backup))
    }

    /// Writes `after` over the open `file`, the object `id`, in place, so it keeps its owner,
    /// access list and mode; has it and the folder on disk and reads the name back, which has
    /// to be still `id` with the text `after`.
    pub(crate) fn write_and_confirm(
        &self,
        folder: &Node,
        path: &Path,
        mut file: std::fs::File,
        id: Identity,
        after: &[u8],
    ) -> Result<(), Error> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::NotListed)?;
        file.rewind()?;
        file.write_all(after)?;
        file.set_len(after.len() as u64)?;
        file.sync_all()?;
        drop(file);
        if let Some(probe) = self
            .probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            probe.midway(&Mutation::WriteFile(path.to_owned()), Midway::Written)?;
        }
        folder.sync()?;
        let (mut read, meta) = folder.open_file(name, false)?;
        if meta.id != id || self.read(&mut read, meta)?.as_bytes() != after {
            return Err(Error::NotVerified);
        }
        Ok(())
    }

    fn target_of(&self, file: &Path) -> Result<&Target, Error> {
        let found = self.list.iter().find(|target| target.file == file);
        found.ok_or(Error::NotListed)
    }

    /// Whether the open `file` is still the object `meta` with the text of `hash`, still the
    /// entry `name`, and, read on the handle again, still a regular file with one name: a hard
    /// link made meanwhile would share the rewrite with another path. An object left with no
    /// name (replaced by a rename, or removed) is `Changed`, as the entry is.
    fn still(
        &self,
        folder: &Node,
        name: &str,
        file: &mut std::fs::File,
        meta: sys::Meta,
        hash: [u8; 32],
    ) -> Result<(), Error> {
        let now = sys::file_meta(file)?;
        if now.id != meta.id || now.links == 0 {
            return Err(Error::Changed);
        }
        file.rewind()?;
        let same = sha(self.read(file, now)?.as_bytes()) == hash;
        if !same || !folder.holds(name, meta.id)? {
            return Err(Error::Changed);
        }
        Ok(())
    }

    pub(crate) fn read(&self, file: &mut std::fs::File, meta: sys::Meta) -> Result<String, Error> {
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

    /// Creates the copy of `bytes` at the first free name of the day, never replacing one,
    /// private to its owner from the instant it exists. A copy that fails partway keeps its
    /// name: copies are never removed.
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
        for n in 1..=self.settings.max_backups {
            let copy = copy_name(name, day, n);
            match folder.listed(&copy) {
                Err(sys::Error::Missing(_)) => {}
                Ok(_) => continue,
                Err(error) => return Err(error.into()),
            }
            let into = file.with_file_name(&copy);
            allowed(
                gate,
                Step::Backup {
                    of: file,
                    into: &into,
                },
            )?;
            let mut out = match folder.create_private_file(&copy) {
                Err(sys::Error::Exists(_)) => continue,
                other => other?.0,
            };
            out.write_all(bytes)?;
            out.sync_all()?;
            folder.sync()?;
            return Ok(into);
        }
        Err(Error::BackupsExhausted)
    }

    /// The longest name a copy of `name` can get.
    pub(crate) fn longest_copy_name(&self, name: &str) -> String {
        copy_name(name, "AAAA-MM-DD", self.settings.max_backups)
    }
}

fn copy_name(name: &str, day: &str, n: u32) -> String {
    match n {
        1 => format!("{name}.antes-{day}"),
        n => format!("{name}.antes-{day}-{n}"),
    }
}

/// Whether a target may use the folder `own` next to another target, whose folder is `other`:
/// `None` when it does not exist, an error when the system did not say which object it is.
fn check_distinct(own: Identity, other: Result<Option<Identity>, Error>) -> Result<(), Error> {
    match other {
        Ok(Some(id)) if id == own => Err(Error::SharedFolder),
        Ok(_) => Ok(()),
        Err(_) => Err(Error::UnknownFolder),
    }
}

pub(crate) fn open_folder(path: &AbsPath) -> Result<Node, Error> {
    find_folder(path)?.ok_or(Error::BadFolder)
}

/// Opens the folder of `path` from the root of its volume, name by name, each one relative to
/// the folder opened before it and never through a link, as the fence does. Where the system
/// can (Windows), each folder is held in place as soon as it is open, so none of them can be
/// renamed or moved while the last one is open. Everywhere, the names are then walked again
/// and each one has to be the object of the first walk. `None` when the first walk finds that
/// a folder of the path does not exist.
fn find_folder(path: &AbsPath) -> Result<Option<Node>, Error> {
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
        let child = match node.child(name) {
            Err(sys::Error::Missing(_)) => return Ok(None),
            other => other.map_err(|_| Error::BadFolder)?,
        };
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
    Ok(Some(node))
}

fn allowed(gate: &mut impl FnMut(Step<'_>) -> Decision, step: Step<'_>) -> Result<(), Error> {
    match gate(step) {
        Decision::Allowed => Ok(()),
        Decision::RequiresApproval | Decision::Denied => Err(Error::NotAuthorized),
    }
}

pub(crate) fn check_day(day: &str) -> Result<(), Error> {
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
    Ok(())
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

pub(crate) fn sha(bytes: &[u8]) -> [u8; 32] {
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
    // A byte order mark is not part of the first line; the range still counts its bytes.
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (mut begin, mut end, mut offset) = (None, None, text.len() - body.len());
    for line in body.split_inclusive('\n') {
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
    fn a_folder_is_told_from_another_by_its_identity() {
        let id = |volume, file| Identity { volume, file };
        let own = id(1, 7);
        assert!(matches!(
            check_distinct(own, Ok(Some(own))),
            Err(Error::SharedFolder)
        ));
        for other in [Some(id(1, 8)), Some(id(2, 7)), None] {
            assert!(check_distinct(own, Ok(other)).is_ok(), "{other:?}");
        }
        for error in [Error::BadFolder, Error::Io(io::Error::other("no answer"))] {
            assert!(matches!(
                check_distinct(own, Err(error)),
                Err(Error::UnknownFolder)
            ));
        }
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
