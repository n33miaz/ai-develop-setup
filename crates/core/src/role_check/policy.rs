//! Decide whether the role of a session allows a shell command or a file edit.
//! Pure: nothing is read, run or written. A decision never carries the command or the path.

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Deserializer, Serialize, de};

use super::event::EventSettings;
use super::shell::{Dialect, PREFIX, Script, parse, parse_cmd};

pub const DEFAULT_POLICY: &str = include_str!("../../../../defaults/role-check.toml");

/// Substitutions and nested shells deeper than this count as unread.
const DEPTH: u32 = 8;

/// The devices that are read as the standard input; any other one is unread.
const INPUTS: [&str; 3] = ["dev/stdin", "dev/fd/0", "proc/self/fd/0"];

/// What may start a command in the text for `cmd`, beside the programs of the configuration: the
/// builtins that start nothing, then the programs with rules of their own here.
const CMD_BUILTINS: [&str; 10] = [
    "cd", "chdir", "cls", "dir", "echo", "md", "mkdir", "type", "ver", "vol",
];
const PROGRAMS: [&str; 10] = [
    "bash",
    "cmd",
    "dash",
    "env",
    "git",
    "ksh",
    "powershell",
    "pwsh",
    "sh",
    "zsh",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coordinator,
    Worker,
    Audit,
    OneOff,
}

impl Role {
    /// The name the configuration and the options of the hook use.
    pub const fn name(self) -> &'static str {
        match self {
            Role::Coordinator => "coordinator",
            Role::Worker => "worker",
            Role::Audit => "audit",
            Role::OneOff => "one_off",
        }
    }
}

/// Role and publish permission of one launched session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub role: Role,
    pub can_publish: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    DirectMerge,
    Publish,
    AuditEdit,
    AgentIdentity,
    CoauthorTrailer,
    CommitFlag,
    CoordinatorProductEdit,
    UnparsedCommand,
}

/// What a matching rule does to the call.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Deny,
    Warn,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Warn { rule: Rule, reason: &'static str },
    Deny { rule: Rule, reason: &'static str },
}

fn guidance(rule: Rule) -> &'static str {
    match rule {
        Rule::DirectMerge => "direct merges are not allowed; use the gated merge path",
        Rule::Publish => "this session may not publish; hand the commits to the coordinator",
        Rule::AuditEdit => "an audit session is read-only; report the change instead",
        Rule::AgentIdentity => "commit with plain git under the owner identity",
        Rule::CoauthorTrailer => "remove the co-author trailer from the commit message",
        Rule::CommitFlag => "remove the forbidden option from the commit",
        Rule::CoordinatorProductEdit => "a coordinator does not edit product code; delegate it",
        Rule::UnparsedCommand => {
            "the command could not be read in full; write it more simply, and give a commit its \
             message literally with `-m`, with `-F -` and one here-document, or with \
             `git commit -F <file>` in a call of its own; in PowerShell, a message with a `\"` \
             goes in a file"
        }
    }
}

/// What has been found so far in one call.
struct Call {
    session: Session,
    unread: bool,
    denied: Option<Rule>,
    warned: Option<Rule>,
}

impl Call {
    fn new(session: Session) -> Self {
        Call {
            session,
            unread: false,
            denied: None,
            warned: None,
        }
    }

    fn decision(&self) -> Decision {
        match (self.denied, self.warned) {
            (Some(rule), _) => Decision::Deny {
                rule,
                reason: guidance(rule),
            },
            (None, Some(rule)) => Decision::Warn {
                rule,
                reason: guidance(rule),
            },
            (None, None) => Decision::Allow,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Unparsed {
    Deny,
    Allow,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RolePolicy {
    #[serde(default)]
    can_publish: bool,
    unparsed_command: Unparsed,
    #[serde(deserialize_with = "commands")]
    merge_commands: Vec<Vec<String>>,
    #[serde(deserialize_with = "commands")]
    publish_commands: Vec<Vec<String>>,
    #[serde(deserialize_with = "entries")]
    forbidden_scripts: Vec<String>,
    #[serde(deserialize_with = "entries")]
    forbidden_commit_flags: Vec<String>,
    #[serde(deserialize_with = "entries")]
    forbidden_trailers: Vec<String>,
    #[serde(deserialize_with = "entries")]
    coordinator_denied_paths: Vec<String>,
    #[serde(deserialize_with = "entries")]
    wrappers: Vec<String>,
    value_options: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    modes: BTreeMap<Rule, Mode>,
    #[serde(default)]
    role_modes: BTreeMap<Role, BTreeMap<Rule, Mode>>,
    #[serde(default)]
    events: EventSettings,
}

/// A blank entry would match nothing or everything, so it is refused.
fn entries<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let list = Vec::<String>::deserialize(d)?;
    if list.iter().any(|e| e.trim().is_empty()) {
        return Err(de::Error::custom("blank entry"));
    }
    Ok(list)
}

fn commands<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Vec<String>>, D::Error> {
    Ok(entries(d)?
        .iter()
        .map(|c| c.split_whitespace().map(str::to_owned).collect())
        .collect())
}

/// File name of a program or script, lowercased, without a Windows executable suffix.
fn program(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.to_ascii_lowercase();
    [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|s| name.strip_suffix(s))
        .map(str::to_owned)
        .unwrap_or(name)
}

/// The components of `path` without the empty and `.` ones, with each `..` applied.
fn components(path: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => _ = parts.pop(),
            _ => parts.push(part),
        }
    }
    parts
}

/// `file` when it is an ordinary one, `-` for the standard input and nothing for another device.
/// The current folder is not known and may be `/`, so a relative path into `dev` or `proc` is
/// ordinary only when it starts with `./` and its name has a dot, which no such device has. That
/// folder may also be `/dev` or one in it, so the relative name of a descriptor is not ordinary.
fn source(file: &str) -> Option<&str> {
    let path = file.replace('\\', "/").to_lowercase();
    let parts = components(&path);
    let device = matches!(parts.first(), Some(&("dev" | "proc")));
    let here = path.starts_with("./") && !path.split('/').any(|part| part == "..");
    let relative = !path.starts_with('/') && path.get(1..3) != Some(":/");
    let digits = |name: &str| name.chars().all(|c| c.is_ascii_digit());
    if relative && (parts.last()).is_some_and(|name| *name == "stdin" || digits(name)) {
        return None;
    }
    if !device || (here && parts.last().is_some_and(|name| name.contains('.'))) {
        return Some(file);
    }
    let input = path.starts_with('/') && INPUTS.contains(&parts.join("/").as_str());
    input.then_some("-")
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let name = name.strip_suffix('+').unwrap_or(name);
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Drop reserved words and assignments that precede the program.
fn bare(mut words: &[String]) -> &[String] {
    loop {
        words = match words {
            [first, rest @ ..] if is_assignment(first) || PREFIX.contains(&first.as_str()) => rest,
            [target, op, rest @ ..] if target.starts_with('$') && op.ends_with('=') => rest,
            _ => return words,
        };
    }
}

/// What an option takes, which for `git commit` tells where the message comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    Nothing,
    /// A value only when it is written with the option.
    Attached,
    /// Text of the command itself that is not the message.
    Text,
    /// The message.
    Message,
    /// The file of the message, or standard input as `-`.
    File,
    /// Not read. It is listed because a shortened name may fit it too.
    Refused,
}

/// Every long option of `git commit`, the short ones that are read and those that name another
/// source of the message, which only `-m` and `-F` do here.
const COMMIT: &[(Takes, &str)] = &[
    (
        Takes::Nothing,
        "-a --all --allow-empty --allow-empty-message --amend --dry-run -i --include -n --no-edit \
         --no-gpg-sign --no-verify -o --only -q --quiet --reset-author -s --signoff -v --verbose",
    ),
    (Takes::Attached, "-S --gpg-sign -u --untracked-files"),
    (
        Takes::Text,
        "--author --cleanup --date --inter-hunk-context --pathspec-from-file \
         --trailer -U --unified",
    ),
    (Takes::Message, "-m --message"),
    (Takes::File, "-F --file"),
    (
        Takes::Refused,
        "-C --reuse-message -c --reedit-message --fixup --squash -t --template \
         --ahead-behind --branch --edit --interactive --long --null --patch \
         --pathspec-file-nul --porcelain --post-rewrite --short --status --verify \
         --no-ahead-behind --no-all --no-allow-empty --no-allow-empty-message --no-amend \
         --no-author --no-branch --no-cleanup --no-date --no-dry-run --no-file --no-fixup \
         --no-include --no-interactive --no-long --no-message --no-null --no-only \
         --no-patch --no-pathspec-file-nul --no-pathspec-from-file --no-porcelain \
         --no-post-rewrite --no-quiet --no-reedit-message --no-reset-author \
         --no-reuse-message --no-short --no-signoff --no-squash --no-status --no-template \
         --no-untracked-files --no-verbose",
    ),
];

/// The same for `env`. `-S` is not here: it splits one argument into a command line.
const ENV: &[(Takes, &str)] = &[
    (Takes::Nothing, "-0 --null -i --ignore-environment -v"),
    (Takes::Text, "-u --unset -C --chdir"),
];

/// Full name of each option in `arg`, then the kind and attached value of the last one. An option
/// that `known` does not have keeps the name as written, without a kind.
fn read_option<'a>(
    arg: &'a str,
    known: &[(Takes, &str)],
) -> (Vec<String>, Option<Takes>, Option<&'a str>) {
    // A long option may be cut short; one that is not exact and fits several is not known.
    let full = |name: &str| {
        let names =
            (known.iter()).flat_map(|(takes, names)| names.split(' ').map(move |n| (n, *takes)));
        let fits: Vec<_> = names.filter(|(known, _)| known.starts_with(name)).collect();
        let exact = fits.iter().find(|(known, _)| *known == name);
        let only = fits.first().filter(|_| fits.len() == 1);
        let (known, takes) = exact.or(only).copied().unzip();
        let takes = takes.filter(|takes| *takes != Takes::Refused);
        (known.unwrap_or(name).to_owned(), takes)
    };
    if arg.starts_with("--") {
        let (name, value) = arg.split_once('=').unzip();
        let (name, takes) = full(name.unwrap_or(arg));
        let takes = takes.filter(|t| value.is_none() || *t != Takes::Nothing);
        return (vec![name], takes, value);
    }
    let mut names = Vec::new();
    // The rest of a cluster is the value of the first option that takes one.
    for (at, c) in arg.char_indices().skip(1).filter(|_| arg.starts_with('-')) {
        let (name, option) = full(&format!("-{c}"));
        names.push(name);
        if option != Some(Takes::Nothing) {
            let value = &arg[at + c.len_utf8()..];
            return (names, option, Some(value).filter(|value| !value.is_empty()));
        }
    }
    (names, Some(Takes::Nothing), None)
}

/// The arguments of a builtin after its end-of-options marker, when it has one.
fn after_marker(args: &[String]) -> &[String] {
    match args {
        [marker, rest @ ..] if marker == "--" => rest,
        _ => args,
    }
}

/// What a program was asked to run, by its place in the arguments.
enum Operand {
    Text(Range<usize>),
    File(usize),
    Input,
    /// A command that is read on its own; the arguments up to here choose it.
    Command(usize),
}

fn env_operand(args: &[String], unread: &mut bool) -> Operand {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--" {
            rest.find(|arg| !arg.contains('='));
            break;
        }
        match read_option(arg, ENV) {
            (_, None, _) => *unread = true,
            (_, Some(Takes::Text), None) => _ = rest.next(),
            _ if arg.starts_with('-') || arg.contains('=') => {}
            _ => break,
        }
    }
    Operand::Command(args.len() - rest.len())
}

/// The options are those that every program known as `shell` reads in the same way.
/// `others`: the operands of the other readings of `args`.
fn posix_operand(
    shell: &str,
    args: &[String],
    others: &mut Vec<Operand>,
    unread: &mut bool,
) -> Operand {
    const SWITCHES: &str = "debugger help login noediting noprofile norc posix restricted verbose \
                            version";
    // The letters, then those whose value is the next word. `r` is left out, so that `-rcfile` is
    // not taken for a cluster.
    let (known, valued): (&str, &[char]) = match shell {
        "bash" => ("acefhiklmnpstuvxBCEHPT", &['o', 'O']),
        "zsh" => ("acefhiklmnpstuvxBCEHOPT", &['o']),
        "ksh" => ("acefhiklmnpsuvxC", &['o']),
        _ => ("acefilmnpsuvxCE", &['o']),
    };
    // The operand that ends before `end`, by the letters read so far.
    let read = |end: usize, runs_text: bool, reads_input: bool, unread: &mut bool| {
        if runs_text {
            return Operand::Text(end - 1..end);
        } else if reads_input {
            return Operand::Input;
        }
        // ksh runs an operand that names no file as text.
        let path = |c: char| c.is_alphanumeric() || "-_./".contains(c);
        *unread |= shell == "ksh" && !args[end - 1].chars().all(path);
        Operand::File(end - 1)
    };
    let mut rest = args.iter();
    let (mut clustered, mut runs_text, mut reads_input) = (false, false, false);
    let mut operand = None;
    while let Some(arg) = rest.next() {
        if arg == "--" || arg == "-" {
            operand = rest.next();
            break;
        }
        if !arg.starts_with(['-', '+']) {
            operand = Some(arg);
            break;
        }
        // bash also takes a long name after one dash, but there only before the letters.
        let name = arg.trim_start_matches('-');
        let long = match shell {
            "bash" => {
                (!clustered || arg.starts_with("--"))
                    && SWITCHES.split(' ').any(|switch| switch == name)
            }
            _ => matches!(arg.as_str(), "--help" | "--version"),
        };
        if !long {
            clustered = true;
            let mut letters = &arg[1..];
            // zsh and ksh take what follows `o` in the word as its value, and ksh may find none.
            let mut value = None;
            if let Some(before) = letters.strip_suffix(valued) {
                letters = before;
                value = rest.next();
                *unread |= value.is_some_and(|v| v.starts_with(['-', '+']));
            }
            *unread |= !letters.chars().all(|c| known.contains(c));
            runs_text |= letters.contains('c');
            reads_input |= letters.contains('s');
            // Without a value for `o` the word is the operand, so both readings count.
            if shell == "ksh" && value.is_some() {
                let end = args.len() - rest.len();
                others.push(read(end, runs_text, reads_input, unread));
            }
        }
    }
    let end = args.len() - rest.len();
    match operand {
        Some(_) => read(end, runs_text, reads_input, unread),
        None => Operand::Input,
    }
}

/// The name of the PowerShell option `arg`: one `-` or `/`, then a letter. It is empty for any
/// other word that PowerShell may take for an option.
fn powershell_option(arg: &str) -> Option<String> {
    const STARTS: [char; 5] = ['-', '/', '\u{2013}', '\u{2014}', '\u{2015}'];
    let name =
        (arg.strip_prefix(['-', '/'])).filter(|n| n.starts_with(|c: char| c.is_alphabetic()));
    let option = arg.trim_start().starts_with(STARTS);
    option.then(|| name.unwrap_or_default().to_ascii_lowercase())
}

/// Git Bash turns a word that begins with one slash into a path, so in a POSIX shell no option of
/// `cmd`, `pwsh` or `powershell` is read from it.
fn one_slash(dialect: Dialect, arg: &str) -> bool {
    dialect == Dialect::Posix && arg.starts_with('/') && !arg.starts_with("//")
}

/// `shell`: `pwsh` or `powershell`, each with its own options, by their full names.
fn powershell_operand(
    shell: &str,
    args: &[String],
    dialect: Dialect,
    unread: &mut bool,
) -> Operand {
    const SWITCHES: [&str; 3] = ["nologo", "noninteractive", "noprofile"];
    // Those whose value is the next word.
    let valued: &[&str] = match shell {
        "pwsh" => &["executionpolicy", "workingdirectory"],
        _ => &["executionpolicy"],
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let at = args.len() - rest.len();
        *unread |= one_slash(dialect, arg);
        let Some(option) = powershell_option(arg) else {
            // Only `pwsh` takes an operand without an option for a file.
            return match shell {
                "pwsh" => Operand::File(at - 1),
                _ => Operand::Text(at - 1..args.len()),
            };
        };
        match option.as_str() {
            "command" | "c" => {
                return match rest.as_slice() {
                    [text] if text == "-" => Operand::Input,
                    _ => Operand::Text(at..args.len()),
                };
            }
            "file" => return (rest.next()).map_or(Operand::Input, |_| Operand::File(at)),
            name if valued.contains(&name) => _ = rest.next(),
            name => *unread |= !SWITCHES.contains(&name),
        }
    }
    Operand::Input
}

/// `dialect`: the one of the caller. From a POSIX shell each switch needs two slashes.
fn cmd_operand(
    args: &[String],
    dialect: Dialect,
    others: &mut Vec<Operand>,
    unread: &mut bool,
) -> Operand {
    const SWITCHES: [&str; 11] = [
        "/a", "/d", "/q", "/s", "/u", "/e:on", "/e:off", "/f:on", "/f:off", "/v:on", "/v:off",
    ];
    for (at, arg) in args.iter().enumerate() {
        *unread |= one_slash(dialect, arg);
        let flag = arg.to_ascii_lowercase();
        let flag = match flag.strip_prefix('/') {
            Some(single) if dialect == Dialect::Posix && single.starts_with('/') => single,
            _ => &flag,
        };
        if matches!(flag, "/c" | "/k") {
            // After the text of `/k` the input is read too.
            others.extend((flag == "/k").then_some(Operand::Input));
            return Operand::Text(at + 1..args.len());
        }
        *unread |= !SWITCHES.contains(&flag);
    }
    Operand::Input
}

/// One script and what its commits need to know about all of its commands.
struct Scope {
    script: Script,
    dialect: Dialect,
    /// How much deeper the scripts it starts may go.
    depth: u32,
    /// For a nested script, whether a command that starts it expands or substitutes.
    outer: Option<bool>,
    /// The script is one command and no other shell starts it.
    alone: bool,
    /// Some command has a trailer among its words or bodies.
    trailer: bool,
}

impl RolePolicy {
    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// A session of `role`; without an explicit permission the configured one applies.
    pub fn session(&self, role: Role, can_publish: Option<bool>) -> Session {
        Session {
            role,
            can_publish: can_publish.unwrap_or(self.can_publish),
        }
    }

    pub fn events(&self) -> &EventSettings {
        &self.events
    }

    /// The mode of `rule` for `role`: the role override, then the rule mode, then deny.
    fn mode(&self, role: Role, rule: Rule) -> Mode {
        let of_role = self.role_modes.get(&role).and_then(|m| m.get(&rule));
        of_role
            .or_else(|| self.modes.get(&rule))
            .copied()
            .unwrap_or_default()
    }

    /// Record a matching rule; the first one of each mode is kept.
    fn found(&self, call: &mut Call, rule: Rule) {
        match self.mode(call.session.role, rule) {
            Mode::Deny => _ = call.denied.get_or_insert(rule),
            Mode::Warn => _ = call.warned.get_or_insert(rule),
            Mode::Off => {}
        }
    }

    pub fn evaluate_command(&self, session: Session, command: &str, dialect: Dialect) -> Decision {
        let mut call = Call::new(session);
        self.script(&mut call, command, dialect, DEPTH, None, false);
        if call.unread && self.unparsed_command == Unparsed::Deny {
            self.found(&mut call, Rule::UnparsedCommand);
        }
        call.decision()
    }

    pub fn evaluate_edit(&self, session: Session, path: &str) -> Decision {
        let mut call = Call::new(session);
        match session.role {
            Role::Audit => self.found(&mut call, Rule::AuditEdit),
            Role::Coordinator if self.is_product_code(path) => {
                self.found(&mut call, Rule::CoordinatorProductEdit)
            }
            _ => {}
        }
        call.decision()
    }

    /// `outer`: see `Scope`. `cmd`: `cmd` reads the input.
    fn script(
        &self,
        call: &mut Call,
        input: &str,
        dialect: Dialect,
        depth: u32,
        outer: Option<bool>,
        cmd: bool,
    ) {
        let Some(depth) = depth.checked_sub(1) else {
            call.unread = true;
            return;
        };
        if cmd && input.contains('^') {
            // `cmd` drops an unquoted `^`; quoting is gone here, so both readings count.
            let dropped = input.replace('^', "");
            self.script(call, &dropped, dialect, depth, outer, cmd);
        }
        let script = if cmd {
            parse_cmd(input, DEPTH)
        } else {
            parse(input, dialect, DEPTH)
        };
        // `cmd` gives any other character a meaning of its own, or may do so.
        let plain = |c: char| c.is_alphanumeric() || " \t\r\n&|-_./:+\\*?~".contains(c);
        call.unread |= cmd
            && !(input.chars().all(plain) && script.commands.iter().all(|c| self.starts_known(c)));
        call.unread |= script.incomplete;
        let scope = Scope {
            dialect,
            depth,
            outer,
            alone: outer.is_none() && script.commands.len() == 1,
            trailer: (script.commands.iter().chain(&script.bodies).flatten())
                .any(|w| self.has_trailer(w)),
            script,
        };
        let script = &scope.script;
        for (at, words) in script.commands.iter().enumerate() {
            let words = bare(words);
            let mut given = false;
            let Some(first) = words.first() else {
                continue;
            };
            // A wrapper's own options are not known, so every tail may be the command.
            let wrapped = self.wrappers.contains(&program(first));
            let tails = if wrapped { words.len() } else { 1 };
            for start in 0..tails {
                // Nothing found later can change a denial.
                if call.denied.is_some() {
                    return;
                }
                // `xargs` adds words from its input.
                given |= start > 0 && program(&words[start - 1]) == "xargs";
                let words = bare(&words[start..]);
                self.command(call, words);
                self.commit(call, words, &scope, at, given);
                self.nested(call, words, &scope, at, given);
            }
        }
    }

    /// Whether a command in the text for `cmd` starts with a word that is known there.
    fn starts_known(&self, words: &[String]) -> bool {
        let Some(first) = words.first() else {
            return true;
        };
        let name = program(first);
        let listed = self.merge_commands.iter().chain(&self.publish_commands);
        // `cmd` ends the name of a builtin at a slash, as in `start/b`.
        let known = PROGRAMS.contains(&name.as_str())
            || self.wrappers.contains(&name)
            || listed.filter_map(|c| c.first()).any(|p| program(p) == name);
        CMD_BUILTINS.contains(&first.to_ascii_lowercase().as_str())
            || (known && !first.contains('/'))
    }

    /// The arguments after the subcommands of `pattern`, when `words` runs it.
    fn arguments<'a>(&self, words: &'a [String], pattern: &[String]) -> Option<&'a [String]> {
        let (name, subcommands) = pattern.split_first()?;
        let name = program(name);
        if program(words.first()?) != name {
            return None;
        }
        let valued = self.value_options.get(&name);
        let mut rest = &words[1..];
        for expected in subcommands {
            loop {
                let (word, tail) = rest.split_first()?;
                rest = tail;
                if !word.starts_with('-') {
                    if !word.eq_ignore_ascii_case(expected) {
                        return None;
                    }
                    break;
                }
                if valued.is_some_and(|v| v.contains(word)) {
                    rest = rest.get(1..)?;
                }
            }
        }
        Some(rest)
    }

    fn command(&self, call: &mut Call, words: &[String]) {
        let runs = |list: &[Vec<String>]| list.iter().any(|p| self.arguments(words, p).is_some());
        if runs(&self.merge_commands) {
            self.found(call, Rule::DirectMerge);
        }
        let may_publish = match call.session.role {
            Role::Audit => false,
            Role::Worker => call.session.can_publish,
            Role::Coordinator | Role::OneOff => true,
        };
        if !may_publish && runs(&self.publish_commands) {
            self.found(call, Rule::Publish);
        }
        if words.first().is_some_and(|w| self.is_forbidden_script(w)) {
            self.found(call, Rule::AgentIdentity);
        }
    }

    fn is_forbidden_script(&self, word: &str) -> bool {
        let name = program(word);
        (self.forbidden_scripts.iter()).any(|s| s.eq_ignore_ascii_case(&name))
    }

    /// Whether a line of `text` is a forbidden trailer.
    fn has_trailer(&self, text: &str) -> bool {
        text.lines().any(|line| {
            let line = line.trim_start().to_ascii_lowercase();
            self.forbidden_trailers.iter().any(|trailer| {
                line.strip_prefix(&trailer.to_ascii_lowercase())
                    .is_some_and(|rest| rest.trim_start().starts_with([':', '=']))
            })
        })
    }

    /// The message of a commit has to be literal text in the command itself; any other is unread.
    /// This judges the text of a command before it runs: it does not run or simulate a shell, and
    /// what the file of `-F` holds is not known here.
    /// `given`: `xargs` adds or replaces words of it.
    fn commit(&self, call: &mut Call, words: &[String], scope: &Scope, at: usize, given: bool) {
        let Some(args) = self.arguments(words, &["git".to_owned(), "commit".to_owned()]) else {
            return;
        };
        let script = &scope.script;
        // As it is written: an assignment, a wrapper or another option may make git write the file.
        let written = &script.commands[at];
        let before = &written[..written.len() - args.len()];
        let folder = before.len() == 4 && program(&before[0]) == "git" && before[1] == "-C";
        let file = scope.alone && !script.writes && (before.len() == 2 || folder);
        let mut unread = given || scope.outer == Some(true) || script.literal[at].contains(&false);
        let text = args.iter().chain(&script.bodies[at]);
        let mut text: Vec<&str> = text.map(String::as_str).collect();
        // Read as git does, so that the value of one option is never taken for another.
        let mut rest = args.iter().map(String::as_str);
        let (mut messages, mut files) = (0, Vec::new());
        while let Some(arg) = rest.next().filter(|arg| *arg != "--") {
            let (names, option, mut value) = read_option(arg, COMMIT);
            if (names.iter()).any(|name| self.forbidden_commit_flags.contains(name)) {
                self.found(call, Rule::CommitFlag);
            }
            unread |= match option {
                None => true,
                Some(Takes::Text | Takes::Message | Takes::File) => {
                    value = value.or_else(|| rest.next());
                    value.is_none()
                }
                _ => arg.is_empty(),
            };
            match option {
                Some(Takes::Message) => messages += 1,
                Some(Takes::File) => files.extend(value),
                _ => {}
            }
            text.extend(value);
        }
        // Only `-m` may be repeated; which of two other sources git keeps is not worked out.
        unread |= match files[..] {
            // Without a source git opens an editor.
            [] => messages == 0,
            [from] if messages == 0 => match source(from) {
                Some("-") => script.input[at] != Some(true),
                // An empty word may stand for a text that is only in `bodies`.
                ordinary => !file || ordinary.is_none_or(str::is_empty),
            },
            _ => true,
        };
        call.unread |= unread;
        // The commit may take the text of any command when it is not read.
        if (unread && scope.trailer) || text.iter().any(|t| self.has_trailer(t)) {
            self.found(call, Rule::CoauthorTrailer);
        }
    }

    /// Commands handed to a shell, `eval` or `env`, or in a script file. They are read only when each
    /// word up to the operand is literal, `xargs` completes none and every option is on its list.
    fn nested(&self, call: &mut Call, words: &[String], scope: &Scope, at: usize, given: bool) {
        let Some((first, args)) = words.split_first() else {
            return;
        };
        let (script, dialect, depth) = (&scope.script, scope.dialect, scope.depth);
        let name = program(first);
        let literal = &script.literal[at];
        let expands = scope.outer == Some(true) || literal.contains(&false);
        let literal = &literal[literal.len() - words.len()..];
        // The one check of the words up to `end`; every way out of here asks it.
        let computed = |end: usize| literal[..=end].contains(&false);
        let unread = &mut call.unread;
        let mut others = Vec::new();
        let (inner, operand) = match name.as_str() {
            "bash" | "sh" | "zsh" | "dash" | "ksh" => {
                let operand = posix_operand(&name, args, &mut others, unread);
                (Dialect::Posix, operand)
            }
            "pwsh" | "powershell" => {
                let operand = powershell_operand(&name, args, dialect, unread);
                (Dialect::Powershell, operand)
            }
            "cmd" => {
                let operand = cmd_operand(args, dialect, &mut others, unread);
                // A shell that keeps `//c` as it is makes `cmd` run its standard input, which has to
                // be the one that the whole script was started with.
                *unread |= dialect == Dialect::Posix
                    && matches!(operand, Operand::Text(_))
                    && (!scope.alone || script.input[at].is_some());
                (Dialect::Powershell, operand)
            }
            "eval" | "iex" | "invoke-expression" => {
                let mut text = after_marker(args);
                if dialect == Dialect::Powershell
                    && let Some(option) = args.first().and_then(|arg| powershell_option(arg))
                {
                    *unread |= option.is_empty() || !"command".starts_with(&option);
                    text = &args[1..];
                }
                (dialect, Operand::Text(args.len() - text.len()..args.len()))
            }
            "source" | "." => match after_marker(args) {
                // Without a file `.` is mostly the folder given to another command.
                [] => return *unread |= computed(args.len()),
                rest => (dialect, Operand::File(args.len() - rest.len())),
            },
            "env" => (dialect, env_operand(args, unread)),
            // Its options are not known, so only its name is looked at, and `xargs` may give it the
            // program that it starts.
            _ => return *unread |= self.wrappers.contains(&name) && (given || computed(0)),
        };
        let cmd = name == "cmd";
        for operand in others.into_iter().chain([operand]) {
            // What comes after the operand is given to the script and does not choose it.
            let end = match &operand {
                Operand::Text(range) => range.end,
                Operand::File(at) => at + 1,
                Operand::Input => args.len(),
                Operand::Command(end) => *end,
            };
            call.unread |= given || computed(end);
            match operand {
                Operand::Command(_) => {}
                Operand::Text(range) => {
                    let text = args[range.clone()].join(" ");
                    // One of several words for `cmd` is in quotes when it has a blank.
                    let quoted = cmd && range.len() > 1;
                    // A word of the text may be an option of another of these programs.
                    let unsure = |a: &String| {
                        a.is_empty()
                            || (quoted && a.contains([' ', '\t']))
                            || (inner != dialect && one_slash(dialect, a))
                    };
                    call.unread |= text.is_empty() || args[range].iter().any(unsure);
                    call.unread |= cmd && text.replace("\r\n", "").contains('\r');
                    // `cmd` ends the text at its first line feed; where that is may be unknown.
                    let ends = cmd && !computed(end);
                    let line = text.lines().next().filter(|_| ends).unwrap_or(&text);
                    self.script(call, line, inner, depth, Some(expands), cmd);
                }
                Operand::File(at) if source(&args[at]) != Some("-") => {
                    let file = &args[at];
                    call.unread |= file.is_empty() || source(file).is_none();
                    if self.is_forbidden_script(file) {
                        self.found(call, Rule::AgentIdentity);
                    }
                }
                // No script and no text, or a name of the standard input: the shell reads its input.
                Operand::File(_) | Operand::Input => {
                    let literal = script.input[at] == Some(true);
                    // A shell that is the whole command, as in `bash --version`, is given no script.
                    call.unread |= !literal && (!scope.alone || script.input[at].is_some());
                    // A text without a command may come through a pipe, as in `'...' | bash`.
                    let piped = (script.commands.iter().zip(&script.bodies))
                        .filter(|(words, _)| words.is_empty() && script.input[at].is_none())
                        .filter(|_| dialect == Dialect::Powershell);
                    let bodies = piped.flat_map(|(_, bodies)| bodies);
                    for body in script.bodies[at].iter().chain(bodies) {
                        self.script(call, body, inner, depth, Some(expands || !literal), cmd);
                    }
                }
            }
        }
    }

    fn is_product_code(&self, path: &str) -> bool {
        let path = path.replace('\\', "/").to_lowercase();
        let mut parts = components(&path);
        // Windows ignores trailing dots and spaces and reads `name::$DATA` as `name`.
        for part in &mut parts {
            // A drive such as `c:` keeps its colon.
            if !(part.len() == 2 && part.ends_with(':')) {
                let name = part.split(':').next().unwrap_or(part);
                *part = name.trim_end_matches(['.', ' ']);
            }
        }
        self.coordinator_denied_paths.iter().any(|pattern| {
            let pattern = pattern.to_lowercase();
            let pattern: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
            (0..parts.len()).any(|start| {
                covers(
                    &pattern,
                    &parts[start..],
                    |&p| p == "**",
                    |p, n| name_matches(p, n),
                )
            })
        })
    }
}

/// `parts` against `pattern`, where an item for which `is_star` holds covers any run of them.
fn covers<P, T>(
    pattern: &[P],
    parts: &[T],
    is_star: impl Fn(&P) -> bool,
    fits: impl Fn(&P, &T) -> bool,
) -> bool {
    // `reach[i]`: the pattern read so far covers the first `i` parts.
    let mut reach = vec![false; parts.len() + 1];
    reach[0] = true;
    for item in pattern {
        if is_star(item) {
            for i in 1..reach.len() {
                reach[i] |= reach[i - 1];
            }
        } else {
            for i in (1..reach.len()).rev() {
                reach[i] = reach[i - 1] && fits(item, &parts[i - 1]);
            }
            reach[0] = false;
        }
    }
    reach[parts.len()]
}

/// `*` is any run of characters and `?` any one, within one path component.
fn name_matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    covers(&pattern, &name, |&p| p == '*', |&p, &n| p == '?' || p == n)
}
