//! Builds the `--powershell-check` report from `PATH` and the file system, changing nothing.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use serde::Serialize;

const PWSH: &str = "pwsh.exe";
const STORE_ALIAS_DIR: &str = "WindowsApps";
const INSTALL_VERSION_DIRS: [&str; 2] = ["7", "7-preview"];
pub(crate) const STORE_ALIAS_MESSAGE: &str = "pwsh on PATH is only the Store alias and no PowerShell is installed under Program Files; the Codex sandbox cannot start it. Install PowerShell 7 with the MSI or winget.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Ready,
    StoreAliasOnly,
    NotFound,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::StoreAliasOnly => "store_alias_only",
            Self::NotFound => "not_found",
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub(crate) status: Status,
    pub(crate) path_resolves_to: Option<PathBuf>,
    pub(crate) program_files_install: Option<PathBuf>,
    pub(crate) message: &'static str,
}

/// Where to look; injected so tests never touch the real machine.
pub(crate) struct Probe<'a> {
    pub(crate) path_var: Option<OsString>,
    pub(crate) program_files: Vec<PathBuf>,
    pub(crate) is_file: &'a dyn Fn(&Path) -> bool,
}

pub(crate) fn is_store_alias(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(STORE_ALIAS_DIR))
    })
}

pub(crate) fn check(probe: &Probe) -> Report {
    let on_path: Vec<PathBuf> = probe
        .path_var
        .iter()
        .flat_map(env::split_paths)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(PWSH))
        .filter(|candidate| (probe.is_file)(candidate))
        .collect();
    let installed = probe.program_files.iter().find_map(|root| {
        INSTALL_VERSION_DIRS
            .iter()
            .map(|version| root.join("PowerShell").join(version).join(PWSH))
            .find(|candidate| (probe.is_file)(candidate))
    });
    let first = on_path.first().cloned();
    let (status, message) = if installed.is_some() || on_path.iter().any(|p| !is_store_alias(p)) {
        (
            Status::Ready,
            "PowerShell is available outside the Store alias.",
        )
    } else if first.is_some() {
        (Status::StoreAliasOnly, STORE_ALIAS_MESSAGE)
    } else {
        (
            Status::NotFound,
            "No pwsh was found on PATH or under Program Files.",
        )
    };
    Report {
        status,
        path_resolves_to: first,
        program_files_install: installed,
        message,
    }
}

pub(crate) fn run_command() -> Report {
    let program_files = ["ProgramFiles", "ProgramW6432"]
        .iter()
        .filter_map(|name| env::var_os(name).map(PathBuf::from))
        .collect();
    check(&Probe {
        path_var: env::var_os("PATH"),
        program_files,
        is_file: &|path| path.is_file(),
    })
}

#[cfg(test)]
#[path = "powershell_check_tests.rs"]
mod tests;
