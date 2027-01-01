//! The read-only commands: they answer with their own result, outside the idempotency cache,
//! which would keep only `replayed`. The connection has already refused a remote origin.

use super::{ApiError, InboxSource, UsageSource, queue_failure::QueueFailures};
use crate::approvals::ApprovalControl;
use crate::auth::LocalSession;
use crate::queue::QueueControl;
use serde_json::{Value, json};
use std::sync::Arc;

/// Where the read-only commands read from.
#[derive(Clone)]
pub(super) struct Reads {
    pub(super) catalog: Arc<Value>,
    pub(super) queue: Arc<dyn QueueControl>,
    pub(super) approvals: Arc<dyn ApprovalControl>,
    pub(super) usage: Arc<dyn UsageSource>,
    pub(super) inbox: Arc<dyn InboxSource>,
    pub(super) queue_failures: QueueFailures,
}

impl Reads {
    /// The full reply to a read-only command; `None` when `command` is not one.
    pub(super) async fn reply(
        &self,
        command: &Value,
        session: &Arc<LocalSession>,
    ) -> Option<Result<Value, ApiError>> {
        let id = command["id"].clone();
        let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
        Some(match command["method"].as_str()? {
            "harness.list" => Ok(reply((*self.catalog).clone())),
            "usage.get" => {
                let usage = self.usage.clone();
                blocking(move || usage.snapshot().result().ok_or(ApiError::UsageInvalid))
                    .await
                    .and_then(|result| {
                        ads_contracts::reencode(
                            "urn:ads:command:usage.get.response:1",
                            reply(json!(result)),
                        )
                        .and_then(Result::ok)
                        .ok_or(ApiError::UsageInvalid)
                    })
            }
            // Without a count that holds, the answer is null, not an error.
            "inbox.get" => {
                let inbox = self.inbox.clone();
                blocking(move || Ok(inbox.counts()))
                    .await
                    .map(|counts| reply(json!({"counts": counts})))
            }
            "queue.get" => match super::queue_id(&command["params"]) {
                Ok(queue_id) => {
                    let (queue, session) = (self.queue.clone(), session.clone());
                    let asked = queue_id.clone();
                    blocking(move || queue.get(&session, &queue_id))
                        .await
                        .map(|mut result| {
                            result.halted =
                                self.queue_failures.halted(&asked).and_then(super::halted);
                            reply(json!(result))
                        })
                }
                Err(error) => Err(error),
            },
            "queue.configured" => {
                let (queue, session) = (self.queue.clone(), session.clone());
                blocking(move || queue.configured(&session))
                    .await
                    .map(|queue_id| reply(json!({"queue_id": queue_id})))
            }
            "approval.list" => {
                let (approvals, session) = (self.approvals.clone(), session.clone());
                blocking(move || approvals.pending(&session))
                    .await
                    .map(|page| {
                        reply(json!({"approvals": page.approvals, "more": page.more, "unreadable": page.unreadable}))
                    })
            }
            _ => return None,
        })
    }
}

/// Runs a read that may touch the disk off the async runtime.
async fn blocking<T: Send + 'static>(
    read: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(read)
        .await
        .unwrap_or(Err(ApiError::Storage))
}
