//! Answers the `PreToolUse` hook of this tool: a command whose output the core lets be compacted
//! runs through the configured compactor. In any other case there is no answer, and the command
//! runs as it was written.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use ads_contracts::{ManifestInstructionsV1, RecordUsageEventV1Role as Role};
use ads_core::output_compaction::{OutputCompactionPolicy, Refusal, Request};
use serde_json::{Value, json};

const EVENT: &str = "PreToolUse";
const SHELL_TOOL: &str = "Bash";
/// Largest payload or configuration file read; a larger one leaves the command unchanged.
pub const MAX_BYTES: u64 = 1 << 20;

/// Why the command stays as it is. It never carries the command, a path or the payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unchanged {
    /// An option is unknown, repeated, missing or has no value.
    Arguments,
    /// The policy file cannot be read or is invalid.
    Policy,
    /// The instructions file, which lists the restricted folders, cannot be read or is invalid.
    Instructions,
    /// The compactor is not an absolute path of a program that exists.
    Compactor,
    /// The payload is not the documented one, or is too large.
    Input,
    /// Another event or another tool.
    NotShell,
    /// A folder cannot be resolved, so it cannot be told from a restricted one.
    Folder,
    /// The policy of the core said no.
    Refused(Refusal),
}

pub struct Settings {
    role: Role,
    policy: OutputCompactionPolicy,
    work_folders: Vec<String>,
    /// As configured and, for the ones that exist, as the system resolves them.
    restricted_folders: Vec<String>,
    /// Already quoted for the shell.
    compactor: String,
}

impl Settings {
    /// `--role`, `--policy`, `--instructions`, `--compactor` and one or more `--work-folder`,
    /// each followed by its value. No option has a default: a missing one is refused.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, Unchanged> {
        let (mut role, mut policy, mut instructions, mut compactor) = (None, None, None, None);
        let mut work_folders = Vec::new();
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            let value = args.next().ok_or(Unchanged::Arguments)?;
            let option = match name.as_str() {
                "--role" => &mut role,
                "--policy" => &mut policy,
                "--instructions" => &mut instructions,
                "--compactor" => &mut compactor,
                "--work-folder" => {
                    work_folders.push(value);
                    continue;
                }
                _ => return Err(Unchanged::Arguments),
            };
            if option.replace(value).is_some() {
                return Err(Unchanged::Arguments);
            }
        }
        let (Some(role), Some(policy), Some(instructions), Some(compactor)) =
            (role, policy, instructions, compactor)
        else {
            return Err(Unchanged::Arguments);
        };
        if work_folders.is_empty() {
            return Err(Unchanged::Refused(Refusal::UnknownWorkFolders));
        }
        let policy = read_text(&policy)
            .and_then(|text| OutputCompactionPolicy::from_toml(&text).ok())
            .ok_or(Unchanged::Policy)?;
        Ok(Self {
            role: serde_json::from_value(json!(role)).or(Err(Unchanged::Arguments))?,
            policy: policy.without_diffs(),
            work_folders,
            restricted_folders: restricted_folders(&instructions)?,
            compactor: quoted_program(&compactor).ok_or(Unchanged::Compactor)?,
        })
    }

    fn decide(&self, command: &str, cwd: &str, folders: &[&str]) -> Result<(), Unchanged> {
        let request = Request {
            role: self.role,
            command,
            cwd,
            work_folders: folders,
            restricted_folders: &self.restricted_folders,
        };
        self.policy.decide(&request).map_err(Unchanged::Refused)
    }

    /// The decision of the core compares paths by their text. Here the folders of the command are
    /// also resolved on the disk, with the repositories around them, which git reads whole, and the
    /// folders where git keeps their history.
    fn check_resolved(&self, command: &str, cwd: &str) -> Result<(), Unchanged> {
        if self.restricted_folders.is_empty() {
            return Ok(());
        }
        let cwd = resolve(Path::new(cwd)).or(Err(Unchanged::Folder))?;
        let mut folders = vec![cwd.clone()];
        for folder in &self.work_folders {
            folders.push(resolve(Path::new(folder)).or(Err(Unchanged::Folder))?);
        }
        for word in command.split_ascii_whitespace() {
            // Resolving a network path would contact its server before the user allows the command.
            if word.starts_with("//") {
                return Err(Unchanged::Folder);
            }
            match resolve(&cwd.join(word)) {
                Ok(path) => folders.push(path),
                // Most words are not paths; the text of the ones that are was already compared.
                Err(
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename,
                ) => {}
                Err(_) => return Err(Unchanged::Folder),
            }
        }
        let repositories: Vec<PathBuf> = folders.iter().filter_map(|f| repository(f)).collect();
        for repository in &repositories {
            folders.extend(metadata(repository).or(Err(Unchanged::Folder))?);
        }
        folders.extend(repositories);
        let folders: Option<Vec<&str>> = folders.iter().map(|folder| folder.to_str()).collect();
        let folders = folders.ok_or(Unchanged::Folder)?;
        self.decide(command, folders[0], &folders)
    }
}

/// The answer to one payload, as the JSON the tool reads from the standard output.
///
/// It has no `permissionDecision`: `allow` would skip the permission prompt of the user.
pub fn answer(input: &[u8], settings: &Settings) -> Result<String, Unchanged> {
    let payload: Value = serde_json::from_slice(input).or(Err(Unchanged::Input))?;
    let text = |value: &Value| value.as_str().map(str::to_owned).ok_or(Unchanged::Input);
    if text(&payload["hook_event_name"])? != EVENT || text(&payload["tool_name"])? != SHELL_TOOL {
        return Err(Unchanged::NotShell);
    }
    let cwd = text(&payload["cwd"])?;
    let command = text(&payload["tool_input"]["command"])?;

    let work_folders: Vec<&str> = settings.work_folders.iter().map(String::as_str).collect();
    settings.decide(&command, &cwd, &work_folders)?;
    settings.check_resolved(&command, &cwd)?;

    // The tool replaces the whole input, so the other fields go back as they came.
    let mut updated = payload["tool_input"].clone();
    updated["command"] = json!(format!("{} {}", settings.compactor, command.trim()));
    let output = json!({ "hookEventName": EVENT, "updatedInput": updated });
    Ok(json!({ "hookSpecificOutput": output }).to_string())
}

/// Relative paths are refused: they would name a file of the folder the agent works in.
fn read_text(path: &str) -> Option<String> {
    if !Path::new(path).is_absolute() {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_BYTES).then_some(text)
}

fn restricted_folders(instructions: &str) -> Result<Vec<String>, Unchanged> {
    let manifest: ManifestInstructionsV1 = read_text(instructions)
        .and_then(|text| toml::from_str(&text).ok())
        .ok_or(Unchanged::Instructions)?;
    let mut folders = Vec::new();
    for folder in manifest.restricted_paths.as_slice() {
        match resolve(Path::new(folder.as_str())) {
            Ok(path) => folders.push(path.to_str().ok_or(Unchanged::Folder)?.to_owned()),
            Err(ErrorKind::NotFound) => {}
            Err(_) => return Err(Unchanged::Folder),
        }
        folders.push(folder.as_str().to_owned());
    }
    Ok(folders)
}

/// A program that does not exist would make the command fail instead of running unchanged.
fn quoted_program(program: &str) -> Option<String> {
    let path = Path::new(program);
    let quotable = !program.contains(|c: char| c == '\'' || c.is_control());
    let runs = path.is_absolute() && fs::metadata(path).is_ok_and(|found| is_program(path, &found));
    (quotable && runs).then(|| format!("'{program}'"))
}

#[cfg(unix)]
fn is_program(_: &Path, found: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    found.is_file() && found.permissions().mode() & 0o111 != 0
}

/// The shell is Git Bash: it runs executables and scripts that name their interpreter. Batch
/// files are left out, because their shell would expand `%` in the arguments.
#[cfg(not(unix))]
fn is_program(path: &Path, found: &fs::Metadata) -> bool {
    let executable = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("com")
    });
    let script = || {
        let mut start = [0; 2];
        fs::File::open(path).is_ok_and(|mut file| file.read_exact(&mut start).is_ok())
            && start == *b"#!"
    };
    found.is_file() && (executable || script())
}

/// The path without links. Windows answers in the `\\?\` form, which the core does not compare.
fn resolve(path: &Path) -> Result<PathBuf, ErrorKind> {
    let resolved = fs::canonicalize(path).map_err(|error| error.kind())?;
    let plain = resolved.to_str().and_then(|text| {
        let rest = text.strip_prefix(r"\\?\")?;
        Some(match rest.strip_prefix(r"UNC\") {
            Some(share) => PathBuf::from(format!(r"\\{share}")),
            None => PathBuf::from(rest),
        })
    });
    Ok(plain.unwrap_or(resolved))
}

/// The folders git reads for the repository at `root`: the one `.git` is or names, the one shared
/// by linked worktrees and the ones objects are borrowed from. Any of them may be outside `root`.
fn metadata(root: &Path) -> Result<Vec<PathBuf>, ErrorKind> {
    let dot = resolve(&root.join(".git"))?;
    let git = if dot.is_dir() {
        dot
    } else {
        let pointer = read_line_file(&dot)?.ok_or(ErrorKind::NotFound)?;
        let target = pointer.strip_prefix("gitdir:");
        follow(root, target.ok_or(ErrorKind::InvalidData)?.trim())?
    };
    let common = match read_line_file(&git.join("commondir"))? {
        Some(path) => follow(&git, path.trim())?,
        None => git.clone(),
    };
    let mut objects = Vec::new();
    match resolve(&common.join("objects")) {
        Ok(path) => objects.push(path),
        Err(ErrorKind::NotFound) => {}
        Err(error) => return Err(error),
    }
    let mut next = 0;
    while let Some(store) = objects.get(next).cloned() {
        next += 1;
        let borrowed = read_line_file(&store.join("info/alternates"))?.unwrap_or_default();
        for line in borrowed.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // Git reads a quoted line with escapes, which are not decoded here.
            if line.starts_with('"') {
                return Err(ErrorKind::InvalidData);
            }
            match follow(&store, line) {
                Ok(path) if !objects.contains(&path) => objects.push(path),
                // Git skips a store that is not there.
                Ok(_) | Err(ErrorKind::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
    }
    objects.extend([git, common]);
    Ok(objects)
}

/// A path written in a file of git, resolved. A network path is not contacted.
fn follow(base: &Path, path: &str) -> Result<PathBuf, ErrorKind> {
    if path.starts_with("//") || path.starts_with(r"\\") {
        return Err(ErrorKind::InvalidData);
    }
    resolve(&base.join(path))
}

/// `None` when the file is not there.
fn read_line_file(path: &Path) -> Result<Option<String>, ErrorKind> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.kind()),
    };
    let mut text = String::new();
    let read = file.take(MAX_BYTES + 1).read_to_string(&mut text);
    read.map_err(|error| error.kind())?;
    if text.len() as u64 > MAX_BYTES {
        return Err(ErrorKind::InvalidData);
    }
    Ok(Some(text))
}

fn repository(folder: &Path) -> Option<PathBuf> {
    let mut around = folder.ancestors();
    let root = around.find(|above| fs::symlink_metadata(above.join(".git")).is_ok());
    root.map(Path::to_path_buf)
}
