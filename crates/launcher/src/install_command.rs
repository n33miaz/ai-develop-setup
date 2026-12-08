//! `--install --package <dir>`: one consent, then the verified package apply, the first-run
//! plan and a summary, in that order. It only composes existing steps and writes nothing itself;
//! a failed step stops the command and a new run resumes from the installation journal.

use std::{
    io::{BufRead, Write},
    path::PathBuf,
};

use crate::{
    first_run::{self, FolderState},
    installer_apply::{self, PackageRequest},
    installer_config::InstallerConfig,
    plan::UserEnv,
};

pub(crate) const FLAG: &str = "--install";

fn affirmative(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks once. Anything but an explicit yes, including a closed input, refuses.
fn ask_consent(
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    root: &std::path::Path,
) -> Result<(), String> {
    let question = format!(
        "This installs the checked package under {} and creates the private folders and shortcuts \
         of the installer. Nothing outside the product folders is changed. Continue? [y/N] ",
        root.display()
    );
    output
        .write_all(question.as_bytes())
        .and_then(|()| output.flush())
        .map_err(|error| format!("consent prompt not shown, nothing was changed: {error}"))?;
    let mut answer = String::new();
    input
        .read_line(&mut answer)
        .map_err(|error| format!("consent not read, nothing was changed: {error}"))?;
    if affirmative(&answer) {
        Ok(())
    } else {
        Err("consent not given, nothing was changed".into())
    }
}

/// The read-only first-run plan over the installer folders, as summary lines.
fn first_run_lines(config: &InstallerConfig, root: &std::path::Path) -> Vec<String> {
    let mut folders: Vec<PathBuf> = vec![root.to_path_buf()];
    folders.extend(config.apply_folders.iter().map(|folder| root.join(folder)));
    let plan = first_run::plan(&folders, &[]);
    let mut lines = Vec::new();
    for folder in &plan.folders {
        let state = match &folder.state {
            FolderState::Present => "present".to_owned(),
            FolderState::Missing => "missing".to_owned(),
            FolderState::Unusable(reason) => format!("unusable ({reason})"),
        };
        lines.push(format!("first_run: {}: {state}", folder.path.display()));
    }
    if !config.first_run_tools.is_empty() {
        lines.push(format!(
            "first_run: tools to check by their own status command: {}",
            config.first_run_tools.join(", ")
        ));
    }
    lines
}

/// Runs the command and returns the lines to print. `Err` carries what was done before the stop
/// and the reason; running again resumes after the last step the journal recorded.
pub(crate) fn run(
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    env: UserEnv,
    package: PackageRequest,
    protected: &[PathBuf],
) -> Result<Vec<String>, String> {
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let root = installer_apply::install_root(&config, env.local_app_data.clone())
        .ok_or("LOCALAPPDATA must be set to an absolute path")?;
    ask_consent(input, output, &root)?;
    let mut lines = installer_apply::run_install(true, false, env, Some(package), protected)?;
    lines.extend(first_run_lines(&config, &root));
    lines.push(format!(
        "summary: installation finished; progress journal: {}",
        root.join(&config.apply_journal_file).display()
    ));
    Ok(lines)
}

#[cfg(test)]
#[path = "install_command_tests.rs"]
mod tests;
