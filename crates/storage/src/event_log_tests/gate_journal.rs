use super::*;
use crate::log::GateAppend;
use ads_contracts::{
    CommonActorV1, CommonActorV1Kind, CommonDataClassV1, CommonIdV1, CommonTimestampV1,
    CommonUlidV1, EventEnvelopeV1, EventEnvelopeV1Stream, EventEnvelopeV1Type,
};
use ads_core::gate::{
    ActionPlan, ActionPlanRecord, Actor, ActorKind, Command, DataClass, Event, EventMeta,
    GateHistory, GateJournal, GatePolicy, HostFacts, Id, JournalError, JournalGate,
    OperationRequest, PlanRequest, ShortText, State, TargetRequest, Timestamp, Ulid, Via,
};
use std::num::NonZeroU64;
use std::sync::Barrier;

mod closing;
mod pending;
mod restart;
mod transitions;

const NOW: &str = "2030-01-02T03:04:05Z";

fn meta(seq: u64, serial: u64) -> EventMeta {
    EventMeta {
        seq: NonZeroU64::new(seq).unwrap(),
        id: Ulid::new(format!("01J{serial:023}")).unwrap(),
        ts: Timestamp::new(NOW).unwrap(),
        actor: Actor {
            kind: ActorKind::Daemon,
            id: Id::new("daemon").unwrap(),
        },
        cause: None,
        data_class: DataClass::Internal,
    }
}

fn policy() -> GatePolicy {
    GatePolicy::defaults(&HostFacts {
        user_home: "/home/test",
    })
    .unwrap()
    .with_work_roots(vec![
        ads_core::gate::AbsPath::parse("/home/test/work").unwrap(),
    ])
}

fn create(log: &mut EventLog, action_id: &Id, serial: u64) {
    let plan = ActionPlan::normalize(&PlanRequest {
        operation: OperationRequest::DeleteRecursive,
        targets: vec![TargetRequest {
            path: "/home/test/work/build".into(),
            repo_root: false,
        }],
        work_root: "/home/test/work".into(),
        estimate: None,
    })
    .unwrap();
    JournalGate::new(&policy(), log)
        .plan(action_id.clone(), &plan, meta(1, serial))
        .unwrap();
}

fn request(approval_id: &Id) -> Command {
    Command::RequestApproval {
        approval_id: approval_id.clone(),
        summary: ShortText::new("Remove build").unwrap(),
        expires_at: Timestamp::new("2030-01-02T03:09:05Z").unwrap(),
    }
}

fn approved(log: &mut EventLog) -> (Id, Id) {
    let action_id = Id::new("build").unwrap();
    let approval_id = Id::new("approval-1").unwrap();
    create(log, &action_id, 1);
    let policy = policy();
    let mut gate = JournalGate::new(&policy, log);
    let request = gate
        .apply(&action_id, request(&approval_id), meta(1, 2))
        .unwrap();
    gate.apply(
        &action_id,
        Command::Grant {
            action_id: action_id.clone(),
            approval_id: approval_id.clone(),
            plan_hash: request.plan_hash,
            via: Via::LocalUi,
        },
        meta(2, 3),
    )
    .unwrap();
    (action_id, approval_id)
}

fn pending_ids(log: &EventLog) -> Vec<Id> {
    log.pending_approvals(10, &mut |_| true)
        .unwrap()
        .into_iter()
        .map(|history| history.plan.fields().action_id.clone())
        .collect()
}

fn ask(log: &mut EventLog, name: &str, serial: u64) -> Id {
    let action_id = Id::new(name).unwrap();
    create(log, &action_id, serial);
    JournalGate::new(&policy(), log)
        .apply(
            &action_id,
            request(&Id::new(format!("approval-{name}")).unwrap()),
            meta(1, serial + 1),
        )
        .unwrap();
    action_id
}

fn visited(log: &EventLog) -> Vec<String> {
    let mut seen = Vec::new();
    log.visit_pending_approvals(10, &mut |entry, _, _| {
        seen.push(match entry {
            crate::Pending::History(history) => {
                format!("ok {}", history.plan.fields().action_id.as_str())
            }
            crate::Pending::Unreadable(id, reason) => {
                format!("unreadable {id} {}", reason.code())
            }
        });
        crate::Visit::Take
    })
    .unwrap();
    seen
}

/// The denial `approval.close` writes for `request` of `action_id`.
fn closing(
    kind: &str,
    action_id: &Id,
    request: &crate::OpenRequest,
    serial: u64,
) -> EventEnvelopeV1 {
    let mut data = serde_json::json!({
        "approval_id": request.approval_id,
        "action_id": action_id.as_str(),
        "plan_hash": request.plan_hash,
    });
    if kind.contains("denied") {
        data["reason"] = serde_json::json!("E_HISTORY_UNREADABLE");
    }
    let mut event = gate_event(
        kind,
        &format!("approval/{}", request.approval_id),
        request.next_seq,
        serial,
        data,
    );
    // An expiry is recorded from the deadline on, the first instant the gate accepts.
    if kind.contains("expired") {
        event.ts = CommonTimestampV1::new(&request.expires_at).unwrap();
    }
    event
}

fn open_requests(log: &EventLog, action_id: &Id) -> Vec<crate::OpenRequest> {
    match log.closable_requests(action_id, 100).unwrap() {
        crate::Closable::Requests(open) => open,
        other => panic!("unreadable history expected: {other:?}"),
    }
}
