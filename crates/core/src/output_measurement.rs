//! Tool output bytes per session, before and after output compaction, recorded with the launch
//! profile of a role. The caller passes the sizes in: nothing here reads a session.

use ads_contracts::RecordUsageEventV1Role as Role;

/// Total of one session, from the size of each tool output. Saturates.
pub fn session_bytes(outputs: impl IntoIterator<Item = u64>) -> u64 {
    outputs.into_iter().fold(0, u64::saturating_add)
}

/// The sessions of one side of the measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub sessions: usize,
    /// The median, so that one very long session does not decide the result. With an even
    /// count, the mean of the two middle ones, rounded down.
    pub median_bytes: u64,
}

impl Sample {
    /// `None` without sessions: nothing was measured, which is not zero bytes.
    pub fn from_session_totals(totals: &[u64]) -> Option<Self> {
        let mut sorted = totals.to_vec();
        sorted.sort_unstable();
        let upper = *sorted.get(sorted.len() / 2)?;
        let lower = sorted[(sorted.len() - 1) / 2];
        Some(Self {
            sessions: sorted.len(),
            median_bytes: lower + (upper - lower) / 2,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comparison {
    /// Sessions without compaction.
    pub before: Sample,
    /// Sessions with it.
    pub after: Sample,
}

impl Comparison {
    /// Median bytes per session no longer read. Negative when the output grew.
    pub fn saved_bytes(&self) -> i128 {
        i128::from(self.before.median_bytes) - i128::from(self.after.median_bytes)
    }

    /// `saved_bytes` over `before`, in percent. `None` when `before` is zero.
    pub fn saved_percent(&self) -> Option<f64> {
        let before = self.before.median_bytes;
        (before > 0).then(|| self.saved_bytes() as f64 * 100.0 / before as f64)
    }
}

/// What one role is launched with that the measurement belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchProfile {
    pub role: Role,
    /// `None` until both sides were measured.
    pub tool_output: Option<Comparison>,
}

impl LaunchProfile {
    /// A profile with no measurement.
    pub const fn new(role: Role) -> Self {
        Self {
            role,
            tool_output: None,
        }
    }

    /// Records the comparison of these session totals. With a side left empty the profile
    /// keeps no comparison, so an older one is never read as current.
    pub fn with_measurement(self, before: &[u64], after: &[u64]) -> Self {
        let tool_output = Sample::from_session_totals(before)
            .zip(Sample::from_session_totals(after))
            .map(|(before, after)| Comparison { before, after });
        Self {
            tool_output,
            ..self
        }
    }
}
