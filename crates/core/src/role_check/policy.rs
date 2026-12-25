//! Decide whether the role of a session allows a shell command or a file edit.
//! Pure: nothing is read, run or written. A decision never carries the command or the path.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, de};

use super::shell::{Dialect, parse};

pub const DEFAULT_POLICY: &str = include_str!("../../../../defaults/role-check.toml");

/// Substitutions and nested shells deeper than this count as unread.
const DEPTH: u32 = 8;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny { rule: Rule, reason: &'static str },
}

fn deny(rule: Rule) -> Decision {
    let reason = match rule {
        Rule::DirectMerge => "direct merges are not allowed; use the gated merge path",
        Rule::Publish => "this session may not publish; hand the commits to the coordinator",
        Rule::AuditEdit => "an audit session is read-only; report the change instead",
        Rule::AgentIdentity => "commit with plain git under the owner identity",
        Rule::CoauthorTrailer => "remove the co-author trailer from the commit message",
        Rule::CommitFlag => "remove the forbidden option from the commit",
        Rule::CoordinatorProductEdit => "a coordinator does not edit product code; delegate it",
        Rule::UnparsedCommand => "the command could not be read in full; write it more simply",
    };
    Decision::Deny { rule, reason }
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

    pub fn evaluate_command(&self, session: Session, command: &str, dialect: Dialect) -> Decision {
        let mut unread = false;
        match self.script(session, command, dialect, DEPTH, &mut unread) {
            Some(rule) => deny(rule),
            None if unread && self.unparsed_command == Unparsed::Deny => {
                deny(Rule::UnparsedCommand)
            }
            None => Decision::Allow,
        }
    }

    pub fn evaluate_edit(&self, session: Session, path: &str) -> Decision {
        match session.role {
            Role::Audit => deny(Rule::AuditEdit),
            Role::Coordinator if self.is_product_code(path) => deny(Rule::CoordinatorProductEdit),
            _ => Decision::Allow,
        }
    }

    fn script(
        &self,
        session: Session,
        input: &str,
        dialect: Dialect,
        depth: u32,
        unread: &mut bool,
    ) -> Option<Rule> {
        let Some(depth) = depth.checked_sub(1) else {
            *unread = true;
            return None;
        };
        let script = parse(input, dialect, DEPTH);
        *unread |= script.incomplete;
        for words in &script.commands {
            let words = bare(words);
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
                let words = bare(&words[start..]);
                let rule = self
                    .command(session, words)
                    .or_else(|| self.commit(words, &script.commands, &script.bodies))
                    .or_else(|| {
                        self.nested(session, words, &script.bodies, dialect, depth, unread)
                    });
                if rule.is_some() {
                    return rule;
                }
            }
        }
        None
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

    fn command(&self, session: Session, words: &[String]) -> Option<Rule> {
        let runs = |list: &[Vec<String>]| list.iter().any(|p| self.arguments(words, p).is_some());
        if runs(&self.merge_commands) {
            return Some(Rule::DirectMerge);
        }
        let may_publish = match session.role {
            Role::Audit => false,
            Role::Worker => session.can_publish,
            Role::Coordinator | Role::OneOff => true,
        };
        if !may_publish && runs(&self.publish_commands) {
            return Some(Rule::Publish);
        }
        self.is_forbidden_script(words.first()?)
            .then_some(Rule::AgentIdentity)
    }

    fn is_forbidden_script(&self, word: &str) -> bool {
        let name = program(word);
        self.forbidden_scripts
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&name))
    }

    fn has_trailer(&self, text: &str) -> bool {
        let text = text.to_ascii_lowercase();
        self.forbidden_trailers.iter().any(|trailer| {
            let trailer = trailer.to_ascii_lowercase();
            text.contains(&format!("{trailer}:")) || text.contains(&format!("{trailer}="))
        })
    }

    fn commit(&self, words: &[String], all: &[Vec<String>], bodies: &[String]) -> Option<Rule> {
        let args = self.arguments(words, &["git".to_owned(), "commit".to_owned()])?;
        let mut rest = args.iter();
        let mut from_stdin = false;
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--" => break,
                "-m" | "--message" => {
                    rest.next();
                }
                "-F" | "--file" => from_stdin |= rest.next().is_some_and(|f| f == "-"),
                "-F-" | "--file=-" => from_stdin = true,
                _ => {
                    // git accepts a long option cut short.
                    let name = arg.split('=').next().unwrap_or(arg);
                    let is = |flag: &String| {
                        name == flag
                            || (name.len() > 3 && name.starts_with("--") && flag.starts_with(name))
                    };
                    if self.forbidden_commit_flags.iter().any(is) {
                        return Some(Rule::CommitFlag);
                    }
                }
            }
        }
        // A message built by a substitution or a pipe is in a body or in another command.
        let piped = from_stdin && all.iter().flatten().any(|w| self.has_trailer(w));
        (piped || args.iter().chain(bodies).any(|t| self.has_trailer(t)))
            .then_some(Rule::CoauthorTrailer)
    }

    /// Commands handed to another shell, to `eval` or run from a script file.
    fn nested(
        &self,
        session: Session,
        words: &[String],
        bodies: &[String],
        dialect: Dialect,
        depth: u32,
        unread: &mut bool,
    ) -> Option<Rule> {
        let (first, args) = words.split_first()?;
        let name = program(first);
        let inner = match name.as_str() {
            "bash" | "sh" | "zsh" | "dash" => Dialect::Posix,
            "pwsh" | "powershell" | "cmd" => Dialect::Powershell,
            "eval" | "iex" | "invoke-expression" => {
                return self.script(session, &args.join(" "), dialect, depth, unread);
            }
            "source" | "." => {
                let script = args.first()?;
                return self
                    .is_forbidden_script(script)
                    .then_some(Rule::AgentIdentity);
            }
            _ => return None,
        };
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            let flag = arg.to_ascii_lowercase();
            let option = flag.strip_prefix('-');
            let runs_text = match name.as_str() {
                "cmd" => matches!(flag.as_str(), "/c" | "/k" | "//c" | "//k"),
                "pwsh" | "powershell" => {
                    let option = option.unwrap_or_default();
                    if option.starts_with('e') && "encodedcommand".starts_with(option)
                        || option == "ec"
                    {
                        *unread = true;
                    }
                    !option.is_empty() && "command".starts_with(option)
                }
                _ => option.is_some_and(|o| !o.starts_with('-') && o.contains('c')),
            };
            if runs_text {
                let text = match inner {
                    Dialect::Posix => rest.next()?.clone(),
                    Dialect::Powershell => rest.cloned().collect::<Vec<_>>().join(" "),
                };
                return self.script(session, &text, inner, depth, unread);
            }
            if option.is_none() && !(name == "cmd" && flag.starts_with('/')) {
                return self.is_forbidden_script(arg).then_some(Rule::AgentIdentity);
            }
        }
        // No script and no text: the shell reads its input.
        bodies
            .iter()
            .find_map(|body| self.script(session, body, inner, depth, unread))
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
        if let Some(last) = parts.last_mut() {
            let name = last.split(':').next().unwrap_or(last);
            *last = name.trim_end_matches(['.', ' ']);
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
