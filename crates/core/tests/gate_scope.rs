//! What a plan may reach: target spelling, work root, allowed roots and repository.

mod common;

use ads_core::gate::{
    ActionPlan, Decision, GatePolicy, HostFacts, OperationRequest as Op, PathError, PlanError,
    Rule, classify,
};
use common::{
    POSIX_HOME, POSIX_ROOT, WIN_HOME, WIN_ROOT, denied_by, move_to, plan, policy, posix, request,
    win,
};

#[test]
fn work_root_parent_written_with_dot_dot_is_refused() {
    for target in [
        "C:\\Users\\user-a\\work\\proj\\..",
        "C:/Users/user-a/work/proj/../",
        "C:\\Users\\user-a\\work\\proj\\src\\..\\..\\..",
    ] {
        let refused = ActionPlan::normalize(&request(Op::DeleteRecursive, WIN_ROOT, &[target]));
        assert_eq!(
            refused,
            Err(PlanError::Target {
                index: 0,
                error: PathError::ParentComponent
            }),
            "{target}"
        );
    }
    let refused = ActionPlan::normalize(&request(
        Op::DeleteRecursive,
        POSIX_ROOT,
        &["/home/user-a/work/proj/.."],
    ));
    assert!(matches!(refused, Err(PlanError::Target { index: 0, .. })));
    // A work root declared with `..` is refused as well.
    let refused = ActionPlan::normalize(&request(
        Op::Delete,
        "/home/user-a/work/proj/..",
        &["/home/user-a/work/x"],
    ));
    assert_eq!(
        refused,
        Err(PlanError::WorkRoot(PathError::ParentComponent))
    );
}

#[test]
fn work_root_parent_written_out_is_denied() {
    let verdict = win(Op::DeleteRecursive, &["C:\\Users\\user-a\\work"]);
    denied_by(&verdict, Rule::WorkRootItself);
    assert!(verdict.has(Rule::OutsideAllowedRoots));
    denied_by(
        &posix(Op::DeleteRecursive, &["/home/user-a/work"]),
        Rule::WorkRootItself,
    );
}

#[test]
fn target_with_unexpanded_variable_is_refused() {
    for target in [
        "$HOME/work/proj/build",
        "${HOME}/work/proj/build",
        "%USERPROFILE%\\work\\proj\\build",
        "C:\\Users\\%USERNAME%\\work\\proj\\build",
        "/home/$USER/work/proj/build",
        "/home/user-a/work/proj/$BUILD_DIR",
    ] {
        let refused = ActionPlan::normalize(&request(Op::DeleteRecursive, POSIX_ROOT, &[target]));
        assert_eq!(
            refused,
            Err(PlanError::Target {
                index: 0,
                error: PathError::UnexpandedVariable
            }),
            "{target}"
        );
    }
    for target in ["~", "~/work/proj/build", "/home/user-a/work/proj/~/x"] {
        let refused = ActionPlan::normalize(&request(Op::DeleteRecursive, POSIX_ROOT, &[target]));
        assert_eq!(
            refused,
            Err(PlanError::Target {
                index: 0,
                error: PathError::UnexpandedTilde
            }),
            "{target}"
        );
    }
}

#[test]
fn one_good_and_one_bad_target_denies_the_whole_plan() {
    let good = "C:\\Users\\user-a\\work\\proj\\build";
    assert_eq!(win(Op::Delete, &[good]).decision(), Decision::Allowed);

    // Bad for the rules: the plan is denied and nothing of it is rewritten or kept.
    for bad in [
        WIN_HOME,
        "C:\\",
        "C:\\Windows\\Temp\\x",
        "D:\\elsewhere\\x",
        "C:\\Users\\user-a\\Documents",
    ] {
        let verdict = win(Op::Delete, &[good, bad]);
        assert_eq!(verdict.decision(), Decision::Denied, "{bad}");
        assert!(!verdict.is_quarantined());
        let verdict = win(Op::Delete, &[bad, good]);
        assert_eq!(verdict.decision(), Decision::Denied, "{bad}");
    }

    // Bad for the normalization: there is no plan at all.
    for bad in ["build", "..\\proj2", "%TEMP%\\x", "\\\\server\\share\\x"] {
        let refused = ActionPlan::normalize(&request(Op::Delete, WIN_ROOT, &[good, bad]));
        assert!(
            matches!(refused, Err(PlanError::Target { index: 1, .. })),
            "{bad}"
        );
    }
}

#[test]
fn work_root_itself_is_denied() {
    for target in [
        WIN_ROOT,
        "c:\\users\\user-a\\WORK\\PROJ\\",
        "C:\\Users\\user-a\\work\\proj\\*",
        "C:\\Users\\user-a\\work\\proj\\*.*",
    ] {
        for op in [
            Op::Delete,
            Op::DeleteRecursive,
            Op::CleanUntracked,
            Op::Overwrite,
        ] {
            denied_by(&win(op, &[target]), Rule::WorkRootItself);
        }
    }
    denied_by(
        &posix(Op::DeleteRecursive, &[POSIX_ROOT]),
        Rule::WorkRootItself,
    );
    denied_by(
        &posix(Op::DeleteRecursive, &["/home/user-a/work/proj/*"]),
        Rule::WorkRootItself,
    );
}

#[test]
fn target_outside_the_allowed_roots_is_denied() {
    for target in [
        "D:\\elsewhere\\x",
        "C:\\Users\\user-a\\work\\proj2\\build",
        "C:\\Users\\user-a\\work\\other",
        "C:\\Users\\user-a\\Documents\\x",
        "C:\\data",
        "/home/user-a/work/proj/build",
    ] {
        for op in [
            Op::Delete,
            Op::DeleteRecursive,
            Op::Overwrite,
            Op::CleanUntracked,
        ] {
            denied_by(&win(op, &[target]), Rule::OutsideAllowedRoots);
        }
    }
    // POSIX compares case: another spelling is another folder, and it is outside.
    denied_by(
        &posix(Op::Delete, &["/home/user-a/work/PROJ/build"]),
        Rule::OutsideAllowedRoots,
    );
}

#[test]
fn allowed_root_itself_is_denied() {
    let policy = policy(WIN_HOME, "allowed_roots = ['D:\\cache']");
    let verdict = classify(
        &plan(Op::DeleteRecursive, WIN_ROOT, &["D:\\cache"]),
        &policy,
    )
    .unwrap();
    denied_by(&verdict, Rule::OutsideAllowedRoots);
    let verdict = classify(
        &plan(Op::DeleteRecursive, WIN_ROOT, &["D:\\cache\\*"]),
        &policy,
    )
    .unwrap();
    denied_by(&verdict, Rule::OutsideAllowedRoots);
}

#[test]
fn repository_root_is_denied() {
    let mut request = request(
        Op::CleanUntracked,
        WIN_ROOT,
        &["C:\\Users\\user-a\\work\\proj\\vendor\\lib"],
    );
    let policy = policy(WIN_HOME, "");
    let verdict = classify(&ActionPlan::normalize(&request).unwrap(), &policy).unwrap();
    assert_eq!(verdict.decision(), Decision::Allowed);

    request.targets[0].repo_root = true;
    for op in [
        Op::CleanUntracked,
        Op::DeleteRecursive,
        Op::Delete,
        Op::Overwrite,
    ] {
        request.operation = op;
        let verdict = classify(&ActionPlan::normalize(&request).unwrap(), &policy).unwrap();
        denied_by(&verdict, Rule::RepositoryRoot);
    }
}

#[test]
fn unconfigured_work_roots_are_denied() {
    let plan = plan(Op::Overwrite, POSIX_ROOT, &["/home/user-a/work/proj/file"]);
    let policy = GatePolicy::defaults(&HostFacts {
        user_home: POSIX_HOME,
    })
    .unwrap();
    for policy in [policy.clone(), policy.with_work_roots(Vec::new())] {
        denied_by(&classify(&plan, &policy).unwrap(), Rule::WorkRootUnknown);
    }
}

#[test]
fn repository_metadata_is_protected_as_target_and_destination() {
    denied_by(
        &posix(Op::Delete, &["/home/user-a/work/proj/.GIT/config"]),
        Rule::RepositoryMetadata,
    );
    denied_by(
        &posix(
            move_to("/home/user-a/work/proj/.git/objects"),
            &["/home/user-a/work/proj/file"],
        ),
        Rule::RepositoryMetadata,
    );
}
