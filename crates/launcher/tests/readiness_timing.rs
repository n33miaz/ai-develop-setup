//! Readiness timing with a fake clock and synthetic process state.

use std::{cell::Cell, time::Duration};

use ads_launcher::readiness_timing::{
    Clock, Outcome, ProcessState, ReadinessSettings, StateSource, probe,
};

struct FakeClock(Cell<Duration>);

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.0.get()
    }

    fn sleep(&self, duration: Duration) {
        self.0.set(self.0.get() + duration);
    }
}

struct Script(Vec<ProcessState>);

impl StateSource for Script {
    fn state(&mut self) -> ProcessState {
        if self.0.len() > 1 {
            self.0.remove(0)
        } else {
            self.0[0]
        }
    }
}

fn settings(timeout_ms: u64, poll_ms: u64) -> ReadinessSettings {
    ReadinessSettings {
        timeout_ms,
        poll_ms,
    }
}

fn clock(start_ms: u64) -> FakeClock {
    FakeClock(Cell::new(Duration::from_millis(start_ms)))
}

#[test]
fn reports_elapsed_time_when_the_daemon_becomes_ready() {
    let mut source = Script(vec![
        ProcessState::Starting,
        ProcessState::Starting,
        ProcessState::Starting,
        ProcessState::Ready,
    ]);
    let report = probe(&clock(5_000), &mut source, &settings(1_000, 100));
    assert_eq!(report.outcome, Outcome::Ready);
    assert_eq!(report.elapsed, Duration::from_millis(300));
    assert_eq!(report.polls, 4);
    assert!(report.is_ready());
    assert_eq!(report.summary(), "readiness: ready elapsed_ms=300 polls=4");
}

#[test]
fn reports_a_timeout_when_the_daemon_never_becomes_ready() {
    let mut source = Script(vec![ProcessState::Starting]);
    let report = probe(&clock(0), &mut source, &settings(1_000, 300));
    assert_eq!(report.outcome, Outcome::TimedOut);
    assert_eq!(report.elapsed, Duration::from_millis(1_000));
    assert_eq!(report.polls, 5);
    assert!(!report.is_ready());
    assert_eq!(
        report.summary(),
        "readiness: timed_out elapsed_ms=1000 polls=5"
    );
}

#[test]
fn ready_at_the_deadline_counts_as_ready() {
    let mut source = Script(vec![ProcessState::Starting, ProcessState::Ready]);
    let report = probe(&clock(0), &mut source, &settings(100, 100));
    assert_eq!(report.outcome, Outcome::Ready);
    assert_eq!(report.elapsed, Duration::from_millis(100));
}

#[test]
fn stops_early_when_the_process_exits_before_ready() {
    let mut source = Script(vec![ProcessState::Starting, ProcessState::Exited]);
    let report = probe(&clock(0), &mut source, &settings(1_000, 100));
    assert_eq!(report.outcome, Outcome::Exited);
    assert_eq!(report.elapsed, Duration::from_millis(100));
}

#[test]
fn shipped_defaults_parse_and_reject_invalid_values() {
    let defaults = ReadinessSettings::defaults();
    assert!(defaults.timeout_ms > 0 && defaults.poll_ms > 0);
    assert!(ReadinessSettings::parse("timeout_ms = 0\npoll_ms = 100").is_err());
    assert!(ReadinessSettings::parse("timeout_ms = 10\npoll_ms = 0").is_err());
    assert!(ReadinessSettings::parse("timeout_ms = 10\npoll_ms = 11").is_err());
    assert!(ReadinessSettings::parse("timeout_ms = 600001\npoll_ms = 1").is_err());
    assert!(ReadinessSettings::parse("timeout_ms = 10\npoll_ms = 1\nextra = 1").is_err());
}
