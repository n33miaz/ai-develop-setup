//! Deciding which rows of the source become records.

use crate::source::ImportError;
use ads_core::memory_event::{MARK, MemoryEvent, redact};
use ads_core::memory_layers::{
    CaptureDecision, CaptureEvent, DropReason, ImportWithoutFolder, MemoryLayersPolicy,
};
use ads_memory::store::Record;
use regex::Regex;
use rusqlite::Row;
use rusqlite::types::ValueRef;
use std::iter;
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
    /// The work folders, to look for a path that was cut. Empty if mentions are allowed.
    cut: Vec<CutFolder>,
}

/// One work folder: a policy with only that folder, so that no other one answers for it, and its
/// paths split in two at each character.
struct CutFolder {
    policy: MemoryLayersPolicy,
    halves: Vec<(String, String)>,
    /// The bytes read on each side of a cut: 256 and the path, with an escape such as `\\u002f`
    /// for each character that is not an ASCII letter or digit.
    near: usize,
}

impl CutFolder {
    /// The pieces next to a cut, each completed with the halves that it may continue. For speed,
    /// only with the ones that meet it in the same letter, unless an escape may hide that letter.
    fn completed(&self, before: &str, after: &str) -> String {
        let from = before.ceil_char_boundary(before.len().saturating_sub(self.near));
        let to = after.floor_char_boundary(self.near);
        // A letter in the place of the text left out, so that no path starts or ends there.
        let first = if from > 0 { "x" } else { "" };
        let last = if to < after.len() { "x" } else { "" };
        let (before, after) = (&before[from..], &after[..to]);
        // The cut may split an escape, which then says nothing about its letter.
        let before = &before[..SPLIT_ESCAPE
            .find(before)
            .map_or(before.len(), |found| found.start())];
        let digits = after.bytes().enumerate().take(5);
        let digits = digits.take_while(|(at, b)| b.is_ascii_hexdigit() || (*at, *b) == (0, b'u'));
        let afters: Vec<_> = (0..=digits.count()).map(|at| &after[at..]).collect();
        let meets = |piece: &str, letter: Option<char>, half: Option<char>| {
            let same =
                |(a, b): (char, char)| a == '.' || !a.is_ascii() || a.eq_ignore_ascii_case(&b);
            letter.is_some() && piece.contains('\\') || letter.zip(half).is_some_and(same)
        };
        let mut whole = String::new();
        for (start, end) in &self.halves {
            if meets(
                before,
                before.chars().next_back(),
                start.chars().next_back(),
            ) {
                whole.extend([first, before, end, "\n"]);
            }
            for after in &afters {
                if meets(after, after.chars().next(), end.chars().next()) {
                    whole.extend([start, *after, last, "\n"]);
                }
            }
        }
        whole
    }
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
        let mentions = table["isolation"]["drop_mentions"].as_bool() == Some(true);
        table["isolation"]["drop_mentions"] = Value::Boolean(true);
        let names = read(&table.to_string())?;
        let folders = table["isolation"]["work_folders"].as_array().cloned();
        let mut cut = Vec::new();
        for folder in folders.into_iter().flatten().filter(|_| mentions) {
            let path = folder.as_str().and_then(|path| policy.folder_name(path));
            let path = path.unwrap_or_default();
            table["isolation"]["work_folders"] = Value::Array(vec![folder]);
            let policy = read(&table.to_string())?;
            let mut halves = splits(&path);
            // The end of a mount form may be the whole folder, which says nothing about a cut.
            halves.retain(|(_, end)| {
                policy.capture_decision(NO_FOLDER, end) == CaptureDecision::Keep
            });
            let escaped = path.chars().filter(|c| !c.is_ascii_alphanumeric());
            let near = 256 + path.len() + 7 * escaped.map(char::len_utf16).sum::<usize>();
            cut.push(CutFolder {
                policy,
                halves,
                near,
            });
        }
        Ok(Self {
            policy,
            text_only,
            names,
            cut,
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
        let file = self::folder(row, "file")?;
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
            let names = [folder, project_folder].map(|folder| self.policy.folder_name(folder));
            let part = matches!(&names, [Some(name), Some(project)]
                if format!("{name}/").starts_with(&format!("{}/", project.trim_end_matches('/'))));
            let policy = if part { &self.text_only } else { &self.policy };
            decision = policy.capture_decision(project_folder, &all);
        }
        // The path of the file is relative to the checkout: the folder of the project, or the one
        // of the session or any of its parents.
        let session_folder = self.policy.folder_name(folder);
        let parents = iter::successors(session_folder.as_deref(), |path| {
            path.rsplit_once('/').map(|(parent, _)| parent)
        });
        let project = Some(project_folder).filter(|folder| !folder.trim().is_empty());
        for root in parents.chain(project).filter(|_| !file.is_empty()) {
            if decision == CaptureDecision::Keep {
                let path = format!("{root}/{file}");
                decision = self.text_only.capture_decision(&path, "");
            }
        }
        if decision == CaptureDecision::Keep && (self.cut_folder(title) || self.cut_folder(body)) {
            decision = CaptureDecision::Drop(DropReason::CitesWorkFolder);
        }
        if let CaptureDecision::Drop(reason) = decision {
            return Err(reason.into());
        }
        // The source may repeat the start of the assistant's text in the title.
        let hidden = kind == CaptureEvent::Stop && !self.policy.capture.assistant;
        let (title, body) = if hidden { ("", "") } else { (title, body) };
        let mut event = MemoryEvent {
            tool,
            session_id: session,
            kind,
            time,
            folder: folder.to_owned(),
            title: whole_words(title),
            body: whole_words(body),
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
    /// policy judges the piece, escapes included, completed with the other half of the path.
    fn cut_folder(&self, text: &str) -> bool {
        let pieces = pieces(text);
        self.cut.iter().any(|folder| {
            pieces.windows(3).step_by(2).any(|cut| {
                let whole = folder.completed(cut[0], cut[2]);
                folder.policy.capture_decision(NO_FOLDER, &whole) != CaptureDecision::Keep
            })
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

/// The mark that the source leaves where it cuts a text.
static CUT: LazyLock<Regex> = LazyLock::new(|| {
    let cut = r"…$|(?:\n\.\.\.\[truncated [0-9]+ bytes\]\.\.\.)+\n";
    Regex::new(cut).expect("a valid expression")
});

/// The text split at each cut, with the marks at the odd places.
fn pieces(text: &str) -> Vec<&str> {
    let (mut pieces, mut at) = (Vec::new(), 0);
    // The expression is slow on a long text, so it only runs when there is a cut to find.
    if text.ends_with('…') || text.contains("\n...[truncated ") {
        for cut in CUT.find_iter(text) {
            pieces.extend([&text[at..cut.start()], cut.as_str()]);
            at = cut.end();
        }
    }
    pieces.push(&text[at..]);
    pieces
}

/// The start of an escape such as `\u002f` at the end of a text.
static SPLIT_ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\+(?:u[0-9A-Fa-f]{0,3})?$").expect("a valid expression"));

/// The end line of a private key and all the text before it: the whole line, and one that a second
/// cut left without its end.
static KEY_ENDS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    ["END [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----", "[A-Z0-9 ]*$"].map(|end| {
        let end = format!("(?s)^.*-----{end}");
        Regex::new(&end).expect("a valid expression")
    })
});

/// The text without secrets and without the words that touch a cut: half of a secret has no known
/// shape. A private key that lost its first or its last line goes up to the cut.
fn whole_words(text: &str) -> String {
    let pieces = pieces(text);
    // With no cut, `MemoryEvent::clean` does all the work.
    if pieces.len() == 1 {
        return text.to_owned();
    }
    let word = |c: char| !c.is_whitespace();
    // A word that goes with a secret in it leaves the mark of the secret.
    let left = |word: &str| if word.contains(MARK) { MARK } else { "" };
    let clean = pieces.iter().enumerate().map(|(at, piece)| {
        if at % 2 == 1 {
            return (*piece).to_owned();
        }
        let is_cut = [at > 0, at + 1 < pieces.len()];
        // Before the words go, because one of them may be part of the first line of a key.
        let mut piece = redact(piece).into_owned();
        if is_cut[0] {
            let rest = piece.trim_start_matches(word);
            piece = left(&piece[..piece.len() - rest.len()]).to_owned() + rest;
            for end in &KEY_ENDS[..1 + usize::from(is_cut[1])] {
                piece = end.replace(&piece, MARK).into_owned();
            }
        }
        if is_cut[1] {
            let rest = piece.trim_end_matches(word);
            piece = rest.to_owned() + left(&piece[rest.len()..]);
        }
        piece
    });
    clean.collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use ads_core::memory_layers::DEFAULT_POLICY;

    #[test]
    fn a_piece_is_completed_only_with_the_halves_that_go_on_from_it() {
        let list = "work_folders = ['/work/abcdefgh']";
        let policy = DEFAULT_POLICY.replace("work_folders = []", list);
        let rules = Rules::from_toml(&policy).unwrap();
        let folder = &rules.cut[0];
        let lines = |before, after| folder.completed(before, after).lines().count();
        // Each letter is once in the path and once in its form with hyphens.
        assert_eq!(lines("see /work/abC", ""), 2);
        assert_eq!(lines("", "Gh/src"), 2);
        assert_eq!(lines("nothing like it z", "z"), 0);
        // An escape may hide the letter.
        assert_eq!(lines("see \\u0061", ""), folder.halves.len());
        assert_eq!(lines("", "\\u0061"), folder.halves.len());
    }
}
