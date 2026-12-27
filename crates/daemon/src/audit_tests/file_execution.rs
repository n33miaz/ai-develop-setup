use super::*;

#[test]
fn a_poisoned_audit_connection_refuses_both_gate_access_and_queue_writes() {
    use crate::api::ApiError;
    use crate::auth::Token;
    use crate::queue::{LoggedQueue, QueueControl, QueueOwner};
    use ads_contracts::{CommonIdV1, RecordTaskQueueV1State};

    let root = Fixture::new("poisoned-audit", &["audit", "vault"]);
    let log = test_product_log(&root, "", &TestVault::default());
    let token = Token::generate().unwrap();
    let bootstrap = token.desktop_bootstrap(0);
    let session = token
        .open_session(bootstrap.split_once(' ').unwrap().1)
        .unwrap();
    let id = CommonIdV1::new("poisoned-log-queue").unwrap();
    let shared = log.shared_log();
    let queue = LoggedQueue::open(
        &session,
        shared.clone(),
        id.clone(),
        QueueOwner {
            owner_id: CommonIdV1::new("owner").unwrap(),
            device_id: CommonIdV1::new("device").unwrap(),
        },
    )
    .unwrap();
    let cause = crate::events::new_id().unwrap();
    queue.start(&session, &id, &cause).unwrap();

    assert!(
        std::thread::spawn(move || {
            let _guard = shared.lock().unwrap();
            panic!("poison the audit connection");
        })
        .join()
        .is_err()
    );

    assert_eq!(log.log().unwrap_err(), StorageError::Unavailable);
    assert_eq!(queue.stop(&session, &id, &cause), Err(ApiError::Storage));
    assert_eq!(
        queue.state(&session, &id),
        Ok(RecordTaskQueueV1State::Stopped)
    );
}

#[test]
fn file_execution_uses_the_anchored_gate() {
    use std::num::NonZeroU64;

    use crate::api::Launcher;
    use crate::tool_launcher::ToolLauncher;
    use ads_core::gate::{
        Actor, ActorKind, Command, DataClass, Estimate, EventMeta, GateJournal, GatePolicy,
        HostFacts, Id, JournalError, OperationRequest, PlanRequest, State, TargetRequest,
        Timestamp, Ulid,
    };
    use ads_core::tool_launch::{DiskProbe, HostRules};
    use ads_storage::cipher::{CipherError, KeyId, SecretKey};

    struct FixtureKey;
    impl KeyProvider for FixtureKey {
        fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
            Ok((KeyId::new("fixture")?, SecretKey::new(&[9; 32])))
        }

        fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
            let (expected, key) = self.current()?;
            if *id != expected {
                return Err(CipherError::KeyUnavailable);
            }
            Ok(key)
        }
    }

    let mut root = Fixture::new(
        "file-gate",
        &[
            "audit",
            "vault",
            "fence/work/pack/project",
            "fence/work/pack",
            "fence/work",
            "fence",
        ],
    );
    let fence = root.join("fence");
    let work = fence.join("work");
    fs::create_dir(&fence).unwrap();
    fs::create_dir(&work).unwrap();
    let file = work.join("example.txt");
    fs::write(&file, "example").unwrap();

    let fence_path = fs::canonicalize(&fence).unwrap();
    let fence_path = fence_path.to_str().unwrap();
    let fence_path = fence_path.strip_prefix(r"\\?\").unwrap_or(fence_path);
    let child = |name| format!("{fence_path}{}{name}", std::path::MAIN_SEPARATOR);
    let home = child("fake-home");
    let work = child("work");
    let target = format!("{work}{}example.txt", std::path::MAIN_SEPARATOR);
    let policy = GatePolicy::defaults(&HostFacts { user_home: &home }).unwrap();
    let program = ads_adapter_claude::HARNESS_ID;
    let launcher = ToolLauncher::from_toml_str(
        &format!("[workdirs]\nworkspace = '{work}'\nother = '{fence_path}'\n[tools.{program}]\nprogram = '{target}'"),
        HostRules::host(),
        std::iter::empty::<(&str, &str)>(),
        DiskProbe,
        DiskProbe,
    ).unwrap();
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
    let real_root = root.to_path_buf();
    let database = real_root.join("audit").join("events.db");
    let mut log = open_product_in(
        &real_root.join("vault"),
        &database,
        &StorageConfig::from_toml_str(&format!(
            "audit_database_path = '{}'\nbusy_timeout_ms = 50",
            database.display()
        ))
        .unwrap(),
        Box::new(FixtureKey),
        MemoryVault::default(),
        None,
        &[],
    )
    .unwrap();
    let product = &log;
    let mut gate = launcher
        .session_gate(&opened, policy.clone(), product, &fence)
        .unwrap();
    let open_in = |cwd| {
        let mut params = opened.clone();
        params.cwd = Some(cwd);
        params
    };
    assert!(
        launcher
            .session_gate(
                &open_in(child("unconfigured").try_into().unwrap()),
                policy.clone(),
                product,
                &fence
            )
            .is_err()
    );
    let mut other = launcher
        .session_gate(
            &open_in(fence_path.to_owned().try_into().unwrap()),
            policy,
            product,
            &fence,
        )
        .unwrap();
    let request = PlanRequest {
        operation: OperationRequest::Delete,
        work_root: child("forged"),
        targets: vec![TargetRequest {
            path: target,
            repo_root: false,
        }],
        estimate: Some(Estimate { items: 1, bytes: 7 }),
    };
    let meta = |seq| EventMeta {
        seq: NonZeroU64::new(seq).unwrap(),
        id: Ulid::new(format!("01J{seq:023}")).unwrap(),
        ts: Timestamp::new("2030-01-02T03:04:05Z").unwrap(),
        actor: Actor {
            kind: ActorKind::Daemon,
            id: Id::new("daemon").unwrap(),
        },
        cause: None,
        data_class: DataClass::Internal,
    };

    let id = Id::new("example").unwrap();
    gate.plan(&mut log, id.clone(), request, meta(1)).unwrap();
    assert_eq!(
        log.log()
            .unwrap()
            .load(&id)
            .unwrap()
            .plan
            .fields()
            .work_root
            .as_str(),
        work
    );
    assert_eq!(other.inspect(&mut log, &id), Err(JournalError::Missing));
    assert_eq!(
        other.apply(
            &mut log,
            &id,
            Command::Fail {
                error_code: ads_adapter_fs::Reason::Io.error_code()
            },
            meta(2)
        ),
        Err(JournalError::Missing),
    );
    assert!(matches!(
        other.execute(&mut log, &id, meta(2), meta(3)),
        Err(JournalError::Missing)
    ));
    assert!(file.is_file());
    assert_eq!(log.log().unwrap().verify_chain(), Ok(1));
    use crate::auth::Token;
    use crate::queue::{LoggedQueue, QueueControl, QueueOwner};
    use ads_contracts::CommonIdV1;

    let token = Token::generate().unwrap();
    let bootstrap = token.desktop_bootstrap(0);
    let session = token
        .open_session(bootstrap.split_once(' ').unwrap().1)
        .unwrap();
    let queue_id = CommonIdV1::new("file-gate-queue").unwrap();
    let log_handle = log.shared_log();
    let queue = LoggedQueue::open(
        &session,
        Arc::clone(&log_handle),
        queue_id.clone(),
        QueueOwner {
            owner_id: CommonIdV1::new("owner").unwrap(),
            device_id: CommonIdV1::new("device").unwrap(),
        },
    )
    .unwrap();
    let cause = crate::events::new_id().unwrap();
    queue.start(&session, &queue_id, &cause).unwrap();

    let (entered, waiting) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    gate.before_execute = Some(Box::new(move || {
        entered.send(()).unwrap();
        let _ = released.recv_timeout(Duration::from_secs(10));
    }));
    let start = meta(2);
    let mut finish = meta(3);
    finish.ts = Timestamp::new("2030-01-02T03:04:04.999999Z").unwrap();
    let result = std::thread::scope(|scope| {
        let executing = scope.spawn(|| gate.execute(&mut log, &id, start.clone(), finish));
        waiting.recv_timeout(Duration::from_secs(10)).unwrap();
        let (done, stopped) = std::sync::mpsc::channel();
        let (queue, session, queue_id, cause) = (&queue, &session, &queue_id, &cause);
        scope.spawn(move || done.send(queue.stop(session, queue_id, cause)).unwrap());
        let outcome = stopped.recv_timeout(Duration::from_secs(2));
        let _ = release.send(());
        assert_eq!(outcome.unwrap(), Err(crate::api::ApiError::StorageBusy));
        assert_eq!(
            queue.state(session, queue_id),
            Ok(ads_contracts::RecordTaskQueueV1State::Stopped)
        );
        executing.join().unwrap().unwrap()
    });
    root.track_staging(match &result.operation {
        Ok(report) => report,
        Err(failure) => &failure.report,
    });
    assert!(result.operation.is_ok(), "{:?}", result.operation);
    assert!(!file.exists());
    assert_eq!(result.recorded.unwrap().state, State::Executed);
    assert_eq!(gate.inspect(&mut log, &id).unwrap().state, State::Executed);
    assert_eq!(
        log.log().unwrap().load(&id).unwrap().events[2].ts(),
        &start.ts
    );

    assert_eq!(log.log().unwrap().verify_chain(), Ok(5));
    assert!(matches!(
        gate.execute(&mut log, &id, meta(4), meta(5)),
        Err(JournalError::Transition)
    ));

    let project = fence.join("work/pack/project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join(".git"), "gitdir: elsewhere").unwrap();
    let denied_id = Id::new("repository").unwrap();
    let pack = format!("{work}{}pack", std::path::MAIN_SEPARATOR);
    let request = PlanRequest {
        operation: OperationRequest::DeleteRecursive,
        work_root: child("forged"),
        targets: vec![TargetRequest {
            path: pack.clone(),
            repo_root: false,
        }],
        estimate: None,
    };
    let mut denied_meta = meta(6);
    denied_meta.seq = NonZeroU64::MIN;
    assert_eq!(
        gate.plan(&mut log, denied_id.clone(), request, denied_meta)
            .unwrap()
            .state,
        State::Denied
    );
    let history = log.log().unwrap().load(&denied_id).unwrap();
    let repo = format!("{pack}{}project", std::path::MAIN_SEPARATOR);
    assert!(
        history
            .plan
            .fields()
            .targets
            .iter()
            .any(|target| target.repo_root
                && target.pattern.is_none()
                && target.path.as_str() == repo)
    );
    assert_eq!(
        gate.inspect(&mut log, &denied_id).unwrap().state,
        State::Denied
    );
    assert!(matches!(
        gate.execute(&mut log, &denied_id, meta(7), meta(8)),
        Err(JournalError::Transition)
    ));
    assert!(project.join(".git").is_file());

    assert!(!queue.stop(&session, &queue_id, &cause).unwrap());
    let queue_events = log.log().unwrap().read_queue(&queue_id).unwrap();
    assert_eq!(queue_events.len(), 3);
    assert_eq!(log.log().unwrap().verify_chain(), Ok(7));
    assert_eq!(gate.inspect(&mut log, &id).unwrap().state, State::Executed);

    drop(other);
    drop(gate);
    drop(queue);
    drop(log_handle);
    drop(log);
    let path = root.to_path_buf();
    drop(root);
    assert!(!path.exists(), "fixture remained at {path:?}");
}
