impl ApprovalDesk {
    /// [`Self::with_gates`], which only fails when the desk stays busy.
    fn with_gates_ok<R>(&self, act: impl FnOnce(&mut ProductLog, &mut [SessionGate]) -> R) -> R {
        self.with_gates(act).unwrap()
    }
}

use super::*;
use crate::audit::TestVault;
use crate::auth::Token;
use ads_contracts::EventEnvelopeV1Stream;
use ads_core::digest::sha256_text;
use ads_core::gate::{
    Estimate, GatePolicy, HostFacts, OperationRequest, PlanRequest, ShortText, TargetRequest,
};
use std::fs;
use std::path::{Path, PathBuf};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

#[path = "approvals_tests/gate_records.rs"]
mod gate_records;
#[path = "approvals_tests/unreadable_requests.rs"]
mod unreadable_requests;

/// Session folders under one fence, their product log, its vault and the files made here.
struct Bench {
    root: PathBuf,
    work: String,
    storage: String,
    vault: TestVault,
    log: Option<ProductLog>,
    made: Vec<PathBuf>,
}

impl Bench {
    fn new() -> Self {
        Self::with_storage("")
    }

    /// A bench whose log reads `storage` over the storage defaults.
    fn with_storage(storage: &str) -> Self {
        let mut unique = [0_u8; 16];
        getrandom::fill(&mut unique).unwrap();
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.test-tmp");
        let root = base.join(format!("approvals-{:032x}", u128::from_be_bytes(unique)));
        fs::create_dir_all(root.join("fence").join("work")).unwrap();
        let resolved = fs::canonicalize(&root).unwrap();
        let resolved = resolved.to_str().unwrap();
        let root = PathBuf::from(resolved.strip_prefix(r"\\?\").unwrap_or(resolved));
        let work = root.join("fence").join("work").to_str().unwrap().to_owned();
        let vault = TestVault::default();
        let log = crate::audit::test_product_log(&root, storage, &vault);
        let mut bench = Self {
            work,
            root,
            storage: storage.to_owned(),
            vault,
            log: Some(log),
            made: Vec::new(),
        };
        let build = bench.at(&bench.work.clone(), "build.log");
        bench.file(&build);
        bench
    }

    fn at(&self, folder: &str, name: &str) -> String {
        format!("{folder}{}{name}", std::path::MAIN_SEPARATOR)
    }

    /// Writes a file this bench removes when it is dropped.
    fn file(&mut self, path: &str) {
        fs::write(path, "content").unwrap();
        self.made.push(PathBuf::from(path));
    }

    /// A second session folder beside the first one, with its own `build.log`.
    fn other_work(&mut self) -> String {
        let other = self.root.join("fence").join("other");
        fs::create_dir_all(&other).unwrap();
        let other = other.to_str().unwrap().to_owned();
        let build = self.at(&other, "build.log");
        self.file(&build);
        other
    }

    fn fence(&self) -> PathBuf {
        self.root.join("fence")
    }

    fn gate(&self, overrides: &str) -> SessionGate {
        self.gate_in(&self.work.clone(), overrides)
    }

    fn gate_in(&self, work: &str, overrides: &str) -> SessionGate {
        let home = self.fence().join("fake-home");
        let policy = GatePolicy::from_toml_str(
            overrides,
            &HostFacts {
                user_home: home.to_str().unwrap(),
            },
        )
        .unwrap();
        let root = AbsPath::parse(work).unwrap();
        SessionGate::new(
            root.clone(),
            vec![root],
            policy,
            self.log.as_ref().unwrap(),
            &self.fence(),
        )
        .unwrap()
        .with_limits(limits(""))
    }

    /// The log opened again on the same database and vault.
    fn reopen(&self) -> ProductLog {
        crate::audit::test_product_log(&self.root, &self.storage, &self.vault)
    }

    /// Plans a delete of 10 items, over the approval limit of `OVER_LIMIT`, and asks for
    /// approval. Returns the action, its approval and its plan hash.
    fn waiting(&mut self, gate: &SessionGate, name: &str) -> (Id, Id, String) {
        self.waiting_since(gate, name, 0)
    }

    /// Like [`Self::waiting`], planned and asked `hours` ago with a validity of one hour.
    fn waiting_since(&mut self, gate: &SessionGate, name: &str, hours: i64) -> (Id, Id, String) {
        let work = gate.work_root().to_string();
        let request = PlanRequest {
            operation: OperationRequest::Delete,
            targets: vec![TargetRequest {
                path: self.at(&work, "build.log"),
                repo_root: false,
            }],
            work_root: work,
            estimate: Some(Estimate {
                items: 10,
                bytes: 3,
            }),
        };
        self.ask(gate, name, request, hours)
    }

    /// Plans `request`, `hours` ago, and asks for approval with a validity of one hour.
    fn ask(
        &mut self,
        gate: &SessionGate,
        name: &str,
        request: PlanRequest,
        hours: i64,
    ) -> (Id, Id, String) {
        let at = |offset: i64| {
            (OffsetDateTime::now_utc() + Duration::hours(offset))
                .replace_nanosecond(0)
                .unwrap()
                .format(&Rfc3339)
                .unwrap()
        };
        let asked_at = at(-hours);
        let log = self.log.as_mut().unwrap();
        let action_id = Id::new(name).unwrap();
        let approval_id = Id::new(format!("appr-{name}")).unwrap();
        let planned = gate
            .plan(log, action_id.clone(), request, daemon_meta(1, &asked_at))
            .unwrap();
        assert_eq!(planned.state, State::Planned);
        let expires = at(1 - hours);
        let asked = gate
            .apply(
                log,
                &action_id,
                Command::RequestApproval {
                    approval_id: approval_id.clone(),
                    summary: ShortText::new("Remove what the plan names").unwrap(),
                    expires_at: Timestamp::new(expires).unwrap(),
                },
                daemon_meta(1, &asked_at),
            )
            .unwrap();
        (action_id, approval_id, asked.plan_hash.as_str().to_owned())
    }

    fn desk(&mut self, gates: Vec<SessionGate>) -> ApprovalDesk {
        desk_over(self.log.take().unwrap(), gates)
    }
}

fn desk_over(log: ProductLog, gates: Vec<SessionGate>) -> ApprovalDesk {
    desk_with(log, gates, list_bytes())
}

/// The default ceiling of `approval.list`.
fn list_bytes() -> usize {
    crate::api::ApiConfig::from_toml_str("")
        .unwrap()
        .approval_list_max_bytes
}

fn desk_with(log: ProductLog, gates: Vec<SessionGate>, max_list_bytes: usize) -> ApprovalDesk {
    ApprovalDesk::new(
        log,
        gates,
        ApprovalOwner {
            owner_id: Id::new("owner-01").unwrap(),
            device_id: Id::new("device-01").unwrap(),
        },
        max_list_bytes,
    )
}

impl Drop for Bench {
    fn drop(&mut self) {
        drop(self.log.take());
        // Only the files this bench made, one by one; the folders stay in `.test-tmp`.
        for path in &self.made {
            let _ = fs::remove_file(path);
        }
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let name = format!("audit.db{suffix}");
            let _ = fs::remove_file(self.root.join("audit").join(name));
        }
    }
}

fn daemon_meta(seq: u64, ts: &str) -> EventMeta {
    EventMeta {
        id: Ulid::new(new_id().unwrap()).unwrap(),
        ts: Timestamp::new(ts).unwrap(),
        seq: NonZeroU64::new(seq).unwrap(),
        actor: Actor {
            kind: ActorKind::Daemon,
            id: Id::new("core").unwrap(),
        },
        cause: None,
        data_class: DataClass::Internal,
    }
}

fn session() -> LocalSession {
    let token = Token::generate().unwrap();
    let url = token.launch_url("http://127.0.0.1:5173", 1);
    token
        .open_session(url.rsplit("token=").next().unwrap())
        .unwrap()
}

fn params(action: &Id, approval: &Id, hash: &str, decision: &str) -> CommandApprovalAnswerV1Params {
    serde_json::from_value(json!({
        "action_id": action, "approval_id": approval, "plan_hash": hash, "decision": decision,
        "_meta": {"idempotency_key": new_id().unwrap(), "origin": "local"}
    }))
    .unwrap()
}

/// Every event of `stream`, as JSON with its position in the whole log.
fn stream(desk: &ApprovalDesk, name: &str) -> Vec<(i64, Value)> {
    let stream: EventEnvelopeV1Stream = serde_json::from_value(json!(name)).unwrap();
    desk.with_gates_ok(|log, _| {
        log.log()
            .unwrap()
            .read_stream(&stream, 1, 100)
            .unwrap()
            .into_iter()
            .map(|stored| {
                (
                    stored.position.get(),
                    serde_json::to_value(stored.event).unwrap(),
                )
            })
            .collect()
    })
}

#[test]
fn an_answer_times_out_while_the_gate_owns_the_desk_or_log() {
    use std::sync::mpsc;
    use std::time::Duration;

    let mut bench = Bench::with_storage("busy_timeout_ms = 50");
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&gate, "act-busy");
    let shared = bench.log.as_ref().unwrap().shared_log();
    let desk = bench.desk(vec![gate]);
    let answer = params(&action, &approval, &hash, "approve");
    let cause = new_id().unwrap();

    for hold_desk in [true, false] {
        let (entered, waiting) = mpsc::channel();
        let (release, released) = mpsc::channel();
        std::thread::scope(|scope| {
            let desk = &desk;
            let shared = &shared;
            scope.spawn(move || {
                let pause = || {
                    entered.send(()).unwrap();
                    let _ = released.recv_timeout(Duration::from_secs(10));
                };
                if hold_desk {
                    desk.with_gates(|_, _| pause()).unwrap();
                } else {
                    let _guard = shared.lock().unwrap();
                    pause();
                }
            });
            waiting.recv_timeout(Duration::from_secs(10)).unwrap();
            let (done, result) = mpsc::channel();
            let answer = &answer;
            let cause = &cause;
            scope.spawn(move || {
                done.send(desk.answer(&session(), answer, cause)).unwrap();
            });
            let outcome = result.recv_timeout(Duration::from_secs(2));
            let _ = release.send(());
            assert_eq!(outcome.unwrap(), Err(ApiError::StorageBusy));
        });
    }

    assert_eq!(desk.answer(&session(), &answer, &cause), Ok(false));
}

const OVER_LIMIT: &str = "approval_item_limit = 5";

#[test]
fn restart_fails_started_and_waiting_actions_once() {
    let mut bench = Bench::new();
    // Recovery must not depend on whether the volume supports definitive deletes.
    let gate = bench
        .gate(OVER_LIMIT)
        .with_limits(
            ads_adapter_fs::Limits::from_toml_str("definitive_delete = \"refuse\"").unwrap(),
        )
        .after_license(|| panic!("interrupted after start"));
    let seen = bench.at(&bench.work, "build.log");
    let other = bench.at(&bench.work, "other.log");
    bench.file(&other);
    let request = |path: &str| PlanRequest {
        operation: OperationRequest::Delete,
        work_root: gate.work_root().to_string(),
        targets: vec![TargetRequest {
            path: path.to_owned(),
            repo_root: false,
        }],
        estimate: Some(Estimate {
            items: 10,
            bytes: b"content".len() as u64,
        }),
    };
    let (action, approval, hash) = bench.ask(&gate, "started", request(&seen), 0);
    let (waiting, waiting_approval, _) = bench.ask(&gate, "waiting", request(&other), 0);
    let desk = bench.desk(vec![gate]);
    desk.answer(
        &session(),
        &params(&action, &approval, &hash, "approve"),
        &new_id().unwrap(),
    )
    .unwrap();
    let ts = now_ts().unwrap();
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        desk.with_gates_ok(|log, gates| {
            gates[0].execute(log, &action, daemon_meta(2, &ts), daemon_meta(3, &ts))
        })
    }));
    let panic = match interrupted {
        Err(panic) => panic,
        Ok(Ok(outcome)) => panic!("execution was not interrupted: {:?}", outcome.operation),
        Ok(Err(error)) => panic!("execution was refused before interruption: {error}"),
    };
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"interrupted after start")
    );
    drop(desk);

    for restart in 0..2 {
        let log = bench.reopen();
        if restart == 0 {
            let mut db = log.log().unwrap();
            let started = db.load(&action).unwrap();
            assert_eq!(
                ads_core::gate::replay(&started.events).unwrap().state,
                State::Executing {
                    approval_id: Some(approval.clone()),
                }
            );
            let history = db.load(&waiting).unwrap();
            assert!(matches!(
                ads_core::gate::replay(&history.events).unwrap().state,
                State::AwaitingApproval { approval_id, .. } if approval_id == waiting_approval
            ));
        }
        let ids = serde_json::from_value(
            json!({"owner_id":"owner-01","device_id":"device-01","queue_id":"queue-01"}),
        )
        .unwrap();
        let (_, desk) = crate::product::controls(log, ids, &[], list_bytes()).unwrap();
        for (id, count) in [(&action, 3), (&waiting, 2)] {
            let events = stream(&desk, &format!("action/{}", id.as_str()));
            assert_eq!(events.len(), count);
            assert_eq!(
                events.last().unwrap().1["data"]["error_code"],
                "E_DAEMON_RESTARTED"
            );
            desk.with_gates_ok(|log, _| {
                let history = log.log().unwrap().load(id).unwrap();
                assert_eq!(
                    ads_core::gate::replay(&history.events).unwrap().state,
                    State::Failed
                );
            });
        }
        assert_eq!(fs::read(&seen).unwrap(), b"content");
        assert_eq!(fs::read(&other).unwrap(), b"content");
    }
}

#[test]
fn the_list_carries_the_plan_record_and_an_approval_is_recorded_before_the_grant() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&gate, "act-grant");
    let desk = bench.desk(vec![gate]);
    let session = session();

    let pending = desk.pending(&session).unwrap().approvals;
    let reply = json!({
        "jsonrpc": "2.0", "id": new_id().unwrap(),
        "result": {"approvals": pending, "more": false, "unreadable": 0}
    });
    checked("urn:ads:command:approval.list.response:4", reply).unwrap();
    let [item] = &pending[..] else {
        panic!("expected one pending approval: {pending:?}");
    };
    let plan =
        desk.with_gates_ok(|log, _| log.log().unwrap().load(&action).unwrap().plan.to_json());
    assert_eq!(item["plan"], plan);
    assert_eq!(item["plan"]["quarantined"], true);
    assert!(item["plan"]["destination"].is_string());
    assert_eq!(item["approval_id"], approval.as_str());
    assert_eq!(item["not_approvable"], json!([]));

    let cause = new_id().unwrap();
    desk.answer(
        &session,
        &params(&action, &approval, &hash, "approve"),
        &cause,
    )
    .unwrap();
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    let [(answered_at, record)] = &answers[..] else {
        panic!("expected one answer record: {answers:?}");
    };
    assert_eq!(
        record["actor"],
        json!({"kind": "device", "id": "device-01"})
    );
    assert_eq!(record["cause"], cause.as_str());
    assert_eq!(record["data"]["owner_id"], "owner-01");
    assert_eq!(record["data"]["decision"], "approve");
    assert_eq!(record["data"]["plan_hash"], hash.as_str());
    assert!(record["ts"].is_string());
    let decisions = stream(&desk, &format!("approval/{}", approval.as_str()));
    let (granted_at, granted) = decisions.last().unwrap();
    assert_eq!(granted["type"], "urn:ads:event:approval.granted:2");
    assert_eq!(granted["actor"], record["actor"]);
    assert_eq!(granted["cause"], record["id"]);
    assert!(answered_at < granted_at, "the answer is recorded first");
    assert!(desk.pending(&session).unwrap().approvals.is_empty());
    let state = desk.with_gates_ok(|log, gates| gates[0].inspect(log, &action).unwrap().state);
    assert!(matches!(state, State::Approved { .. }), "{state:?}");
}

#[test]
fn an_answered_approval_is_refused_and_not_recorded_again() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&gate, "act-twice");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let deny = params(&action, &approval, &hash, "deny");
    desk.answer(&session, &deny, &new_id().unwrap()).unwrap();
    for decision in ["approve", "deny"] {
        let again = params(&action, &approval, &hash, decision);
        assert_eq!(
            desk.answer(&session, &again, &new_id().unwrap()),
            Err(ApiError::ApprovalAlreadyAnswered),
            "{decision}"
        );
    }
    assert_eq!(
        stream(&desk, &format!("answer/{}", approval.as_str())).len(),
        1
    );
    let decisions = stream(&desk, &format!("approval/{}", approval.as_str()));
    assert_eq!(decisions.len(), 2, "requested and one denial");
    assert_eq!(decisions[1].1["type"], "urn:ads:event:approval.denied:2");
}

#[test]
fn unknown_ids_are_refused_before_anything_is_written() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&gate, "act-unknown");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let other = Id::new("act-other").unwrap();
    let other_approval = Id::new("appr-other").unwrap();
    for answer in [
        params(&other, &approval, &hash, "approve"),
        params(&action, &other_approval, &hash, "deny"),
    ] {
        assert_eq!(
            desk.answer(&session, &answer, &new_id().unwrap()),
            Err(ApiError::ApprovalNotFound)
        );
    }
    for approval in [&approval, &other_approval] {
        assert!(stream(&desk, &format!("answer/{}", approval.as_str())).is_empty());
    }
    assert_eq!(
        stream(&desk, &format!("approval/{}", approval.as_str())).len(),
        1
    );
    assert_eq!(desk.pending(&session).unwrap().approvals.len(), 1);
}

#[test]
fn an_answer_to_another_plan_is_recorded_and_refused() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, _) = bench.waiting(&gate, "act-other-plan");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let seen = format!("sha256:{}", "0".repeat(64));
    let approve = params(&action, &approval, &seen, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalStale)
    );
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    let [(_, record)] = &answers[..] else {
        panic!("expected the answer record: {answers:?}");
    };
    assert_eq!(record["data"]["plan_hash"], seen.as_str());
    assert_eq!(record["data"]["owner_id"], "owner-01");
    assert_eq!(
        stream(&desk, &format!("approval/{}", approval.as_str())).len(),
        1
    );
    assert_eq!(desk.pending(&session).unwrap().approvals.len(), 1);
}

#[test]
fn an_answer_after_the_validity_is_recorded_and_expires_the_approval() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting_since(&gate, "act-late", 2);
    let desk = bench.desk(vec![gate]);
    let session = session();
    assert_eq!(desk.pending(&session).unwrap().approvals.len(), 1);
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalStale)
    );
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    let [(answered_at, record)] = &answers[..] else {
        panic!("expected the answer record: {answers:?}");
    };
    let decisions = stream(&desk, &format!("approval/{}", approval.as_str()));
    let (expired_at, expired) = decisions.last().unwrap();
    assert_eq!(expired["type"], "urn:ads:event:approval.expired:2");
    assert_eq!(expired["cause"], record["id"]);
    assert!(answered_at < expired_at);
    assert!(desk.pending(&session).unwrap().approvals.is_empty());
    let deny = params(&action, &approval, &hash, "deny");
    assert_eq!(
        desk.answer(&session, &deny, &new_id().unwrap()),
        Err(ApiError::ApprovalAlreadyAnswered)
    );
}

#[tokio::test]
async fn approving_after_a_policy_change_returns_a_refusal_and_closes_the_request() {
    use crate::api::{authenticate, fake_service};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::Arc;
    use tokio_tungstenite::tungstenite::Message;

    let mut bench = Bench::new();
    let original = bench.gate(OVER_LIMIT);
    let (changed, approval, hash) = bench.waiting(&original, "act-policy-changed");
    let other = bench.other_work();
    let unchanged_gate = bench.gate_in(&other, OVER_LIMIT);
    let (unchanged, _, _) = bench.waiting(&unchanged_gate, "act-policy-unchanged");
    let replacement = bench.gate("approval_item_limit = 500");
    let desk = Arc::new(bench.desk(vec![replacement, unchanged_gate]));
    let (api, _, _, peer) = fake_service().await;
    let api = api.with_approvals(desk);
    let port = api.port().unwrap();
    let url = api.launch_url().unwrap();
    let (_, token) = url.split_once("&token=").unwrap();
    let server = tokio::spawn(api.run());

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut ws = authenticate(port, token).await;
        let mut exchange = async |method: &str, mut params: Value| {
            let id = new_id().unwrap();
            params["_meta"] = json!({"origin": "local", "idempotency_key": id});
            let command = json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params
            });
            ws.send(Message::Text(command.to_string().into()))
                .await
                .unwrap();
            let reply: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(reply["id"], id);
            reply
        };

        let reply = exchange("approval.list", json!({})).await;
        let result = &reply["result"];
        assert_eq!(result["more"], false);
        assert_eq!(result["unreadable"], 0);
        let [changed_item, unchanged_item] = result["approvals"].as_array().unwrap().as_slice()
        else {
            panic!("expected both pending approvals: {reply}");
        };
        assert_eq!(changed_item["action_id"], changed.as_str());
        assert_eq!(changed_item["not_approvable"], json!(["policy_changed"]));
        assert_eq!(unchanged_item["action_id"], unchanged.as_str());
        assert_eq!(unchanged_item["not_approvable"], json!([]));

        let refused = exchange(
            "approval.answer",
            json!({
                "action_id": changed, "approval_id": approval,
                "plan_hash": hash, "decision": "approve"
            }),
        )
        .await;
        assert_eq!(refused["error"]["code"], -32021, "{refused}");

        let remaining = exchange("approval.list", json!({})).await;
        let result = &remaining["result"];
        assert_eq!(result["more"], false);
        assert_eq!(result["unreadable"], 0);
        let approvals = result["approvals"].as_array().unwrap();
        assert_eq!(only(approvals)["action_id"], unchanged.as_str());
    })
    .await
    .expect("approval exchange timed out");
    server.abort();
    peer.abort();
}

#[test]
fn approving_after_a_policy_change_records_the_answer_and_the_denial() {
    let mut bench = Bench::new();
    let planned_under = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&planned_under, "act-policy");
    let (manual, manual_approval, manual_hash) =
        bench.waiting(&planned_under, "act-policy-manual-denial");
    // The same session folder, now under a policy that would allow the plan as it is.
    let allowing = bench.gate("approval_item_limit = 500");
    let desk = bench.desk(vec![allowing]);
    let session = session();
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalPolicyChanged)
    );
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    let [(answered_at, record)] = &answers[..] else {
        panic!("expected the answer record: {answers:?}");
    };
    assert_eq!(record["data"]["decision"], "approve");
    let decisions = stream(&desk, &format!("approval/{}", approval.as_str()));
    let (denied_at, denied) = decisions.last().unwrap();
    assert_eq!(denied["type"], "urn:ads:event:approval.denied:2");
    assert_eq!(denied["data"]["reason"], "E_POLICY_CHANGED");
    assert!(answered_at < denied_at);
    let state = desk.with_gates_ok(|log, gates| gates[0].inspect(log, &action).unwrap().state);
    assert_eq!(state, State::ApprovalDenied);

    let deny = params(&manual, &manual_approval, &manual_hash, "deny");
    assert_eq!(desk.answer(&session, &deny, &new_id().unwrap()), Ok(false));
    assert!(desk.pending(&session).unwrap().approvals.is_empty());
}

#[test]
fn a_disabled_control_refuses_everything() {
    let session = session();
    let id = Id::new("act").unwrap();
    let hash = format!("sha256:{}", "0".repeat(64));
    assert_eq!(
        DisabledApprovals.pending(&session),
        Err(ApiError::ApprovalNotConfigured)
    );
    assert_eq!(
        DisabledApprovals.answer(&session, &params(&id, &id, &hash, "approve"), "cause"),
        Err(ApiError::ApprovalNotConfigured)
    );
}

/// The same answer sent again, with the key of the first one.
fn again(answer: &CommandApprovalAnswerV1Params) -> CommandApprovalAnswerV1Params {
    answer.clone()
}

/// Executes `action` with the next `seq` of its stream for the start and the outcome, so
/// that an error comes from the gate and never from a sequence the journal refuses.
fn execute(desk: &ApprovalDesk, action: &Id) -> Result<(), JournalError> {
    let now = now_ts().unwrap();
    let next = stream(desk, &format!("action/{}", action.as_str())).len() as u64 + 1;
    desk.with_gates_ok(|log, gates| {
        gates[0]
            .execute(
                log,
                action,
                daemon_meta(next, &now),
                daemon_meta(next + 1, &now),
            )
            .map(|_| ())
    })
}

fn state(desk: &ApprovalDesk, action: &Id) -> State {
    desk.with_gates_ok(|log, gates| gates[0].inspect(log, action).unwrap().state)
}

fn limits(overrides: &str) -> ads_adapter_fs::Limits {
    ads_adapter_fs::Limits::from_toml_str(&format!("definitive_delete = \"isolated\"\n{overrides}"))
        .unwrap()
}

/// Executes `action`, with the next `seq` of its stream for the start and the outcome.
fn run(desk: &ApprovalDesk, action: &Id) -> crate::gate::ExecutionOutcome {
    let now = now_ts().unwrap();
    let next = stream(desk, &format!("action/{}", action.as_str())).len() as u64 + 1;
    desk.with_gates_ok(|log, gates| {
        gates[0]
            .execute(
                log,
                action,
                daemon_meta(next, &now),
                daemon_meta(next + 1, &now),
            )
            .unwrap()
    })
}

/// A recursive delete for good of the folder `cache` of the work root, with `seen.txt` in
/// it, waiting for approval. Returns the action, its approval, its hash and the file.
fn purge(bench: &mut Bench, gate: &SessionGate, name: &str) -> (Id, Id, String, String) {
    purge_in(bench, gate, name, "cache")
}

/// The same, of the folder `folder` of the work root.
fn purge_in(
    bench: &mut Bench,
    gate: &SessionGate,
    name: &str,
    folder: &str,
) -> (Id, Id, String, String) {
    let cache = bench.at(&bench.work.clone(), folder);
    fs::create_dir_all(&cache).unwrap();
    let seen = bench.at(&cache, "seen.txt");
    bench.file(&seen);
    let request = PlanRequest {
        operation: OperationRequest::DeleteRecursive,
        work_root: bench.work.clone(),
        targets: vec![TargetRequest {
            path: cache,
            repo_root: false,
        }],
        estimate: None,
    };
    let (action, approval, hash) = bench.ask(gate, name, request, 0);
    (action, approval, hash, seen)
}

fn only(pending: &[Value]) -> &Value {
    let [item] = pending else {
        panic!("expected one pending approval: {pending:?}");
    };
    item
}

#[cfg(not(windows))]
#[tokio::test]
async fn definitive_delete_is_not_approvable_without_containment() {
    use crate::api::{authenticate, fake_service};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::Arc;
    use tokio_tungstenite::tungstenite::Message;

    let mut bench = Bench::new();
    let gate = bench.gate("quarantine_enabled = false");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-uncontained");
    let desk = Arc::new(bench.desk(vec![gate]));
    let (api, _, _, peer) = fake_service().await;
    let api = api.with_approvals(desk.clone());
    let port = api.port().unwrap();
    let url = api.launch_url().unwrap();
    let (_, token) = url.split_once("&token=").unwrap();
    let server = tokio::spawn(api.run());

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut ws = authenticate(port, token).await;
        let mut exchange = async |method: &str, mut params: Value| {
            let id = new_id().unwrap();
            params["_meta"] = json!({"origin": "local", "idempotency_key": id});
            let command = json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params
            });
            ws.send(Message::Text(command.to_string().into()))
                .await
                .unwrap();
            let reply: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(reply["id"], id);
            reply
        };

        let reply = exchange("approval.list", json!({})).await;
        let item = only(reply["result"]["approvals"].as_array().unwrap());
        assert_eq!(item["action_id"], action.as_str());
        assert_eq!(item["effects"], Value::Null);
        assert_eq!(item["effects_hash"], Value::Null);
        assert_eq!(item["effects_error"], "E_FS_DELETE_UNCONTAINED");
        assert_eq!(
            item["not_approvable"],
            json!([
                "estimate_unknown",
                "definitive_recursive_delete",
                "effects_refused"
            ])
        );
        let refused = exchange(
            "approval.answer",
            json!({
                "action_id": action, "approval_id": approval,
                "plan_hash": hash, "decision": "approve"
            }),
        )
        .await;
        assert_eq!(
            refused["error"]["code"],
            ApiError::ApprovalNotApprovable.code(),
            "{refused}"
        );
    })
    .await
    .expect("approval exchange timed out");
    server.abort();
    peer.abort();

    assert!(matches!(
        state(&desk, &action),
        State::AwaitingApproval { .. }
    ));
    assert_eq!(fs::read_to_string(&seen).unwrap(), "content");
    assert!(
        stream(&desk, &format!("action/{}", action.as_str()))
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1"),
        "no license was issued"
    );
}

#[cfg(windows)]
#[test]
fn an_entry_added_to_an_approved_purge_is_refused_before_the_disk() {
    let mut bench = Bench::new();
    let gate = bench.gate("quarantine_enabled = false");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-purge");
    let desk = bench.desk(vec![gate]);
    let session = session();

    let pending = desk.pending(&session).unwrap().approvals;
    let item = only(&pending);
    assert_eq!(item["not_approvable"], json!([]));
    let steps = item["effects"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["effect"], "delete_recursive");
    assert_eq!(steps[0]["entries"].as_array().unwrap().len(), 2);
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    assert_eq!(answers[0].1["type"], ANSWER);
    assert_eq!(answers[0].1["data"]["effects_hash"], item["effects_hash"]);

    // Something the owner never saw lands in the tree after the approval.
    let unseen = bench.at(&bench.at(&bench.work.clone(), "cache"), "unseen.txt");
    bench.file(&unseen);
    let outcome = run(&desk, &action);
    let failure = outcome.operation.unwrap_err();
    assert_eq!(failure.reason, ads_adapter_fs::Reason::EffectsChanged);
    assert!(failure.report.untouched());
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    assert!(Path::new(&seen).is_file() && Path::new(&unseen).is_file());
    let started = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        started
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1"),
        "no license was issued"
    );
    let failed = &started.last().unwrap().1;
    assert_eq!(failed["data"]["error_code"], "E_FS_EFFECTS_CHANGED");
}

#[cfg(not(windows))]
#[test]
fn an_entry_added_to_an_approved_quarantine_is_refused_before_the_disk() {
    let mut bench = Bench::new();
    let gate = bench.gate("");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-quarantine");
    let desk = bench.desk(vec![gate]);
    let session = session();

    let pending = desk.pending(&session).unwrap().approvals;
    let item = only(&pending);
    let steps = item["effects"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["effect"], "quarantine");
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );

    let unseen = bench.at(&bench.at(&bench.work.clone(), "cache"), "unseen.txt");
    bench.file(&unseen);
    let outcome = run(&desk, &action);
    let failure = outcome.operation.unwrap_err();
    assert_eq!(failure.reason, ads_adapter_fs::Reason::EffectsChanged);
    assert!(failure.report.untouched());
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    assert!(Path::new(&seen).is_file() && Path::new(&unseen).is_file());
    let started = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        started
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1"),
        "no license was issued"
    );
    let failed = &started.last().unwrap().1;
    assert_eq!(failed["data"]["error_code"], "E_FS_EFFECTS_CHANGED");
}

#[cfg(windows)]
#[test]
fn the_effects_listed_are_the_ones_the_execution_reports() {
    let mut bench = Bench::new();
    let gate = bench.gate("quarantine_enabled = false");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-same");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let pending = desk.pending(&session).unwrap().approvals;
    let listed = only(&pending).clone();
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );

    let outcome = run(&desk, &action);
    let report = outcome.operation.unwrap();
    assert_eq!(outcome.recorded.unwrap().state, State::Executed);
    let steps = listed["effects"]["steps"].as_array().unwrap();
    assert_eq!(report.steps.len(), steps.len());
    for (step, listed) in report.steps.iter().zip(steps) {
        assert_eq!(step.status, ads_adapter_fs::Status::Done);
        assert_eq!(listed["target"], step.target.as_str());
        assert_eq!(listed["effect"], "delete_recursive");
        let entries = listed["entries"].as_array().unwrap();
        assert_eq!(entries.len() as u64, step.facts.items);
        let bytes: u64 = entries.iter().map(|e| e["bytes"].as_u64().unwrap()).sum();
        assert_eq!(bytes, step.facts.bytes);
    }
    assert!(!Path::new(&seen).exists());
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    assert_eq!(answers[0].1["data"]["effects_hash"], listed["effects_hash"]);
    let recorded = stream(&desk, &format!("effects/{}", action.as_str()));
    let [(_, record)] = &recorded[..] else {
        panic!("expected one record of effects: {recorded:?}");
    };
    assert_eq!(record["data"]["effects"], listed["effects"]);
    assert_eq!(record["data"]["effects_hash"], listed["effects_hash"]);
}

#[test]
fn the_quarantine_effects_listed_are_the_ones_the_execution_reports() {
    let mut bench = Bench::new();
    let gate = bench.gate("");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-quarantine-same");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let pending = desk.pending(&session).unwrap().approvals;
    let listed = only(&pending).clone();
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );

    let outcome = run(&desk, &action);
    let report = outcome.operation.unwrap();
    assert_eq!(outcome.recorded.unwrap().state, State::Executed);
    let steps = listed["effects"]["steps"].as_array().unwrap();
    assert_eq!(report.steps.len(), steps.len());
    for (step, listed) in report.steps.iter().zip(steps) {
        assert_eq!(step.status, ads_adapter_fs::Status::Done);
        assert_eq!(listed["target"], step.target.as_str());
        assert_eq!(listed["effect"], "quarantine");
        assert!(listed["stored"].is_string());
        let entries = listed["entries"].as_array().unwrap();
        assert_eq!(entries.len() as u64, step.facts.items);
        let bytes: u64 = entries.iter().map(|e| e["bytes"].as_u64().unwrap()).sum();
        assert_eq!(bytes, step.facts.bytes);
    }
    assert!(!Path::new(&seen).exists());
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    assert_eq!(answers[0].1["data"]["effects_hash"], listed["effects_hash"]);
    let recorded = stream(&desk, &format!("effects/{}", action.as_str()));
    let [(_, record)] = &recorded[..] else {
        panic!("expected one record of effects: {recorded:?}");
    };
    assert_eq!(record["data"]["effects"], listed["effects"]);
    assert_eq!(record["data"]["effects_hash"], listed["effects_hash"]);
}

#[cfg(windows)]
#[test]
fn a_policy_changed_after_the_approval_is_recorded_as_such() {
    let mut bench = Bench::new();
    let gate = bench.gate("quarantine_enabled = false");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-policy-run");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );

    // The same folder, now with the quarantine on: the delete would be another plan.
    drop(desk);
    bench.log = Some(bench.reopen());
    let gate = bench.gate("");
    let desk = bench.desk(vec![gate]);
    let next = stream(&desk, &format!("action/{}", action.as_str())).len() as u64 + 1;
    let now = now_ts().unwrap();
    let outcome = desk.with_gates_ok(|log, gates| {
        gates[0]
            .execute(
                log,
                &action,
                daemon_meta(next, &now),
                daemon_meta(next, &now),
            )
            .map(|_| ())
    });
    assert_eq!(outcome, Err(JournalError::PolicyChanged));
    let events = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        events
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1")
    );
    assert_eq!(
        events.last().unwrap().1["data"]["error_code"],
        "E_POLICY_CHANGED"
    );
    assert!(Path::new(&seen).is_file());
}

#[cfg(not(windows))]
#[test]
fn a_linux_policy_changed_after_the_quarantine_approval_is_recorded_as_such() {
    let mut bench = Bench::new();
    let gate = bench.gate("");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-linux-policy-run");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );

    drop(desk);
    bench.log = Some(bench.reopen());
    let gate = bench.gate("quarantine_enabled = false");
    let desk = bench.desk(vec![gate]);
    let next = stream(&desk, &format!("action/{}", action.as_str())).len() as u64 + 1;
    let now = now_ts().unwrap();
    let outcome = desk.with_gates_ok(|log, gates| {
        gates[0]
            .execute(
                log,
                &action,
                daemon_meta(next, &now),
                daemon_meta(next, &now),
            )
            .map(|_| ())
    });
    assert_eq!(outcome, Err(JournalError::PolicyChanged));
    let events = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        events
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1")
    );
    assert_eq!(
        events.last().unwrap().1["data"]["error_code"],
        "E_POLICY_CHANGED"
    );
    assert!(Path::new(&seen).is_file());
}

#[cfg(windows)]
#[test]
fn a_change_after_the_license_is_refused_by_the_executor() {
    check_change_after_license("quarantine_enabled = false");
}

#[test]
fn a_change_after_the_quarantine_license_is_refused_by_the_executor() {
    check_change_after_license("");
}

fn check_change_after_license(overrides: &str) {
    let mut bench = Bench::new();
    let unseen = bench.at(&bench.at(&bench.work.clone(), "cache"), "unseen.txt");
    let gate = bench.gate(overrides).after_license({
        let unseen = unseen.clone();
        move || fs::write(&unseen, "unseen").unwrap()
    });
    bench.made.push(PathBuf::from(&unseen));
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-late");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );

    // The check before the license passes; the file lands right after it.
    let outcome = run(&desk, &action);
    let failure = outcome.operation.unwrap_err();
    assert_eq!(failure.reason, ads_adapter_fs::Reason::EffectsChanged);
    assert_eq!(failure.stage, ads_adapter_fs::Stage::Checks);
    assert!(failure.report.untouched());
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    let events = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        events
            .iter()
            .any(|(_, event)| event["type"] == "urn:ads:event:action.started:1"),
        "the license was spent"
    );
    assert!(Path::new(&seen).is_file() && Path::new(&unseen).is_file());
}

#[test]
fn a_failed_execution_is_never_recorded_before_its_start() {
    let mut bench = Bench::new();
    let unseen = bench.at(&bench.at(&bench.work.clone(), "cache"), "unseen.txt");
    let gate = bench.gate("").after_license({
        let unseen = unseen.clone();
        move || fs::write(&unseen, "unseen").unwrap()
    });
    bench.made.push(PathBuf::from(&unseen));
    let (action, approval, hash, _) = purge(&mut bench, &gate, "act-early-end");
    let desk = bench.desk(vec![gate]);
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session(), &approve, &new_id().unwrap()),
        Ok(false)
    );

    let action_stream = format!("action/{}", action.as_str());
    let next = stream(&desk, &action_stream).len() as u64 + 1;
    let started_at = now_ts().unwrap();
    let outcome = desk.with_gates_ok(|log, gates| {
        gates[0]
            .execute(
                log,
                &action,
                daemon_meta(next, &started_at),
                daemon_meta(next + 1, "2020-01-01T00:00:00Z"),
            )
            .unwrap()
    });
    assert!(outcome.operation.is_err());
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    let events = stream(&desk, &action_stream);
    let [.., (_, started), (_, failed)] = &events[..] else {
        panic!("expected the start and the failure: {events:?}");
    };
    assert_eq!(started["type"], "urn:ads:event:action.started:1");
    assert_eq!(failed["data"]["error_code"], "E_FS_EFFECTS_CHANGED");
    assert_eq!(started["ts"], started_at.as_str());
    assert_eq!(failed["ts"], started["ts"]);
}

#[cfg(windows)]
#[test]
fn the_list_stops_at_its_ceiling_and_says_there_is_more() {
    check_list_ceiling("quarantine_enabled = false");
}

#[test]
fn the_quarantine_list_stops_at_its_ceiling_and_says_there_is_more() {
    check_list_ceiling("");
}

fn check_list_ceiling(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    let mut actions = Vec::new();
    for name in ["act-first", "act-second", "act-third"] {
        let cache = bench.at(&bench.work.clone(), name);
        fs::create_dir_all(&cache).unwrap();
        for at in 0..20 {
            let file = bench.at(&cache, &format!("file-{at:02}.txt"));
            bench.file(&file);
        }
        let request = PlanRequest {
            operation: OperationRequest::DeleteRecursive,
            work_root: bench.work.clone(),
            targets: vec![TargetRequest {
                path: cache,
                repo_root: false,
            }],
            estimate: None,
        };
        actions.push(bench.ask(&gate, name, request, 0).0);
    }
    let log = bench.log.take().unwrap();
    let unbounded = desk_with(log, vec![gate], usize::MAX);
    let all = unbounded.pending(&session()).unwrap();
    assert_eq!(all.approvals.len(), 3);
    assert!(!all.more);
    let one = serde_json::to_vec(&all.approvals[0]).unwrap().len();
    let Desk { log, gates, .. } = unbounded.inner.into_inner().unwrap();

    // Room for a bit more than one action: the oldest is listed, with its effects.
    let max = one * 3 / 2 + 256;
    let desk = desk_with(log, gates, max);
    let page = desk.pending(&session()).unwrap();
    assert!(page.more);
    let [item] = &page.approvals[..] else {
        panic!("expected the oldest action only: {:?}", page.approvals);
    };
    assert_eq!(item["action_id"], actions[0].as_str());
    assert!(item["effects"].is_object());
    let reply = json!({"approvals": page.approvals, "more": page.more, "unreadable": u64::MAX});
    assert!(serde_json::to_vec(&reply).unwrap().len() <= max);
}

#[test]
fn the_list_never_takes_an_action_one_byte_past_its_ceiling() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    for name in ["act-first", "act-second", "act-third"] {
        bench.waiting(&gate, name);
    }
    let log = bench.log.take().unwrap();
    let unbounded = desk_with(log, vec![gate], usize::MAX);
    let all = unbounded.pending(&session()).unwrap().approvals;
    assert_eq!(all.len(), 3);
    // The room of the envelope and, for each of the two oldest actions, its separator.
    let two = 128
        + all[..2]
            .iter()
            .map(|item| serde_json::to_vec(item).unwrap().len() + 1)
            .sum::<usize>();
    let Desk {
        mut log, mut gates, ..
    } = unbounded.inner.into_inner().unwrap();

    for (max, listed) in [(two, 2), (two - 1, 1)] {
        let desk = desk_with(log, gates, max);
        let page = desk.pending(&session()).unwrap();
        assert_eq!(page.approvals, all[..listed], "ceiling of {max} bytes");
        assert!(page.more);
        let reply = json!({"approvals": page.approvals, "more": page.more, "unreadable": u64::MAX});
        assert!(serde_json::to_vec(&reply).unwrap().len() <= max);
        Desk { log, gates, .. } = desk.inner.into_inner().unwrap();
    }
}

#[cfg(windows)]
#[test]
fn effects_larger_than_half_the_list_are_not_shown_nor_approvable() {
    check_effects_larger_than_half_the_list("quarantine_enabled = false", true);
}

#[test]
fn quarantine_effects_larger_than_half_the_list_are_not_shown_nor_approvable() {
    check_effects_larger_than_half_the_list("", false);
}

fn check_effects_larger_than_half_the_list(overrides: &str, definitive: bool) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    let (action, approval, hash, _) = purge(&mut bench, &gate, "act-wide");
    let desk = desk_with(bench.log.take().unwrap(), vec![gate], 64);
    let session = session();
    let pending = desk.pending(&session).unwrap().approvals;
    let item = only(&pending);
    assert_eq!(item["effects"], Value::Null);
    assert_eq!(item["effects_hash"], Value::Null);
    let expected = if definitive {
        json!([
            "estimate_unknown",
            "definitive_recursive_delete",
            "effects_not_listed"
        ])
    } else {
        json!(["estimate_unknown", "effects_not_listed"])
    };
    assert_eq!(item["not_approvable"], expected);
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalNotApprovable)
    );
}

#[cfg(windows)]
#[test]
fn an_unreadable_record_leaves_the_list_and_the_denial_working() {
    check_unreadable_record("quarantine_enabled = false", true);
}

#[test]
fn an_unreadable_quarantine_record_leaves_the_list_and_the_denial_working() {
    check_unreadable_record("", false);
}

fn check_unreadable_record(overrides: &str, definitive: bool) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    // A record this core does not read takes the place of the one the rehearsal writes.
    let mut log = bench.log.as_mut().unwrap().log().unwrap();
    let stream_name: EventEnvelopeV1Stream =
        serde_json::from_value(json!("effects/act-odd")).unwrap();
    let odd: EventEnvelopeV1 = serde_json::from_value(json!({
        "id": new_id().unwrap(), "type": "urn:ads:event:effects.recorded:1",
        "ts": now_ts().unwrap(), "stream": stream_name, "seq": 1,
        "actor": {"kind": "daemon", "id": "core"}, "cause": null, "data_class": "internal",
        "data": {"action_id": "act-odd", "effects": {"version": 2}}
    }))
    .unwrap();
    log.append(&odd).unwrap();
    drop(log);
    let (odd, odd_approval, odd_hash, _) = purge(&mut bench, &gate, "act-odd");
    let (fine, _, _, _) = purge_in(&mut bench, &gate, "act-fine", "fine");
    let desk = bench.desk(vec![gate]);
    let session = session();

    let pending = desk.pending(&session).unwrap().approvals;
    assert_eq!(pending.len(), 2);
    let item = |id: &Id| {
        pending
            .iter()
            .find(|item| item["action_id"] == id.as_str())
            .unwrap()
            .clone()
    };
    let odd_item = item(&odd);
    assert_eq!(odd_item["effects"], Value::Null);
    let expected = if definitive {
        json!([
            "estimate_unknown",
            "definitive_recursive_delete",
            "effects_unreadable"
        ])
    } else {
        json!(["estimate_unknown", "effects_unreadable"])
    };
    assert_eq!(odd_item["not_approvable"], expected);
    assert!(
        crate::diagnostic::seen()
            .iter()
            .any(|warning| warning.starts_with("record of effects of act-odd not readable"))
    );
    assert_eq!(item(&fine)["not_approvable"], json!([]));

    let approve = params(&odd, &odd_approval, &odd_hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalNotApprovable)
    );
    let deny = params(&odd, &odd_approval, &odd_hash, "deny");
    assert_eq!(desk.answer(&session, &deny, &new_id().unwrap()), Ok(false));
    assert_eq!(state(&desk, &odd), State::ApprovalDenied);
}

/// A purge of the folder `name` waiting for approval under `gate`, made with `overrides`, whose record of effects holds what a
/// rehearsal finds but names `hash_of` those effects as its hash. The record is written
/// first; a scratch log gives its content. Returns what [`purge`] returns and that hash.
fn purge_recorded_with(
    bench: &mut Bench,
    gate: &SessionGate,
    overrides: &str,
    name: &str,
    hash_of: impl FnOnce(&Effects) -> String,
) -> (Id, Id, String, String, String) {
    let scratch_root = bench.root.join(format!("scratch-{name}"));
    let scratch =
        crate::audit::test_product_log(&scratch_root, &bench.storage, &TestVault::default());
    let main = bench.log.replace(scratch).unwrap();
    // A gate over the scratch log: the policy of a gate names the files of its log.
    let scratch_gate = bench.gate(overrides);
    let (_, _, rehearsed_hash, _) = purge_in(bench, &scratch_gate, name, name);
    drop(scratch_gate);
    let scratch = bench.log.replace(main).unwrap();
    let stream_name: EventEnvelopeV1Stream =
        serde_json::from_value(json!(format!("effects/{name}"))).unwrap();
    let read = scratch
        .log()
        .unwrap()
        .read_stream(&stream_name, 1, 2)
        .unwrap();
    let [stored] = &read[..] else {
        panic!("expected the rehearsal record: {read:?}");
    };
    let mut record = serde_json::to_value(&stored.event).unwrap();
    drop(scratch);
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let _ = fs::remove_file(scratch_root.join("audit").join(format!("audit.db{suffix}")));
    }
    assert_eq!(record["type"], "urn:ads:event:effects.recorded:1");
    let effects: Effects = serde_json::from_value(record["data"]["effects"].clone()).unwrap();
    let hash = hash_of(&effects);
    record["id"] = json!(new_id().unwrap());
    record["data"]["effects_hash"] = json!(hash);
    let event: EventEnvelopeV1 = serde_json::from_value(record).unwrap();
    bench
        .log
        .as_mut()
        .unwrap()
        .log()
        .unwrap()
        .append(&event)
        .unwrap();

    let (action, approval, plan_hash, seen) = purge_in(bench, gate, name, name);
    assert_eq!(
        plan_hash, rehearsed_hash,
        "the same plan as the one rehearsed"
    );
    (action, approval, plan_hash, seen, hash)
}

#[cfg(windows)]
#[test]
fn a_record_hashed_in_another_form_is_unreadable_and_never_executed() {
    check_record_hashed_in_another_form("quarantine_enabled = false", true);
}

#[test]
fn a_quarantine_record_hashed_in_another_form_is_unreadable_and_never_executed() {
    check_record_hashed_in_another_form("", false);
}

fn check_record_hashed_in_another_form(overrides: &str, definitive: bool) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    let canonical = crate::gate::effects_hash;
    // The bytes the record had before the keys were sorted by hand: the fields in the order
    // of the struct, as a `Value` keeping insertion order would also give.
    let legacy = |effects: &Effects| -> String {
        let bytes = serde_json::to_vec(effects).unwrap();
        sha256_text(&bytes)
    };
    let (same, same_approval, same_hash, same_seen, same_effects) =
        purge_recorded_with(&mut bench, &gate, overrides, "act-same-form", canonical);
    let (other, other_approval, other_hash, other_seen, _) =
        purge_recorded_with(&mut bench, &gate, overrides, "act-other-form", |effects| {
            assert_ne!(legacy(effects), canonical(effects));
            legacy(effects)
        });
    let (granted, granted_approval, granted_hash, granted_seen, granted_effects) =
        purge_recorded_with(&mut bench, &gate, overrides, "act-granted-form", legacy);
    let desk = bench.desk(vec![gate]);
    let session = session();

    let pending = desk.pending(&session).unwrap().approvals;
    let item = |id: &Id| {
        pending
            .iter()
            .find(|item| item["action_id"] == id.as_str())
            .unwrap()
            .clone()
    };
    let same_item = item(&same);
    assert_eq!(same_item["not_approvable"], json!([]));
    assert_eq!(same_item["effects_hash"], same_effects.as_str());
    let other_item = item(&other);
    assert_eq!(other_item["effects"], Value::Null);
    let expected = if definitive {
        json!([
            "estimate_unknown",
            "definitive_recursive_delete",
            "effects_unreadable"
        ])
    } else {
        json!(["estimate_unknown", "effects_unreadable"])
    };
    assert_eq!(other_item["not_approvable"], expected);

    assert_eq!(
        item(&granted)["not_approvable"],
        other_item["not_approvable"]
    );
    let approve = params(&other, &other_approval, &other_hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalNotApprovable)
    );
    let deny = params(&other, &other_approval, &other_hash, "deny");
    assert_eq!(desk.answer(&session, &deny, &new_id().unwrap()), Ok(false));
    assert_eq!(state(&desk, &other), State::ApprovalDenied);
    assert!(Path::new(&other_seen).is_file());

    // An approval naming that hash, granted anyway: the execution stops before the license.
    let answer = new_id().unwrap();
    let ts = now_ts().unwrap();
    let answers = format!("answer/{}", granted_approval.as_str());
    let seq = stream(&desk, &answers).len() + 1;
    let value = checked(
        ANSWER,
        json!({
            "id": answer, "type": ANSWER, "ts": ts, "stream": answers, "seq": seq,
            "actor": {"kind": "device", "id": "device-01"}, "cause": new_id().unwrap(),
            "data_class": "internal",
            "data": {
                "approval_id": granted_approval, "action_id": granted, "plan_hash": granted_hash,
                "effects_hash": granted_effects, "decision": "approve",
                "owner_id": "owner-01", "via": "local_ui", "idempotency_key": new_id().unwrap()
            }
        }),
    )
    .unwrap();
    let event: EventEnvelopeV1 = serde_json::from_value(value).unwrap();
    let next = stream(&desk, &format!("action/{}", granted.as_str())).len() as u64 + 1;
    desk.with_gates_ok(|log, gates| {
        log.log().unwrap().append(&event).unwrap();
        let mut meta = daemon_meta(next, &ts);
        meta.actor = Actor {
            kind: ActorKind::Device,
            id: Id::new("device-01").unwrap(),
        };
        meta.cause = Some(Ulid::new(answer).unwrap());
        gates[0]
            .apply(
                log,
                &granted,
                Command::Grant {
                    action_id: granted.clone(),
                    approval_id: granted_approval.clone(),
                    plan_hash: PlanHash::new(granted_hash.clone()).unwrap(),
                    via: Via::LocalUi,
                },
                meta,
            )
            .unwrap();
    });
    assert!(matches!(state(&desk, &granted), State::Approved { .. }));
    let outcome = execute(&desk, &granted);
    assert_eq!(outcome, Err(JournalError::Integrity));
    let events = stream(&desk, &format!("action/{}", granted.as_str()));
    assert!(
        events
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1"),
        "no license was issued"
    );
    assert!(Path::new(&granted_seen).is_file());

    // The record in the canonical form is approved and executed.
    let approve = params(&same, &same_approval, &same_hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Ok(false)
    );
    let outcome = run(&desk, &same);
    outcome.operation.unwrap();
    assert_eq!(outcome.recorded.unwrap().state, State::Executed);
    assert!(!Path::new(&same_seen).exists());

    if !definitive {
        let quarantine = bench.at(&bench.work.clone(), ".ads/quarantine");
        let destination = Path::new(same_item["plan"]["destination"].as_str().unwrap());
        assert!(destination.starts_with(&quarantine));
        let stored = destination
            .join(same.as_str())
            .join(ads_adapter_fs::ITEMS_DIR)
            .join(Path::new(&same_seen).strip_prefix(&bench.work).unwrap());
        assert!(
            stored.is_file(),
            "the file is not in the items folder of its batch: {}",
            stored.display()
        );
    }
}

#[cfg(windows)]
#[test]
fn a_purge_whose_rehearsal_is_too_large_stays_unapprovable() {
    check_rehearsal_too_large("quarantine_enabled = false", true);
}

#[test]
fn a_quarantine_whose_rehearsal_is_too_large_stays_unapprovable() {
    check_rehearsal_too_large("", false);
}

fn check_rehearsal_too_large(overrides: &str, definitive: bool) {
    let mut bench = Bench::new();
    let gate = bench
        .gate(overrides)
        .with_limits(limits("max_effects_bytes = 64"));
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-large");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let pending = desk.pending(&session).unwrap().approvals;
    let item = only(&pending);
    assert_eq!(item["effects"], Value::Null);
    assert_eq!(item["effects_hash"], Value::Null);
    // The refusal of the rehearsal is recorded and shown with its code.
    assert_eq!(item["effects_error"], "E_FS_EFFECTS_TOO_LARGE");
    let expected = if definitive {
        json!([
            "estimate_unknown",
            "definitive_recursive_delete",
            "effects_refused"
        ])
    } else {
        json!(["estimate_unknown", "effects_refused"])
    };
    assert_eq!(item["not_approvable"], expected);
    let refused = stream(&desk, &format!("effects/{}", action.as_str()));
    let [(_, refused)] = &refused[..] else {
        panic!("expected the refusal of the rehearsal: {refused:?}");
    };
    assert_eq!(refused["type"], "urn:ads:event:effects.refused:1");
    assert_eq!(refused["data"]["error_code"], "E_FS_EFFECTS_TOO_LARGE");
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::ApprovalNotApprovable)
    );
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    assert_eq!(answers[0].1["data"]["effects_hash"], Value::Null);
    assert!(matches!(
        state(&desk, &action),
        State::AwaitingApproval { .. }
    ));
    assert!(matches!(
        execute(&desk, &action),
        Err(JournalError::Transition)
    ));
    assert!(Path::new(&seen).is_file());
    // Denying stays allowed.
    let deny = params(&action, &approval, &hash, "deny");
    assert_eq!(desk.answer(&session, &deny, &new_id().unwrap()), Ok(false));
    assert_eq!(state(&desk, &action), State::ApprovalDenied);
}

#[cfg(windows)]
#[test]
fn a_purge_granted_without_a_record_of_effects_is_refused_before_the_disk() {
    check_granted_without_effects("quarantine_enabled = false");
}

#[test]
fn a_quarantine_granted_without_a_record_of_effects_is_refused_before_the_disk() {
    check_granted_without_effects("");
}

fn check_granted_without_effects(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench
        .gate(overrides)
        .with_limits(limits("max_effects_bytes = 64"));
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-bare");
    // Granted another way than the API: no answer names a record of effects.
    let now = now_ts().unwrap();
    let mut meta = daemon_meta(2, &now);
    meta.actor = Actor {
        kind: ActorKind::Device,
        id: Id::new("device-01").unwrap(),
    };
    gate.apply(
        bench.log.as_mut().unwrap(),
        &action,
        Command::Grant {
            action_id: action.clone(),
            approval_id: approval,
            plan_hash: PlanHash::new(hash).unwrap(),
            via: Via::Tray,
        },
        meta,
    )
    .unwrap();
    let desk = bench.desk(vec![gate]);
    let outcome = run(&desk, &action);
    let failure = outcome.operation.unwrap_err();
    assert_eq!(failure.reason, ads_adapter_fs::Reason::EffectsChanged);
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    assert!(Path::new(&seen).is_file());
}

#[cfg(not(windows))]
#[test]
fn a_definitive_delete_granted_before_containment_fails_without_a_license() {
    let mut bench = Bench::new();
    let gate = bench.gate("quarantine_enabled = false");
    let (action, approval, hash, seen) = purge(&mut bench, &gate, "act-granted-uncontained");
    // Granted another way than the API: the rehearsal only recorded its refusal.
    let now = now_ts().unwrap();
    let mut meta = daemon_meta(2, &now);
    meta.actor = Actor {
        kind: ActorKind::Device,
        id: Id::new("device-01").unwrap(),
    };
    gate.apply(
        bench.log.as_mut().unwrap(),
        &action,
        Command::Grant {
            action_id: action.clone(),
            approval_id: approval,
            plan_hash: PlanHash::new(hash).unwrap(),
            via: Via::Tray,
        },
        meta,
    )
    .unwrap();
    let desk = bench.desk(vec![gate]);
    let outcome = run(&desk, &action);
    let failure = outcome.operation.unwrap_err();
    assert_eq!(failure.reason, ads_adapter_fs::Reason::EffectsChanged);
    assert!(failure.report.untouched());
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    assert_eq!(fs::read_to_string(&seen).unwrap(), "content");
    let events = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        events
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1"),
        "no license was issued"
    );
}

#[test]
fn a_fixed_plan_granted_without_a_local_answer_is_refused_before_the_disk() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let seen = bench.at(&bench.work.clone(), "build.log");
    bench.file(&seen);
    fs::write(&seen, "log").unwrap();
    let (action, approval, hash) = bench.waiting_since(&gate, "act-unanswered", 0);
    let now = now_ts().unwrap();
    let mut meta = daemon_meta(2, &now);
    meta.actor = Actor {
        kind: ActorKind::Device,
        id: Id::new("device-01").unwrap(),
    };
    gate.apply(
        bench.log.as_mut().unwrap(),
        &action,
        Command::Grant {
            action_id: action.clone(),
            approval_id: approval,
            plan_hash: PlanHash::new(hash).unwrap(),
            via: Via::Tray,
        },
        meta,
    )
    .unwrap();
    let desk = bench.desk(vec![gate]);
    let outcome = run(&desk, &action);
    let failure = outcome.operation.unwrap_err();
    assert_eq!(failure.reason, ads_adapter_fs::Reason::EffectsChanged);
    assert_eq!(outcome.recorded.unwrap().state, State::Failed);
    assert!(Path::new(&seen).is_file());
    let events = stream(&desk, &format!("action/{}", action.as_str()));
    assert!(
        events
            .iter()
            .all(|(_, event)| event["type"] != "urn:ads:event:action.started:1")
    );
}

#[test]
fn the_reasons_not_to_approve_follow_the_record() {
    let golden = |name: &str| {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/golden/record.action-plan.v2/valid")
            .join(name);
        let text = fs::read_to_string(path).unwrap();
        serde_json::from_str::<ads_core::gate::ActionPlanRecord>(&text)
            .unwrap()
            .fields()
            .clone()
    };
    // A delete of named targets with an estimate, moved to the quarantine.
    assert!(not_approvable(&golden("05-quarantined.json"), false).is_empty());
    assert_eq!(
        not_approvable(&golden("02-requires-approval.json"), false),
        [
            "estimate_unknown",
            "wildcard_target",
            "definitive_recursive_delete"
        ]
    );
    assert_eq!(
        not_approvable(&golden("01-base.json"), false),
        ["definitive_recursive_delete"]
    );
    let moved = golden("04-move.json");
    assert!(not_approvable(&moved, false).is_empty());
    let mut restore = moved;
    restore.destination = Some(restore.work_root.clone());
    assert_eq!(not_approvable(&restore, false), ["restore_from_manifest"]);
    // A record of the effects a rehearsal found fixes what the plan leaves to the disk,
    // except for a wildcard and a clean of untracked files, which are never rehearsed.
    assert!(not_approvable(&restore, true).is_empty());
    assert!(not_approvable(&golden("01-base.json"), true).is_empty());
    assert_eq!(
        not_approvable(&golden("02-requires-approval.json"), true),
        ["wildcard_target", "definitive_recursive_delete"]
    );
}

#[test]
fn a_repeated_key_records_one_answer_and_keeps_its_refusal() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, _) = bench.waiting(&gate, "act-repeat");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let other_plan = params(
        &action,
        &approval,
        &format!("sha256:{}", "1".repeat(64)),
        "approve",
    );
    for _ in 0..2 {
        assert_eq!(
            desk.answer(&session, &again(&other_plan), &new_id().unwrap()),
            Err(ApiError::ApprovalStale)
        );
    }
    assert_eq!(
        stream(&desk, &format!("answer/{}", approval.as_str())).len(),
        1
    );
    // The same key with another content is a conflict, and records nothing.
    let mut changed = again(&other_plan);
    changed.decision = Decision::Deny;
    assert_eq!(
        desk.answer(&session, &changed, &new_id().unwrap()),
        Err(ApiError::Conflict)
    );
    assert_eq!(
        stream(&desk, &format!("answer/{}", approval.as_str())).len(),
        1
    );
    assert!(matches!(
        state(&desk, &action),
        State::AwaitingApproval { .. }
    ));
}

#[test]
fn a_decision_left_unwritten_is_taken_again_under_the_recorded_answer() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&gate, "act-resume");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let approve = params(&action, &approval, &hash, "approve");
    // The answer is written; the decision after it is not.
    bench.vault.fail_after(1);
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::Storage)
    );
    bench.vault.accept_all();
    assert_eq!(
        stream(&desk, &format!("answer/{}", approval.as_str())).len(),
        1
    );
    assert!(matches!(
        state(&desk, &action),
        State::AwaitingApproval { .. }
    ));

    // After the log is opened again, the same key takes the decision and writes no answer.
    drop(desk);
    bench.log = Some(bench.reopen());
    let gate = bench.gate(OVER_LIMIT);
    let desk = bench.desk(vec![gate]);
    assert_eq!(
        desk.answer(&session, &again(&approve), &new_id().unwrap()),
        Ok(false)
    );
    let answers = stream(&desk, &format!("answer/{}", approval.as_str()));
    assert_eq!(answers.len(), 1);
    let decisions = stream(&desk, &format!("approval/{}", approval.as_str()));
    let (_, granted) = decisions.last().unwrap();
    assert_eq!(granted["type"], "urn:ads:event:approval.granted:2");
    assert_eq!(granted["cause"], answers[0].1["id"]);
    // Once decided, the key gives the same outcome back.
    assert_eq!(
        desk.answer(&session, &again(&approve), &new_id().unwrap()),
        Ok(true)
    );
    assert_eq!(
        stream(&desk, &format!("approval/{}", approval.as_str())).len(),
        2
    );
}

#[test]
fn a_refused_answer_write_leaves_the_gate_untouched() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (action, approval, hash) = bench.waiting(&gate, "act-no-write");
    let desk = bench.desk(vec![gate]);
    let session = session();
    // Only the store of the answer is refused: a gate acting anyway would succeed.
    bench.vault.refuse_next(1);
    let approve = params(&action, &approval, &hash, "approve");
    assert_eq!(
        desk.answer(&session, &approve, &new_id().unwrap()),
        Err(ApiError::Storage)
    );
    bench.vault.accept_all();
    assert!(stream(&desk, &format!("answer/{}", approval.as_str())).is_empty());
    assert_eq!(
        stream(&desk, &format!("approval/{}", approval.as_str())).len(),
        1
    );
    assert!(matches!(
        state(&desk, &action),
        State::AwaitingApproval { .. }
    ));
    assert!(matches!(
        execute(&desk, &action),
        Err(JournalError::Transition)
    ));
}

#[test]
fn an_answer_before_the_last_step_is_recorded_and_left_undecided() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    // Planned and asked two hours ahead of the daemon clock, with no rewind tolerated.
    let (action, approval, hash) = bench.waiting_since(&gate, "act-ahead", -2);
    let desk = bench.desk(vec![gate]);
    let session = session();
    let approve = params(&action, &approval, &hash, "approve");
    for _ in 0..2 {
        assert_eq!(
            desk.answer(&session, &again(&approve), &new_id().unwrap()),
            Err(ApiError::ApprovalOutOfOrder)
        );
    }
    assert_eq!(
        stream(&desk, &format!("answer/{}", approval.as_str())).len(),
        1
    );
    assert_eq!(
        stream(&desk, &format!("approval/{}", approval.as_str())).len(),
        1
    );
    assert_eq!(desk.pending(&session).unwrap().approvals.len(), 1);
    assert!(matches!(
        execute(&desk, &action),
        Err(JournalError::Transition)
    ));
}

#[test]
fn another_approval_id_stays_unknown_after_the_decision() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    let (granted, granted_approval, granted_hash) = bench.waiting(&gate, "act-granted");
    let (denied, denied_approval, denied_hash) = bench.waiting(&gate, "act-denied");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let first = params(&granted, &granted_approval, &granted_hash, "approve");
    desk.answer(&session, &first, &new_id().unwrap()).unwrap();
    let first = params(&denied, &denied_approval, &denied_hash, "deny");
    desk.answer(&session, &first, &new_id().unwrap()).unwrap();
    let wrong = Id::new("appr-wrong").unwrap();
    for (action, approval, hash) in [
        (&granted, &granted_approval, &granted_hash),
        (&denied, &denied_approval, &denied_hash),
    ] {
        let before = stream(&desk, &format!("approval/{}", approval.as_str())).len();
        let other = params(action, &wrong, hash, "deny");
        assert_eq!(
            desk.answer(&session, &other, &new_id().unwrap()),
            Err(ApiError::ApprovalNotFound)
        );
        let right = params(action, approval, hash, "deny");
        assert_eq!(
            desk.answer(&session, &right, &new_id().unwrap()),
            Err(ApiError::ApprovalAlreadyAnswered)
        );
        assert_eq!(
            stream(&desk, &format!("answer/{}", approval.as_str())).len(),
            1
        );
        assert!(stream(&desk, &format!("answer/{}", wrong.as_str())).is_empty());
        let after = stream(&desk, &format!("approval/{}", approval.as_str())).len();
        assert_eq!(before, after);
    }
}

#[test]
fn requests_of_unserved_folders_never_fill_the_page() {
    let mut bench = Bench::with_storage("read_page_limit = 1");
    let other = bench.other_work();
    let unserved = bench.gate(OVER_LIMIT);
    let served = bench.gate_in(&other, OVER_LIMIT);
    bench.waiting(&unserved, "act-unserved");
    let (action, _, _) = bench.waiting(&served, "act-served");
    let desk = bench.desk(vec![served]);
    let pending = desk.pending(&session()).unwrap().approvals;
    let [item] = &pending[..] else {
        panic!("expected the served request: {pending:?}");
    };
    assert_eq!(item["action_id"], action.as_str());
}

#[test]
fn the_item_limit_reports_another_served_request() {
    let mut bench = Bench::with_storage("read_page_limit = 1");
    let gate = bench.gate(OVER_LIMIT);
    let other = bench.other_work();
    let unserved = bench.gate_in(&other, OVER_LIMIT);
    let (first, approval, hash) = bench.waiting(&gate, "act-first");
    bench.waiting(&unserved, "act-unserved");
    let (second, _, _) = bench.waiting(&gate, "act-second");
    bench.waiting(&unserved, "act-unserved-last");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let page = desk.pending(&session).unwrap();
    assert_eq!(only(&page.approvals)["action_id"], first.as_str());
    assert!(page.more);

    let deny = params(&first, &approval, &hash, "deny");
    assert_eq!(desk.answer(&session, &deny, &new_id().unwrap()), Ok(false));
    let page = desk.pending(&session).unwrap();
    assert_eq!(only(&page.approvals)["action_id"], second.as_str());
    assert!(!page.more);
}

/// The records of effects this thread asked the log for while `run` ran.
fn records_read<R>(run: impl FnOnce() -> R) -> (R, usize) {
    let before = crate::gate::RECORDS_READ.with(std::cell::Cell::get);
    let result = run();
    let after = crate::gate::RECORDS_READ.with(std::cell::Cell::get);
    (result, after - before)
}

#[cfg(windows)]
#[test]
fn the_list_reads_records_up_to_its_ceiling_not_for_every_waiting_action() {
    check_list_reads_up_to_its_ceiling("quarantine_enabled = false");
}

#[test]
fn the_quarantine_list_reads_records_up_to_its_ceiling_not_for_every_waiting_action() {
    check_list_reads_up_to_its_ceiling("");
}

fn check_list_reads_up_to_its_ceiling(overrides: &str) {
    let mut reads = Vec::new();
    for waiting in [4, 8] {
        let mut bench = Bench::new();
        let gate = bench.gate(overrides);
        for at in 0..waiting {
            let name = format!("act-{at:02}");
            let folder = format!("cache-{at:02}");
            let path = bench.at(&bench.work, &folder);
            fs::create_dir_all(&path).unwrap();
            for file in 0..64 {
                bench.file(&bench.at(&path, &format!("entry-{file:02}")));
            }
            purge_in(&mut bench, &gate, &name, &folder);
        }
        let log = bench.log.take().unwrap();
        let unbounded = desk_with(log, vec![gate], usize::MAX);
        let all = unbounded.pending(&session()).unwrap();
        assert_eq!(all.approvals.len(), waiting);
        // The ids of the entries come from the file system and vary in length, so the
        // room is that of the two oldest actions as listed, not twice the first one.
        let two: usize = all.approvals[..2]
            .iter()
            .map(|item| serde_json::to_vec(item).unwrap().len() + 1)
            .sum();
        let Desk { log, gates, .. } = unbounded.inner.into_inner().unwrap();

        // Room for exactly two actions: the third record is never read.
        let desk = desk_with(log, gates, 128 + two);
        let (page, read) = records_read(|| desk.pending(&session()).unwrap());
        assert!(page.more);
        assert_eq!(page.approvals.len(), 2);
        reads.push(read);
    }
    assert_eq!(
        reads[0], reads[1],
        "records read grow with the waiting actions"
    );
    assert_eq!(reads[0], 2);
}

#[cfg(windows)]
#[test]
fn effects_at_half_the_ceiling_are_listed() {
    check_effects_at_half_the_ceiling("quarantine_enabled = false");
}

#[test]
fn quarantine_effects_at_half_the_ceiling_are_listed() {
    check_effects_at_half_the_ceiling("");
}

fn check_effects_at_half_the_ceiling(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    purge(&mut bench, &gate, "act-half");
    let all = desk_with(bench.log.take().unwrap(), vec![gate], usize::MAX);
    let page = all.pending(&session()).unwrap();
    let effects = &only(&page.approvals)["effects"];
    assert!(effects.is_object());
    let ceiling = 2 * serde_json::to_vec(effects).unwrap().len();
    let Desk { log, gates, .. } = all.inner.into_inner().unwrap();
    let desk = desk_with(log, gates, ceiling);
    let page = desk.pending(&session()).unwrap();
    assert_eq!(&only(&page.approvals)["effects"], effects);
}

#[cfg(windows)]
#[test]
fn a_record_larger_than_half_the_list_is_never_read() {
    check_record_larger_than_half_the_list("quarantine_enabled = false");
}

#[test]
fn a_quarantine_record_larger_than_half_the_list_is_never_read() {
    check_record_larger_than_half_the_list("");
}

fn check_record_larger_than_half_the_list(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    let (action, approval, hash, _) = purge(&mut bench, &gate, "act-wide");
    let desk = desk_with(bench.log.take().unwrap(), vec![gate], 64);
    let session = session();
    let (pending, read) = records_read(|| desk.pending(&session).unwrap());
    assert_eq!(read, 0);
    assert!(
        only(&pending.approvals)["not_approvable"]
            .as_array()
            .unwrap()
            .contains(&json!("effects_not_listed"))
    );
    let approve = params(&action, &approval, &hash, "approve");
    let (answer, read) = records_read(|| desk.answer(&session, &approve, &new_id().unwrap()));
    assert_eq!(answer, Err(ApiError::ApprovalNotApprovable));
    assert_eq!(read, 0);
}
