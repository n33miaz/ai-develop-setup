//! What the daemon records of a local connection that ended with an error. Only the error
//! category, the refusing contract and a known method are kept, never what was sent.

use super::ApiError;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy)]
pub(super) struct ConnectionError {
    error: ApiError,
    /// The schema that refused a message.
    contract: Option<&'static str>,
}

impl ConnectionError {
    pub(super) fn refused(error: ApiError, contract: &'static str) -> Self {
        Self {
            error,
            contract: Some(contract),
        }
    }
}

impl From<ApiError> for ConnectionError {
    fn from(error: ApiError) -> Self {
        Self {
            error,
            contract: None,
        }
    }
}

/// Occurrences of each distinct failure since the daemon started.
#[derive(Default)]
pub(super) struct Failures(HashMap<String, u64>);

impl Failures {
    /// Warns at the 1st, 2nd, 4th, 8th... occurrence, so a reconnect loop cannot flood.
    pub(super) fn record(&mut self, failure: ConnectionError, method: &'static str) {
        let mut what = format!("{:?}", failure.error);
        if let Some(contract) = failure.contract {
            what = format!("{what}; contract {contract}; method {method}");
        }
        let count = self.0.entry(what.clone()).or_default();
        *count += 1;
        if count.is_power_of_two() {
            crate::diagnostic::warn(format_args!(
                "local connection failed: {what}; count {count}"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ApiError, Failures};

    #[test]
    fn repeated_failures_are_counted_and_warned_ever_more_rarely() {
        let mut failures = Failures::default();
        for _ in 0..9 {
            failures.record(ApiError::Unavailable.into(), "unknown");
        }
        failures.record(ApiError::Invalid.into(), "unknown");
        let line = |what: &str, count| format!("local connection failed: {what}; count {count}");
        assert_eq!(
            crate::diagnostic::seen(),
            [
                line("Unavailable", 1),
                line("Unavailable", 2),
                line("Unavailable", 4),
                line("Unavailable", 8),
                line("Invalid", 1),
            ]
        );
    }
}
