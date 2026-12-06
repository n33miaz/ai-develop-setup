//! Plans the first run: which private folders are missing and which tools report no usable status.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use ads_contracts::EventAccountStatusObservedV1Data;
use ads_private_dir::ControlDir;

use crate::vault_check::{self, VaultProbe, VaultReadiness};

/// Where a tool's status comes from. Implementations use only the status command of the tool
/// and return the allowed metadata; they never open credential material or run login or logout.
pub(crate) trait StatusSource {
    fn harness(&self) -> &str;
    /// `None` when the tool is absent or does not report a status.
    fn read(&self) -> Option<EventAccountStatusObservedV1Data>;
    /// Fixed label of why the last `read` gave no status, when the source knows.
    fn unavailable_reason(&self) -> Option<&'static str> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FolderState {
    Present,
    Missing,
    /// Not touched: the path is relative, is not a plain private folder, or could not be created.
    Unusable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderCheck {
    pub(crate) path: PathBuf,
    pub(crate) state: FolderState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolState {
    LoggedIn,
    NotLoggedIn,
    NoStatus,
}

impl ToolState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::LoggedIn => "logged_in",
            Self::NotLoggedIn => "not_logged_in",
            Self::NoStatus => "no_status",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolCheck {
    pub(crate) harness: String,
    pub(crate) state: ToolState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) folders: Vec<FolderCheck>,
    pub(crate) tools: Vec<ToolCheck>,
    /// `None` when the plan was made without a vault probe.
    pub(crate) vault: Option<VaultReadiness>,
}

impl Plan {
    pub(crate) fn is_complete(&self) -> bool {
        self.folders
            .iter()
            .all(|folder| folder.state == FolderState::Present)
            && self
                .tools
                .iter()
                .all(|tool| tool.state == ToolState::LoggedIn)
            && self.vault_to_attend().is_none()
    }

    /// The vault result when the vault was probed and is not ready.
    pub(crate) fn vault_to_attend(&self) -> Option<&VaultReadiness> {
        self.vault.as_ref().filter(|vault| !vault.is_ready())
    }

    pub(crate) fn missing_folders(&self) -> Vec<&Path> {
        self.folders
            .iter()
            .filter(|folder| folder.state != FolderState::Present)
            .map(|folder| folder.path.as_path())
            .collect()
    }

    pub(crate) fn tools_to_attend(&self) -> Vec<&str> {
        self.tools
            .iter()
            .filter(|tool| tool.state != ToolState::LoggedIn)
            .map(|tool| tool.harness.as_str())
            .collect()
    }
}

/// Dry run: reports what is missing and creates nothing.
pub(crate) fn plan(folders: &[PathBuf], tools: &[&dyn StatusSource]) -> Plan {
    Plan {
        folders: folders
            .iter()
            .map(|path| FolderCheck {
                path: path.clone(),
                state: folder_state(path),
            })
            .collect(),
        tools: tools.iter().map(|tool| tool_check(*tool)).collect(),
        vault: None,
    }
}

/// Like [`plan`], and also records whether the operating system vault answers.
pub(crate) fn plan_with_vault(
    folders: &[PathBuf],
    tools: &[&dyn StatusSource],
    vault: &dyn VaultProbe,
) -> Plan {
    Plan {
        vault: Some(vault_check::check(vault)),
        ..plan(folders, tools)
    }
}

/// Creates the folders the plan found missing, each private to the current user, then plans
/// again. Ancestors that do not exist yet are created first, privately at every level created.
/// Folders that exist are never changed and nothing inside them is opened. A folder
/// still missing after a failed creation is `Unusable` with that error.
pub(crate) fn apply(folders: &[PathBuf], tools: &[&dyn StatusSource]) -> Plan {
    let failures: Vec<Option<io::Error>> = folders
        .iter()
        .map(|path| match folder_state(path) {
            FolderState::Missing => create_private(path).err(),
            _ => None,
        })
        .collect();
    let mut result = plan(folders, tools);
    for (folder, failure) in result.folders.iter_mut().zip(failures) {
        if let (FolderState::Missing, Some(error)) = (&folder.state, failure) {
            folder.state = FolderState::Unusable(error.to_string());
        }
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ensured {
    Created,
    AlreadyPresent,
}

/// Creates one private folder when it is missing and reports why it could not when it is unusable.
pub(crate) fn ensure_folder(path: &Path) -> Result<Ensured, String> {
    match folder_state(path) {
        FolderState::Present => Ok(Ensured::AlreadyPresent),
        FolderState::Unusable(reason) => Err(reason),
        FolderState::Missing => {
            create_private(path).map_err(|error| error.to_string())?;
            match folder_state(path) {
                FolderState::Present => Ok(Ensured::Created),
                FolderState::Unusable(reason) => Err(reason),
                FolderState::Missing => Err("folder was not created".into()),
            }
        }
    }
}

/// Whether `path` is a folder private to the current user. Creates nothing.
pub(crate) fn is_private_folder(path: &Path) -> bool {
    folder_state(path) == FolderState::Present
}

fn folder_state(path: &Path) -> FolderState {
    if !path.is_absolute() {
        return FolderState::Unusable("path must be absolute".into());
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => FolderState::Missing,
        Err(error) => FolderState::Unusable(error.to_string()),
        Ok(_) => match ControlDir::open_user_owned(path, false) {
            Ok(_) => FolderState::Present,
            Err(error) => FolderState::Unusable(error.to_string()),
        },
    }
}

fn create_private(path: &Path) -> io::Result<()> {
    for ancestor in missing_ancestors(path)?.iter().rev() {
        ControlDir::open_user_owned(ancestor, true)
            .map(drop)
            .map_err(|error| during("parent folder", error))?;
    }
    ControlDir::open_user_owned(path, true)
        .map(drop)
        .map_err(|error| during("private folder", error))
}

/// The ancestors of `path` that do not exist yet, closest first. An ancestor that exists but is
/// not a plain folder ends the walk with an error, as nothing private could be built under it.
fn missing_ancestors(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut missing = Vec::new();
    let mut next = path.parent();
    while let Some(ancestor) = next {
        match fs::symlink_metadata(ancestor) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(ancestor.to_path_buf());
                next = ancestor.parent();
            }
            Err(error) => return Err(during("parent folder", error)),
            Ok(metadata) if !metadata.file_type().is_dir() => {
                let error = io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} is not a folder", ancestor.display()),
                );
                return Err(during("parent folder", error));
            }
            Ok(_) => break,
        }
    }
    Ok(missing)
}

fn during(stage: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("could not create {stage}: {error}"))
}

/// What the tool's status command reports. Only the status metadata is read.
pub(crate) fn tool_state(source: &dyn StatusSource) -> ToolState {
    match source.read() {
        None => ToolState::NoStatus,
        Some(status) if status.logged_in => ToolState::LoggedIn,
        Some(_) => ToolState::NotLoggedIn,
    }
}

fn tool_check(source: &dyn StatusSource) -> ToolCheck {
    ToolCheck {
        harness: source.harness().to_owned(),
        state: tool_state(source),
    }
}

#[cfg(test)]
#[path = "first_run_tests.rs"]
mod tests;
