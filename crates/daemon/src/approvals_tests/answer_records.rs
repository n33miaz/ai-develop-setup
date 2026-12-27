use super::*;

/// The same answer sent again, with the key of the first one.
fn again(answer: &CommandApprovalAnswerV1Params) -> CommandApprovalAnswerV1Params {
    answer.clone()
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
