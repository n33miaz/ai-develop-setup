//! Recovery after a restart of the daemon: the queue tasks a previous run left `running` go on with
//! the sessions the host still holds, or end.

use super::queue_failure::Work;
use super::{ApiError, HostAnswer, Service, Session, ask_host, host_error};
use crate::pty_client::{ClientError, ErrorCode};
use ads_contracts::{CommonIdV1, CommonQueueTaskStateV1, RecordQueueTaskV3};
use ads_core::queue::{HostProcess, RunningAfterRestart};
use ads_ptyhost::wire::SessionId;
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

impl Service {
    /// Settles the tasks a previous run left `running`; what the storage or a silent host leaves
    /// open is tried again later. Only a lost host is an error.
    pub(super) async fn reconcile(&mut self) -> Result<(), ApiError> {
        if self.failures.holds(&Work::Recovery) {
            return Ok(());
        }
        self.recovering = None;
        match self.recover_running().await {
            Ok(settled) => {
                self.failures.clear(&Work::Recovery);
                self.reconcile_pending = !settled;
                // An answer that did not settle every task is out of date: the host is asked again.
                if self.host_answer.take().is_some() {
                    self.recovery_deadline = None;
                }
            }
            Err(ApiError::Storage | ApiError::StorageBusy) => {
                eprintln!("ads-daemon: queue recovery after restart deferred");
            }
            Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
            Err(error) => {
                // Stays pending: nothing is dispatched over a task left unsettled.
                let limits = self.failure_limits();
                let (queue, task) = self.recovering.as_ref().map(|r| (&r.0, &r.1)).unzip();
                // A failure before any task is read still names the queue.
                let served = self.queue.served_id();
                let queue = queue.or(served.as_ref());
                self.failures
                    .record(Work::Recovery, error, queue, task, limits);
                return Ok(());
            }
        }
        if self.reconcile_pending {
            self.arm_queue_retry();
        }
        Ok(())
    }
    /// Takes the answer to the request of the recovery. A refusal is asked again at the next retry,
    /// or at the deadline of the recovery when that comes first.
    pub(super) async fn host_listed(
        &mut self,
        answer: Result<HostAnswer, ClientError>,
    ) -> Result<(), ApiError> {
        match answer.map_err(host_error) {
            Ok(answer) if self.reconcile_pending => {
                // The timer may also wait for the storage: that write is then tried earlier, and a
                // failure arms the timer again.
                self.queue_retry_due = None;
                self.host_answer = Some(answer);
                self.reconcile().await
            }
            Err(ApiError::Unavailable) => Err(ApiError::Unavailable),
            Err(_) if self.reconcile_pending => {
                self.queue_retry_due = self.queue_retry_due.min(self.recovery_deadline);
                Ok(())
            }
            _ => Ok(()),
        }
    }
    /// The host outlives the daemon, so it says which sessions of the previous run still live:
    /// those go on under this daemon, the others end their task. Without its
    /// answer in `host_answer`, takes one that has arrived, or asks once in the background. False
    /// while that request waits.
    async fn recover_running(&mut self) -> Result<bool, ApiError> {
        let queue = self.queue.clone();
        let read = move || Ok((queue.started_tasks()?, queue.session_ids()?));
        // Until the log is read, one task may be running: a daemon serves one queue.
        self.held_places = self.held_places.max(1);
        let (started, mut session_ids) = tokio::task::spawn_blocking(read)
            .await
            .map_err(|_| ApiError::Invalid)??;
        let (tasks, ended): (Vec<_>, Vec<_>) = started
            .into_iter()
            .partition(|task| task.state == CommonQueueTaskStateV1::Running);
        let to_take_back = |task: &&RecordQueueTaskV3| {
            let id = session_ids.get(&task.id);
            id.is_some_and(|id| !self.sessions.contains_key(id.as_str()))
        };
        self.held_places = tasks.iter().filter(to_take_back).count();
        // An earlier run may have ended a task without the host confirming its session closed.
        let mut leftovers: Vec<_> = ended
            .iter()
            .filter_map(|task| session_ids.remove(&task.id))
            .filter(|id| !self.sessions.contains_key(id.as_str()))
            .collect();
        if tasks.is_empty() {
            self.close_leftovers(leftovers);
            return Ok(true);
        }
        if self.host_answer.is_none()
            && let Some(answer) = self.listing.try_join_next()
        {
            self.host_answer = match answer
                .map_err(|_| ApiError::Unavailable)?
                .map_err(host_error)
            {
                Ok(answer) => Some(answer),
                Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
                Err(_) => None,
            };
        }
        if self.host_answer.is_none() && self.listing.is_empty() {
            let deadline = match self.recovery_deadline {
                Some(deadline) => deadline,
                None => {
                    let queue = self.queue.clone();
                    let limit = tokio::task::spawn_blocking(move || queue.host_confirm())
                        .await
                        .map_err(|_| ApiError::Invalid)??;
                    // The policy has no maximum, and the clock does.
                    Instant::now() + limit.min(Duration::from_secs(u32::MAX.into()))
                }
            };
            self.recovery_deadline = Some(deadline);
            self.listing.spawn(ask_host(self.host.commands(), deadline));
        }
        let mut settled = true;
        for task in tasks {
            let session_id = session_ids.remove(&task.id);
            // Adopted by an earlier attempt that stopped at another task.
            if session_id
                .as_ref()
                .is_some_and(|id| self.sessions.contains_key(id.as_str()))
            {
                continue;
            }
            let sessions = match &self.host_answer {
                Some(HostAnswer::Listed(list)) => list.sessions.as_slice(),
                _ => &[],
            };
            let entry = sessions.iter().find(|entry| {
                session_id.as_ref().map(CommonIdV1::as_str) == Some(entry.session_id.as_str())
            });
            let entry = entry.cloned();
            let process = match (&self.host_answer, &entry) {
                (None, _) => HostProcess::Unconfirmed { waited_seconds: 0 },
                // The request already waited for the limit of the policy.
                (Some(HostAnswer::Silent(_)), _) => HostProcess::Unconfirmed {
                    waited_seconds: u64::MAX,
                },
                (_, Some(entry)) if entry.running => HostProcess::Kept,
                _ => HostProcess::Lost,
            };
            let (queue, run) = (self.queue.clone(), (task.queue_id.clone(), task.id.clone()));
            self.recovering = Some(run.clone());
            let restored =
                tokio::task::spawn_blocking(move || queue.restore_task(&run.0, &run.1, process))
                    .await
                    .map_err(|_| ApiError::Invalid)??;
            match (restored, entry) {
                (RunningAfterRestart::AwaitHost, _) => settled = false,
                (RunningAfterRestart::Keep, Some(entry)) => {
                    settled &= self.adopt(&task, entry.session_id).await?;
                }
                (RunningAfterRestart::Keep, None) => (),
                // The task is over, but the host holds its session or did not say.
                _ => leftovers.extend(session_id),
            }
        }
        if settled {
            self.close_leftovers(leftovers);
        }
        Ok(settled)
    }
    /// Takes over the live session of a task the previous run started: its end settles the task.
    /// False while the host is still creating its terminal: the next list tells whether it opened.
    async fn adopt(&mut self, task: &RecordQueueTaskV3, id: SessionId) -> Result<bool, ApiError> {
        let host = self.host.commands();
        let deadline = Instant::now() + Duration::from_millis(self.config.host_timeout_ms);
        let (cols, rows) = (
            self.config.queue_session_cols,
            self.config.queue_session_rows,
        );
        // The host does not tell the current size: set the one the stream announces.
        let resized =
            match serde_json::from_value(json!({"session_id": id, "cols": cols, "rows": rows})) {
                Ok(resize) => self.wait_host(host.resize(resize), deadline).await,
                Err(_) => Err(ApiError::Invalid),
            };
        if resized == Err(ApiError::Host(ErrorCode::UnknownSession)) {
            return Ok(false);
        }
        self.generations += 1;
        self.held_places = self.held_places.saturating_sub(1);
        self.sessions.insert(
            id.as_str().to_owned(),
            Session {
                generation: self.generations,
                failed_open: false,
                offset: 0,
                last_host_seq: 0,
                ended: false,
                closing: false,
                invalidated: false,
                released: false,
                queue_id: Some(task.queue_id.clone()),
                self_released: false,
            },
        );
        self.queue_runs.insert(
            id.as_str().to_owned(),
            (task.queue_id.clone(), task.id.clone()),
        );
        let setup = async {
            resized?;
            self.log.lock().await.append(id.as_str(), "created", json!({"session_id": id, "task_id": task.id, "harness": task.tool, "mode": "interactive", "cols": cols, "rows": rows, "workdir_alias": task.workspace_alias}), None)?;
            // The stream restarts at the oldest output the host still holds.
            let bounds = self.wait_host(host.subscribe(id.clone(), None), deadline).await?;
            if let Some(session) = self.sessions.get_mut(id.as_str()) {
                session.last_host_seq = bounds.oldest_seq.get() - 1;
            }
            Ok(())
        }
        .await;
        match setup {
            Err(ApiError::Unavailable) => Err(ApiError::Unavailable),
            Err(_) => {
                // Without its output the end cannot be told: close it and record the task as failed.
                eprintln!("ads-daemon: leftover queue session not taken over");
                self.invalidate(id).await;
                Ok(true)
            }
            Ok(()) => Ok(true),
        }
    }
}
