//! Answers the `PreToolUse` hook of this tool with the role check of the core: a shell command or
//! a file edit that the role of the session does not allow is denied, or passes with the guidance.
//!
//! The hook is a guard, not the only one: when it cannot judge a call, it lets it through.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use ads_core::memory_event::replace_halves;
use ads_core::role_check::policy::{DEFAULT_POLICY, Decision, Role, RolePolicy, Rule, Session};
use ads_core::role_check::shell::Dialect;
use serde_json::{Value, json};

use crate::role_log::LogOptions;

const EVENT: &str = "PreToolUse";
/// Largest payload read. A written file comes whole in it, so the limit is generous.
pub const MAX_PAYLOAD_BYTES: u64 = 16 << 20;
const MAX_POLICY_BYTES: u64 = 1 << 20;

/// Why the call was not judged. It never carries the command, a path or the payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// An option is unknown, repeated, missing or has an invalid value.
    Arguments,
    /// The policy file cannot be read or is invalid.
    Policy,
    /// The payload is not the documented one, or is too large.
    Input,
}

pub struct Settings {
    policy: RolePolicy,
    session: Session,
    log: LogOptions,
}

impl Settings {
    /// `--role` is required. `--can-publish` (`true` or `false`) and `--policy`, an absolute path,
    /// default to what the policy of the product says. `--events` and `--instructions` turn the
    /// event log on; a bad value of theirs only stops the log, never the check.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, Skipped> {
        let (mut role, mut can_publish, mut policy) = (None, None, None);
        let mut log = LogOptions::default();
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            let value = args.next();
            let logging = match name.as_str() {
                "--events" => Some(&mut log.folder),
                "--instructions" => Some(&mut log.instructions),
                _ => None,
            };
            if let Some(option) = logging {
                match value {
                    Some(value) if option.is_none() => *option = Some(value),
                    _ => log.invalid = true,
                }
                continue;
            }
            let value = value.ok_or(Skipped::Arguments)?;
            let option = match name.as_str() {
                "--role" => &mut role,
                "--can-publish" => &mut can_publish,
                "--policy" => &mut policy,
                _ => return Err(Skipped::Arguments),
            };
            if option.replace(value).is_some() {
                return Err(Skipped::Arguments);
            }
        }
        let role: Role = serde_json::from_value(json!(role.ok_or(Skipped::Arguments)?))
            .or(Err(Skipped::Arguments))?;
        let can_publish = can_publish
            .map(|value| value.parse::<bool>())
            .transpose()
            .or(Err(Skipped::Arguments))?;
        let text = match policy {
            Some(path) => read_policy(Path::new(&path)).ok_or(Skipped::Policy)?,
            None => DEFAULT_POLICY.to_owned(),
        };
        let policy = RolePolicy::from_toml(&text).or(Err(Skipped::Policy))?;
        let session = policy.session(role, can_publish);
        Ok(Self {
            policy,
            session,
            log,
        })
    }

    pub(crate) fn policy(&self) -> &RolePolicy {
        &self.policy
    }

    pub(crate) fn role(&self) -> Role {
        self.session.role
    }

    pub(crate) fn log(&self) -> &LogOptions {
        &self.log
    }
}

/// What to print for a call a rule acted on, with what the event log needs of it.
pub struct Answer {
    pub output: Value,
    pub(crate) decision: Decision,
    pub(crate) target: Target,
    pub(crate) cwd: Option<String>,
}

pub(crate) enum Target {
    Command(String),
    File(String),
}

fn read_policy(path: &Path) -> Option<String> {
    if !path.is_absolute() || !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let mut file = File::open(path).ok()?.take(MAX_POLICY_BYTES + 1);
    file.read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_POLICY_BYTES).then_some(text)
}

/// What to print for the call in `payload`; `None` when there is nothing to say.
pub fn answer(payload: &[u8], settings: &Settings) -> Result<Option<Answer>, Skipped> {
    let payload: Value = serde_json::from_slice(payload)
        .or_else(|_| serde_json::from_slice(&replace_halves(payload)))
        .or(Err(Skipped::Input))?;
    if payload["hook_event_name"] != EVENT {
        return Err(Skipped::Input);
    }
    let input = &payload["tool_input"];
    let field = |name: &str| input[name].as_str().ok_or(Skipped::Input);
    let (policy, session) = (&settings.policy, settings.session);
    let command = |dialect| {
        let command = field("command")?;
        let decision = policy.evaluate_command(session, command, dialect);
        Ok((decision, Target::Command(command.to_owned())))
    };
    let edit = |name| {
        let path = field(name)?;
        let decision = policy.evaluate_edit(session, path);
        Ok((decision, Target::File(path.to_owned())))
    };
    let (decision, target) = match payload["tool_name"].as_str().ok_or(Skipped::Input)? {
        "Bash" => command(Dialect::Posix)?,
        "PowerShell" => command(Dialect::Powershell)?,
        "Edit" | "Write" => edit("file_path")?,
        "NotebookEdit" => edit("notebook_path")?,
        _ => return Ok(None),
    };
    let cwd = payload["cwd"].as_str().map(str::to_owned);
    Ok(response(decision).map(|output| Answer {
        output,
        decision,
        target,
        cwd,
    }))
}

fn response(decision: Decision) -> Option<Value> {
    let text = |rule: Rule, reason: &str| format!("Role check ({rule:?}): {reason}");
    let output = match decision {
        Decision::Allow => return None,
        // No `permissionDecision`, so a warning never skips the confirmation of the user.
        Decision::Warn { rule, reason } => json!({
            "hookEventName": EVENT,
            "additionalContext": text(rule, reason),
        }),
        Decision::Deny { rule, reason } => json!({
            "hookEventName": EVENT,
            "permissionDecision": "deny",
            "permissionDecisionReason": text(rule, reason),
        }),
    };
    Some(json!({ "hookSpecificOutput": output }))
}
