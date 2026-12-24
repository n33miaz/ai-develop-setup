//! Builds the `--doctor` report of the per-user installation, changing nothing.
//!
//! It reuses the install layout, the installation journal, the shortcut plan, the first-run
//! folder check and the PowerShell readiness check. It never creates, repairs or removes anything.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    first_run::{self, FolderState},
    install,
    installer_apply::{self, PACKAGE_STEP},
    installer_config::InstallerConfig,
    journal, plan, powershell_check, rollback,
    shortcuts::ShortcutLocation,
};

const VAULT_NOT_PROBED: &str = "The launcher has no vault probe: the secret vault belongs to the daemon and the launcher never opens secrets.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Present,
    Missing,
    Unusable,
}

#[derive(Debug, Serialize)]
pub(crate) struct Folder {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

/// What the current pointer names: an installed version, no version, a version that is not
/// installed, or something that is not a version name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Pointer {
    Valid,
    Missing,
    Dangling,
    Invalid,
}

#[derive(Debug, Serialize)]
pub(crate) struct Install {
    pub(crate) root: Option<String>,
    pub(crate) current_version: Option<String>,
    pub(crate) pointer: Option<Pointer>,
    /// The version a dangling pointer names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pointer_target: Option<String>,
    /// The version a rollback would restore.
    pub(crate) previous_version: Option<String>,
    /// Why the journal's previous version cannot be restored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) previous_version_error: Option<String>,
    pub(crate) versions_folder: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ShortcutState {
    pub(crate) location: &'static str,
    pub(crate) path: String,
    pub(crate) registered: bool,
    pub(crate) present: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct Vault {
    pub(crate) status: &'static str,
    pub(crate) message: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub(crate) install: Install,
    pub(crate) folders: Vec<Folder>,
    pub(crate) shortcuts: Vec<ShortcutState>,
    pub(crate) powershell: powershell_check::Report,
    pub(crate) vault: Vault,
    /// True when a version is current, every folder exists, every registered shortcut is present
    /// and PowerShell is ready. The vault is not part of it.
    pub(crate) healthy: bool,
}

fn state_of(path: &Path) -> (State, Option<String>) {
    match first_run::plan(&[path.to_path_buf()], &[])
        .folders
        .remove(0)
        .state
    {
        FolderState::Present => (State::Present, None),
        FolderState::Missing => (State::Missing, None),
        FolderState::Unusable(reason) => (State::Unusable, Some(reason)),
    }
}

fn location_label(location: ShortcutLocation) -> &'static str {
    match location {
        ShortcutLocation::StartMenu => "start_menu",
        ShortcutLocation::Desktop => "desktop",
    }
}

/// Reads the journal; a missing folder or file is an empty journal, anything else an error text.
fn read_journal(
    root: &Path,
    config: &InstallerConfig,
) -> Result<(Vec<String>, Vec<String>), String> {
    let read = || -> io::Result<_> {
        match journal::open(root) {
            Ok(dir) => Ok((
                journal::completed(&dir, &config.apply_journal_file)?,
                journal::completion_details(&dir, &config.apply_journal_file, PACKAGE_STEP)?,
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((Vec::new(), Vec::new())),
            Err(error) => Err(error),
        }
    };
    read().map_err(|error| format!("installation journal cannot be trusted: {error}"))
}

pub(crate) fn collect(
    env: plan::UserEnv,
    protected: &[PathBuf],
    powershell: powershell_check::Report,
) -> Result<Report, Box<dyn std::error::Error>> {
    let config = InstallerConfig::defaults()?;
    let local = env.local_app_data.clone();
    let mut install = Install {
        root: None,
        current_version: None,
        pointer: None,
        pointer_target: None,
        previous_version: None,
        previous_version_error: None,
        versions_folder: None,
        error: None,
    };
    let mut folders = Vec::new();
    let mut shortcuts = Vec::new();
    if let Some(root) = installer_apply::install_root(&config, local.clone()) {
        install.root = Some(root.display().to_string());
        for step in installer_apply::plan(&config, &root) {
            if let installer_apply::StepKind::PrivateFolder(path) = step.kind {
                let (state, reason) = state_of(&path);
                folders.push(Folder {
                    id: step.id,
                    path: path.display().to_string(),
                    state,
                    reason,
                });
            }
        }
        let (completed, activations) = match read_journal(&root, &config) {
            Ok(read) => read,
            Err(error) => {
                install.error = Some(error);
                (Vec::new(), Vec::new())
            }
        };
        inspect_versions(&config, local, protected, &activations, &mut install);
        if let Some(planned) = plan::configured_shortcuts(root, env.app_data, env.user_profile)? {
            shortcuts = planned
                .shortcuts
                .iter()
                .map(|shortcut| ShortcutState {
                    location: location_label(shortcut.location),
                    path: shortcut.path.display().to_string(),
                    registered: completed.contains(&shortcut.step_id()),
                    present: fs::symlink_metadata(&shortcut.path).is_ok(),
                })
                .collect();
        }
    } else {
        install.error = Some("LOCALAPPDATA must be set to an absolute path".to_owned());
    }
    let healthy = install.error.is_none()
        && install.current_version.is_some()
        && !folders.is_empty()
        && folders.iter().all(|folder| folder.state == State::Present)
        && shortcuts
            .iter()
            .all(|shortcut| !shortcut.registered || shortcut.present)
        && powershell.status == powershell_check::Status::Ready;
    Ok(Report {
        install,
        folders,
        shortcuts,
        powershell,
        vault: Vault {
            status: "not_probed",
            message: VAULT_NOT_PROBED,
        },
        healthy,
    })
}

fn inspect_versions(
    config: &InstallerConfig,
    local: Option<OsString>,
    protected: &[PathBuf],
    activations: &[String],
    install: &mut Install,
) {
    let Some(data) = installer_apply::data_dir(local) else {
        return;
    };
    let product = install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data, protected));
    let product = match product {
        Ok(product) => product,
        Err(error) => {
            install.error.get_or_insert(error.to_string());
            return;
        }
    };
    install.versions_folder = Some(state_of(&product.path().join(&config.versions_dir_name)).0);
    let current = match product.current_version() {
        Ok(current) => current,
        Err(error) => {
            install
                .error
                .get_or_insert(format!("current version cannot be read: {error}"));
            return;
        }
    };
    install.pointer = match (&current, product.pointer_target()) {
        (Some(_), _) => Some(Pointer::Valid),
        (None, Ok(install::PointerTarget::Missing)) => Some(Pointer::Missing),
        (None, Ok(install::PointerTarget::Named(target))) => {
            install.pointer_target = Some(target);
            Some(Pointer::Dangling)
        }
        (None, Ok(install::PointerTarget::Invalid)) => Some(Pointer::Invalid),
        (None, Err(error)) => {
            install
                .error
                .get_or_insert(format!("current pointer cannot be read: {error}"));
            None
        }
    };
    if let Some(current) = current.as_deref().or(install.pointer_target.as_deref()) {
        match rollback::restorable_previous(&product, activations, current) {
            Ok(previous) => install.previous_version = previous.cloned(),
            Err(error) => install.previous_version_error = Some(error),
        }
    }
    install.current_version = current;
}

pub(crate) fn run_command(
    env: plan::UserEnv,
    protected: &[PathBuf],
) -> Result<Report, Box<dyn std::error::Error>> {
    collect(env, protected, powershell_check::run_command())
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
