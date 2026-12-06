//! Read-only status probe of the AI tools: runs the documented status command of each tool in a
//! clean child environment, with a short timeout, and keeps only the allowed non-secret fields.
//! It never logs in or out, never opens credential material and never keeps raw output.

use std::{
    cell::Cell,
    collections::BTreeMap,
    env,
    io::{self, Read},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use ads_child_env::{EnvLayer, EnvPolicy, HARNESSES_TOML, NameCase};
use ads_contracts::{CommonAbspathV2, CommonIdV1, EventAccountStatusObservedV1Data};
use serde::Deserialize;

use crate::first_run::StatusSource;

/// Profile name used until the first-run flow knows which profile a tool runs under.
const DEFAULT_ALIAS: &str = "primary";
/// Longest value kept for an identifier-like field.
const MAX_VALUE_LEN: usize = 32;

/// Why a probe gave no status. Only these fixed labels reach the journal, never process output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    NotFound,
    Timeout,
    ExitError,
    UnexpectedOutput,
    Unsupported,
}

impl Failure {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Timeout => "timeout",
            Self::ExitError => "exit_error",
            Self::UnexpectedOutput => "unexpected_output",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// `claude auth status`: a JSON object; exit code 0 when logged in, 1 when not.
    Json,
    /// `codex login status`: free text; exit code 0 when logged in, 1 when not.
    Text,
}

#[derive(Debug, Clone, Copy)]
struct Spec {
    program: &'static str,
    args: &'static [&'static str],
    format: Format,
}

/// The status command of each supported tool. The command is fixed here, never taken from
/// configuration or from a request.
fn spec(tool: &str) -> Option<Spec> {
    match tool {
        "claude" => Some(Spec {
            program: "claude",
            args: &["auth", "status"],
            format: Format::Json,
        }),
        "codex" => Some(Spec {
            program: "codex",
            args: &["login", "status"],
            format: Format::Text,
        }),
        _ => None,
    }
}

pub(crate) struct Request<'a> {
    pub(crate) program: &'a str,
    pub(crate) args: &'a [&'a str],
    pub(crate) env: &'a BTreeMap<String, String>,
    pub(crate) timeout: Duration,
    pub(crate) max_output: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Output {
    /// `None` when the process ended without an exit code.
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    /// The output was longer than `max_output`.
    pub(crate) truncated: bool,
}

/// Runs one command. Injected so tests never start a real tool.
pub(crate) trait CommandRunner {
    fn run(&self, request: &Request) -> Result<Output, Failure>;
}

/// Starts the real process: cleared environment, no input, no window, output capped, killed
/// when the timeout passes.
pub(crate) struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, request: &Request) -> Result<Output, Failure> {
        let mut candidates = vec![request.program.to_owned()];
        if cfg!(windows) {
            candidates.push(format!("{}.cmd", request.program));
        }
        for program in &candidates {
            match run_once(program, request) {
                Err(Failure::NotFound) => {}
                other => return other,
            }
        }
        Err(Failure::NotFound)
    }
}

fn run_once(program: &str, request: &Request) -> Result<Output, Failure> {
    let mut command = Command::new(program);
    command
        .args(request.args)
        .env_clear()
        .envs(request.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Failure::NotFound,
        _ => Failure::ExitError,
    })?;
    let mut stdout = child.stdout.take().ok_or(Failure::ExitError)?;
    let max = request.max_output;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut kept = Vec::new();
        let read = (&mut stdout).take(max as u64 + 1).read_to_end(&mut kept);
        let truncated = kept.len() > max;
        kept.truncate(max);
        if truncated {
            // Drain the rest so the tool never blocks on a full pipe.
            let _ = io::copy(&mut stdout, &mut io::sink());
        }
        let _ = sender.send(read.map(|_| (kept, truncated)));
    });
    let deadline = Instant::now() + request.timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Timeout);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::ExitError);
            }
        }
    };
    let left = deadline.saturating_duration_since(Instant::now());
    match receiver.recv_timeout(left.max(Duration::from_millis(100))) {
        Ok(Ok((stdout, truncated))) => Ok(Output {
            code: status.code(),
            stdout,
            truncated,
        }),
        _ => Err(Failure::UnexpectedOutput),
    }
}

/// The environment a status command gets: the shipped allow list and deny patterns of the
/// child environment policy, read from the parent through `read`.
pub(crate) fn child_environment(
    read: impl FnMut(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>, String> {
    #[derive(Deserialize)]
    struct Defaults {
        env: EnvLayer,
    }
    let defaults: Defaults = toml::from_str(HARNESSES_TOML).map_err(|error| error.to_string())?;
    let policy = EnvPolicy::from_layers(&defaults.env, None, NameCase::host())
        .map_err(|error| error.to_string())?;
    Ok(policy.child_env(policy.read_parent_env(read)))
}

/// Status of one tool from its status command.
pub(crate) struct ProbeSource {
    harness: String,
    runner: Box<dyn CommandRunner>,
    env: BTreeMap<String, String>,
    timeout: Duration,
    max_output: usize,
    failure: Cell<Option<Failure>>,
}

impl ProbeSource {
    pub(crate) fn new(
        harness: &str,
        runner: Box<dyn CommandRunner>,
        env: BTreeMap<String, String>,
        timeout: Duration,
        max_output: usize,
    ) -> Self {
        Self {
            harness: harness.to_owned(),
            runner,
            env,
            timeout,
            max_output,
            failure: Cell::new(None),
        }
    }

    fn probe(&self) -> Result<EventAccountStatusObservedV1Data, Failure> {
        let spec = spec(&self.harness).ok_or(Failure::Unsupported)?;
        let output = self.runner.run(&Request {
            program: spec.program,
            args: spec.args,
            env: &self.env,
            timeout: self.timeout,
            max_output: self.max_output,
        })?;
        if output.truncated {
            return Err(Failure::UnexpectedOutput);
        }
        let logged_in = match output.code {
            Some(0) => true,
            Some(1) => false,
            _ => return Err(Failure::ExitError),
        };
        let fields = match spec.format {
            Format::Json => json_fields(&output.stdout, logged_in)?,
            Format::Text => text_fields(&output.stdout),
        };
        Ok(EventAccountStatusObservedV1Data {
            harness: id(&self.harness).ok_or(Failure::Unsupported)?,
            account_alias: id(DEFAULT_ALIAS).ok_or(Failure::Unsupported)?,
            logged_in: logged_in && fields.logged_in != Some(false),
            auth_method: fields.auth_method,
            provider: fields.provider,
            plan_type: fields.plan_type,
            config_directory: fields.config_directory,
        })
    }
}

impl StatusSource for ProbeSource {
    fn harness(&self) -> &str {
        &self.harness
    }

    fn read(&self) -> Option<EventAccountStatusObservedV1Data> {
        match self.probe() {
            Ok(status) => {
                self.failure.set(None);
                Some(status)
            }
            Err(failure) => {
                self.failure.set(Some(failure));
                None
            }
        }
    }

    fn unavailable_reason(&self) -> Option<&'static str> {
        self.failure.get().map(Failure::label)
    }
}

#[derive(Default)]
struct Fields {
    logged_in: Option<bool>,
    auth_method: Option<CommonIdV1>,
    provider: Option<CommonIdV1>,
    plan_type: Option<CommonIdV1>,
    config_directory: Option<CommonAbspathV2>,
}

fn id(value: &str) -> Option<CommonIdV1> {
    CommonIdV1::new(value).ok()
}

/// A short identifier-like value; anything else is dropped, never trimmed or logged.
fn short_id(value: &serde_json::Value) -> Option<CommonIdV1> {
    let text = value.as_str()?;
    let plain = text.len() <= MAX_VALUE_LEN
        && text
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "._-".contains(ch));
    plain.then(|| id(text)).flatten()
}

/// Reads only the allowed keys of the JSON object; every other key is ignored.
fn json_fields(stdout: &[u8], exit_logged_in: bool) -> Result<Fields, Failure> {
    let parsed: Result<serde_json::Value, _> = serde_json::from_slice(stdout);
    let Some(object) = parsed.ok().and_then(|value| match value {
        serde_json::Value::Object(object) => Some(object),
        _ => None,
    }) else {
        // A tool that is not logged in may print nothing useful; a logged-in one must report.
        return if exit_logged_in {
            Err(Failure::UnexpectedOutput)
        } else {
            Ok(Fields::default())
        };
    };
    let first = |names: &[&str]| names.iter().find_map(|name| object.get(*name));
    Ok(Fields {
        logged_in: first(&["loggedIn"]).and_then(serde_json::Value::as_bool),
        auth_method: first(&["authMethod"]).and_then(short_id),
        provider: first(&["apiProvider", "provider"]).and_then(short_id),
        plan_type: first(&["subscriptionType", "planType"]).and_then(short_id),
        config_directory: first(&["configDirectory"])
            .and_then(serde_json::Value::as_str)
            .and_then(|path| CommonAbspathV2::new(path).ok()),
    })
}

/// Recognises the login method from fixed phrases; the text itself is not kept.
fn text_fields(stdout: &[u8]) -> Fields {
    let text = String::from_utf8_lossy(stdout).to_lowercase();
    let method = if text.contains("chatgpt") {
        Some("chatgpt")
    } else if text.contains("api key") {
        Some("api_key")
    } else {
        None
    };
    Fields {
        auth_method: method.and_then(id),
        ..Fields::default()
    }
}

/// One source per configured tool, running the real status commands.
pub(crate) fn system_sources(
    tools: &[String],
    timeout: Duration,
    max_output: usize,
) -> Result<Vec<Box<dyn StatusSource>>, String> {
    let env = child_environment(|name| env::var(name).ok())
        .map_err(|error| format!("tool status environment policy is invalid: {error}"))?;
    Ok(tools
        .iter()
        .map(|tool| {
            Box::new(ProbeSource::new(
                tool,
                Box::new(SystemRunner),
                env.clone(),
                timeout,
                max_output,
            )) as Box<dyn StatusSource>
        })
        .collect())
}

#[cfg(test)]
#[path = "tool_status_tests.rs"]
mod tests;
