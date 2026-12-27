//! Builds the `--uninstall-plan` report without removing or creating anything.

use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::Path,
};

use ads_private_dir::ControlDir;
use serde::Serialize;

use crate::{
    install::{self, LAUNCHER_FILE},
    installer_apply::{self, LAUNCHER_STEP},
    installer_config::InstallerConfig,
    journal,
};

/// Report id of the control folder that a start creates in the product root.
pub(crate) const CONTROL_ITEM: &str = "control_folder";
pub(crate) const LAUNCHER_CHANGED: &str = "the launcher changed since it was installed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    RemoveFolder,
    RemoveFile,
    PreserveFolder,
    NotRemovable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Item {
    pub(crate) id: String,
    pub(crate) action: Action,
    pub(crate) target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Report {
    pub(crate) items: Vec<Item>,
}

fn item(id: &str, action: Action, target: &Path, reason: Option<String>) -> Item {
    Item {
        id: id.to_owned(),
        action,
        target: target.display().to_string(),
        reason,
    }
}

pub(crate) fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| is_link_metadata(&metadata))
}

pub(crate) fn is_link_metadata(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// The control folder a start creates in the product root and every file the launcher and the
/// daemon make in it.
pub(crate) struct ControlFiles {
    pub(crate) folder: String,
    /// Held for as long as the launcher or the daemon runs.
    pub(crate) locks: [String; 2],
    pub(crate) others: [String; 3],
}

impl ControlFiles {
    pub(crate) fn defaults() -> Result<Self, String> {
        let config = crate::Config::load(None).map_err(|error| error.to_string())?;
        Ok(Self {
            folder: config.control_dir.display().to_string(),
            locks: [config.lock_file, crate::DAEMON_LOCK_FILE.to_owned()],
            others: [config.state_file, config.restart_file, config.stop_file],
        })
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.locks.iter().chain(&self.others).map(String::as_str)
    }
}

/// Whether the control folder holds only plain files with known names, which uninstall removes.
fn only_control_files(folder: &Path, control: &ControlFiles) -> bool {
    let names: Vec<&str> = control.names().collect();
    has_other_entries(folder, &names) == Ok(false)
        && names.iter().all(|name| {
            fs::symlink_metadata(folder.join(name))
                .map_or(true, |meta| meta.is_file() && !is_link_metadata(&meta))
        })
}

/// The launcher in the product root, still open, and its digest.
pub(crate) fn open_launcher(root: &ControlDir) -> io::Result<(fs::File, String)> {
    let file = root.open_shared_file(LAUNCHER_FILE)?;
    let digest = install::digest_of(file.try_clone()?)?;
    Ok((file, digest))
}

/// The digest of the launcher in the product root; `None` when there is none.
pub(crate) fn launcher_digest(root: &Path) -> io::Result<Option<String>> {
    match journal::open(root).and_then(|dir| open_launcher(&dir)) {
        Ok((_, digest)) => Ok(Some(digest)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn folder_outside_root(root: &Path, path: &Path) -> bool {
    path != root
        && (!path.is_absolute()
            || !path.starts_with(root)
            || path.components().count() <= root.components().count())
}

/// Reads the installation journal and derives a read-only removal report.
pub(crate) fn run_command(local_app_data: Option<OsString>) -> Result<Report, String> {
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let root = installer_apply::install_root(&config, local_app_data)
        .ok_or_else(|| "LOCALAPPDATA must be set to an absolute path".to_owned())?;
    if is_link(&root) {
        return Ok(Report {
            items: vec![item(
                "install_folder",
                Action::NotRemovable,
                &root,
                Some("the install folder is a link or junction".to_owned()),
            )],
        });
    }

    let dir = match journal::open(&root) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Report { items: Vec::new() });
        }
        Err(error) => {
            return Err(format!("installation journal cannot be trusted: {error}"));
        }
    };
    let completed = journal::completed(&dir, &config.apply_journal_file)
        .map_err(|error| format!("installation journal cannot be trusted: {error}"))?;
    let launchers = journal::completion_details(&dir, &config.apply_journal_file, LAUNCHER_STEP)
        .map_err(|error| format!("installation journal cannot be trusted: {error}"))?;
    plan(&config, &root, &completed, &launchers)
}

/// Whether `folder` holds an entry other than `known`, compared by exact name.
pub(crate) fn has_other_entries(folder: &Path, known: &[&str]) -> Result<bool, ()> {
    let entries = fs::read_dir(folder).map_err(|_| ())?;
    for entry in entries {
        let entry = entry.map_err(|_| ())?;
        if known
            .iter()
            .all(|name| entry.file_name() != OsStr::new(name))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn plan(
    config: &InstallerConfig,
    root: &Path,
    completed: &[String],
    launchers: &[String],
) -> Result<Report, String> {
    let mut items = Vec::new();
    let mut preserved = false;
    let mut unknown = false;
    let control = ControlFiles::defaults()?;
    let mut known = vec![config.apply_journal_file.as_str()];

    for step in completed {
        if step == LAUNCHER_STEP {
            let path = root.join(LAUNCHER_FILE);
            let reason = match launcher_digest(root) {
                Ok(None) => continue,
                Ok(Some(digest)) if launchers.contains(&digest) => {
                    known.push(LAUNCHER_FILE);
                    items.push(item(step, Action::RemoveFile, &path, None));
                    continue;
                }
                Ok(Some(_)) => LAUNCHER_CHANGED.to_owned(),
                Err(error) => error.to_string(),
            };
            unknown = true;
            items.push(item(step, Action::NotRemovable, &path, Some(reason)));
            continue;
        }
        if step == "install_folder"
            || step == installer_apply::POWERSHELL_STEP
            || step.starts_with(installer_apply::TOOL_STEP_PREFIX)
        {
            continue;
        }
        let recorded = step
            .strip_prefix("folder:")
            .filter(|folder| {
                config.apply_folders.iter().any(|known| known == folder)
                    || *folder == config.profile_root
            })
            .map(str::to_owned)
            .or_else(|| {
                let slot = step.strip_prefix(crate::installer_apply::PROFILE_STEP_PREFIX)?;
                config
                    .profile_accounts
                    .iter()
                    .any(|known| known == slot)
                    .then(|| format!("{}/{slot}", config.profile_root))
            });
        if step.starts_with("folder:")
            || step.starts_with(crate::installer_apply::PROFILE_STEP_PREFIX)
        {
            let Some(folder) = recorded.as_deref() else {
                unknown = true;
                items.push(item(
                    step,
                    Action::NotRemovable,
                    root,
                    Some(format!("unrecognized installation step {step:?}")),
                ));
                continue;
            };
            let path = root.join(folder);
            if folder_outside_root(root, &path) {
                unknown = true;
                items.push(item(
                    step,
                    Action::NotRemovable,
                    &path,
                    Some("the recorded folder is outside the installer root".to_owned()),
                ));
            } else if is_link(&path) {
                unknown = true;
                items.push(item(
                    step,
                    Action::NotRemovable,
                    &path,
                    Some("the user-data folder is a link or junction".to_owned()),
                ));
            } else {
                preserved = true;
                items.push(item(step, Action::PreserveFolder, &path, None));
            }
        } else {
            unknown = true;
            items.push(item(
                step,
                Action::NotRemovable,
                root,
                Some(format!("unrecognized installation step {step:?}")),
            ));
        }
    }

    if let Some(step) = completed
        .iter()
        .find(|step| step.as_str() == "install_folder")
    {
        let folder = root.join(&control.folder);
        if fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()) && !is_link(&folder) {
            if only_control_files(&folder, &control) {
                known.push(&control.folder);
                items.push(item(CONTROL_ITEM, Action::RemoveFolder, &folder, None));
            } else {
                preserved = true;
                let reason = "the control folder holds files the launcher does not create";
                let reason = Some(reason.to_owned());
                items.push(item(CONTROL_ITEM, Action::PreserveFolder, &folder, reason));
            }
        }
        if is_link(root) {
            items.push(item(
                step,
                Action::NotRemovable,
                root,
                Some("the install folder is a link or junction".to_owned()),
            ));
        } else if fs::symlink_metadata(root).is_ok() {
            if preserved {
                items.push(item(
                    step,
                    Action::NotRemovable,
                    root,
                    Some("the install folder contains preserved user-data folders".to_owned()),
                ));
            } else if unknown {
                items.push(item(
                    step,
                    Action::NotRemovable,
                    root,
                    Some("the report contains an unrecognized or unsafe step".to_owned()),
                ));
            } else {
                match has_other_entries(root, &known) {
                    Ok(false) => items.push(item(step, Action::RemoveFolder, root, None)),
                    Ok(true) => items.push(item(
                        step,
                        Action::NotRemovable,
                        root,
                        Some("the install folder contains unrecorded entries".to_owned()),
                    )),
                    Err(()) => items.push(item(
                        step,
                        Action::NotRemovable,
                        root,
                        Some("the install folder contents could not be verified".to_owned()),
                    )),
                }
            }
        }
    }
    Ok(Report { items })
}

#[cfg(test)]
#[path = "uninstall_tests.rs"]
mod tests;
