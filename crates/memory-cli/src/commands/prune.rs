//! Removes records past the retention limits.

use std::ffi::OsString;

use ads_memory::prune::{Pruning, Reclaimed};
use ads_memory::store::MemoryError;
use serde_json::{Value, json};

use super::{Args, Memory, Report, copies, open};
use crate::hook::Setup;

const USAGE: &str = "prune [--confirm <code>] [--reclaim] [--json]";

pub fn answer(setup: &Setup<'_>, args: &[OsString], now_ms: i64) -> Result<Report, Report> {
    let (args, reclaim) = parse(args)?;
    let confirm = args.get("--confirm");
    if reclaim && confirm.is_none() {
        return Err(args.bad("--reclaim needs --confirm"));
    }
    let mut memory = open(setup)?;
    let found = memory.store.preview_prune(&memory.policy, now_ms)?;
    let (text, fields) = match confirm {
        None => counted(&memory, &found),
        Some(code) => remove(&mut memory, &found, &code, reclaim, now_ms)?,
    };
    Ok(args.done(text, fields, memory.waiting))
}

/// `Args` has no option without a value but `--json`, so `--reclaim` is taken out before, except
/// where the code should be: there it is the missing value.
fn parse(args: &[OsString]) -> Result<(Args, bool), Report> {
    let mut rest: Vec<OsString> = Vec::new();
    for arg in args {
        if arg != "--reclaim" || rest.last().is_some_and(|last| last == "--confirm") {
            rest.push(arg.clone());
        }
    }
    let reclaim = rest.len() < args.len();
    Ok((Args::parse(USAGE, &rest)?, reclaim))
}

fn describe(found: &Pruning) -> String {
    format!(
        "{} events recorded here, {} imported events and {} deletion marks",
        found.observations, found.imported, found.tombstones
    )
}

fn counted(memory: &Memory, found: &Pruning) -> (String, Value) {
    let empty = found.observations + found.imported + found.tombstones == 0;
    let code = &found.code;
    let (mut backups, mut told) = (None, None);
    let text = if empty {
        "Nothing is past its limit, so nothing was removed.".to_owned()
    } else {
        let (count, notice) = copies(memory);
        (backups, told) = (count, Some(notice.clone()));
        format!(
            "Past their limits: {}. Nothing was removed yet.\n\
             To remove exactly these, repeat the command with --confirm {code}\n{notice}",
            describe(found)
        )
    };
    let fields = json!({
        "removed": false,
        "observations": found.observations,
        "imported": found.imported,
        "tombstones": found.tombstones,
        "code": (!empty).then_some(code),
        "backups": backups,
        "notice": told,
    });
    (text, fields)
}

fn remove(
    memory: &mut Memory,
    found: &Pruning,
    code: &str,
    reclaim: bool,
    now_ms: i64,
) -> Result<(String, Value), Report> {
    // The code covers every id, so with it the counts are of what is removed.
    if found.code != code {
        return Err(MemoryError::CodeRefused.into());
    }
    let mut emptied = memory.store.prune(&memory.policy, code, now_ms)?;
    // The removal is done: from here on a failure must not look like its failure.
    let (backups, notice) = copies(memory);
    let mut text = format!("Removed: {}.\n{notice}", describe(found));
    let (mut rewritten, mut reclaimed) = (None, None);
    if reclaim {
        let done = memory.store.reclaim_space();
        emptied = done.log_emptied;
        rewritten = Some(done.rewritten.is_ok());
        reclaimed = Some(done.rewritten.is_ok() && emptied);
        text += space(&done);
    }
    if !emptied {
        text += "\nAnother program holds the log of the store: the encrypted bytes of what was \
            removed may stay in it until that program closes the store.";
    }
    let fields = json!({
        "removed": true,
        "observations": found.observations,
        "imported": found.imported,
        "tombstones": found.tombstones,
        "log_emptied": emptied,
        "file_rewritten": rewritten,
        "space_reclaimed": reclaimed,
        "backups": backups,
        "notice": notice,
    });
    Ok((text, fields))
}

fn space(done: &Reclaimed) -> &'static str {
    match (&done.rewritten, done.log_emptied) {
        (Ok(()), true) => "\nThe space was given back to the disk.",
        (Ok(()), false) => {
            "\nThe file was rewritten without the freed space, but keeps its size until the log \
             of the store is emptied."
        }
        (Err(_), _) => {
            "\nThe file could not be rewritten: it keeps its size, and new events use the freed \
             space. The next removal with --reclaim tries again."
        }
    }
}
