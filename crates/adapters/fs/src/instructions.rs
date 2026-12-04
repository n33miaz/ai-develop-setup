//! The managed block in the instructions file of an AI tool (ADR 0031): `plan` shows the change
//! of the block and writes nothing; `apply` writes only between the markers, after a copy, and
//! moves or removes a file only with an `Allowed` decision of the caller's gate for that step.
//!
//! Only the configured files are touched, each with the name the tool documents. The folder is
//! never listed nor created, and nothing in it but the instructions file and its copies is
//! opened. The text outside the block is kept byte for byte and never reaches the plan.

use std::fmt;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ads_core::gate::Decision;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::sys::{self, Kind, Node};

const DEFAULTS_TOML: &str = include_str!("../../../../defaults/fs-instructions.toml");
const BEGIN: &str = "<!-- ads:begin instructions v";
const END: &str = "<!-- ads:end -->";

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
    /// The file name is not the one the tool documents, letter by letter.
    WrongFileName,
    DuplicateTarget,
    /// The path is not one of the configured targets.
    NotListed,
    /// The registered folder is missing, a link or not a folder.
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
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<sys::Error> for Error {
    fn from(error: sys::Error) -> Self {
        Self::Io(io::Error::other(error))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "instructions file: {error}"),
            other => write!(f, "instructions file refused: {other:?}"),
        }
    }
}

impl std::error::Error for Error {}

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
    /// The temporary file written for `of` is removed after a failure.
    RemoveTemp { of: &'a Path },
}

#[derive(Debug)]
pub struct Applied {
    pub change: Change,
    pub backup: Option<PathBuf>,
}

/// The closed list of files the user registered. Empty, it refuses everything.
pub struct Targets {
    list: Vec<(Tool, PathBuf)>,
    settings: Settings,
}

impl Targets {
    pub fn new(list: Vec<(Tool, PathBuf)>, settings: Settings) -> Result<Self, Error> {
        for (i, (tool, file)) in list.iter().enumerate() {
            if !file.is_absolute() || file.parent().is_none() {
                return Err(Error::NotAbsolute);
            }
            if file.file_name().and_then(|name| name.to_str()) != Some(tool.file_name()) {
                return Err(Error::WrongFileName);
            }
            if list[..i].iter().any(|(_, other)| other == file) {
                return Err(Error::DuplicateTarget);
            }
        }
        Ok(Self { list, settings })
    }

    /// The change of the block of `file` to `rendered`. Reads that file and nothing else.
    pub fn plan(&self, file: &Path, rendered: &str) -> Result<Plan, Error> {
        let tool = self.tool_of(file)?;
        let block = rendered.trim_end_matches(['\r', '\n']);
        let version =
            block_version(block.lines().next().unwrap_or("")).ok_or(Error::BadRendered)?;
        if !matches!(locate(block, version), Ok(Some(range)) if range == (0..block.len())) {
            return Err(Error::BadRendered);
        }
        let (folder, name) = self.open_folder(file)?;
        let existing = match folder.open_file(name, false) {
            Err(sys::Error::Missing(_)) => None,
            other => {
                let (mut file, meta) = other?;
                Some(self.read(&mut file, meta)?)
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
            tool,
            change,
            diff: diff_limited(old_block, block, self.settings.max_diff_cells),
            before: existing.as_deref().map(|text| sha(text.as_bytes())),
            after: after.into_bytes(),
        })
    }

    /// Writes the plan if the file is still the one it read. `day` (`AAAA-MM-DD`) names the copy.
    /// `gate` decides each [`Step`]; only [`Decision::Allowed`] lets it run, and the move is
    /// asked before the copy or anything else is written.
    pub fn apply(
        &self,
        plan: &Plan,
        day: &str,
        mut gate: impl FnMut(Step<'_>) -> Decision,
    ) -> Result<Applied, Error> {
        self.tool_of(&plan.file)?;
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
        if plan.change != Change::Unchanged {
            allowed(&mut gate, Step::Move { into: &plan.file })?;
        }
        let (folder, name) = self.open_folder(&plan.file)?;
        let mut backup = None;
        match plan.before {
            None => {
                let temp = self.write_temp(&folder, name, &plan.after)?;
                let (_, temp_meta) = folder.open_file(&temp, false)?;
                if let Err(error) = folder.claim(&temp, temp_meta.id)?.move_to(&folder, name) {
                    self.discard(&mut gate, &plan.file, &temp);
                    return Err(match error {
                        sys::Error::Exists(_) => Error::Changed,
                        other => other.into(),
                    });
                }
            }
            Some(hash) => {
                let (mut file, meta) =
                    folder.open_file(name, true).map_err(|error| match error {
                        sys::Error::Missing(_) => Error::Changed,
                        other => other.into(),
                    })?;
                let text = self.read(&mut file, meta)?;
                if sha(text.as_bytes()) != hash {
                    return Err(Error::Changed);
                }
                if plan.change == Change::Unchanged {
                    return Ok(Applied {
                        change: Change::Unchanged,
                        backup,
                    });
                }
                file.rewind()?;
                let text = self.read(&mut file, meta)?;
                if sha(text.as_bytes()) != hash {
                    return Err(Error::Changed);
                }
                backup =
                    Some(self.write_backup(&folder, &plan.file, name, day, text.as_bytes())?);
                let temp = self.write_temp(&folder, name, &plan.after)?;
                file.rewind()?;
                let text = self.read(&mut file, meta)?;
                if sha(text.as_bytes()) != hash {
                    self.discard(&mut gate, &plan.file, &temp);
                    return Err(Error::Changed);
                }
                drop(file);
                // Replaced by name: an edit made between the last read and the rename is lost
                // without notice (docs/risks.md, "Bloco de instruções na pasta da ferramenta").
                if let Err(error) = std::fs::rename(self.temp_path(&plan.file, &temp), &plan.file) {
                    self.discard(&mut gate, &plan.file, &temp);
                    return Err(Error::Io(error));
                }
            }
        }
        folder.sync()?;
        let (mut file, meta) = folder.open_file(name, false)?;
        if self.read(&mut file, meta)?.as_bytes() != plan.after {
            return Err(Error::NotVerified);
        }
        Ok(Applied {
            change: plan.change,
            backup,
        })
    }

    fn tool_of(&self, file: &Path) -> Result<Tool, Error> {
        let found = self.list.iter().find(|(_, listed)| listed == file);
        found.map(|(tool, _)| *tool).ok_or(Error::NotListed)
    }

    fn open_folder<'f>(&self, file: &'f Path) -> Result<(Node, &'f str), Error> {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::NotListed)?;
        let folder = file.parent().ok_or(Error::NotAbsolute)?;
        let node = Node::anchor(folder).map_err(|_| Error::BadFolder)?;
        if node.meta().map_err(|_| Error::BadFolder)?.kind != Some(Kind::Dir) {
            return Err(Error::BadFolder);
        }
        Ok((node, name))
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

    fn write_backup(
        &self,
        folder: &Node,
        file: &Path,
        name: &str,
        day: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, Error> {
        for n in 1..=self.settings.max_backups {
            let copy = match n {
                1 => format!("{name}.antes-{day}"),
                n => format!("{name}.antes-{day}-{n}"),
            };
            let mut out = match folder.create_file(&copy) {
                Err(sys::Error::Exists(_)) => continue,
                other => other?,
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                out.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            out.write_all(bytes)?;
            out.sync_all()?;
            folder.sync()?;
            return Ok(file.with_file_name(copy));
        }
        Err(Error::BackupsExhausted)
    }

    fn write_temp(&self, folder: &Node, name: &str, bytes: &[u8]) -> Result<String, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = format!(".{name}.tmp-{}-{sequence}", std::process::id());
            match folder.create_file(&temp) {
                Ok(mut out) => {
                    out.write_all(bytes)?;
                    out.sync_all()?;
                    folder.sync()?;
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

    fn temp_path(&self, file: &Path, temp: &str) -> PathBuf {
        file.with_file_name(temp)
    }

    /// Removes the temporary file `temp` of `file` if the gate allows it; otherwise it stays.
    fn discard(&self, gate: &mut impl FnMut(Step<'_>) -> Decision, file: &Path, temp: &str) {
        if allowed(gate, Step::RemoveTemp { of: file }).is_ok() {
            let _ = std::fs::remove_file(self.temp_path(file, temp));
        }
    }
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
