//! Removes records past the retention limits.

use std::ffi::OsString;

use ads_memory::prune::Pruning;
use ads_memory::store::MemoryError;
use serde_json::{Value, json};

use super::{Args, Memory, Report, open};
use crate::hook::Setup;

const USAGE: &str = "prune [--confirm <code>] [--reclaim] [--json]";
const BACKUPS: &str = "Older backup copies still have these records until they rotate out.";

pub fn answer(setup: &Setup<'_>, args: &[OsString], now_ms: i64) -> Result<Report, Report> {
    let (args, reclaim) = parse(args)?;
    let confirm = args.get("--confirm");
    if reclaim && confirm.is_none() {
        return Err(args.bad("--reclaim needs --confirm"));
    }
    let mut memory = open(setup)?;
    let found = memory.store.preview_prune(&memory.policy, now_ms)?;
    let (text, fields) = match confirm {
        None => counted(&found),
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

fn counted(found: &Pruning) -> (String, Value) {
    let empty = found.observations + found.imported + found.tombstones == 0;
    let (code, notice) = (&found.code, BACKUPS);
    let text = if empty {
        "Nothing is past its limit, so nothing was removed.".to_owned()
    } else {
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
        "notice": (!empty).then_some(notice),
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
    let mut text = format!("Removed: {}.\n{BACKUPS}", describe(found));
    let mut reclaimed = None;
    if reclaim {
        let rewritten = memory.store.reclaim_space();
        reclaimed = Some(matches!(rewritten, Ok(true)));
        emptied = match rewritten {
            Ok(emptied) => emptied,
            Err(_) => memory.store.truncate_log().unwrap_or(false),
        };
        text += match rewritten {
            Ok(true) => "\nThe space was given back to the disk.",
            Ok(false) => {
                "\nThe space is not given back to the disk while another program uses the store."
            }
            Err(_) => {
                "\nThe space could not be given back to the disk: the file keeps its size, and \
                 new events use that space. The next removal with --reclaim tries again."
            }
        };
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
        "space_reclaimed": reclaimed,
        "notice": BACKUPS,
    });
    Ok((text, fields))
}
