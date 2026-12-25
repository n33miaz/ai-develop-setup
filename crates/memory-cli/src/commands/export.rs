//! Exports records.

use std::ffi::OsString;
use std::path::PathBuf;

use ads_memory::export::{DEFAULT_PAGE_EVENTS, ExportError, export};
use serde_json::json;

use super::{Args, REFUSED, Report, failure, open};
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
    let exported = export(&memory.store, &memory.policy, &filter, &target, page);
    let exported = exported.map_err(|error| match error {
        ExportError::Store(error) => error.into(),
        refused => failure(REFUSED, refused),
    })?;
    let (events, left_out) = (exported.events, exported.left_out);
    let text = format!(
        "{events} events written, {left_out} left out because of the isolated folders.\n\
         The file is not encrypted: whoever reads it reads the prompts, commands and folders."
    );
    let fields = json!({ "events": events, "left_out": left_out, "encrypted": false });
    Ok(args.done(text, fields))
}
