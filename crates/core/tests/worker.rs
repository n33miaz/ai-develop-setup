use std::collections::HashSet;
use std::num::NonZeroUsize;

use ads_contracts::{
    CommandWorkerClaimResponseV1ResultLease, CommandWorkerClaimResponseV1ResultLeaseBaseCommit,
    CommandWorkerClaimV1, CommandWorkerResultV1, CommonIdV1, CommonQueueTaskStateV1, CommonUlidV1,
    CommonWorkdirAliasV1, RecordQueueTaskV3, RecordTaskQueueV1,
};
use ads_core::worker::{
    ClaimDecision, DEFAULT_POLICY, FetchedBranch, GrantInputs, Lease, LeaseEnd, LeaseEnding,
    MainState, NextStep, ResultDecision, Worker, WorkerPolicy, WorkerRefusal, check_branch,
    decide_claim, decide_result, delivery_branch, leases_to_end, refusal_code,
};
use serde_json::{Value, json};

const NOW: u64 = 1_000_000;
const LEASE_SECS: u64 = 600;
const BASE: &str = "abababababababababababababababababababab";
const HEAD: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

#[test]
fn every_worker_refusal_maps_to_a_closed_remote_code() {
    use ads_contracts::CommandWorkerRefusalV1 as Code;

    let cases = [
        (WorkerRefusal::RoleDisabled, Code::RoleDisabled),
        (WorkerRefusal::UnknownWorker, Code::UnknownWorker),
        (WorkerRefusal::RevokedWorker, Code::RevokedWorker),
        (WorkerRefusal::QueueUnavailable, Code::QueueUnavailable),
        (WorkerRefusal::Conflict, Code::Conflict),
        (WorkerRefusal::LeaseIdInUse, Code::LeaseIdInUse),
        (WorkerRefusal::NotHolder, Code::NotHolder),
        (WorkerRefusal::LeaseExpired, Code::LeaseExpired),
        (WorkerRefusal::LeaseEnded, Code::LeaseEnded),
    ];

    for (refusal, code) in cases {
        assert_eq!(refusal_code(refusal), code);
    }
}

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

fn alias(text: &str) -> CommonWorkdirAliasV1 {
    CommonWorkdirAliasV1::new(text).unwrap()
}

/// A valid ULID that ends with the two digits given.
fn ulid(suffix: &str) -> CommonUlidV1 {
    CommonUlidV1::new(format!("01ARZ3NDEKTSV4RRFFQ69G5F{suffix}")).unwrap()
}

fn meta(device: &str, key: &str) -> Value {
    json!({
        "idempotency_key": ulid(key),
        "origin": "remote",
        "remote": {
            "device_id": device,
            "signature": format!("{}==", "A".repeat(86)),
            "nonce": format!("{}==", "A".repeat(22)),
            "counter": 1,
            "expires_at": "2030-01-02T03:05:05Z"
        }
    })
}

fn claim_for(device: &str, key: &str, aliases: &[&str], tools: &[&str]) -> CommandWorkerClaimV1 {
    serde_json::from_value(json!({
        "jsonrpc": "2.0", "id": ulid("00"), "method": "worker.claim",
        "params": {
            "queue_id": "queue-01", "workspace_aliases": aliases, "tools": tools,
            "_meta": meta(device, key)
        }
    }))
    .unwrap()
}

fn claim(device: &str, key: &str) -> CommandWorkerClaimV1 {
    claim_for(device, key, &["docs"], &["tool-a"])
}

fn result(device: &str, key: &str, lease: &str, outcome: Value) -> CommandWorkerResultV1 {
    serde_json::from_value(json!({
        "jsonrpc": "2.0", "id": ulid("00"), "method": "worker.result",
        "params": { "lease_id": ulid(lease), "outcome": outcome, "_meta": meta(device, key) }
    }))
    .unwrap()
}

fn delivered() -> Value {
    json!({"status": "succeeded", "head_commit": HEAD})
}

fn task(name: &str) -> RecordQueueTaskV3 {
    serde_json::from_value(json!({
        "version": 3, "id": name, "queue_id": "queue-01",
        "origin": {"kind": "manual", "request_id": format!("request-{name}")},
        "title": format!("Do {name}"), "workspace_alias": "docs", "tool": "tool-a",
        "state": "queued", "attempts": 0, "attempt_limit": 2,
        "created_at": "2030-01-02T03:04:05Z", "updated_at": "2030-01-02T03:04:05Z"
    }))
    .unwrap()
}

fn edit<T: serde::Serialize + serde::de::DeserializeOwned>(target: &mut T, key: &str, to: Value) {
    let mut value = serde_json::to_value(&*target).unwrap();
    value[key] = to;
    *target = serde_json::from_value(value).unwrap();
}

fn worker(device: &str) -> Worker {
    Worker {
        device_id: id(device),
        owner_id: id("owner-01"),
        revoked: false,
        queues: vec![id("queue-01")],
        workspace_aliases: vec![alias("docs")],
        tools: vec![id("tool-a")],
        max_leases: None,
    }
}

fn policy() -> WorkerPolicy {
    let text = DEFAULT_POLICY
        .replace("enabled = false", "enabled = true")
        .replace("lease_seconds = 3600", "lease_seconds = 600");
    WorkerPolicy::from_toml(&text).unwrap()
}

struct Main {
    policy: WorkerPolicy,
    workers: Vec<Worker>,
    queue: RecordTaskQueueV1,
    tasks: Vec<RecordQueueTaskV3>,
    leases: Vec<Lease>,
    registered: Vec<CommonIdV1>,
    base: Option<&'static str>,
    now: u64,
}

impl Main {
    /// Two enrolled devices of one owner and an enabled queue with one task.
    fn new() -> Self {
        Self {
            policy: policy(),
            workers: vec![worker("device-a"), worker("device-b")],
            queue: serde_json::from_value(json!({
                "version": 1, "id": "queue-01", "owner_id": "owner-01", "state": "enabled"
            }))
            .unwrap(),
            tasks: vec![task("task-01")],
            leases: Vec::new(),
            registered: vec![id("tool-a")],
            base: Some(BASE),
            now: NOW,
        }
    }

    fn state(&self) -> MainState<'_> {
        MainState {
            policy: &self.policy,
            workers: &self.workers,
            queue: Some((&self.queue, &self.tasks)),
            leases: &self.leases,
            now_secs: self.now,
        }
    }

    fn claim_as(
        &self,
        signer: &str,
        claim: &CommandWorkerClaimV1,
        lease: &str,
    ) -> Result<ClaimDecision, WorkerRefusal> {
        let inputs = GrantInputs {
            lease_id: &ulid(lease),
            registered_tools: &self.registered,
            base_commit: |_: &CommonWorkdirAliasV1| {
                self.base
                    .map(|c| CommandWorkerClaimResponseV1ResultLeaseBaseCommit::new(c).unwrap())
            },
        };
        decide_claim(&self.state(), &id(signer), claim, &inputs)
    }

    fn claim(&self, device: &str, key: &str, lease: &str) -> Result<ClaimDecision, WorkerRefusal> {
        self.claim_as(device, &claim(device, key), lease)
    }

    /// Claims and records the grant, as the log operation of the caller does.
    fn grant(&mut self, device: &str, key: &str, lease: &str) -> Lease {
        let Ok(ClaimDecision::Granted { lease, attempts }) = self.claim(device, key, lease) else {
            panic!("a lease was expected");
        };
        let task = self.task_mut(lease.task_id.as_str());
        edit(task, "state", json!("running"));
        edit(task, "attempts", json!(attempts.get()));
        self.leases.push((*lease).clone());
        *lease
    }

    fn task_mut(&mut self, name: &str) -> &mut RecordQueueTaskV3 {
        let found = self.tasks.iter_mut().find(|t| t.id.as_str() == name);
        found.unwrap()
    }

    fn result(
        &self,
        device: &str,
        key: &str,
        lease: &str,
        outcome: Value,
    ) -> Result<ResultDecision, WorkerRefusal> {
        let command = result(device, key, lease, outcome);
        decide_result(&self.state(), &id(device), &command)
    }

    /// Delivers and records the accepted result on its lease.
    fn finish(&mut self, device: &str, key: &str, lease: &str) {
        let Ok(ResultDecision::Accepted { end, .. }) = self.result(device, key, lease, delivered())
        else {
            panic!("an accepted result was expected");
        };
        let lease = self
            .leases
            .iter_mut()
            .find(|l| l.granted.lease_id == ulid(lease))
            .unwrap();
        lease.ended = Some(end);
        edit(self.task_mut("task-01"), "state", json!("review"));
    }
}

fn granted_task(decision: Result<ClaimDecision, WorkerRefusal>) -> String {
    match decision {
        Ok(ClaimDecision::Granted { lease, .. }) => lease.task_id.as_str().to_owned(),
        other => panic!("a lease was expected, got {other:?}"),
    }
}

#[test]
fn default_policy_loads_with_the_role_off() {
    let policy = WorkerPolicy::from_toml(DEFAULT_POLICY).unwrap();
    assert!(!policy.enabled);
    assert_eq!(policy.lease_seconds.get(), 3600);
    assert_eq!(policy.max_leases.get(), 1);
}

#[test]
fn policy_outside_the_contract_range_is_refused() {
    let load = |from: &str, to: &str| WorkerPolicy::from_toml(&DEFAULT_POLICY.replace(from, to));
    for seconds in ["59", "14401"] {
        let to = format!("lease_seconds = {seconds}");
        assert!(load("lease_seconds = 3600", &to).is_err(), "{seconds}");
    }
    for seconds in ["60", "14400"] {
        let to = format!("lease_seconds = {seconds}");
        assert!(load("lease_seconds = 3600", &to).is_ok(), "{seconds}");
    }
    assert!(load("max_leases = 1", "max_leases = 0").is_err());
    assert!(load("max_leases = 1", "max_leases = 1\nother = 1").is_err());
}

#[test]
fn claim_grants_the_oldest_task_with_the_configured_lease() {
    let mut main = Main::new();
    main.tasks.push(task("task-02"));
    let Ok(ClaimDecision::Granted { lease, attempts }) = main.claim("device-a", "K1", "A1") else {
        panic!("a lease was expected");
    };
    assert_eq!(attempts.get(), 1);
    assert_eq!(lease.device_id, id("device-a"));
    assert_eq!(lease.task_id, id("task-01"));
    assert_eq!(lease.granted_at_secs, NOW);
    let expected: CommandWorkerClaimResponseV1ResultLease = serde_json::from_value(json!({
        "lease_id": ulid("A1"), "title": "Do task-01", "workspace_alias": "docs",
        "tool": "tool-a", "base_commit": BASE, "lease_seconds": LEASE_SECS
    }))
    .unwrap();
    assert_eq!(lease.granted, expected);
}

#[test]
fn disabled_role_refuses_claims_and_results() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.policy.enabled = false;
    assert_eq!(
        main.claim("device-b", "K2", "A2"),
        Err(WorkerRefusal::RoleDisabled)
    );
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::RoleDisabled)
    );
}

#[test]
fn unknown_worker_is_refused() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    assert_eq!(
        main.claim("device-x", "K2", "A2"),
        Err(WorkerRefusal::UnknownWorker)
    );
    assert_eq!(
        main.result("device-x", "R1", "A1", delivered()),
        Err(WorkerRefusal::UnknownWorker)
    );
}

#[test]
fn command_naming_another_device_than_its_signer_is_refused() {
    let mut main = Main::new();
    assert_eq!(
        main.claim_as("device-b", &claim("device-a", "K1"), "A1"),
        Err(WorkerRefusal::UnknownWorker)
    );
    main.grant("device-a", "K1", "A1");
    let command = result("device-a", "R1", "A1", delivered());
    assert_eq!(
        decide_result(&main.state(), &id("device-b"), &command),
        Err(WorkerRefusal::UnknownWorker)
    );
}

#[test]
fn revoked_worker_is_refused_even_with_a_live_lease() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.workers[0].revoked = true;
    for key in ["K1", "K2"] {
        assert_eq!(
            main.claim("device-a", key, "A2"),
            Err(WorkerRefusal::RevokedWorker)
        );
    }
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::RevokedWorker)
    );
}

#[test]
fn unavailable_queues_get_one_refusal() {
    let refused = |main: &Main| {
        assert_eq!(
            main.claim("device-a", "K1", "A1"),
            Err(WorkerRefusal::QueueUnavailable)
        );
    };
    let mut main = Main::new();
    main.workers[0].queues = vec![id("queue-02")];
    refused(&main);

    let mut main = Main::new();
    main.workers[0].owner_id = id("owner-02");
    refused(&main);

    let mut main = Main::new();
    edit(&mut main.queue, "id", json!("queue-02"));
    main.workers[0].queues.push(id("queue-02"));
    refused(&main);

    let main = Main::new();
    let mut state = main.state();
    state.queue = None;
    let inputs = GrantInputs {
        lease_id: &ulid("A1"),
        registered_tools: &main.registered,
        base_commit: |_: &CommonWorkdirAliasV1| None,
    };
    assert_eq!(
        decide_claim(&state, &id("device-a"), &claim("device-a", "K1"), &inputs),
        Err(WorkerRefusal::QueueUnavailable)
    );
}

#[test]
fn task_has_one_holder_at_a_time() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    assert_eq!(
        main.claim("device-b", "K2", "A2"),
        Ok(ClaimDecision::NoTask)
    );
    // The lease alone blocks the task, even if its state still reads `queued`.
    edit(main.task_mut("task-01"), "state", json!("queued"));
    assert_eq!(
        main.claim("device-b", "K2", "A2"),
        Ok(ClaimDecision::NoTask)
    );
    main.tasks.push(task("task-02"));
    assert_eq!(granted_task(main.claim("device-b", "K2", "A2")), "task-02");
}

#[test]
fn local_running_task_does_not_block_a_lease() {
    let mut main = Main::new();
    edit(main.task_mut("task-01"), "attempts", json!(1));
    edit(main.task_mut("task-01"), "state", json!("running"));
    main.tasks.push(task("task-02"));
    assert_eq!(granted_task(main.claim("device-a", "K1", "A1")), "task-02");
}

#[test]
fn withdrawn_lease_frees_a_requeued_task() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.leases[0].ended = Some(LeaseEnd::Withdrawn);
    edit(main.task_mut("task-01"), "state", json!("queued"));
    let Ok(ClaimDecision::Granted { attempts, .. }) = main.claim("device-b", "K2", "A2") else {
        panic!("a lease was expected");
    };
    assert_eq!(attempts.get(), 2);
    // Also when the main machine itself is now running the task.
    edit(main.task_mut("task-01"), "state", json!("running"));
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::LeaseEnded)
    );
    assert_eq!(
        main.claim("device-a", "K1", "A3"),
        Err(WorkerRefusal::LeaseEnded)
    );
}

#[test]
fn lease_limit_comes_from_the_enrollment_or_the_policy() {
    let mut main = Main::new();
    main.tasks.push(task("task-02"));
    main.grant("device-a", "K1", "A1");
    assert_eq!(
        main.claim("device-a", "K2", "A2"),
        Ok(ClaimDecision::NoTask)
    );
    main.workers[0].max_leases = NonZeroUsize::new(2);
    assert_eq!(granted_task(main.claim("device-a", "K2", "A2")), "task-02");
    main.workers[0].max_leases = None;
    main.policy.max_leases = NonZeroUsize::new(2).unwrap();
    assert_eq!(granted_task(main.claim("device-a", "K2", "A2")), "task-02");
}

#[test]
fn only_tasks_allowed_on_both_sides_are_granted() {
    let none = |main: &Main, claim: &CommandWorkerClaimV1, why: &str| {
        let decision = main.claim_as("device-a", claim, "A1");
        assert_eq!(decision, Ok(ClaimDecision::NoTask), "{why}");
    };
    let base = claim("device-a", "K1");

    let main = Main::new();
    let offer = claim_for("device-a", "K1", &["site"], &["tool-a"]);
    none(&main, &offer, "alias not offered");
    let offer = claim_for("device-a", "K1", &["docs"], &["tool-b"]);
    none(&main, &offer, "tool not offered");

    let mut main = Main::new();
    main.workers[0].workspace_aliases = vec![alias("site")];
    let offer = claim_for("device-a", "K1", &["docs", "site"], &["tool-a"]);
    none(&main, &offer, "alias not enrolled");

    let mut main = Main::new();
    main.workers[0].tools = vec![id("tool-b")];
    none(&main, &base, "tool not enrolled");

    let mut main = Main::new();
    main.registered.clear();
    none(&main, &base, "tool not registered");

    let mut main = Main::new();
    main.base = None;
    none(&main, &base, "no base commit");

    let mut main = Main::new();
    edit(&mut main.queue, "state", json!("stopped"));
    none(&main, &base, "stopped queue");

    let mut main = Main::new();
    edit(main.task_mut("task-01"), "attempts", json!(2));
    none(&main, &base, "no attempt left");

    for key in ["title", "tool"] {
        let mut main = Main::new();
        edit(main.task_mut("task-01"), key, Value::Null);
        none(&main, &base, key);
    }
}

#[test]
fn repeated_claim_returns_the_same_lease_until_it_expires() {
    let mut main = Main::new();
    let lease = main.grant("device-a", "K1", "A1");
    edit(&mut main.queue, "state", json!("stopped"));
    main.now = NOW + LEASE_SECS - 1;
    assert_eq!(
        main.claim("device-a", "K1", "A2"),
        Ok(ClaimDecision::Replayed(lease.granted))
    );
    main.now = NOW + LEASE_SECS;
    assert_eq!(
        main.claim("device-a", "K1", "A2"),
        Err(WorkerRefusal::LeaseExpired)
    );
}

#[test]
fn reused_key_is_a_conflict_only_for_the_same_device() {
    let mut main = Main::new();
    main.tasks.push(task("task-02"));
    main.grant("device-a", "K1", "A1");
    for (aliases, tools) in [
        (&["docs", "site"][..], &["tool-a"][..]),
        (&["docs"][..], &["tool-a", "tool-b"][..]),
    ] {
        let other = claim_for("device-a", "K1", aliases, tools);
        assert_eq!(
            main.claim_as("device-a", &other, "A2"),
            Err(WorkerRefusal::Conflict)
        );
    }
    assert_eq!(
        main.result("device-a", "K1", "A1", delivered()),
        Err(WorkerRefusal::Conflict)
    );
    assert_eq!(granted_task(main.claim("device-b", "K1", "A2")), "task-02");
    main.finish("device-a", "R1", "A1");
    assert_eq!(
        main.claim("device-a", "R1", "A2"),
        Err(WorkerRefusal::Conflict)
    );
}

#[test]
fn lease_id_is_never_reused() {
    let mut main = Main::new();
    main.tasks.push(task("task-02"));
    main.grant("device-a", "K1", "A1");
    assert_eq!(
        main.claim("device-b", "K2", "A1"),
        Err(WorkerRefusal::LeaseIdInUse)
    );
}

#[test]
fn result_of_the_holder_is_accepted_with_its_next_step() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    // A queue stopped after the grant still takes the result.
    edit(&mut main.queue, "state", json!("stopped"));
    main.now = NOW + LEASE_SECS - 1;
    for (outcome, expected) in [
        (delivered(), NextStep::CheckBranch),
        (
            json!({"status": "succeeded", "head_commit": null}),
            NextStep::Review,
        ),
        (
            json!({"status": "failed", "reason": "worker_stopped"}),
            NextStep::Fail,
        ),
    ] {
        let expected = ResultDecision::Accepted {
            task_id: id("task-01"),
            end: LeaseEnd::Result {
                key: ulid("R1"),
                outcome: serde_json::from_value(outcome.clone()).unwrap(),
            },
            next: expected,
        };
        assert_eq!(main.result("device-a", "R1", "A1", outcome), Ok(expected));
    }
}

#[test]
fn result_from_another_device_or_for_an_unknown_lease_is_refused() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    assert_eq!(
        main.result("device-b", "R1", "A1", delivered()),
        Err(WorkerRefusal::NotHolder)
    );
    assert_eq!(
        main.result("device-a", "R1", "A9", delivered()),
        Err(WorkerRefusal::NotHolder)
    );
}

#[test]
fn late_result_is_refused_even_if_nobody_took_the_task() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.now = NOW + LEASE_SECS;
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::LeaseExpired)
    );
}

#[test]
fn expired_lease_lets_another_worker_take_the_requeued_task() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.now = NOW + LEASE_SECS;
    // Expiry alone does not requeue: the task is still `running`.
    assert_eq!(
        main.claim("device-b", "K2", "A2"),
        Ok(ClaimDecision::NoTask)
    );
    edit(main.task_mut("task-01"), "state", json!("queued"));
    main.grant("device-b", "K2", "A2");
    // The clock goes back: the first lease reads as live, but it is no longer the current one.
    main.now = NOW + 1;
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::LeaseEnded)
    );
    assert!(main.result("device-b", "R2", "A2", delivered()).is_ok());
}

/// `device-a` let `A1` expire, `device-b` took the task as `A2` and the clock went back.
fn superseded_after_a_clock_rewind() -> Main {
    let mut main = Main::new();
    edit(main.task_mut("task-01"), "attempt_limit", json!(3));
    main.grant("device-a", "K1", "A1");
    main.now = NOW + LEASE_SECS;
    edit(main.task_mut("task-01"), "state", json!("queued"));
    main.grant("device-b", "K2", "A2");
    main.now = NOW + 1;
    main
}

#[test]
fn superseded_lease_is_not_replayed() {
    let main = superseded_after_a_clock_rewind();
    assert_eq!(
        main.claim("device-a", "K1", "A3"),
        Err(WorkerRefusal::LeaseEnded)
    );
}

#[test]
fn superseded_lease_does_not_count_against_the_limit() {
    let mut main = superseded_after_a_clock_rewind();
    main.tasks.push(task("task-02"));
    assert_eq!(granted_task(main.claim("device-a", "K3", "A3")), "task-02");
}

#[test]
fn superseded_lease_does_not_hold_its_task() {
    let mut main = superseded_after_a_clock_rewind();
    main.leases[1].ended = Some(LeaseEnd::Withdrawn);
    edit(main.task_mut("task-01"), "state", json!("queued"));
    assert_eq!(granted_task(main.claim("device-b", "K3", "A3")), "task-01");
}

#[test]
fn claim_for_a_task_that_left_running_is_not_replayed() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    for state in ["cancelled", "failed", "review", "done", "queued"] {
        edit(main.task_mut("task-01"), "state", json!(state));
        assert_eq!(
            main.claim("device-a", "K1", "A2"),
            Err(WorkerRefusal::LeaseEnded),
            "{state}"
        );
    }
}

#[test]
fn lease_on_the_queue_of_another_owner_is_refused() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.workers[0].owner_id = id("owner-02");
    assert_eq!(
        main.claim("device-a", "K1", "A2"),
        Err(WorkerRefusal::QueueUnavailable)
    );
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::QueueUnavailable)
    );
}

#[test]
fn lease_keeps_the_duration_it_was_granted_with() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.policy =
        WorkerPolicy::from_toml(&DEFAULT_POLICY.replace("enabled = false", "enabled = true"))
            .unwrap();
    main.now = NOW + LEASE_SECS;
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::LeaseExpired)
    );
}

#[test]
fn only_one_result_is_accepted_per_lease() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.finish("device-a", "R1", "A1");
    main.now = NOW + LEASE_SECS;
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Ok(ResultDecision::Replayed)
    );
    let failed = json!({"status": "failed", "reason": "tool_failed"});
    assert_eq!(
        main.result("device-a", "R1", "A1", failed),
        Err(WorkerRefusal::Conflict)
    );
    assert_eq!(
        main.result("device-a", "R2", "A1", delivered()),
        Err(WorkerRefusal::Conflict)
    );
}

#[test]
fn result_for_a_task_that_left_running_is_refused() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    let failed = json!({"status": "failed", "reason": "tool_failed"});
    for state in ["cancelled", "failed", "review", "queued"] {
        edit(main.task_mut("task-01"), "state", json!(state));
        for outcome in [delivered(), failed.clone()] {
            assert_eq!(
                main.result("device-a", "R1", "A1", outcome),
                Err(WorkerRefusal::LeaseEnded),
                "{state}"
            );
        }
    }
}

#[test]
fn the_delivery_branch_is_named_after_the_lease() {
    let lease_id = ulid("01");

    assert_eq!(
        delivery_branch(&lease_id),
        "worker/01ARZ3NDEKTSV4RRFFQ69G5F01"
    );
}

#[test]
fn a_delivered_commit_reaches_review_only_when_the_branch_matches_it() {
    use ads_contracts::CommonQueueTaskStateV1 as State;

    let head = serde_json::from_value(json!(HEAD)).unwrap();
    let fetched = |tip, descends_from_base| {
        Some(FetchedBranch {
            tip,
            descends_from_base,
        })
    };
    let cases = [
        (fetched(HEAD, true), State::Review),
        (fetched(BASE, true), State::Failed),
        (fetched(HEAD, false), State::Failed),
        (fetched(&HEAD[..12], true), State::Failed),
        (None, State::Failed),
    ];

    for (branch, state) in cases {
        assert_eq!(check_branch(&head, branch), state, "{branch:?}");
    }
}

impl Main {
    /// What ends now, with `leased` as the tasks whose current run is on a worker.
    fn endings(&self, leased: &[&str]) -> Vec<LeaseEnding> {
        let leased: HashSet<_> = leased.iter().map(|task| id(task)).collect();
        leases_to_end(&self.state(), &leased)
    }
}

fn ending(lease: &str, end: LeaseEnd, task_to: Option<CommonQueueTaskStateV1>) -> LeaseEnding {
    LeaseEnding {
        lease_id: ulid(lease),
        end,
        task_id: id("task-01"),
        task_to,
    }
}

#[test]
fn a_lease_ends_and_fails_its_task_only_when_its_time_is_over() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.now = NOW + LEASE_SECS - 1;
    assert_eq!(main.endings(&["task-01"]), []);

    main.now = NOW + LEASE_SECS;
    // Neither switch may leave the task held for good.
    main.policy.enabled = false;
    edit(&mut main.queue, "state", json!("stopped"));
    let failed = Some(CommonQueueTaskStateV1::Failed);
    assert_eq!(
        main.endings(&["task-01"]),
        [ending("A1", LeaseEnd::Expired, failed)]
    );
}

#[test]
fn a_lease_ends_at_once_when_its_device_is_no_longer_a_worker_of_the_owner() {
    let revoked: fn(&mut Main) = |main| main.workers[0].revoked = true;
    let removed: fn(&mut Main) = |main| drop(main.workers.remove(0));
    let moved: fn(&mut Main) = |main| main.workers[0].owner_id = id("owner-02");
    for change in [revoked, removed, moved] {
        let mut main = Main::new();
        main.tasks.push(task("task-02"));
        main.grant("device-a", "K1", "A1");
        main.grant("device-b", "K2", "A2");
        change(&mut main);
        // The lease of the other device goes on.
        let failed = Some(CommonQueueTaskStateV1::Failed);
        assert_eq!(
            main.endings(&["task-01", "task-02"]),
            [ending("A1", LeaseEnd::Withdrawn, failed)]
        );
    }
}

#[test]
fn a_lease_whose_task_left_it_ends_without_moving_the_task() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    for state in ["cancelled", "failed", "review", "done", "queued"] {
        edit(main.task_mut("task-01"), "state", json!(state));
        // Also when the caller's set still lists the task.
        for leased in [&[][..], &["task-01"]] {
            assert_eq!(
                main.endings(leased),
                [ending("A1", LeaseEnd::Withdrawn, None)],
                "{state}"
            );
        }
    }
    // The main machine runs the task itself now: its run is not the one that expired.
    edit(main.task_mut("task-01"), "state", json!("running"));
    assert_eq!(main.endings(&[]), [ending("A1", LeaseEnd::Withdrawn, None)]);
    main.now = NOW + LEASE_SECS;
    assert_eq!(main.endings(&[]), [ending("A1", LeaseEnd::Expired, None)]);
}

#[test]
fn a_superseded_lease_ends_without_moving_the_task_of_the_later_one() {
    let mut main = superseded_after_a_clock_rewind();
    assert_eq!(
        main.endings(&["task-01"]),
        [ending("A1", LeaseEnd::Withdrawn, None)]
    );
    main.now = NOW + LEASE_SECS;
    assert_eq!(
        main.endings(&["task-01"]),
        [ending("A1", LeaseEnd::Expired, None)]
    );
}

#[test]
fn leases_already_ended_or_of_another_queue_are_left_alone() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.now = NOW + LEASE_SECS;
    main.leases[0].queue_id = id("queue-02");
    assert_eq!(main.endings(&["task-01"]), []);
    main.leases[0].queue_id = id("queue-01");
    for end in [LeaseEnd::Withdrawn, LeaseEnd::Expired] {
        main.leases[0].ended = Some(end);
        assert_eq!(main.endings(&["task-01"]), []);
    }

    // An accepted result waits for its branch check, however long that takes.
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.finish("device-a", "R1", "A1");
    edit(main.task_mut("task-01"), "state", json!("running"));
    main.now = NOW + LEASE_SECS;
    assert_eq!(main.endings(&["task-01"]), []);
}

#[test]
fn a_task_with_an_inconsistent_count_is_cancelled_instead_of_staying_held() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    edit(main.task_mut("task-01"), "attempts", json!(0));
    main.now = NOW + LEASE_SECS;
    let cancelled = Some(CommonQueueTaskStateV1::Cancelled);
    assert_eq!(
        main.endings(&["task-01"]),
        [ending("A1", LeaseEnd::Expired, cancelled)]
    );
}

#[test]
fn a_recorded_expiry_outlives_a_clock_rewind() {
    let mut main = Main::new();
    main.grant("device-a", "K1", "A1");
    main.leases[0].ended = Some(LeaseEnd::Expired);
    main.now = NOW + 1;
    assert_eq!(
        main.claim("device-a", "K1", "A2"),
        Err(WorkerRefusal::LeaseExpired)
    );
    assert_eq!(
        main.result("device-a", "R1", "A1", delivered()),
        Err(WorkerRefusal::LeaseExpired)
    );
    // It neither holds the task nor counts against the limit.
    edit(main.task_mut("task-01"), "state", json!("queued"));
    assert_eq!(granted_task(main.claim("device-a", "K2", "A2")), "task-01");
}
