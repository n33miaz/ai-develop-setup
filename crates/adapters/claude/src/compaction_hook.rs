//! Answers the `PreToolUse` hook of this tool: a command whose output the core lets be compacted
//! runs through the configured compactor. In any other case there is no answer, and the command
//! runs as it was written.

use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use ads_contracts::{ManifestInstructionsV1, RecordUsageEventV1Role as Role};
use ads_core::output_compaction::{Command, OutputCompactionPolicy, Refusal, Request};
use serde_json::{Value, json};

const EVENT: &str = "PreToolUse";
const SHELL_TOOL: &str = "Bash";
/// Largest payload or configuration file read; a larger one leaves the command unchanged.
pub const MAX_BYTES: u64 = 1 << 20;
/// Most entries read while looking for links; a larger tree leaves the command unchanged.
const MAX_ENTRIES: usize = 100_000;
/// Most links followed in one path, as on Linux.
const MAX_LINKS: usize = 40;
/// The variables that make git read another repository or configuration.
const GIT_VARIABLES: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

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
    /// A variable makes git read a repository or a configuration that is not checked.
    Environment,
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
        let git = Command::of(command).filter(|command| *command != Command::Ls);
        let is_set = |name: &&str| std::env::var_os(name).is_some();
        if git.is_some() && GIT_VARIABLES.iter().any(is_set) {
            return Err(Unchanged::Environment);
        }
        let cwd = resolve(Path::new(cwd)).or(Err(Unchanged::Folder))?;
        let mut folders = vec![cwd.clone()];
        for folder in &self.work_folders {
            folders.push(resolve(Path::new(folder)).or(Err(Unchanged::Folder))?);
        }
        for word in command.split_ascii_whitespace() {
            match resolve(&cwd.join(word)) {
                Ok(path) => folders.push(path),
                // Most words are not paths; the text of the ones that are was already compared.
                Err(
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename,
                ) => {}
                Err(_) => return Err(Unchanged::Folder),
            }
        }
        let mut repositories = Vec::new();
        for folder in &folders {
            add_repositories(folder, &mut repositories);
        }
        let mut walk = Walk::default();
        if git == Some(Command::GitStatus) {
            let nested = self.check_links(Command::GitStatus, repositories.clone(), &mut walk)?;
            for folder in nested {
                if !repositories.contains(&folder) {
                    repositories.push(folder);
                }
            }
        }
        // The history may be of a repository elsewhere, such as the main one of a linked worktree.
        let mut git_folders = Vec::new();
        let mut next = 0;
        while let Some(repository) = repositories.get(next).cloned() {
            next += 1;
            let found = metadata(&repository).or(Err(Unchanged::Folder))?;
            for folder in &found.git {
                add_repositories(folder, &mut repositories);
            }
            git_folders.extend(found.git);
            folders.extend(found.worktrees);
        }
        folders.extend(repositories);
        let all = folders.iter().chain(&git_folders);
        let all: Option<Vec<&str>> = all.map(|folder| folder.to_str()).collect();
        let all = all.ok_or(Unchanged::Folder)?;
        self.decide(command, all[0], &all)?;
        if let Some(git) = git {
            self.check_links(git, git_folders, &mut walk)?;
        }
        Ok(())
    }

    /// `git status` lists what is behind a junction, also one that took the place of a tracked
    /// folder, and any git command reads through the ones inside its own folders. The arguments do
    /// not show that there is one, so every link below `pending` is checked before the folder it
    /// leads to is read. Returns the folders that have a `.git`, which `git status` also reads.
    fn check_links(
        &self,
        command: Command,
        mut pending: Vec<PathBuf>,
        walk: &mut Walk,
    ) -> Result<Vec<PathBuf>, Unchanged> {
        let unknown = |_| Unchanged::Folder;
        let mut repositories = Vec::new();
        while let Some(folder) = pending.pop() {
            if !walk.seen.insert(folder.clone()) {
                continue;
            }
            if exists(&folder.join(".git")) {
                repositories.push(folder.clone());
            }
            for entry in fs::read_dir(&folder).map_err(unknown)? {
                let entry = entry.map_err(unknown)?;
                walk.entries += 1;
                if walk.entries > MAX_ENTRIES {
                    return Err(Unchanged::Folder);
                }
                let kind = entry.file_type().map_err(unknown)?;
                if kind.is_dir() {
                    pending.push(entry.path());
                } else if kind.is_symlink() {
                    let target = match resolve(&entry.path()) {
                        Ok(target) => target,
                        // A broken link lists nothing.
                        Err(ErrorKind::NotFound | ErrorKind::NotADirectory) => continue,
                        Err(_) => return Err(Unchanged::Folder),
                    };
                    let text = target.to_str().ok_or(Unchanged::Folder)?;
                    self.decide(command.words(), text, &[text])?;
                    if target.is_dir() {
                        pending.push(target);
                    }
                }
            }
        }
        Ok(repositories)
    }
}

/// What was already read while looking for links.
#[derive(Default)]
struct Walk {
    seen: HashSet<PathBuf>,
    entries: usize,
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
    read_file(Path::new(path)).ok()
}

/// Only a regular file: opening a pipe waits for its other end.
fn read_file(path: &Path) -> Result<String, ErrorKind> {
    let kind = |error: std::io::Error| error.kind();
    if !fs::metadata(path).map_err(kind)?.is_file() {
        return Err(ErrorKind::InvalidData);
    }
    let file = fs::File::open(path).map_err(kind)?;
    let mut text = String::new();
    file.take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(kind)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(ErrorKind::InvalidData);
    }
    Ok(text)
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

/// The path without links. A network path, also one a link leads to, is an error: resolving it
/// would contact its server before the user allows the command.
fn resolve(path: &Path) -> Result<PathBuf, ErrorKind> {
    let mut path = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match follow_first_link(&path)? {
            Some(target) => path = target,
            None => {
                let resolved = fs::canonicalize(&path).map_err(|error| error.kind())?;
                return Ok(without_prefix(resolved));
            }
        }
    }
    Err(ErrorKind::InvalidData)
}

/// The path with its first link replaced by its target, or `None` when it has no link.
fn follow_first_link(path: &Path) -> Result<Option<PathBuf>, ErrorKind> {
    let kind = |error: std::io::Error| error.kind();
    let whole = std::path::absolute(path).map_err(kind)?;
    if is_network(path) || is_network(&whole) {
        return Err(ErrorKind::InvalidData);
    }
    let mut at = PathBuf::new();
    let mut parts = whole.components();
    while let Some(part) = parts.next() {
        match part {
            // What is before it has no links, so its parent is the one in the text.
            Component::ParentDir => {
                at.pop();
            }
            Component::Normal(name) => {
                at.push(name);
                if fs::symlink_metadata(&at).map_err(kind)?.is_symlink() {
                    let target = without_prefix(fs::read_link(&at).map_err(kind)?);
                    at.pop();
                    at.push(target);
                    at.extend(parts);
                    return Ok(Some(at));
                }
            }
            _ => at.push(part),
        }
    }
    Ok(None)
}

/// Two separators of either kind at the start, which also covers the device paths of Windows.
fn is_network(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let mut start = text.chars();
    let mut separator = || matches!(start.next(), Some('/' | '\\'));
    separator() && separator()
}

/// Windows answers in the `\\?\` form, which the core does not compare. What is not on a drive or
/// a share keeps it, and is refused.
fn without_prefix(path: PathBuf) -> PathBuf {
    let plain = path.to_str().and_then(|text| {
        let rest = text.strip_prefix(r"\\?\")?;
        match rest.strip_prefix(r"UNC\") {
            Some(share) => Some(PathBuf::from(format!(r"\\{share}"))),
            None => (rest.as_bytes().get(1) == Some(&b':')).then(|| PathBuf::from(rest)),
        }
    });
    plain.unwrap_or(path)
}

struct Metadata {
    /// The folders git reads.
    git: Vec<PathBuf>,
    /// The linked worktrees, whose files are in the same history.
    worktrees: Vec<PathBuf>,
}

/// The folders git reads for the repository at `root`: the one `.git` is or names, or `root` itself
/// when it is bare, the one shared by linked worktrees and the ones objects are borrowed from. Any
/// of them may be outside `root`.
fn metadata(root: &Path) -> Result<Metadata, ErrorKind> {
    let dot = match resolve(&root.join(".git")) {
        Err(ErrorKind::NotFound) if is_bare(root) => root.to_path_buf(),
        found => found?,
    };
    let git = if dot.is_dir() {
        dot
    } else {
        let pointer = read_line_file(&dot)?.ok_or(ErrorKind::NotFound)?;
        let target = pointer.strip_prefix("gitdir:");
        follow(
            root,
            Path::new(target.ok_or(ErrorKind::InvalidData)?.trim()),
        )?
    };
    let common = match read_line_file(&git.join("commondir"))? {
        Some(path) => follow(&git, Path::new(path.trim()))?,
        None => git.clone(),
    };
    let (admins, worktrees) = linked_worktrees(&common)?;
    let mut bare = core_bare(&common.join("config"))? == Some(true);
    // The ones of the worktrees count only against it: git may not read them.
    for folder in [&common, &git].into_iter().chain(&admins) {
        bare &= core_bare(&folder.join("config.worktree"))? != Some(false);
    }
    // Git does not record where the main worktree is when it is not around this folder.
    if !bare && common.file_name().is_none_or(|name| name != ".git") {
        return Err(ErrorKind::InvalidData);
    }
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
            match follow(&store, Path::new(line)) {
                Ok(path) if !objects.contains(&path) => objects.push(path),
                // Git skips a store that is not there.
                Ok(_) | Err(ErrorKind::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
    }
    objects.extend([git, common]);
    Ok(Metadata {
        git: objects,
        worktrees,
    })
}

/// The folders git keeps for the linked worktrees, and the worktrees.
fn linked_worktrees(common: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), ErrorKind> {
    let kind = |error: std::io::Error| error.kind();
    let (mut admins, mut worktrees) = (Vec::new(), Vec::new());
    let entries = match resolve(&common.join("worktrees")) {
        Ok(folder) => fs::read_dir(folder).map_err(kind)?,
        Err(ErrorKind::NotFound) => return Ok((admins, worktrees)),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let admin = entry.map_err(kind)?.path();
        // The path of the `.git` file of the worktree.
        let pointer = read_line_file(&admin.join("gitdir"))?;
        admins.push(admin.clone());
        let Some(pointer) = pointer else {
            continue;
        };
        let folder = Path::new(pointer.trim()).parent();
        let folder = folder.ok_or(ErrorKind::InvalidData)?;
        match follow(&admin, folder) {
            Ok(folder) => worktrees.push(folder),
            // Deleted by hand or not mounted: its text is still compared.
            Err(ErrorKind::NotFound) => worktrees.push(admin.join(folder)),
            Err(error) => return Err(error),
        }
    }
    Ok((admins, worktrees))
}

/// The last `core.bare` of a configuration, true only when written as `true`. A configuration that
/// cannot be told or that makes git list another folder is an error; any key named `worktree` counts.
fn core_bare(config: &Path) -> Result<Option<bool>, ErrorKind> {
    let text = read_line_file(config)?.unwrap_or_default();
    let settings = settings(&text).ok_or(ErrorKind::InvalidData)?;
    if settings.iter().any(|setting| setting.key == "worktree") {
        return Err(ErrorKind::InvalidData);
    }
    let mut settings = settings.iter().rev();
    let bare = settings.find(|setting| setting.section == "core" && setting.key == "bare");
    Ok(bare.map(|setting| setting.value == "true"))
}

struct Setting<'a> {
    /// What is between the brackets, in lower case.
    section: String,
    /// In lower case.
    key: String,
    value: &'a str,
}

/// `None` when the configuration includes another file, has a section header that does not end or a
/// value that goes on in the next line.
fn settings(config: &str) -> Option<Vec<Setting<'_>>> {
    let mut settings = Vec::new();
    let mut section = String::new();
    for line in config.trim_start_matches('\u{feff}').lines() {
        let mut line = line.trim_start();
        while let Some(header) = line.strip_prefix('[') {
            let (name, rest) = split_header(header)?;
            section = name.to_ascii_lowercase();
            if section.starts_with("include") {
                return None;
            }
            line = rest.trim_start();
        }
        if line.ends_with('\\') {
            return None;
        }
        let end = line.find(|c: char| c == '=' || c.is_whitespace());
        let (key, value) = line.split_at(end.unwrap_or(line.len()));
        settings.push(Setting {
            section: section.clone(),
            key: key.to_ascii_lowercase(),
            value: value.trim_start().trim_start_matches('=').trim(),
        });
    }
    Some(settings)
}

/// What is before and after the `]` of a section header. One inside the quoted name does not end it.
fn split_header(header: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    let mut chars = header.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            ']' if !quoted => return Some((&header[..at], &header[at + 1..])),
            _ => {}
        }
    }
    None
}

/// A path written in a file of git, resolved. Joined to `base` it could stop looking like a network
/// path, so it is checked before.
fn follow(base: &Path, path: &Path) -> Result<PathBuf, ErrorKind> {
    if is_network(path) {
        return Err(ErrorKind::InvalidData);
    }
    resolve(&base.join(path))
}

/// `None` when the file is not there.
fn read_line_file(path: &Path) -> Result<Option<String>, ErrorKind> {
    match resolve(path) {
        Ok(path) => read_file(&path).map(Some),
        Err(ErrorKind::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Adds every folder from `folder` up that looks like a repository. Git skips the ones it finds
/// invalid, so the nearest does not hide the others.
fn add_repositories(folder: &Path, repositories: &mut Vec<PathBuf>) {
    for above in folder.ancestors() {
        let found = exists(&above.join(".git")) || is_bare(above);
        if found && !repositories.iter().any(|known| known == above) {
            repositories.push(above.to_path_buf());
        }
    }
}

/// What git takes for a repository without a `.git` entry.
fn is_bare(folder: &Path) -> bool {
    let has = |name: &str| exists(&folder.join(name));
    has("HEAD") && (has("commondir") || has("objects") && has("refs"))
}

/// Also true for a link, without following it.
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
