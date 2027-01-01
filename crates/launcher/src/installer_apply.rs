//! `--installer-apply`: runs the installer plan steps that need no backup, in plan order,
//! resuming from the installation journal. With a package, the package is checked before any
//! step and then installed into its version folder.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use ads_contracts::RecordUpdateManifestV1;

pub(crate) use crate::journal::Outcome;
#[cfg(all(windows, test))]
use crate::shortcuts::REPLACING;
use crate::{
    first_run::{self, Ensured, StatusSource, ToolState},
    install::{self, Placed, PointerTarget, ProductRoot},
    installer_config::InstallerConfig,
    journal,
    plan::UserEnv,
    powershell_check::{self, Report as PowershellReport, Status as PowershellStatus},
    shortcuts::ShortcutPlan,
    tool_status,
    verify::{self, PackageLimits},
};

pub(crate) const CONSENT_FLAG: &str = "--consent";
/// One id for every version, so a later version or a run without a package resumes this journal.
pub(crate) const PACKAGE_STEP: &str = "install_package";
/// Places the launcher of the package in the product root; its detail is the digest of the file.
pub(crate) const LAUNCHER_STEP: &str = "root_launcher";
/// Ids of the read-only status queries: `tool_status:<tool>`.
pub(crate) const TOOL_STEP_PREFIX: &str = "tool_status:";
/// Id of the read-only PowerShell readiness check.
pub(crate) const POWERSHELL_STEP: &str = "powershell_check";
/// Where the documented fix for a Store-only PowerShell alias lives.
const POWERSHELL_FIX: &str = "docs/tools.md#codex-no-windows-powershell-da-store-falha-no-sandbox";
pub(crate) const DRY_RUN_FLAG: &str = "--dry-run";

/// Step id prefix of the private folder of one account slot, followed by the slot name.
pub(crate) const PROFILE_STEP_PREFIX: &str = "profile:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepKind {
    /// A private folder for the current user. Never changes a folder that exists.
    PrivateFolder(PathBuf),
    /// Reads the status of one tool through its status command. Changes nothing on disk and
    /// never logs in or out.
    ToolStatus(String),
    /// Checks which `pwsh.exe` the `PATH` resolves to. Reads only `PATH` and the file system and
    /// never fails the install; a Store-only alias is reported as a warning.
    PowershellCheck,
    /// Copies the checked package into the folder of this version and makes it current.
    InstallPackage(String),
    /// Copies the launcher of this installed version to the product root, where the shortcuts
    /// point.
    PlaceLauncher(String),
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

    /// Text for the journal line of a step that ran.
    fn detail(&mut self, _step: &Step) -> Option<String> {
        None
    }
}

pub(crate) trait Journal {
    fn record(&mut self, result: &StepResult) -> io::Result<()>;
}

/// The plan in execution order: the install folder, each configured folder, the profile root and
/// one folder per account slot (only created, never opened), the PowerShell readiness check, the
/// status query of each first-run tool, then the optional file organization, which `apply` skips.
pub(crate) fn plan(config: &InstallerConfig, root: &Path) -> Vec<Step> {
    let mut steps = vec![Step {
        id: "install_folder".into(),
        kind: StepKind::PrivateFolder(root.to_path_buf()),
    }];
    steps.extend(config.apply_folders.iter().map(|folder| Step {
        id: format!("folder:{folder}"),
        kind: StepKind::PrivateFolder(root.join(folder)),
    }));
    let root_id = format!("folder:{}", config.profile_root);
    if steps.iter().all(|step| step.id != root_id) {
        steps.push(Step {
            id: root_id,
            kind: StepKind::PrivateFolder(root.join(&config.profile_root)),
        });
    }
    steps.extend(config.profile_accounts.iter().map(|slot| Step {
        id: format!("{PROFILE_STEP_PREFIX}{slot}"),
        kind: StepKind::PrivateFolder(root.join(&config.profile_root).join(slot)),
    }));
    steps.push(Step {
        id: POWERSHELL_STEP.into(),
        kind: StepKind::PowershellCheck,
    });
    steps.extend(config.first_run_tools.iter().map(|tool| Step {
        id: format!("{TOOL_STEP_PREFIX}{tool}"),
        kind: StepKind::ToolStatus(tool.clone()),
    }));
    if config.file_organization_enabled {
        steps.push(Step {
            id: "organize_files".into(),
            kind: StepKind::OrganizeFiles,
        });
    }
    steps
}

/// Adds the package step after the folders it needs and before any step that needs a backup, and
/// the step of its launcher, when it has one, right after it.
fn with_package(mut steps: Vec<Step>, version: &str, launcher: bool) -> Vec<Step> {
    let at = steps
        .iter()
        .position(Step::needs_backup)
        .unwrap_or(steps.len());
    let package = Step {
        id: PACKAGE_STEP.into(),
        kind: StepKind::InstallPackage(version.into()),
    };
    let launcher = launcher.then(|| Step {
        id: LAUNCHER_STEP.into(),
        kind: StepKind::PlaceLauncher(version.into()),
    });
    steps.splice(at..at, std::iter::once(package).chain(launcher));
    steps
}

pub(crate) fn data_dir(local_app_data: Option<OsString>) -> Option<PathBuf> {
    let base = PathBuf::from(local_app_data.filter(|value| !value.is_empty())?);
    base.is_absolute().then_some(base)
}

/// Where the installation lives: the configured folder under the per-user data folder.
pub(crate) fn install_root(
    config: &InstallerConfig,
    local_app_data: Option<OsString>,
) -> Option<PathBuf> {
    data_dir(local_app_data).map(|base| base.join(&config.install_dir_relative))
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) results: Vec<StepResult>,
    pub(crate) reason: String,
}

pub(crate) fn journal_error_message(error: &io::Error) -> String {
    if error
        .get_ref()
        .is_some_and(|source| source.is::<journal::FileSyncError>())
    {
        format!("progress journal {error}")
    } else {
        format!("progress journal not written: {error}")
    }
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
/// error; a last record cut in the middle of its write counts as not written. Creates and changes
/// nothing.
fn recorded_progress(
    root: &Path,
    file: &str,
    steps: &[Step],
    shortcuts: &ShortcutPlan,
) -> Result<Vec<String>, String> {
    let completed = match journal::open(root) {
        Ok(dir) => journal::resumable_completed(&dir, file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
    .map_err(|error| {
        format!("installation progress cannot be read, nothing was changed: {error}")
    })?;
    if let Some(unknown) = completed.iter().find(|done| {
        *done != PACKAGE_STEP
            && *done != LAUNCHER_STEP
            && steps.iter().all(|step| step.id != **done)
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
                    detail: runner.detail(step),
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
            .filter(|_| failed)
            .map(|detail| format!("step {} failed: {detail}", result.id));
        results.push(result);
        if let Err(error) = recorded {
            let note = journal_error_message(&error);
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

/// Produces the PowerShell readiness report; injected so tests never read the real machine.
pub(crate) type PowershellProbe = Box<dyn Fn() -> PowershellReport>;

/// Runs the folder steps, the PowerShell check and the status queries. The status of a tool comes
/// from the source whose `harness` matches; a tool without a source reports `no_status`. Without
/// `powershell`, the check reads the real `PATH` and `Program Files`.
#[derive(Default)]
pub(crate) struct FolderRunner {
    pub(crate) sources: Vec<Box<dyn StatusSource>>,
    pub(crate) powershell: Option<PowershellProbe>,
    observed: Vec<(String, ToolState, Option<&'static str>)>,
    powershell_status: Option<PowershellStatus>,
    /// Digest of the launcher the package step placed or found in the product root.
    placed: Option<String>,
}

impl Runner for FolderRunner {
    fn run(&mut self, step: &Step) -> Result<Outcome, String> {
        match &step.kind {
            StepKind::PrivateFolder(path) => {
                first_run::ensure_folder(path).map(|ensured| match ensured {
                    Ensured::Created => Outcome::Done,
                    Ensured::AlreadyPresent => Outcome::AlreadyDone,
                })
            }
            StepKind::ToolStatus(tool) => {
                let source = self.sources.iter().find(|source| source.harness() == tool);
                let state = source.map_or(ToolState::NoStatus, |source| {
                    first_run::tool_state(source.as_ref())
                });
                let reason = source
                    .filter(|_| state == ToolState::NoStatus)
                    .and_then(|source| source.unavailable_reason());
                self.observed.push((tool.clone(), state, reason));
                Ok(Outcome::Done)
            }
            StepKind::PowershellCheck => {
                let report = self
                    .powershell
                    .as_ref()
                    .map_or_else(powershell_check::run_command, |probe| probe());
                self.powershell_status = Some(report.status);
                Ok(Outcome::Done)
            }
            StepKind::InstallPackage(_) | StepKind::PlaceLauncher(_) => {
                Err("no package was given".into())
            }
            StepKind::OrganizeFiles => Err("step needs a backup".into()),
        }
    }

    // A recorded query or check leaves nothing on disk to check and is not repeated on resume.
    fn still_valid(&mut self, step: &Step) -> bool {
        match &step.kind {
            StepKind::PrivateFolder(path) => first_run::is_private_folder(path),
            StepKind::ToolStatus(_) | StepKind::PowershellCheck => true,
            StepKind::InstallPackage(_) | StepKind::PlaceLauncher(_) | StepKind::OrganizeFiles => {
                false
            }
        }
    }

    fn detail(&mut self, step: &Step) -> Option<String> {
        if step.kind == StepKind::PowershellCheck {
            return self
                .powershell_status
                .map(|status| status.label().to_owned());
        }
        let StepKind::ToolStatus(tool) = &step.kind else {
            return None;
        };
        let (_, state, reason) = self
            .observed
            .iter()
            .rev()
            .find(|(name, _, _)| name == tool)?;
        Some(match reason {
            Some(reason) => format!("{}:{reason}", state.label()),
            None => state.label().to_owned(),
        })
    }
}

/// A package folder that matched its manifest, and the product root it installs into.
pub(crate) struct CheckedPackage {
    pub(crate) product: ProductRoot,
    pub(crate) manifest: RecordUpdateManifestV1,
    pub(crate) source: PathBuf,
    pub(crate) limits: PackageLimits,
    /// The installation journal of the product root.
    pub(crate) journal: FileJournal,
}

impl CheckedPackage {
    /// The digest the manifest lists for the launcher, when the package has one.
    fn launcher_digest(&self) -> Option<&str> {
        let listed = self.manifest.files.as_slice().iter();
        listed
            .filter(|file| file.path.as_str() == install::LAUNCHER_FILE)
            .map(|file| file.sha256.as_str())
            .next()
    }

    pub(crate) fn install(&self) -> io::Result<()> {
        self.product
            .install_version(self.manifest.build.as_str(), |staging| {
                install::copy_package(&self.manifest, &self.source, staging, self.limits)
            })
    }

    /// Makes `version` current and records it. The journal stays locked from the read of the
    /// version being replaced to that record, so no other activation can come in between.
    fn activate(&self, version: &str) -> Result<Outcome, String> {
        let journal_error = |error| journal_error_message(&error);
        let dir = journal::open(&self.journal.folder).map_err(journal_error)?;
        let mut locked = journal::Locked::open(&dir, &self.journal.file).map_err(journal_error)?;
        record_replaced_version(self, &mut locked)?;
        // Interrupted after the switch but before the journal line: nothing is left to do.
        let installed = self.product.is_installed_current(version);
        let outcome = if installed.map_err(|error| error.to_string())? {
            Outcome::AlreadyDone
        } else {
            self.install().map_err(|error| error.to_string())?;
            Outcome::Done
        };
        locked
            .append_entry(PACKAGE_STEP, outcome, Some(version))
            .map_err(journal_error)?;
        Ok(outcome)
    }
}

/// Runs the folder steps and installs the checked package.
pub(crate) struct PackageRunner(pub(crate) CheckedPackage, pub(crate) FolderRunner);

impl Runner for PackageRunner {
    fn run(&mut self, step: &Step) -> Result<Outcome, String> {
        let package = &self.0;
        match &step.kind {
            StepKind::InstallPackage(version) => package.activate(version),
            StepKind::PlaceLauncher(version) => {
                let placed = package.product.place_launcher(version, true);
                let (outcome, digest) = match placed.map_err(|error| error.to_string())? {
                    Some(Placed::Written(digest)) => (Outcome::Done, digest),
                    Some(Placed::Unchanged(digest) | Placed::Kept(digest)) => {
                        (Outcome::AlreadyDone, digest)
                    }
                    None => return Err("the installed version has no launcher".into()),
                };
                self.1.placed = Some(digest);
                Ok(outcome)
            }
            _ => self.1.run(step),
        }
    }

    fn still_valid(&mut self, step: &Step) -> bool {
        match &step.kind {
            StepKind::InstallPackage(version) => self
                .0
                .product
                .is_installed_current(version)
                .unwrap_or(false),
            StepKind::PlaceLauncher(_) => {
                let found = self.0.product.stable_launcher_digest();
                found.is_ok_and(|found| found.as_deref() == self.0.launcher_digest())
            }
            _ => self.1.still_valid(step),
        }
    }

    // The version is the journal's record of what became current, which a rollback reads back.
    fn detail(&mut self, step: &Step) -> Option<String> {
        match &step.kind {
            StepKind::InstallPackage(version) => Some(version.clone()),
            StepKind::PlaceLauncher(_) => self.1.placed.clone(),
            _ => self.1.detail(step),
        }
    }
}

/// Records `current`, the version the pointer names, unless it is the latest completion already.
/// Called before the pointer moves, so a rollback can return to an activation that stopped before
/// its journal line.
pub(crate) fn record_current(locked: &mut journal::Locked, current: &str) -> io::Result<()> {
    if locked.completed_detail(PACKAGE_STEP).flatten() == Some(current) {
        return Ok(());
    }
    locked.append_entry(PACKAGE_STEP, Outcome::AlreadyDone, Some(current))
}

#[cfg(test)]
thread_local! {
    /// Runs once between reading the version to be replaced and recording it.
    pub(crate) static AFTER_CURRENT_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// `record_current` before a package replaces another version. A version that is missing or
/// damaged is never recorded as active; one that cannot be checked now stops the step.
fn record_replaced_version(
    package: &CheckedPackage,
    locked: &mut journal::Locked,
) -> Result<(), String> {
    let unreadable = |error| format!("current version cannot be checked: {error}");
    let product = &package.product;
    let PointerTarget::Named(current) = product.pointer_target().map_err(unreadable)? else {
        return Ok(());
    };
    if current == package.manifest.build.as_str() {
        return Ok(());
    }
    #[cfg(test)]
    if let Some(hook) = AFTER_CURRENT_READ.take() {
        hook();
    }
    match product.check_activated(&current) {
        Ok(()) => record_current(locked, &current).map_err(|error| journal_error_message(&error)),
        Err(error) if install::is_damaged(&error) => Ok(()),
        Err(error) => Err(unreadable(error)),
    }
}

/// `--package <dir> [--manifest <file>] [--public-key <file>]` of the command.
pub(crate) struct PackageRequest {
    pub(crate) root: PathBuf,
    pub(crate) manifest: Option<PathBuf>,
    pub(crate) limits: PackageLimits,
    pub(crate) trust: verify::Trust,
}

/// Checks the manifest signature and the package without writing anything.
pub(crate) fn check_package(
    config: &InstallerConfig,
    data: &Path,
    request: PackageRequest,
    protected: &[PathBuf],
) -> Result<CheckedPackage, String> {
    let blocked = |reason: String| format!("package blocked, nothing was changed: {reason}");
    let manifest = verify::checked_manifest(
        &request.root,
        request.manifest.as_deref(),
        request.limits,
        &request.trust,
    )
    .map_err(blocked)?;
    let product = install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(data, protected))
    .map_err(|error| format!("installation folder refused, nothing was changed: {error}"))?;
    Ok(CheckedPackage {
        product,
        manifest,
        source: request.root,
        limits: request.limits,
        journal: FileJournal {
            folder: data.join(&config.install_dir_relative),
            file: config.apply_journal_file.clone(),
        },
    })
}

/// The installation journal (`journal`) in the install folder, which the first step creates.
pub(crate) struct FileJournal {
    pub(crate) folder: PathBuf,
    pub(crate) file: String,
}

impl Journal for FileJournal {
    fn record(&mut self, result: &StepResult) -> io::Result<()> {
        // `CheckedPackage::activate` records its own completion under the lock it activates with.
        if result.id == PACKAGE_STEP
            && matches!(result.outcome, Outcome::Done | Outcome::AlreadyDone)
        {
            return Ok(());
        }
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

/// The report lines of the results that ran: one per step, plus a warning after a PowerShell
/// check that found only the Store alias.
fn report_lines(results: &[StepResult]) -> Vec<String> {
    let alias_only = PowershellStatus::StoreAliasOnly.label();
    let mut lines = Vec::new();
    for result in results {
        lines.push(format!("{}: {}", result.id, result.outcome.label()));
        if result.id == POWERSHELL_STEP && result.detail.as_deref() == Some(alias_only) {
            lines.push(format!(
                "warning: {POWERSHELL_STEP}: {} See {POWERSHELL_FIX}.",
                powershell_check::STORE_ALIAS_MESSAGE
            ));
        }
    }
    lines
}

/// The command without a package, with a PowerShell check that reports `ready`.
#[cfg(test)]
pub(crate) fn run_command(consent: bool, env: UserEnv) -> Result<Vec<String>, String> {
    run_install_with(
        consent,
        false,
        env,
        None,
        &[],
        |_| Ok(Vec::new()),
        Some(tests::ready_probe()),
    )
}

/// What a dry run reports for each step: nothing is run, created, queried or journaled.
fn dry_run_lines(
    steps: &[Step],
    completed: &[String],
    shortcuts: &ShortcutPlan,
    runner: &mut dyn Runner,
) -> Vec<String> {
    let ids: Vec<&str> = steps.iter().map(|step| step.id.as_str()).collect();
    let pending = journal::remaining(&ids, completed);
    let mut lines: Vec<String> = steps
        .iter()
        .map(|step| {
            let label = if step.needs_backup() {
                Outcome::SkippedNeedsBackup.label()
            } else if !pending.contains(&step.id.as_str()) && runner.still_valid(step) {
                Outcome::AlreadyDone.label()
            } else {
                "would_run"
            };
            format!("{}: {label}", step.id)
        })
        .collect();
    lines.extend(
        shortcuts
            .shortcuts
            .iter()
            .map(|link| format!("{}: would_run", link.step_id())),
    );
    lines
}

/// Creates or confirms one shortcut. One the installer recorded whose target does not exist is
/// replaced once the planned target does.
#[cfg(windows)]
fn apply_shortcut(
    link: &crate::shortcuts::Shortcut,
    dir: &ads_private_dir::ControlDir,
    file: &str,
) -> Result<Outcome, crate::shortcuts::win::StepError> {
    use crate::shortcuts::win;
    if !points_nowhere(link) {
        return win::apply(link, dir, file);
    }
    let failed =
        |detail: &str| journal::append(dir, file, &link.step_id(), Outcome::Failed, Some(detail));
    let marker = win::replacement_marker(link).map_err(|reason| win::StepError::Step {
        reason,
        journal: None,
    })?;
    failed(&marker).map_err(win::StepError::Journal)?;
    win::remove(link, dir, file).map_err(|reason| win::StepError::Step {
        journal: failed(&win::removal_failure(link, &reason.to_string())).err(),
        reason,
    })?;
    win::apply(link, dir, file)
}

#[cfg(windows)]
fn points_nowhere(link: &crate::shortcuts::Shortcut) -> bool {
    link.target.is_file()
        && crate::doctor::shortcut_target(&link.path)
            .is_some_and(|target| crate::doctor::target_present(&target) == Some(false))
}

/// Whether an update repairs this shortcut: the installer created it, and it points nowhere, is
/// missing because an earlier replacement did not finish, or was created by a run that stopped
/// before recording it.
#[cfg(windows)]
fn needs_repair(
    link: &crate::shortcuts::Shortcut,
    dir: &ads_private_dir::ControlDir,
    file: &str,
) -> io::Result<bool> {
    let step = link.step_id();
    // Every check reads the same journal, under the same lock.
    let journal = journal::Locked::open(dir, file)?;
    if crate::shortcuts::win::awaits_receipt(link, &journal)? {
        return Ok(true);
    }
    if journal.receipts(&step).next().is_none() {
        return Ok(false);
    }
    let unfinished = crate::shortcuts::win::replacing_here(link, &journal)?
        && link.target.is_file()
        && link.is_missing();
    Ok(unfinished || points_nowhere(link))
}

/// What an update adds to an installation made before the launcher had its place in the product
/// root: the missing launcher and the recorded shortcuts whose target does not exist. A launcher
/// already there stays, and a shortcut the user deleted is not created again. Returns one line
/// per change.
pub(crate) fn repair_start(env: UserEnv, protected: &[PathBuf]) -> Result<Vec<String>, String> {
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let data =
        data_dir(env.local_app_data).ok_or("LOCALAPPDATA must be set to an absolute path")?;
    let product = install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data, protected))
    .map_err(|error| error.to_string())?;
    let file = &config.apply_journal_file;
    let version = product
        .current_version()
        .map_err(|error| error.to_string())?
        .ok_or("no version is current")?;
    let placed = product
        .place_launcher(&version, false)
        .map_err(|error| error.to_string())?;
    let mut lines = Vec::new();
    let dir = journal::open(product.path()).map_err(|error| error.to_string())?;
    journal::recover(&dir, file).map_err(|error| journal_error_message(&error))?;
    let record = match placed {
        Some(Placed::Written(digest)) => Some((Outcome::Done, digest)),
        Some(Placed::Unchanged(digest) | Placed::Kept(digest)) => {
            let recorded = journal::completion_details(&dir, file, LAUNCHER_STEP)
                .map_err(|error| error.to_string())?;
            (!recorded.contains(&digest)).then_some((Outcome::AlreadyDone, digest))
        }
        None => None,
    };
    if let Some((outcome, digest)) = record {
        journal::append(&dir, file, LAUNCHER_STEP, outcome, Some(&digest))
            .map_err(|error| journal_error_message(&error))?;
        lines.push(format!("{LAUNCHER_STEP}: {}", outcome.label()));
    }
    #[cfg(windows)]
    {
        let root = product.path().to_owned();
        let shortcuts = crate::plan::configured_shortcuts(root, env.app_data, env.user_profile)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        for link in &shortcuts.shortcuts {
            let id = link.step_id();
            let wanted = needs_repair(link, &dir, file)
                .map_err(|error| format!("step {id} cannot be checked: {error}"))?;
            if wanted {
                let outcome = apply_shortcut(link, &dir, file)
                    .map_err(|error| format!("step {id} failed: {error:?}"))?;
                lines.push(format!("{id}: {}", outcome.label()));
            }
        }
    }
    Ok(lines)
}

/// Entry point of the command. Returns the printable report lines. A package is checked before
/// the journal is read or any step runs; a blocked package changes nothing. Folders in
/// `protected` can neither be nor sit inside the product root. With `dry_run` nothing is
/// written, the journal is only read and consent is not needed.
pub(crate) fn run_install(
    consent: bool,
    dry_run: bool,
    env: UserEnv,
    package: Option<PackageRequest>,
    protected: &[PathBuf],
) -> Result<Vec<String>, String> {
    // Tests never start a real tool; they inject sources through `run_install_with`.
    #[cfg(test)]
    let sources = |_: &InstallerConfig| Ok(Vec::new());
    #[cfg(not(test))]
    let sources = status_sources;
    run_install_with(consent, dry_run, env, package, protected, sources, None)
}

/// The real status commands of the configured tools. Only built when steps will run.
pub(crate) fn status_sources(
    config: &InstallerConfig,
) -> Result<Vec<Box<dyn StatusSource>>, String> {
    tool_status::system_sources(
        &config.first_run_tools,
        std::time::Duration::from_millis(config.tool_status_timeout_ms),
        config.tool_status_max_output_bytes,
    )
}

/// `run_install` with the status sources chosen by the caller.
pub(crate) fn run_install_with(
    consent: bool,
    dry_run: bool,
    env: UserEnv,
    package: Option<PackageRequest>,
    protected: &[PathBuf],
    sources: impl FnOnce(&InstallerConfig) -> Result<Vec<Box<dyn StatusSource>>, String>,
    powershell: Option<PowershellProbe>,
) -> Result<Vec<String>, String> {
    require_consent(consent || dry_run)?;
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let data =
        data_dir(env.local_app_data).ok_or("LOCALAPPDATA must be set to an absolute path")?;
    let root = data.join(&config.install_dir_relative);
    #[cfg(windows)]
    let shortcuts = crate::plan::configured_shortcuts(root.clone(), env.app_data, env.user_profile)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    #[cfg(not(windows))]
    let shortcuts = ShortcutPlan::default();
    let package = package
        .map(|request| check_package(&config, &data, request, protected))
        .transpose()?;
    let mut steps = plan(&config, &root);
    let mut launcher = None;
    if let Some(package) = &package {
        launcher = package.launcher_digest().map(str::to_owned);
        steps = with_package(steps, package.manifest.build.as_str(), launcher.is_some());
    }
    let mut completed = recorded_progress(&root, &config.apply_journal_file, &steps, &shortcuts)?;
    if !dry_run {
        match journal::open(&root) {
            Ok(dir) => journal::recover(&dir, &config.apply_journal_file)
                .map_err(|error| journal_error_message(&error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    let recorded = |step: &str| {
        journal::open(&root)
            .and_then(|dir| journal::resumable_details(&dir, &config.apply_journal_file, step))
            .map_err(|error| {
                format!("installation progress cannot be read, nothing was changed: {error}")
            })
    };
    // Uninstall needs the digest of the launcher, so the step is done only once that is recorded.
    if let Some(digest) = &launcher
        && completed.iter().any(|step| step == LAUNCHER_STEP)
        && !recorded(LAUNCHER_STEP)?.contains(digest)
    {
        completed.retain(|step| step != LAUNCHER_STEP);
    }
    // A rollback needs every version that became current, so the completion of another one is not
    // enough.
    if let Some(package) = &package
        && completed.iter().any(|step| step == PACKAGE_STEP)
        && recorded(PACKAGE_STEP)?.last().map(String::as_str)
            != Some(package.manifest.build.as_str())
    {
        completed.retain(|step| step != PACKAGE_STEP);
    }
    let sources = if dry_run {
        Vec::new()
    } else {
        sources(&config)?
    };
    let folders = FolderRunner {
        sources,
        powershell,
        ..FolderRunner::default()
    };
    let mut runner: Box<dyn Runner> = match package {
        Some(package) => Box::new(PackageRunner(package, folders)),
        None => Box::new(folders),
    };
    if dry_run {
        return Ok(dry_run_lines(
            &steps,
            &completed,
            &shortcuts,
            runner.as_mut(),
        ));
    }
    let mut journal = FileJournal {
        folder: root,
        file: config.apply_journal_file.clone(),
    };
    match apply(&steps, &completed, runner.as_mut(), &mut journal) {
        Ok(results) => {
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut lines = report_lines(&results);
            let kept = results.iter().any(|result| {
                result.id == LAUNCHER_STEP && result.detail.is_some() && result.detail != launcher
            });
            if kept {
                lines.push(format!(
                    "warning: {LAUNCHER_STEP}: the earlier {} was kept because it could not be \
                     replaced; close the program and run the command again.",
                    journal.folder.join(install::LAUNCHER_FILE).display()
                ));
            }
            #[cfg(windows)]
            for link in &shortcuts.shortcuts {
                let id = link.step_id();
                let outcome = journal::open(&journal.folder)
                    .map_err(crate::shortcuts::win::StepError::Journal)
                    .and_then(|dir| apply_shortcut(link, &dir, &journal.file));
                match outcome {
                    Ok(outcome) => lines.push(format!("{id}: {}", outcome.label())),
                    Err(crate::shortcuts::win::StepError::Journal(error)) => {
                        lines.push(journal_error_message(&error));
                        return Err(lines.join("\n"));
                    }
                    Err(crate::shortcuts::win::StepError::JournalAfterDone(error)) => {
                        lines.push(format!("{id}: {}", Outcome::Done.label()));
                        lines.push(journal_error_message(&error));
                        return Err(lines.join("\n"));
                    }
                    Err(crate::shortcuts::win::StepError::Step { reason, journal }) => {
                        lines.push(format!("{id}: {}", Outcome::Failed.label()));
                        let mut message = format!("step {id} failed: {reason}");
                        if let Some(error) = journal {
                            message = format!("{message}; {}", journal_error_message(&error));
                        }
                        lines.push(message);
                        return Err(lines.join("\n"));
                    }
                }
            }
            Ok(lines)
        }
        Err(failure) => {
            let mut lines = report_lines(&failure.results);
            lines.push(failure.reason);
            Err(lines.join("\n"))
        }
    }
}

#[cfg(test)]
#[path = "installer_apply_tests.rs"]
pub(crate) mod tests;
