//! `--rollback-apply`: switches the current pointer back to the previous installed version that
//! the installation journal recorded. Version folders are never created, changed or removed.

use std::{ffi::OsString, io, path::PathBuf};

use crate::{
    install::{self, PointerTarget, ProductRoot},
    installer_apply::{self, Outcome, PACKAGE_STEP, journal_error_message},
    installer_config::InstallerConfig,
    journal,
};

pub(crate) const CONSENT_FLAG: &str = installer_apply::CONSENT_FLAG;
pub(crate) const DRY_RUN_FLAG: &str = installer_apply::DRY_RUN_FLAG;
const REPORT_ID: &str = "rollback";

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Point `current` at `to`, then record it.
    Switch { from: String, to: String },
    /// An earlier run switched the pointer and stopped before recording it: only record it, as
    /// `current` still matches its install receipt.
    Record { current: String },
}

impl Plan {
    fn line(&self, label: &str) -> String {
        match self {
            Self::Switch { from, to } => format!("{REPORT_ID}: {label} ({from} -> {to})"),
            Self::Record { current } => format!("{REPORT_ID}: {label} ({current})"),
        }
    }
}

/// The version a rollback from `current` would restore: the latest activation, oldest first in
/// `activations`, that differs from `current`, offered only when `check_installed` accepts it and
/// `current` is in the journal or has an install receipt: an update that stopped between the switch
/// and its journal line leaves that receipt.
/// `Ok(None)` when the journal records no such version.
pub(crate) fn restorable_previous<'a>(
    product: &ProductRoot,
    activations: &'a [String],
    current: &str,
) -> Result<Option<&'a String>, String> {
    let Some(previous) = activations.iter().rev().find(|version| *version != current) else {
        return Ok(None);
    };
    let known = activations.iter().any(|version| version == current)
        || product
            .has_receipt(current)
            .map_err(|error| format!("current version {current} cannot be checked: {error}"))?;
    if !known {
        return Err(format!(
            "current version {current} is not in the installation journal"
        ));
    }
    product
        .check_installed(previous)
        .map_err(|error| format!("previous version {previous} cannot be used: {error}"))?;
    Ok(Some(previous))
}

/// `activations` are the versions the journal recorded as made current, oldest first. The
/// previous version is the latest earlier activation that differs from the current one, so a
/// second rollback returns to the version the first one left. The current version may have lost its
/// folder or its receipt when the journal knows it: it is enough that the pointer names it.
fn plan(product: &ProductRoot, activations: &[String]) -> Result<Plan, String> {
    let unreadable = |error| format!("current version cannot be read: {error}");
    let current = match product.pointer_target().map_err(unreadable)? {
        PointerTarget::Named(current) => current,
        PointerTarget::Missing | PointerTarget::Invalid => {
            return Err("no version is current, so there is nothing to roll back from".into());
        }
    };
    let Some(last) = activations.last() else {
        return Err("no previous version is recorded in the installation journal".into());
    };
    if *last != current && activations.contains(&current) {
        match product.check_installed(&current) {
            Ok(()) => return Ok(Plan::Record { current }),
            // A held file says nothing about integrity, so it must not undo the switch.
            Err(error) if install::is_transient(&error) => return Err(unreadable(error)),
            // A missing or damaged version is never recorded as active; it is left like any other.
            Err(_) => {}
        }
    }
    let previous = restorable_previous(product, activations, &current)
        .map_err(|error| format!("{error}; nothing was changed"))?
        .ok_or_else(|| {
            format!("no previous version than {current} is recorded in the installation journal")
        })?;
    Ok(Plan::Switch {
        from: current,
        to: previous.clone(),
    })
}

/// Consent must be given explicitly unless the run is a dry run; nothing is read without it.
fn require_consent(consent: bool, dry_run: bool) -> Result<(), String> {
    if consent || dry_run {
        Ok(())
    } else {
        Err(format!(
            "--rollback-apply changes the current version and needs explicit consent: pass \
             {CONSENT_FLAG} (or {DRY_RUN_FLAG} to list the change only)"
        ))
    }
}

pub(crate) fn run_command(
    consent: bool,
    dry_run: bool,
    local_app_data: Option<OsString>,
    protected: &[PathBuf],
) -> Result<Vec<String>, String> {
    require_consent(consent, dry_run)?;
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let data = installer_apply::data_dir(local_app_data)
        .ok_or("LOCALAPPDATA must be set to an absolute path")?;
    let root = data.join(&config.install_dir_relative);
    let product = install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data, protected))
    .map_err(|error| format!("installation folder refused, nothing was changed: {error}"))?;
    if product.path() != root {
        return Err("the product folder is not the install folder; nothing was changed".into());
    }
    let untrusted_journal =
        |error| format!("installation journal cannot be trusted, nothing was changed: {error}");
    let dir = match journal::open(&root) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err("no version is current, so there is nothing to roll back from".into());
        }
        Err(error) => return Err(untrusted_journal(error)),
    };
    let file = &config.apply_journal_file;
    let activations =
        journal::completion_details(&dir, file, PACKAGE_STEP).map_err(untrusted_journal)?;
    let preview = plan(&product, &activations)?;
    if dry_run {
        return Ok(vec![preview.line("would_run")]);
    }
    let mut locked = journal::Locked::open(&dir, file).map_err(untrusted_journal)?;
    let activations = locked
        .completion_details(PACKAGE_STEP)
        .map_err(untrusted_journal)?;
    let plan = plan(&product, &activations)?;
    let (to, label) = match &plan {
        Plan::Switch { from, to } => {
            // The interrupted activation is recorded first, so a later rollback can return to it.
            if !activations.contains(from) {
                locked
                    .append_entry(PACKAGE_STEP, Outcome::AlreadyDone, Some(from))
                    .map_err(|error| {
                        format!(
                            "progress journal not written: {error}; the pointer was not changed"
                        )
                    })?;
            }
            product.switch_back(from, to).map_err(|error| {
                format!("rollback failed, the pointer was not changed: {error}")
            })?;
            (to, "done")
        }
        Plan::Record { current } => (current, "already_done"),
    };
    if let Err(error) = locked.append_entry(PACKAGE_STEP, Outcome::Done, Some(to)) {
        // Once the journal ends at the restored version, another run would be a new rollback.
        let recorded = locked
            .completion_details(PACKAGE_STEP)
            .is_ok_and(|activations| activations.last() == Some(to));
        let next = if recorded {
            format!(
                "the journal already names {to} as current, and another run would roll back again"
            )
        } else {
            "run the command again to record it".to_owned()
        };
        return Err(format!(
            "{}\n{}; {next}",
            plan.line(label),
            journal_error_message(&error)
        ));
    }
    Ok(vec![plan.line(label)])
}

#[cfg(test)]
#[path = "rollback_tests.rs"]
mod tests;
