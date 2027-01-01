//! Per-role opt-in and the pure decision on whether a command's output may be compacted.

use ads_contracts::RecordUsageEventV1Role as Role;
use serde::Deserialize;

use crate::memory_layers::split_path;
use crate::repeatable_command::is_repeatable;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/output-compaction.toml");

/// Only commands whose arguments the decision knows how to check.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum Command {
    #[serde(rename = "git status")]
    GitStatus,
    #[serde(rename = "git log")]
    GitLog,
    #[serde(rename = "ls")]
    Ls,
}

impl Command {
    /// The one `decide` checks in this text. `None` for `git diff` and for what it refuses.
    pub fn of(command: &str) -> Option<Self> {
        parse(command)?.command
    }

    pub const fn words(self) -> &'static str {
        match self {
            Self::GitStatus => "git status",
            Self::GitLog => "git log",
            Self::Ls => "ls",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputCompactionPolicy {
    enabled_roles: Vec<Role>,
    commands: Vec<Command>,
    include_diffs: bool,
    case_sensitive_paths: bool,
    /// Absent in documents written before the key: off.
    #[serde(default)]
    proxy_telemetry: bool,
}

/// Turning the setting on in one agent settings file, for the sessions that load it.
#[derive(Clone, Copy, Debug)]
pub struct SettingRequest<'a> {
    pub role: Role,
    pub settings_file: &'a str,
    /// Every folder those sessions work in, repository roots included. Empty is refused.
    pub work_folders: &'a [&'a str],
    /// The `restricted_paths` of the instructions configuration.
    pub restricted_folders: &'a [String],
}

/// What an allowed setting may cover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingRules {
    /// First words of the commands. Their arguments still go through `decide`, one by one.
    pub commands: Vec<&'static str>,
    pub proxy_telemetry: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub role: Role,
    pub command: &'a str,
    pub cwd: &'a str,
    /// Every folder the profile works in, repository roots included.
    pub work_folders: &'a [&'a str],
    /// The `restricted_paths` of the instructions configuration.
    pub restricted_folders: &'a [String],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    RoleDisabled,
    RestrictedFolder,
    /// Shell syntax or a form the decision cannot check.
    Unrecognized,
    Diff,
    NotListed,
    /// An option that may write, run another program or is not known: the caller runs the command
    /// again when the compactor fails.
    NotRepeatable,
    /// The folders of the sessions were not given, so none can be told from a restricted one.
    UnknownWorkFolders,
}

/// What was recorded about the compactor before it may be enabled.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRecord {
    /// SHA-256, in hex, of the binary built from the scanned commit or published for it.
    pub binary_sha256: String,
    /// The full id of the commit that was scanned.
    pub source_commit: String,
    pub binary_origin: BinaryOrigin,
    /// How many items the scanner reported; zero is a pass.
    pub reported: usize,
    #[serde(default)]
    pub accepted: Vec<AcceptedItem>,
    /// Whether it reads session stores, which may hold output of restricted folders.
    pub reads_session_stores: bool,
}

/// How the scanned source is tied to the binary.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOrigin {
    BuiltFromSource,
    PublishedChecksum,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptedItem {
    pub item: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanRefusal {
    NoSourceCommit,
    /// The binary to run is not the one of the record.
    AnotherBinary,
    /// Not every reported item was recorded and accepted with a reason.
    UnacceptedItems,
    ReadsSessionStores,
}

struct Parsed<'a> {
    /// `None` is `git diff`.
    command: Option<Command>,
    folders: Vec<&'a str>,
    args: Vec<&'a str>,
}

impl OutputCompactionPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    /// The same policy with every diff refused, whatever `include_diffs` says.
    #[must_use]
    pub fn without_diffs(self) -> Self {
        Self {
            include_diffs: false,
            ..self
        }
    }

    /// The security gate of the setting. `binary_sha256` is the hash, in hex, of the program
    /// that would run.
    pub fn decide_scan(&self, record: &ScanRecord, binary_sha256: &str) -> Result<(), ScanRefusal> {
        let commit = &record.source_commit;
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ScanRefusal::NoSourceCommit);
        }
        if !record.binary_sha256.eq_ignore_ascii_case(binary_sha256) {
            return Err(ScanRefusal::AnotherBinary);
        }
        let mut items: Vec<&str> = record
            .accepted
            .iter()
            .filter(|one| !one.reason.trim().is_empty())
            .map(|one| one.item.trim())
            .filter(|item| !item.is_empty())
            .collect();
        items.sort_unstable();
        items.dedup();
        if items.len() != record.reported || record.accepted.len() != record.reported {
            return Err(ScanRefusal::UnacceptedItems);
        }
        if record.reads_session_stores {
            return Err(ScanRefusal::ReadsSessionStores);
        }
        Ok(())
    }

    /// The role and folder rules of the setting, without asking for a command to compact:
    /// recording output sizes compacts nothing.
    pub fn decide_recording(&self, request: &SettingRequest<'_>) -> Result<(), Refusal> {
        if !self.enabled_roles.contains(&request.role) {
            return Err(Refusal::RoleDisabled);
        }
        if request.work_folders.is_empty() {
            return Err(Refusal::UnknownWorkFolders);
        }
        let mut paths = request.work_folders.iter().chain([&request.settings_file]);
        if paths.any(|path| self.touches_restricted(path, request.restricted_folders)) {
            return Err(Refusal::RestrictedFolder);
        }
        Ok(())
    }

    pub fn decide_setting(&self, request: &SettingRequest<'_>) -> Result<SettingRules, Refusal> {
        self.decide_recording(request)?;
        let mut commands = Vec::new();
        // Twice the same command would run two hooks for it, in no documented order.
        for words in self.commands.iter().map(|command| command.words()) {
            if !commands.contains(&words) {
                commands.push(words);
            }
        }
        if self.include_diffs {
            commands.push("git diff");
        }
        if commands.is_empty() {
            return Err(Refusal::NotListed);
        }
        Ok(SettingRules {
            commands,
            proxy_telemetry: self.proxy_telemetry,
        })
    }

    pub fn decide(&self, request: &Request<'_>) -> Result<(), Refusal> {
        if !self.enabled_roles.contains(&request.role) {
            return Err(Refusal::RoleDisabled);
        }
        let mut folders = request.work_folders.to_vec();
        folders.push(request.cwd);
        if folders
            .iter()
            .any(|folder| self.touches_restricted(folder, request.restricted_folders))
        {
            return Err(Refusal::RestrictedFolder);
        }

        let parsed = parse(request.command).ok_or(Refusal::Unrecognized)?;
        if named_paths(request.command, request.cwd)
            .ok_or(Refusal::Unrecognized)?
            .iter()
            .any(|path| self.touches_restricted(path, request.restricted_folders))
        {
            return Err(Refusal::RestrictedFolder);
        }

        // What a link below a folder points to is only known on the disk, while the command runs.
        if !request.restricted_folders.is_empty() && follows_links(&parsed) {
            return Err(Refusal::Unrecognized);
        }

        let diff = match parsed.command {
            None => true,
            Some(Command::GitLog) => parsed.args.iter().any(|arg| log_shows_hunks(arg)),
            Some(Command::GitStatus) => parsed.args.iter().any(|arg| status_shows_hunks(arg)),
            Some(Command::Ls) => false,
        };
        if diff && !self.include_diffs {
            return Err(Refusal::Diff);
        }
        if !is_repeatable(parsed.command, &parsed.args) {
            return Err(Refusal::NotRepeatable);
        }
        match parsed.command {
            Some(command) if !self.commands.contains(&command) => Err(Refusal::NotListed),
            _ => Ok(()),
        }
    }

    /// Inside a restricted folder or containing one. Paths that cannot be
    /// resolved count as restricted. Comparison is lexical: no disk access.
    fn touches_restricted(&self, path: &str, restricted: &[String]) -> bool {
        if restricted.is_empty() {
            return false;
        }
        let Some(paths) = self.readings(path) else {
            return true;
        };
        restricted.iter().any(|folder| {
            self.readings(folder).is_none_or(|folders| {
                paths
                    .iter()
                    .any(|path| folders.iter().any(|folder| path.overlaps(folder)))
            })
        })
    }

    /// `/c/dir` is `c:/dir` in POSIX shells on Windows and a folder of the
    /// current drive in other programs, so it has both readings. Windows
    /// device paths (`//./`, `//?/`) can name any folder and have none.
    fn readings(&self, path: &str) -> Option<Vec<Location>> {
        if is_device_path(path) {
            return None;
        }
        let mut parts = split_path(path, self.case_sensitive_paths)?;
        for part in &mut parts {
            // Windows drops trailing dots and spaces: `dir.` opens `dir`.
            part.truncate(part.trim_end_matches(['.', ' ']).len());
            if part.is_empty() {
                return None;
            }
            if !self.case_sensitive_paths {
                // Some letters only meet in uppercase, as in `gate::same_name_loosely`.
                *part = part.to_uppercase().to_lowercase();
            }
        }
        // Drive letters never differ by case.
        let root = parts.remove(0).to_ascii_lowercase();
        if root != "/" {
            return Some(vec![Location {
                drive: Some(root),
                parts,
            }]);
        }
        let mut readings = Vec::new();
        if let Some(letter) = parts
            .first()
            .filter(|part| part.len() == 1 && part.as_bytes()[0].is_ascii_alphabetic())
        {
            readings.push(Location {
                drive: Some(format!("{}:", letter.to_ascii_lowercase())),
                parts: parts[1..].to_vec(),
            });
        }
        readings.push(Location { drive: None, parts });
        Some(readings)
    }
}

struct Location {
    /// `None` when the path does not name one: it may be on any drive.
    drive: Option<String>,
    parts: Vec<String>,
}

impl Location {
    fn overlaps(&self, other: &Self) -> bool {
        (self.drive.is_none() || other.drive.is_none() || self.drive == other.drive)
            && (self.parts.starts_with(&other.parts) || other.parts.starts_with(&self.parts))
    }
}

fn is_device_path(path: &str) -> bool {
    let path = path.trim().replace('\\', "/");
    path.starts_with("//")
        && matches!(
            path.split('/').find(|part| !part.is_empty()),
            Some("." | "?")
        )
}

/// Accepts one plain command: no quoting, escaping, chaining, redirection,
/// expansion or globbing, so that words are the arguments the program gets.
fn parse(command: &str) -> Option<Parsed<'_>> {
    // `cmd.exe` replaces what is between two `%`, even in different words.
    if command.matches('%').count() > 1
        || !command
            .chars()
            .all(|c| c.is_alphanumeric() || " \t-_./:=+%~".contains(c))
    {
        return None;
    }
    let mut words = command.split_ascii_whitespace();
    let mut folders = Vec::new();
    let command = match words.next()? {
        "ls" => Some(Command::Ls),
        "git" => loop {
            match words.next()? {
                "--no-pager" => {}
                "-C" => folders.push(words.next()?),
                "status" => break Some(Command::GitStatus),
                "log" => break Some(Command::GitLog),
                "diff" => break None,
                _ => return None,
            }
        },
        _ => return None,
    };
    let args: Vec<&str> = words.collect();
    let unresolvable = |word: &&str| {
        word.starts_with('~')
            || word.contains("=~")
            || (!word.starts_with('-') && (word.starts_with(':') || word.contains('%')))
    };
    if folders.iter().chain(&args).any(unresolvable) {
        return None;
    }
    Some(Parsed {
        command,
        folders,
        args,
    })
}

/// Every path the command may name, its `-C` folders included, joined to the folder it is relative
/// to; `None` when the command is not understood. `decide` compares them by their text, and a
/// caller with disk access follows their links. Some, such as an option read as a path, may not exist.
#[must_use]
pub fn named_paths(command: &str, cwd: &str) -> Option<Vec<String>> {
    let parsed = parse(command)?;
    let mut base = cwd.to_owned();
    let mut paths = Vec::new();
    for folder in parsed.folders {
        base = join(&base, folder)?;
        paths.push(base.clone());
    }
    let mut only_paths = false;
    for arg in parsed.args {
        for value in path_values(arg, only_paths) {
            paths.push(join(&base, value)?);
        }
        only_paths |= arg == "--";
    }
    Some(paths)
}

/// The parts of an argument that may be a path: all of it, since the value of an option may start
/// with `-` too, the value of an option, and what follows a colon (`HEAD:file`, `-L1:file`). Short
/// options can be grouped (`-wOfile`), so a joined value may start after any of the first letters.
fn path_values(arg: &str, only_paths: bool) -> impl Iterator<Item = &str> {
    let option = arg.starts_with('-');
    let value = arg.split_once('=').filter(|_| option).map(|(_, v)| v);
    let group = arg.strip_prefix('-').unwrap_or_default();
    let letters = group.bytes().take_while(u8::is_ascii_alphabetic).count();
    let joined = (1..=letters)
        .filter(move |_| !only_paths)
        .map(move |end| &group[end..]);
    let after_colon = arg
        .match_indices(':')
        .filter(move |(at, _)| !names_drive(&arg[..*at], option))
        .map(|(at, _)| &arg[at + 1..]);
    std::iter::once(arg)
        .chain(value)
        .chain(joined)
        .chain(after_colon)
}

/// Whether the text before a colon ends in a drive, which `join` reads with the path.
fn names_drive(before: &str, option: bool) -> bool {
    let drive = match before.split_once('=') {
        Some((_, value)) if option => value,
        _ => before,
    };
    drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic()
}

fn join(base: &str, path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return (bytes.get(2) == Some(&b'/')).then(|| path.to_owned());
    }
    Some(if path.starts_with('/') {
        path.to_owned()
    } else {
        // After a root, one more separator would make it a network path.
        format!("{}/{path}", base.strip_suffix('/').unwrap_or(base))
    })
}

/// Whether the output may depend on what is behind the links the command finds: `ls` with any option
/// not known to describe only the link itself, and `git status` with all untracked or the ignored
/// files, which on Windows goes into junctions.
fn follows_links(parsed: &Parsed<'_>) -> bool {
    let mut args = parsed.args.iter();
    match parsed.command {
        Some(Command::Ls) => args
            .take_while(|arg| **arg != "--")
            .any(|arg| !describes_only_links(arg)),
        Some(Command::GitStatus) => {
            args.any(|arg| abbreviates(arg, &["--ignored"]) || lists_all_untracked(arg))
        }
        _ => false,
    }
}

/// A path, or options of `ls` that never look at the target of a link; long ones by the whole name.
fn describes_only_links(arg: &str) -> bool {
    match arg.strip_prefix('-') {
        Some(option) if option.starts_with('-') => matches!(
            arg,
            "--all"
                | "--almost-all"
                | "--color=never"
                | "--directory"
                | "--human-readable"
                | "--recursive"
                | "--reverse"
        ),
        Some(group) => group.chars().all(|letter| "aAlhrtS1dR".contains(letter)),
        None => true,
    }
}

fn lists_all_untracked(arg: &str) -> bool {
    let mode = if arg.starts_with("--") {
        if !abbreviates(arg, &["--untracked-files"]) {
            return false;
        }
        arg.split_once('=').map_or("", |(_, mode)| mode)
    } else {
        match arg
            .strip_prefix('-')
            .and_then(|group| group.split_once('u'))
        {
            Some((_, mode)) => mode,
            None => return false,
        }
    };
    !matches!(mode, "no" | "normal")
}

/// Git accepts unambiguous abbreviations of long options.
fn abbreviates(arg: &str, options: &[&str]) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    name.len() > 2
        && name.starts_with("--")
        && name != "--color"
        && options.iter().any(|option| option.starts_with(name))
}

/// Git groups short options; the text after `-S` and `-G` is a search value.
fn short_group_shows_hunks(arg: &str) -> bool {
    arg.strip_prefix('-')
        .filter(|group| !group.starts_with('-'))
        .and_then(|group| group.split(['S', 'G']).next())
        .is_some_and(|options| options.contains(['p', 'u', 'c', 'U', 'L', 'W']))
}

fn log_shows_hunks(arg: &str) -> bool {
    short_group_shows_hunks(arg)
        || abbreviates(
            arg,
            &[
                "--patch",
                "--patch-with-raw",
                "--patch-with-stat",
                "--unified",
                "--function-context",
                "--word-diff",
                "--word-diff-regex",
                "--color-words",
                "--binary",
                "--cc",
                "--dd",
                "--diff-merges",
                "--remerge-diff",
            ],
        )
}

fn status_shows_hunks(arg: &str) -> bool {
    abbreviates(arg, &["--verbose"])
        || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('v'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(commands: &str, include_diffs: bool) -> OutputCompactionPolicy {
        OutputCompactionPolicy::from_toml(&format!(
            "enabled_roles = [\"executor\"]\ncommands = [{commands}]\n\
             include_diffs = {include_diffs}\ncase_sensitive_paths = false\n\
             proxy_telemetry = false"
        ))
        .unwrap()
    }

    fn decide(command: &str, cwd: &str, restricted: &str) -> Result<(), Refusal> {
        policy("\"git status\", \"git log\", \"ls\"", true).decide(&Request {
            role: Role::Executor,
            command,
            cwd,
            work_folders: &[],
            restricted_folders: &[restricted.to_owned()],
        })
    }

    fn setting(commands: &str, work: &str, restricted: &str) -> Result<SettingRules, Refusal> {
        policy(commands, false).decide_setting(&SettingRequest {
            role: Role::Executor,
            settings_file: "/var/product/settings.json",
            work_folders: &[work],
            restricted_folders: &[restricted.to_owned()],
        })
    }

    #[test]
    fn other_spellings_of_a_restricted_folder_are_refused() {
        for folder in [
            "C:/work/restricted.",
            "C:/work/restricted./repo",
            r"C:\work\restricted \repo",
            "C:/work/re\u{17f}tricted/repo",
            "C:/work/.../repo",
        ] {
            let restricted = "C:/work/restricted";
            let refused = Err(Refusal::RestrictedFolder);
            assert_eq!(decide("ls", folder, restricted), refused, "{folder}");
            let set = setting("\"ls\"", folder, restricted).map(|_| ());
            assert_eq!(set, refused, "{folder}");
        }
        let open = decide("ls", "C:/work/restricted.old", "C:/work/restricted");
        assert_eq!(open, Ok(()));
    }

    #[test]
    fn a_path_after_the_double_dash_may_start_with_a_dash() {
        for command in [
            "git log -- -x/../../restricted",
            "git status -- -x/../../restricted/a",
            "ls -- -x/../../restricted",
        ] {
            assert_eq!(
                decide(command, "/srv/open", "/srv/restricted"),
                Err(Refusal::RestrictedFolder),
                "{command}"
            );
        }
        assert_eq!(
            decide("git log -- -x/a", "/srv/open", "/srv/restricted"),
            Ok(())
        );
    }

    #[test]
    fn a_path_after_a_colon_cannot_reach_a_restricted_folder() {
        for command in [
            "git diff HEAD~1:../restricted/a HEAD:../restricted/a",
            "git log -L1:../restricted/a",
            "git log -L:name:../restricted/a",
        ] {
            assert_eq!(
                decide(command, "/srv/open", "/srv/restricted"),
                Err(Refusal::RestrictedFolder),
                "{command}"
            );
        }
        for command in ["git diff HEAD~1:a HEAD:a", "git log --format=%h:sub"] {
            assert_eq!(
                decide(command, "/srv/open", "/srv/restricted"),
                Ok(()),
                "{command}"
            );
        }
    }

    #[test]
    fn a_status_that_enters_the_folders_below_is_refused() {
        for command in [
            "git status -u",
            "git status -uall",
            "git status -suall",
            "git status --untracked-files",
            "git status --untracked=all",
            "git status --short --ignored",
            "git status --ignored=matching",
            "git status --ign",
        ] {
            assert_eq!(
                decide(command, "/srv/open", "/srv/restricted"),
                Err(Refusal::Unrecognized),
                "{command}"
            );
        }
        for command in ["git status -uno", "git status --untracked-files=normal"] {
            assert_eq!(
                decide(command, "/srv/open", "/srv/restricted"),
                Ok(()),
                "{command}"
            );
        }
    }

    #[test]
    fn the_command_is_the_first_word_that_is_not_an_option_of_git() {
        for (text, command) in [
            ("git log status", Some(Command::GitLog)),
            ("git --no-pager -C status log", Some(Command::GitLog)),
            ("git -C log status", Some(Command::GitStatus)),
            ("ls status", Some(Command::Ls)),
            ("git diff status", None),
            ("git status && ls", None),
        ] {
            assert_eq!(Command::of(text), command, "{text}");
        }
    }

    #[test]
    fn a_command_listed_twice_gets_one_rule() {
        let rules = setting(
            "\"ls\", \"git log\", \"ls\"",
            "/srv/open",
            "/srv/restricted",
        );
        assert_eq!(rules.unwrap().commands, ["ls", "git log"]);
    }
}
