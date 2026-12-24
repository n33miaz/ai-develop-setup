use super::*;

#[test]
fn inspecting_a_busy_product_reports_busy_and_recovers() {
    let mut bench = Bench::with_storage("busy_timeout_ms = 50");
    let gate = bench.gate(OVER_LIMIT);
    let (action, _, _) = bench.waiting(&gate, "act-busy-inspect");
    let log = bench.log.as_mut().unwrap();
    let shared = log.shared_log();
    let guard = shared.lock().unwrap();

    assert!(matches!(
        gate.inspect(log, &action),
        Err(JournalError::Busy)
    ));

    drop(guard);
    assert!(matches!(
        gate.inspect(log, &action).unwrap().state,
        State::AwaitingApproval { .. }
    ));
}

fn plan_record() -> ActionPlanRecord {
    serde_json::from_str(include_str!(
        "../../../../contracts/golden/record.action-plan.v2/valid/02-requires-approval.json"
    ))
    .unwrap()
}

fn append(log: &mut ads_storage::EventLog, value: Value) {
    let event: EventEnvelopeV1 = serde_json::from_value(value).unwrap();
    log.append(&event).unwrap();
}

#[test]
fn a_record_of_effects_with_a_single_foreign_field_is_refused() {
    let record = plan_record();
    let fields = record.fields();
    let action = fields.action_id.as_str();
    let wrong_hash = format!("sha256:{}", "0".repeat(64));
    let golden = |text: &str| -> Value {
        let mut event: Value = serde_json::from_str(text).unwrap();
        event["stream"] = json!(format!("effects/{action}"));
        event["data"]["action_id"] = json!(action);
        event["data"]["plan_hash"] = json!(fields.plan_hash.as_str());
        event
    };
    let refused = golden(include_str!(
        "../../../../contracts/golden/event.effects.refused.v1/valid/01-too-large.json"
    ));
    let mut recorded = golden(include_str!(
        "../../../../contracts/golden/event.effects.recorded.v1/valid/01-purge.json"
    ));
    recorded["data"]["effects"]["action_id"] = json!(action);
    recorded["data"]["effects"]["plan_hash"] = json!(fields.plan_hash.as_str());
    let rehash = |event: &mut Value| {
        let effects: ads_adapter_fs::Effects =
            serde_json::from_value(event["data"]["effects"].clone()).unwrap();
        event["data"]["effects_hash"] = json!(crate::gate::effects_hash(&effects));
    };
    rehash(&mut recorded);
    let read = |event: Value| {
        let bench = Bench::new();
        let mut log = bench.log.as_ref().unwrap().log().unwrap();
        append(&mut log, event);
        recorded_effects(&*log, &record)
    };
    assert!(matches!(read(refused.clone()), Ok(Recorded::Refused(_))));
    assert!(matches!(read(recorded.clone()), Ok(Recorded::Effects(..))));

    for (base, field, replacement) in [
        (&refused, "/data/action_id", "other-action"),
        (&refused, "/data/plan_hash", wrong_hash.as_str()),
        (&recorded, "/data/effects/action_id", "other-action"),
        (&recorded, "/data/effects/plan_hash", wrong_hash.as_str()),
        (&recorded, "/data/effects_hash", wrong_hash.as_str()),
    ] {
        let mut event = base.clone();
        *event.pointer_mut(field).unwrap() = json!(replacement);
        if field.starts_with("/data/effects/") {
            rehash(&mut event);
        }
        assert!(
            matches!(read(event), Err(JournalError::Integrity)),
            "{field}"
        );
    }
}

// The gate accepts these grants; only the comparison with the answer at execution refuses them.
#[test]
fn a_grant_that_differs_from_its_answer_in_one_field_cannot_execute() {
    let wrong_hash = format!("sha256:{}", "0".repeat(64));
    for (of_grant, field, replacement) in [
        (false, "/data/via", json!("tray")),
        (true, "via of the grant", json!(null)),
        (false, "/actor/id", json!("other-device")),
        (false, "/data/approval_id", json!("other-approval")),
        (false, "/data/action_id", json!("other-action")),
        (false, "/data/decision", json!("deny")),
        (false, "/data/plan_hash", json!(wrong_hash)),
    ] {
        let mut bench = Bench::new();
        let gate = bench.gate("");
        let (action, approval, plan_hash, seen) = purge(&mut bench, &gate, "act-answer-check");
        let desk = bench.desk(vec![gate]);
        let answer_id = new_id().unwrap();
        let now = now_ts().unwrap();
        let pending = desk.pending(&session()).unwrap().approvals;
        let effects_hash = only(&pending)["effects_hash"].as_str().unwrap();
        let grant_stream = format!("approval/{}", approval.as_str());
        let mut meta = daemon_meta(stream(&desk, &grant_stream).len() as u64 + 1, &now);
        meta.actor = Actor {
            kind: ActorKind::Device,
            id: Id::new("device-01").unwrap(),
        };
        meta.cause = Some(Ulid::new(&answer_id).unwrap());
        let mut answer = json!({
            "id": answer_id, "type": ANSWER, "ts": now,
            "stream": format!("answer/{}", approval.as_str()), "seq": 1,
            "actor": {"kind": "device", "id": "device-01"}, "cause": new_id().unwrap(), "data_class": "internal",
            "data": {
                "approval_id": approval, "action_id": action, "plan_hash": plan_hash,
                "effects_hash": effects_hash, "decision": "approve", "owner_id": "owner-01",
                "via": "local_ui", "idempotency_key": new_id().unwrap()
            }
        });
        let via = if of_grant {
            Via::Tray
        } else {
            *answer.pointer_mut(field).unwrap() = replacement;
            Via::LocalUi
        };
        desk.with_gates_ok(|log, gates| {
            append(&mut log.log().unwrap(), answer);
            let grant = Command::Grant {
                action_id: action.clone(),
                approval_id: approval,
                plan_hash: PlanHash::new(plan_hash).unwrap(),
                via,
            };
            gates[0].apply(log, &action, grant, meta).unwrap();
        });

        assert_eq!(
            execute(&desk, &action),
            Err(JournalError::Integrity),
            "{of_grant} {field}"
        );
        assert!(Path::new(&seen).is_file());
    }
}
