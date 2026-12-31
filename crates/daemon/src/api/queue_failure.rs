//! Bounded retry of the queue work that fails outside storage, and the stopped state it ends in.

use super::ApiError;
use ads_contracts::CommonIdV1;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::time::Instant;

/// The work that failed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Work {
    /// One daemon serves one queue: the recovery needs no id.
    Recovery,
    Dispatch(CommonIdV1),
}

#[derive(Debug, Clone, Copy)]
enum Next {
    Wait(Instant),
    Ready,
    Halted(ApiError),
}

#[derive(Debug, Clone, Copy)]
struct Failure {
    attempts: u32,
    next: Next,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub attempts: u32,
    pub first_wait: Duration,
    pub max_wait: Duration,
}

/// Shared with the connections, which answer `queue.get` outside the service loop.
#[derive(Debug, Clone, Default)]
pub(super) struct QueueFailures(
    Arc<Mutex<HashMap<Work, Failure>>>,
    #[cfg(test)] pub Arc<Mutex<String>>,
);

impl QueueFailures {
    fn all(&self) -> MutexGuard<'_, HashMap<Work, Failure>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts one more failure and logs it; after the last attempt the work stays halted.
    pub fn record(
        &self,
        work: Work,
        error: ApiError,
        queue: Option<&CommonIdV1>,
        task: Option<&CommonIdV1>,
        limits: Limits,
    ) {
        let mut all = self.all();
        let attempts = all.get(&work).map_or(0, |f| f.attempts).saturating_add(1);
        let (next, outcome) = if attempts >= limits.attempts {
            (Next::Halted(error), "halted")
        } else {
            let factor = 1u32 << (attempts - 1).min(30);
            let wait = limits
                .first_wait
                .saturating_mul(factor)
                .min(limits.max_wait);
            (Next::Wait(Instant::now() + wait), "will retry")
        };
        let stage = match work {
            Work::Recovery => "recovery after restart",
            Work::Dispatch(_) => "dispatch",
        };
        let line = format!(
            "ads-daemon: queue {stage} failed: error={error:?} code={} queue={} task={} attempt={attempts}/{} {outcome}",
            error.code(),
            queue.map_or("-", CommonIdV1::as_str),
            task.map_or("-", CommonIdV1::as_str),
            limits.attempts,
        );
        eprintln!("{line}");
        #[cfg(test)]
        {
            *self.1.lock().unwrap() = line;
        }
        all.insert(work, Failure { attempts, next });
    }

    /// True while the work waits for its next attempt or is halted.
    pub fn holds(&self, work: &Work) -> bool {
        let next = self.all().get(work).map(|f| f.next);
        matches!(next, Some(Next::Wait(_) | Next::Halted(_)))
    }

    /// True while the work has a failure on record, due again or not.
    pub fn has(&self, work: &Work) -> bool {
        self.all().contains_key(work)
    }

    pub fn clear(&self, work: &Work) {
        self.all().remove(work);
    }

    /// Earliest moment a waiting work is due.
    pub fn next_due(&self) -> Option<Instant> {
        let due = |f: &Failure| match f.next {
            Next::Wait(at) => Some(at),
            _ => None,
        };
        self.all().values().filter_map(due).min()
    }

    /// Releases the works that are due at `now`.
    pub fn wake(&self, now: Instant) {
        for failure in self.all().values_mut() {
            if matches!(failure.next, Next::Wait(at) if at <= now) {
                failure.next = Next::Ready;
            }
        }
    }

    /// What `queue.get` shows for `queue`; the recovery comes first, as it holds every dispatch.
    pub fn halted(&self, queue: &CommonIdV1) -> Option<(Work, ApiError)> {
        let all = self.all();
        [Work::Recovery, Work::Dispatch(queue.clone())]
            .into_iter()
            .find_map(|work| match all.get(&work)?.next {
                Next::Halted(error) => Some((work, error)),
                _ => None,
            })
    }
}
