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

#[path = "approvals_tests/answer_records.rs"]
mod answer_records;
#[path = "approvals_tests/answering.rs"]
mod answering;
#[path = "approvals_tests/deletion_containment.rs"]
mod deletion_containment;
#[path = "approvals_tests/effects_records.rs"]
mod effects_records;
#[path = "approvals_tests/gate_records.rs"]
mod gate_records;
#[path = "approvals_tests/list_limits.rs"]
mod list_limits;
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

const OVER_LIMIT: &str = "approval_item_limit = 5";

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
