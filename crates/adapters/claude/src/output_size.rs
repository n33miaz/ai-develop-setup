//! Collects the size of each tool output from the hook that follows a tool call, and gives the
//! totals per session to the before and after measurement of the core.
//!
//! The file keeps one line per call, the session id and a number of bytes: never a command, a path
//! or any output.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use ads_contracts::RecordUsageEventV1Role as Role;
use ads_core::memory_event::replace_halves;
use ads_core::output_measurement::{LaunchProfile, Sample, session_bytes};
use serde_json::{Value, json};

use crate::capture::size;

/// The hooks after a tool call: it ended, or it failed.
const EVENTS: [&str; 2] = ["PostToolUse", "PostToolUseFailure"];
/// Extension a sizes file must have, so that a mistaken path never writes into another file.
const EXTENSION: &str = "sizes";
const MAX_SESSION_ID: usize = 128;
/// Largest payload read. The whole output comes in it.
pub const MAX_PAYLOAD_BYTES: u64 = 64 << 20;
/// Size at which a sizes file takes no more lines, and the largest one read.
pub const MAX_LOG_BYTES: u64 = 16 << 20;

/// Why nothing was recorded or reported. It never carries the payload or a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// An option is unknown, repeated, missing or has an invalid value.
    Arguments,
    /// The payload is not the documented one, or is too large.
    Input,
    /// Another event, or a tool that is not counted.
    NotCounted,
    /// The sizes file is not a regular `.sizes` file, cannot be used or is full.
    Log,
}

/// What the hook records.
pub struct Recorder {
    log: PathBuf,
    /// Empty counts every tool.
    tools: Vec<String>,
}

impl Recorder {
    /// `--log`, an absolute path ending in `.sizes`, and any number of `--tool`.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, Failure> {
        let mut log = None;
        let mut tools = Vec::new();
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            let value = args.next().ok_or(Failure::Arguments)?;
            match name.as_str() {
                "--log" if log.is_none() => log = Some(log_path(&value)?),
                "--tool" => tools.push(value),
                _ => return Err(Failure::Arguments),
            }
        }
        Ok(Self {
            log: log.ok_or(Failure::Arguments)?,
            tools,
        })
    }

    /// Appends the size of the output in this hook payload.
    pub fn record(&self, payload: &[u8]) -> Result<(), Failure> {
        let payload: Value = serde_json::from_slice(payload)
            .or_else(|_| serde_json::from_slice(&replace_halves(payload)))
            .map_err(|_| Failure::Input)?;
        let text = |name: &str| payload[name].as_str().unwrap_or_default();
        let tool = text("tool_name");
        if !EVENTS.contains(&text("hook_event_name"))
            || !(self.tools.is_empty() || self.tools.iter().any(|counted| counted == tool))
        {
            return Err(Failure::NotCounted);
        }
        let session = text("session_id");
        if !is_session_id(session) {
            return Err(Failure::Input);
        }
        let bytes = size(&payload["tool_response"]) + size(&payload["error"]);
        append(&self.log, &format!("{session}\t{bytes}\n"))
    }
}

/// `--role`, `--before` and `--after`: the comparison of the two sizes files, as one JSON object.
/// `comparison` is null when a side has no session.
pub fn report(args: impl IntoIterator<Item = String>) -> Result<Value, Failure> {
    let (mut role, mut before, mut after) = (None, None, None);
    let mut args = args.into_iter();
    while let Some(name) = args.next() {
        let value = args.next().ok_or(Failure::Arguments)?;
        let option = match name.as_str() {
            "--role" => &mut role,
            "--before" => &mut before,
            "--after" => &mut after,
            _ => return Err(Failure::Arguments),
        };
        if option.replace(value).is_some() {
            return Err(Failure::Arguments);
        }
    }
    let (Some(role), Some(before), Some(after)) = (role, before, after) else {
        return Err(Failure::Arguments);
    };
    let parsed: Role = serde_json::from_value(json!(role)).or(Err(Failure::Arguments))?;
    let (before, skipped_before) = totals(&log_path(&before)?)?;
    let (after, skipped_after) = totals(&log_path(&after)?)?;
    let comparison = LaunchProfile::new(parsed)
        .with_measurement(&before, &after)
        .tool_output;
    let side =
        |sample: Sample| json!({"sessions": sample.sessions, "median_bytes": sample.median_bytes});
    Ok(json!({
        "role": role,
        "skipped_lines": skipped_before + skipped_after,
        "comparison": comparison.map(|found| json!({
            "before": side(found.before),
            "after": side(found.after),
            "saved_bytes": i64::try_from(found.saved_bytes()).ok(),
            "saved_percent": found.saved_percent(),
        })),
    }))
}

fn log_path(value: &str) -> Result<PathBuf, Failure> {
    let path = PathBuf::from(value);
    let named = path.extension().is_some_and(|found| found == EXTENSION);
    (path.is_absolute() && named)
        .then_some(path)
        .ok_or(Failure::Arguments)
}

fn is_session_id(text: &str) -> bool {
    (1..=MAX_SESSION_ID).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

/// One write in append mode, so that calls that end together keep their own lines.
fn append(path: &Path, line: &str) -> Result<(), Failure> {
    match fs::symlink_metadata(path) {
        Ok(found) if !found.is_file() || found.len() >= MAX_LOG_BYTES => return Err(Failure::Log),
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(Failure::Log),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).or(Err(Failure::Log))?;
    file.write_all(line.as_bytes()).or(Err(Failure::Log))
}

/// The total of each session of a sizes file, and how many lines were not understood.
fn totals(path: &Path) -> Result<(Vec<u64>, usize), Failure> {
    if !fs::symlink_metadata(path).is_ok_and(|found| found.is_file()) {
        return Err(Failure::Log);
    }
    let mut text = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_LOG_BYTES * 2).read_to_end(&mut text))
        .or(Err(Failure::Log))?;
    let mut sessions: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    let mut skipped = 0;
    let text = String::from_utf8_lossy(&text);
    for line in text.lines() {
        let parsed = line.split_once('\t').and_then(|(session, bytes)| {
            Some((session, bytes.parse::<u64>().ok()?)).filter(|_| is_session_id(session))
        });
        match parsed {
            Some((session, bytes)) => sessions.entry(session).or_default().push(bytes),
            None => skipped += 1,
        }
    }
    let totals = sessions.into_values().map(session_bytes).collect();
    Ok((totals, skipped))
}
