//! Starts the programs of a version the update just activated and waits for one authenticated
//! answer from its daemon. Nothing is written in the version folder and the user's data stays
//! closed: the control folder and the host channel belong to the check alone (ADR 0039).

use std::{
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ads_private_dir::{Identity, create_dir};

use crate::{
    Config, DAEMON_LOCK_FILE, activation_check::Observation, console, install::is_transient,
    installation_commands, shell_command, supervisor,
};

const HOST_CONFIG_FILE: &str = "ptyhost.toml";
/// Longest that dropping the control folder waits, in all, for what another process holds.
const CLEANUP_LIMIT: Duration = Duration::from_secs(2);
const CLEANUP_INTERVAL: Duration = Duration::from_millis(50);

/// Private control folder of one check. Dropping it removes only the files the check creates.
struct ControlFolder {
    path: PathBuf,
    channel: String,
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
        Ok(Self {
            path,
            channel: name,
            files: [HOST_CONFIG_FILE, lock_file, DAEMON_LOCK_FILE].map(str::to_owned),
        })
    }

    fn write_host_config(&self) -> io::Result<PathBuf> {
        let path = self.path.join(HOST_CONFIG_FILE);
        fs::write(&path, format!("channel_name = \"{}\"\n", self.channel))?;
        Ok(path)
    }
}

impl Drop for ControlFolder {
    fn drop(&mut self) {
        let deadline = Instant::now() + CLEANUP_LIMIT;
        for file in &self.files {
            // A file that stays makes the folder removal below fail, which is reported.
            let _ = remove_until(deadline, || fs::remove_file(self.path.join(file)));
        }
        if let Err(error) = remove_until(deadline, || fs::remove_dir(&self.path)) {
            eprintln!(
                "ads-launcher: temporary folder {} was not removed: {error}",
                self.path.display()
            );
        }
    }
}

/// Repeats `remove` while it fails with a transient error and `deadline` has not passed.
fn remove_until(deadline: Instant, mut remove: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    loop {
        match remove() {
            Err(error) if is_transient(&error) && Instant::now() < deadline => {
                thread::sleep(CLEANUP_INTERVAL);
            }
            result => return result,
        }
    }
}

/// Observes for at most `remaining`; every process it starts has ended when it returns.
/// `IntactInTime` means the daemon answered, `Pending` that the time ran out first, also when a
/// file stayed held by another process. The cause of a failure goes to stderr. `root` receives the
/// temporary control folder and must be outside `version`.
pub(crate) fn observe(
    version: &Path,
    root: &Path,
    poll_ms: u64,
    remaining: Duration,
) -> Observation {
    observe_with(version, root, poll_ms, remaining, |cause| {
        eprintln!("ads-launcher: daemon readiness check: {cause}");
    })
}

/// `report` receives each cause once in a row, however many attempts repeat it.
fn observe_with(
    version: &Path,
    root: &Path,
    poll_ms: u64,
    remaining: Duration,
    mut report: impl FnMut(&str),
) -> Observation {
    let start = Instant::now();
    let left = || remaining.saturating_sub(start.elapsed());
    // Kept between attempts, so a held file never leaves more than one folder behind.
    let mut control = None;
    let mut reported = None;
    loop {
        let Err(error) = attempt(version, root, poll_ms, left(), &mut control) else {
            return Observation::IntactInTime;
        };
        let timed_out = error.kind() == io::ErrorKind::TimedOut;
        let cause = error.to_string();
        // An attempt cut short by the deadline adds nothing to a cause already reported.
        if reported.as_ref() != Some(&cause) && !(timed_out && reported.is_some()) {
            report(&cause);
            reported = Some(cause);
        }
        if timed_out {
            return Observation::Pending;
        }
        if !worth_retrying(&error) {
            return Observation::Rejected;
        }
        let left = left();
        if left.is_zero() {
            return Observation::Pending;
        }
        thread::sleep(Duration::from_millis(poll_ms).min(left));
    }
}

/// Another process briefly holding a file says nothing about the version. Ctrl+C also arrives as
/// `Interrupted`, and must end the check.
fn worth_retrying(error: &io::Error) -> bool {
    error.kind() != io::ErrorKind::Interrupted && is_transient(error)
}

fn attempt(
    version: &Path,
    root: &Path,
    poll_ms: u64,
    remaining: Duration,
    control: &mut Option<ControlFolder>,
) -> io::Result<()> {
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
    let control = match control {
        Some(control) => control,
        None => control.insert(ControlFolder::create(root, &config.lock_file)?),
    };
    config.ptyhost_config = Some(control.write_host_config()?);
    config.control_dir = control.path.clone();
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
