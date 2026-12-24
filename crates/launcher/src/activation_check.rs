//! Decides, after an update switched `current`, whether the new version is accepted or the
//! previous one must be restored. Only fixed reason labels leave this module, never probe output.

use std::{
    thread,
    time::{Duration, Instant},
};

/// One observation of the freshly activated version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Observation {
    Intact,
    /// Confirmed within `remaining` by the probe itself, which may return later: what it does
    /// after the answer, such as ending processes, does not count against the deadline.
    IntactInTime,
    /// Not confirmed yet; worth asking again until the deadline.
    Pending,
    /// Will not recover by waiting; roll back at once.
    Rejected,
}

pub(crate) trait Probe {
    /// Observes once. An implementation must return within `remaining`, reporting `Pending` when
    /// it could not finish, so a slow observation never postpones the rollback decision.
    fn check(&mut self, remaining: Duration) -> Observation;
}

/// Time source, so the wait is testable without real sleeping.
pub(crate) trait Clock {
    fn elapsed(&self) -> Duration;
    fn sleep(&mut self, duration: Duration);
}

/// Clamps a millisecond count to `u64::MAX`. Saturation is intentional: an
/// elapsed time that large only ever means "past every deadline".
pub(crate) fn saturate_millis(millis: u128) -> u64 {
    u64::try_from(millis).unwrap_or(u64::MAX)
}

pub(crate) struct SystemClock(Instant);

impl SystemClock {
    pub(crate) fn start() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CheckSettings {
    pub(crate) timeout_ms: u64,
    pub(crate) poll_interval_ms: u64,
}

/// Fixed labels; none carries process output or paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RollbackReason {
    Timeout,
    Rejected,
}

impl RollbackReason {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Timeout => "check_timeout",
            Self::Rejected => "check_rejected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Accepted {
        attempts: u32,
        elapsed_ms: u64,
    },
    RollbackRequired {
        reason: RollbackReason,
        attempts: u32,
        elapsed_ms: u64,
    },
}

/// Polls until the probe reports intact, rejected, or the timeout passes, counted from this call
/// (time spent installing before it does not count). The probe always runs at least once, and the
/// last wait is cut short so the deadline is never overshot by a full interval.
pub(crate) fn await_activation(
    probe: &mut impl Probe,
    clock: &mut impl Clock,
    settings: CheckSettings,
) -> Decision {
    let timeout = Duration::from_millis(settings.timeout_ms);
    let interval = Duration::from_millis(settings.poll_interval_ms);
    let start = clock.elapsed();
    let mut attempts: u32 = 0;
    loop {
        attempts = attempts.saturating_add(1);
        let observation =
            probe.check(timeout.saturating_sub(clock.elapsed().saturating_sub(start)));
        let elapsed = clock.elapsed().saturating_sub(start);
        let elapsed_ms = saturate_millis(elapsed.as_millis());
        let reason = match observation {
            Observation::Intact if elapsed > timeout => RollbackReason::Timeout,
            Observation::Intact | Observation::IntactInTime => {
                return Decision::Accepted {
                    attempts,
                    elapsed_ms,
                };
            }
            Observation::Rejected => RollbackReason::Rejected,
            Observation::Pending if elapsed >= timeout => RollbackReason::Timeout,
            Observation::Pending => {
                clock.sleep(interval.min(timeout - elapsed));
                continue;
            }
        };
        return Decision::RollbackRequired {
            reason,
            attempts,
            elapsed_ms,
        };
    }
}

#[cfg(test)]
#[path = "activation_check_tests.rs"]
mod tests;
