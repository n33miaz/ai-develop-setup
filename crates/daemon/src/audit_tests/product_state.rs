use super::*;

/// A session whose work root holds the product state (the audit database reached through
/// two links, the vault folder and the launcher control folder) never gets a plan that
/// removes or moves any of it, and the executor refuses such a permit on its own.
#[test]
fn session_actions_never_target_the_product_state() {
    use std::num::NonZeroU64;

    use crate::api::Launcher;
    use crate::gate::{PlanActionError, ProductState};
    use crate::startup::InstanceLock;
    use crate::tool_launcher::ToolLauncher;
    use ads_adapter_fs::{Executor, Reason};
    use ads_core::gate::{
        AbsPath, ActionPlan, Actor, ActorKind, DataClass, Estimate, EventMeta, GateJournal,
        GatePolicy, HostFacts, Id, JournalError, JournalGate, OperationRequest, PlanRequest, State,
        TargetRequest, Timestamp, Ulid,
    };
    use ads_core::tool_launch::{DiskProbe, HostRules};

    let fixture = Fixture::new(
        "product-gate",
        &[
            "fence/work/other",
            "fence/work/data",
            "fence/work/vault",
            "fence/work/control",
            "fence/work",
            "fence",
            "gone",
        ],
    );
    fs::create_dir_all(fixture.join("fence").join("work")).unwrap();
    let resolved = fixture.to_path_buf();
    let resolved = resolved.to_str().unwrap();
    let root = PathBuf::from(resolved.strip_prefix(r"\\?\").unwrap_or(resolved));
    let fence = root.join("fence");
    let work_dir = fence.join("work");
    let work = work_dir.to_str().unwrap().to_owned();
    let sep = std::path::MAIN_SEPARATOR;
    let at = |rest: &str| format!("{work}{sep}{rest}");

    // The configured path reaches the database through two links: `linked-data` (outside
    // the work root) to `bridge` (inside it) to `data`.
    let data = work_dir.join("data");
    ads_private_dir::create_dir(&data, &ads_private_dir::Identity::current().unwrap()).unwrap();
    link_folder(&work_dir.join("bridge"), &data);
    link_folder(&root.join("linked-data"), &work_dir.join("bridge"));
    let configured = root.join("linked-data").join("audit.db");
    let database = data.join("audit.db");
    let vault_dir = work_dir.join("vault");
    fs::create_dir(work_dir.join("control")).unwrap();
    let instance = InstanceLock::acquire(&work_dir.join("control").join("daemon.lock")).unwrap();
    fs::write(work_dir.join("control").join("state.json"), "{}").unwrap();
    let note = work_dir.join("note.txt");
    fs::write(&note, "note").unwrap();

    let config = configured_for(&configured);
    let vault = MemoryVault::default();
    let open = |instance| {
        open_product_in(
            &vault_dir,
            &configured,
            &config,
            Box::new(Keys),
            vault.clone(),
            instance,
            &[],
        )
    };
    let mut log = open(Some(&instance)).unwrap();
    assert!(database.is_file());
    // SQLite runs in WAL mode: a side file that does not exist yet is accepted.
    assert!(!data.join("audit.db-journal").exists());

    let program = ads_adapter_claude::HARNESS_ID;
    let launcher = ToolLauncher::from_toml_str(
        &format!(
            "[workdirs]\nworkspace = '{work}'\n[tools.{program}]\nprogram = '{}'",
            note.display()
        ),
        HostRules::host(),
        std::iter::empty::<(&str, &str)>(),
        DiskProbe,
        DiskProbe,
    )
    .unwrap();
    let opened = launcher
        .prepare(
            &serde_json::from_value(serde_json::json!({
                "session_id": "example",
                "harness": program,
                "workdir_alias": "workspace",
                "cols": 80,
                "rows": 24,
                "_meta": {"origin": "local", "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAB"}
            }))
            .unwrap(),
        )
        .unwrap();
    let home = format!("{}{sep}fake-home", fence.display());
    let policy_with = |overrides: &str| {
        GatePolicy::from_toml_str(overrides, &HostFacts { user_home: &home }).unwrap()
    };
    let meta = |event: u64, seq: u64| EventMeta {
        seq: NonZeroU64::new(seq).unwrap(),
        id: Ulid::new(format!("01J{event:023}")).unwrap(),
        ts: Timestamp::new("2030-01-02T03:04:05Z").unwrap(),
        actor: Actor {
            kind: ActorKind::Daemon,
            id: Id::new("daemon").unwrap(),
        },
        cause: None,
        data_class: DataClass::Internal,
    };
    let request = |operation, target: &str, bytes| PlanRequest {
        operation,
        work_root: work.clone(),
        targets: vec![TargetRequest {
            path: target.to_owned(),
            repo_root: false,
        }],
        estimate: Some(Estimate { items: 1, bytes }),
    };
    let moved_to = |folder: &str| OperationRequest::Move {
        destination: at(folder),
    };
    let mut planned = 0;
    // A permit issued under a policy that does not know the product state: the executor
    // of the session judges it again and refuses before touching anything.
    let work_root = AbsPath::parse(&work).unwrap();
    let blind = policy_with("").with_work_roots(vec![work_root.clone()]);
    let plan =
        ActionPlan::normalize(&request(OperationRequest::Delete, &at("data/audit.db"), 1)).unwrap();
    let observed = Executor::new(&fence, blind.clone())
        .unwrap()
        .observe_plan(&plan)
        .unwrap();
    planned += 1;
    let id = Id::new(format!("product-{planned}")).unwrap();
    let snapshot = JournalGate::new(&blind, &mut *log.log().unwrap())
        .for_work_root(&work_root)
        .plan(id.clone(), &observed, meta(planned, 1))
        .unwrap();
    assert_eq!(snapshot.state, State::Planned);
    planned += 1;
    let started = JournalGate::new(&blind, &mut *log.log().unwrap())
        .for_work_root(&work_root)
        .authorize(&id, meta(planned, 2))
        .unwrap();
    let mut gate = launcher
        .session_gate(&opened, policy_with(""), &log, &fence)
        .unwrap();
    let failure = gate.executor_mut().execute_recorded(started).err().unwrap();
    assert_eq!(failure.reason, Reason::PolicyDenies, "{}", failure.detail);
    assert!(
        failure.detail.contains("protected.product_data"),
        "{}",
        failure.detail
    );

    for overrides in ["", "quarantine_enabled = false"] {
        let gate = launcher
            .session_gate(&opened, policy_with(overrides), &log, &fence)
            .unwrap();
        for (operation, target) in [
            (OperationRequest::Delete, at("data/audit.db")),
            (OperationRequest::Delete, at("data/audit.db-wal")),
            (OperationRequest::Delete, at("Data/AUDIT.DB")),
            (OperationRequest::Delete, at("data/*.db")),
            (OperationRequest::DeleteRecursive, at("data")),
            (moved_to("moved"), at("data/audit.db")),
            // The link on the way from the configured path to the database.
            (OperationRequest::Delete, at("bridge")),
            (OperationRequest::Delete, at("vault/audit-binding.lock")),
            (OperationRequest::Delete, at("control/state.json")),
            (OperationRequest::DeleteRecursive, at("control")),
            (moved_to("control"), at("note.txt")),
        ] {
            planned += 1;
            let id = Id::new(format!("product-{planned}")).unwrap();
            let snapshot = gate
                .plan(
                    &mut log,
                    id.clone(),
                    request(operation, &target, 1),
                    meta(planned, 1),
                )
                .unwrap();
            assert_eq!(snapshot.state, State::Denied, "{overrides:?} {target}");
            let plan = log.log().unwrap().load(&id).unwrap().plan;
            let reasons = &plan.fields().verdict.reasons;
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.rule.as_str().ends_with(".product_data")),
                "{target}: {reasons:?}"
            );
        }
        // What sits beside the product state is still an ordinary target.
        planned += 1;
        let id = Id::new(format!("product-{planned}")).unwrap();
        let beside = request(OperationRequest::Delete, &at("note.txt"), 4);
        let snapshot = gate.plan(&mut log, id, beside, meta(planned, 1)).unwrap();
        assert_ne!(snapshot.state, State::Denied, "{overrides:?}");
    }

    // A gate acts only on the log it was built for.
    let other_db = work_dir.join("other").join("audit.db");
    let mut other = open_product_in(
        &vault_dir,
        &other_db,
        &configured_for(&other_db),
        Box::new(Keys),
        MemoryVault::default(),
        Some(&instance),
        &[],
    )
    .unwrap();
    planned += 1;
    let id = Id::new(format!("product-{planned}")).unwrap();
    assert!(matches!(
        gate.plan(
            &mut other,
            id.clone(),
            request(OperationRequest::Delete, &at("other/audit.db"), 1),
            meta(planned, 1)
        ),
        Err(PlanActionError::Journal(JournalError::PolicyChanged))
    ));
    assert_eq!(
        gate.inspect(&mut other, &id),
        Err(JournalError::PolicyChanged)
    );
    drop(other);

    // Nothing moved: the database and the link are in place and open again.
    assert!(database.is_file());
    assert!(fs::symlink_metadata(work_dir.join("bridge")).is_ok());
    drop(log);
    drop(open(Some(&instance)).unwrap());

    // A link whose target is gone is refused, not taken for a file to come.
    let gone = root.join("gone");
    fs::create_dir(&gone).unwrap();
    link_folder(&root.join("dangling"), &gone);
    fs::remove_dir(&gone).unwrap();
    assert!(
        ProductState::resolve(&root.join("dangling").join("audit.db"), &vault_dir, None).is_err()
    );
    assert_eq!(
        check_audit_location(&gone.join("audit.db"), &[root.join("dangling")]),
        Err(StorageError::AuditDatabaseInWorkdir)
    );
    for link in [
        root.join("dangling"),
        root.join("linked-data"),
        work_dir.join("bridge"),
    ] {
        unlink_folder(&link);
    }
}
