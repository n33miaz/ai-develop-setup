//! Only what was approved goes: substituted or added entries, and a permit used twice.
//! Always inside the folder of the test (see `common`).

mod common;
mod review_support;

use common::shared::Cell;
use std::fs;
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::Arc;

use ads_adapter_fs::{Mutation, Reason, Stage, Status};

use common::{MemoryJournal, Sandbox, meta, through_gate, tree};
#[cfg(windows)]
use review_support::QUARANTINE_OFF;
use review_support::{Moment, delete, execute, hook};

// ---- only what was approved --------------------------------------------------------------------

/// The approved file gives its name to another file after the survey: same name, same kind,
/// another object.
#[test]
fn another_file_under_the_approved_name_is_not_touched() {
    for &overrides in common::DELETE_POLICIES {
        let sandbox = Sandbox::new("substituted");
        sandbox.file("work/a/report.txt", "approved");
        let flow = through_gate(
            &sandbox.policy(overrides),
            delete(&sandbox, "act-1", &["work/a/report.txt"]),
        );
        let done = Arc::new(Cell::new(false));
        let mut executor = hook(sandbox.executor(overrides), {
            let done = done.clone();
            let name = sandbox.path("work/a/report.txt");
            let aside = sandbox.path("work/a/kept.txt");
            move |moment, mutation| {
                let first = matches!(
                    mutation,
                    Mutation::Rename { .. } | Mutation::Remove(_) | Mutation::RemoveTree(_)
                );
                if moment == Moment::Before && first && !done.replace(true) {
                    fs::rename(&name, &aside)?;
                    fs::write(&name, "another")?;
                }
                Ok(())
            }
        });
        let failure = execute(&mut executor, flow).unwrap_err();
        assert!(done.get());
        assert_eq!(failure.reason, Reason::Changed, "{overrides}: {failure}");
        assert!(matches!(
            failure.report.steps[0].status,
            Status::Failed { .. }
        ));
        assert!(failure.report.steps.iter().all(|step| step.held.is_none()));
        assert_eq!(
            fs::read_to_string(sandbox.path("work/a/report.txt")).unwrap(),
            "another"
        );
        assert_eq!(
            fs::read_to_string(sandbox.path("work/a/kept.txt")).unwrap(),
            "approved"
        );
    }
}

/// Files and a `.git` are put into the approved folder after the survey. The approval was
/// given for what was there: nothing is deleted on top of it, and nothing new goes along.
#[test]
fn entries_added_after_the_survey_are_not_deleted_nor_moved() {
    for &overrides in common::DELETE_POLICIES {
        let sandbox = Sandbox::new("added");
        sandbox.file("work/tree/a.txt", "a");
        sandbox.file("work/tree/sub/b.txt", "b");
        let flow = through_gate(
            &sandbox.policy(overrides),
            delete(&sandbox, "act-1", &["work/tree"]),
        );
        let done = Arc::new(Cell::new(false));
        let mut executor = hook(sandbox.executor(overrides), {
            let done = done.clone();
            let folder = sandbox.path("work/tree");
            move |moment, mutation| {
                let first = matches!(mutation, Mutation::Rename { .. } | Mutation::RemoveTree(_));
                if moment == Moment::Before && first && !done.replace(true) {
                    for n in 0..20 {
                        fs::write(folder.join(format!("new-{n}.txt")), "new")?;
                    }
                    fs::write(folder.join("sub").join("late.txt"), "late")?;
                    fs::create_dir(folder.join(".git"))?;
                    fs::write(folder.join(".git").join("HEAD"), "ref: refs/heads/main")?;
                }
                Ok(())
            }
        });
        let failure = execute(&mut executor, flow).unwrap_err();
        assert!(done.get());
        assert_eq!(failure.reason, Reason::Changed, "{overrides}: {failure}");
        assert!(matches!(
            failure.report.steps[0].status,
            Status::Failed { .. }
        ));
        // Everything is where it was: the approved entries and the new ones.
        let left = tree(&sandbox.path("work/tree"));
        assert_eq!(left.len(), 3 + 20 + 1 + 2, "{left:?}");
        assert_eq!(left.get("a.txt").unwrap(), "file:a");
        assert_eq!(left.get("sub/b.txt").unwrap(), "file:b");
        assert_eq!(left.get("sub/late.txt").unwrap(), "file:late");
    }
}

/// An entry put deep into the tree while the delete is already running: the folder it is in
/// stays, with the new entry, and the delete stops there.
#[test]
#[cfg(windows)]
fn an_entry_added_while_a_tree_is_being_deleted_survives() {
    let sandbox = Sandbox::new("addedlate");
    sandbox.file("work/tree/a/one.txt", "1");
    sandbox.file("work/tree/z/two.txt", "2");
    let flow = through_gate(
        &sandbox.policy(QUARANTINE_OFF),
        delete(&sandbox, "act-1", &["work/tree"]),
    );
    let done = Arc::new(Cell::new(false));
    let mut executor = hook(sandbox.executor(QUARANTINE_OFF), {
        let done = done.clone();
        move |moment, mutation| {
            // The first removal is `<holding>/a/one.txt`: the tree is being emptied there.
            if let (Moment::Opened, Mutation::Remove(first)) = (moment, mutation)
                && !done.replace(true)
            {
                let tree = first.parent().unwrap().parent().unwrap();
                fs::write(tree.join("z").join("late.txt"), "late")?;
            }
            Ok(())
        }
    });
    let failure = execute(&mut executor, flow).unwrap_err();
    assert!(done.get());
    assert_eq!(failure.reason, Reason::Changed, "{failure}");
    assert!(matches!(
        failure.report.steps[0].status,
        Status::Held { removed: 2, .. }
    ));
    let held = PathBuf::from(failure.report.steps[0].held.as_ref().unwrap());
    assert_eq!(
        fs::read_to_string(held.join("z").join("late.txt")).unwrap(),
        "late"
    );
    assert_eq!(
        fs::read_to_string(held.join("z").join("two.txt")).unwrap(),
        "2"
    );
}

// ---- one permit, one execution -----------------------------------------------------------------

/// The caller puts the path back
/// and comes again with a permit of the same action and a journal that never saw it.
#[test]
fn a_second_permit_of_an_action_is_refused_even_with_another_journal() {
    let sandbox = Sandbox::new("reuse");
    let policy = sandbox.policy(common::DELETE_POLICY);
    let mut executor = sandbox.executor(common::DELETE_POLICY);
    sandbox.file("work/a/data.txt", "first");
    sandbox.file("work/keep.txt", "kept");
    let flow = through_gate(&policy, delete(&sandbox, "act-1", &["work/a"]));
    let done = executor
        .execute(flow.permit, &flow.started, &mut MemoryJournal::new())
        .unwrap();
    assert!(!sandbox.path("work/a").exists());
    // What comes back holds no permit to run again: it can only close an action, and the
    // action of another permit refuses it and gives nothing back.
    let other = through_gate(&policy, delete(&sandbox, "act-9", &["work/keep.txt"]));
    let stray = execute(&mut executor, other).unwrap();
    let refused = stray
        .close(flow.action, meta("2026-11-15T12:00:09Z", 3))
        .unwrap_err();
    let (action, event, report) = done
        .close(refused.action, meta("2026-11-15T12:00:09Z", 3))
        .unwrap();
    assert!(matches!(event, ads_core::gate::Event::ActionExecuted(_)));
    assert!(action.state().is_terminal());
    assert_eq!(report.steps[0].status, Status::Done);

    sandbox.file("work/a/data.txt", "second");
    let before = tree(&sandbox.root);
    let again = through_gate(&policy, delete(&sandbox, "act-1", &["work/a"]));
    let mut other_journal = MemoryJournal::new();
    let failure = executor
        .execute(again.permit, &again.started, &mut other_journal)
        .unwrap_err();
    assert_eq!(failure.reason, Reason::PermitReused);
    assert_eq!(failure.stage, Stage::Checks);
    // The other journal was not even asked, and nothing was touched.
    assert!(other_journal.events().is_empty());
    assert_eq!(tree(&sandbox.root), before);

    // Another action is not affected.
    let flow = through_gate(&policy, delete(&sandbox, "act-2", &["work/a"]));
    execute(&mut executor, flow).unwrap();
    assert!(!sandbox.path("work/a").exists());
}
