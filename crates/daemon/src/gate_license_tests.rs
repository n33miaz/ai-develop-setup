//! The license has its own check: an approved start never runs without verified effects.

use super::super::*;
use ads_core::gate::{Actor, ActorKind, DataClass, HostFacts, ShortText, Timestamp, Ulid};
use std::num::NonZeroU64;

fn meta(seq: u64, n: u64) -> EventMeta {
    EventMeta {
        seq: NonZeroU64::new(seq).unwrap(),
        id: Ulid::new(format!("01J{n:023}")).unwrap(),
        ts: Timestamp::new("2030-01-02T03:04:05Z").unwrap(),
        actor: Actor {
            kind: ActorKind::Daemon,
            id: Id::new("daemon").unwrap(),
        },
        cause: None,
        data_class: DataClass::Internal,
    }
}

#[test]
fn an_approved_start_without_verified_effects_changes_nothing() {
    let identity = ads_private_dir::Identity::current().unwrap();
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
        .join(".test-tmp");
    fs::create_dir_all(&base).unwrap();
    let mut names = (0_u64..).map(|n| base.join(format!("license-{}-{n}", std::process::id())));
    let is_new = |root: &PathBuf| match ads_private_dir::create_dir(root, &identity) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        made => made.map(|()| true).unwrap(),
    };
    let root = names.find(is_new).unwrap();
    let text = root.to_str().unwrap();
    let root = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text));
    let fence = root.join("fence");
    let work = fence.join("work");
    let folder = work.join("folder");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("kept.txt"), "kept").unwrap();

    let home = fence.join("home");
    let work = AbsPath::parse(work.to_str().unwrap()).unwrap();
    let policy = GatePolicy::defaults(&HostFacts {
        user_home: home.to_str().unwrap(),
    })
    .unwrap()
    .with_work_roots(vec![work.clone()]);
    let product = crate::audit::test_product_log(&root, "", &crate::audit::TestVault::default());
    let mut guard = product.log().unwrap();
    let mut gate = JournalGate::new(&policy, &mut *guard).for_work_root(&work);

    let plan = ActionPlan::normalize(&PlanRequest {
        operation: OperationRequest::DeleteRecursive,
        work_root: work.to_string(),
        targets: vec![TargetRequest {
            path: folder.to_str().unwrap().to_owned(),
            repo_root: false,
        }],
        estimate: None,
    })
    .unwrap();
    let id = Id::new("license").unwrap();
    let planned = gate.plan(id.clone(), &plan, meta(1, 1)).unwrap();
    assert!(
        matches!(planned.state, State::Planned),
        "{:?}",
        planned.state
    );
    let approval_id = Id::new("appr-license").unwrap();
    gate.apply(
        &id,
        Command::RequestApproval {
            approval_id: approval_id.clone(),
            summary: ShortText::new("test").unwrap(),
            expires_at: Timestamp::new("2030-01-02T04:00:00Z").unwrap(),
        },
        meta(1, 2),
    )
    .unwrap();
    gate.apply(
        &id,
        Command::Grant {
            action_id: id.clone(),
            approval_id,
            plan_hash: planned.plan_hash.clone(),
            via: ads_core::gate::Via::LocalUi,
        },
        meta(2, 3),
    )
    .unwrap();
    let license = FileExecutionLicense {
        started: gate.authorize(&id, meta(2, 4)).unwrap(),
        evidence: ExecutionEvidence::WithoutApproval,
    };
    let mut executor = Executor::new_movable(&fence, policy.clone()).unwrap();

    let Err(failure) = license.run(&mut executor) else {
        panic!("the license ran without verified effects");
    };

    assert_eq!(failure.reason, Reason::EffectsChanged);
    assert!(folder.join("kept.txt").is_file());
}
