//! Which tasks of a queue its owner sees, and in which order.

use ads_contracts::{CommonQueueTaskStateV1, RecordQueueTaskV3};

use super::{ReplayedQueue, bundled_default};

/// Most tasks one listing of the queue carries, from 1 to the ceiling of the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "u16")]
pub struct TaskListLimit(u16);

impl TaskListLimit {
    /// `maxItems` of `tasks` in `urn:ads:command:queue.get.response:3`.
    pub const MAX: u16 = 1000;

    pub fn get(self) -> usize {
        self.0.into()
    }
}

impl TryFrom<u16> for TaskListLimit {
    type Error = &'static str;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        if (1..=Self::MAX).contains(&limit) {
            Ok(Self(limit))
        } else {
            Err("the task list limit goes from 1 to 1000")
        }
    }
}

impl Default for TaskListLimit {
    /// The value of `defaults/queue.toml`.
    fn default() -> Self {
        bundled_default("task_list_limit")
    }
}

/// The running task, then the queued ones in the order they will start, then the others from the
/// newest to the oldest, up to `limit`; and whether the limit left any out. What still has to run
/// is never pushed out by what already ended.
pub fn list_tasks(queue: &ReplayedQueue, limit: TaskListLimit) -> (Vec<&RecordQueueTaskV3>, bool) {
    let in_state = |state| queue.tasks.iter().filter(move |task| task.state == state);
    let ended = queue.tasks.iter().rev().filter(|task| {
        !matches!(
            task.state,
            CommonQueueTaskStateV1::Running | CommonQueueTaskStateV1::Queued
        )
    });
    let tasks = in_state(CommonQueueTaskStateV1::Running)
        .chain(in_state(CommonQueueTaskStateV1::Queued))
        .chain(ended)
        .take(limit.get())
        .collect();
    (tasks, queue.tasks.len() > limit.get())
}
