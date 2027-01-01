//! Adaptação de session.open para os parâmetros do host.

use crate::api::{ApiError, HarnessCatalog, Launcher};
use ads_adapter_claude as claude;
use ads_adapter_codex as codex;
use ads_contracts::CommandSessionOpenV1Params;
use ads_core::child_env::EnvPolicy;
use ads_core::gate::{AbsPath, GatePolicy};
use ads_core::tool_launch::{HostRules, process_env};
use ads_ptyhost::wire::OpenParams;
use std::collections::{BTreeMap, BTreeSet};
use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};

/// A validated work folder and its availability at startup.
pub struct Workdir {
    pub(crate) path: PathBuf,
    pub(crate) unavailable: bool,
}

pub struct ToolLauncher<C, X> {
    claude: claude::ClaudeConfig,
    codex: codex::CodexConfig,
    /// The parent environment after the `[env]` policy: credentials are never kept.
    child_env: BTreeMap<String, String>,
    missing_workdir_aliases: BTreeSet<String>,
    claude_probe: C,
    codex_probe: X,
    /// The role hook installed beside this program; whether it exists is checked at each opening.
    role_hook: Option<String>,
}

fn role_hook() -> Option<String> {
    let name = format!("{}{EXE_SUFFIX}", claude::ROLE_HOOK_PROGRAM);
    let path = std::env::current_exe().ok()?.with_file_name(name);
    let path = AbsPath::parse(path.to_str()?).ok()?;
    Some(path.to_string())
}

/// `[env]` and `[workdirs]` are shared by every tool, so their errors name no tool.
fn describe(tool: &str, shared: bool, error: impl std::fmt::Display) -> String {
    if shared {
        format!("invalid user configuration: {error}")
    } else {
        format!("invalid {tool} configuration: {error}")
    }
}

impl<C, X> ToolLauncher<C, X> {
    /// Work roots to pass to the audit log when opening or recovering it.
    pub fn workdirs(&self) -> Vec<PathBuf> {
        self.claude
            .workdirs()
            .map(|dir| dir.as_str().into())
            .collect()
    }

    /// The configured account profile folders of every tool.
    pub fn profile_dirs(&self) -> Vec<PathBuf> {
        self.claude
            .profiles()
            .chain(self.codex.profiles())
            .map(|profile| profile.directory().as_str().into())
            .collect()
    }

    /// Records unavailable folders for the catalog and session openings until the next startup.
    pub fn check_workdirs(&mut self, mut warn: impl FnMut(&str)) -> Vec<Workdir> {
        self.missing_workdir_aliases.clear();
        // Both iterators follow the same ordered configuration map.
        self.claude
            .workdir_aliases()
            .zip(self.claude.workdirs())
            .map(|(alias, dir)| {
                let path = PathBuf::from(dir.as_str());
                let unavailable = !std::fs::canonicalize(&path)
                    .and_then(std::fs::metadata)
                    .is_ok_and(|metadata| metadata.is_dir());
                if unavailable {
                    self.missing_workdir_aliases.insert(alias.to_owned());
                    warn(&format!(
                        "ads-daemon: work folder unavailable at startup: {alias}"
                    ));
                }
                Workdir { path, unavailable }
            })
            .collect()
    }

    pub fn from_process_env(
        overrides: &str,
        host: HostRules,
        claude_probe: C,
        codex_probe: X,
    ) -> Result<Self, String> {
        Self::with_env(overrides, host, claude_probe, codex_probe, |policy| {
            policy.child_env(process_env(policy))
        })
    }

    /// Filters `parent_env` once; only the result is kept. Paths and names are judged by the
    /// rules of `host`, [`HostRules::host`] outside tests.
    pub fn from_toml_str<I, K, V>(
        overrides: &str,
        host: HostRules,
        parent_env: I,
        claude_probe: C,
        codex_probe: X,
    ) -> Result<Self, String>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self::with_env(overrides, host, claude_probe, codex_probe, |policy| {
            policy.child_env(parent_env)
        })
    }

    fn with_env(
        overrides: &str,
        host: HostRules,
        claude_probe: C,
        codex_probe: X,
        child_env: impl FnOnce(&EnvPolicy) -> BTreeMap<String, String>,
    ) -> Result<Self, String> {
        use claude::ConfigError as A;
        use codex::ConfigError as B;
        // The daemon passes a rebuilt subset of the user's file: line numbers would point to
        // the wrong place, so they are dropped.
        let claude = claude::ClaudeConfig::from_toml_str(overrides, host).map_err(|error| {
            let shared = matches!(
                error,
                A::Env(_)
                    | A::Alias(_)
                    | A::Workdir { .. }
                    | A::WorkdirTooLong(_)
                    | A::WorkdirIsRoot(_)
                    | A::WorkdirOtherSystem(_)
            );
            let error = match error {
                A::Toml { .. } => A::Toml { line: None },
                other => other,
            };
            describe(claude::HARNESS_ID, shared, error)
        })?;
        let codex = codex::CodexConfig::from_toml_str(overrides, host).map_err(|error| {
            let shared = matches!(
                error,
                B::Env(_)
                    | B::Alias(_)
                    | B::Workdir { .. }
                    | B::WorkdirTooLong(_)
                    | B::WorkdirIsRoot(_)
                    | B::WorkdirOtherSystem(_)
            );
            let error = match error {
                B::Toml { .. } => B::Toml { line: None },
                other => other,
            };
            describe(codex::HARNESS_ID, shared, error)
        })?;
        if claude.env() != codex.env() {
            return Err("invalid user configuration: tools disagree on `[env]`".into());
        }
        if claude.has_overlapping_profiles(&codex) {
            return Err(
                "invalid user configuration: account profile folders overlap across tools".into(),
            );
        }
        let child_env = child_env(claude.env());
        Ok(Self {
            claude,
            codex,
            child_env,
            missing_workdir_aliases: BTreeSet::new(),
            claude_probe,
            codex_probe,
            role_hook: role_hook(),
        })
    }
}

impl<C, X> Launcher for ToolLauncher<C, X>
where
    C: claude::Probe + Send + Sync + 'static,
    X: codex::Probe + Send + Sync + 'static,
{
    fn prepare(&self, request: &CommandSessionOpenV1Params) -> Result<OpenParams, ApiError> {
        // Already filtered; the adapters apply the same policy again, which keeps it unchanged.
        let env = self
            .child_env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()));
        let opened = match request.harness.as_str() {
            claude::HARNESS_ID => {
                let hook = self.role_hook.as_deref();
                claude::open_with_role(&self.claude, request, env, &self.claude_probe, hook)
                    .map_err(|error| match error {
                        claude::LaunchError::Disabled => ApiError::HarnessNotConfigured,
                        _ => ApiError::Invalid,
                    })
            }
            codex::HARNESS_ID => {
                codex::open_with_role(&self.codex, request, env, &self.codex_probe).map_err(
                    |error| match error {
                        codex::LaunchError::Disabled => ApiError::HarnessNotConfigured,
                        _ => ApiError::Invalid,
                    },
                )
            }
            _ => Err(ApiError::Invalid),
        }?;
        if self
            .missing_workdir_aliases
            .contains(request.workdir_alias.as_str())
        {
            return Err(ApiError::Invalid);
        }
        Ok(opened)
    }

    fn catalog(&self) -> HarnessCatalog {
        let harnesses = [
            (claude::HARNESS_ID, self.claude.program().is_some()),
            (codex::HARNESS_ID, self.codex.program().is_some()),
        ]
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(id, _)| id.to_owned())
        .collect();
        // `[workdirs]` is shared, so both adapters hold the same aliases.
        HarnessCatalog {
            harnesses,
            workdir_aliases: self
                .claude
                .workdir_aliases()
                .filter(|alias| !self.missing_workdir_aliases.contains(*alias))
                .map(str::to_owned)
                .collect(),
            missing_workdir_aliases: self.missing_workdir_aliases.iter().cloned().collect(),
        }
    }
}

impl<C, X> ToolLauncher<C, X>
where
    C: claude::Probe,
    X: codex::Probe,
{
    /// Binds actions to the working folder used to open this session on the host. The state of
    /// the product is denied as a target whatever `policy` says.
    pub fn session_gate(
        &self,
        opened: &OpenParams,
        policy: GatePolicy,
        product: &crate::audit::ProductLog,
        fence: &Path,
    ) -> Result<crate::gate::SessionGate, String> {
        let cwd = opened
            .cwd
            .as_ref()
            .ok_or("session has no configured working folder")?;
        let root = AbsPath::parse(cwd.as_str()).map_err(|error| error.to_string())?;
        // A configured path may be an alias on disk as well. Protect both spellings.
        let mut roots = Vec::new();
        for dir in self.claude.workdirs() {
            for path in [
                Some(dir.as_str().to_owned()),
                self.claude_probe.resolve_workdir(dir.as_str()),
                self.codex_probe.resolve_workdir(dir.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                let path = AbsPath::parse(&path).map_err(|error| error.to_string())?;
                if !roots.contains(&path) {
                    roots.push(path);
                }
            }
        }
        crate::gate::SessionGate::new(root, roots, policy, product, fence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CodexFiles;

    impl codex::Probe for CodexFiles {
        fn is_file(&self, _: &str) -> bool {
            true
        }

        fn is_dir(&self, _: &str) -> bool {
            true
        }
    }

    fn codex_launcher(role: &str) -> ToolLauncher<Found, CodexFiles> {
        ToolLauncher::from_toml_str(
            &format!(
                "[workdirs]\nscratch = 'C:/work'\n[tools.codex]\nprogram = 'C:/bin/codex.exe'\n{role}\nargs = ['--verbose']"
            ),
            HostRules::WINDOWS,
            Vec::<(String, String)>::new(),
            Found(true),
            CodexFiles,
        )
        .unwrap()
    }

    fn codex_request() -> CommandSessionOpenV1Params {
        serde_json::from_value(serde_json::json!({
            "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
            "session_id": "s1", "harness": "codex", "workdir_alias": "scratch",
            "cols": 80, "rows": 24,
        }))
        .unwrap()
    }

    #[test]
    fn codex_audit_role_receives_read_only_sandbox_arguments() {
        let opened = codex_launcher("role = 'audit'")
            .prepare(&codex_request())
            .unwrap();
        assert_eq!(
            opened
                .args
                .iter()
                .map(|arg| arg.as_str())
                .collect::<Vec<_>>(),
            ["--sandbox", "read-only", "--verbose"]
        );
    }

    #[test]
    fn codex_publish_role_is_rejected() {
        let error = codex_launcher("role = 'worker'\ncan_publish = true")
            .prepare(&codex_request())
            .unwrap_err();
        assert!(matches!(error, ApiError::Invalid));
    }

    #[test]
    fn codex_unroled_launch_keeps_normal_arguments() {
        let opened = codex_launcher("").prepare(&codex_request()).unwrap();
        assert_eq!(
            opened
                .args
                .iter()
                .map(|arg| arg.as_str())
                .collect::<Vec<_>>(),
            ["--verbose"]
        );
    }

    #[test]
    fn codex_roles_without_an_enforceable_limit_are_listed_but_do_not_open() {
        for role in ["worker", "coordinator", "one_off"] {
            let launcher = codex_launcher(&format!("role = '{role}'"));
            assert_eq!(launcher.catalog().harnesses, ["codex"], "{role}");
            let opened = launcher.prepare(&codex_request());
            assert!(matches!(opened, Err(ApiError::Invalid)), "{role}");
        }
    }

    #[test]
    fn launcher_configuration_refuses_credentials_before_a_session_exists() {
        let drive = if cfg!(windows) { "C:" } else { "" };
        for (setting, key) in [
            ("allow = ['AWS_PROFILE']", "env.allow"),
            ("set = { AWS_PROFILE = 'fixture' }", "env.set"),
        ] {
            let error = ToolLauncher::from_toml_str(
                &format!("[env]\n{setting}\n[accounts.claude.primary]\nprofile_dir = '{drive}/profiles/primary'"),
                HostRules::host(),
                [("AWS_PROFILE", "fixture")],
                claude::DiskProbe,
                codex::DiskProbe,
            )
            .err();
            assert_eq!(
                error.as_deref(),
                Some(
                    format!("invalid user configuration: denied variable name at `{key}` entry 0")
                        .as_str()
                )
            );
        }
    }

    /// Finds everything, except the role hook when false.
    struct Found(bool);

    impl claude::Probe for Found {
        fn is_file(&self, path: &str) -> bool {
            self.0 || !path.contains(claude::ROLE_HOOK_PROGRAM)
        }
        fn is_dir(&self, _: &str) -> bool {
            true
        }
    }

    #[test]
    fn a_role_reaches_the_host_with_the_hook_beside_the_daemon_or_not_at_all() {
        let root = if cfg!(windows) { "C:" } else { "" };
        let overrides = format!(
            "[workdirs]\nscratch = '{root}/work'\n[tools.claude]\nprogram = '{root}/bin/tool'\nrole = 'worker'\n"
        );
        let request = serde_json::from_value(serde_json::json!({
            "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
            "session_id": "s1", "harness": "claude", "workdir_alias": "scratch",
            "cols": 80, "rows": 24,
        }))
        .unwrap();
        let prepare = |hook| {
            ToolLauncher::from_toml_str(
                &overrides,
                HostRules::host(),
                Vec::<(String, String)>::new(),
                Found(hook),
                codex::DiskProbe,
            )
            .unwrap()
            .prepare(&request)
        };
        let opened = prepare(true).ok().unwrap();
        let settings: serde_json::Value = serde_json::from_str(opened.args[1].as_str()).unwrap();
        let command = &settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"];
        assert_eq!(command.as_str(), Some(role_hook().unwrap().as_str()));
        assert!(matches!(prepare(false), Err(ApiError::Invalid)));
    }

    #[test]
    fn tools_reject_overlapping_profile_folders() {
        let drive = if cfg!(windows) { "C:" } else { "" };
        for second in ["profiles/./main", "profiles/main/nested"] {
            let overrides = format!(
                "[accounts.claude.a]\nprofile_dir = '{drive}/profiles/main'\n[accounts.codex.b]\nprofile_dir = '{drive}/{second}'"
            );
            let error = ToolLauncher::from_toml_str(
                &overrides,
                HostRules::host(),
                Vec::<(String, String)>::new(),
                claude::DiskProbe,
                codex::DiskProbe,
            )
            .err()
            .unwrap();
            assert_eq!(
                error, "invalid user configuration: account profile folders overlap across tools",
                "{second}"
            );
        }
    }

    #[test]
    fn a_root_folder_is_reported_as_a_shared_error() {
        let error = ToolLauncher::from_toml_str(
            "[workdirs]\nscratch = '/'\n",
            HostRules::POSIX,
            Vec::<(String, String)>::new(),
            claude::DiskProbe,
            codex::DiskProbe,
        )
        .err()
        .unwrap();
        assert_eq!(
            error,
            "invalid user configuration: folder at entry 0 is a drive root"
        );
    }

    #[test]
    fn a_path_written_for_another_system_is_refused_at_load() {
        for (host, profile, folder, program) in [
            (
                HostRules::WINDOWS,
                "C:/profiles/primary",
                "/work",
                "/usr/bin/tool",
            ),
            (
                HostRules::POSIX,
                "/profiles/primary",
                r"C:\work",
                r"C:\tools\tool.exe",
            ),
        ] {
            let error = |text: String| {
                ToolLauncher::from_toml_str(
                    &format!("{text}[accounts.codex.primary]\nprofile_dir = '{profile}'"),
                    host,
                    Vec::<(String, String)>::new(),
                    claude::DiskProbe,
                    codex::DiskProbe,
                )
                .err()
                .unwrap()
            };
            assert_eq!(
                error(format!("[workdirs]\nscratch = '{folder}'\n")),
                "invalid user configuration: folder at entry 0 is written for another operating system"
            );
            assert_eq!(
                error(format!("[tools.codex]\nprogram = '{program}'\n")),
                "invalid codex configuration: program path is written for another operating system"
            );
        }
    }

    #[test]
    fn only_the_filtered_environment_is_kept() {
        let launcher = ToolLauncher::from_toml_str(
            "",
            HostRules::host(),
            [
                ("PATH", "p"),
                ("ANTHROPIC_API_KEY", "sentinel"),
                ("GH_TOKEN", "sentinel"),
                ("UNLISTED", "sentinel"),
            ],
            claude::DiskProbe,
            codex::DiskProbe,
        )
        .unwrap();
        assert_eq!(
            launcher.child_env,
            BTreeMap::from(
                [
                    ("PATH", "p"),
                    ("TERM", "xterm-256color"),
                    ("COLORTERM", "truecolor"),
                ]
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
            )
        );
    }
}
