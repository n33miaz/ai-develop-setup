//! A small periodic task runner and the scheduled instruction drift check.
//!
//! The runner owns no thread: the caller polls it (`run_if_due`, or `drive` on a Tokio
//! timer) and a [`Clock`] supplies the time, so tests move time by hand.

use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ads_core::drift::{self, Config, Report, Sweep, Target};
use ads_private_dir::ControlDir;

/// File name of the latest drift report inside the private folder.
pub const DRIFT_REPORT_FILE: &str = "instructions-drift.json";

/// Seconds since the Unix epoch.
pub trait Clock {
    fn now_secs(&self) -> u64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
}

/// Runs a task at most once per `interval`. The first call is always due, and a clock that
/// went back counts as due, as in `drift::Config::is_due`.
pub struct Periodic<C> {
    clock: C,
    interval_secs: u64,
    last_run: Option<u64>,
}

impl<C: Clock> Periodic<C> {
    /// `interval` is clamped to at least one second so a zero never spins.
    /// Fractional seconds are rounded up so 1.5s becomes 2s (not 1s).
    pub fn new(clock: C, interval: Duration) -> Self {
        let interval_secs = interval
            .as_secs()
            .saturating_add(if interval.subsec_nanos() > 0 { 1 } else { 0 })
            .max(1);
        Self {
            clock,
            interval_secs,
            last_run: None,
        }
    }

    pub fn is_due(&self) -> bool {
        let now = self.clock.now_secs();
        self.last_run
            .is_none_or(|last| now < last || now - last >= self.interval_secs)
    }

    /// Runs `task` when due and returns its result; `None` when not due. The run counts from
    /// its start, even when the task fails, so a failing task is not retried in a tight loop.
    pub fn run_if_due<T>(&mut self, task: impl FnOnce() -> T) -> Option<T> {
        if !self.is_due() {
            return None;
        }
        self.last_run = Some(self.clock.now_secs());
        Some(task())
    }

    /// Polls every `poll` and runs `task` when due, until the future is dropped.
    /// `poll` is clamped to at least 1 ms so a zero never spins a runtime worker.
    /// If `task` returns an `Err`, `on_error` is called with the error.
    pub async fn drive<T, E>(
        &mut self,
        poll: Duration,
        mut task: impl FnMut() -> Result<T, E>,
        mut on_error: impl FnMut(E),
    ) {
        let poll = poll.max(Duration::from_millis(1));
        loop {
            if let Some(result) = self.run_if_due(&mut task) {
                if let Err(e) = result {
                    on_error(e);
                }
            }
            tokio::time::sleep(poll).await;
        }
    }
}

/// The interval of the drift check from its settings.
pub fn drift_interval(config: &Config) -> Duration {
    Duration::from_secs(u64::from(config.interval_hours) * 3600)
}

/// Runs the drift check and replaces the report in the private folder. The report holds
/// states and hashes only, never the text of a target.
pub fn run_drift_check(
    dir: &ControlDir,
    rendered: &str,
    targets: &[Target<'_>],
    sweeps: &[Sweep<'_>],
    config: &Config,
) -> io::Result<Report> {
    let report = drift::check(rendered, targets, sweeps, config);
    let bytes = serde_json::to_vec_pretty(&report).map_err(io::Error::other)?;
    dir.publish(DRIFT_REPORT_FILE, &bytes)?;
    Ok(report)
}
