use super::*;

#[cfg(windows)]
#[test]
fn active_gate_refuses_a_work_folder_after_its_parent_moves() {
    use crate::gate::PlanActionError;
    use crate::tool_launcher::Workdir;
    use ads_adapter_fs::Reason;
    use ads_core::gate::{Id, OperationRequest, PlanRequest, TargetRequest};

    let mut fixture = LocalFixture::new();
    fixture.root.directories.extend(
        ["parent/work", "parent", "moved/work", "moved"].map(|name| fixture.root.join(name)),
    );
    let parent = fixture.root.join("parent");
    let path = parent.join("work");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("output.txt"), b"original").unwrap();
    let work_root = path.to_str().unwrap().strip_prefix(r"\\?\").unwrap();
    let (log, ids) = fixture.open().unwrap();
    let (_queue, approvals) = crate::product::controls(
        log,
        ids,
        &[Workdir {
            path: path.clone(),
            unavailable: false,
        }],
        1024 * 1024,
    )
    .unwrap();
    let plan = |id| {
        approvals
            .with_gates(|log, gates| {
                assert_eq!(gates.len(), 1);
                gates[0].plan(
                    log,
                    Id::new(id).unwrap(),
                    PlanRequest {
                        operation: OperationRequest::Delete,
                        work_root: work_root.to_owned(),
                        targets: vec![TargetRequest {
                            path: format!(r"{work_root}\output.txt"),
                            repo_root: false,
                        }],
                        estimate: None,
                    },
                    ads_core::gate::EventMeta {
                        id: ads_core::gate::Ulid::new(crate::events::new_id().unwrap()).unwrap(),
                        ts: ads_core::gate::Timestamp::new(crate::events::now_ts().unwrap())
                            .unwrap(),
                        seq: std::num::NonZeroU64::MIN,
                        actor: ads_core::gate::Actor {
                            kind: ads_core::gate::ActorKind::Daemon,
                            id: Id::new("core").unwrap(),
                        },
                        cause: None,
                        data_class: ads_core::gate::DataClass::Internal,
                    },
                )
            })
            .unwrap()
    };
    plan("before-move").unwrap();

    let moved = fixture.root.join("moved");
    fs::rename(&parent, &moved).expect("the idle gate must allow the parent to move");
    let assert_refused = |id, reason| {
        let Err(PlanActionError::Inspect(stop)) = plan(id) else {
            panic!("the gate must refuse the old work folder");
        };
        assert_eq!(stop.reason, reason);
        assert!(!stop.to_string().contains(work_root));
    };
    assert_refused("missing-root", Reason::Missing);

    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("output.txt"), b"replacement").unwrap();
    assert_refused("changed-root", Reason::Changed);
    assert_eq!(
        fs::read(moved.join("work/output.txt")).unwrap(),
        b"original"
    );
}

#[tokio::test]
async fn missing_workdir_keeps_queue_and_other_approvals_available() {
    unavailable_workdir_keeps_queue_and_other_approvals_available(false).await;
}

#[tokio::test]
async fn regular_file_workdir_keeps_queue_and_other_approvals_available() {
    unavailable_workdir_keeps_queue_and_other_approvals_available(true).await;
}

async fn unavailable_workdir_keeps_queue_and_other_approvals_available(regular_file: bool) {
    use crate::api::{ApiConfig, ApiError, LocalApi};
    use crate::events::{new_id, now_ts};
    use crate::gate::SessionGate;
    use crate::organize_startup::OrganizeConfig;
    use crate::pty_client::{ClientConfig, PtyClient};
    use crate::startup::attach_controls;
    use crate::tool_launcher::ToolLauncher;
    use ads_core::gate::{
        AbsPath, Actor, ActorKind, Command, DataClass, EventMeta, GatePolicy, HostFacts, Id,
        OperationRequest, PlanRequest, ShortText, TargetRequest, Timestamp, Ulid,
    };
    use ads_core::tool_launch::{DiskProbe, HostRules};
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use std::num::NonZeroU64;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

    let mut fixture = LocalFixture::new();
    fixture.root.directories.extend(
        [
            "online/cache",
            "online",
            "offline/cache",
            "offline",
            "parked/cache",
            "parked",
        ]
        .map(|name| fixture.root.path.join(name)),
    );
    let online = fixture.root.join("online");
    let offline = fixture.root.join("offline");
    fs::create_dir_all(online.join("cache")).unwrap();
    fs::create_dir_all(offline.join("cache")).unwrap();
    let local_path = |path: &Path| {
        let text = path.to_str().unwrap();
        text.strip_prefix(r"\\?\").unwrap_or(text).to_owned()
    };
    let program = online.join("fixture.exe");
    fs::write(&program, b"not executed by the fake host").unwrap();
    let harness = ads_adapter_claude::HARNESS_ID;
    let mut launcher = ToolLauncher::from_toml_str(
        &format!(
            "[workdirs]\nonline = {:?}\noffline = {:?}\n[tools.{harness}]\nprogram = {:?}",
            local_path(&online),
            local_path(&offline),
            local_path(&program)
        ),
        HostRules::host(),
        std::iter::empty::<(&str, &str)>(),
        DiskProbe,
        DiskProbe,
    )
    .unwrap();
    let (mut product, ids) = fixture.open().unwrap();
    let queue_id = ids.queue_id;
    let roots = [&online, &offline].map(|path| AbsPath::parse(&local_path(path)).unwrap());
    let home = local_path(&fixture.root.join("fake-home"));
    let policy = GatePolicy::from_toml_str(
        "quarantine_enabled = false",
        &HostFacts { user_home: &home },
    )
    .unwrap();
    let meta = || EventMeta {
        id: Ulid::new(new_id().unwrap()).unwrap(),
        ts: Timestamp::new(now_ts().unwrap()).unwrap(),
        seq: NonZeroU64::MIN,
        actor: Actor {
            kind: ActorKind::Daemon,
            id: Id::new("core").unwrap(),
        },
        cause: None,
        data_class: DataClass::Internal,
    };
    let mut answers = Vec::new();
    for ((alias, path), root) in [("online", &online), ("offline", &offline)]
        .into_iter()
        .zip(&roots)
    {
        let gate =
            SessionGate::new(root.clone(), roots.to_vec(), policy.clone(), &product, path).unwrap();
        let action_id = Id::new(format!("action-{alias}")).unwrap();
        let approval_id = Id::new(format!("approval-{alias}")).unwrap();
        gate.plan(
            &mut product,
            action_id.clone(),
            PlanRequest {
                operation: OperationRequest::DeleteRecursive,
                work_root: root.to_string(),
                targets: vec![TargetRequest {
                    path: local_path(&path.join("cache")),
                    repo_root: false,
                }],
                estimate: None,
            },
            meta(),
        )
        .unwrap();
        let asked = gate
            .apply(
                &mut product,
                &action_id,
                Command::RequestApproval {
                    approval_id: approval_id.clone(),
                    summary: ShortText::new("Remove cache").unwrap(),
                    expires_at: Timestamp::new("2099-01-01T00:00:00Z").unwrap(),
                },
                meta(),
            )
            .unwrap();
        answers.push(json!({"action_id": action_id, "approval_id": approval_id, "plan_hash": asked.plan_hash, "decision": "deny"}));
    }
    drop(product);
    fs::rename(&offline, fixture.root.join("parked")).unwrap();

    let configured_paths = launcher.workdirs();
    assert_eq!(
        check_audit_location(&offline.join("private/audit.db"), &configured_paths),
        Err(StorageError::AuditDatabaseInWorkdir)
    );
    if regular_file {
        fs::write(&offline, b"regular file").unwrap();
    }
    let mut warnings = Vec::new();
    let workdirs = launcher.check_workdirs(|warning| warnings.push(warning.to_owned()));
    let host =
        Arc::new(PtyHost::new(Arc::new(FakeBackend::with_echo()), HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(262_144);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = PtyClient::over(near, ClientConfig::recommended(host.config()))
        .await
        .unwrap();
    let config = ApiConfig::from_toml_str("").unwrap();
    let max_list_bytes = config.approval_list_max_bytes;
    let api = LocalApi::bind(config, client, Arc::new(launcher))
        .await
        .unwrap();
    let off = OrganizeConfig::from_toml_str("")
        .unwrap()
        .with_profiles(Vec::new());
    let api = attach_controls(api, &workdirs, max_list_bytes, &off, |paths| {
        assert_eq!(paths, configured_paths);
        open_local_product_in(
            &fixture.root.join("vault"),
            &fixture.storage,
            fixture.vault.clone(),
            None,
            paths,
        )
    });
    let port = api.port().unwrap();
    let bootstrap = zeroize::Zeroizing::new(api.desktop_bootstrap().unwrap());
    let token = bootstrap.split_once(' ').unwrap().1;
    let daemon = tokio::spawn(api.run());
    let mut request = format!("ws://127.0.0.1:{port}/")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:5173".parse().unwrap());
    let stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    let mut call = async |method: &str, mut params: Value| {
        params["_meta"] = json!({"origin": "local", "idempotency_key": new_id().unwrap()});
        let id = new_id().unwrap();
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        socket
            .send(Message::Text(request.to_string().into()))
            .await
            .unwrap();
        let response = tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap_or_else(|error| panic!("{method}: {error}"));
        let reply: Value = serde_json::from_str(response.to_text().unwrap()).unwrap();
        assert_eq!(reply["id"], id);
        reply
    };
    assert_eq!(
        call("auth.hello", json!({"token": token})).await["result"]["accepted"],
        true
    );
    let queue = json!({"queue_id": queue_id});
    let reply = call("queue.configured", json!({})).await;
    assert_eq!(reply["result"], queue, "{reply}");
    assert_eq!(
        warnings,
        ["ads-daemon: work folder unavailable at startup: offline"]
    );
    assert_eq!(
        call("harness.list", json!({})).await["result"],
        json!({
            "harnesses": [harness], "workdir_aliases": ["online"], "missing_workdir_aliases": ["offline"]
        })
    );
    for method in ["queue.create", "queue.start"] {
        let reply = call(method, queue.clone()).await;
        assert_eq!(reply["result"]["accepted"], true, "{method}: {reply}");
    }
    assert_eq!(call("queue.get", queue).await["result"]["state"], "enabled");
    let listed = call("approval.list", json!({})).await;
    let approvals = listed["result"]["approvals"].as_array().unwrap();
    assert!(approvals.is_empty());
    assert_eq!(
        call("approval.answer", answers[1].clone()).await["error"]["code"],
        ApiError::ApprovalNotFound.code()
    );
    assert_eq!(
        call("approval.answer", answers[0].clone()).await["error"]["code"],
        ApiError::ApprovalAlreadyAnswered.code()
    );
    assert_eq!(
        call("approval.list", json!({})).await["result"]["approvals"],
        json!([])
    );
    for (alias, available) in [("offline", false), ("online", true)] {
        let reply = call(
            "session.open",
            json!({
                "harness": harness, "workdir_alias": alias,
                "session_id": format!("session-{alias}"), "cols": 80, "rows": 24
            }),
        )
        .await;
        if available {
            assert_eq!(reply["result"]["accepted"], true, "{reply}");
        } else {
            assert_eq!(reply["error"]["code"], ApiError::Invalid.code(), "{reply}");
        }
    }
    if regular_file {
        fs::rename(&offline, fixture.root.join("parked-file")).unwrap();
    }
    fs::rename(fixture.root.join("parked"), &offline).unwrap();
    let reply = call(
        "session.open",
        json!({
            "harness": harness, "workdir_alias": "offline", "session_id": "session-restored",
            "cols": 80, "rows": 24
        }),
    )
    .await;
    assert_eq!(reply["error"]["code"], ApiError::Invalid.code(), "{reply}");
    daemon.abort();
    peer.abort();
    let _ = daemon.await;
    let _ = peer.await;
}

#[cfg(windows)]
#[test]
fn unreachable_drive_keeps_controls_for_the_other_workdirs() {
    use crate::tool_launcher::ToolLauncher;
    use ads_core::gate::AbsPath;
    use ads_core::tool_launch::{DiskProbe, HostRules};

    let Some(drive) = ('D'..='Z')
        .rev()
        .find(|letter| fs::metadata(format!(r"{letter}:\")).is_err())
    else {
        return;
    };
    let unreachable = format!(r"{drive}:\ads-unreachable\work");
    let mut fixture = LocalFixture::new();
    let online = fixture.root.join("online");
    fixture.root.directories.push(online.clone());
    fs::create_dir_all(&online).unwrap();
    let text = online.to_str().unwrap();
    let online_text = text.strip_prefix(r"\\?\").unwrap_or(text);
    let mut launcher = ToolLauncher::from_toml_str(
        &format!("[workdirs]\nonline = {online_text:?}\nunreachable = {unreachable:?}"),
        HostRules::host(),
        std::iter::empty::<(&str, &str)>(),
        DiskProbe,
        DiskProbe,
    )
    .unwrap();
    let mut warnings = Vec::new();
    let workdirs = launcher.check_workdirs(|warning| warnings.push(warning.to_owned()));
    assert_eq!(
        warnings,
        ["ads-daemon: work folder unavailable at startup: unreachable"]
    );
    assert_eq!(
        crate::gate::unreachable_workdir_spellings(Path::new(&unreachable)),
        Ok(vec![AbsPath::parse(&unreachable).unwrap()])
    );
    let (log, ids) = open_local_product_in(
        &fixture.root.join("vault"),
        &fixture.storage,
        fixture.vault.clone(),
        None,
        &launcher.workdirs(),
    )
    .unwrap();
    assert!(crate::product::controls(log, ids, &workdirs, 1024 * 1024).is_ok());
}
