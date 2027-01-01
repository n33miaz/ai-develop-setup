//! The output compaction setting in one agent settings file (the JSON format with `hooks` and
//! `env`): `plan_enable` and `plan_undo` show the change and write nothing; `apply` writes it
//! with an `Allowed` decision of the caller's gate, after a copy.
//!
//! Whether it may be on is decided by `ads_core::output_compaction`. The file has to exist, and
//! is never a login file nor one in the folder a tool keeps its login in (ADR 0022 and 0031): it
//! is a file the product hands to the tool when it opens a session. No compactor is shipped,
//! installed or run.
//!
//! `plan_record` registers, in the same file and under the same rules, the program that records
//! output sizes; it does not need the compaction to be on. [`crate::settings_key`] plans the edit
//! of one key under the same rules.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use ads_core::cli_login;
use ads_core::gate::{AbsPath, Decision};
use ads_core::output_compaction::{OutputCompactionPolicy, Refusal, SettingRequest, SettingRules};
use ads_core::settings_key::KeyError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::instructions::{self, Settings, Step, Targets};
use crate::sys::{self, Identity};

const EVENT: &str = "PreToolUse";
const SHELL_TOOL: &str = "Bash";
/// The hooks after a shell command: it ended, or it failed.
const RECORDED: [&str; 2] = ["PostToolUse", "PostToolUseFailure"];

type Object = Map<String, Value>;

#[derive(Debug)]
pub enum Error {
    /// The policy of the core said no.
    Refused(Refusal),
    /// The file is in a tool folder (see `ads_core::cli_login`) or in an account folder.
    ToolFolder,
    /// The file is named like the login of a tool.
    LoginFile,
    /// The program of the hook is not an absolute path of this system.
    BadProgram,
    /// The sizes file is not an absolute `.sizes` path of this system.
    BadSizeLog,
    /// The policy keeps the telemetry off and the hook names no variable that turns it off.
    TelemetryNotOff,
    /// The file is not a JSON object, or `env` or the hooks do not have the documented shape.
    NotSettings,
    /// The key is already set by something else.
    Foreign(String),
    /// The copy is not next to the file, or does not have the content recorded for it.
    BadBackup,
    /// The receipt is of an undo: only `plan_enable`, which asks the policy, turns it on.
    UndoReceipt,
    /// The edit of one key was refused, a value set by something else included.
    Key(KeyError),
    /// The edit of one key is not one stretch of text added or taken out.
    NotOneStretch,
    /// Opening, reading, copying or writing the file, as in the instructions files.
    File(instructions::Error),
}

impl From<instructions::Error> for Error {
    fn from(error: instructions::Error) -> Self {
        Self::File(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Foreign(key) => write!(f, "agent settings refused: `{key}` is already set"),
            Self::File(error) => write!(f, "agent settings: {error}"),
            other => write!(f, "agent settings refused: {other:?}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::File(error) => Some(error),
            _ => None,
        }
    }
}

/// The program the agent runs before a listed command. It has to ask `decide` for each command:
/// the agent filters by the first words only, and runs the hook when it cannot split the line.
#[derive(Clone, Debug)]
pub struct Hook {
    pub program: String,
    pub args: Vec<String>,
    /// The variables that turn the telemetry of the compactor off.
    pub telemetry_off: BTreeMap<String, String>,
}

/// The program that appends the size of each shell output to `log` (`ads-output-size`).
#[derive(Clone, Debug)]
pub struct Recorder {
    pub program: String,
    pub log: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Enable,
    Undo,
    Unchanged,
}

/// What `apply` would do. Its `Debug` leaves the content of the file out.
pub struct Plan {
    pub(crate) file: PathBuf,
    pub(crate) change: Change,
    pub(crate) added: String,
    pub(crate) removed: String,
    pub(crate) reformats: bool,
    pub(crate) read: Identity,
    pub(crate) before: [u8; 32],
    pub(crate) after: Vec<u8>,
}

impl Plan {
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// SHA-256 of the file the plan read.
    pub(crate) fn before(&self) -> &[u8; 32] {
        &self.before
    }

    pub fn change(&self) -> Change {
        self.change
    }

    /// The entries added, as JSON, or the text a key edit adds; empty when nothing is added.
    pub fn added(&self) -> &str {
        &self.added
    }

    /// The earlier hook groups of this product that are replaced, as JSON, or the text a key edit
    /// takes out; empty when nothing is.
    pub fn removed(&self) -> &str {
        &self.removed
    }

    /// Whether key order and spacing of the rest of the file change too; its values do not.
    pub fn reformats(&self) -> bool {
        self.reformats
    }
}

impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("file", &self.file)
            .field("change", &self.change)
            .field("reformats", &self.reformats)
            .finish_non_exhaustive()
    }
}

/// What undoing needs. The caller keeps it: it may be used by another process, days later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub file: PathBuf,
    pub backup: PathBuf,
    /// SHA-256 of the copy.
    pub before: [u8; 32],
    /// SHA-256 of the file as written.
    pub after: [u8; 32],
    /// The write was an undo.
    pub undo: bool,
}

pub struct AgentSettings {
    pub(crate) files: Targets,
    account_folders: Vec<AbsPath>,
}

impl AgentSettings {
    /// `account_folders` are the configuration folders of the registered accounts. Of `limits`,
    /// `max_file_bytes` and `max_backups` apply.
    pub fn new(limits: Settings, account_folders: Vec<AbsPath>) -> Result<Self, Error> {
        Ok(Self {
            files: Targets::new(Vec::new(), limits)?,
            account_folders,
        })
    }

    pub fn plan_enable(
        &self,
        policy: &OutputCompactionPolicy,
        request: &SettingRequest<'_>,
        hook: &Hook,
    ) -> Result<Plan, Error> {
        let rules = policy.decide_setting(request).map_err(Error::Refused)?;
        instructions::parse_target(Path::new(&hook.program)).map_err(|_| Error::BadProgram)?;
        if !rules.proxy_telemetry && hook.telemetry_off.is_empty() {
            return Err(Error::TelemetryNotOff);
        }
        let file = Path::new(request.settings_file);
        self.plan_merge(file, |settings| merge(settings, &rules, hook))
    }

    /// Registers the recorder after shell commands. The role and the restricted folders are
    /// judged as for the compaction, the sizes file included. An earlier registration of the
    /// same program is replaced, so that each side of a comparison has its own file.
    pub fn plan_record(
        &self,
        policy: &OutputCompactionPolicy,
        request: &SettingRequest<'_>,
        recorder: &Recorder,
    ) -> Result<Plan, Error> {
        let mut work_folders = request.work_folders.to_vec();
        // An empty list stays empty: the policy refuses unknown folders.
        if !work_folders.is_empty() {
            work_folders.push(&recorder.log);
        }
        let judged = SettingRequest {
            role: request.role,
            settings_file: request.settings_file,
            work_folders: &work_folders,
            restricted_folders: request.restricted_folders,
        };
        policy.decide_recording(&judged).map_err(Error::Refused)?;
        instructions::parse_target(Path::new(&recorder.program)).map_err(|_| Error::BadProgram)?;
        let log = Path::new(&recorder.log);
        if log.extension().is_none_or(|found| found != "sizes") {
            return Err(Error::BadSizeLog);
        }
        self.check(log)?;
        let file = Path::new(request.settings_file);
        self.plan_merge(file, |settings| register(settings, recorder))
    }

    /// The plan for what `change` makes of the settings in `file`.
    fn plan_merge(
        &self,
        file: &Path,
        change: impl FnOnce(Object) -> Result<Merged, Error>,
    ) -> Result<Plan, Error> {
        let (text, read) = self.load(file)?;
        let settings: Object = serde_json::from_str(&text).map_err(|_| Error::NotSettings)?;
        let reformats = pretty(&settings) != text;
        let (merged, added, removed) = change(settings)?;
        let plan = |change, added, removed, reformats, after| Plan {
            file: file.to_owned(),
            change,
            added,
            removed,
            reformats,
            read,
            before: instructions::sha(text.as_bytes()),
            after,
        };
        if added.is_empty() && removed.is_empty() {
            let same = text.clone().into_bytes();
            return Ok(plan(
                Change::Unchanged,
                String::new(),
                String::new(),
                false,
                same,
            ));
        }
        let after = pretty(&merged).into_bytes();
        self.files.check_size(&after)?;
        self.check_copy_paths(file)?;
        let removed = if removed.is_empty() {
            String::new()
        } else {
            serde_json::to_string_pretty(&removed).unwrap_or_default()
        };
        let added = if added.is_empty() {
            String::new()
        } else {
            pretty(&added)
        };
        Ok(plan(Change::Enable, added, removed, reformats, after))
    }

    /// Puts the copy back, byte for byte. Refused when the file is not the one `apply` wrote,
    /// so that no later edit is lost, and for the receipt of an undo. The policy is not asked:
    /// turning it off is always allowed.
    pub fn plan_undo(&self, receipt: &Receipt) -> Result<Plan, Error> {
        if receipt.undo {
            return Err(Error::UndoReceipt);
        }
        let name = |path: &Path| path.file_name().and_then(|n| n.to_str()).map(str::to_owned);
        let prefix = name(&receipt.file).map(|name| format!("{name}.antes-"));
        let beside = receipt.backup.parent() == receipt.file.parent()
            && matches!((name(&receipt.backup), prefix), (Some(n), Some(p)) if n.starts_with(&p));
        if !beside {
            return Err(Error::BadBackup);
        }
        let (text, read) = self.load(&receipt.file)?;
        let before = instructions::sha(text.as_bytes());
        if before != receipt.after {
            return Err(instructions::Error::Changed.into());
        }
        let (copy, _) = self.load(&receipt.backup)?;
        if instructions::sha(copy.as_bytes()) != receipt.before {
            return Err(Error::BadBackup);
        }
        Ok(Plan {
            file: receipt.file.clone(),
            change: Change::Undo,
            added: String::new(),
            removed: String::new(),
            reformats: false,
            read,
            before,
            after: copy.into_bytes(),
        })
    }

    /// Writes the plan if the file is still the one it read and the new text fits in
    /// `max_file_bytes`. `gate` answers for the write and then for the copy, and only
    /// [`Decision::Allowed`] lets each one run. `day` (`AAAA-MM-DD`) names the copy. `None`
    /// when there was nothing to change.
    pub fn apply(
        &self,
        plan: &Plan,
        day: &str,
        mut gate: impl FnMut(Step<'_>) -> Decision,
    ) -> Result<Option<Receipt>, Error> {
        if plan.change == Change::Unchanged {
            let folder = instructions::open_folder(&self.check(&plan.file)?)?;
            let name = file_name(&plan.file)?;
            self.files
                .reopen(&folder, name, false, plan.read, plan.before)?;
            return Ok(None);
        }
        self.files.check_size(&plan.after)?;
        instructions::check_day(day)?;
        if plan.change == Change::Enable {
            self.check_copy_paths(&plan.file)?;
        }
        let folder = instructions::open_folder(&self.check(&plan.file)?)?;
        let (file, backup) = self.files.open_to_rewrite(
            &folder,
            &plan.file,
            plan.read,
            plan.before,
            day,
            &mut gate,
        )?;
        self.files
            .write_and_confirm(&folder, &plan.file, file, plan.read, &plan.after)
            .map_err(|cause| instructions::Error::Unconfirmed {
                change: instructions::Change::Replace,
                backup: Some(backup.clone()),
                cause: Box::new(cause),
            })?;
        Ok(Some(Receipt {
            file: plan.file.clone(),
            backup,
            before: plan.before,
            after: instructions::sha(&plan.after),
            undo: plan.change == Change::Undo,
        }))
    }

    /// Every copy `apply` may make has to be a path that `plan_undo` accepts.
    pub(crate) fn check_copy_paths(&self, file: &Path) -> Result<(), Error> {
        let longest = self.files.longest_copy_name(file_name(file)?);
        instructions::parse_target(&file.with_file_name(longest))?;
        Ok(())
    }

    /// Creates a file that does not exist yet, private to its owner, under the same refusals
    /// as the settings file: never in a tool folder and never through a linked folder.
    pub(crate) fn create_record(&self, file: &Path) -> Result<std::fs::File, Error> {
        let folder = instructions::open_folder(&self.check(file)?)?;
        let created = folder.create_private_file(file_name(file)?);
        Ok(created
            .map_err(|error: sys::Error| Error::File(error.into()))?
            .0)
    }

    /// By text, before any access to the disk; links are refused later, when it is opened.
    pub(crate) fn check(&self, file: &Path) -> Result<AbsPath, Error> {
        let path = instructions::parse_target(file)?;
        let name = file.file_name().and_then(|name| name.to_str());
        if name.is_some_and(cli_login::is_credential_file) {
            return Err(Error::LoginFile);
        }
        let of_tool = file.components().any(|part| match part {
            Component::Normal(name) => name.to_str().is_some_and(cli_login::is_config_dir),
            _ => false,
        });
        let mut accounts = self.account_folders.iter();
        if of_tool || accounts.any(|folder| path.matches_denied_root(folder)) {
            return Err(Error::ToolFolder);
        }
        Ok(path)
    }

    /// The text of a plain file, never a login file and never reached through a link.
    pub(crate) fn load(&self, file: &Path) -> Result<(String, Identity), Error> {
        let folder = instructions::open_folder(&self.check(file)?)?;
        let opened = folder.open_file(file_name(file)?, false);
        let (mut open, meta) = opened.map_err(|error: sys::Error| Error::File(error.into()))?;
        Ok((self.files.read(&mut open, meta)?, meta.id))
    }
}

fn file_name(file: &Path) -> Result<&str, Error> {
    let name = file.file_name().and_then(|name| name.to_str());
    Ok(name.ok_or(instructions::Error::BadPath)?)
}

/// Windows takes names that differ only by case as one variable. Upper-casing is at least as
/// wide as its rule, so it can only refuse more.
fn same_variable(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_uppercase() == b.to_uppercase()
    } else {
        a == b
    }
}

/// The changed settings, what was added to them and the groups taken out.
type Merged = (Object, Object, Vec<Value>);

/// With all hooks off a group would be written and never run.
fn check_hooks_on(settings: &Object) -> Result<(), Error> {
    match settings.get("disableAllHooks") {
        None | Some(Value::Bool(false)) => Ok(()),
        Some(Value::Bool(true)) => Err(Error::Foreign("disableAllHooks".to_owned())),
        Some(_) => Err(Error::NotSettings),
    }
}

fn event_groups<'a>(settings: &'a mut Object, event: &str) -> Result<&'a mut Vec<Value>, Error> {
    object(settings, "hooks")?
        .entry(event)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or(Error::NotSettings)
}

/// The handler that records the size of each shell output.
fn recording(program: &str, log: &str) -> Value {
    let args = ["record", "--log", log, "--tool", SHELL_TOOL];
    json!({ "type": "command", "command": program, "args": args })
}

/// The settings with the recorder registered. Other hooks after a command stay: the recorder
/// answers nothing, so their order does not matter.
fn register(mut settings: Object, recorder: &Recorder) -> Result<Merged, Error> {
    check_hooks_on(&settings)?;
    let handler = recording(&recorder.program, &recorder.log);
    let group = json!({ "matcher": SHELL_TOOL, "hooks": [handler] });
    // Exactly what `recording` writes for this program, for any sizes file.
    let is_ours = |other: &Value| {
        other["args"][2]
            .as_str()
            .is_some_and(|log| *other == recording(&recorder.program, log))
    };
    let mut added = Map::new();
    let mut removed = Vec::new();
    for event in RECORDED {
        let groups = event_groups(&mut settings, event)?;
        // One handler for this sizes file stays; every other one of ours goes, also from a
        // group shared with other handlers, which stay.
        let mut present = false;
        groups.retain_mut(|other| {
            let matcher = other["matcher"].clone();
            let Some(handlers) = other["hooks"].as_array_mut() else {
                return true;
            };
            let mut taken = Vec::new();
            handlers.retain(|one| {
                let keep = if *one == handler && matcher == SHELL_TOOL && !present {
                    present = true;
                    true
                } else {
                    !is_ours(one)
                };
                if !keep {
                    taken.push(one.clone());
                }
                keep
            });
            let emptied = handlers.is_empty() && !taken.is_empty();
            if !taken.is_empty() {
                removed.push(json!({ "matcher": matcher, "hooks": taken }));
            }
            !emptied
        });
        if !present {
            groups.push(group.clone());
            added.insert(event.to_owned(), json!([group]));
        }
    }
    let added = if added.is_empty() {
        added
    } else {
        Map::from_iter([("hooks".to_owned(), Value::Object(added))])
    };
    Ok((settings, added, removed))
}

/// The settings with the setting on.
fn merge(mut settings: Object, rules: &SettingRules, hook: &Hook) -> Result<Merged, Error> {
    check_hooks_on(&settings)?;
    let mut added = Map::new();
    if !rules.proxy_telemetry {
        let env = object(&mut settings, "env")?;
        let mut new = Map::new();
        for (name, value) in &hook.telemetry_off {
            let mut present = false;
            for (_, set) in env.iter().filter(|(other, _)| same_variable(other, name)) {
                if set != value {
                    return Err(Error::Foreign(format!("env.{name}")));
                }
                present = true;
            }
            if !present {
                env.insert(name.clone(), json!(value));
                new.insert(name.clone(), json!(value));
            }
        }
        if !new.is_empty() {
            added.insert("env".to_owned(), Value::Object(new));
        }
    }
    // `if` matches the first words, and git takes options before the subcommand
    // (`git -C dir log`): every git command goes to the hook, and `decide` answers.
    let mut filters: Vec<&str> = Vec::new();
    for command in &rules.commands {
        let filter = if command.starts_with("git ") {
            "git"
        } else {
            command
        };
        if !filters.contains(&filter) {
            filters.push(filter);
        }
    }
    let group = group(&filters, hook);
    let groups = event_groups(&mut settings, EVENT)?;
    let mut present = false;
    for other in groups.iter() {
        if *other == group {
            present = true;
        } else if !is_ours(other, hook) && sees_shell(other)? {
            return Err(Error::Foreign(format!("hooks.{EVENT}")));
        }
    }
    let mut removed = Vec::new();
    groups.retain(|other| {
        let keep = *other == group || !is_ours(other, hook);
        if !keep {
            removed.push(other.clone());
        }
        keep
    });
    if !present {
        groups.push(group.clone());
        added.insert("hooks".to_owned(), json!({ EVENT: [group] }));
    }
    Ok((settings, added, removed))
}

/// The hook group with one handler for each filter.
fn group<S: AsRef<str>>(filters: &[S], hook: &Hook) -> Value {
    let handlers: Vec<Value> = filters
        .iter()
        .map(|command| {
            let command = command.as_ref();
            json!({
                "type": "command",
                "if": format!("{SHELL_TOOL}({command} *)"),
                "command": hook.program,
                "args": hook.args,
            })
        })
        .collect();
    json!({ "matcher": SHELL_TOOL, "hooks": handlers })
}

/// Whether the group is exactly what `group` writes for this hook, for any command list: an
/// earlier list of the policy, or the form with one filter per git command.
fn is_ours(other: &Value, hook: &Hook) -> bool {
    let prefix = format!("{SHELL_TOOL}(");
    let filters: Option<Vec<&str>> = other["hooks"].as_array().and_then(|handlers| {
        handlers
            .iter()
            .map(|one| {
                one["if"]
                    .as_str()?
                    .strip_prefix(&prefix)?
                    .strip_suffix(" *)")
            })
            .collect()
    });
    filters.is_some_and(|filters| !filters.is_empty() && *other == group(&filters, hook))
}

fn object<'a>(settings: &'a mut Object, key: &str) -> Result<&'a mut Object, Error> {
    settings
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(Error::NotSettings)
}

/// Whether a hook group may run for shell commands. Two hooks that rewrite one command have no
/// documented order. A matcher that is not a plain list of names is an expression: it may.
fn sees_shell(group: &Value) -> Result<bool, Error> {
    let group = group.as_object().ok_or(Error::NotSettings)?;
    let matcher = match group.get("matcher") {
        None => return Ok(true),
        Some(matcher) => matcher.as_str().ok_or(Error::NotSettings)?,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || "_- ,|".contains(c);
    Ok(matcher.is_empty()
        || !matcher.chars().all(plain)
        || matcher
            .split([',', '|'])
            .any(|name| name.trim().eq_ignore_ascii_case(SHELL_TOOL)))
}

fn pretty(settings: &Object) -> String {
    let text = serde_json::to_string_pretty(settings).expect("a JSON object always serializes");
    text + "\n"
}
