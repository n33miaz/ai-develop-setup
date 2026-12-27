//! What refuses before any change: repositories, planning limits, a forged work root.
//! Always inside the folder of the test (see `common`).

mod common;
mod review_support;

use ads_adapter_fs::{Executor, Reason, Stage};
use ads_core::gate::{
    AbsPath, ActionPlan, Decision, OperationRequest, PlanRequest, Rule, TargetRequest, classify,
};

use common::{Request, Sandbox, estimate, through_gate, tree};
use review_support::{QUARANTINE_OFF, delete, execute};

#[test]
fn a_repository_deeper_in_the_target_refuses() {
    let sandbox = Sandbox::new("nestedrepo");
    sandbox.file("work/pack/project/.git/HEAD", "ref: refs/heads/main");
    sandbox.file("work/pack/project/src/main.rs", "fn main() {}");
    // A worktree, deeper, has `.git` as a file.
    sandbox.file("work/other/a/b/tree/.git", "gitdir: elsewhere");
    // On a file system that ignores case this is a repository too.
    sandbox.file("work/upper/project/.GIT/HEAD", "ref: refs/heads/main");
    sandbox.file("work/plain/a/b/file.txt", "x");
    for (at, target) in ["work/pack", "work/other", "work/upper"]
        .into_iter()
        .enumerate()
    {
        for (n, overrides) in ["", QUARANTINE_OFF].into_iter().enumerate() {
            let action_id = [["act-a", "act-b"], ["act-c", "act-d"], ["act-f", "act-g"]][at][n];
            let flow = through_gate(
                &sandbox.policy(overrides),
                delete(&sandbox, action_id, &[target]),
            );
            let before = tree(&sandbox.root);
            let mut executor = sandbox.executor(overrides);
            assert_eq!(
                executor.rehearse(&flow.permit).unwrap_err().reason,
                Reason::FactsContradictPlan
            );
            let failure = execute(&mut executor, flow).unwrap_err();
            assert_eq!(failure.reason, Reason::FactsContradictPlan, "{target}");
            assert!(failure.detail.contains("repository_root"), "{failure:?}");
            assert_eq!(failure.stage, Stage::Checks);
            assert!(failure.report.untouched());
            assert_eq!(tree(&sandbox.root), before);
        }
    }
    // The fact is told to whoever measures, and a tree without a repository still goes.
    let path = |rel: &str| ads_core::gate::AbsPath::parse(&sandbox.text(rel)).unwrap();
    let executor = sandbox.executor("");
    let facts = executor.measure(&path("work"), &path("work/pack")).unwrap();
    assert!(facts.nested_repo && !facts.repo_root);
    let facts = executor
        .measure(&path("work"), &path("work/plain"))
        .unwrap();
    assert!(!facts.nested_repo && !facts.repo_root);
    let flow = through_gate(
        &sandbox.policy(""),
        delete(&sandbox, "act-e", &["work/plain"]),
    );
    execute(&mut sandbox.executor(""), flow).unwrap();
}

#[test]
fn repository_facts_can_exhaust_classification_before_any_mutation() {
    let sandbox = Sandbox::new("repo-budget");
    sandbox.file("work/pack/project/.git/HEAD", "fixture");
    sandbox.file("work/pack/plain.txt", "unchanged");
    let destination = sandbox.text("work/out");
    let target = sandbox.text("work/pack");
    let target_depth = AbsPath::parse(&target).unwrap().depth();
    // Fund the declared move of "pack", with up to two extra bytes for a Windows drive prefix.
    let budget = 2 + target_depth + destination.len() + 1 + "pack".len();
    let overrides = format!("quarantine_enabled = false\nclassification_match_steps = {budget}");
    let flow = through_gate(
        &sandbox.policy(&overrides),
        Request {
            action_id: "act-repo-budget",
            operation: OperationRequest::Move { destination },
            work_root: sandbox.work_root(),
            targets: vec![target],
            estimate: estimate(50, 4096),
        },
    );
    let before = tree(&sandbox.root);
    let mut executor = sandbox.executor(&overrides);
    let rehearsal = executor.rehearse(&flow.permit).unwrap_err();
    let failure = execute(&mut executor, flow).unwrap_err();

    assert_eq!(rehearsal.reason, Reason::FactsClassificationBudget);
    assert_eq!(failure.reason, rehearsal.reason);
    assert_eq!(failure.stage, Stage::Checks);
    assert!(failure.report.untouched());
    assert_eq!(tree(&sandbox.root), before);
}

#[test]
fn wildcard_observation_protects_metadata_and_child_repositories() {
    let sandbox = Sandbox::new("wildcard-repository");
    sandbox.file("work/pack/.git/HEAD", "fixture");
    sandbox.file("work/pack/project/.git", "gitdir: elsewhere");
    let policy = sandbox.policy("");
    let executor = sandbox.executor("");
    let target = sandbox.text("work/pack/*");
    let plan = ActionPlan::normalize(&PlanRequest {
        operation: OperationRequest::DeleteRecursive,
        targets: vec![TargetRequest {
            path: target.clone(),
            repo_root: false,
        }],
        work_root: sandbox.work_root(),
        estimate: estimate(50, 4096),
    })
    .unwrap();
    let observed = executor.observe_plan(&plan).unwrap();
    let verdict = classify(&observed, &policy).unwrap();
    assert_eq!(verdict.decision(), Decision::Denied);
    assert!(verdict.has(Rule::RepositoryMetadata));
    assert!(verdict.has(Rule::RepositoryRoot));
    assert!(observed.targets().iter().any(|target| {
        target.is_repo_root() && target.path().to_string() == sandbox.text("work/pack/project")
    }));

    let flow = through_gate(&policy, delete(&sandbox, "act-wildcard", &["work/pack/*"]));
    let failure = executor.rehearse(&flow.permit).unwrap_err();
    assert_eq!(failure.reason, Reason::FactsContradictPlan);
    assert!(
        failure.detail.contains("repository_metadata"),
        "{failure:?}"
    );
    assert!(failure.report.untouched());
}

#[test]
fn planning_caps_entries_across_targets_and_limits_tree_depth() {
    let sandbox = Sandbox::new("plan-budget");
    for i in 0..12 {
        sandbox.file(&format!("work/a/{i}.txt"), "a");
        sandbox.file(&format!("work/b/{i}.txt"), "b");
    }
    sandbox.dir("work/deep/child/grandchild");
    let plan = |targets: &[&str]| {
        ActionPlan::normalize(&PlanRequest {
            operation: OperationRequest::DeleteRecursive,
            targets: targets
                .iter()
                .map(|path| TargetRequest {
                    path: sandbox.text(path),
                    repo_root: false,
                })
                .collect(),
            work_root: sandbox.work_root(),
            estimate: None,
        })
        .unwrap()
    };
    let executor = sandbox
        .executor("")
        .with_limits(common::limits("max_plan_entries = 24\nmax_depth = 2"));
    assert!(executor.observe_plan(&plan(&["work/a"])).is_ok());
    assert_eq!(
        executor
            .observe_plan(&plan(&["work/a", "work/b"]))
            .unwrap_err()
            .reason,
        Reason::PlanEntryLimit
    );
    assert_eq!(
        executor
            .observe_plan(&plan(&["work/a/*.log", "work/b/*.log"]))
            .unwrap_err()
            .reason,
        Reason::PlanEntryLimit
    );
    assert_eq!(
        executor
            .observe_plan(&plan(&["work/deep"]))
            .unwrap_err()
            .reason,
        Reason::TooDeep
    );
}

#[test]
fn executor_refuses_a_permit_with_a_forged_work_root() {
    let sandbox = Sandbox::new("foreign-quarantine");
    sandbox.file("work/.ads/quarantine/batch/file", "fixture");
    let expected_root = AbsPath::parse(&sandbox.work_root()).unwrap();
    let policy = sandbox.policy("").with_work_roots(vec![expected_root]);
    let executor = Executor::new(&sandbox.fence, policy).unwrap();
    let mut request = delete(&sandbox, "act-forged", &["work/.ads/quarantine/batch/file"]);
    request.work_root = sandbox.text("work/.ads");
    let declaring = sandbox
        .policy("")
        .with_work_roots(vec![AbsPath::parse(&request.work_root).unwrap()]);
    let flow = through_gate(&declaring, request);
    let unbound = common::policy_for(&sandbox.text("fake-home"), "");
    let failure = Executor::new(&sandbox.fence, unbound)
        .unwrap()
        .rehearse(&flow.permit)
        .unwrap_err();
    assert_eq!(failure.reason, Reason::PolicyDenies);
    assert!(failure.detail.contains("work_root_unknown"), "{failure:?}");
    assert!(failure.report.untouched());

    let failure = executor.rehearse(&flow.permit).unwrap_err();
    assert_eq!(failure.reason, Reason::PolicyDenies);
    assert!(failure.detail.contains("work_root_unknown"), "{failure:?}");
    assert!(
        failure.detail.contains("quarantine_of_other_root"),
        "{failure:?}"
    );
    assert!(failure.report.untouched());
}
