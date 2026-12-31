//! Turns a session request into the terminal host's open parameters. The requester picks only
//! the tool, the folder alias and the size; everything that runs comes from [`ToolConfig`].

use std::fmt;
use std::path::Path;

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsCols as Cols,
    ContractPtyHostRequestV1SessionOpenParamsCwd as Cwd,
    ContractPtyHostRequestV1SessionOpenParamsProgram as Program,
    ContractPtyHostRequestV1SessionOpenParamsRows as Rows,
};

use super::{Harness, Mode, ToolConfig};
use crate::child_env::EnvPolicy;
use crate::gate::{AbsPath, PathStyle};

/// Checks whether the configured program and working folder exist.
pub trait Probe {
    fn is_file(&self, path: &str) -> bool;
    fn is_dir(&self, path: &str) -> bool;

    fn resolve_file(&self, path: &str) -> Option<String> {
        self.is_file(path).then(|| path.to_owned())
    }

    fn resolve_workdir(&self, path: &str) -> Option<String> {
        self.is_dir(path).then(|| path.to_owned())
    }
}

/// The real file system. A path absolute only in the other system's style is never found: on
/// Windows `/x` is relative to the current drive, and elsewhere `C:\x` is a relative name. The
/// configuration already refuses such a path when it loads; this check stays as a second guard.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiskProbe;

impl Probe for DiskProbe {
    fn is_file(&self, path: &str) -> bool {
        absolute_on(path, host_style()) && Path::new(path).is_file()
    }

    fn is_dir(&self, path: &str) -> bool {
        absolute_on(path, host_style()) && Path::new(path).is_dir()
    }

    fn resolve_file(&self, path: &str) -> Option<String> {
        let (target, parsed) = resolved_local(path)?;
        target.is_file().then(|| parsed.to_string())
    }

    fn resolve_workdir(&self, path: &str) -> Option<String> {
        let (target, parsed) = resolved_local(path)?;
        (!parsed.is_root() && target.is_dir()).then(|| parsed.to_string())
    }
}

fn resolved_local(path: &str) -> Option<(std::path::PathBuf, AbsPath)> {
    if !absolute_on(path, host_style()) {
        return None;
    }
    let target = std::fs::canonicalize(path).ok()?;
    let parsed = parse_local_target(&target)?;
    Some((target, parsed))
}

fn parse_local_target(path: &Path) -> Option<AbsPath> {
    let text = path.to_str()?;
    #[cfg(windows)]
    let text = {
        use std::path::{Component, Prefix};
        match path.components().next()? {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(_) => text,
                Prefix::VerbatimDisk(_) => text.strip_prefix(r"\\?\")?,
                _ => return None,
            },
            _ => return None,
        }
    };
    AbsPath::parse(text)
        .ok()
        .filter(|parsed| parsed.style() == host_style())
}

const fn host_style() -> PathStyle {
    if cfg!(windows) {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    }
}

/// Whether `path` is a literal absolute path in `style`, written as the configuration keeps it.
fn absolute_on(path: &str, style: PathStyle) -> bool {
    AbsPath::parse(path).is_ok_and(|parsed| parsed.style() == style && parsed.to_string() == path)
}

/// Why no session is opened. Carries no path, value or variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    /// The request names another tool.
    UnknownHarness,
    /// The program path is empty in the configuration.
    Disabled,
    /// The configured program is not an existing file.
    ProgramMissing,
    /// The alias is not in the configuration.
    UnknownWorkdir,
    /// The configured folder is not an existing folder.
    WorkdirMissing,
    /// A size the terminal host does not accept.
    Size,
    /// A role is configured and nothing can enforce it: the program that checks it was not
    /// found, or the adapter has no check for that role.
    RoleHookMissing,
    /// A role is configured and the program or an argument could leave its check out.
    RoleHookBypassed,
    /// The adapter cannot safely apply a requested publish permission.
    RolePublishUnsupported,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownHarness => "unknown tool",
            Self::Disabled => "tool is off",
            Self::ProgramMissing => "configured program not found",
            Self::UnknownWorkdir => "unknown folder alias",
            Self::WorkdirMissing => "configured folder not found",
            Self::Size => "invalid terminal size",
            Self::RoleHookMissing => "no check available for the configured role",
            Self::RoleHookBypassed => "configured program or argument could skip role enforcement",
            Self::RolePublishUnsupported => "publish permission is unsupported for this tool",
        })
    }
}

impl std::error::Error for LaunchError {}

/// The open parameters for `request`, or why there are none. Pure apart from `probe`.
///
/// `parent_env` is the environment of the calling process; only what the policy allows reaches
/// the child.
pub fn open_params<I, K, V>(
    config: &ToolConfig<impl Harness>,
    request: &CommandSessionOpenV1Params,
    parent_env: I,
    probe: &impl Probe,
) -> Result<OpenParams, LaunchError>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    if request.harness.as_str() != config.harness_id() {
        return Err(LaunchError::UnknownHarness);
    }
    match config.mode() {
        Mode::Interactive => {}
    }
    let program = config.program().ok_or(LaunchError::Disabled)?;
    let program = probe
        .resolve_file(program.as_str())
        .and_then(|path| Program::new(path).ok())
        .ok_or(LaunchError::ProgramMissing)?;
    let cwd = config
        .workdir(&request.workdir_alias)
        .ok_or(LaunchError::UnknownWorkdir)?;
    let cwd = probe
        .resolve_workdir(cwd.as_str())
        .and_then(|path| Cwd::new(path).ok())
        .ok_or(LaunchError::WorkdirMissing)?;
    Ok(OpenParams {
        session_id: request.session_id.clone(),
        program,
        args: config.args().to_vec(),
        // Always set: without it the host would use its own current folder.
        cwd: Some(cwd),
        env: config.env().child_env(parent_env),
        cols: Cols::new(request.cols.get()).map_err(|_| LaunchError::Size)?,
        rows: Rows::new(request.rows.get()).map_err(|_| LaunchError::Size)?,
    })
}

/// Reads only the allowed values from the current environment, using native name lookup.
pub fn process_env(policy: &EnvPolicy) -> Vec<(String, String)> {
    policy.read_parent_env(|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_path_in_the_style_of_the_system_is_looked_up() {
        for (path, style, other) in [
            (r"C:\Tools\tool.exe", PathStyle::Windows, PathStyle::Posix),
            (
                r"C:\Program Files\work dir",
                PathStyle::Windows,
                PathStyle::Posix,
            ),
            ("/usr/local/bin/tool", PathStyle::Posix, PathStyle::Windows),
            (
                "/home/someone/work dir",
                PathStyle::Posix,
                PathStyle::Windows,
            ),
        ] {
            assert!(absolute_on(path, style), "{path}");
            assert!(!absolute_on(path, other), "{path}");
        }
        // Not written as the configuration keeps it: never looked up.
        for path in [
            "c:/Tools/tool.exe",
            "/usr//bin",
            r"\\?\C:\x",
            "tool.exe",
            "",
        ] {
            assert!(!absolute_on(path, PathStyle::Windows), "{path}");
            assert!(!absolute_on(path, PathStyle::Posix), "{path}");
        }
    }

    #[test]
    fn the_disk_probe_does_not_find_a_folder_written_for_the_other_system() {
        if cfg!(windows) {
            // The current folder without its drive, written `/a/b`, resolves against the current
            // drive, so it exists whichever drive the checkout is on.
            // Canonical and parsed, as the configuration keeps it: a short name or a lowercase
            // drive letter in the current folder would make the probe refuse the text.
            let here = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
            let here = here.display().to_string();
            let here = AbsPath::parse(here.strip_prefix(r"\\?\").unwrap_or(&here))
                .unwrap()
                .to_string();
            let posix = here.get(2..).unwrap_or_default().replace('\\', "/");
            assert!(DiskProbe.is_dir(&here), "{here}");
            assert!(Path::new(&posix).is_dir(), "{posix}");
            assert!(!DiskProbe.is_dir(&posix), "{posix}");
        } else {
            assert!(DiskProbe.is_dir("/"));
            assert!(!DiskProbe.is_dir(r"C:\"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_resolved_targets_accept_only_local_drive_prefixes() {
        for path in [r"C:\work", r"\\?\C:\work"] {
            let parsed = parse_local_target(Path::new(path)).unwrap();
            assert!(!parsed.is_root());
            assert_eq!(parsed.to_string(), r"C:\work");
        }
        assert!(parse_local_target(Path::new(r"\\?\C:\")).unwrap().is_root());
        for path in [
            r"\\server\share\work",
            r"\\?\UNC\server\share\work",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\work",
            r"\\.\C:\work",
        ] {
            assert!(parse_local_target(Path::new(path)).is_none(), "{path}");
        }
    }
}
