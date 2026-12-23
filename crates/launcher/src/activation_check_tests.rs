use std::{cell::Cell, rc::Rc, time::Duration};

use super::{CheckSettings, Clock, Decision, Observation, Probe, RollbackReason, await_activation};
use crate::installer_config::{INSTALLER_DEFAULTS, InstallerConfig};

#[test]
fn saturate_millis_clamps_oversized_values() {
    assert_eq!(super::saturate_millis(u128::from(u64::MAX) + 1), u64::MAX);
    assert_eq!(super::saturate_millis(u128::MAX), u64::MAX);
    assert_eq!(super::saturate_millis(1_500), 1_500);
}

#[derive(Clone)]
struct FakeClock(Rc<Cell<Duration>>);

impl FakeClock {
    fn at(ms: u64) -> Self {
        Self(Rc::new(Cell::new(Duration::from_millis(ms))))
    }
}

impl Clock for FakeClock {
    fn elapsed(&self) -> Duration {
        self.0.get()
    }
    fn sleep(&mut self, duration: Duration) {
        self.0.set(self.0.get() + duration);
    }
}

/// Returns scripted answers; each `check()` also advances the shared clock by `cost`.
struct Script(Vec<Observation>, usize, Option<(FakeClock, Duration)>, bool);

impl Script {
    fn new(answers: Vec<Observation>) -> Self {
        Self(answers, 0, None, false)
    }
    fn slow(answers: Vec<Observation>, clock: &FakeClock, cost: Duration) -> Self {
        Self(answers, 0, Some((clock.clone(), cost)), false)
    }
    fn bounded(answers: Vec<Observation>, clock: &FakeClock, cost: Duration) -> Self {
        Self(answers, 0, Some((clock.clone(), cost)), true)
    }
}

impl Probe for Script {
    fn check(&mut self, remaining: Duration) -> Observation {
        if let Some((clock, cost)) = &mut self.2 {
            // A well-behaved probe gives up when the remaining time is spent.
            if self.3 && *cost > remaining {
                clock.sleep(remaining);
                return Observation::Pending;
            }
            clock.sleep(*cost);
        }
        let i = self.1.min(self.0.len() - 1);
        self.1 += 1;
        self.0[i]
    }
}

const SETTINGS: CheckSettings = CheckSettings {
    timeout_ms: 1000,
    poll_interval_ms: 300,
};

#[test]
fn intact_on_the_first_attempt() {
    let decision = await_activation(
        &mut Script::new(vec![Observation::Intact]),
        &mut FakeClock::at(0),
        SETTINGS,
    );
    assert_eq!(
        decision,
        Decision::Accepted {
            attempts: 1,
            elapsed_ms: 0
        }
    );
}

#[test]
fn intact_reported_after_the_deadline_requires_rollback() {
    let mut clock = FakeClock::at(0);
    let decision = await_activation(
        &mut Script::slow(
            vec![Observation::Intact],
            &clock,
            Duration::from_millis(1_500),
        ),
        &mut clock,
        SETTINGS,
    );
    assert_eq!(
        decision,
        Decision::RollbackRequired {
            reason: RollbackReason::Timeout,
            attempts: 1,
            elapsed_ms: 1_500
        }
    );
}

#[test]
fn intact_exactly_at_the_deadline_is_accepted() {
    let mut clock = FakeClock::at(0);
    let decision = await_activation(
        &mut Script::slow(
            vec![Observation::Intact],
            &clock,
            Duration::from_millis(1_000),
        ),
        &mut clock,
        SETTINGS,
    );
    assert_eq!(
        decision,
        Decision::Accepted {
            attempts: 1,
            elapsed_ms: 1_000
        }
    );
}

#[test]
fn intact_after_transient_failures_before_the_timeout() {
    let mut probe = Script::new(vec![
        Observation::Pending,
        Observation::Pending,
        Observation::Intact,
    ]);
    let decision = await_activation(&mut probe, &mut FakeClock::at(0), SETTINGS);
    assert_eq!(
        decision,
        Decision::Accepted {
            attempts: 3,
            elapsed_ms: 600
        }
    );
}

#[test]
fn expired_timeout_requires_rollback_without_overshooting() {
    let decision = await_activation(
        &mut Script::new(vec![Observation::Pending]),
        &mut FakeClock::at(0),
        SETTINGS,
    );
    assert_eq!(
        decision,
        Decision::RollbackRequired {
            reason: RollbackReason::Timeout,
            attempts: 5,
            elapsed_ms: 1000
        }
    );
}

#[test]
fn rejected_response_requires_rollback_at_once() {
    let mut probe = Script::new(vec![Observation::Pending, Observation::Rejected]);
    let decision = await_activation(&mut probe, &mut FakeClock::at(0), SETTINGS);
    assert_eq!(
        decision,
        Decision::RollbackRequired {
            reason: RollbackReason::Rejected,
            attempts: 2,
            elapsed_ms: 300
        }
    );
}

#[test]
fn reason_labels_are_fixed() {
    assert_eq!(RollbackReason::Timeout.label(), "check_timeout");
    assert_eq!(RollbackReason::Rejected.label(), "check_rejected");
}

#[test]
fn shipped_defaults_are_valid() {
    let config = InstallerConfig::parse(INSTALLER_DEFAULTS).unwrap();
    assert_eq!(config.activation_check_timeout_ms, 15000);
    assert_eq!(config.activation_check_poll_interval_ms, 500);
}

#[test]
fn rejects_a_poll_interval_longer_than_the_timeout() {
    let input = INSTALLER_DEFAULTS.replace(
        "activation_check_poll_interval_ms = 500",
        "activation_check_poll_interval_ms = 15001",
    );
    assert!(InstallerConfig::parse(&input).is_err());
}

#[test]
fn probe_started_in_time_but_finished_a_fraction_of_a_millisecond_late_rolls_back() {
    let mut clock = FakeClock::at(0);
    let mut probe = Script::slow(
        vec![Observation::Intact],
        &clock,
        Duration::from_micros(1_000_500),
    );
    let decision = await_activation(&mut probe, &mut clock, SETTINGS);
    assert!(matches!(
        decision,
        Decision::RollbackRequired {
            reason: RollbackReason::Timeout,
            attempts: 1,
            ..
        }
    ));
}

#[test]
fn probe_finished_exactly_at_the_deadline_is_accepted() {
    let mut clock = FakeClock::at(0);
    let mut probe = Script::slow(
        vec![Observation::Intact],
        &clock,
        Duration::from_millis(1000),
    );
    let decision = await_activation(&mut probe, &mut clock, SETTINGS);
    assert!(matches!(decision, Decision::Accepted { attempts: 1, .. }));
}

#[test]
fn slow_observation_is_cut_at_the_deadline_so_rollback_is_not_postponed() {
    let mut clock = FakeClock::at(0);
    let mut probe = Script::bounded(vec![Observation::Intact], &clock, Duration::from_secs(5));
    let decision = await_activation(&mut probe, &mut clock, SETTINGS);
    assert!(matches!(
        decision,
        Decision::RollbackRequired {
            reason: RollbackReason::Timeout,
            attempts: 1,
            elapsed_ms: 1000,
        }
    ));
}

#[test]
fn time_before_the_call_does_not_count_against_the_deadline() {
    let mut clock = FakeClock::at(16_000);
    let mut probe = Script::new(vec![Observation::Intact]);
    let decision = await_activation(&mut probe, &mut clock, SETTINGS);
    assert!(matches!(
        decision,
        Decision::Accepted {
            attempts: 1,
            elapsed_ms: 0
        }
    ));
}
