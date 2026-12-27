//! Decide whether the role of a session allows a shell command or a file edit.
//! Pure: nothing is read, run or written. A decision never carries the command or the path.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, de};

use super::event::EventSettings;
use super::shell::{Dialect, Script, parse};

pub const DEFAULT_POLICY: &str = include_str!("../../../../defaults/role-check.toml");

/// Substitutions and nested shells deeper than this count as unread.
const DEPTH: u32 = 8;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coordinator,
    Worker,
    Audit,
    OneOff,
}

/// Role and publish permission of one launched session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub role: Role,
    pub can_publish: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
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
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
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
        Rule::UnparsedCommand => "the command could not be read in full; write it more simply",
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
        let reason = guidance;
        match (self.denied, self.warned) {
            (Some(rule), _) => Decision::Deny {
                rule,
                reason: reason(rule),
            },
            (None, Some(rule)) => Decision::Warn {
                rule,
                reason: reason(rule),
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
            [first, rest @ ..]
                if is_assignment(first)
                    || matches!(
                        first.as_str(),
                        "if" | "then"
                            | "elif"
                            | "else"
                            | "do"
                            | "while"
                            | "until"
                            | "!"
                            | "{"
                            | "}"
                    ) =>
            {
                rest
            }
            [target, op, rest @ ..] if target.starts_with('$') && op.ends_with('=') => rest,
            _ => return words,
        };
    }
}

/// What the options of one `git commit` do.
#[derive(Default)]
struct CommitOptions<'a> {
    /// Each option name as written, without the value.
    names: Vec<&'a str>,
    /// The message may come from a file, a template or standard input.
    reads_file: bool,
}

/// Read the options as git does, so that the value of one is never taken for another.
fn commit_options(args: &[String]) -> CommitOptions<'_> {
    // Each long option whose value may be the next argument, with the shortest prefix git takes.
    const VALUED: [(&str, usize); 14] = [
        ("--author", 4),
        ("--cleanup", 3),
        ("--date", 4),
        ("--file", 5),
        ("--fixup", 5),
        ("--inter-hunk-context", 8),
        ("--message", 3),
        ("--pathspec-from-file", 13),
        ("--reedit-message", 5),
        ("--reuse-message", 5),
        ("--squash", 4),
        ("--template", 4),
        ("--trailer", 4),
        ("--unified", 5),
    ];
    let mut found = CommitOptions::default();
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        if arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let (name, attached) = match arg.split_once('=') {
                Some((name, _)) => (name, true),
                None => (arg, false),
            };
            found.names.push(name);
            let option = (VALUED.iter())
                .find(|(option, shortest)| name.len() >= *shortest && option.starts_with(name));
            if let Some((option, _)) = option {
                found.reads_file |= matches!(*option, "--file" | "--template");
                if !attached {
                    rest.next();
                }
            }
        } else {
            found.names.push(arg);
            let Some(cluster) = arg.strip_prefix('-') else {
                continue;
            };
            // The rest of a cluster is the value of the first option that takes one.
            let Some(at) = cluster.find(['m', 'c', 'C', 't', 'F', 'S', 'u', 'U']) else {
                continue;
            };
            let option = &cluster[at..=at];
            found.reads_file |= matches!(option, "F" | "t");
            // `-S` and `-u` only take a value written with them.
            if at + 1 == cluster.len() && !matches!(option, "S" | "u") {
                rest.next();
            }
        }
    }
    found
}

/// The value written together with its option, as in `--trailer=x` or `-amx`.
fn attached_value(arg: &str) -> &str {
    let value = match arg.strip_prefix("--") {
        Some(long) => long.split_once('=').map(|(_, value)| value),
        None => arg
            .strip_prefix('-')
            .and_then(|cluster| cluster.split_once('m'))
            .map(|(_, value)| value),
    };
    value.unwrap_or(arg)
}

/// Output longer than this is not read: a repeated format grows with the square of the command.
const PRINTED_MAX: usize = 1 << 20;

/// What `printf` or `echo` would write, so a field composed from parts is read whole. Only a
/// small subset is read, and exactly; `None` is output outside it.
fn printed(words: &[String], wrappers: &[String], dialect: Dialect) -> Option<String> {
    let words = bare(words);
    // Only the program prints; after a wrapper it may be any of the words.
    let wrapped = (words.first()).is_some_and(|w| wrappers.contains(&program(w)));
    let places = if wrapped { words.len() } else { 1 };
    let mut printing = (words.iter().map(|w| program(w)).enumerate().take(places))
        .filter(|(_, name)| matches!(name.as_str(), "printf" | "echo" | "write-output" | "xargs"));
    let Some((at, name)) = printing.next() else {
        return Some(String::new());
    };
    // `xargs` builds the arguments, or runs `echo` itself, from input that is not read here.
    if name == "xargs" || printing.next().is_some() {
        return None;
    }
    let args = &words[at + 1..];
    if name == "printf" {
        return formatted(args);
    }
    if dialect == Dialect::Powershell {
        // Quotes are gone here, so any dash, also a typographic one, may start a parameter.
        let dash = |a: &String| a.starts_with(['-', '\u{2013}', '\u{2014}', '\u{2015}']);
        return (!args.iter().any(dash)).then(|| args.join(" ") + " ");
    }
    let is_option = |a: &&String| {
        (a.strip_prefix('-')).is_some_and(|o| !o.is_empty() && o.chars().all(|c| "neE".contains(c)))
    };
    let (options, args) = args.split_at(args.iter().take_while(is_option).count());
    let end = if options.concat().contains('n') {
        ""
    } else {
        "\n"
    };
    // Shells differ on the escapes they read, with or without `-e`.
    let text = args.join(" ") + end;
    (!text.contains('\\')).then_some(text)
}

/// The output of `printf`: text, `\n`, `%%`, `%s` and `%b`, with nothing between `%` and letter.
fn formatted(args: &[String]) -> Option<String> {
    if args
        .first()
        .is_some_and(|a| a.starts_with('-') && a != "--")
    {
        return None;
    }
    let Some((format, args)) = after_marker(args).split_first() else {
        return Some(String::new());
    };
    let format = unescaped(format)?;
    let mut args = args.iter();
    let mut out = String::new();
    loop {
        let left = args.len();
        let mut chars = format.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next()? {
                '%' => out.push('%'),
                's' => out.push_str(args.next().map_or("", String::as_str)),
                'b' => out.push_str(&unescaped(args.next().map_or("", String::as_str))?),
                _ => return None,
            }
        }
        if args.len() == 0 || args.len() == left {
            return Some(out);
        }
        if out.len() > PRINTED_MAX {
            return None;
        }
    }
}

/// `text` with each `\n` as a line break; any other escape is not read.
fn unescaped(text: &str) -> Option<String> {
    let text = text.replace("\\n", "\n");
    (!text.contains('\\')).then_some(text)
}

/// The arguments of a builtin after its end-of-options marker, when it has one.
fn after_marker(args: &[String]) -> &[String] {
    match args {
        [marker, rest @ ..] if marker == "--" => rest,
        _ => args,
    }
}

/// Whether the options of `env` ask it to split a string.
fn env_splits(args: &[String]) -> bool {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if let Some(long) = arg.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or(long);
            if !name.is_empty() && "split-string".starts_with(name) {
                return true;
            }
            if matches!(long, "unset" | "chdir") {
                rest.next();
            }
        } else if let Some(cluster) = arg.strip_prefix('-') {
            for (at, option) in cluster.char_indices() {
                match option {
                    'S' => return true,
                    // The value is the rest of the cluster or the next argument.
                    'u' | 'C' => {
                        if at + 1 == cluster.len() {
                            rest.next();
                        }
                        break;
                    }
                    _ => {}
                }
            }
        } else if !is_assignment(arg) {
            break;
        }
    }
    false
}

/// What a shell was asked to run.
enum Operand<'a> {
    Text(String),
    File(&'a str),
    Input,
}

fn posix_operand<'a>(args: &'a [String], unread: &mut bool) -> Operand<'a> {
    const SWITCHES: [&str; 10] = [
        "debugger",
        "help",
        "login",
        "noediting",
        "noprofile",
        "norc",
        "posix",
        "restricted",
        "verbose",
        "version",
    ];
    let mut rest = args.iter();
    let mut runs_text = false;
    let mut operand = None;
    while let Some(arg) = rest.next() {
        if arg == "--" || arg == "-" {
            operand = rest.next();
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            if matches!(long, "rcfile" | "init-file") {
                rest.next();
            } else if !SWITCHES.contains(&long) {
                *unread = true;
            }
        } else if let Some(cluster) = arg.strip_prefix(['-', '+']) {
            runs_text |= arg.starts_with('-') && cluster.contains('c');
            for _ in cluster.chars().filter(|&c| c == 'o' || c == 'O') {
                rest.next();
            }
        } else {
            operand = Some(arg);
            break;
        }
    }
    match operand {
        Some(text) if runs_text => Operand::Text(text.clone()),
        Some(file) => Operand::File(file),
        None => Operand::Input,
    }
}

fn powershell_operand<'a>(args: &'a [String], unread: &mut bool) -> Operand<'a> {
    // Each name with the shortest prefix PowerShell takes for it.
    const VALUED: [(&str, usize); 15] = [
        ("configurationfile", 14),
        ("configurationname", 6),
        ("custompipename", 3),
        ("ep", 2),
        ("executionpolicy", 2),
        ("if", 2),
        ("inputformat", 3),
        ("of", 2),
        ("outputformat", 1),
        ("psconsolefile", 3),
        ("settingsfile", 2),
        ("version", 1),
        ("wd", 2),
        ("windowstyle", 1),
        ("workingdirectory", 2),
    ];
    const SWITCHES: [(&str, usize); 10] = [
        ("?", 1),
        ("help", 1),
        ("interactive", 1),
        ("login", 1),
        ("mta", 3),
        ("noexit", 3),
        ("nologo", 3),
        ("noninteractive", 4),
        ("noprofile", 3),
        ("sta", 3),
    ];
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let flag = arg.to_ascii_lowercase();
        let Some(option) = flag.strip_prefix('-') else {
            return Operand::File(arg);
        };
        let option = option.strip_prefix('-').unwrap_or(option);
        let is = |&(name, shortest): &(&str, usize)| {
            option.len() >= shortest && name.starts_with(option)
        };
        if is(&("command", 1)) {
            return Operand::Text(rest.cloned().collect::<Vec<_>>().join(" "));
        } else if is(&("file", 1)) {
            return rest
                .next()
                .map_or(Operand::Input, |file| Operand::File(file));
        } else if is(&("encodedcommand", 1)) || option == "ec" {
            *unread = true;
            rest.next();
        } else if VALUED.iter().any(is) {
            rest.next();
        } else if !SWITCHES.iter().any(is) {
            *unread = true;
        }
    }
    Operand::Input
}

fn cmd_operand(args: &[String]) -> Operand<'_> {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let flag = arg.to_ascii_lowercase();
        if matches!(flag.as_str(), "/c" | "/k" | "//c" | "//k") {
            return Operand::Text(rest.cloned().collect::<Vec<_>>().join(" "));
        }
        if !flag.starts_with(['/', '-']) {
            return Operand::File(arg);
        }
    }
    Operand::Input
}

/// What was seen in the output of some commands.
#[derive(Clone, Copy, Default)]
struct Seen {
    trailer: bool,
    /// Some of the output was not read.
    unread: bool,
}

impl Seen {
    fn or(self, other: Seen) -> Seen {
        Seen {
            trailer: self.trailer || other.trailer,
            unread: self.unread || other.unread,
        }
    }
}

/// What the commands of a script write, by where it can go.
struct Outputs {
    /// Any command, its words included.
    written: Seen,
    /// Any substituted command.
    substituted: Seen,
    /// For each command, the ones substituted into it.
    fed: Vec<Seen>,
}

impl Outputs {
    fn of(policy: &RolePolicy, script: &Script, dialect: Dialect) -> Self {
        // `printf` and `echo -e` turn a written `\n` into a line break.
        let has = |text: &str| policy.has_trailer(&text.replace("\\n", "\n"));
        let read = |commands: &[usize]| {
            let mut unread = false;
            let mut all = String::new();
            for &i in commands {
                match printed(&script.commands[i], &policy.wrappers, dialect) {
                    Some(text) if all.len() + text.len() <= PRINTED_MAX => all.push_str(&text),
                    _ => unread = true,
                }
            }
            let trailer = has(&all);
            Seen { trailer, unread }
        };
        let written: Vec<Seen> = (script.commands.iter().enumerate())
            .map(|(i, words)| {
                let mut seen = read(&[i]);
                // Whether unread output breaks a line at a written `\n` is not known.
                let field = |w: &String| policy.has_trailer(w) || (!seen.unread && has(w));
                seen.trailer |= words.iter().any(field);
                seen
            })
            .collect();
        // Several commands of one substitution write into the same value.
        let joined = |commands: &[usize]| {
            (commands.iter()).fold(read(commands), |seen, &i| seen.or(written[i]))
        };
        let fed: Vec<Seen> = (script.fed.iter())
            .map(|fed| joined(&fed.clone().collect::<Vec<_>>()))
            .collect();
        Outputs {
            written: written.iter().copied().fold(Seen::default(), Seen::or),
            substituted: fed.iter().copied().fold(joined(&script.loose), Seen::or),
            fed,
        }
    }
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
        self.script(&mut call, command, dialect, DEPTH, None);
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

    /// `outer`: for a nested script, whether a command that starts it expands or substitutes.
    fn script(
        &self,
        call: &mut Call,
        input: &str,
        dialect: Dialect,
        depth: u32,
        outer: Option<bool>,
    ) {
        let Some(depth) = depth.checked_sub(1) else {
            call.unread = true;
            return;
        };
        let script = parse(input, dialect, DEPTH);
        call.unread |= script.incomplete;
        let outputs = Outputs::of(self, &script, dialect);
        for (at, words) in script.commands.iter().enumerate() {
            let words = bare(words);
            let given = outer == Some(true) || script.expands[at] || !script.fed[at].is_empty();
            let Some(first) = words.first() else {
                continue;
            };
            // A wrapper's own options are not known, so every tail may be the command.
            let tails = if self.wrappers.contains(&program(first)) {
                words.len()
            } else {
                1
            };
            for start in 0..tails {
                // Nothing found later can change a denial.
                if call.denied.is_some() {
                    return;
                }
                let words = bare(&words[start..]);
                self.command(call, words);
                self.commit(call, words, &script, at, &outputs, outer);
                self.nested(call, words, &script, dialect, depth, Some(given));
            }
        }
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
        self.forbidden_scripts
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&name))
    }

    /// Whether a line of `text`, or of the value attached to its option, is a forbidden trailer.
    fn has_trailer(&self, text: &str) -> bool {
        [text, attached_value(text)].iter().any(|text| {
            text.lines().any(|line| {
                let line = line.trim_start().to_ascii_lowercase();
                self.forbidden_trailers.iter().any(|trailer| {
                    line.strip_prefix(&trailer.to_ascii_lowercase())
                        .is_some_and(|rest| rest.trim_start().starts_with([':', '=']))
                })
            })
        })
    }

    /// A commit of a nested script is read only when it expands no value, reads no file or input,
    /// and no command that starts the script expands or substitutes anything, even if unused, as
    /// in `bash -c 'git commit -m ok' "$label"`. Other commands around it do not count.
    fn commit(
        &self,
        call: &mut Call,
        words: &[String],
        script: &Script,
        at: usize,
        outputs: &Outputs,
        outer: Option<bool>,
    ) {
        let Some(args) = self.arguments(words, &["git".to_owned(), "commit".to_owned()]) else {
            return;
        };
        let options = commit_options(args);
        for name in &options.names {
            // git accepts a long option cut short.
            let is = |flag: &String| {
                name == flag || (name.len() > 3 && name.starts_with("--") && flag.starts_with(name))
            };
            if self.forbidden_commit_flags.iter().any(is) {
                self.found(call, Rule::CommitFlag);
            }
        }
        // An expanded value may hold what any command substituted, a file what any one wrote.
        let fed = script.fed[at].clone();
        let mut open = script.expands[at]
            || script.expands[fed.clone()].contains(&true)
            || (!fed.is_empty() && script.body_expands);
        let mut built = outputs.fed[at];
        if options.reads_file {
            open = true;
            built = built.or(outputs.written);
        }
        if open {
            built = built.or(outputs.substituted);
        }
        call.unread |= built.unread || outer.is_some_and(|given| given || open);
        if built.trailer
            || args
                .iter()
                .chain(&script.bodies)
                .any(|t| self.has_trailer(t))
        {
            self.found(call, Rule::CoauthorTrailer);
        }
    }

    /// Commands handed to another shell, to `eval` or run from a script file.
    fn nested(
        &self,
        call: &mut Call,
        words: &[String],
        script: &Script,
        dialect: Dialect,
        depth: u32,
        given: Option<bool>,
    ) {
        let Some((first, args)) = words.split_first() else {
            return;
        };
        let name = program(first);
        let unread = &mut call.unread;
        let (inner, operand) = match name.as_str() {
            "bash" | "sh" | "zsh" | "dash" => (Dialect::Posix, posix_operand(args, unread)),
            "pwsh" | "powershell" => (Dialect::Powershell, powershell_operand(args, unread)),
            "cmd" => (Dialect::Powershell, cmd_operand(args)),
            "eval" => {
                let text = after_marker(args).join(" ");
                return self.script(call, &text, dialect, depth, given);
            }
            "iex" | "invoke-expression" => {
                return self.script(call, &args.join(" "), dialect, depth, given);
            }
            "source" | "." => {
                let script = after_marker(args).first();
                if script.is_some_and(|s| self.is_forbidden_script(s)) {
                    self.found(call, Rule::AgentIdentity);
                }
                return;
            }
            // `env -S` splits one argument into a command line that is not read here.
            "env" => {
                *unread |= env_splits(args);
                return;
            }
            _ => return,
        };
        match operand {
            Operand::Text(text) => {
                self.script(call, &text, inner, depth, given);
                // cmd drops an unquoted `^`; quoting is gone here, so both readings count.
                if name == "cmd" && text.contains('^') {
                    self.script(call, &text.replace('^', ""), inner, depth, given);
                }
            }
            Operand::File(file) => {
                if self.is_forbidden_script(file) {
                    self.found(call, Rule::AgentIdentity);
                }
            }
            // No script and no text: the shell reads its input.
            Operand::Input => {
                let given = given.map(|given| given || script.body_expands);
                for body in &script.bodies {
                    self.script(call, body, inner, depth, given);
                }
            }
        }
    }

    fn is_product_code(&self, path: &str) -> bool {
        let path = path.replace('\\', "/").to_lowercase();
        let mut parts: Vec<&str> = Vec::new();
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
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
