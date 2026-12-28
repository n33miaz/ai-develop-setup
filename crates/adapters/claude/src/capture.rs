//! Turns the hook payload of this tool into the neutral event of the session recorder.

use std::fmt;

use ads_contracts::CommonTimestampV1;
use ads_core::{
    memory_event::{MemoryEvent, replace_halves},
    memory_layers::CaptureEvent,
};
use serde_json::Value;

use crate::HARNESS_ID;

/// Runs instead of `Stop` when the turn ends in an API error.
const TURN_FAILURE: &str = "StopFailure";

/// The hook events that are captured, by the name the tool gives them.
pub const NATIVE_EVENTS: &[(&str, CaptureEvent)] = &[
    ("SessionStart", CaptureEvent::Start),
    ("UserPromptSubmit", CaptureEvent::Prompt),
    ("PostToolUse", CaptureEvent::Tool),
    ("PostToolUseFailure", CaptureEvent::Failure),
    (TURN_FAILURE, CaptureEvent::Failure),
    ("Stop", CaptureEvent::Stop),
    ("SessionEnd", CaptureEvent::End),
];

/// The names of [`NATIVE_EVENTS`] that may produce `kind`. The event of a tool that ended may
/// also be a failure, so it comes for both kinds: a caller with many kinds registers it once.
pub fn native_events(kind: CaptureEvent) -> impl Iterator<Item = &'static str> {
    NATIVE_EVENTS
        .iter()
        .filter(move |(_, of)| {
            *of == kind || (*of, kind) == (CaptureEvent::Tool, CaptureEvent::Failure)
        })
        .map(|(name, _)| *name)
}

/// Why a payload gave no event. It never carries the payload, not even in part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    InvalidJson,
    MissingSession,
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidJson => "the hook payload is not valid JSON",
            Self::MissingSession => "the hook payload has no session id",
        })
    }
}

impl std::error::Error for CaptureError {}

/// The event of a hook payload received at `time`, or `None` when the tool event is
/// not captured. The text is as the tool sent it: [`MemoryEvent::clean`] comes next.
pub fn parse(payload: &[u8], time: CommonTimestampV1) -> Result<Option<MemoryEvent>, CaptureError> {
    let payload: Value = serde_json::from_slice(payload)
        .or_else(|_| serde_json::from_slice(&replace_halves(payload)))
        .map_err(|_| CaptureError::InvalidJson)?;
    let session_id = text(&payload, "session_id");
    if session_id.trim().is_empty() {
        return Err(CaptureError::MissingSession);
    }
    let name = text(&payload, "hook_event_name");
    let Some((_, kind)) = NATIVE_EVENTS.iter().find(|(native, _)| *native == name) else {
        return Ok(None);
    };
    // Hooks of managed settings get some failed calls as `PostToolUse`.
    let response = text(&payload, "tool_response");
    let (kind, error) = match kind {
        CaptureEvent::Tool if is_failure(response) => (CaptureEvent::Failure, response),
        kind => (*kind, text(&payload, "error")),
    };
    let (title, body) = match kind {
        CaptureEvent::Start => (text(&payload, "source"), String::new()),
        CaptureEvent::Prompt => ("", text(&payload, "prompt").to_owned()),
        // Its `last_assistant_message` is the error shown to the user, not assistant text.
        CaptureEvent::Failure if name == TURN_FAILURE => {
            let left_out = ["error_details", "last_assistant_message"].map(|f| size(&payload[f]));
            (text(&payload, "error"), body(left_out.iter().sum(), &[]))
        }
        CaptureEvent::Tool | CaptureEvent::Failure => {
            (text(&payload, "tool_name"), tool_body(&payload, error))
        }
        CaptureEvent::Stop => ("", text(&payload, "last_assistant_message").to_owned()),
        CaptureEvent::End => (text(&payload, "reason"), String::new()),
    };
    Ok(Some(MemoryEvent {
        tool: HARNESS_ID.to_owned(),
        session_id: session_id.to_owned(),
        kind,
        time,
        folder: text(&payload, "cwd").to_owned(),
        title: title.to_owned(),
        body,
    }))
}

/// The text of a field; empty when it is absent or is not a text.
fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// The command or the file path of a tool call, and the exit code when it failed.
fn tool_body(payload: &Value, error: &str) -> String {
    let input = &payload["tool_input"];
    let kept = match text(payload, "tool_name") {
        "Bash" | "PowerShell" => text(input, "command"),
        "Read" | "Write" | "Edit" => text(input, "file_path"),
        _ => "",
    };
    let exit = exit_line(error);
    let all = size(input) + size(&payload["tool_response"]) + size(&payload["error"]);
    body(all - kept.len() - exit.len(), &[kept, exit])
}

/// Whether the text starts with an exit code other than zero.
fn is_failure(response: &str) -> bool {
    exit_code(exit_line(response)).is_some_and(|code| code != 0)
}

/// The first line of a tool error when it is `Exit code N`; the output follows it.
fn exit_line(error: &str) -> &str {
    let line = error.lines().next().unwrap_or_default();
    exit_code(line).map_or("", |_| line)
}

fn exit_code(line: &str) -> Option<i64> {
    line.strip_prefix("Exit code ")?.parse().ok()
}

/// The kept lines, after the number of bytes left out: in front, neither the cut
/// nor the redaction of the body can take it.
fn body(left_out: usize, kept: &[&str]) -> String {
    let note = (left_out > 0).then(|| format!("[{left_out} bytes left out]"));
    let kept = kept.iter().copied().filter(|line| !line.is_empty());
    note.as_deref()
        .into_iter()
        .chain(kept)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Bytes of a value: the text itself, the sum of the fields of an object, or the
/// JSON of anything else.
pub(crate) fn size(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => text.len(),
        Value::Object(fields) => fields.values().map(size).sum(),
        other => other.to_string().len(),
    }
}
