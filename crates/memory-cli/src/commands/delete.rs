//! Deletes records.

use std::ffi::OsString;

use ads_memory::delete::Selection;
use serde_json::{Value, json};

use super::{Args, DONE, Memory, REFUSED, Report, failure, open};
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
    let waiting = spool::pending(&memory.home);
    let confirm = args.get("--confirm");
    let applied = apply(&mut memory, &selection, confirm.as_deref(), waiting, now_ms);
    let (code, mut text, mut fields) = match applied {
        Ok((text, fields)) => (DONE, text, fields),
        Err(Report { code, text }) => (code, text.clone(), json!({ "error": text })),
    };
    if dropped > 0 {
        text += &format!(
            "\n{dropped} waiting events were dropped: the policy refuses them now, or they cannot \
             be read."
        );
    }
    fields["waiting_dropped"] = dropped.into();
    let report = args.done(text, fields, waiting);
    // An object goes to the standard output also when it tells of a refusal.
    if code == DONE || args.json {
        Ok(Report { code, ..report })
    } else {
        Err(Report { code, ..report })
    }
}

fn apply(
    memory: &mut Memory,
    selection: &Selection,
    confirm: Option<&str>,
    waiting: Option<usize>,
    now_ms: i64,
) -> Result<(String, Value), Report> {
    if waiting != Some(0) && memory.policy.recorder_enabled() {
        let reason = "not all waiting events could be stored, so no stored event was deleted";
        let advice = match spool::blocked(&memory.home) {
            None => "try again".to_owned(),
            Some(folder) => format!(
                "the folder {} or something in it is not a private file of your account and can \
                 never be opened: look at it, correct or remove it, and repeat",
                folder.display()
            ),
        };
        return Err(failure(REFUSED, format!("{reason}; {advice}")));
    }
    let Some(code) = confirm else {
        let preview = memory.store.preview(selection)?;
        let (events, code) = (preview.events, preview.code);
        let text = format!(
            "{events} events would be deleted. Nothing was deleted yet.\n\
             To delete exactly these, repeat the command with --confirm {code}\n{BACKUPS}"
        );
        let fields = json!({ "deleted": false, "events": events, "code": code, "notice": BACKUPS });
        return Ok((text, fields));
    };
    if waiting != Some(0) {
        let reason = "the recorder is off, and a waiting event of this selection would come back \
            when it is on again, so nothing was deleted; turn the recorder on and repeat";
        return Err(failure(REFUSED, reason));
    }
    let deleted = memory.store.delete(selection, code, now_ms)?;
    let (events, emptied) = (deleted.events, deleted.log_truncated);
    let mut text = format!("{events} events deleted.\n{BACKUPS}");
    if !emptied {
        text += "\nAnother program holds the log of the store: their encrypted bytes may stay in \
            it until that program closes the store.";
    }
    let fields =
        json!({ "deleted": true, "events": events, "log_emptied": emptied, "notice": BACKUPS });
    Ok((text, fields))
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
