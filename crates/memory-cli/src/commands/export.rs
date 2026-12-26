//! Exports records.

use std::ffi::OsString;
use std::path::PathBuf;

use ads_memory::export::{DEFAULT_PAGE_EVENTS, ExportError, export_outside};
use serde_json::json;

use super::{Args, FAILED, REFUSED, Report, failure, open};
use crate::hook::Setup;

const USAGE: &str = "export --to <new file> [--session <id>] [--folder <path>] [--tool <name>] \
    [--kind <kind>] [--from <date>] [--until <date>] [--json]";

pub fn answer(setup: &Setup<'_>, args: &[OsString], _: i64) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    let target = args.read("--to", |path| {
        Some(PathBuf::from(path)).filter(|path| path.is_absolute())
    })?;
    let target = target.ok_or_else(|| args.bad("--to is missing"))?;
    let mut filter = args.filter()?;
    let memory = open(setup)?;
    filter.project = args.read("--folder", |folder| memory.store.project_key(folder))?;
    let page = DEFAULT_PAGE_EVENTS;
    // What is in the private folder belongs to the hook, which may replace or remove it.
    let home = Some(&memory.home);
    let exported = export_outside(&memory.store, &memory.policy, &filter, &target, page, home);
    let exported = exported.map_err(report)?;
    let (events, left_out) = (exported.events, exported.left_out);
    let text = format!(
        "{events} events written, {left_out} left out because of the isolated folders.\n\
         The file is not encrypted: whoever reads it reads the prompts, commands and folders."
    );
    let fields = json!({ "events": events, "left_out": left_out, "encrypted": false });
    Ok(args.done(text, fields, memory.waiting))
}

fn report(error: ExportError) -> Report {
    match error {
        ExportError::Store(error) => error.into(),
        ExportError::FileLeft(_) => failure(FAILED, error),
        ExportError::TargetExists | ExportError::TargetExcluded | ExportError::TargetReserved => {
            failure(REFUSED, error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_left_behind_is_a_failure_and_not_a_refusal() {
        let left = report(ExportError::FileLeft(None));
        assert_eq!(left.code, FAILED);
        assert!(left.text.contains("not encrypted"), "{}", left.text);
        assert_eq!(report(ExportError::TargetExists).code, REFUSED);
        assert_eq!(report(ExportError::TargetExcluded).code, REFUSED);
    }
}
