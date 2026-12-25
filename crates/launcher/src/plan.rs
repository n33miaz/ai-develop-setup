//! Composes the installer dry-run report from the step plans that exist today.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::first_run::{self, FolderState};
use crate::installer_apply;
use crate::installer_config::{INSTALLER_DEFAULTS, InstallerConfig};
use crate::shortcuts::{ShortcutPlan, ShortcutSettings, UserFolders, plan_shortcuts};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    VerifyPackage,
    /// Reported only: the package failed the check and nothing will be done with it.
    BlockedPackage,
    CreatePrivateFolder,
    CreateShortcut,
    /// Reads the tool's status command only; never runs login or logout.
    CheckToolStatus,
    /// Reported only: the folder cannot be used and nothing will be done to it.
    BlockedFolder,
}

impl Action {
    /// True when the step would change or replace something that already exists.
    pub(crate) fn needs_backup(self) -> bool {
        match self {
            Action::VerifyPackage
            | Action::BlockedPackage
            | Action::CreatePrivateFolder
            | Action::CreateShortcut
            | Action::CheckToolStatus
            | Action::BlockedFolder => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Step {
    pub(crate) id: String,
    pub(crate) action: Action,
    pub(crate) target: String,
    pub(crate) needs_backup: bool,
    pub(crate) needs_consent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Report {
    pub(crate) steps: Vec<Step>,
}

pub(crate) const OVERLAY_FILE: &str = "installer.toml";

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Settings {
    pub(crate) dry_run: bool,
    pub(crate) consent_before_creating_folders: bool,
    pub(crate) first_run_tools: Vec<String>,
}

impl Settings {
    #[cfg(test)]
    pub(crate) fn parse(input: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Self::checked(toml::from_str(input)?)
    }

    fn checked(settings: Self) -> Result<Self, Box<dyn std::error::Error>> {
        if !crate::installer_config::valid_tool_names(&settings.first_run_tools) {
            return Err("first_run_tools must be unique plain tool names".into());
        }
        Ok(settings)
    }

    /// Keys present in `overlay` replace the ones in `defaults`; the rest keep the default.
    pub(crate) fn parse_with_overlay(
        defaults: &str,
        overlay: Option<&str>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut table: toml::Table = toml::from_str(defaults)?;
        if let Some(overlay) = overlay {
            table.extend(toml::from_str::<toml::Table>(overlay)?);
        }
        Self::checked(table.try_into()?)
    }
}

/// What the caller knows. A missing input leaves its steps out of the report.
#[derive(Default)]
pub(crate) struct Inputs<'a> {
    pub(crate) package_root: Option<&'a Path>,
    /// Why the package check failed; ignored without `package_root`.
    pub(crate) package_failure: Option<&'a str>,
    /// The install folder and its private folders, checked without creating anything.
    pub(crate) layout: Option<&'a first_run::Plan>,
    pub(crate) shortcuts: Option<&'a ShortcutPlan>,
    pub(crate) first_run: Option<&'a first_run::Plan>,
}

/// Pure: returns the ordered steps and touches nothing.
pub(crate) fn compose(inputs: &Inputs, settings: &Settings) -> Report {
    let mut steps = Vec::new();
    if let Some(root) = inputs.package_root {
        let action = match inputs.package_failure {
            None => Action::VerifyPackage,
            Some(_) => Action::BlockedPackage,
        };
        let mut package = step("verify_package".into(), action, root, false);
        package.reason = inputs.package_failure.map(str::to_owned);
        steps.push(package);
    }
    if let Some(plan) = inputs.layout {
        folder_steps(&mut steps, "layout", plan, settings);
    }
    if let Some(plan) = inputs.shortcuts {
        for (index, shortcut) in plan.shortcuts.iter().enumerate() {
            steps.push(step(
                format!("shortcut.{index}"),
                Action::CreateShortcut,
                &shortcut.path,
                false,
            ));
        }
    }
    if let Some(plan) = inputs.first_run {
        folder_steps(&mut steps, "first_run", plan, settings);

        for (index, name) in settings.first_run_tools.iter().enumerate() {
            steps.push(Step {
                id: format!("first_run.tool.{index}"),
                action: Action::CheckToolStatus,
                target: name.clone(),
                needs_backup: false,
                needs_consent: false,
                reason: None,
            });
        }
    }
    Report { steps }
}

/// Per-user locations the caller read from the environment; an empty or relative one counts as absent.
#[derive(Default)]
pub(crate) struct UserEnv {
    pub(crate) local_app_data: Option<OsString>,
    pub(crate) app_data: Option<OsString>,
    pub(crate) user_profile: Option<OsString>,
}

/// The layout and shortcut plans from the shipped installer parameters. Reads and creates nothing:
/// the layout check only looks at each folder's state.
pub(crate) fn layout_and_shortcuts(
    env: UserEnv,
) -> Result<(Option<first_run::Plan>, Option<ShortcutPlan>), Box<dyn std::error::Error>> {
    let config = InstallerConfig::defaults()?;
    let Some(root) = installer_apply::install_root(&config, env.local_app_data) else {
        return Ok((None, None));
    };
    let folders: Vec<PathBuf> = installer_apply::plan(&config, &root)
        .into_iter()
        .filter_map(|step| match step.kind {
            installer_apply::StepKind::PrivateFolder(path) => Some(path),
            _ => None,
        })
        .collect();
    let layout = first_run::plan(&folders, &[]);
    let shortcuts = configured_shortcuts(root, env.app_data, env.user_profile)?;
    Ok((Some(layout), shortcuts))
}

pub(crate) fn user_folders(
    root: PathBuf,
    app_data: Option<OsString>,
    user_profile: Option<OsString>,
) -> Option<UserFolders> {
    let absolute = |value: Option<OsString>| {
        value
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let (app_data, profile) = (absolute(app_data)?, absolute(user_profile)?);
    Some(UserFolders {
        start_menu_programs: app_data.join("Microsoft/Windows/Start Menu/Programs"),
        desktop: profile.join("Desktop"),
        install_root: root,
    })
}

pub(crate) fn configured_shortcuts(
    root: PathBuf,
    app_data: Option<OsString>,
    user_profile: Option<OsString>,
) -> Result<Option<ShortcutPlan>, crate::shortcuts::ShortcutError> {
    let Some(folders) = user_folders(root, app_data, user_profile) else {
        return Ok(None);
    };
    let settings = ShortcutSettings::from_installer_toml(INSTALLER_DEFAULTS)?;
    Ok(Some(plan_shortcuts(&settings, &folders, SHORTCUT_TARGET)?))
}

/// The launcher in the product root: `current` is a file, so no path goes through it.
const SHORTCUT_TARGET: &str = crate::install::LAUNCHER_FILE;

fn folder_steps(steps: &mut Vec<Step>, prefix: &str, plan: &first_run::Plan, settings: &Settings) {
    for (index, folder) in plan.folders.iter().enumerate() {
        let (action, consent) = match folder.state {
            FolderState::Present => continue,
            FolderState::Missing => (
                Action::CreatePrivateFolder,
                settings.consent_before_creating_folders,
            ),
            FolderState::Unusable(_) => (Action::BlockedFolder, false),
        };
        steps.push(step(
            format!("{prefix}.folder.{index}"),
            action,
            &folder.path,
            consent,
        ));
    }
}

fn step(id: String, action: Action, target: &Path, needs_consent: bool) -> Step {
    Step {
        id,
        action,
        target: target.display().to_string(),
        needs_backup: action.needs_backup(),
        needs_consent,
        reason: None,
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
