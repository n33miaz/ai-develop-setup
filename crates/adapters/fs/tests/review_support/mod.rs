//! Shared by the `review_*` tests: the requests, the execution and the probe hook.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io;

use ads_adapter_fs::{Completed, Executor, Failure, Midway, Mutation, Probe};
use ads_core::gate::OperationRequest;

use crate::common::{Flow, MemoryJournal, Request, SEPARATOR, Sandbox, estimate, tree};

pub const QUARANTINE_OFF: &str = "quarantine_enabled = false";

pub fn delete(sandbox: &Sandbox, action_id: &'static str, targets: &[&str]) -> Request<'static> {
    Request {
        action_id,
        operation: OperationRequest::DeleteRecursive,
        work_root: sandbox.work_root(),
        targets: targets.iter().map(|rel| sandbox.text(rel)).collect(),
        estimate: estimate(50, 4096),
    }
}

pub fn restore(sandbox: &Sandbox, action_id: &'static str, batch: &str) -> Request<'static> {
    Request {
        action_id,
        operation: OperationRequest::Move {
            destination: sandbox.work_root(),
        },
        work_root: sandbox.work_root(),
        targets: vec![batch.to_owned()],
        estimate: estimate(50, 4096),
    }
}

pub fn execute(executor: &mut Executor, flow: Flow) -> Result<Completed, Box<Failure>> {
    executor.execute(flow.permit, &flow.started, &mut MemoryJournal::new())
}

/// The folder of the batch of a quarantine flow, below the fence with `/`, and as a plan
/// writes it.
pub fn batch_of(sandbox: &Sandbox, flow: &Flow, action_id: &str) -> (String, String) {
    let destination = flow.permit.plan().destination().unwrap().to_string();
    let text = format!("{destination}{SEPARATOR}{action_id}");
    let below = text
        .strip_prefix(&sandbox.fence_text)
        .unwrap()
        .trim_start_matches(SEPARATOR)
        .replace(SEPARATOR, "/");
    (below, text)
}

/// The work root without the quarantine.
pub fn work_tree(sandbox: &Sandbox) -> BTreeMap<String, String> {
    let mut entries = tree(&sandbox.path("work"));
    entries.retain(|rel, _| !rel.starts_with(".ads"));
    entries
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Moment {
    Before,
    Opened,
    Midway(Midway),
}

/// A probe made of a closure.
pub struct Hook<F>(F);

impl<F: FnMut(Moment, &Mutation) -> io::Result<()>> Probe for Hook<F> {
    fn before(&mut self, mutation: &Mutation) -> io::Result<()> {
        (self.0)(Moment::Before, mutation)
    }

    fn opened(&mut self, mutation: &Mutation) -> io::Result<()> {
        (self.0)(Moment::Opened, mutation)
    }

    fn midway(&mut self, mutation: &Mutation, at: Midway) -> io::Result<()> {
        (self.0)(Moment::Midway(at), mutation)
    }
}

pub fn hook(
    executor: Executor,
    probe: impl FnMut(Moment, &Mutation) -> io::Result<()> + Send + 'static,
) -> Executor {
    executor.with_probe(Box::new(Hook(probe)))
}
