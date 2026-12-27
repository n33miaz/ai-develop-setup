//! Deletes rewritten as moves into quarantine, and the quarantine folder itself.

mod common;

use ads_core::gate::{
    ActionPlan, Decision, Estimate, Operation, OperationRequest as Op, Rule, classify,
};
use common::{
    POSIX_HOME, POSIX_ROOT, WIN_HOME, WIN_ROOT, denied_by, move_to, needs_approval_by, plan,
    policy, request, win,
};

#[test]
fn quarantine_folder_itself_is_denied() {
    for target in [
        "C:\\Users\\user-a\\work\\proj\\.ads",
        "C:\\Users\\user-a\\work\\proj\\.ads\\quarantine",
        "C:\\Users\\user-a\\work\\proj\\.ADS\\*",
        "C:\\Users\\user-a\\work\\proj\\.ads\\quarantine\\*",
    ] {
        denied_by(&win(Op::DeleteRecursive, &[target]), Rule::QuarantineItself);
    }
    // With quarantine off the folder is a folder like any other.
    let verdict = classify(
        &plan(
            Op::DeleteRecursive,
            WIN_ROOT,
            &["C:\\Users\\user-a\\work\\proj\\.ads"],
        ),
        &policy(WIN_HOME, "quarantine_enabled = false"),
    )
    .unwrap();
    assert_eq!(verdict.decision(), Decision::Allowed);
}

#[test]
fn deleting_from_quarantine_requires_approval_and_is_not_rewritten() {
    let inside = "C:\\Users\\user-a\\work\\proj\\.ads\\quarantine\\0123456789abcdef";
    let verdict = win(Op::DeleteRecursive, &[inside]);
    needs_approval_by(&verdict, Rule::QuarantinePurge);
    assert!(!verdict.is_quarantined());
    assert_eq!(verdict.plan().operation(), &Operation::DeleteRecursive);

    // Mixed with a common target, the whole plan stays a real delete that needs approval.
    let verdict = win(
        Op::Delete,
        &[inside, "C:\\Users\\user-a\\work\\proj\\build\\a.o"],
    );
    needs_approval_by(&verdict, Rule::QuarantinePurge);
    assert!(!verdict.is_quarantined());
}

#[test]
fn delete_is_rewritten_as_a_move_to_quarantine() {
    let targets = [
        "C:\\Users\\user-a\\work\\proj\\build",
        "C:\\Users\\user-a\\work\\proj\\tmp\\*.log",
    ];
    for op in [Op::Delete, Op::DeleteRecursive] {
        let asked = plan(op, WIN_ROOT, &targets);
        let verdict = classify(&asked, &policy(WIN_HOME, "")).unwrap();
        assert_eq!(verdict.decision(), Decision::Allowed);
        assert!(verdict.is_quarantined());

        let Operation::Move { destination } = verdict.plan().operation() else {
            panic!("not a move: {:?}", verdict.plan().operation());
        };
        let asked_hash = asked.hash();
        let folder = &asked_hash.as_str()["sha256:".len()..][..16];
        assert_eq!(
            destination.to_string(),
            format!("C:\\Users\\user-a\\work\\proj\\.ads\\quarantine\\{folder}")
        );
        assert!(destination.is_strictly_within(asked.work_root()));
        assert_eq!(verdict.plan().targets(), asked.targets());
        assert_eq!(verdict.plan().estimate(), asked.estimate());
        // The plan to approve and execute is the rewritten one.
        assert_ne!(verdict.plan().hash(), asked.hash());
        // And it passes the gate as it is: a move inside the work root.
        let again = classify(verdict.plan(), &policy(WIN_HOME, "")).unwrap();
        assert_eq!(again.decision(), Decision::Allowed);
        assert!(!again.is_quarantined());
    }
}

#[test]
fn rewrite_keeps_the_approval_requirement() {
    let mut request = request(
        Op::DeleteRecursive,
        POSIX_ROOT,
        &["/home/user-a/work/proj/node_modules"],
    );
    request.estimate = Some(Estimate {
        items: 40_000,
        bytes: 1 << 30,
    });
    let verdict = classify(
        &ActionPlan::normalize(&request).unwrap(),
        &policy(POSIX_HOME, ""),
    )
    .unwrap();
    needs_approval_by(&verdict, Rule::ItemLimitExceeded);
    assert!(verdict.has(Rule::ByteLimitExceeded));
    assert!(verdict.is_quarantined());
    assert!(matches!(verdict.plan().operation(), Operation::Move { .. }));
}

#[test]
fn quarantine_can_be_turned_off_or_moved_by_the_policy() {
    let asked = plan(
        Op::DeleteRecursive,
        POSIX_ROOT,
        &["/home/user-a/work/proj/build"],
    );
    let off = classify(&asked, &policy(POSIX_HOME, "quarantine_enabled = false")).unwrap();
    assert_eq!(off.decision(), Decision::Allowed);
    assert!(!off.is_quarantined());
    assert_eq!(off.plan(), &asked);

    let moved = classify(&asked, &policy(POSIX_HOME, "quarantine_dir = 'trash'")).unwrap();
    let Operation::Move { destination } = moved.plan().operation() else {
        panic!("not a move");
    };
    assert!(
        destination
            .to_string()
            .starts_with("/home/user-a/work/proj/trash/")
    );
}

#[test]
fn only_deletes_are_rewritten() {
    let target = ["/home/user-a/work/proj/build"];
    for op in [
        Op::Overwrite,
        Op::CleanUntracked,
        move_to("/home/user-a/work/proj/old"),
    ] {
        let asked = plan(op, POSIX_ROOT, &target);
        let verdict = classify(&asked, &policy(POSIX_HOME, "")).unwrap();
        assert!(!verdict.is_quarantined());
        assert_eq!(verdict.plan(), &asked);
    }
}

#[test]
fn a_declared_root_cannot_reclassify_another_quarantine() {
    use ads_core::gate::AbsPath;

    let outer = "/work";
    let inner = "/work/nested";
    let policy = policy(POSIX_HOME, "").with_work_roots(
        [outer, inner]
            .into_iter()
            .map(|root| AbsPath::parse(root).unwrap())
            .collect(),
    );
    for (root, target) in [
        (outer, "/work/nested/.ads/quarantine/batch"),
        (outer, "/work/nested"),
        ("/work/nested/.ads", "/work/nested/.ads/quarantine/batch"),
    ] {
        let verdict = classify(&plan(Op::DeleteRecursive, root, &[target]), &policy).unwrap();
        denied_by(&verdict, Rule::QuarantineOfOtherRoot);
        assert_eq!(verdict.has(Rule::WorkRootUnknown), root != outer);
    }
    let purge = classify(
        &plan(
            Op::DeleteRecursive,
            inner,
            &["/work/nested/.ads/quarantine/batch"],
        ),
        &policy,
    )
    .unwrap();
    needs_approval_by(&purge, Rule::QuarantinePurge);
}
