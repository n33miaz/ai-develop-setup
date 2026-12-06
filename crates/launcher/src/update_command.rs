//! `--update`: checks the signed manifest and package digests, installs the new version alongside
//! the current one to keep the previous version for rollback, switches `current` atomically and
//! records the activation in the installation journal.

use std::{ffi::OsString, path::PathBuf};

use crate::{
    install::ProductRoot,
    installer_apply::{self, Outcome, PACKAGE_STEP, PackageRequest, journal_error_message},
    installer_config::InstallerConfig,
    journal,
};

fn current_for_update(product: &ProductRoot, target: &str) -> Result<String, String> {
    let current = product
        .current_version()
        .map_err(|error| format!("current version cannot be read, nothing was changed: {error}"))?
        .ok_or("no current version is installed; nothing was changed")?;
    if current == target {
        return Err(format!(
            "version {current} is already current; nothing was changed"
        ));
    }
    Ok(current)
}

fn restore_current(product: &ProductRoot, previous: &str, target: &str) -> Result<bool, String> {
    match product
        .current_version()
        .map_err(|error| error.to_string())?
    {
        Some(current) if current == previous => Ok(false),
        Some(current) if current == target => {
            product
                .switch_current(previous)
                .map_err(|error| error.to_string())?;
            Ok(true)
        }
        _ => Err("the current version changed during the update".into()),
    }
}

/// Checks the manifest signature and every listed file before inspecting or modifying the
/// installation, refuses when no version is current or when the package names the current version,
/// installs the new version next to the previous one, switches `current` atomically and appends
/// the step to the installation journal.
pub(crate) fn run_command(
    local_app_data: Option<OsString>,
    request: PackageRequest,
    protected: &[PathBuf],
) -> Result<String, String> {
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let data = installer_apply::data_dir(local_app_data)
        .ok_or("LOCALAPPDATA must be set to an absolute path")?;
    let package = installer_apply::check_package(&config, &data, request, protected)?;
    let product = &package.product;
    let root = data.join(&config.install_dir_relative);
    if product.path() != root {
        return Err("the product folder is not the install folder; nothing was changed".into());
    }
    let target = package.manifest.build.as_str();
    let previous = current_for_update(product, target)?;
    product.check_installed(&previous).map_err(|error| {
        format!("current version cannot be verified, nothing was changed: {error}")
    })?;
    let untrusted_journal =
        |error| format!("installation journal cannot be trusted, nothing was changed: {error}");
    let dir = journal::open(&root).map_err(untrusted_journal)?;
    let mut locked =
        journal::Locked::open(&dir, &config.apply_journal_file).map_err(untrusted_journal)?;
    if current_for_update(product, target)? != previous {
        return Err("the current version changed before the update could start".into());
    }
    if locked.completed_detail(PACKAGE_STEP).flatten() != Some(&previous) {
        locked
            .append_entry(PACKAGE_STEP, Outcome::AlreadyDone, Some(&previous))
            .map_err(|error| journal_error_message(&error))?;
    }

    let (error, recording) = match package.install() {
        Err(error) => (error.to_string(), false),
        Ok(()) => match locked.append_entry(PACKAGE_STEP, Outcome::Done, Some(target)) {
            Ok(()) => return Ok(format!("update: done ({previous} -> {target})")),
            Err(error) => (journal_error_message(&error), true),
        },
    };
    let restored = restore_current(product, &previous, target).map_err(|rollback_error| {
        format!("update failed: {error}; rollback to {previous} failed: {rollback_error}")
    })?;
    if !restored {
        return Err(format!(
            "update failed: {error}; current version kept at {previous}"
        ));
    }
    if recording {
        let recovery_error = |journal_error| {
            format!(
                "update failed: {error}; rolled back to {previous}; journal recovery failed: {journal_error}"
            )
        };
        // A failed flush can leave the new activation line readable. Cancel it in the journal.
        let activations = locked
            .completion_details(PACKAGE_STEP)
            .map_err(recovery_error)?;
        if activations.last().map(String::as_str) == Some(target) {
            locked
                .append_entry(PACKAGE_STEP, Outcome::Failed, Some(target))
                .and_then(|()| {
                    locked.append_entry(PACKAGE_STEP, Outcome::AlreadyDone, Some(&previous))
                })
                .map_err(recovery_error)?;
        }
    }
    Err(format!("update failed: {error}; rolled back to {previous}"))
}

#[cfg(test)]
#[path = "update_command_tests.rs"]
mod tests;
