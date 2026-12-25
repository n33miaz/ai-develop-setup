//! Turns the hook payload of this tool into the neutral event of the session recorder.

use std::fmt;

use ads_contracts::CommonTimestampV1;
use ads_core::{
    memory_event::{MemoryEvent, replace_halves},
    memory_layers::CaptureEvent,
};
use serde_json::Value;

use crate::HARNESS_ID;

/// The hook events that are captured, by the name the tool gives them. This tool
/// has none for [`CaptureEvent::Failure`].
pub const NATIVE_EVENTS: &[(&str, CaptureEvent)] = &[
    ("SessionStart", CaptureEvent::Start),
    ("UserPromptSubmit", CaptureEvent::Prompt),
    ("PostToolUse", CaptureEvent::Tool),
    ("Stop", CaptureEvent::Stop),
    ("SessionEnd", CaptureEvent::End),
];

/// The names of [`NATIVE_EVENTS`] that produce `kind`.
pub fn native_events(kind: CaptureEvent) -> impl Iterator<Item = &'static str> {
    NATIVE_EVENTS
        .iter()
        .filter(move |(_, of)| *of == kind)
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
    let (title, body) = match kind {
        CaptureEvent::Start => (text(&payload, "source"), String::new()),
        CaptureEvent::Prompt => ("", text(&payload, "prompt").to_owned()),
        CaptureEvent::Tool | CaptureEvent::Failure => {
            (text(&payload, "tool_name"), tool_body(&payload))
        }
        CaptureEvent::Stop => ("", text(&payload, "last_assistant_message").to_owned()),
        CaptureEvent::End => (text(&payload, "reason"), String::new()),
    };
    Ok(Some(MemoryEvent {
        tool: HARNESS_ID.to_owned(),
        session_id: session_id.to_owned(),
        kind: *kind,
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

/// What starts the header line of each file in a patch.
const PATCH_FILES: &[&str] = &["Add File: ", "Update File: ", "Delete File: ", "Move to: "];

/// The command of a tool call, or the files of a patch, whose command is the patch.
fn tool_body(payload: &Value) -> String {
    let input = &payload["tool_input"];
    let command = text(input, "command");
    let kept: Vec<&str> = match text(payload, "tool_name") {
        "Bash" => vec![command],
        "apply_patch" => patch_files(command),
        _ => Vec::new(),
    };
    let all = size(input) + size(&payload["tool_response"]);
    body(
        all - kept.iter().map(|line| line.len()).sum::<usize>(),
        &kept,
    )
}

/// The file headers of a patch. As in the tool, spaces may come before a header,
/// except inside an update section, where such a line is file content.
fn patch_files(patch: &str) -> Vec<&str> {
    let mut in_update = false;
    let mut files = Vec::new();
    for line in patch.lines() {
        let line = if in_update { line } else { line.trim_start() };
        if let Some(header) = patch_file(line) {
            in_update = !header.starts_with("Add ") && !header.starts_with("Delete ");
            files.push(header);
        }
    }
    files
}

/// `Add File: <path>` and the like. Lines of file content start with another mark.
fn patch_file(line: &str) -> Option<&str> {
    let header = line.strip_prefix("*** ")?;
    let known = PATCH_FILES.iter().any(|start| header.starts_with(start));
    known.then_some(header)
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
fn size(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => text.len(),
        Value::Object(fields) => fields.values().map(size).sum(),
        other => other.to_string().len(),
    }
}
