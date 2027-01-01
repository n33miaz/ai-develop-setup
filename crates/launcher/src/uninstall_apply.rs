//! `--uninstall-apply`: removes only what the installation journal and the version layout
//! recorded, after explicit consent. User-data folders are never touched.

use std::{
    fs::{self, TryLockError},
    io,
    path::Path,
};

use ads_private_dir::{ControlDir, created_id};
use serde::Serialize;

use crate::{
    install::{self, LAUNCHER_FILE},
    installer_apply::{self, LAUNCHER_STEP, PACKAGE_STEP},
    installer_config::InstallerConfig,
    journal,
    plan::UserEnv,
    shortcuts::{ShortcutLocation, ShortcutRecord, UserFolders},
    uninstall::{self, Action, CONTROL_ITEM, ControlFiles},
};

const SHORTCUT_PREFIX: &str = "shortcut:";

pub(crate) const CONSENT_FLAG: &str = installer_apply::CONSENT_FLAG;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Removed,
    AlreadyAbsent,
    Preserved,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Item {
    pub(crate) id: String,
    pub(crate) status: Status,
    pub(crate) target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Report {
    pub(crate) items: Vec<Item>,
}

impl Report {
    pub(crate) fn has_blocked(&self) -> bool {
        self.items.iter().any(|item| item.status == Status::Blocked)
    }
}

fn item(id: &str, status: Status, target: &Path, reason: Option<&str>) -> Item {
    Item {
        id: id.to_owned(),
        status,
        target: target.display().to_string(),
        reason: reason.map(str::to_owned),
    }
}

/// Consent must be given explicitly; without it nothing is read or removed.
pub(crate) fn require_consent(consent: bool) -> Result<(), String> {
    if consent {
        Ok(())
    } else {
        Err(format!(
            "--uninstall-apply removes files from this computer and needs explicit consent: pass {CONSENT_FLAG}"
        ))
    }
}

pub(crate) fn run_command(
    consent: bool,
    env: UserEnv,
    protected: &[std::path::PathBuf],
) -> Result<Report, String> {
    require_consent(consent)?;
    let local_app_data = env.local_app_data;
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let data = installer_apply::data_dir(local_app_data)
        .ok_or_else(|| "LOCALAPPDATA must be set to an absolute path".to_owned())?;
    let root = data.join(&config.install_dir_relative);
    match fs::symlink_metadata(&root) {
        Ok(metadata) if uninstall::is_link_metadata(&metadata) => {
            return Ok(Report {
                items: vec![item(
                    "install_folder",
                    Status::Blocked,
                    &root,
                    Some("the install folder is a link or junction"),
                )],
            });
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Report {
                items: vec![item("install_folder", Status::AlreadyAbsent, &root, None)],
            });
        }
        Err(error) => return Err(format!("install folder cannot be inspected: {error}")),
    }

    let dir = journal::open(&root)
        .map_err(|error| format!("installation journal cannot be trusted: {error}"))?;
    // Held until the end: the journal that is removed is the one that was read here.
    let Recorded {
        journal,
        completed,
        shortcuts: created,
        launchers,
    } = read_journal(&dir, &config.apply_journal_file)
        .map_err(|error| format!("installation journal cannot be trusted: {error}"))?;
    let control = ControlFiles::defaults()?;
    let folders = crate::plan::user_folders(root.clone(), env.app_data, env.user_profile);
    let shortcuts = remove_shortcuts(&config, &dir, folders.as_ref(), &created);
    drop(dir);
    let mut report = apply_steps(&config, &root, &completed, shortcuts)?;
    if completed.iter().any(|step| step == PACKAGE_STEP) {
        report
            .items
            .push(remove_package(&config, &data, &root, protected));
    }
    let installed = completed.iter().any(|step| step == "install_folder");
    if installed {
        report.items.extend(remove_control(&root, &control));
    }
    if completed.iter().any(|step| step == LAUNCHER_STEP) {
        // Kept while something it could still finish removing is in place.
        let needed = report.items.iter().any(|item| {
            item.status == Status::Blocked && [PACKAGE_STEP, CONTROL_ITEM].contains(&&*item.id)
        });
        report
            .items
            .push(remove_launcher(&root, &launchers, needed));
    }
    if let Some(journal) = journal.filter(|_| installed) {
        let has = |status| report.items.iter().any(|item| item.status == status);
        let (preserved, blocked) = (has(Status::Preserved), has(Status::Blocked));
        let last = remove_root(&config, &root, journal, preserved, blocked);
        report.items.push(last);
    }
    Ok(report)
}

/// What the journal, still open, records.
#[derive(Default)]
struct Recorded {
    journal: Option<fs::File>,
    completed: Vec<String>,
    /// Also holds the shortcuts whose creation was announced or undone by a later failure.
    shortcuts: Vec<String>,
    launchers: Vec<String>,
}

fn read_journal(dir: &ControlDir, file: &str) -> io::Result<Recorded> {
    let Some(journal) = journal::Journal::read(dir, file)? else {
        return Ok(Recorded::default());
    };
    Ok(Recorded {
        completed: journal.completed()?,
        shortcuts: journal.steps_that_may_have_created(|detail| {
            crate::shortcuts::announcement(detail).is_some()
        })?,
        launchers: journal.completion_details(LAUNCHER_STEP)?,
        journal: Some(journal.file),
    })
}

/// The recorded folders, which are only reported, and the shortcuts already handled.
fn apply_steps(
    config: &InstallerConfig,
    root: &Path,
    completed: &[String],
    shortcuts: Vec<Item>,
) -> Result<Report, String> {
    let own = |step: &str| {
        [PACKAGE_STEP, LAUNCHER_STEP, "install_folder"].contains(&step)
            || step.starts_with(SHORTCUT_PREFIX)
    };
    let known: Vec<String> = completed
        .iter()
        .filter(|step| !own(step))
        .cloned()
        .collect();
    let mut items: Vec<Item> = uninstall::plan(config, root, &known, &[])?
        .items
        .into_iter()
        .map(|planned| {
            let status = match planned.action {
                Action::PreserveFolder => Status::Preserved,
                _ => Status::Blocked,
            };
            let reason = planned.reason.as_deref();
            item(&planned.id, status, Path::new(&planned.target), reason)
        })
        .collect();
    items.extend(shortcuts);
    Ok(Report { items })
}

const RUNNING: &str = "the installed program is running; close it and uninstall again";

/// Removes the files a start creates in the control folder, each by its exact name, and then the
/// folder when nothing else is in it. `None` when there is no control folder.
fn remove_control(root: &Path, control: &ControlFiles) -> Option<Item> {
    remove_control_with(root, control, |_| {})
}

/// `removed` runs after each file is removed; tests use it to start the program in between.
fn remove_control_with(
    root: &Path,
    control: &ControlFiles,
    mut removed: impl FnMut(&str),
) -> Option<Item> {
    let folder = root.join(&control.folder);
    let blocked = |reason: &str| Some(item(CONTROL_ITEM, Status::Blocked, &folder, Some(reason)));
    let dir = match ControlDir::open_user_owned(&folder, false) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => return blocked(&error.to_string()),
    };
    // Held through the removal, so that nothing starts in between; a missing lock is created for
    // the same reason.
    let mut held = Vec::new();
    for name in &control.locks {
        let lock = match dir.lock_file(name) {
            Ok(lock) => lock,
            Err(error) => return blocked(&error.to_string()),
        };
        match lock.try_lock() {
            Ok(()) => held.push(lock),
            Err(TryLockError::WouldBlock) => {
                return blocked(RUNNING);
            }
            Err(TryLockError::Error(error)) => return blocked(&error.to_string()),
        }
    }
    // Nothing reads or locks these, so there is no open file to take the identity from.
    for name in &control.others {
        match dir.hold_entry(name) {
            Ok((info, _held)) if info.plain => {
                if let Err(error) = dir.remove_file(name, info.id) {
                    return blocked(&format!("{name} could not be removed: {error}"));
                }
                removed(name);
            }
            // Anything else under a known name is reported below as another entry.
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return blocked(&error.to_string()),
        }
    }
    // The launcher's lock, the first thing a start takes, goes last.
    for (name, lock) in control.locks.iter().zip(&held).rev() {
        if let Err(error) = created_id(lock).and_then(|id| dir.remove_file(name, id)) {
            return blocked(&format!("{name} could not be removed: {error}"));
        }
        removed(name);
    }
    drop((held, dir));
    if fs::symlink_metadata(folder.join(&control.locks[0])).is_ok_and(|meta| meta.is_file()) {
        // A start came right after the last removal and owns what is there now.
        return blocked(RUNNING);
    }
    match uninstall::has_other_entries(&folder, &[]) {
        Ok(false) => match fs::remove_dir(&folder) {
            Ok(()) => Some(item(CONTROL_ITEM, Status::Removed, &folder, None)),
            Err(error) => blocked(&error.to_string()),
        },
        Ok(true) => Some(item(
            CONTROL_ITEM,
            Status::Preserved,
            &folder,
            Some("the control folder holds files the launcher does not create"),
        )),
        Err(()) => blocked("the control folder contents could not be verified"),
    }
}

/// Removes the launcher from the product root when its digest is one the journal recorded.
fn remove_launcher(root: &Path, recorded: &[String], needed: bool) -> Item {
    let path = root.join(LAUNCHER_FILE);
    let blocked = |reason: &str| item(LAUNCHER_STEP, Status::Blocked, &path, Some(reason));
    // Open until the removal, so that only the file whose digest was read is removed.
    let found = journal::open(root).and_then(|dir| {
        let (file, digest) = uninstall::open_launcher(&dir)?;
        Ok((dir, created_id(&file)?, file, digest))
    });
    let (dir, id, _file, digest) = match found {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return item(LAUNCHER_STEP, Status::AlreadyAbsent, &path, None);
        }
        Err(error) => return blocked(&error.to_string()),
    };
    if !recorded.contains(&digest) {
        return blocked(uninstall::LAUNCHER_CHANGED);
    }
    if needed {
        return blocked("kept so that the uninstall can run again after the blocked items");
    }
    match dir.remove_file(LAUNCHER_FILE, id) {
        Ok(true) => item(LAUNCHER_STEP, Status::Removed, &path, None),
        Ok(false) => item(LAUNCHER_STEP, Status::AlreadyAbsent, &path, None),
        Err(_) if is_running_program(&path) => blocked(&format!(
            "a running program cannot remove itself: close it and delete {}",
            path.display()
        )),
        Err(error) => blocked(&format!("{} could not be removed: {error}", path.display())),
    }
}

fn is_running_program(path: &Path) -> bool {
    let running = std::env::current_exe().and_then(fs::canonicalize);
    matches!((running, fs::canonicalize(path)), (Ok(a), Ok(b)) if a == b)
}

/// Removes each recorded shortcut by its literal path, checked against the journal receipt. A
/// shortcut that cannot be proven to be the installer's own is left in place and reported blocked.
fn remove_shortcuts(
    config: &InstallerConfig,
    dir: &ControlDir,
    folders: Option<&UserFolders>,
    created: &[String],
) -> Vec<Item> {
    created
        .iter()
        .filter_map(|step| step.strip_prefix(SHORTCUT_PREFIX).map(|rest| (step, rest)))
        .map(|(step, rest)| remove_shortcut(config, dir, folders, step, rest))
        .collect()
}

fn remove_shortcut(
    config: &InstallerConfig,
    dir: &ControlDir,
    folders: Option<&UserFolders>,
    step: &str,
    rest: &str,
) -> Item {
    let blocked = |target: &Path, reason: &str| item(step, Status::Blocked, target, Some(reason));
    let unnamed = Path::new(step);
    let Some((location, file_name)) = rest.split_once(':') else {
        return blocked(unnamed, "the recorded shortcut step is not recognized");
    };
    let location = match location {
        "start_menu" => ShortcutLocation::StartMenu,
        "desktop" => ShortcutLocation::Desktop,
        _ => return blocked(unnamed, "the recorded shortcut location is not recognized"),
    };
    let Some(folders) = folders else {
        return blocked(
            unnamed,
            "APPDATA and USERPROFILE must be set to absolute paths to remove shortcuts",
        );
    };
    let record = ShortcutRecord {
        location,
        file_name: file_name.to_owned(),
    };
    let removal = match crate::shortcuts::plan_removal(&[record], folders) {
        Ok(removal) => removal,
        Err(error) => return blocked(unnamed, &error.to_string()),
    };
    let Some(path) = removal.remove.into_iter().next() else {
        return blocked(
            unnamed,
            "the recorded shortcut name is not a plain .lnk file name",
        );
    };
    remove_shortcut_file(config, dir, step, location, path)
}

#[cfg(windows)]
fn remove_shortcut_file(
    config: &InstallerConfig,
    dir: &ControlDir,
    step: &str,
    location: ShortcutLocation,
    path: std::path::PathBuf,
) -> Item {
    use crate::shortcuts::{Shortcut, win::Removal};
    let shortcut = Shortcut {
        location,
        path,
        target: std::path::PathBuf::new(),
    };
    let file = &config.apply_journal_file;
    let removed = crate::shortcuts::win::remove(&shortcut, dir, file).and_then(|removal| {
        let left = crate::shortcuts::win::left_elsewhere(&shortcut, dir, file)?;
        Ok((removal, left))
    });
    match removed {
        Ok((_, Some(left))) => item(
            step,
            Status::Blocked,
            &left,
            Some("a shortcut of another profile is still there; uninstall again from it"),
        ),
        Ok((Removal::Removed, None)) => item(step, Status::Removed, &shortcut.path, None),
        Ok((Removal::Absent, None)) => item(step, Status::AlreadyAbsent, &shortcut.path, None),
        Err(error) => item(
            step,
            Status::Blocked,
            &shortcut.path,
            Some(&error.to_string()),
        ),
    }
}

#[cfg(not(windows))]
fn remove_shortcut_file(
    _config: &InstallerConfig,
    _dir: &ControlDir,
    step: &str,
    _location: ShortcutLocation,
    path: std::path::PathBuf,
) -> Item {
    item(
        step,
        Status::Blocked,
        &path,
        Some("shortcut removal is only available on Windows"),
    )
}

fn remove_package(
    config: &InstallerConfig,
    data: &Path,
    root: &Path,
    protected: &[std::path::PathBuf],
) -> Item {
    let target = root.join(&config.versions_dir_name);
    let blocked = |reason: String| item(PACKAGE_STEP, Status::Blocked, &target, Some(&reason));
    let product = match install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(data, protected))
    {
        Ok(product) => product,
        Err(error) => return blocked(error.to_string()),
    };
    if product.path() != root {
        return blocked("the product folder is not the install folder".to_owned());
    }
    let plan = match product.plan_uninstall() {
        Ok(plan) => plan,
        Err(error) => return blocked(error.to_string()),
    };
    if plan.entries().next().is_none() {
        return item(PACKAGE_STEP, Status::AlreadyAbsent, &target, None);
    }
    match product.uninstall(&plan) {
        Ok(()) => item(PACKAGE_STEP, Status::Removed, &target, None),
        Err(error) => blocked(error.to_string()),
    }
}

/// `journal` is the file that was read, the only one with that name that is removed.
fn remove_root(
    config: &InstallerConfig,
    root: &Path,
    journal: fs::File,
    preserved: bool,
    any_blocked: bool,
) -> Item {
    let id = "install_folder";
    let blocked = |reason: &str| item(id, Status::Blocked, root, Some(reason));
    if preserved {
        return item(
            id,
            Status::Preserved,
            root,
            Some("the install folder contains preserved user-data folders"),
        );
    }
    if any_blocked {
        return blocked("a recorded step is unrecognized, unsafe or could not be removed");
    }
    match fs::symlink_metadata(root) {
        Ok(metadata) if uninstall::is_link_metadata(&metadata) => {
            return blocked("the install folder is a link or junction");
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return item(id, Status::AlreadyAbsent, root, None);
        }
        Err(_) => return blocked("the install folder could not be inspected"),
    }
    match uninstall::has_other_entries(root, &[&config.apply_journal_file]) {
        Ok(false) => {}
        Ok(true) => return blocked("the install folder contains unrecorded entries"),
        Err(()) => return blocked("the install folder contents could not be verified"),
    }
    let Ok(dir) = journal::open(root) else {
        return blocked("the install folder could not be inspected");
    };
    let removed =
        created_id(&journal).and_then(|id| dir.remove_file(&config.apply_journal_file, id));
    if removed.is_err() {
        return blocked("the installation journal could not be removed");
    }
    // Windows does not remove a folder that is held, nor always one whose file was.
    drop((dir, journal));
    match fs::remove_dir(root) {
        Ok(()) => item(id, Status::Removed, root, None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            item(id, Status::AlreadyAbsent, root, None)
        }
        Err(_) => blocked("the install folder could not be removed"),
    }
}

#[cfg(test)]
#[path = "uninstall_apply_tests.rs"]
mod tests;
