//! Deletes records.

use std::ffi::OsString;

use ads_memory::delete::Selection;
use serde_json::json;

use super::{Args, Memory, REFUSED, Report, failure, open};
use crate::hook::Setup;
use crate::spool;

const USAGE: &str = "delete (--session <id> | --folder <path> | --from <date> --until <date>) \
    [--confirm <code>] [--json]";
const BACKUPS: &str = "Older backup copies still have these events until they rotate out.";

pub fn answer(setup: &Setup<'_>, args: &[OsString], now_ms: i64) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    let selection = selection(&args)?;
    let mut memory = open(setup)?;
    args.read("--folder", |folder| memory.store.project_key(folder))?;
    // An event stored after the deletion would bring back what the owner deleted.
    let dropped = store_waiting(&mut memory);
    if spool::pending(&memory.home) != Some(0) {
        let reason = "events still wait to be stored, so nothing was deleted; try again";
        return Err(failure(REFUSED, reason));
    }
    let (mut text, mut fields) = if let Some(code) = args.get("--confirm") {
        let deleted = memory.store.delete(&selection, &code, now_ms)?;
        let (events, emptied) = (deleted.events, deleted.log_truncated);
        let mut text = format!("{events} events deleted.\n{BACKUPS}");
        if !emptied {
            text += "\nAnother program holds the log of the store: their encrypted bytes may stay \
                in it until that program closes the store.";
        }
        let fields = json!({ "deleted": true, "events": events, "log_emptied": emptied });
        (text, fields)
    } else {
        let preview = memory.store.preview(&selection)?;
        let (events, code) = (preview.events, preview.code);
        let text = format!(
            "{events} events would be deleted. Nothing was deleted yet.\n\
             To delete exactly these, repeat the command with --confirm {code}\n{BACKUPS}"
        );
        (
            text,
            json!({ "deleted": false, "events": events, "code": code }),
        )
    };
    if dropped > 0 {
        text += &format!("\n{dropped} waiting events were dropped: the policy refuses them now.");
    }
    fields["waiting_dropped"] = dropped.into();
    fields["notice"] = BACKUPS.into();
    Ok(args.done(text, fields))
}

/// Stores the waiting events, a few at a time, while their number falls. Returns how many the
/// policy of now dropped.
fn store_waiting(memory: &mut Memory) -> usize {
    let (mut dropped, mut before) = (0, usize::MAX);
    while let Some(left) = spool::pending(&memory.home).filter(|left| (1..before).contains(left)) {
        before = left;
        dropped += spool::drain(&memory.home, &memory.key, &memory.policy, &mut memory.store);
    }
    dropped
}

/// Exactly one of a session, a folder and a whole period.
fn selection(args: &Args) -> Result<Selection, Report> {
    let filter = args.filter()?;
    let period = (filter.from_ms, filter.until_ms);
    match (filter.session, args.get("--folder"), period) {
        (Some(session), None, (None, None)) => Ok(Selection::Session(session)),
        (None, Some(folder), (None, None)) => Ok(Selection::Folder(folder)),
        (None, None, (Some(from_ms), Some(until_ms))) if from_ms < until_ms => {
            Ok(Selection::Period { from_ms, until_ms })
        }
        _ => Err(args.bad("give one session, one folder or one period")),
    }
}
