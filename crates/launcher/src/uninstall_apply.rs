//! `--uninstall-apply`: removes only what the installation journal and the version layout
//! recorded, after explicit consent. User-data folders are never touched.

use std::{fs, io, path::Path};

use serde::Serialize;

use crate::{
    install,
    installer_apply::{self, PACKAGE_STEP},
    installer_config::InstallerConfig,
    journal,
    plan::UserEnv,
    shortcuts::{ShortcutLocation, ShortcutRecord, UserFolders},
    uninstall::{self, Action},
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
    let completed = journal::completed(&dir, &config.apply_journal_file)
        .map_err(|error| format!("installation journal cannot be trusted: {error}"))?;
    let folders = crate::plan::user_folders(root.clone(), env.app_data, env.user_profile);
    let shortcuts = remove_shortcuts(&config, &dir, folders.as_ref(), &completed);
    drop(dir);
    Ok(apply(
        &config, &data, &root, &completed, shortcuts, protected,
    ))
}

fn apply(
    config: &InstallerConfig,
    data: &Path,
    root: &Path,
    completed: &[String],
    shortcuts: Vec<Item>,
    protected: &[std::path::PathBuf],
) -> Report {
    let mut items = Vec::new();
    let mut preserved = false;
    let mut unsafe_step = false;

    let known: Vec<String> = completed
        .iter()
        .filter(|step| step.as_str() != PACKAGE_STEP && !step.starts_with(SHORTCUT_PREFIX))
        .cloned()
        .collect();
    let plan = uninstall::plan(config, root, &known).expect("the plan has no failure path");
    for planned in plan.items {
        if planned.id == "install_folder" {
            continue;
        }
        let target = Path::new(&planned.target);
        match planned.action {
            Action::PreserveFolder => {
                preserved = true;
                items.push(item(&planned.id, Status::Preserved, target, None));
            }
            _ => {
                unsafe_step = true;
                items.push(item(
                    &planned.id,
                    Status::Blocked,
                    target,
                    planned.reason.as_deref(),
                ));
            }
        }
    }

    unsafe_step |= shortcuts
        .iter()
        .any(|shortcut| shortcut.status == Status::Blocked);
    items.extend(shortcuts);

    if completed.iter().any(|step| step == PACKAGE_STEP) {
        items.push(remove_package(config, data, root, protected));
    }

    if completed.iter().any(|step| step == "install_folder") {
        items.push(remove_root(
            config,
            root,
            preserved,
            unsafe_step,
            items
                .iter()
                .any(|item| item.id == PACKAGE_STEP && item.status == Status::Blocked),
        ));
    }
    Report { items }
}

/// Removes each recorded shortcut by its literal path, checked against the journal receipt. A
/// shortcut that cannot be proven to be the installer's own is left in place and reported blocked.
fn remove_shortcuts(
    config: &InstallerConfig,
    dir: &ads_private_dir::ControlDir,
    folders: Option<&UserFolders>,
    completed: &[String],
) -> Vec<Item> {
    completed
        .iter()
        .filter_map(|step| step.strip_prefix(SHORTCUT_PREFIX).map(|rest| (step, rest)))
        .map(|(step, rest)| remove_shortcut(config, dir, folders, step, rest))
        .collect()
}

fn remove_shortcut(
    config: &InstallerConfig,
    dir: &ads_private_dir::ControlDir,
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
    dir: &ads_private_dir::ControlDir,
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
    match crate::shortcuts::win::remove(&shortcut, dir, &config.apply_journal_file) {
        Ok(Removal::Removed) => item(step, Status::Removed, &shortcut.path, None),
        Ok(Removal::Absent) => item(step, Status::AlreadyAbsent, &shortcut.path, None),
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
    _dir: &ads_private_dir::ControlDir,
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

fn remove_root(
    config: &InstallerConfig,
    root: &Path,
    preserved: bool,
    unsafe_step: bool,
    package_blocked: bool,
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
    if unsafe_step || package_blocked {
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
    match uninstall::root_has_unrecorded_entries(root, &config.apply_journal_file) {
        Ok(false) => {}
        Ok(true) => return blocked("the install folder contains unrecorded entries"),
        Err(()) => return blocked("the install folder contents could not be verified"),
    }
    let journal_file = root.join(&config.apply_journal_file);
    match fs::symlink_metadata(&journal_file) {
        Ok(metadata) if metadata.is_file() && !uninstall::is_link_metadata(&metadata) => {
            if fs::remove_file(&journal_file).is_err() {
                return blocked("the installation journal could not be removed");
            }
        }
        Ok(_) => return blocked("the installation journal is not a plain file"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return blocked("the installation journal could not be inspected"),
    }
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
