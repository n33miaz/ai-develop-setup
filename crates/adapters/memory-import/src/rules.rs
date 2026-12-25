//! Deciding which rows of the source become records.

use crate::source::ImportError;
use ads_core::memory_event::{MemoryEvent, redact};
use ads_core::memory_layers::{
    CaptureDecision, CaptureEvent, DropReason, ImportWithoutFolder, MemoryLayersPolicy,
};
use ads_memory::store::Record;
use rusqlite::Row;
use rusqlite::types::ValueRef;
use std::iter;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use toml::{Table, Value};

/// Why an event stays out, in the order the checks run. Each event has one reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeftOut {
    /// A value of the row is missing, of another type or out of range.
    Unreadable,
    KindUnknown,
    /// `capture.events` does not list the kind.
    KindOff,
    RecorderOff,
    /// The session has no folder and `import.without_folder` is `skip`.
    FolderMissing,
    WorkFolder,
    FolderNotAllowed,
    CitesWorkFolder,
}

impl From<DropReason> for LeftOut {
    fn from(reason: DropReason) -> Self {
        match reason {
            DropReason::RecorderOff => Self::RecorderOff,
            DropReason::FolderMissing => Self::FolderMissing,
            DropReason::WorkFolder => Self::WorkFolder,
            DropReason::FolderNotAllowed => Self::FolderNotAllowed,
            DropReason::CitesWorkFolder => Self::CitesWorkFolder,
        }
    }
}

/// The capture policy of the core, as it applies to records of another recorder.
pub struct Rules {
    policy: MemoryLayersPolicy,
    /// The same policy, but on and for every folder, to check a text that has no folder.
    text_only: MemoryLayersPolicy,
    /// `text_only` with `isolation.drop_mentions` always on, for the names in the plan.
    names: MemoryLayersPolicy,
}

/// A folder that is outside every work folder, except one that covers the whole disk.
const NO_FOLDER: &str = "/";

impl Rules {
    /// Reads the text of `defaults/memory-layers.toml`, or one with the same keys.
    pub fn from_toml(text: &str) -> Result<Self, ImportError> {
        let invalid = ImportError::InvalidPolicy;
        let read = |text: &str| MemoryLayersPolicy::from_toml(text).or(Err(invalid));
        let mut policy = read(text)?;
        // The source may hold text that no filter has seen, so redaction is not a choice here.
        policy.capture.redact = true;
        let mut table: Table = text.parse().or(Err(invalid))?;
        for (section, key, value) in [
            ("recorder", "enabled", Value::Boolean(true)),
            ("backup", "directory", NO_FOLDER.into()),
            ("isolation", "capture_mode", "deny".into()),
            ("isolation", "capture_folders", Value::Array(Vec::new())),
        ] {
            table[section][key] = value;
        }
        let text_only = read(&table.to_string())?;
        table["isolation"]["drop_mentions"] = Value::Boolean(true);
        let names = read(&table.to_string())?;
        Ok(Self {
            policy,
            text_only,
            names,
        })
    }

    /// The record of a row with the columns of `source::PAGE`, or why there is none.
    pub(crate) fn record(&self, row: &Row<'_>) -> Result<Record, LeftOut> {
        let id = identifier(row, "id")?;
        let session = identifier(row, "session")?;
        let tool = tool(text(row, "agent_kind")?)?;
        let (time_ms, time) = instant(row)?;
        let time = time.try_into().or(Err(LeftOut::Unreadable))?;
        let (folder, project_folder) = (folder(row, "cwd")?, folder(row, "repo_path")?);
        let (name, title, body) = (text(row, "kind")?, text(row, "title")?, text(row, "body")?);
        let kind = kind(name, body).ok_or(LeftOut::KindUnknown)?;
        if !self.policy.capture.events.contains(&kind) {
            return Err(LeftOut::KindOff);
        }
        let all = format!("{title}\n{body}");
        let mut decision = self.policy.capture_decision(folder, &all);
        let keep = self.policy.import.without_folder == ImportWithoutFolder::Keep;
        if keep && decision == CaptureDecision::Drop(DropReason::FolderMissing) {
            decision = self.text_only.capture_decision(NO_FOLDER, &all);
        }
        // The event may have run in the folder of its project, outside the one of the session.
        if decision == CaptureDecision::Keep && !project_folder.trim().is_empty() {
            decision = self.policy.capture_decision(project_folder, &all);
        }
        if let CaptureDecision::Drop(reason) = decision {
            return Err(reason.into());
        }
        // The source may repeat the start of the assistant's text in the title.
        let (title, body) = match kind {
            CaptureEvent::Stop if !self.policy.capture.assistant => (String::new(), ""),
            _ => (whole_title(title, body), body),
        };
        let mut event = MemoryEvent {
            tool,
            session_id: session,
            kind,
            time,
            folder: folder.to_owned(),
            title,
            body: body.to_owned(),
        };
        event.clean(&self.policy.capture);
        Ok(Record {
            id,
            session: event.session_id,
            tool: event.tool,
            kind,
            time_ms,
            imported: true,
            folder: Some(event.folder),
            title: event.title,
            body: event.body,
        })
    }

    /// A name as the plan shows it; `None` when it is a path or cites a work folder.
    pub(crate) fn shown(&self, name: ValueRef<'_>) -> Option<String> {
        let name = name.as_str().ok()?;
        let plain = self.policy.folder_name(name).is_none()
            && self.names.capture_decision(NO_FOLDER, name) == CaptureDecision::Keep;
        plain.then(|| redact(name).into_owned())
    }
}

fn value<'a>(row: &'a Row<'_>, column: &str) -> Result<ValueRef<'a>, LeftOut> {
    row.get_ref(column).or(Err(LeftOut::Unreadable))
}

fn text<'a>(row: &'a Row<'_>, column: &str) -> Result<&'a str, LeftOut> {
    value(row, column)?.as_str().or(Err(LeftOut::Unreadable))
}

/// A folder that the source recorded, or an empty text when it has none.
fn folder<'a>(row: &'a Row<'_>, column: &str) -> Result<&'a str, LeftOut> {
    let folder = value(row, column)?.as_str_or_null();
    Ok(folder.or(Err(LeftOut::Unreadable))?.unwrap_or_default())
}

/// The 16 bytes of a source id, under a prefix that no recorded id has.
fn identifier(row: &Row<'_>, column: &str) -> Result<String, LeftOut> {
    let bytes = value(row, column)?.as_blob().or(Err(LeftOut::Unreadable))?;
    let bytes = bytes.try_into().or(Err(LeftOut::Unreadable))?;
    Ok(format!("import-{:032x}", u128::from_be_bytes(bytes)))
}

/// The name this product records for the tool, or the one of the source.
fn tool(agent: &str) -> Result<String, LeftOut> {
    let name = match agent {
        "claude-code" => "claude",
        "antigravity-cli" => "antigravity",
        other => other,
    };
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte);
    if name.is_empty() || name.len() > 128 || !name.bytes().all(valid) {
        return Err(LeftOut::Unreadable);
    }
    Ok(name.to_owned())
}

/// The use of a tool is recorded once, when it ends, as the hooks of this product do.
fn kind(name: &str, body: &str) -> Option<CaptureEvent> {
    Some(match name {
        "session-start" => CaptureEvent::Start,
        "user-prompt" => CaptureEvent::Prompt,
        "post-tool-use" if failed(body) => CaptureEvent::Failure,
        "post-tool-use" => CaptureEvent::Tool,
        "stop" => CaptureEvent::Stop,
        "session-end" => CaptureEvent::End,
        _ => return None,
    })
}

/// Whether the header that the source puts before the output of a tool ends in a failure.
fn failed(body: &str) -> bool {
    let header = body
        .split_once("\n---\n")
        .map_or(body, |(header, _)| header);
    header.starts_with("tool_family: ") && header.ends_with("\noutcome: error")
}

/// A title that the source cut may end in half of a secret, which has no known shape. It is
/// made again from the redacted line of the body or, without that line, loses its last word.
fn whole_title(title: &str, body: &str) -> String {
    let Some(start) = title.strip_suffix('…') else {
        return title.to_owned();
    };
    let mut lines = iter::once(0).chain(body.match_indices('\n').map(|(end, _)| end + 1));
    let mut text: String = match lines.find(|line| body[*line..].starts_with(start)) {
        Some(line) => {
            let clean = redact(&body[line..]);
            let clean = clean.lines().next().unwrap_or_default();
            clean.chars().take(start.chars().count()).collect()
        }
        None => {
            let words = start.rsplit_once(char::is_whitespace);
            words.map_or("", |(words, _)| words).to_owned()
        }
    };
    text.push('…');
    text
}

/// Microseconds since 1970 as milliseconds and as text.
fn instant(row: &Row<'_>) -> Result<(i64, String), LeftOut> {
    let micros = value(row, "created_at")?;
    let micros = micros.as_i64().or(Err(LeftOut::Unreadable))?;
    let time = OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1000);
    let time = time.ok().and_then(|time| time.format(&Rfc3339).ok());
    Ok((micros.div_euclid(1000), time.ok_or(LeftOut::Unreadable)?))
}

/// The month of a record, as `2026-01`.
pub(crate) fn month(record: &Record) -> String {
    let time = OffsetDateTime::from_unix_timestamp_nanos(i128::from(record.time_ms) * 1_000_000);
    let time = time.expect("a record has a valid time");
    format!("{:04}-{:02}", time.year(), u8::from(time.month()))
}
