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
    /// also resolved on the disk, with the repositories around them, which git reads whole.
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
    let runs = path.is_absolute() && fs::metadata(path).is_ok_and(|found| is_program(&found));
    (quotable && runs).then(|| format!("'{program}'"))
}

#[cfg(unix)]
fn is_program(found: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    found.is_file() && found.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_program(found: &fs::Metadata) -> bool {
    found.is_file()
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

fn repository(folder: &Path) -> Option<PathBuf> {
    let mut around = folder.ancestors();
    let root = around.find(|above| fs::symlink_metadata(above.join(".git")).is_ok());
    root.map(Path::to_path_buf)
}
