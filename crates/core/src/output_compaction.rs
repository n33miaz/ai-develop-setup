//! Per-role opt-in and the pure decision on whether a command's output may be compacted.

use ads_contracts::RecordUsageEventV1Role as Role;
use serde::Deserialize;

use crate::memory_layers::split_path;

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
    const fn words(self) -> &'static str {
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
    /// The folders of the sessions were not given, so none can be told from a restricted one.
    UnknownWorkFolders,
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

    pub fn decide_setting(&self, request: &SettingRequest<'_>) -> Result<SettingRules, Refusal> {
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
        let mut commands: Vec<_> = self.commands.iter().map(|c| c.words()).collect();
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
        let mut base = request.cwd.to_owned();
        for folder in &parsed.folders {
            base = join(&base, folder).ok_or(Refusal::Unrecognized)?;
            if self.touches_restricted(&base, request.restricted_folders) {
                return Err(Refusal::RestrictedFolder);
            }
        }
        for arg in &parsed.args {
            let value = match arg.strip_prefix('-') {
                Some(_) => match arg.split_once('=') {
                    Some((_, value)) => value,
                    None => continue,
                },
                None => arg,
            };
            let path = join(&base, value).ok_or(Refusal::Unrecognized)?;
            if self.touches_restricted(&path, request.restricted_folders) {
                return Err(Refusal::RestrictedFolder);
            }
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
    if !command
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

fn join(base: &str, path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return (bytes.get(2) == Some(&b'/')).then(|| path.to_owned());
    }
    Some(if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{base}/{path}")
    })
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
