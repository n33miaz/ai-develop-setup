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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputCompactionPolicy {
    enabled_roles: Vec<Role>,
    commands: Vec<Command>,
    include_diffs: bool,
    case_sensitive_paths: bool,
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
        let Some(path) = self.components(path) else {
            return true;
        };
        restricted.iter().any(|folder| {
            self.components(folder)
                .is_none_or(|folder| path.starts_with(&folder) || folder.starts_with(&path))
        })
    }

    /// Treats the `/c/dir` spelling of POSIX shells on Windows as `c:/dir`.
    fn components(&self, path: &str) -> Option<Vec<String>> {
        let mut parts = split_path(path, self.case_sensitive_paths)?;
        if parts.first().is_some_and(|root| root == "/")
            && parts
                .get(1)
                .is_some_and(|part| part.len() == 1 && part.as_bytes()[0].is_ascii_alphabetic())
        {
            parts.remove(0);
            parts[0].push(':');
        }
        // Drive letters never differ by case.
        if let Some(drive) = parts.first_mut().filter(|part| part.ends_with(':')) {
            drive.make_ascii_lowercase();
        }
        Some(parts)
    }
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

fn log_shows_hunks(arg: &str) -> bool {
    ["-p", "-u", "-c"].contains(&arg)
        || ["-U", "-L", "-W"].iter().any(|flag| arg.starts_with(flag))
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
