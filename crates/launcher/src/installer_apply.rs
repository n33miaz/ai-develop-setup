//! `--installer-apply`: runs the installer plan steps that need no backup, in plan order,
//! resuming from the installation journal.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

pub(crate) use crate::journal::Outcome;
use crate::{
    first_run::{self, Ensured},
    installer_config::InstallerConfig,
    journal,
    plan::UserEnv,
    shortcuts::ShortcutPlan,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StepResult {
    pub(crate) id: String,
    pub(crate) outcome: Outcome,
    pub(crate) detail: Option<String>,
}

pub(crate) trait Runner {
    /// `Err` is the reason the step failed.
    fn run(&mut self, step: &Step) -> Result<Outcome, String>;

    /// Whether what a completed step left behind is still in place. Changes nothing.
    fn still_valid(&mut self, step: &Step) -> bool;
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

/// The steps the journal in `root` records as completed; none before the folder or the file
/// exists. A journal that cannot be trusted, or that completed a step outside `steps`, is an
/// error. Creates and changes nothing.
fn recorded_progress(
    root: &Path,
    file: &str,
    steps: &[Step],
    shortcuts: &ShortcutPlan,
) -> Result<Vec<String>, String> {
    let completed = match journal::open(root) {
        Ok(dir) => journal::completed(&dir, file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
    .map_err(|error| {
        format!("installation progress cannot be read, nothing was changed: {error}")
    })?;
    if let Some(unknown) = completed.iter().find(|done| {
        steps.iter().all(|step| step.id != **done)
            && shortcuts
                .shortcuts
                .iter()
                .all(|link| link.step_id() != **done)
    }) {
        return Err(format!(
            "installation journal {} belongs to another plan: it completed step {unknown:?}, \
             which this plan does not have; nothing was changed: move the file elsewhere to run \
             every step again",
            root.join(file).display()
        ));
    }
    Ok(completed)
}

/// Runs the steps in order and stops at the first failure. Steps that need a backup are skipped
/// and reported. A step in `completed` that is still valid is reported as already done, without
/// running it or adding to the journal. Every other result goes to the journal before the next
/// step starts.
pub(crate) fn apply(
    steps: &[Step],
    completed: &[String],
    runner: &mut dyn Runner,
    journal: &mut dyn Journal,
) -> Result<Vec<StepResult>, Failure> {
    let ids: Vec<&str> = steps.iter().map(|step| step.id.as_str()).collect();
    let pending = journal::remaining(&ids, completed);
    let mut results = Vec::new();
    for step in steps {
        if !step.needs_backup() && !pending.contains(&step.id.as_str()) && runner.still_valid(step)
        {
            results.push(StepResult {
                id: step.id.clone(),
                outcome: Outcome::AlreadyDone,
                detail: None,
            });
            continue;
        }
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

    fn still_valid(&mut self, step: &Step) -> bool {
        match &step.kind {
            StepKind::PrivateFolder(path) => first_run::is_private_folder(path),
            StepKind::OrganizeFiles => false,
        }
    }
}

/// The installation journal (`journal`) in the install folder, which the first step creates.
pub(crate) struct FileJournal {
    pub(crate) folder: PathBuf,
    pub(crate) file: String,
}

impl Journal for FileJournal {
    fn record(&mut self, result: &StepResult) -> io::Result<()> {
        let dir = journal::open(&self.folder)?;
        journal::append(
            &dir,
            &self.file,
            &result.id,
            result.outcome,
            result.detail.as_deref(),
        )
    }
}

/// Entry point of the command. Returns the printable report lines.
pub(crate) fn run_command(consent: bool, env: UserEnv) -> Result<Vec<String>, String> {
    require_consent(consent)?;
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let root = install_root(&config, env.local_app_data)
        .ok_or("LOCALAPPDATA must be set to an absolute path")?;
    #[cfg(windows)]
    let shortcuts = crate::plan::configured_shortcuts(root.clone(), env.app_data, env.user_profile)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    #[cfg(not(windows))]
    let shortcuts = ShortcutPlan::default();
    let steps = plan(&config, &root);
    let completed = recorded_progress(&root, &config.apply_journal_file, &steps, &shortcuts)?;
    let mut journal = FileJournal {
        folder: root,
        file: config.apply_journal_file.clone(),
    };
    let report = |results: &[StepResult]| -> Vec<String> {
        results
            .iter()
            .map(|result| format!("{}: {}", result.id, result.outcome.label()))
            .collect()
    };
    match apply(&steps, &completed, &mut FolderRunner, &mut journal) {
        Ok(results) => {
            let mut lines = report(&results);
            #[cfg(windows)]
            for link in &shortcuts.shortcuts {
                let id = link.step_id();
                let outcome = journal::open(&journal.folder)
                    .map_err(crate::shortcuts::win::StepError::Journal)
                    .and_then(|dir| crate::shortcuts::win::apply(link, &dir, &journal.file));
                match outcome {
                    Ok(outcome) => lines.push(format!("{id}: {}", outcome.label())),
                    Err(crate::shortcuts::win::StepError::Journal(error)) => {
                        lines.push(format!("progress journal not written: {error}"));
                        return Err(lines.join("\n"));
                    }
                    Err(crate::shortcuts::win::StepError::JournalAfterDone(error)) => {
                        lines.push(format!("{id}: {}", Outcome::Done.label()));
                        lines.push(format!("progress journal not written: {error}"));
                        return Err(lines.join("\n"));
                    }
                    Err(crate::shortcuts::win::StepError::Step { reason, journal }) => {
                        lines.push(format!("{id}: {}", Outcome::Failed.label()));
                        let mut message = format!("step {id} failed: {reason}");
                        if let Some(error) = journal {
                            message = format!("{message}; progress journal not written: {error}");
                        }
                        lines.push(message);
                        return Err(lines.join("\n"));
                    }
                }
            }
            Ok(lines)
        }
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
