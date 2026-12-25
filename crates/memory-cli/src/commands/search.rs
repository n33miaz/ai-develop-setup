//! Searches the records.

use std::ffi::OsString;

use ads_core::instructions_manifest::is_unsafe_char;
use ads_memory::search::{Cursor, Found, Hit, Query, search};
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Args, Report, open};
use crate::hook::{Setup, policy};

const USAGE: &str = "search <word>... [--session <id>] [--folder <path>] [--tool <name>] \
    [--kind <kind>] [--from <date>] [--until <date>] [--limit <sessions>] \
    [--time-limit-ms <ms>] [--after <place>] [--json]";

pub fn answer(setup: &Setup<'_>, args: &[OsString], _: i64) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    if args.words.is_empty() {
        return Err(args.bad("a word is missing"));
    }
    let mut query = Query::new(&args.words.join(" "));
    query.filter = args.filter()?;
    query.after = args.read("--after", cursor)?;
    let mut over = toml::Table::new();
    for (option, key) in [("--limit", "limit"), ("--time-limit-ms", "time_limit_ms")] {
        if let Some(value) = args.read(option, |text| text.parse::<i64>().ok())? {
            over.insert(key.into(), value.into());
        }
    }

    let memory = open(setup)?;
    query.filter.project = args.read("--folder", |folder| memory.store.project_key(folder))?;
    // The policy checks the options with the ranges of its own keys.
    let over = toml::Table::from_iter([("search".to_owned(), over.into())]);
    let limits = policy(&memory.home, over).map_err(|_| args.bad("a limit is out of range"))?;
    let limits = limits.search;
    let found = search(&memory.store, &limits, &query)?;
    let full = found.sessions.len() >= limits.limit as usize;
    Ok(shown(&args, &found, full, memory.waiting))
}

fn shown(args: &Args, found: &Found, full: bool, waiting: Option<usize>) -> Report {
    let after = found.next.as_ref().map(place);
    let mut text = String::new();
    for hit in &found.sessions {
        let (time, folder) = (show_time(hit.time_ms), folder(hit).unwrap_or_default());
        let (tool, session) = (&hit.tool, &hit.session);
        text += &format!("{time}  {tool}  {session}  {folder}\n    {}\n", hit.excerpt);
    }
    if found.sessions.is_empty() {
        text += "No session found with all the words in one event.\n";
    }
    if let (Some(next), Some(after)) = (&found.next, &after) {
        let reason = if full { "result" } else { "time" };
        text += &format!(
            "\nStopped at the {reason} limit: events before {} were not examined.\n\
             To continue, repeat the search with --after {after}\n",
            show_time(next.time_ms)
        );
        if !full {
            text += "To examine more in one call, use a larger --time-limit-ms.\n";
        }
    }
    let sessions = found.sessions.iter().map(|hit| {
        json!({
            "session": hit.session,
            "time_ms": hit.time_ms,
            "tool": hit.tool,
            "folder": folder(hit),
            "excerpt": hit.excerpt,
        })
    });
    let fields = json!({
        "sessions": sessions.collect::<Vec<_>>(),
        "complete": after.is_none(),
        "after": after,
    });
    args.done(text.trim_end().to_owned(), fields, waiting)
}

fn show_time(time_ms: i64) -> String {
    let time = OffsetDateTime::from_unix_timestamp_nanos(i128::from(time_ms) * 1_000_000);
    let text = time.ok().and_then(|time| time.format(&Rfc3339).ok());
    text.unwrap_or_else(|| format!("{time_ms} ms"))
}

/// The folder as `Hit::folder` asks it to be shown.
fn folder(hit: &Hit) -> Option<String> {
    let folder = hit.folder.as_deref()?;
    Some(folder.replace(|c| c == '\n' || is_unsafe_char(c), " "))
}

/// The cursor as one argument that no shell changes: other bytes are `+` and two digits.
fn place(cursor: &Cursor) -> String {
    let json = serde_json::to_vec(cursor).unwrap_or_default();
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte);
    let written = json.iter().map(|byte| match *byte {
        byte if plain(byte) => char::from(byte).to_string(),
        byte => format!("+{byte:02x}"),
    });
    written.collect()
}

fn cursor(text: &str) -> Option<Cursor> {
    let mut parts = text.split('+');
    let mut json = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let (byte, plain) = part.split_at_checked(2)?;
        json.push(u8::from_str_radix(byte, 16).ok()?);
        json.extend(plain.bytes());
    }
    serde_json::from_slice(&json).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_stopped_by_the_time_names_both_options() {
        let written = r#"{"time_ms":1768464000000,"id":"a:b","sessions":["s-1","s_2"]}"#;
        let next: Cursor = serde_json::from_str(written).unwrap();
        assert!(cursor(&place(&next)) == Some(next.clone()));
        let found = Found {
            sessions: Vec::new(),
            next: Some(next),
            index_ended: false,
        };
        let args = Args::parse(USAGE, &["word".into()]).unwrap();
        let text = shown(&args, &found, false, Some(0)).text;
        for part in ["time limit", "2026-01-15", "--after ", "--time-limit-ms"] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }
}
