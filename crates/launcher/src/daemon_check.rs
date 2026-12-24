//! Starts the programs of a version the update just activated and waits for one authenticated
//! answer from its daemon. Nothing is written in the version folder and the user's data stays
//! closed: the control folder and the host channel belong to the check alone (ADR 0039).

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ads_private_dir::{Identity, create_dir};

use crate::{
    Config, DAEMON_LOCK_FILE, activation_check::Observation, console, installation_commands,
    shell_command, supervisor,
};

const HOST_CONFIG_FILE: &str = "ptyhost.toml";

/// Private control folder of one check. Dropping it removes only the files the check creates.
struct ControlFolder {
    path: PathBuf,
    files: [String; 3],
}

impl ControlFolder {
    fn create(parent: &Path, lock_file: &str) -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        // Also the host channel name, which takes at most 64 characters.
        let name = format!("daemon-check-{}-{stamp}", std::process::id());
        let path = parent.join(&name);
        create_dir(&path, &Identity::current()?)?;
        let folder = Self {
            path,
            files: [HOST_CONFIG_FILE, lock_file, DAEMON_LOCK_FILE].map(str::to_owned),
        };
        fs::write(
            folder.path.join(HOST_CONFIG_FILE),
            format!("channel_name = \"{name}\"\n"),
        )?;
        Ok(folder)
    }
}

impl Drop for ControlFolder {
    fn drop(&mut self) {
        for file in &self.files {
            // A file that stays makes the folder removal below fail, which is reported.
            let _ = fs::remove_file(self.path.join(file));
        }
        if let Err(error) = fs::remove_dir(&self.path) {
            eprintln!(
                "ads-launcher: temporary folder {} was not removed: {error}",
                self.path.display()
            );
        }
    }
}

/// One attempt of at most `remaining`; every process it starts has ended when it returns.
/// `IntactInTime` means the daemon answered, `Pending` that the time ran out first. `root` receives the
/// temporary control folder and must be outside `version`.
pub(crate) fn observe(
    version: &Path,
    root: &Path,
    poll_ms: u64,
    remaining: Duration,
) -> Observation {
    match attempt(version, root, poll_ms, remaining) {
        Ok(()) => Observation::IntactInTime,
        Err(error) if error.kind() == io::ErrorKind::TimedOut => Observation::Pending,
        Err(_) => Observation::Rejected,
    }
}

fn attempt(version: &Path, root: &Path, poll_ms: u64, remaining: Duration) -> io::Result<()> {
    let deadline = Instant::now()
        .checked_add(remaining)
        .ok_or_else(|| io::Error::other("daemon check timeout is too long"))?;
    let mut config = Config::load(None).map_err(|error| io::Error::other(error.to_string()))?;
    for program in [
        &config.daemon_program,
        &config.ptyhost_program,
        &config.shell_program,
    ] {
        if !version.join(program).is_file() {
            return Err(io::Error::other("the version lacks a program"));
        }
    }
    // Ctrl+C then ends the check, and the update returns to the previous version.
    console::install_console_handler()?;
    let control = ControlFolder::create(root, &config.lock_file)?;
    config.control_dir = control.path.clone();
    config.ptyhost_config = Some(control.path.join(HOST_CONFIG_FILE));
    config.poll_ms = poll_ms;
    config.readiness_deadline = Some(deadline);
    config.without_storage = true;
    let (folder, daemon, host) = installation_commands(&config, version, version);
    let shell = shell_command(&config, version);
    supervisor::run(
        &config,
        &folder,
        daemon,
        host,
        Some(shell),
        SystemTime::now(),
    )
}

#[cfg(all(test, windows))]
#[path = "daemon_check_tests.rs"]
mod tests;
