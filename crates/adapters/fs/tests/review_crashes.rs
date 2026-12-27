//! A stop at every step, and failures that are reported as they are.
//! Always inside the folder of the test (see `common`).

mod common;
mod review_support;

use common::shared::Cell;
use std::path::Path;
use std::sync::Arc;
use std::{fs, io};

use ads_adapter_fs::{
    Executor, ITEMS_DIR, Laid, MANIFEST_NAME, Manifest, Mutation, Reason, Scaffold, Stage, Status,
};

use common::{SEPARATOR, Sandbox, through_gate, tree};
use review_support::{Moment, batch_of, delete, execute, hook, restore, work_tree};

// ---- a stop at every step ----------------------------------------------------------------------

/// Counts every call of the probe and fails the `nth`: the execution stops there, as if the
/// process had died.
fn dying_at(executor: Executor, nth: u32) -> Executor {
    let mut seen = 0;
    hook(executor, move |_, _| {
        seen += 1;
        if seen == nth {
            return Err(io::Error::other("the process dies here"));
        }
        Ok(())
    })
}

/// Whatever is in the batch comes back, by a new executor, as after a restart.
fn recover(sandbox: &Sandbox, batch: &str, batch_text: &str, action_id: &'static str) {
    let manifest = sandbox.path(&format!("{batch}/{MANIFEST_NAME}"));
    let items = sandbox.path(&format!("{batch}/{ITEMS_DIR}"));
    let stored = if items.is_dir() {
        fs::read_dir(&items).unwrap().count()
    } else {
        0
    };
    let readable = fs::read(&manifest)
        .ok()
        .is_some_and(|bytes| serde_json::from_slice::<Manifest>(&bytes).is_ok());
    if !readable {
        // No manifest yet: the order guarantees nothing was moved.
        assert_eq!(stored, 0, "items without a manifest");
        return;
    }
    if !sandbox.path(batch).is_dir() {
        return;
    }
    let flow = through_gate(&sandbox.policy(""), restore(sandbox, action_id, batch_text));
    match execute(&mut sandbox.executor(""), flow) {
        Ok(done) => assert!(
            done.report
                .steps
                .iter()
                .all(|step| matches!(step.status, Status::Done | Status::Absent))
        ),
        // Only the folders made on the way are left in the batch: no item.
        Err(failure) => assert_eq!(failure.reason, Reason::NothingToRestore, "{failure}"),
    }
}

#[test]
fn a_stop_at_any_step_of_a_quarantine_loses_nothing_and_is_told_as_it_is() {
    let mut stages = Vec::new();
    for nth in 1.. {
        let sandbox = Sandbox::new("crash-quarantine");
        sandbox.file("work/a/build/out.txt", "a");
        sandbox.file("work/a/build/deep/x.txt", "deep");
        sandbox.file("work/b/notes.txt", "b");
        sandbox.file("work/keep.txt", "kept");
        let before_work = work_tree(&sandbox);
        let before_all = tree(&sandbox.root);
        let flow = through_gate(
            &sandbox.policy(""),
            delete(&sandbox, "act-1", &["work/a/build", "work/b/notes.txt"]),
        );
        let (batch, batch_text) = batch_of(&sandbox, &flow, "act-1");
        let mut executor = dying_at(sandbox.executor(""), nth);
        let failure = match execute(&mut executor, flow) {
            Ok(done) => {
                assert!(done.report.not_done().next().is_none());
                assert!(nth > 12, "the plan has more steps than {nth}");
                break;
            }
            Err(failure) => failure,
        };
        stages.push(failure.stage);

        // The report tells "nothing was changed" from "stopped while laying the batch".
        let changed = tree(&sandbox.root) != before_all;
        assert_eq!(failure.report.untouched(), !changed, "{nth}: {failure}");
        assert_ne!(failure.stage, Stage::Checks, "{nth}");
        if failure.stage == Stage::Staging {
            assert!(
                failure
                    .report
                    .steps
                    .iter()
                    .all(|step| step.status == Status::Pending)
            );
            assert_eq!(work_tree(&sandbox), before_work, "{nth}");
        }

        // Each target is whole in exactly one place: where it was, or in the batch.
        for target in ["a/build", "b/notes.txt"] {
            let at_home = sandbox.path(&format!("work/{target}")).exists();
            let stored = sandbox
                .path(&format!("{batch}/{ITEMS_DIR}/{target}"))
                .exists();
            assert!(at_home != stored, "{nth}: {target}: {at_home} {stored}");
        }

        // A step counts as done only with the folders involved confirmed.
        for step in &failure.report.steps {
            if step.status == Status::Done {
                let rel = step.target.strip_prefix(&sandbox.fence_text).unwrap();
                let rel = rel.trim_start_matches(SEPARATOR).replace(SEPARATOR, "/");
                assert!(!sandbox.path(&rel).exists(), "{nth}: {rel}");
            }
        }

        // The same action is never run again, not even by an executor and a journal that
        // forgot it: its folder is taken (or its targets are no longer where they were).
        if sandbox.path(&batch).is_dir() {
            let stopped = tree(&sandbox.root);
            let again = through_gate(
                &sandbox.policy(""),
                delete(&sandbox, "act-1", &["work/a/build", "work/b/notes.txt"]),
            );
            let refused = execute(&mut sandbox.executor(""), again).unwrap_err();
            assert!(
                matches!(refused.reason, Reason::DestinationTaken | Reason::Missing),
                "{nth}: {refused}"
            );
            assert_eq!(tree(&sandbox.root), stopped, "{nth}");
        }

        recover(&sandbox, &batch, &batch_text, "act-2");
        assert_eq!(work_tree(&sandbox), before_work, "{nth}: {failure}");
    }
    assert!(stages.contains(&Stage::Staging) && stages.contains(&Stage::Steps));
}

#[test]
fn a_stop_at_any_step_of_a_restore_loses_nothing() {
    for nth in 1.. {
        let sandbox = Sandbox::new("crash-restore");
        sandbox.file("work/a/b/notes.txt", "notes");
        sandbox.file("work/c/build/out.txt", "out");
        let before_work = work_tree(&sandbox);
        let policy = sandbox.policy("");
        let flow = through_gate(
            &policy,
            delete(&sandbox, "act-1", &["work/a", "work/c/build"]),
        );
        let (batch, batch_text) = batch_of(&sandbox, &flow, "act-1");
        execute(&mut sandbox.executor(""), flow).unwrap();

        let flow = through_gate(&policy, restore(&sandbox, "act-2", &batch_text));
        let mut executor = dying_at(sandbox.executor(""), nth);
        let failure = match execute(&mut executor, flow) {
            Ok(_) => {
                assert_eq!(work_tree(&sandbox), before_work);
                assert!(nth > 4);
                break;
            }
            Err(failure) => failure,
        };
        assert_eq!(failure.stage, Stage::Steps, "{nth}");
        for target in ["a", "c/build"] {
            let at_home = sandbox.path(&format!("work/{target}")).exists();
            let stored = sandbox
                .path(&format!("{batch}/{ITEMS_DIR}/{target}"))
                .exists();
            assert!(at_home != stored, "{nth}: {target}");
        }
        // A second restore finds what is left and finishes.
        recover(&sandbox, &batch, &batch_text, "act-3");
        assert_eq!(work_tree(&sandbox), before_work, "{nth}: {failure}");
    }
}

#[test]
fn a_failure_while_laying_the_batch_is_reported_with_what_was_made() {
    let sandbox = Sandbox::new("staging");
    sandbox.file("work/build/out.txt", "text");
    let flow = through_gate(
        &sandbox.policy(""),
        delete(&sandbox, "act-1", &["work/build"]),
    );
    let (batch, batch_text) = batch_of(&sandbox, &flow, "act-1");

    // The rehearsal lists what would be laid, all of it pending.
    let rehearsed = sandbox.executor("").rehearse(&flow.permit).unwrap();
    assert!(rehearsed.untouched());
    assert!(
        rehearsed
            .staging
            .iter()
            .all(|staged| staged.status == Laid::Pending)
    );
    assert_eq!(rehearsed.staging.last().unwrap().what, Scaffold::Manifest);

    let mut executor = hook(sandbox.executor(""), |moment, mutation| {
        if moment == Moment::Opened && matches!(mutation, Mutation::WriteFile(_)) {
            return Err(io::Error::other("the disk is full"));
        }
        Ok(())
    });
    let failure = execute(&mut executor, flow).unwrap_err();
    assert_eq!(failure.stage, Stage::Staging);
    assert!(!failure.report.untouched());
    assert_eq!(failure.report.steps[0].status, Status::Pending);
    let (manifest, folders) = failure.report.staging.split_last().unwrap();
    assert_eq!(manifest.what, Scaffold::Manifest);
    assert!(matches!(manifest.status, Laid::Failed { .. }));
    assert!(
        folders
            .iter()
            .all(|staged| staged.what == Scaffold::Folder && staged.status == Laid::Made)
    );
    // Exactly the folders the report lists are on disk, and the target did not move.
    for staged in folders {
        assert!(Path::new(&staged.path).is_dir(), "{}", staged.path);
    }
    assert!(sandbox.path(&batch).is_dir());
    assert!(!sandbox.path(&format!("{batch}/{MANIFEST_NAME}")).exists());
    assert!(sandbox.path("work/build/out.txt").exists());

    // What a new execution finds: the folder of that action is taken and holds nothing to
    // restore; another action does the job in its own folder.
    let flow = through_gate(&sandbox.policy(""), restore(&sandbox, "act-2", &batch_text));
    let refused = execute(&mut sandbox.executor(""), flow).unwrap_err();
    assert_eq!(refused.reason, Reason::ManifestInvalid);
    let flow = through_gate(
        &sandbox.policy(""),
        delete(&sandbox, "act-3", &["work/build"]),
    );
    let done = execute(&mut sandbox.executor(""), flow).unwrap();
    assert!(
        done.report
            .staging
            .iter()
            .all(|staged| staged.status == Laid::Made)
    );
    assert!(!sandbox.path("work/build").exists());
}

#[test]
fn a_move_that_the_system_does_not_confirm_is_not_reported_as_done() {
    let sandbox = Sandbox::new("unconfirmed");
    sandbox.file("work/build/out.txt", "text");
    let flow = through_gate(
        &sandbox.policy(""),
        delete(&sandbox, "act-1", &["work/build"]),
    );
    let (batch, _) = batch_of(&sandbox, &flow, "act-1");
    let moved = Arc::new(Cell::new(false));
    let mut executor = hook(sandbox.executor(""), {
        let moved = moved.clone();
        move |moment, mutation| match mutation {
            Mutation::Rename { .. } if moment == Moment::Opened => {
                moved.set(true);
                Ok(())
            }
            Mutation::Sync(_) if moved.get() => Err(io::Error::other("the flush failed")),
            _ => Ok(()),
        }
    });
    let failure = execute(&mut executor, flow).unwrap_err();
    assert_eq!(failure.reason, Reason::Unconfirmed);
    assert!(matches!(
        failure.report.steps[0].status,
        Status::Unconfirmed { .. }
    ));
    assert_eq!(failure.report.done().count(), 0);
    assert!(!failure.report.untouched());
    assert!(
        sandbox
            .path(&format!("{batch}/{ITEMS_DIR}/build/out.txt"))
            .exists()
    );
}
