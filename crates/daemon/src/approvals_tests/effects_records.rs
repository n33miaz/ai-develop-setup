use super::*;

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
