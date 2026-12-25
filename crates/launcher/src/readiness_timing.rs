//! Measures how long the daemon takes to become ready after the launcher starts it.

use std::time::{Duration, Instant};

use serde::Deserialize;

pub const READINESS_DEFAULTS: &str = include_str!("../../../defaults/readiness.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadinessSettings {
    pub timeout_ms: u64,
    pub poll_ms: u64,
}

impl ReadinessSettings {
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: Self = toml::from_str(text).map_err(|e| format!("readiness config: {e}"))?;
        if !(1..=600_000).contains(&settings.timeout_ms) {
            return Err("readiness config: timeout_ms must be between 1 and 600000".into());
        }
        if !(1..=settings.timeout_ms).contains(&settings.poll_ms) {
            return Err("readiness config: poll_ms must be between 1 and timeout_ms".into());
        }
        Ok(settings)
    }

    pub fn defaults() -> Self {
        Self::parse(READINESS_DEFAULTS).expect("defaults/readiness.toml is valid")
    }
}

/// What the probe observes about the process being timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    Starting,
    Ready,
    Exited,
}

pub trait StateSource {
    fn state(&mut self) -> ProcessState;
}

pub trait Clock {
    fn now(&self) -> Duration;
    fn sleep(&self, duration: Duration);
}

#[derive(Debug)]
pub struct SystemClock(Instant);

impl SystemClock {
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ready,
    TimedOut,
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    pub elapsed: Duration,
    pub polls: u32,
}

impl Report {
    pub fn is_ready(&self) -> bool {
        self.outcome == Outcome::Ready
    }

    pub fn summary(&self) -> String {
        let name = match self.outcome {
            Outcome::Ready => "ready",
            Outcome::TimedOut => "timed_out",
            Outcome::Exited => "exited",
        };
        format!(
            "readiness: {name} elapsed_ms={} polls={}",
            self.elapsed.as_millis(),
            self.polls
        )
    }
}

/// Starts timing on entry and stops at the first confirmed ready state, an exit, or the timeout.
pub fn probe(
    clock: &dyn Clock,
    source: &mut dyn StateSource,
    settings: &ReadinessSettings,
) -> Report {
    let timeout = Duration::from_millis(settings.timeout_ms);
    let poll = Duration::from_millis(settings.poll_ms);
    let start = clock.now();
    let mut polls = 0u32;
    loop {
        let state = source.state();
        polls = polls.saturating_add(1);
        let elapsed = clock.now().saturating_sub(start);
        let outcome = match state {
            ProcessState::Ready => Some(Outcome::Ready),
            ProcessState::Exited => Some(Outcome::Exited),
            ProcessState::Starting if elapsed >= timeout => Some(Outcome::TimedOut),
            ProcessState::Starting => None,
        };
        if let Some(outcome) = outcome {
            return Report {
                outcome,
                elapsed,
                polls,
            };
        }
        clock.sleep(poll.min(timeout - elapsed));
    }
}
