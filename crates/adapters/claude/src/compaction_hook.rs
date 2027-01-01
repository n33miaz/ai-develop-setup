//! Answers the `PreToolUse` hook of this tool: a command whose output the core lets be compacted
//! runs through the configured compactor. In any other case there is no answer, and the command
//! runs as it was written.
//!
//! The two mistakes do not cost the same. A command left as it is costs some tokens; one compacted
//! when it should not be sends the text of a restricted folder to another program. So what may
//! change the output of git is on a closed list, and in doubt the command stays as it is.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::{env, fs};

use ads_contracts::{ManifestInstructionsV1, RecordUsageEventV1Role as Role};
use ads_core::output_compaction::{Command, OutputCompactionPolicy, Refusal, Request, named_paths};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const EVENT: &str = "PreToolUse";
const SHELL_TOOL: &str = "Bash";
/// Largest payload or configuration file read; a larger one leaves the command unchanged.
pub const MAX_BYTES: u64 = 1 << 20;
/// Most files, folders and entries looked at; a larger tree leaves the command unchanged.
const MAX_ENTRIES: usize = 100_000;
/// Most links followed in one path, as on Linux.
const MAX_LINKS: usize = 40;
/// What git takes off the end of a path written in a file; the spaces before it are of the path.
const LINE_END: [char; 2] = ['\r', '\n'];
/// The variables of git that change neither what `git status` and `git log` read nor what they print,
/// by its documentation. Any other `GIT_` one leaves the command as it is. The pager only runs when
/// the output is a terminal.
pub const HARMLESS_VARIABLES: [&str; 10] = [
    "GIT_ASKPASS",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_EDITOR",
    "GIT_OPTIONAL_LOCKS",
    "GIT_PAGER",
    "GIT_SEQUENCE_EDITOR",
    "GIT_TERMINAL_PROMPT",
];
/// The settings a repository may have, in lower case and with `*` for the quoted name: they name no
/// file that `git status` or `git log` reads and change no text of theirs. Any other one leaves the
/// command as it is.
pub const HARMLESS_SETTINGS: [&str; 23] = [
    "branch.*.merge",
    "branch.*.rebase",
    "branch.*.remote",
    "core.bare",
    "core.filemode",
    "core.ignorecase",
    "core.logallrefupdates",
    "core.precomposeunicode",
    "core.repositoryformatversion",
    "core.symlinks",
    "extensions.objectformat",
    "extensions.relativeworktrees",
    "extensions.worktreeconfig",
    "remote.*.fetch",
    "remote.*.mirror",
    "remote.*.prune",
    "remote.*.pushurl",
    "remote.*.tagopt",
    "remote.*.url",
    "submodule.*.active",
    "submodule.*.url",
    "user.email",
    "user.name",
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
    /// The compactor is not an absolute path of a program that exists, or not the scanned one.
    Compactor,
    /// The payload is not the documented one, or is too large.
    Input,
    /// Another event or another tool.
    NotShell,
    /// A folder cannot be resolved, so it cannot be told from a restricted one.
    Folder,
    /// A variable may make git read or print what is not checked.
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
    program: PathBuf,
    /// SHA-256, in hex, of the program the scan gate let in.
    sha256: String,
}

impl Settings {
    /// `--role`, `--policy`, `--instructions`, `--compactor`, `--compactor-sha256` and one or
    /// more `--work-folder`, each followed by its value. No option has a default: a missing one is refused.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, Unchanged> {
        let (mut role, mut policy, mut instructions, mut compactor) = (None, None, None, None);
        let mut sha256 = None;
        let mut work_folders = Vec::new();
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            let value = args.next().ok_or(Unchanged::Arguments)?;
            let option = match name.as_str() {
                "--role" => &mut role,
                "--policy" => &mut policy,
                "--instructions" => &mut instructions,
                "--compactor" => &mut compactor,
                "--compactor-sha256" => &mut sha256,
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
        let (Some(role), Some(policy), Some(instructions), Some(compactor), Some(sha256)) =
            (role, policy, instructions, compactor, sha256)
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
            program: PathBuf::from(&compactor),
            compactor: quoted_program(&compactor).ok_or(Unchanged::Compactor)?,
            sha256,
        })
    }

    /// The program may have been replaced since the setting was enabled, as by an update.
    fn check_scanned(&self) -> Result<(), Unchanged> {
        let found = file_sha256(&self.program).ok_or(Unchanged::Compactor)?;
        let same = found.eq_ignore_ascii_case(&self.sha256);
        same.then_some(()).ok_or(Unchanged::Compactor)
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

    /// The decision of the core compares paths by their text. Here the same paths are also resolved
    /// on the disk, with the repositories around them, which git reads whole, and the folders where
    /// git keeps their history.
    fn check_resolved(&self, command: &str, cwd: &str) -> Result<(), Unchanged> {
        if self.restricted_folders.is_empty() {
            return Ok(());
        }
        let git = Command::of(command).ok_or(Unchanged::Refused(Refusal::Unrecognized))?;
        if git != Command::Ls && environment_may_change_git() {
            return Err(Unchanged::Environment);
        }
        let mut reader = Reader {
            settings: self,
            command: git,
            seen: HashSet::new(),
            entries: 0,
        };
        let cwd = reader.folder(Path::new(""), cwd)?;
        let cwd_text = cwd.to_str().ok_or(Unchanged::Folder)?;
        let mut folders = vec![cwd.clone()];
        for folder in &self.work_folders {
            folders.push(reader.folder(Path::new(""), folder)?);
        }
        let named = named_paths(command, cwd_text);
        for path in named.ok_or(Unchanged::Refused(Refusal::Unrecognized))? {
            // One that does not exist may still be written, in a repository around it.
            folders.push(reader.locate(&cwd, path)?.0);
        }
        let mut repositories = Vec::new();
        for folder in &folders {
            add_repositories(folder, &mut repositories);
        }
        if git != Command::Ls {
            for folder in reader.check_links(repositories.clone())? {
                if git == Command::GitStatus && !repositories.contains(&folder) {
                    repositories.push(folder);
                }
            }
        }
        // The history may be of a repository elsewhere, such as the main one of a linked worktree.
        let mut git_folders = Vec::new();
        let mut next = 0;
        while let Some(repository) = repositories.get(next).cloned() {
            next += 1;
            let found = reader.git_folders(&repository)?;
            for folder in &found {
                add_repositories(folder, &mut repositories);
            }
            git_folders.extend(found);
        }
        self.decide(command, cwd_text, &[])?;
        if git != Command::Ls {
            reader.check_links(git_folders)?;
        }
        Ok(())
    }
}

/// The only way to what the disk has of a repository: `locate` compares every path with the
/// restricted folders and counts it before `read` or `list` opens it.
struct Reader<'a> {
    settings: &'a Settings,
    command: Command,
    /// The folders where links were already looked for.
    seen: HashSet<PathBuf>,
    entries: usize,
}

impl Reader<'_> {
    fn count(&mut self) -> Result<(), Unchanged> {
        self.entries += 1;
        let within = self.entries <= MAX_ENTRIES;
        within.then_some(()).ok_or(Unchanged::Folder)
    }

    fn compare(&self, path: &Path) -> Result<(), Unchanged> {
        let text = path.to_str().ok_or(Unchanged::Folder)?;
        self.settings.decide(self.command.words(), text, &[])
    }

    /// `path`, relative to `base`, without links, and whether it exists.
    fn locate(
        &mut self,
        base: &Path,
        path: impl AsRef<Path>,
    ) -> Result<(PathBuf, bool), Unchanged> {
        self.count()?;
        let path = join(base, path.as_ref()).ok_or(Unchanged::Folder)?;
        let found = resolve(&path).ok_or(Unchanged::Folder)?;
        self.compare(&found.0)?;
        Ok(found)
    }

    /// The same for what has to exist.
    fn folder(&mut self, base: &Path, path: impl AsRef<Path>) -> Result<PathBuf, Unchanged> {
        let (path, exists) = self.locate(base, path)?;
        exists.then_some(path).ok_or(Unchanged::Folder)
    }

    /// `None` when the file is not there.
    fn read(&mut self, base: &Path, path: &str) -> Result<Option<String>, Unchanged> {
        let (path, exists) = self.locate(base, path)?;
        let text = exists.then(|| read_file(&path).ok_or(Unchanged::Folder));
        text.transpose()
    }

    /// Nothing when the folder is not there.
    fn list(&mut self, base: &Path, path: &str) -> Result<Vec<fs::DirEntry>, Unchanged> {
        let (path, exists) = self.locate(base, path)?;
        let mut entries = Vec::new();
        if exists {
            for entry in fs::read_dir(path).or(Err(Unchanged::Folder))? {
                self.count()?;
                entries.push(entry.or(Err(Unchanged::Folder))?);
            }
        }
        Ok(entries)
    }

    /// Any git command may read what is behind a link, below the work tree or inside its own
    /// folders: `git status` lists it and `git log` takes attributes from it. The arguments do not
    /// show that there is one, so every link below `pending` is checked before the folder it leads
    /// to is read. Returns the folders that have a `.git`, which only `git status` also reads.
    fn check_links(&mut self, mut pending: Vec<PathBuf>) -> Result<Vec<PathBuf>, Unchanged> {
        let mut repositories = Vec::new();
        while let Some(folder) = pending.pop() {
            if !self.seen.insert(folder.clone()) {
                continue;
            }
            for entry in self.list(&folder, "")? {
                let kind = entry.file_type().or(Err(Unchanged::Folder))?;
                if kind.is_dir() {
                    pending.push(entry.path());
                } else if kind.is_symlink() {
                    let (target, _) = self.locate(&folder, entry.path())?;
                    if target.is_dir() {
                        pending.push(target);
                    }
                }
            }
            if exists(&folder.join(".git")) {
                repositories.push(folder);
            }
        }
        Ok(repositories)
    }

    /// The folders git reads for the repository at `root`: the one `.git` is or names, or `root`
    /// itself when it is bare, the one shared by linked worktrees and the ones objects are borrowed
    /// from. Any of them may be outside `root`. The linked worktrees, whose files are in the same
    /// history, are only compared.
    fn git_folders(&mut self, root: &Path) -> Result<Vec<PathBuf>, Unchanged> {
        self.compare(root)?;
        let dot = match self.locate(root, ".git")? {
            (dot, true) => dot,
            _ if is_bare(root) => root.to_path_buf(),
            _ => return Err(Unchanged::Folder),
        };
        let git = if dot.is_dir() {
            dot
        } else {
            let pointer = self.read(&dot, "")?.unwrap_or_default();
            let target = pointer.strip_prefix("gitdir: ").ok_or(Unchanged::Folder)?;
            self.folder(root, target.trim_end_matches(LINE_END))?
        };
        let common = match self.read(&git, "commondir")? {
            Some(path) => self.folder(&git, path.trim_end_matches(LINE_END))?,
            None => git.clone(),
        };
        let mut bare = self.core_bare(&common, "config")? == Some(true);
        // The ones of the worktrees count only against it: git may not read them.
        for folder in [&common, &git] {
            bare &= self.core_bare(folder, "config.worktree")? != Some(false);
        }
        for entry in self.list(&common, "worktrees")? {
            let admin = entry.path();
            // The path of the `.git` file of the worktree, which may be deleted or not mounted.
            if let Some(pointer) = self.read(&admin, "gitdir")? {
                let path = Path::new(pointer.trim_end_matches([' ', '\t', '\r', '\n']));
                let above = path.parent().ok_or(Unchanged::Folder)?;
                self.locate(&admin, if path.ends_with(".git") { above } else { path })?;
            }
            bare &= self.core_bare(&admin, "config.worktree")? != Some(false);
        }
        // Git does not record where the main worktree is when it is not around this folder.
        if !bare && common.file_name().is_none_or(|name| name != ".git") {
            return Err(Unchanged::Folder);
        }
        let mut found = vec![git, common.clone()];
        // Git skips a store that is not there.
        if let (objects, true) = self.locate(&common, "objects")? {
            found.push(objects);
        }
        let mut next = 2;
        while let Some(store) = found.get(next).cloned() {
            next += 1;
            let borrowed = self.read(&store, "info/alternates")?.unwrap_or_default();
            for line in borrowed.split('\n') {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                // Git reads a quoted line with escapes, which are not decoded here.
                if line.starts_with('"') {
                    return Err(Unchanged::Folder);
                }
                let (path, exists) = self.locate(&store, line)?;
                if exists && !found.contains(&path) {
                    found.push(path);
                }
            }
        }
        Ok(found)
    }

    /// The last `core.bare` of a configuration, true only when written as `true`.
    fn core_bare(&mut self, folder: &Path, name: &str) -> Result<Option<bool>, Unchanged> {
        let text = self.read(folder, name)?.unwrap_or_default();
        listed_bare(&text).ok_or(Unchanged::Folder)
    }
}

/// `XDG_CONFIG_HOME` moves the configuration of the user as `GIT_CONFIG_GLOBAL` does, so it counts
/// too, except with the value git uses without it, which many systems set.
fn environment_may_change_git() -> bool {
    let redirects = |(name, _): (OsString, _)| {
        let mut name = name.to_string_lossy().into_owned();
        if cfg!(windows) {
            name.make_ascii_uppercase();
        }
        name.starts_with("GIT_") && !HARMLESS_VARIABLES.contains(&name.as_str())
    };
    let user = env::var_os("XDG_CONFIG_HOME").filter(|folder| !folder.is_empty());
    let usual = env::var_os("HOME").map(|home| Path::new(&home).join(".config"));
    user.is_some_and(|folder| usual.is_none_or(|usual| usual != Path::new(&folder)))
        || env::vars_os().any(redirects)
}

/// The answer to one payload, as the JSON the tool reads from the standard output.
///
/// It has no `permissionDecision`: `allow` would skip the permission prompt of the user. The rules
/// of the user are matched against the new command, and a deny or ask rule applies when any
/// subcommand matches it. So the original one stays as a subcommand, which runs only if the
/// compactor fails: the hook cannot read every place a rule may come from. The compactor may fail
/// after running the command, so the core only accepts the ones that are safe to repeat.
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
    settings.check_scanned()?;

    // The tool replaces the whole input, so the other fields go back as they came.
    let mut updated = payload["tool_input"].clone();
    let original = command.trim();
    updated["command"] = json!(format!("{} {original} || {original}", settings.compactor));
    let output = json!({ "hookEventName": EVENT, "updatedInput": updated });
    Ok(json!({ "hookSpecificOutput": output }).to_string())
}

/// Relative paths are refused: they would name a file of the folder the agent works in.
pub(crate) fn read_text(path: &str) -> Option<String> {
    if !Path::new(path).is_absolute() {
        return None;
    }
    read_file(Path::new(path))
}

/// Only a regular file, with its size. The open one is asked, because the entry may change before
/// it is opened.
fn open_file(path: &Path) -> Option<(fs::File, u64)> {
    let mut options = fs::File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // `O_NONBLOCK`: opening a pipe would wait for its other end. The number is not the same on
        // every system and processor.
        #[cfg(not(any(
            target_vendor = "apple",
            all(
                any(target_os = "linux", target_os = "android"),
                any(target_arch = "x86_64", target_arch = "aarch64")
            )
        )))]
        compile_error!("check the number of O_NONBLOCK for this target");
        let apple = cfg!(target_vendor = "apple");
        options.custom_flags(if apple { 4 } else { 0o4000 });
    }
    let file = options.read(true).open(path).ok()?;
    let found = file.metadata().ok()?;
    found.is_file().then_some((file, found.len()))
}

fn read_file(path: &Path) -> Option<String> {
    let (file, size) = open_file(path)?;
    if size > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_BYTES).then_some(text)
}

/// SHA-256, in hex. One byte past the size is enough to tell a file that grows from the scanned one.
fn file_sha256(path: &Path) -> Option<String> {
    let (file, size) = open_file(path)?;
    let mut file = file.take(size.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut block = vec![0; 64 << 10];
    loop {
        match file.read(&mut block) {
            Ok(0) => break,
            Ok(read) => hasher.update(&block[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let digest = hasher.finalize();
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(crate) fn restricted_folders(instructions: &str) -> Result<Vec<String>, Unchanged> {
    let manifest: ManifestInstructionsV1 = read_text(instructions)
        .and_then(|text| toml::from_str(&text).ok())
        .ok_or(Unchanged::Instructions)?;
    let mut folders = Vec::new();
    for folder in manifest.restricted_paths.as_slice() {
        let (path, _) = resolve(Path::new(folder.as_str())).ok_or(Unchanged::Folder)?;
        folders.push(path.to_str().ok_or(Unchanged::Folder)?.to_owned());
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

/// `path` where it is complete, or after `base` where it is relative to it. `None` for a network path
/// and, on Windows, for a drive without a root (`C:dir`) or a root without a drive (`\dir`): the rest
/// would come from the current folder of this process, which is not where git starts from. Joined to
/// `base` they could stop looking like what they are, so they are checked before.
pub(crate) fn join(base: &Path, path: &Path) -> Option<PathBuf> {
    let drive = matches!(path.components().next(), Some(Component::Prefix(_)));
    let partial = cfg!(windows) && drive != path.has_root();
    (!partial && !is_network(path)).then(|| base.join(path))
}

/// The path without links, and whether it exists: what is missing is added to the part that is there.
/// `None` for a network path, also one a link leads to: resolving it would contact its server before
/// the user allows the command.
pub(crate) fn resolve(path: &Path) -> Option<(PathBuf, bool)> {
    let mut path = path.to_path_buf();
    'links: for _ in 0..MAX_LINKS {
        let whole = std::path::absolute(&path).ok()?;
        if is_network(&path) || is_network(&whole) {
            return None;
        }
        let mut at = PathBuf::new();
        let mut parts = whole.components();
        while let Some(part) = parts.next() {
            match part {
                // What is before it has no links, so its parent is the one in the text.
                Component::ParentDir => {
                    at.pop();
                }
                Component::Normal(name) => match fs::symlink_metadata(at.join(name)) {
                    Ok(found) if found.is_symlink() => {
                        path = join(&at, &without_prefix(fs::read_link(at.join(name)).ok()?))?;
                        path.extend(parts);
                        continue 'links;
                    }
                    Ok(_) => at.push(name),
                    Err(error) if is_missing(error.kind()) => {
                        // Programs do not agree on what `..` after a missing folder is.
                        if parts.clone().any(|part| part == Component::ParentDir) {
                            return None;
                        }
                        let found = without_prefix(fs::canonicalize(&at).ok()?);
                        return Some((found.join(name).join(parts.as_path()), false));
                    }
                    Err(_) => return None,
                },
                _ => at.push(part),
            }
        }
        return Some((without_prefix(fs::canonicalize(at).ok()?), true));
    }
    None
}

fn is_missing(kind: ErrorKind) -> bool {
    use ErrorKind::{InvalidFilename, NotADirectory, NotFound};
    matches!(kind, NotFound | NotADirectory | InvalidFilename)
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

/// The last `core.bare` of a configuration. `None` when a setting is not on the list, a section
/// header does not end or a value goes on in the next line.
fn listed_bare(config: &str) -> Option<Option<bool>> {
    let mut bare = None;
    let mut section = String::new();
    for line in config.trim_start_matches('\u{feff}').lines() {
        let mut line = line.trim_start();
        while let Some(header) = line.strip_prefix('[') {
            let (name, rest) = split_header(header)?;
            section = match name.split_once(char::is_whitespace) {
                Some((name, _)) => format!("{name}.*"),
                None => name.to_owned(),
            };
            line = rest.trim_start();
        }
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let end = line.find(|c: char| c == '=' || c.is_whitespace());
        let (key, value) = line.split_at(end.unwrap_or(line.len()));
        let setting = format!("{section}.{key}").to_ascii_lowercase();
        if line.ends_with('\\') || !HARMLESS_SETTINGS.contains(&setting.as_str()) {
            return None;
        }
        if setting == "core.bare" {
            bare = Some(value.trim_start().strip_prefix('=').map(str::trim) == Some("true"));
        }
    }
    Some(bare)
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
