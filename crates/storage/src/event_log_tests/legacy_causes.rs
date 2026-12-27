use super::*;

#[test]
fn legacy_approval_without_a_cause_stays_as_written_among_identical_plans() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let hash = format!("sha256:{}", "ab".repeat(32));
    let mut append = |kind: &str, stream: &str, seq, n, data| {
        let mut row = event(stream, seq, n, data);
        row.r#type = EventEnvelopeV1Type::new(format!("urn:ads:event:{kind}")).unwrap();
        row.cause = None;
        log.append(&row).unwrap();
        row
    };
    for (n, id) in [(1, "first"), (2, "second")] {
        append(
            "action.planned:1",
            &format!("action/{id}"),
            1,
            n,
            serde_json::json!({
                "action_id":id,"plan_hash":hash,"risk":"medium","verb":"delete","needs_elevation":false
            }),
        );
    }
    let request = append(
        "approval.requested:1",
        "approval/shared",
        1,
        3,
        serde_json::json!({
            "approval_id":"shared","plan_hash":hash,"risk":"medium","summary":"Remove file",
            "expires_at":"2030-01-02T03:19:05Z","needs_elevation":false
        }),
    );
    let grant = append(
        "approval.granted:1",
        "approval/shared",
        2,
        4,
        serde_json::json!({
            "approval_id":"shared","plan_hash":hash,"via":"local_ui"
        }),
    );
    let read = |log: &EventLog, seq| {
        log.read_stream(&request.stream, seq, 1)
            .unwrap()
            .remove(0)
            .event
    };
    // Without a cause, no later start decides which plan the grant was for.
    let unchanged = |log: &EventLog| {
        assert_eq!(read(log, 1), request);
        assert_eq!(read(log, 2), grant);
    };
    unchanged(&log);
    for (n, id) in [(5, "second"), (6, "first")] {
        let mut start = event(
            &format!("action/{id}"),
            2,
            n,
            serde_json::json!({
                "action_id":id,"approval_id":"shared","plan_hash":hash
            }),
        );
        start.r#type = EventEnvelopeV1Type::new("urn:ads:event:action.started:1").unwrap();
        log.append(&start).unwrap();
        unchanged(&log);
    }
    assert_eq!(log.verify_chain(), Ok(6));
}

#[test]
fn legacy_denial_and_expiry_follow_the_request_cause_across_pages() {
    let path = fixture();
    let anchor = MemoryAnchor::default();
    let mut log = anchored(&path, &anchor).unwrap();
    let hash = format!("sha256:{}", "ab".repeat(32));
    let mut plan = event(
        "action/owner",
        1,
        1,
        serde_json::json!({
            "action_id":"owner", "plan_hash":hash, "verb":"cache.clean", "risk":"medium", "needs_elevation":false
        }),
    );
    plan.r#type = EventEnvelopeV1Type::new("urn:ads:event:action.planned:1").unwrap();
    log.append(&plan).unwrap();
    for (n, decision) in [(2, "denied"), (4, "expired")] {
        let name = format!("approval/{decision}");
        let mut request = event(
            &name,
            1,
            n,
            serde_json::json!({
                "approval_id":decision, "plan_hash":hash, "risk":"medium", "summary":"Remove file",
                "expires_at":"2026-11-19T12:00:01Z", "needs_elevation":false
            }),
        );
        request.r#type = EventEnvelopeV1Type::new("urn:ads:event:approval.requested:1").unwrap();
        request.cause = Some(plan.id.clone());
        log.append(&request).unwrap();
        let mut closed = event(
            &name,
            2,
            n + 1,
            serde_json::json!({"approval_id":decision,"plan_hash":hash}),
        );
        closed.ts = CommonTimestampV1::new("2026-11-19T12:00:02Z").unwrap();
        closed.r#type =
            EventEnvelopeV1Type::new(format!("urn:ads:event:approval.{decision}:1")).unwrap();
        if decision == "denied" {
            closed.data.insert("reason".into(), serde_json::Value::Null);
        }
        log.append(&closed).unwrap();
        let migrated = log
            .read_stream(&request.stream, 2, 1)
            .unwrap()
            .remove(0)
            .event;
        assert_eq!(migrated.data["action_id"], "owner");
        assert_eq!(
            migrated.r#type.as_str(),
            format!("urn:ads:event:approval.{decision}:2")
        );
        assert_eq!(migrated.id, closed.id);
        assert_eq!(migrated.cause, closed.cause);

        // A later row that names this approval for another action does not move the owner.
        let mut start = event(
            &format!("action/other-{decision}"),
            1,
            n + 5,
            serde_json::json!({
                "action_id":format!("other-{decision}"),"approval_id":decision,
                "plan_hash":format!("sha256:{}", "cd".repeat(32))
            }),
        );
        start.r#type = EventEnvelopeV1Type::new("urn:ads:event:action.started:1").unwrap();
        log.append(&start).unwrap();
        for seq in [1, 2] {
            let read = log
                .read_stream(&request.stream, seq, 1)
                .unwrap()
                .remove(0)
                .event;
            assert_eq!(read.data["action_id"], "owner", "{decision} {seq}");
        }
    }
    assert_eq!(log.verify_chain(), Ok(7));
}
