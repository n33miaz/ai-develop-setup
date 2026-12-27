//! When a plan is allowed and when it requires approval.

mod common;

use ads_core::gate::{
    ActionPlan, Decision, Estimate, OperationRequest as Op, Risk, Rule, classify,
};
use common::{
    POSIX_HOME, POSIX_ROOT, WIN_HOME, WIN_ROOT, denied_by, move_to, needs_approval_by, plan,
    policy, posix, request, win,
};

#[test]
fn recursive_delete_above_a_limit_requires_approval() {
    let target = ["C:\\Users\\user-a\\work\\proj\\build"];
    let policy = policy(WIN_HOME, "");
    let with = |operation: Op, estimate: Option<Estimate>| {
        let mut request = request(operation, WIN_ROOT, &target);
        request.estimate = estimate;
        classify(&ActionPlan::normalize(&request).unwrap(), &policy).unwrap()
    };
    let estimate = |items, bytes| Some(Estimate { items, bytes });

    for op in [Op::DeleteRecursive, Op::CleanUntracked] {
        // Exactly at the limits: still allowed.
        let verdict = with(op.clone(), estimate(500, 104_857_600));
        assert_eq!(verdict.decision(), Decision::Allowed);
        needs_approval_by(&with(op.clone(), estimate(501, 0)), Rule::ItemLimitExceeded);
        needs_approval_by(
            &with(op.clone(), estimate(1, 104_857_601)),
            Rule::ByteLimitExceeded,
        );
        needs_approval_by(&with(op, None), Rule::EstimateUnknown);
    }
    // An overwrite is not measured.
    assert_eq!(
        with(Op::Overwrite, estimate(u64::MAX, u64::MAX)).decision(),
        Decision::Allowed
    );
    // A plain delete is measured through its rewrite: it becomes a move into quarantine, and
    // that move is measured. With quarantine off it is the plain delete, not measured.
    let verdict = with(Op::Delete, estimate(u64::MAX, u64::MAX));
    needs_approval_by(&verdict, Rule::ItemLimitExceeded);
    assert!(verdict.has(Rule::ByteLimitExceeded));
    assert!(verdict.is_quarantined());
    needs_approval_by(&with(Op::Delete, None), Rule::EstimateUnknown);
    assert_eq!(
        with(Op::Delete, estimate(500, 104_857_600)).decision(),
        Decision::Allowed
    );
    let off = common::policy(WIN_HOME, "quarantine_enabled = false");
    let mut request = request(Op::Delete, WIN_ROOT, &target);
    request.estimate = None;
    let verdict = classify(&ActionPlan::normalize(&request).unwrap(), &off).unwrap();
    assert_eq!(verdict.decision(), Decision::Allowed);
}

#[test]
fn limits_come_from_the_policy() {
    let target = ["/home/user-a/work/proj/build"];
    let plan = plan(Op::DeleteRecursive, POSIX_ROOT, &target);
    let strict = policy(POSIX_HOME, "approval_item_limit = 2");
    needs_approval_by(&classify(&plan, &strict).unwrap(), Rule::ItemLimitExceeded);
    let strict = policy(POSIX_HOME, "approval_byte_limit = 0");
    needs_approval_by(&classify(&plan, &strict).unwrap(), Rule::ByteLimitExceeded);
}

#[test]
fn anything_in_an_allowed_root_outside_the_work_root_requires_approval() {
    let policy = policy(WIN_HOME, "allowed_roots = ['D:\\cache', 'E:\\scratch']");
    for op in [
        Op::Overwrite,
        Op::Delete,
        Op::DeleteRecursive,
        Op::CleanUntracked,
    ] {
        let verdict = classify(&plan(op, WIN_ROOT, &["D:\\cache\\tool\\index"]), &policy).unwrap();
        needs_approval_by(&verdict, Rule::OutsideWorkRoot);
    }
    // Overwriting inside the work root needs nothing; outside every root it is denied.
    let inside = plan(
        Op::Overwrite,
        WIN_ROOT,
        &["C:\\Users\\user-a\\work\\proj\\out.txt"],
    );
    assert_eq!(
        classify(&inside, &policy).unwrap().decision(),
        Decision::Allowed
    );
    let outside = plan(Op::Overwrite, WIN_ROOT, &["F:\\other\\out.txt"]);
    denied_by(
        &classify(&outside, &policy).unwrap(),
        Rule::OutsideAllowedRoots,
    );
}

#[test]
fn the_rest_inside_the_work_root_is_allowed() {
    let targets = [
        "C:\\Users\\user-a\\work\\proj\\build",
        "c:/users/user-a/work/proj/target/debug/*.pdb",
    ];
    for op in [
        Op::Delete,
        Op::DeleteRecursive,
        Op::Overwrite,
        Op::CleanUntracked,
        move_to("C:\\Users\\user-a\\work\\proj\\old"),
    ] {
        let verdict = win(op, &targets);
        assert_eq!(
            verdict.decision(),
            Decision::Allowed,
            "{:?}",
            verdict.findings()
        );
        assert!(verdict.findings().is_empty());
        assert_eq!(verdict.risk(), Risk::Low);
    }
    let verdict = posix(Op::DeleteRecursive, &["/home/user-a/work/proj/build"]);
    assert_eq!(verdict.decision(), Decision::Allowed);
}

#[test]
fn verdict_levels_map_onto_the_contract_risk() {
    assert_eq!(Decision::Allowed.risk(), Risk::Low);
    assert_eq!(Decision::RequiresApproval.risk(), Risk::Medium);
    assert_eq!(Decision::Denied.risk(), Risk::High);
    assert!(Decision::Allowed < Decision::RequiresApproval);
    assert!(Decision::RequiresApproval < Decision::Denied);
}

#[test]
fn classification_is_deterministic() {
    let asked = plan(
        Op::DeleteRecursive,
        WIN_ROOT,
        &["C:\\Users\\user-a\\work\\proj\\build", "D:\\elsewhere"],
    );
    let policy = policy(WIN_HOME, "");
    assert_eq!(
        classify(&asked, &policy).unwrap(),
        classify(&asked, &policy).unwrap()
    );
}
