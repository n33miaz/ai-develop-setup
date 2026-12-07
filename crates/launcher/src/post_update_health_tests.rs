use super::{
    Clock, Decision, Health, HealthProbe, HealthSettings, RollbackReason, verify_post_update_health,
};
use crate::installer_config::{INSTALLER_DEFAULTS, InstallerConfig};

#[test]
fn saturate_millis_clamps_oversized_values() {
    assert_eq!(super::saturate_millis(u128::from(u64::MAX) + 1), u64::MAX);
    assert_eq!(super::saturate_millis(u128::MAX), u64::MAX);
    assert_eq!(super::saturate_millis(1_500), 1_500);
}

struct FakeClock(u64);

impl Clock for FakeClock {
    fn elapsed_ms(&self) -> u64 {
        self.0
    }
    fn sleep_ms(&mut self, ms: u64) {
        self.0 += ms;
    }
}

struct Script(Vec<Health>, usize);

impl HealthProbe for Script {
    fn check(&mut self) -> Health {
        let i = self.1.min(self.0.len() - 1);
        self.1 += 1;
        self.0[i]
    }
}

const SETTINGS: HealthSettings = HealthSettings {
    timeout_ms: 1000,
    poll_interval_ms: 300,
};

#[test]
fn healthy_on_the_first_attempt() {
    let decision = verify_post_update_health(
        &mut Script(vec![Health::Healthy], 0),
        &mut FakeClock(0),
        SETTINGS,
    );
    assert_eq!(
        decision,
        Decision::Healthy {
            attempts: 1,
            elapsed_ms: 0
        }
    );
}

#[test]
fn healthy_reported_after_the_deadline_requires_rollback() {
    let decision = verify_post_update_health(
        &mut Script(vec![Health::Healthy], 0),
        &mut FakeClock(1_500),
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
fn healthy_exactly_at_the_deadline_is_accepted() {
    let decision = verify_post_update_health(
        &mut Script(vec![Health::Healthy], 0),
        &mut FakeClock(1_000),
        SETTINGS,
    );
    assert_eq!(
        decision,
        Decision::Healthy {
            attempts: 1,
            elapsed_ms: 1_000
        }
    );
}

#[test]
fn healthy_after_transient_failures_before_the_timeout() {
    let mut probe = Script(vec![Health::Pending, Health::Pending, Health::Healthy], 0);
    let decision = verify_post_update_health(&mut probe, &mut FakeClock(0), SETTINGS);
    assert_eq!(
        decision,
        Decision::Healthy {
            attempts: 3,
            elapsed_ms: 600
        }
    );
}

#[test]
fn expired_timeout_requires_rollback_without_overshooting() {
    let decision = verify_post_update_health(
        &mut Script(vec![Health::Pending], 0),
        &mut FakeClock(0),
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
fn fatal_response_requires_rollback_at_once() {
    let mut probe = Script(vec![Health::Pending, Health::Fatal], 0);
    let decision = verify_post_update_health(&mut probe, &mut FakeClock(0), SETTINGS);
    assert_eq!(
        decision,
        Decision::RollbackRequired {
            reason: RollbackReason::Unhealthy,
            attempts: 2,
            elapsed_ms: 300
        }
    );
}

#[test]
fn reason_labels_are_fixed() {
    assert_eq!(RollbackReason::Timeout.label(), "health_timeout");
    assert_eq!(RollbackReason::Unhealthy.label(), "unhealthy");
}

#[test]
fn shipped_defaults_are_valid() {
    let config = InstallerConfig::parse(INSTALLER_DEFAULTS).unwrap();
    assert_eq!(config.post_update_health_timeout_ms, 15000);
    assert_eq!(config.post_update_health_poll_interval_ms, 500);
}

#[test]
fn rejects_a_poll_interval_longer_than_the_timeout() {
    let input = INSTALLER_DEFAULTS.replace(
        "post_update_health_poll_interval_ms = 500",
        "post_update_health_poll_interval_ms = 15001",
    );
    assert!(InstallerConfig::parse(&input).is_err());
}
