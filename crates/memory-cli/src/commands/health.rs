//! Runs the health check.

use std::ffi::OsString;

use ads_core::memory_layers::{Breach, Retention, StoreCounts, exit_code};
use ads_private_dir::ControlDir;
use serde_json::{Map, json};

use super::{Args, DONE, FAILED, REFUSED, Report, failure, open, waiting_note};
use crate::hook::{Setup, policy, store_path};
use crate::spool;

const USAGE: &str = "health [--json]";

pub fn answer(setup: &Setup<'_>, args: &[OsString], now_ms: i64) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    refuse_to_create(setup)?;
    let memory = open(setup)?;
    // The program has no log files today.
    let found = memory.store.health(&memory.policy, None, now_ms);
    // As a `Report`, some errors end with 1, which here says that a limit is crossed.
    let (counts, breaches) = found.map_err(|error| failure(FAILED, error))?;
    let copies = memory.policy.backup_directory().map(|_| counts.backups);

    let mut text = format!(
        "Store: {} bytes\nEvents past their limit: {}\n\
         Log files: not counted, because the program has none\n",
        counts.store_bytes, counts.observations_older_than_limit
    );
    text += &match copies {
        Some(copies) => format!("Backup copies: {copies}"),
        None => "Backup copies: not counted, because no backup folder is configured".to_owned(),
    };
    if breaches.is_empty() {
        text += "\nNo limit is crossed.";
    }
    let mut crossed = Vec::new();
    for breach in &breaches {
        let (name, count, unit, limits) = describe(*breach, &counts, &memory.policy.retention);
        let shown: Vec<_> = limits.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        text += &format!(
            "\nLimit crossed: {name}: {count} {unit}, with {}",
            shown.join(" and ")
        );
        let limit: Map<_, _> = limits
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).into()))
            .collect();
        crossed.push(json!({ "name": name, "count": count, "limit": limit }));
    }
    let fields = json!({
        "store_bytes": counts.store_bytes,
        "observations_older_than_limit": counts.observations_older_than_limit,
        "log_files_older_than_limit": null,
        "backups": copies,
        "breaches": crossed,
    });
    let code = if exit_code(&breaches) == 0 {
        DONE
    } else {
        REFUSED
    };
    let report = args.done(text, fields, memory.waiting);
    Ok(Report { code, ..report })
}

/// `open` creates the store that waiting events need, and a check must change nothing. What
/// cannot be read here is left for `open` to report.
fn refuse_to_create(setup: &Setup<'_>) -> Result<(), Report> {
    let Ok(home) = ControlDir::open_user_owned(setup.home, false) else {
        return Ok(());
    };
    let Ok(policy) = policy(&home, toml::Table::new()) else {
        return Ok(());
    };
    match store_path(&policy, &home).try_exists() {
        Ok(false) => {
            let note = waiting_note(spool::pending(&home));
            Err(failure(FAILED, format!("nothing is recorded yet{note}")))
        }
        _ => Ok(()),
    }
}

/// The name, the count with its unit, and the keys of `[retention]` that set the limit.
fn describe(
    breach: Breach,
    counts: &StoreCounts,
    retention: &Retention,
) -> (&'static str, u64, &'static str, Vec<(&'static str, u64)>) {
    match breach {
        Breach::StoreTooLarge => (
            "StoreTooLarge",
            counts.store_bytes,
            "bytes",
            vec![("max_store_gib", retention.max_store_gib)],
        ),
        Breach::StaleObservations => (
            "StaleObservations",
            counts.observations_older_than_limit,
            "events",
            vec![
                ("observation_days", retention.observation_days.into()),
                ("imported_days", retention.imported_days.into()),
            ],
        ),
        Breach::StaleLogs => (
            "StaleLogs",
            counts.log_files_older_than_limit,
            "log files",
            vec![("log_days", retention.log_days.into())],
        ),
        Breach::TooManyBackups => (
            "TooManyBackups",
            counts.backups.into(),
            "copies",
            vec![("backups_kept", retention.backups_kept.into())],
        ),
    }
}
