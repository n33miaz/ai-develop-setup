use super::*;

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
