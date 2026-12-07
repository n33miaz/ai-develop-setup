//! Decides, after an update switched `current`, whether the new version came up healthy or the
//! previous one must be restored. Only fixed reason labels leave this module, never probe output.

use std::{
    thread,
    time::{Duration, Instant},
};

/// One health observation of the freshly activated version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Health {
    Healthy,
    /// Not healthy yet; worth asking again until the deadline.
    Pending,
    /// Will not recover by waiting; roll back at once.
    Fatal,
}

pub(crate) trait HealthProbe {
    fn check(&mut self) -> Health;
}

/// Time source, so the wait is testable without real sleeping.
pub(crate) trait Clock {
    fn elapsed_ms(&self) -> u64;
    fn sleep_ms(&mut self, ms: u64);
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
    fn elapsed_ms(&self) -> u64 {
        saturate_millis(self.0.elapsed().as_millis())
    }

    fn sleep_ms(&mut self, ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HealthSettings {
    pub(crate) timeout_ms: u64,
    pub(crate) poll_interval_ms: u64,
}

/// Fixed labels; none carries process output or paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RollbackReason {
    Timeout,
    Unhealthy,
}

impl RollbackReason {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Timeout => "health_timeout",
            Self::Unhealthy => "unhealthy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Healthy {
        attempts: u32,
        elapsed_ms: u64,
    },
    RollbackRequired {
        reason: RollbackReason,
        attempts: u32,
        elapsed_ms: u64,
    },
}

/// Polls until the probe reports healthy, fatal, or the timeout passes. The probe always runs at
/// least once, and the last wait is cut short so the deadline is never overshot by a full interval.
pub(crate) fn verify_post_update_health(
    probe: &mut impl HealthProbe,
    clock: &mut impl Clock,
    settings: HealthSettings,
) -> Decision {
    let mut attempts: u32 = 0;
    loop {
        attempts = attempts.saturating_add(1);
        let health = probe.check();
        let elapsed_ms = clock.elapsed_ms();
        let reason = match health {
            Health::Healthy if elapsed_ms > settings.timeout_ms => RollbackReason::Timeout,
            Health::Healthy => {
                return Decision::Healthy {
                    attempts,
                    elapsed_ms,
                };
            }
            Health::Fatal => RollbackReason::Unhealthy,
            Health::Pending if elapsed_ms >= settings.timeout_ms => RollbackReason::Timeout,
            Health::Pending => {
                let remaining = settings.timeout_ms - elapsed_ms;
                clock.sleep_ms(settings.poll_interval_ms.min(remaining));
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
#[path = "post_update_health_tests.rs"]
mod tests;
