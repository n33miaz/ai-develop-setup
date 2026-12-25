//! Deciding which rows of the source become records.

use crate::source::ImportError;
use ads_core::memory_event::{MemoryEvent, redact};
use ads_core::memory_layers::{
    CaptureDecision, CaptureEvent, DropReason, ImportWithoutFolder, MemoryLayersPolicy,
};
use ads_memory::store::Record;
use regex::Regex;
use rusqlite::Row;
use rusqlite::types::ValueRef;
use std::path::Path;
use std::sync::LazyLock;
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
    /// The paths of the work folders split in two at each character, for a path that was cut.
    halves: Vec<(String, String)>,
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
        let folders = table["isolation"]["work_folders"].as_array();
        let folders = folders.into_iter().flatten().filter_map(Value::as_str);
        let folders = folders.filter_map(|folder| policy.folder_name(folder));
        let mut halves: Vec<_> = folders.flat_map(|folder| splits(&folder)).collect();
        // The end of a mount form may be a whole work folder, which says nothing about a cut.
        halves.retain(|(_, end)| names.capture_decision(NO_FOLDER, end) == CaptureDecision::Keep);
        Ok(Self {
            policy,
            text_only,
            names,
            halves,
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
        // The event may have run in the folder of its project. A session in an allowed part of
        // that folder needs no permission for the rest of it.
        if decision == CaptureDecision::Keep && !project_folder.trim().is_empty() {
            let name = |folder| self.policy.folder_name(folder);
            let names = name(folder).zip(name(project_folder));
            let part = names.is_some_and(|(name, project)| Path::new(&name).starts_with(project));
            let policy = if part { &self.text_only } else { &self.policy };
            decision = policy.capture_decision(project_folder, &all);
        }
        // The expression is slow on a long text, so it only runs when there is a cut to find.
        let cut = [title, body].map(|t| t.ends_with('…') || t.contains("\n...[truncated "));
        let cites = |(text, cut): (_, bool)| cut && self.cut_folder(text);
        if decision == CaptureDecision::Keep && [title, body].into_iter().zip(cut).any(cites) {
            decision = CaptureDecision::Drop(DropReason::CitesWorkFolder);
        }
        if let CaptureDecision::Drop(reason) = decision {
            return Err(reason.into());
        }
        // The source may repeat the start of the assistant's text in the title.
        let hidden = kind == CaptureEvent::Stop && !self.policy.capture.assistant;
        let (title, body) = if hidden { ("", "") } else { (title, body) };
        let body = if cut[1] {
            CUT.replace_all(body, "$1")
        } else {
            body.into()
        };
        let mut event = MemoryEvent {
            tool,
            session_id: session,
            kind,
            time,
            folder: folder.to_owned(),
            title: whole_title(title, &body),
            body: body.into_owned(),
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

    /// Whether a piece next to a cut is the start or the end of the path of a work folder: the
    /// policy judges the piece completed with the other half of the path.
    fn cut_folder(&self, text: &str) -> bool {
        CUT.captures_iter(text).any(|cut| {
            let cut = cut.get(1).expect("a group of every match");
            let (before, after) = (&text[..cut.start()], &text[cut.end()..]);
            let before = &before[before.ceil_char_boundary(before.len().saturating_sub(256))..];
            let after = &after[..after.floor_char_boundary(256)];
            let (last, first) = (before.chars().next_back(), after.chars().next());
            // For speed, only the halves that go on from the same letter as the piece.
            let same = |(a, b): (char, char)| {
                a.eq_ignore_ascii_case(&b) || "/\\.".contains(a) || !a.is_ascii()
            };
            let mut whole = String::new();
            for (start, end) in &self.halves {
                if last.zip(start.chars().next_back()).is_some_and(same) {
                    whole.extend([before, end, "\n"]);
                }
                if first.zip(end.chars().next()).is_some_and(same) {
                    whole.extend([start, after, "\n"]);
                }
            }
            self.text_only.capture_decision(NO_FOLDER, &whole) != CaptureDecision::Keep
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
    let header = body.split("\n---\n").next().unwrap_or_default();
    header.starts_with("tool_family: ") && header.ends_with("\noutcome: error")
}

/// Where the source cut a text, in group 1, and the words that touch the cut. They stay out: half
/// of a secret has no known shape.
static CUT: LazyLock<Regex> = LazyLock::new(|| {
    let cut = r"[^ \t\r\n]*(…$|\n\.\.\.\[truncated [0-9]+ bytes\]\.\.\.\n)[^ \t\r\n]*";
    Regex::new(cut).expect("a valid expression")
});

/// A cut title, made again from the redacted line of the body that it starts, if there is one.
fn whole_title(title: &str, body: &str) -> String {
    let start = title.strip_suffix('…');
    let line = start.and_then(|start| body.lines().find(|line| line.starts_with(start)));
    let Some(line) = line else {
        return CUT.replace_all(title, "$1").into_owned();
    };
    let length = title.chars().count() - 1;
    redact(line).chars().take(length).chain(['…']).collect()
}

/// The ways to write a folder that the policy knows, each split in two at every character.
fn splits(folder: &str) -> Vec<(String, String)> {
    let drive = Regex::new("^(?:/mnt|/cygdrive)?/([A-Za-z])(/|$)").expect("a valid expression");
    let folder = drive.replace(folder.trim_end_matches('/'), "${1}:$2");
    let mut paths = vec![folder.to_string()];
    if let Some((letter, rest)) = folder.split_once(':') {
        paths.extend(["/mnt", "/cygdrive"].map(|mount| format!("{mount}/{letter}{rest}")));
    }
    let mut halves = Vec::new();
    for path in paths {
        let dashed = path.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        for path in [path, dashed] {
            let places = path.char_indices().skip(1).map(|(at, _)| path.split_at(at));
            halves.extend(places.map(|(start, end)| (start.to_owned(), end.to_owned())));
        }
    }
    halves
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
