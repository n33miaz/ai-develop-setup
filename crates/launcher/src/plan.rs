//! Composes the installer dry-run report from the step plans that exist today.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::first_run::{self, FolderState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    VerifyPackage,
    CreatePrivateFolder,
    /// Reported only: the folder cannot be used and nothing will be done to it.
    BlockedFolder,
}

impl Action {
    /// True when the step would change or replace something that already exists.
    pub(crate) fn needs_backup(self) -> bool {
        match self {
            Action::VerifyPackage | Action::CreatePrivateFolder | Action::BlockedFolder => false,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Report {
    pub(crate) steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct Settings {
    pub(crate) dry_run: bool,
    pub(crate) consent_before_creating_folders: bool,
}

impl Settings {
    pub(crate) fn parse(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }
}

/// What the caller knows. A missing input leaves its steps out of the report.
pub(crate) struct Inputs<'a> {
    pub(crate) package_root: Option<&'a Path>,
    pub(crate) first_run: Option<&'a first_run::Plan>,
}

/// Pure: returns the ordered steps and touches nothing.
pub(crate) fn compose(inputs: &Inputs, settings: &Settings) -> Report {
    let mut steps = Vec::new();
    if let Some(root) = inputs.package_root {
        steps.push(step(
            "verify_package".into(),
            Action::VerifyPackage,
            root,
            false,
        ));
    }
    if let Some(plan) = inputs.first_run {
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
                format!("first_run.folder.{index}"),
                action,
                &folder.path,
                consent,
            ));
        }
    }
    Report { steps }
}

fn step(id: String, action: Action, target: &Path, needs_consent: bool) -> Step {
    Step {
        id,
        action,
        target: target.display().to_string(),
        needs_backup: action.needs_backup(),
        needs_consent,
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
