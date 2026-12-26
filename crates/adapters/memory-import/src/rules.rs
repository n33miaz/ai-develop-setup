//! Deciding which rows of the source become records.

use crate::source::ImportError;
use ads_core::memory_event::{MARK, MemoryEvent, redact};
use ads_core::memory_layers::{
    CaptureDecision, CaptureEvent, DropReason, ImportWithoutFolder, MemoryLayersPolicy,
};
use ads_memory::store::Record;
use regex::{Captures, Regex};
use rusqlite::Row;
use rusqlite::types::ValueRef;
use std::borrow::Cow;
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
    /// only with the ones that meet it in the same letter, escaped or not.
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
        // Half of a surrogate pair says nothing either, and the halves below have the whole letter.
        let before = &before[..HIGH_SURROGATE
            .find(before)
            .map_or(before.len(), |found| found.start())];
        let digits = after.bytes().enumerate().take(5);
        let digits = digits.take_while(|(at, b)| b.is_ascii_hexdigit() || (*at, *b) == (0, b'u'));
        let afters = (0..=digits.count()).map(|at| &after[at..]);
        let afters: Vec<_> = afters
            .map(|after| {
                let half = LOW_SURROGATE.find(after);
                &after[half.map_or(0, |found| found.end())..]
            })
            .collect();
        let afters: Vec<_> = afters
            .iter()
            .map(|after| (after, letters(after, false)))
            .collect();
        let last_letters = letters(before, true);
        let meets = |letters: &[char], half: Option<char>| {
            let same = |a: &char| {
                *a == '.' || !a.is_ascii() || half.is_some_and(|b| a.eq_ignore_ascii_case(&b))
            };
            letters.iter().any(same)
        };
        let mut whole = String::new();
        for (start, end) in &self.halves {
            if meets(&last_letters, start.chars().next_back()) {
                whole.extend([first, before, end, "\n"]);
            }
            for (after, letters) in &afters {
                if meets(letters, end.chars().next()) {
                    whole.extend([start, **after, last, "\n"]);
                }
            }
        }
        whole
    }
}

/// The folders where a drive may be mounted. A drive is also `D:/` and `/d/`.
const MOUNTS: [&str; 3] = ["/mnt", "/mnt/host", "/cygdrive"];

/// The drive of a folder, in the forms that the policy knows, and its letter.
static DRIVE: LazyLock<Regex> = LazyLock::new(|| {
    let mounts = MOUNTS.join("|");
    let drive = format!("^(?:([A-Za-z]):|(?:{mounts})?/([A-Za-z])(?:/|$))");
    Regex::new(&drive).expect("a valid expression")
});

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
        // An absolute path of the file is judged by itself. A relative one starts at the checkout:
        // the folder of the project, or the one of the session or any of its parents. One that
        // starts with a slash may do so too, or start at the drive, when a known folder has one.
        let session_folder = self.policy.folder_name(folder);
        let parents = iter::successors(session_folder.as_deref(), |path| {
            path.rsplit_once('/').map(|(parent, _)| parent)
        });
        let project = self.policy.folder_name(project_folder);
        let mut roots: Vec<_> = parents.chain(project.as_deref()).collect();
        if roots.is_empty() {
            roots.push(NO_FOLDER);
        }
        let mut whole = None;
        let mut relative = file;
        if let Some(name) = self.policy.folder_name(file) {
            whole = Some(Cow::Borrowed(file));
            let drives: Vec<_> = roots.iter().filter_map(|root| DRIVE.find(root)).collect();
            if name.starts_with('/') && !drives.is_empty() {
                // Two slashes at the start would make a network path.
                relative = file.trim_start().trim_start_matches(['/', '\\']);
                roots.extend(drives.iter().map(|drive| drive.as_str()));
            } else {
                roots.clear();
            }
        } else if file.is_empty() {
            roots.clear();
        }
        // One path at a time: together, they grow with the square of the depth of the folder.
        let joined = roots.iter().map(|root| Cow::Owned(join(root, relative)));
        let mut paths = whole.into_iter().chain(joined);
        while decision == CaptureDecision::Keep
            && let Some(path) = paths.next()
        {
            decision = self.text_only.capture_decision(&path, "");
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

/// The path of a file from one of the folders where it may start.
fn join(root: &str, file: &str) -> String {
    #[cfg(test)]
    tests::JOINED.with(|joined| joined.set(joined.get() + 1));
    format!("{}/{file}", root.trim_end_matches('/'))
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

/// The first half of an escaped surrogate pair at the end of a text.
static HIGH_SURROGATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\+u[Dd][89ABab][0-9A-Fa-f]{2}$").expect("a valid expression"));

/// The second half of an escaped surrogate pair at the start of a text.
static LOW_SURROGATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\\+u[Dd][C-Fc-f][0-9A-Fa-f]{2}").expect("a valid expression"));

/// One escape of a JSON text.
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| {
    let escape = r#"\\(?:u([0-9A-Fa-f]{4})|["\\/bfnrt])"#;
    Regex::new(escape).expect("a valid expression")
});

/// The last or the first letter of the text, as it is and after each level of escapes. A backslash
/// counts as `/`, and half of a surrogate pair as a letter outside ASCII. The policy reads
/// separators in a row as one, so the letter next to them is there too.
fn letters(text: &str, last: bool) -> Vec<char> {
    let end = |text: &str| {
        let mut letters = text.chars();
        if last {
            letters.next_back()
        } else {
            letters.next()
        }
    };
    let (mut text, mut letters) = (text.to_owned(), Vec::new());
    // The policy refuses a text with more levels than these.
    for _ in 0..8 {
        let found = [end(&text), end(text.trim_matches(['/', '\\', '.']))];
        let found = found.into_iter().flatten();
        letters.extend(found.map(|letter| if letter == '\\' { '/' } else { letter }));
        // An escape that starts here may go on in the path: a dot meets every letter.
        if last && SPLIT_ESCAPE.is_match(&text) {
            letters.push('.');
        }
        let decoded = ESCAPE.replace_all(&text, |escape: &Captures<'_>| {
            if let Some(code) = escape.get(1) {
                let code = u32::from_str_radix(code.as_str(), 16).ok();
                let letter = code.and_then(char::from_u32);
                return letter.unwrap_or(char::REPLACEMENT_CHARACTER).to_string();
            }
            let letter = &escape[0][1..];
            let kept = ["\"", "\\", "/"].contains(&letter);
            (if kept { letter } else { " " }).to_owned()
        });
        let Cow::Owned(decoded) = decoded else {
            break;
        };
        text = decoded;
    }
    letters
}

/// The end line of a private key and all the text before it: the whole line, and one that a second
/// cut left without its end, down to one hyphen alone in the line or after an indent, a `+` or a `>`:
/// any prefix with no letter or digit, and no `|`, which makes a line of a table.
static KEY_ENDS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        "-----END [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----",
        r"(?:-----[A-Z0-9 ]*-{0,4}|(?:\n|\\n)(?:\\t|[^\p{L}\p{N}\n|])*-)$",
    ]
    .map(|end| Regex::new(&format!("(?s)^.*{end}")).expect("a valid expression"))
});

/// The first word of the credential in an `Authorization` header, to complete one that a cut split.
const SCHEMES: [&str; 12] = [
    "apikey",
    "aws4-hmac-sha256",
    "basic",
    "bearer",
    "digest",
    "dpop",
    "hawk",
    "negotiate",
    "ntlm",
    "oauth",
    "signature",
    "token",
];

/// The bytes before a cut that may announce a value: a name, its separator and a scheme.
const NEAR_VALUE: usize = 256;

/// Whether a secret may go on after the first word that follows a cut. The redaction judges the
/// piece before the cut with each ending that the text left out may have had.
fn open(before: &str, after: &str) -> bool {
    let hidden = |text: String| redact(&text).ends_with(MARK);
    // With two more words, a value that had not ended takes them.
    if hidden(format!("{before} x x")) {
        return true;
    }
    let line = before.rsplit('\n').next().unwrap_or_default();
    let line = &line[line.ceil_char_boundary(line.len().saturating_sub(NEAR_VALUE))..];
    let clean = redact(line);
    let value = clean.trim_end_matches(['"', '\'', '`', '\\']);
    let closed = value.len() < clean.len() && value.ends_with(MARK);
    // The value had not started: it comes next, with a quote or without one.
    if !closed && hidden(format!("{line}\" x x")) || hidden(format!("{line} x1x1x1x1x1x1x1x1")) {
        return true;
    }
    let ends = |start: &str| {
        let at = line.len().checked_sub(start.len());
        let end = at.and_then(|at| line.get(at..));
        // One letter is not enough to turn a whole value into the start of a scheme.
        end.is_some_and(|end| end.eq_ignore_ascii_case(start))
            && (start.len() > 1 || !clean.ends_with(MARK))
    };
    // With no digit, so that the word has to be in a header.
    let split = |scheme: &str| {
        let mut halves = (1..scheme.len()).map(|at| scheme.split_at(at));
        halves.any(|(start, rest)| ends(start) && hidden(format!("{line}{rest} xxxxxxxx")))
    };
    if SCHEMES.into_iter().any(split) {
        return true;
    }
    // A name or a scheme may also go on right after the cut.
    let next = after.split('\n').next().unwrap_or_default();
    // The first word goes after the redaction, so that a value that is whole there has both quotes.
    let clean = redact(next);
    let rest = clean.trim_start_matches(|c: char| !c.is_whitespace());
    !redact(&format!("{line}{next}")).ends_with(rest)
}

/// The text without secrets and without the words that touch a cut: half of a secret has no known
/// shape. A private key that lost its first or its last line goes up to the cut, and a secret that
/// may go on after its words takes the rest of the first line after the cut.
fn whole_words(text: &str) -> String {
    let pieces = pieces(text);
    // With no cut, `MemoryEvent::clean` does all the work.
    if pieces.len() == 1 {
        return text.to_owned();
    }
    let word = |c: char| !c.is_whitespace();
    // A word that goes with a secret in it leaves the mark of the secret.
    let left = |word: &str| if word.contains(MARK) { MARK } else { "" };
    let mut goes_on = false;
    let clean = pieces.iter().enumerate().map(|(at, piece)| {
        if at % 2 == 1 {
            return (*piece).to_owned();
        }
        let is_cut = [at > 0, at + 1 < pieces.len()];
        let gone = goes_on;
        goes_on = is_cut[1] && (gone && !piece.contains('\n') || open(piece, pieces[at + 2]));
        // Before the words go, because one of them may be part of the first line of a key.
        let mut piece = redact(piece).into_owned();
        if is_cut[0] {
            let rest = if gone {
                piece.trim_start_matches(|c| c != '\n')
            } else {
                piece.trim_start_matches(word)
            };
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
    let folder = folder.trim_end_matches('/');
    let drive = DRIVE.captures(folder);
    let letter = drive.and_then(|drive| drive.get(1).or(drive.get(2)));
    let paths = if let Some(letter) = letter {
        let rest = folder[letter.end()..].trim_start_matches(':');
        let letter = letter.as_str();
        let mounted = MOUNTS.map(|mount| format!("{mount}/{letter}{rest}"));
        iter::once(format!("{letter}:{rest}"))
            .chain(mounted)
            .collect()
    } else {
        vec![folder.to_owned()]
    };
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
    use rusqlite::{Connection, params};
    use std::cell::Cell;

    thread_local! {
        /// How many paths `join` built in this test.
        pub(super) static JOINED: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn the_paths_of_a_file_are_built_only_while_the_event_stays() {
        let folder = format!("/dev{}", "/d".repeat(200));
        let list = format!("work_folders = ['/corp', '{folder}/secret', '/dev/hidden']");
        let policy = DEFAULT_POLICY
            .replace("enabled = false", "enabled = true")
            .replace("work_folders = []", &list)
            .replace("capture_folders = []", "capture_folders = ['/dev']")
            .replace("directory = \"\"", "directory = '/backup'");
        let rules = Rules::from_toml(&policy).unwrap();
        let source = Connection::open_in_memory().unwrap();
        let built = |folder: &str, file: &str| {
            let sql = "SELECT zeroblob(16) AS id, zeroblob(16) AS session, 'codex' AS agent_kind,
                0 AS created_at, ?1 AS cwd, NULL AS repo_path, ?2 AS file,
                'post-tool-use' AS kind, '' AS title, '' AS body";
            JOINED.set(0);
            let record = |row: &Row<'_>| Ok(rules.record(row).err());
            let reason = source.query_row(sql, params![folder, file], record);
            (reason.unwrap(), JOINED.get())
        };
        let work = Some(LeftOut::WorkFolder);
        // Refused before the file, by the first path, by the one from `/dev`, and never.
        assert_eq!(built(&folder.replace("/dev", "/corp"), "a.rs"), (work, 0));
        assert_eq!(built(&folder, "secret/a.rs"), (work, 1));
        assert_eq!(built(&folder, "hidden/a.rs"), (work, 201));
        assert_eq!(built(&folder, "a.rs"), (None, 202));
        // The absolute path is refused as it is.
        assert_eq!(built("D:/dev", "/corp/a.rs").1, 0);
    }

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
        // An escape may hide the letter, and its first backslash may be a separator.
        assert_eq!(lines("see \\u0061", ""), 2);
        assert_eq!(lines("see \\\\u0061", ""), 2);
        assert_eq!(lines("see \\u005cu0061", ""), 2);
        assert_eq!(lines("", "\\u0061"), 3);
        assert_eq!(lines("", "\\\\u0061"), 3);
    }

    #[test]
    fn a_cut_near_a_backslash_gives_little_text_to_the_policy() {
        let path = format!("C:/work/{}", "abcdefghi/".repeat(6));
        let list = format!("work_folders = ['{path}']");
        let policy = DEFAULT_POLICY.replace("work_folders = []", &list);
        let rules = Rules::from_toml(&policy).unwrap();
        let text = "C:\\\\dev\\\\src ".repeat(40);
        let bytes = rules.cut[0].completed(&text, &text).len();
        assert!(bytes <= 64 * 1024, "{bytes}");
    }

    #[test]
    fn only_a_letter_before_the_colon_makes_a_drive() {
        let mounted = |folder| {
            let halves = splits(folder);
            let paths: Vec<_> = halves
                .iter()
                .map(|(start, end)| format!("{start}{end}").to_lowercase())
                .collect();
            MOUNTS.map(|mount| paths.contains(&format!("{mount}/c/work")))
        };
        for folder in [
            "c:/work",
            "C:/work",
            "/c/work",
            "/mnt/c/work",
            "/mnt/host/c/work",
            "/cygdrive/c/work",
        ] {
            assert_eq!(mounted(folder), [true; 3], "{folder}");
        }
        for folder in ["/work/a:b", "/a:/work", "/work/c:"] {
            assert_eq!(
                splits(folder).len(),
                2 * (folder.trim_end_matches('/').len() - 1),
                "{folder}"
            );
        }
    }
}
