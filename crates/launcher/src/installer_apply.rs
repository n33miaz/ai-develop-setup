//! `--installer-apply`: runs the installer plan steps that need no backup, in plan order.

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{
    first_run::{self, Ensured},
    installer_config::InstallerConfig,
};

pub(crate) const CONSENT_FLAG: &str = "--consent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepKind {
    /// A private folder for the current user. Never changes a folder that exists.
    PrivateFolder(PathBuf),
    /// Moves user files. Needs a backup first, so this command never runs it.
    OrganizeFiles,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) id: String,
    pub(crate) kind: StepKind,
}

impl Step {
    fn needs_backup(&self) -> bool {
        matches!(self.kind, StepKind::OrganizeFiles)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Done,
    AlreadyDone,
    SkippedNeedsBackup,
    Failed,
}

impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::AlreadyDone => "already_done",
            Self::SkippedNeedsBackup => "skipped_needs_backup",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StepResult {
    pub(crate) id: String,
    pub(crate) outcome: Outcome,
    pub(crate) detail: Option<String>,
}

pub(crate) trait Runner {
    /// `Err` is the reason the step failed.
    fn run(&mut self, step: &Step) -> Result<Outcome, String>;
}

pub(crate) trait Journal {
    fn record(&mut self, result: &StepResult) -> io::Result<()>;
}

/// The plan in execution order: the install folder, each configured folder, then the optional
/// file organization, which `apply` skips.
pub(crate) fn plan(config: &InstallerConfig, root: &Path) -> Vec<Step> {
    let mut steps = vec![Step {
        id: "install_folder".into(),
        kind: StepKind::PrivateFolder(root.to_path_buf()),
    }];
    steps.extend(config.apply_folders.iter().map(|folder| Step {
        id: format!("folder:{folder}"),
        kind: StepKind::PrivateFolder(root.join(folder)),
    }));
    if config.file_organization_enabled {
        steps.push(Step {
            id: "organize_files".into(),
            kind: StepKind::OrganizeFiles,
        });
    }
    steps
}

/// Where the installation lives: the configured folder under the per-user data folder.
pub(crate) fn install_root(
    config: &InstallerConfig,
    local_app_data: Option<OsString>,
) -> Option<PathBuf> {
    let base = PathBuf::from(local_app_data.filter(|value| !value.is_empty())?);
    base.is_absolute()
        .then(|| base.join(&config.install_dir_relative))
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) results: Vec<StepResult>,
    pub(crate) reason: String,
}

/// Consent must be given explicitly; without it nothing is read or created.
pub(crate) fn require_consent(consent: bool) -> Result<(), String> {
    if consent {
        Ok(())
    } else {
        Err(format!(
            "--installer-apply changes this computer and needs explicit consent: pass {CONSENT_FLAG}"
        ))
    }
}

/// Runs the steps in order and stops at the first failure. Steps that need a backup are skipped
/// and reported. Each result goes to the journal before the next step starts.
pub(crate) fn apply(
    steps: &[Step],
    runner: &mut dyn Runner,
    journal: &mut dyn Journal,
) -> Result<Vec<StepResult>, Failure> {
    let mut results = Vec::new();
    for step in steps {
        let result = if step.needs_backup() {
            StepResult {
                id: step.id.clone(),
                outcome: Outcome::SkippedNeedsBackup,
                detail: None,
            }
        } else {
            match runner.run(step) {
                Ok(outcome) => StepResult {
                    id: step.id.clone(),
                    outcome,
                    detail: None,
                },
                Err(reason) => StepResult {
                    id: step.id.clone(),
                    outcome: Outcome::Failed,
                    detail: Some(reason),
                },
            }
        };
        let recorded = journal.record(&result);
        let failed = result.outcome == Outcome::Failed;
        let mut reason = result
            .detail
            .as_ref()
            .map(|detail| format!("step {} failed: {detail}", result.id));
        results.push(result);
        if let Err(error) = recorded {
            let note = format!("progress journal not written: {error}");
            reason = Some(reason.map_or(note.clone(), |reason| format!("{reason}; {note}")));
        }
        if failed || reason.is_some() {
            return Err(Failure {
                results,
                reason: reason.unwrap_or_default(),
            });
        }
    }
    Ok(results)
}

pub(crate) struct FolderRunner;

impl Runner for FolderRunner {
    fn run(&mut self, step: &Step) -> Result<Outcome, String> {
        match &step.kind {
            StepKind::PrivateFolder(path) => {
                first_run::ensure_folder(path).map(|ensured| match ensured {
                    Ensured::Created => Outcome::Done,
                    Ensured::AlreadyPresent => Outcome::AlreadyDone,
                })
            }
            StepKind::OrganizeFiles => Err("step needs a backup".into()),
        }
    }
}

/// Append-only journal: one JSON object per line, inside the install folder.
pub(crate) struct FileJournal(pub(crate) PathBuf);

impl Journal for FileJournal {
    fn record(&mut self, result: &StepResult) -> io::Result<()> {
        if fs::symlink_metadata(&self.0).is_ok_and(|meta| !meta.is_file()) {
            return Err(io::Error::other("journal path is not a regular file"));
        }
        let line = serde_json::json!({
            "step": result.id,
            "outcome": result.outcome.label(),
            "detail": result.detail,
        });
        let mut file = OpenOptions::new().create(true).append(true).open(&self.0)?;
        writeln!(file, "{line}")?;
        file.sync_all()
    }
}

/// Entry point of the command. Returns the printable report lines.
pub(crate) fn run_command(
    consent: bool,
    local_app_data: Option<OsString>,
) -> Result<Vec<String>, String> {
    require_consent(consent)?;
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let root = install_root(&config, local_app_data)
        .ok_or("LOCALAPPDATA must be set to an absolute path")?;
    let steps = plan(&config, &root);
    let mut journal = FileJournal(root.join(&config.apply_journal_file));
    let report = |results: &[StepResult]| -> Vec<String> {
        results
            .iter()
            .map(|result| format!("{}: {}", result.id, result.outcome.label()))
            .collect()
    };
    match apply(&steps, &mut FolderRunner, &mut journal) {
        Ok(results) => Ok(report(&results)),
        Err(failure) => {
            let mut lines = report(&failure.results);
            lines.push(failure.reason);
            Err(lines.join("\n"))
        }
    }
}

#[cfg(test)]
#[path = "installer_apply_tests.rs"]
mod tests;
