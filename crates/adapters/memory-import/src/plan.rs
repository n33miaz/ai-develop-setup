//! Counting what an import would bring in and what would stay out.

use crate::rules::{LeftOut, month};
use crate::source::ImportError;
use ads_memory::store::Record;
use std::collections::BTreeMap;
use std::fmt;

/// The id of a project in the source; `None` when the event names none.
pub(crate) type ProjectId = Option<Vec<u8>>;

/// What an import would do with the events of one project. `Debug` leaves the names out.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProjectPlan {
    /// Like `project`, `None` when the source has no name or the name shows a folder.
    pub workspace: Option<String>,
    pub project: Option<String>,
    pub read: u64,
    /// Events that would come in, by tool and by month (`2026-01`).
    pub incoming: BTreeMap<(String, String), u64>,
    pub left_out: BTreeMap<LeftOut, u64>,
}

impl fmt::Debug for ProjectPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (read, incoming, left_out) = (self.read, self.incoming_total(), &self.left_out);
        write!(
            f,
            "ProjectPlan {{ {read} read, {incoming} incoming, {left_out:?}, .. }}"
        )
    }
}

impl ProjectPlan {
    pub fn incoming_total(&self) -> u64 {
        self.incoming.values().sum()
    }

    pub(crate) fn add(&mut self, outcome: &Result<Record, LeftOut>) {
        *match outcome {
            Ok(record) => {
                let key = (record.tool.clone(), month(record));
                self.incoming.entry(key).or_default()
            }
            Err(reason) => self.left_out.entry(*reason).or_default(),
        } += 1;
    }
}

/// Sets `read` from a count made apart from the decisions, and refuses any difference.
pub(crate) fn settle(
    projects: &mut BTreeMap<ProjectId, ProjectPlan>,
    read: &BTreeMap<ProjectId, u64>,
) -> Result<(), ImportError> {
    for (id, count) in read {
        projects.entry(id.clone()).or_default().read = *count;
    }
    let left_out = |plan: &ProjectPlan| plan.left_out.values().sum::<u64>();
    let even = |plan: &ProjectPlan| plan.read == plan.incoming_total() + left_out(plan);
    let all = projects.values().all(even).then_some(());
    all.ok_or(ImportError::CountMismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_that_is_not_counted_once_is_an_error() {
        let id = Some(vec![1]);
        let counted = |times| {
            let mut plan = ProjectPlan::default();
            for _ in 0..times {
                plan.add(&Err(LeftOut::KindOff));
            }
            BTreeMap::from([(id.clone(), plan)])
        };
        let read = BTreeMap::from([(id.clone(), 2)]);
        assert_eq!(settle(&mut counted(2), &read), Ok(()));
        for times in [0, 1, 3] {
            let settled = settle(&mut counted(times), &read);
            assert_eq!(settled, Err(ImportError::CountMismatch));
        }
        let settled = settle(&mut BTreeMap::new(), &read);
        assert_eq!(settled, Err(ImportError::CountMismatch));
        let settled = settle(&mut counted(1), &BTreeMap::new());
        assert_eq!(settled, Err(ImportError::CountMismatch));
    }
}
