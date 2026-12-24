//! `--update`: checks the signed manifest and package digests, installs the new version alongside
//! the current one to keep the previous version for rollback, switches `current` atomically and
//! records the activation in the installation journal. A version already installed by an earlier run
//! is only made current again. Needs `--consent`; `--dry-run` only checks. An older build is refused
//! unless `--allow-downgrade` is given.

use std::{
    cmp::Ordering,
    ffi::OsString,
    io,
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::{
    activation_check::{
        CheckSettings, Clock, Decision, Observation, Probe, SystemClock, await_activation,
    },
    build_order, daemon_check,
    install::{PointerTarget, ProductRoot},
    installer_apply::{
        self, CONSENT_FLAG, DRY_RUN_FLAG, Outcome, PACKAGE_STEP, PackageRequest,
        journal_error_message,
    },
    installer_config::InstallerConfig,
    journal,
};
use ads_launcher::readiness_timing::ReadinessSettings;

/// Lets `--update` install a build that is older than the current one or cannot be ordered.
pub(crate) const ALLOW_DOWNGRADE_FLAG: &str = "--allow-downgrade";

/// The flags given before `--package`; all off by default.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mode {
    pub(crate) consent: bool,
    pub(crate) dry_run: bool,
    pub(crate) allow_downgrade: bool,
}

/// Whether a failed observation may still succeed by asking again: the deadline ran out, or
/// another process (an antivirus scan, an indexer) briefly holds a file or folder it needs.
fn is_transient(error: &io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    ) || (cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(SHARING_VIOLATION | LOCK_VIOLATION)
        ))
}

fn observed(error: &io::Error) -> Observation {
    if is_transient(error) {
        Observation::Pending
    } else {
        Observation::Rejected
    }
}

/// Intact means the new version is current and its install receipt still matches its files.
/// An integrity or access error is a rejection; only a transient one (see `is_transient`) is pending.
/// It gives up with `Pending` once `remaining` is spent.
fn observe_activation(product: &ProductRoot, target: &str, remaining: Duration) -> Observation {
    match product.current_version() {
        Ok(Some(current)) if current == target => {}
        Ok(Some(_) | None) => return Observation::Rejected,
        Err(error) => return observed(&error),
    }
    match product.check_installed_until(target, Instant::now().checked_add(remaining)) {
        Ok(()) => Observation::Intact,
        Err(error) => observed(&error),
    }
}

/// Runs after `observe_activation`, so only files that match the signed package are started.
fn observe_daemon(product: &ProductRoot, target: &str, remaining: Duration) -> Observation {
    if !DAEMON_CHECKED {
        return Observation::Intact;
    }
    daemon_check::observe(
        &product.version_dir(target),
        product.path(),
        ReadinessSettings::defaults().poll_ms,
        remaining,
    )
}

/// The probe is the desktop shell, which only the Windows package has.
const DAEMON_CHECKED: bool = cfg!(windows);

/// The two questions a new version must answer to stay current, asked in this order.
struct Checks<F, D> {
    files: F,
    daemon: D,
}

struct ActivationProbe<F>(F);

impl<F: FnMut(Duration) -> Observation> Probe for ActivationProbe<F> {
    fn check(&mut self, remaining: Duration) -> Observation {
        (self.0)(remaining)
    }
}

fn verify_activation(
    name: &str,
    observe: impl FnMut(Duration) -> Observation,
    clock: &mut impl Clock,
    settings: CheckSettings,
) -> Result<(), String> {
    match await_activation(&mut ActivationProbe(observe), clock, settings) {
        Decision::Accepted { .. } => Ok(()),
        Decision::RollbackRequired { reason, .. } => Err(format!(
            "the new version failed the {name} ({})",
            reason.label()
        )),
    }
}

/// Consent must be given explicitly unless the run is a dry run; nothing is read without it.
pub(crate) fn require_consent(consent: bool, dry_run: bool) -> Result<(), String> {
    if consent || dry_run {
        Ok(())
    } else {
        Err(format!(
            "--update changes the current version and needs explicit consent: pass \
             {CONSENT_FLAG} (or {DRY_RUN_FLAG} to check the update only)"
        ))
    }
}

/// The current version, when `target` may replace it.
fn current_for_update(
    product: &ProductRoot,
    target: &str,
    allow_downgrade: bool,
) -> Result<String, String> {
    let current = product
        .current_version()
        .map_err(|error| format!("current version cannot be read, nothing was changed: {error}"))?
        .ok_or("no current version is installed; nothing was changed")?;
    if current == target {
        return Err(format!(
            "version {current} is already current; nothing was changed"
        ));
    }
    if allow_downgrade {
        return Ok(current);
    }
    match build_order::compare(target, &current) {
        Some(Ordering::Greater) => Ok(current),
        Some(_) => Err(format!(
            "version {target} is older than the current {current}; nothing was changed. Use \
             --rollback-apply to return to the previous version, or pass {ALLOW_DOWNGRADE_FLAG} \
             to install this older build"
        )),
        None => Err(format!(
            "version {target} cannot be ordered against the current {current}; nothing was \
             changed. Pass {ALLOW_DOWNGRADE_FLAG} to install it anyway"
        )),
    }
}

/// Returns `current` to `previous`, even when `target` lost its folder or its receipt.
fn restore_current(product: &ProductRoot, previous: &str, target: &str) -> io::Result<bool> {
    match product.pointer_target()? {
        PointerTarget::Named(current) if current == target => {
            product.switch_back(target, previous).map(|()| true)
        }
        PointerTarget::Named(current)
            if current == previous && product.current_version()?.is_some() =>
        {
            Ok(false)
        }
        _ => Err(io::Error::other(
            "the current version changed during the update",
        )),
    }
}

/// Repeats `attempt` while it fails with a transient error, until the timeout counted from here.
fn retry_transient<T>(
    clock: &mut impl Clock,
    settings: CheckSettings,
    mut attempt: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let timeout = Duration::from_millis(settings.timeout_ms);
    let interval = Duration::from_millis(settings.poll_interval_ms);
    let start = clock.elapsed();
    loop {
        let result = attempt();
        let left = timeout.saturating_sub(clock.elapsed().saturating_sub(start));
        match result {
            Err(error) if is_transient(&error) && !left.is_zero() => {
                clock.sleep(interval.min(left));
            }
            result => return result,
        }
    }
}

/// Checks the manifest signature and every listed file before inspecting or modifying the
/// installation, refuses when no version is current, when the package names the current version or,
/// without `allow_downgrade`, when its build is not known to be newer than the current one,
/// installs the new version next to the previous one (or reuses it when it is already installed from
/// the same package), switches `current` atomically and appends
/// the step to the installation journal. With `dry_run` the same checks run, the journal is only
/// read and nothing is written.
pub(crate) fn run_command(
    mode: Mode,
    local_app_data: Option<OsString>,
    request: PackageRequest,
    protected: &[PathBuf],
) -> Result<String, String> {
    run_with_check(
        mode,
        local_app_data,
        request,
        protected,
        Checks {
            files: observe_activation,
            daemon: observe_daemon,
        },
        &mut SystemClock::start(),
    )
}

fn run_with_check(
    mode: Mode,
    local_app_data: Option<OsString>,
    request: PackageRequest,
    protected: &[PathBuf],
    checks: Checks<
        impl Fn(&ProductRoot, &str, Duration) -> Observation,
        impl Fn(&ProductRoot, &str, Duration) -> Observation,
    >,
    clock: &mut impl Clock,
) -> Result<String, String> {
    let Mode {
        consent,
        dry_run,
        allow_downgrade,
    } = mode;
    require_consent(consent, dry_run)?;
    let config = InstallerConfig::defaults().map_err(|error| error.to_string())?;
    let settings = CheckSettings {
        timeout_ms: config.activation_check_timeout_ms,
        poll_interval_ms: config.activation_check_poll_interval_ms,
    };
    let readiness = ReadinessSettings::defaults();
    let daemon_settings = CheckSettings {
        timeout_ms: readiness.timeout_ms,
        poll_interval_ms: readiness.poll_ms,
    };
    let data = installer_apply::data_dir(local_app_data)
        .ok_or("LOCALAPPDATA must be set to an absolute path")?;
    let package = installer_apply::check_package(&config, &data, request, protected)?;
    let product = &package.product;
    let root = data.join(&config.install_dir_relative);
    if product.path() != root {
        return Err("the product folder is not the install folder; nothing was changed".into());
    }
    let target = package.manifest.build.as_str();
    let previous = current_for_update(product, target, allow_downgrade)?;
    product.check_installed(&previous).map_err(|error| {
        format!("current version cannot be verified, nothing was changed: {error}")
    })?;
    let untrusted_journal =
        |error| format!("installation journal cannot be trusted, nothing was changed: {error}");
    let dir = journal::open(&root).map_err(untrusted_journal)?;
    if dry_run {
        journal::completion_details(&dir, &config.apply_journal_file, PACKAGE_STEP)
            .map_err(untrusted_journal)?;
        let mut line = format!("update: would_run ({previous} -> {target})");
        if build_order::compare(target, &previous) != Some(Ordering::Greater) {
            line.push_str(&format!(
                "; not known to be newer, allowed by {ALLOW_DOWNGRADE_FLAG}"
            ));
        }
        return Ok(line);
    }
    let mut locked =
        journal::Locked::open(&dir, &config.apply_journal_file).map_err(untrusted_journal)?;
    if current_for_update(product, target, allow_downgrade)? != previous {
        return Err("the current version changed before the update could start".into());
    }
    if locked.completed_detail(PACKAGE_STEP).flatten() != Some(&previous) {
        locked
            .append_entry(PACKAGE_STEP, Outcome::AlreadyDone, Some(&previous))
            .map_err(|error| journal_error_message(&error))?;
    }

    // The activation is journaled before the check, so an interrupted run leaves a journal
    // that matches `current` and stays recoverable with `--rollback-apply`.
    let activated = product.is_finalized(target).and_then(|finalized| {
        if finalized {
            product.reactivate(&package.manifest)
        } else {
            package.install()
        }
    });
    let (error, recording) = match activated {
        Err(error) => (error.to_string(), false),
        Ok(()) => match locked.append_entry(PACKAGE_STEP, Outcome::Done, Some(target)) {
            Err(error) => (journal_error_message(&error), true),
            Ok(()) => {
                let files = |remaining| (checks.files)(product, target, remaining);
                let daemon = |remaining| (checks.daemon)(product, target, remaining);
                let verified = verify_activation("installed files check", files, clock, settings)
                    .and_then(|()| {
                        let name = "daemon readiness check";
                        verify_activation(name, daemon, clock, daemon_settings)
                    });
                match verified {
                    Ok(()) => return Ok(format!("update: done ({previous} -> {target})")),
                    Err(error) => (error, true),
                }
            }
        },
    };
    let restored = retry_transient(clock, settings, || {
        restore_current(product, &previous, target)
    })
    .map_err(|rollback_error| {
        format!("update failed: {error}; rollback to {previous} failed: {rollback_error}")
    })?;
    let outcome = if restored {
        format!("update failed: {error}; rolled back to {previous}")
    } else {
        format!("update failed: {error}; current version kept at {previous}")
    };
    if recording {
        let recovery_error =
            |journal_error| format!("{outcome}; journal recovery failed: {journal_error}");
        // A failed flush can leave the new activation line readable. Cancel it in the journal.
        let activations = locked
            .completion_details(PACKAGE_STEP)
            .map_err(recovery_error)?;
        if activations.last().map(String::as_str) == Some(target) {
            locked
                .append_entry(PACKAGE_STEP, Outcome::Failed, Some(target))
                .and_then(|()| {
                    locked.append_entry(PACKAGE_STEP, Outcome::AlreadyDone, Some(&previous))
                })
                .map_err(recovery_error)?;
        }
    }
    Err(outcome)
}

#[cfg(test)]
#[path = "update_command_tests.rs"]
mod tests;
