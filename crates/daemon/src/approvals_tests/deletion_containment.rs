use super::*;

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
