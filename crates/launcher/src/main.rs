//! Supervises the daemon and terminal host for one installation.

mod activation_check;
mod build_order;
mod console;
mod daemon_check;
mod doctor;
// `apply` and the plan summaries are only used by tests until a status source is wired.
#[allow(dead_code)]
mod first_run;
mod host_tuning;
#[cfg(test)]
mod host_tuning_tests;
mod install;
mod install_command;
mod installer_apply;
mod installer_config;
#[cfg(test)]
mod installer_defaults_tests;
#[cfg(test)]
mod installer_e2e_tests;
mod journal;
mod plan;
mod powershell_check;
mod rollback;
#[allow(dead_code)]
mod shortcuts;
mod supervisor;
mod tool_status;
mod uninstall;
mod uninstall_apply;
mod uninstall_command;
mod update_command;
mod vault_check;
mod verify;

use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{Duration, Instant},
};

use ads_child_env::{EnvLayer, EnvPolicy, HARNESSES_TOML, NameCase};
use serde::Deserialize;

const USAGE: &str = "usage: ads-launcher [--check-ready <seconds>] [--config <file>] | --install --package <dir> [--manifest <file>] [--public-key <file>] | --installer-plan [--package <dir> [--manifest <file>] [--public-key <file>] [--config <file>]] | --installer-apply (--consent | --dry-run) [--package <dir> [--manifest <file>] [--public-key <file>]] | --update (--consent | --dry-run) [--allow-downgrade] --package <dir> [--manifest <file>] [--public-key <file>] | --rollback-apply (--consent | --dry-run) | --uninstall | --uninstall-plan | --uninstall-apply --consent | --powershell-check | --doctor | --version";
const DAEMON_LOCK_FILE: &str = "daemon.lock";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(skip)]
    readiness_deadline: Option<Instant>,
    /// The daemon leaves the user's storage closed; only the check after an update sets it.
    #[serde(skip)]
    without_storage: bool,
    daemon_program: PathBuf,
    shell_program: PathBuf,
    shell_autostart: bool,
    shell_width: u16,
    shell_height: u16,
    shell_start_minimized: bool,
    shell_close_timeout_ms: u64,
    ptyhost_program: PathBuf,
    daemon_config: Option<PathBuf>,
    ptyhost_config: Option<PathBuf>,
    control_dir: PathBuf,
    lock_file: String,
    state_file: String,
    restart_file: String,
    stop_file: String,
    poll_ms: u64,
    restart_initial_ms: u64,
    restart_max_ms: u64,
    crash_window_ms: u64,
    crash_window_limit: usize,
    child_env_allow: Vec<String>,
    package_max_file_bytes: u64,
    package_max_total_bytes: u64,
}

impl Config {
    fn load(path: Option<&Path>) -> Result<Self, Box<dyn std::error::Error>> {
        let mut defaults: toml::Table =
            toml::from_str(include_str!("../../../defaults/launcher.toml"))?;
        for key in ["daemon_program", "ptyhost_program", "shell_program"] {
            let program = defaults[key].as_str().expect("default program name");
            defaults.insert(
                key.into(),
                format!("{program}{}", env::consts::EXE_SUFFIX).into(),
            );
        }
        if let Some(path) = path {
            let overrides: toml::Table = toml::from_str(&fs::read_to_string(path)?)
                .map_err(|_| io::Error::other("invalid launcher configuration TOML"))?;
            defaults.extend(overrides);
        }
        let config: Self = defaults
            .try_into()
            .map_err(|_| io::Error::other("unknown launcher setting or invalid setting type"))?;
        config.validate()?;
        config.validate_child_env()?;
        Ok(config)
    }

    fn validate(&self) -> io::Result<()> {
        if self.poll_ms == 0
            || self.restart_initial_ms == 0
            || self.restart_max_ms < self.restart_initial_ms
            || self.crash_window_ms == 0
            || self.crash_window_limit == 0
        {
            return Err(io::Error::other("invalid launcher interval or retry limit"));
        }
        if self.package_max_file_bytes == 0
            || self.package_max_total_bytes < self.package_max_file_bytes
        {
            return Err(io::Error::other("invalid package size limit"));
        }
        if self.shell_width == 0 || self.shell_height == 0 {
            return Err(io::Error::other("invalid shell window dimensions"));
        }
        let names = [
            &self.lock_file,
            &self.state_file,
            &self.restart_file,
            &self.stop_file,
        ];
        for (i, name) in names.iter().enumerate() {
            if name.is_empty()
                || name.starts_with('.')
                || name.ends_with('.')
                || name.contains("..")
                || name.as_str() == DAEMON_LOCK_FILE
                || reserved_control_name(name)
                || !name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
                })
                || names[..i].contains(name)
            {
                return Err(io::Error::other("invalid or repeated control filename"));
            }
        }
        if [
            &self.daemon_program,
            &self.shell_program,
            &self.ptyhost_program,
            &self.control_dir,
        ]
        .iter()
        .any(|path| path.as_os_str().is_empty())
        {
            return Err(io::Error::other("launcher paths must not be empty"));
        }
        Ok(())
    }

    fn package_limits(&self) -> verify::PackageLimits {
        verify::PackageLimits {
            max_file_bytes: self.package_max_file_bytes,
            max_total_bytes: self.package_max_total_bytes,
        }
    }

    fn desktop_enabled(&self) -> bool {
        cfg!(windows) && self.shell_autostart
    }

    fn validate_child_env(&self) -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Deserialize)]
        struct HarnessDefaults {
            env: EnvLayer,
        }

        let defaults: HarnessDefaults = toml::from_str(HARNESSES_TOML)?;
        let layer = EnvLayer {
            allow: Some(self.child_env_allow.clone()),
            set: Some(Default::default()),
            ..EnvLayer::default()
        };
        EnvPolicy::from_layers(&defaults.env, Some(&layer), NameCase::host())?;
        Ok(())
    }
}

/// Windows device names (with or without an extension or trailing spaces, any case) that cannot be file names.
pub(crate) fn reserved_control_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem_lower = stem.trim_end_matches(' ').to_lowercase();
    matches!(stem_lower.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            stem_lower.strip_prefix(prefix).is_some_and(|suffix| {
                let mut chars = suffix.chars();
                matches!(
                    (chars.next(), chars.next()),
                    (Some('0'..='9' | '¹' | '²' | '³'), None)
                )
            })
        })
}

fn child_command(program: &Path, allowed: &[String]) -> Command {
    let mut command = Command::new(program);
    command.env_clear().envs(
        allowed
            .iter()
            .filter_map(|name| env::var_os(name).map(|value| (name, value))),
    );
    command
}

fn add_config(command: &mut Command, flag: &str, base: &Path, path: Option<&Path>) {
    if let Some(path) = path {
        command.arg(flag).arg(base.join(path));
    }
}

/// Sends the control folder of an installed launcher to the product root and returns the folder
/// its programs come from. A loose or development launcher keeps both beside itself.
fn resolve_start(config: &mut Config, launcher_dir: &Path) -> io::Result<PathBuf> {
    let start = install::installed_start(launcher_dir, &install::protected_folders())?;
    let (root, programs) = match start {
        Some(start) => (start.root, start.programs),
        None => (launcher_dir.to_owned(), launcher_dir.to_owned()),
    };
    config.control_dir = root.join(&config.control_dir);
    Ok(programs)
}

fn installation_commands(
    config: &Config,
    install: &Path,
    config_base: &Path,
) -> (PathBuf, Command, Command) {
    let control = install.join(&config.control_dir);
    let mut daemon = child_command(
        &install.join(&config.daemon_program),
        &config.child_env_allow,
    );
    daemon
        .arg("--instance-lock")
        .arg(control.join(DAEMON_LOCK_FILE));
    if config.desktop_enabled() {
        daemon.arg("--desktop");
    }
    if config.without_storage {
        daemon.arg("--without-storage");
    }
    add_config(
        &mut daemon,
        "--config",
        config_base,
        config.daemon_config.as_deref(),
    );
    add_config(
        &mut daemon,
        "--host-config",
        config_base,
        config.ptyhost_config.as_deref(),
    );
    let mut host = child_command(
        &install.join(&config.ptyhost_program),
        &config.child_env_allow,
    );
    add_config(
        &mut host,
        "--config",
        config_base,
        config.ptyhost_config.as_deref(),
    );
    (control, daemon, host)
}

/// The desktop window, or its windowless probe when the run only checks readiness.
fn shell_command(config: &Config, install: &Path) -> Command {
    let mut shell = child_command(
        &install.join(&config.shell_program),
        &config.child_env_allow,
    );
    for name in &config.child_env_allow {
        if name.to_ascii_uppercase().starts_with("WEBVIEW2_") {
            shell.env_remove(name);
        }
    }
    if config.readiness_deadline.is_some() {
        shell.arg("--check-ready");
    } else {
        shell.args([
            config.shell_width.to_string(),
            config.shell_height.to_string(),
        ]);
        if config.shell_start_minimized {
            shell.arg("--minimized");
        }
    }
    shell
}

// A control path that is not a folder is left to the first-run plan, which reports it as blocked.
fn read_plan_overlay(control: &Path) -> io::Result<Option<String>> {
    if !control.is_dir() {
        return Ok(None);
    }
    match fs::read_to_string(control.join(plan::OVERLAY_FILE)) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

struct PackageArgs {
    root: PathBuf,
    manifest: Option<PathBuf>,
    public_key: Option<PathBuf>,
    config: Option<PathBuf>,
}

impl PackageArgs {
    /// The embedded release keys, or the configured key file, unless `--public-key` names one.
    fn trust(&mut self) -> Result<verify::Trust, Box<dyn std::error::Error>> {
        let exe = env::current_exe()?;
        let launcher_dir = exe.parent().ok_or("launcher has no folder")?;
        Ok(installer_config::InstallerConfig::defaults()?.trust(
            launcher_dir,
            self.public_key.take(),
            installer_config::ReleaseKeys::defaults()?,
        ))
    }

    fn into_request(
        mut self,
        limits: verify::PackageLimits,
    ) -> Result<installer_apply::PackageRequest, Box<dyn std::error::Error>> {
        Ok(installer_apply::PackageRequest {
            trust: self.trust()?,
            root: self.root,
            manifest: self.manifest,
            limits,
        })
    }
}

/// Leading `--consent`, `--dry-run` and `--allow-downgrade` flags, each at most once, and the
/// arguments after them.
fn mode_flags(args: &[OsString]) -> (update_command::Mode, &[OsString]) {
    let mut mode = update_command::Mode::default();
    let mut rest = args;
    while let [flag, tail @ ..] = rest {
        if flag == installer_apply::CONSENT_FLAG && !mode.consent {
            mode.consent = true;
        } else if flag == installer_apply::DRY_RUN_FLAG && !mode.dry_run {
            mode.dry_run = true;
        } else if flag == update_command::ALLOW_DOWNGRADE_FLAG && !mode.allow_downgrade {
            mode.allow_downgrade = true;
        } else {
            break;
        }
        rest = tail;
    }
    (mode, rest)
}

fn package_args(args: &[OsString]) -> Result<Option<PackageArgs>, Box<dyn std::error::Error>> {
    let value = |value: &OsString| -> Result<PathBuf, Box<dyn std::error::Error>> {
        if value.is_empty() || value.to_string_lossy().starts_with("--") {
            return Err(USAGE.into());
        }
        Ok(std::path::absolute(value)?)
    };
    if args.is_empty() {
        return Ok(None);
    }
    let [flag, root, options @ ..] = args else {
        return Err(USAGE.into());
    };
    if flag != "--package" {
        return Err(USAGE.into());
    }
    let mut package = PackageArgs {
        root: value(root)?,
        manifest: None,
        public_key: None,
        config: None,
    };
    let mut options = options;
    while let [flag, path, remaining @ ..] = options {
        let option = match flag {
            flag if flag == "--manifest" => &mut package.manifest,
            flag if flag == "--public-key" => &mut package.public_key,
            flag if flag == "--config" => &mut package.config,
            _ => return Err(USAGE.into()),
        };
        if option.is_some() {
            return Err(USAGE.into());
        }
        *option = Some(value(path)?);
        options = remaining;
    }
    if !options.is_empty() {
        return Err(USAGE.into());
    }
    Ok(Some(package))
}

fn print_installer_plan(
    mut package: Option<PackageArgs>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let exe = env::current_exe()?;
    let mut config = Config::load(None)?;
    let package_limits = match package
        .as_ref()
        .and_then(|package| package.config.as_deref())
    {
        Some(path) => Config::load(Some(path))?.package_limits(),
        None => config.package_limits(),
    };
    resolve_start(&mut config, exe.parent().unwrap())?;
    let control = config.control_dir;
    let overlay = read_plan_overlay(&control)?;
    let settings = plan::Settings::parse_with_overlay(
        installer_config::INSTALLER_DEFAULTS,
        overlay.as_deref(),
    )?;
    if !settings.dry_run {
        return Err("applying the installer plan is not available yet".into());
    }
    let first_run = first_run::plan_with_vault(&[control], &[], &vault_check::OsVaultProbe);
    let (layout, shortcuts) = plan::layout_and_shortcuts(installer_env())?;
    let package_failure = match package.as_mut() {
        Some(package) => {
            let trust = package.trust()?;
            verify::check_folder(
                &package.root,
                package.manifest.as_deref(),
                package_limits,
                &trust,
            )
            .err()
        }
        None => None,
    };
    let report = plan::compose(
        &plan::Inputs {
            package_root: package.as_ref().map(|package| package.root.as_path()),
            package_failure: package_failure.as_deref(),
            layout: layout.as_ref(),
            shortcuts: shortcuts.as_ref(),
            first_run: Some(&first_run),
        },
        &settings,
    );
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(ExitCode::SUCCESS)
}

fn installer_env() -> plan::UserEnv {
    plan::UserEnv {
        local_app_data: env::var_os("LOCALAPPDATA"),
        app_data: env::var_os("APPDATA"),
        user_profile: env::var_os("USERPROFILE"),
    }
}

fn run(started: std::time::SystemTime) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [flag] = args.as_slice()
        && flag == "--uninstall-plan"
    {
        let report = uninstall::run_command(env::var_os("LOCALAPPDATA"))?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(ExitCode::SUCCESS);
    }
    if let [flag] = args.as_slice()
        && flag == "--powershell-check"
    {
        let report = powershell_check::run_command();
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(
            if report.status == powershell_check::Status::StoreAliasOnly {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            },
        );
    }
    if args
        .first()
        .is_some_and(|flag| flag == uninstall_command::FLAG)
    {
        if args.len() > 1 {
            return Err(USAGE.into());
        }
        let outcome = uninstall_command::run(
            &mut io::stdin().lock(),
            &mut io::stdout(),
            installer_env(),
            &install::protected_folders(),
        )?;
        for line in outcome.lines {
            println!("{line}");
        }
        return Ok(if outcome.has_blocked {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        });
    }
    if let [flag] = args.as_slice()
        && flag == "--doctor"
    {
        let report = doctor::run_command(installer_env(), &install::protected_folders())?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|flag| flag == "--rollback-apply") {
        let (consent, dry_run) = match &args[1..] {
            [flag] if flag == rollback::CONSENT_FLAG => (true, false),
            [flag] if flag == rollback::DRY_RUN_FLAG => (false, true),
            [] => (false, false),
            _ => return Err(USAGE.into()),
        };
        for line in rollback::run_command(
            consent,
            dry_run,
            env::var_os("LOCALAPPDATA"),
            &install::protected_folders(),
        )? {
            println!("{line}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|flag| flag == "--uninstall-apply") {
        let consent = match &args[1..] {
            [flag] if flag == uninstall_apply::CONSENT_FLAG => true,
            [] => false,
            _ => return Err(USAGE.into()),
        };
        let report =
            uninstall_apply::run_command(consent, installer_env(), &install::protected_folders())?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(if report.has_blocked() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        });
    }
    if args
        .first()
        .is_some_and(|flag| flag == install_command::FLAG)
    {
        let Some(mut package) =
            package_args(&args[1..])?.filter(|package| package.config.is_none())
        else {
            return Err(USAGE.into());
        };
        let request = installer_apply::PackageRequest {
            trust: package.trust()?,
            root: package.root,
            manifest: package.manifest,
            limits: Config::load(None)?.package_limits(),
        };
        let lines = install_command::run(
            &mut io::stdin().lock(),
            &mut io::stdout(),
            installer_env(),
            request,
            &install::protected_folders(),
        )?;
        for line in lines {
            println!("{line}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|flag| flag == "--installer-apply") {
        let (mode, rest) = mode_flags(&args[1..]);
        let (consent, dry_run) = (mode.consent, mode.dry_run);
        if mode.allow_downgrade || (!consent && !dry_run && !rest.is_empty()) {
            return Err(USAGE.into());
        }
        let package = match package_args(rest)? {
            Some(package) => Some(package.into_request(Config::load(None)?.package_limits())?),
            None => None,
        };
        for line in installer_apply::run_install(
            consent,
            dry_run,
            installer_env(),
            package,
            &install::protected_folders(),
        )? {
            println!("{line}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|flag| flag == "--update") {
        let (mode, rest) = mode_flags(&args[1..]);
        let package = package_args(rest)?.ok_or(USAGE)?;
        if package.config.is_some() {
            return Err(USAGE.into());
        }
        update_command::require_consent(mode.consent, mode.dry_run)?;
        let request = package.into_request(Config::load(None)?.package_limits())?;
        let line = update_command::run_command(
            mode,
            env::var_os("LOCALAPPDATA"),
            request,
            &install::protected_folders(),
        )?;
        println!("{line}");
        if mode.dry_run {
            return Ok(ExitCode::SUCCESS);
        }
        // The update itself is done and checked, so a failed repair is only a warning.
        match installer_apply::repair_start(installer_env(), &install::protected_folders()) {
            Ok(lines) => lines.iter().for_each(|line| println!("{line}")),
            Err(error) => eprintln!("ads-launcher: warning: start not repaired: {error}"),
        }
        return Ok(ExitCode::SUCCESS);
    }
    let (deadline, args) = match args.as_slice() {
        [flag, seconds, rest @ ..] if flag == "--check-ready" => {
            let seconds = seconds
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|s| *s > 0)
                .ok_or("readiness timeout must be positive whole seconds")?;
            (
                Some(Instant::now() + Duration::from_secs(seconds.into())),
                rest,
            )
        }
        args => (None, args),
    };
    let config_path = match args {
        [] => None,
        [flag, path] if flag == "--config" => Some(std::path::absolute(path)?),
        [flag, rest @ ..] if flag == "--installer-plan" && deadline.is_none() => {
            return print_installer_plan(package_args(rest)?);
        }
        [flag] if flag == "--version" && deadline.is_none() => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        _ => {
            return Err(USAGE.into());
        }
    };
    let exe = env::current_exe()?;
    let config_base = config_path.as_deref().unwrap_or(&exe).parent().unwrap();
    let mut config = Config::load(config_path.as_deref())?;
    config.readiness_deadline = deadline;
    if deadline.is_some() && !config.desktop_enabled() {
        return Err("readiness requires desktop mode".into());
    }
    let programs = resolve_start(&mut config, exe.parent().unwrap())?;
    let (control, daemon, host) = installation_commands(&config, &programs, config_base);
    let shell = config
        .desktop_enabled()
        .then(|| shell_command(&config, &programs));
    console::install_console_handler()?;
    supervisor::run(&config, &control, daemon, host, shell, started)?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    console::process_started()
        .map_err(Into::into)
        .and_then(run)
        .unwrap_or_else(|error| {
            eprintln!("ads-launcher: {error}");
            ExitCode::FAILURE
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_overlay_is_skipped_when_control_path_is_a_file() {
        let file = env::temp_dir().join(format!("ads-plan-overlay-{}", std::process::id()));
        fs::write(&file, b"x").unwrap();
        let result = read_plan_overlay(&file);
        fs::remove_file(&file).unwrap();
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn rejects_unsafe_and_repeated_control_names() {
        for name in [
            "",
            "..",
            "../stop",
            "a..b",
            "a/b",
            r"a\b",
            "/stop",
            r"C:\stop",
            "Stop",
            ".x",
            "state.json",
            "daemon.lock",
            "con",
            "nul.txt",
            "lpt1",
            "com\u{b9}",
            "lpt\u{b3}.txt",
        ] {
            let mut config = Config::load(None).unwrap();
            config.stop_file = name.into();
            assert!(config.validate().is_err(), "{name:?}");
        }
        let mut config = Config::load(None).unwrap();
        config.restart_max_ms = config.restart_initial_ms - 1;
        assert!(config.validate().is_err());
        let mut config = Config::load(None).unwrap();
        config.package_max_file_bytes = 0;
        assert!(config.validate().is_err());
        let mut config = Config::load(None).unwrap();
        config.package_max_total_bytes = config.package_max_file_bytes - 1;
        assert!(config.validate().is_err());
    }

    #[test]
    fn reserved_names_table() {
        let reserved = [
            "con",
            "prn",
            "aux",
            "nul",
            "com0",
            "com1",
            "com9",
            "lpt0",
            "lpt9",
            "con.txt",
            "nul.tar.gz",
            "com1.log",
            "lpt3.x",
            "CON",
            "Nul.TXT",
            "CoM1",
            "LpT9.Log",
            "com¹",
            "com²",
            "com³",
            "lpt¹",
            "lpt³.txt",
            "COM²",
        ];
        for name in reserved {
            assert!(reserved_control_name(name), "{name:?}");
        }
        let allowed = [
            "",
            "com10",
            "lpt10",
            "console",
            "lpt",
            "com",
            "conn",
            "nu",
            "auxx",
            "prn1",
            "com¹¹",
            "com⁴",
            "xcon",
            "a.con",
            ".con",
            "state.json",
        ];
        for name in allowed {
            assert!(!reserved_control_name(name), "{name:?}");
        }
    }

    #[test]
    fn loads_partial_configuration_and_preserves_defaults() {
        let dir = supervisor::tests::TestDir::new();
        let path = dir.0.join("launcher.toml");
        fs::write(
            &path,
            "poll_ms = 12\nchild_env_allow = ['USER']\ndaemon_config = 'daemon.toml'",
        )
        .unwrap();
        let config = Config::load(Some(&path)).unwrap();
        let defaults = Config::load(None).unwrap();
        assert_eq!(config.poll_ms, 12);
        assert_eq!(config.child_env_allow, ["USER"]);
        assert_eq!(config.daemon_program, defaults.daemon_program);
        assert_eq!(config.control_dir, defaults.control_dir);
        let install = dir.0.join("install");
        let (control, daemon, host) = installation_commands(&config, &install, &dir.0);
        assert_eq!(control, install.join(defaults.control_dir));
        assert_eq!(daemon.get_program(), install.join(defaults.daemon_program));
        assert_eq!(host.get_program(), install.join(defaults.ptyhost_program));
        let args: Vec<_> = daemon.get_args().collect();
        assert_eq!(args[0], "--instance-lock");
        assert_eq!(args[1], control.join(DAEMON_LOCK_FILE));
        let config_index = if config.desktop_enabled() {
            assert_eq!(args[2], "--desktop");
            3
        } else {
            2
        };
        assert_eq!(args[config_index], "--config");
        assert_eq!(args[config_index + 1], dir.0.join("daemon.toml"));
    }

    // The parent fixture receives synthetic values without changing this test runner's environment.
    const AUTH_NAMES: [&str; 3] = ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GITHUB_TOKEN"];
    const ENV_PROBE: &str = "ADS_LAUNCHER_ENV_PROBE";

    #[test]
    fn child_environment_fixture() {
        let probe = env::var(ENV_PROBE);
        if probe.as_deref() == Ok("filtered") {
            assert_eq!(env::var("ADS_LAUNCHER_INCLUDED").unwrap(), "synthetic");
            for name in AUTH_NAMES.into_iter().chain(["ADS_LAUNCHER_EXCLUDED"]) {
                assert!(env::var_os(name).is_none(), "{name}");
            }
        } else if probe.as_deref() == Ok("parent") {
            let mut config = Config::load(None).unwrap();
            config.child_env_allow.push("ADS_LAUNCHER_INCLUDED".into());
            config.validate_child_env().unwrap();
            for name in AUTH_NAMES {
                assert_eq!(env::var(name).unwrap(), "synthetic");
                config.child_env_allow.push(name.into());
                assert!(config.validate_child_env().is_err());
                config.child_env_allow.pop();
            }
            let mut child = child_command(&env::current_exe().unwrap(), &config.child_env_allow);
            let status = child
                .args(["--exact", "tests::child_environment_fixture"])
                .env(ENV_PROBE, "filtered")
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    #[test]
    fn filters_credentials_from_the_spawned_child() {
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", "tests::child_environment_fixture"])
            .env(ENV_PROBE, "parent")
            .env("ADS_LAUNCHER_INCLUDED", "synthetic")
            .env("ADS_LAUNCHER_EXCLUDED", "synthetic")
            .envs(AUTH_NAMES.map(|name| (name, "synthetic")))
            .status()
            .unwrap();
        assert!(status.success());
    }
}
