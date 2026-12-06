//! `--uninstall`: asks once for consent, runs the journal-driven uninstall apply flow, and
//! formats a readable summary of removed, preserved, and blocked paths.

use std::{
    ffi::OsString,
    io::{BufRead, Write},
    path::{Path, PathBuf},
};

use crate::{
    installer_apply,
    installer_config::InstallerConfig,
    uninstall_apply::{self, Report, Status},
};

pub(crate) const FLAG: &str = "--uninstall";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) lines: Vec<String>,
    pub(crate) has_blocked: bool,
}

fn affirmative(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks once. Anything but an explicit yes, including a closed input, refuses.
fn ask_consent(input: &mut dyn BufRead, output: &mut dyn Write, root: &Path) -> Result<(), String> {
    let question = format!(
        "This removes the recorded installation under {} and preserves user-data folders and \
         unrecorded files. Nothing outside the recorded installation is removed. Continue? [y/N] ",
        root.display()
    );
    output
        .write_all(question.as_bytes())
        .and_then(|()| output.flush())
        .map_err(|error| format!("consent prompt not shown, nothing was removed: {error}"))?;
    let mut answer = String::new();
    input
        .read_line(&mut answer)
        .map_err(|error| format!("consent not read, nothing was removed: {error}"))?;
    if affirmative(&answer) {
        Ok(())
    } else {
        Err("consent not given, nothing was removed".into())
    }
}

fn status_label(status: Status) -> &'static str {
    match status {
        Status::Removed => "removed",
        Status::AlreadyAbsent => "already_absent",
        Status::Preserved => "preserved",
        Status::Blocked => "blocked",
    }
}

fn summarize(report: &Report) -> Vec<String> {
    let mut lines = Vec::new();
    let mut removed = 0usize;
    let mut preserved = 0usize;
    let mut blocked = 0usize;
    let mut already_absent = 0usize;

    for item in &report.items {
        match item.status {
            Status::Removed => removed += 1,
            Status::Preserved => preserved += 1,
            Status::Blocked => blocked += 1,
            Status::AlreadyAbsent => already_absent += 1,
        }
        let detail = match &item.reason {
            Some(reason) => format!("{} ({reason})", item.target),
            None => item.target.clone(),
        };
        lines.push(format!(
            "{}: {}: {detail}",
            status_label(item.status),
            item.id
        ));
    }

    let state = if blocked > 0 {
        "uninstall incomplete"
    } else {
        "uninstall finished"
    };
    let mut counts = format!("{removed} removed, {preserved} preserved, {blocked} blocked");
    if already_absent > 0 {
        counts.push_str(&format!(", {already_absent} already absent"));
    }
    lines.push(format!("summary: {state}; {counts}"));
    lines
}

/// Asks for consent once, runs the safe uninstall flow, and returns the printable summary.
pub(crate) fn run(
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    local_app_data: Option<OsString>,
    protected: &[PathBuf],
) -> Result<Outcome, String> {
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let root = installer_apply::install_root(&config, local_app_data.clone())
        .ok_or_else(|| "LOCALAPPDATA must be set to an absolute path".to_owned())?;
    ask_consent(input, output, &root)?;
    let report = uninstall_apply::run_command(true, local_app_data, protected)?;
    let has_blocked = report.has_blocked();
    let lines = summarize(&report);
    Ok(Outcome { lines, has_blocked })
}

#[cfg(test)]
#[path = "uninstall_command_tests.rs"]
mod tests;
