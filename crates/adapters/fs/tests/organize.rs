//! The organize plan applied to real temporary folders.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use ads_adapter_fs::organize::{ApplyFailure, MovedItem, Organizer, Outcome};
use ads_adapter_fs::{Mutation, Reason};
use ads_contracts::{CommonTimestampV1, CommonUlidV1, RecordOrganizePlanV1};
use ads_core::gate::GatePolicy;
use ads_core::organize::{self, Entry, EntryKind, OrganizePolicy, grant_consent, leave_dry_run};
use common::{Hook, Moment, Sandbox, folder_link, is_link, tree};

const PLAN_ID: &str = "01JD0000000000000000000001";
const CREATED_AT: &str = "2026-12-03T12:00:00Z";

fn gate(sandbox: &Sandbox) -> GatePolicy {
    sandbox.policy("")
}

fn plan_fence(gate: &GatePolicy) -> organize::Fence<'_> {
    organize::Fence {
        gate,
        cli_profiles: &[],
    }
}

/// The top-level entries of `path`, listed as the planner lists them: links not followed.
fn listing(path: &Path) -> Vec<Entry> {
    let mut entries: Vec<Entry> = fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = fs::symlink_metadata(entry.path()).unwrap();
            let kind = if is_link(&meta) {
                EntryKind::Symlink
            } else if meta.is_dir() {
                EntryKind::Directory
            } else if meta.is_file() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            Entry {
                name: entry.file_name().into_string().unwrap(),
                kind,
            }
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// The plan for what is in the chosen folder now, still a dry run.
fn drafted(sandbox: &Sandbox) -> RecordOrganizePlanV1 {
    let gate = gate(sandbox);
    organize::plan(
        &OrganizePolicy::recommended(),
        &plan_fence(&gate),
        &sandbox.work_root(),
        CommonUlidV1::new(PLAN_ID).unwrap(),
        CommonTimestampV1::new(CREATED_AT).unwrap(),
        &listing(&sandbox.path("work")),
    )
    .unwrap()
}

/// The plan for what is in the chosen folder now, out of the dry run, with `consented`
/// consented.
fn planned(sandbox: &Sandbox, consented: &[&str]) -> RecordOrganizePlanV1 {
    grant_consent(&leave_dry_run(drafted(sandbox)).unwrap(), consented).unwrap()
}

fn apply(sandbox: &Sandbox, plan: &RecordOrganizePlanV1) -> Result<Outcome, Box<ApplyFailure>> {
    let gate = gate(sandbox);
    let mut organizer = Organizer::new(&sandbox.path("work")).unwrap();
    organizer.apply(plan, &OrganizePolicy::recommended(), &plan_fence(&gate))
}

fn backup_rel(name: &str) -> String {
    format!(".ads-backup/{PLAN_ID}/{name}")
}

fn work_tree(sandbox: &Sandbox) -> BTreeMap<String, String> {
    tree(&sandbox.path("work"))
}

fn expected(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, what)| ((*name).to_owned(), (*what).to_owned()))
        .collect()
}

#[test]
fn a_dry_run_touches_nothing() {
    let sandbox = Sandbox::new("organize-dry-run");
    sandbox.file("work/a.jpg", "jpeg-a");
    sandbox.file("work/notes.txt", "text-n");
    let plan = drafted(&sandbox);
    assert!(plan.dry_run);
    let before = work_tree(&sandbox);
    let outcome = apply(&sandbox, &plan).unwrap();
    assert_eq!(outcome, Outcome::default());
    assert_eq!(work_tree(&sandbox), before);
    assert!(!sandbox.path("work/.ads-backup").exists());
}

#[test]
fn a_plan_without_consent_moves_nothing() {
    let sandbox = Sandbox::new("organize-no-consent");
    sandbox.file("work/a.jpg", "jpeg-a");
    let plan = leave_dry_run(drafted(&sandbox)).unwrap();
    let before = work_tree(&sandbox);
    let outcome = apply(&sandbox, &plan).unwrap();
    assert_eq!(outcome, Outcome::default());
    assert_eq!(work_tree(&sandbox), before);
    assert!(!sandbox.path("work/.ads-backup").exists());
}

#[test]
fn only_the_consented_items_move_and_each_one_is_backed_up() {
    let sandbox = Sandbox::new("organize-consent");
    sandbox.file("work/a.jpg", "jpeg-a");
    sandbox.file("work/notes.txt", "text-n");
    sandbox.file("work/data.bin", "bytes");
    let plan = planned(&sandbox, &["a.jpg", "notes.txt"]);
    let outcome = apply(&sandbox, &plan).unwrap();
    assert_eq!(
        outcome,
        Outcome {
            moved: vec![
                MovedItem {
                    source: "a.jpg".into(),
                    destination: "images/a.jpg".into(),
                    backup: backup_rel("a.jpg"),
                },
                MovedItem {
                    source: "notes.txt".into(),
                    destination: "documents/notes.txt".into(),
                    backup: backup_rel("notes.txt"),
                },
            ],
            failed: None,
            not_attempted: Vec::new(),
        }
    );
    let batch = format!(".ads-backup/{PLAN_ID}");
    assert_eq!(
        work_tree(&sandbox),
        expected(&[
            (".ads-backup", "dir"),
            (&batch, "dir"),
            (&format!("{batch}/a.jpg"), "file:jpeg-a"),
            (&format!("{batch}/notes.txt"), "file:text-n"),
            ("data.bin", "file:bytes"),
            ("documents", "dir"),
            ("documents/notes.txt", "file:text-n"),
            ("images", "dir"),
            ("images/a.jpg", "file:jpeg-a"),
        ])
    );
}

#[test]
fn an_existing_destination_refuses_before_any_change() {
    let sandbox = Sandbox::new("organize-taken");
    sandbox.file("work/a.jpg", "jpeg-a");
    sandbox.file("work/images/a.jpg", "already here");
    let plan = planned(&sandbox, &["a.jpg"]);
    let before = work_tree(&sandbox);
    let failure = apply(&sandbox, &plan).unwrap_err();
    assert_eq!(failure.stop.reason, Reason::DestinationTaken);
    assert_eq!(failure.outcome, Outcome::default());
    assert_eq!(work_tree(&sandbox), before);
}

#[test]
fn an_item_swapped_for_a_link_after_the_plan_refuses() {
    let sandbox = Sandbox::new("organize-swapped");
    sandbox.file("work/a.jpg", "jpeg-a");
    let plan = planned(&sandbox, &["a.jpg"]);
    fs::remove_file(sandbox.path("work/a.jpg")).unwrap();
    assert!(folder_link(&sandbox.path("work/a.jpg"), &sandbox.outside));
    let before = work_tree(&sandbox);
    let failure = apply(&sandbox, &plan).unwrap_err();
    assert_eq!(failure.stop.reason, Reason::Changed);
    assert_eq!(failure.outcome, Outcome::default());
    assert_eq!(work_tree(&sandbox), before);
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn an_entry_that_appeared_after_the_plan_refuses() {
    let sandbox = Sandbox::new("organize-new-entry");
    sandbox.file("work/a.jpg", "jpeg-a");
    let plan = planned(&sandbox, &["a.jpg"]);
    sandbox.file("work/extra.txt", "extra");
    let before = work_tree(&sandbox);
    let failure = apply(&sandbox, &plan).unwrap_err();
    assert_eq!(failure.stop.reason, Reason::Changed);
    assert_eq!(failure.outcome, Outcome::default());
    assert_eq!(work_tree(&sandbox), before);
    assert!(!sandbox.path("work/.ads-backup").exists());
}

#[test]
fn a_linked_category_folder_takes_the_moves_out_of_the_plan() {
    let sandbox = Sandbox::new("organize-linked-category");
    sandbox.file("work/a.jpg", "jpeg-a");
    assert!(folder_link(&sandbox.path("work/images"), &sandbox.outside));
    let plan = drafted(&sandbox);
    // The planner plans no move into a folder name taken by a link: `a.jpg` is skipped and
    // there is nothing to consent, so the run has nothing to touch.
    assert!(plan.moves.as_slice().is_empty());
    assert_eq!(plan.skipped.as_slice().len(), 2);
    let outcome = apply(&sandbox, &leave_dry_run(plan).unwrap()).unwrap();
    assert_eq!(outcome, Outcome::default());
    assert!(sandbox.sentinel_is_intact());
    assert_eq!(
        fs::read_to_string(sandbox.path("work/a.jpg")).unwrap(),
        "jpeg-a"
    );
}

#[test]
fn a_link_in_the_folder_is_left_where_it_is() {
    let sandbox = Sandbox::new("organize-link-kept");
    sandbox.file("work/a.jpg", "jpeg-a");
    assert!(folder_link(
        &sandbox.path("work/stuff.jpg"),
        &sandbox.outside
    ));
    let plan = planned(&sandbox, &["a.jpg"]);
    let outcome = apply(&sandbox, &plan).unwrap();
    assert_eq!(outcome.moved.len(), 1);
    assert_eq!(outcome.failed, None);
    let batch = format!(".ads-backup/{PLAN_ID}");
    assert_eq!(
        work_tree(&sandbox),
        expected(&[
            (".ads-backup", "dir"),
            (&batch, "dir"),
            (&format!("{batch}/a.jpg"), "file:jpeg-a"),
            ("images", "dir"),
            ("images/a.jpg", "file:jpeg-a"),
            ("stuff.jpg", "link"),
        ])
    );
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn a_move_that_fails_in_the_middle_reports_what_moved_and_what_did_not() {
    let sandbox = Sandbox::new("organize-midway");
    sandbox.file("work/a.jpg", "jpeg-a");
    sandbox.file("work/b.jpg", "jpeg-b");
    sandbox.file("work/notes.txt", "text-n");
    let plan = planned(&sandbox, &["a.jpg", "b.jpg", "notes.txt"]);
    let stop_at = fs::canonicalize(sandbox.path("work"))
        .unwrap()
        .join("images")
        .join("b.jpg");
    let gate = gate(&sandbox);
    let mut organizer = Organizer::new(&sandbox.path("work"))
        .unwrap()
        .with_probe(Box::new(Hook(move |moment, mutation: &Mutation| {
            match (moment, mutation) {
                (Moment::Before, Mutation::Rename { to, .. }) if *to == stop_at => {
                    Err(io::Error::other("the test stopped this move"))
                }
                _ => Ok(()),
            }
        })));
    let failure = organizer
        .apply(&plan, &OrganizePolicy::recommended(), &plan_fence(&gate))
        .unwrap_err();
    assert_eq!(failure.stop.reason, Reason::Io);
    assert_eq!(
        failure.outcome,
        Outcome {
            moved: vec![MovedItem {
                source: "a.jpg".into(),
                destination: "images/a.jpg".into(),
                backup: backup_rel("a.jpg"),
            }],
            failed: Some("b.jpg".to_owned()),
            not_attempted: vec!["notes.txt".to_owned()],
        }
    );
    // Nothing is lost: what moved is at its destination with its backup; what did not move
    // is where it was, and the backup of `b.jpg` was made before the move that failed.
    let batch = format!(".ads-backup/{PLAN_ID}");
    assert_eq!(
        work_tree(&sandbox),
        expected(&[
            (".ads-backup", "dir"),
            (&batch, "dir"),
            (&format!("{batch}/a.jpg"), "file:jpeg-a"),
            (&format!("{batch}/b.jpg"), "file:jpeg-b"),
            ("b.jpg", "file:jpeg-b"),
            ("images", "dir"),
            ("images/a.jpg", "file:jpeg-a"),
            ("notes.txt", "file:text-n"),
        ])
    );
}

#[test]
fn a_backup_copy_that_fails_leaves_the_item_where_it_was() {
    let sandbox = Sandbox::new("organize-copy-failed");
    sandbox.file("work/a.jpg", "jpeg-a");
    sandbox.file("work/b.jpg", "jpeg-b");
    let plan = planned(&sandbox, &["a.jpg", "b.jpg"]);
    let stop_at = fs::canonicalize(sandbox.path("work"))
        .unwrap()
        .join(".ads-backup")
        .join(PLAN_ID)
        .join("b.jpg");
    let gate = gate(&sandbox);
    let mut organizer = Organizer::new(&sandbox.path("work"))
        .unwrap()
        .with_probe(Box::new(Hook(move |moment, mutation: &Mutation| {
            match (moment, mutation) {
                (Moment::Before, Mutation::WriteFile(path)) if *path == stop_at => {
                    Err(io::Error::other("the test stopped this copy"))
                }
                _ => Ok(()),
            }
        })));
    let failure = organizer
        .apply(&plan, &OrganizePolicy::recommended(), &plan_fence(&gate))
        .unwrap_err();
    assert_eq!(failure.stop.reason, Reason::Io);
    assert_eq!(
        failure.outcome,
        Outcome {
            moved: vec![MovedItem {
                source: "a.jpg".into(),
                destination: "images/a.jpg".into(),
                backup: backup_rel("a.jpg"),
            }],
            failed: Some("b.jpg".to_owned()),
            not_attempted: Vec::new(),
        }
    );
    let batch = format!(".ads-backup/{PLAN_ID}");
    assert_eq!(
        work_tree(&sandbox),
        expected(&[
            (".ads-backup", "dir"),
            (&batch, "dir"),
            (&format!("{batch}/a.jpg"), "file:jpeg-a"),
            ("b.jpg", "file:jpeg-b"),
            ("images", "dir"),
            ("images/a.jpg", "file:jpeg-a"),
        ])
    );
}

#[test]
fn a_folder_that_is_not_the_root_of_the_plan_refuses() {
    let sandbox = Sandbox::new("organize-wrong-root");
    sandbox.file("work/a.jpg", "jpeg-a");
    let plan = planned(&sandbox, &["a.jpg"]);
    let gate = gate(&sandbox);
    let mut organizer = Organizer::new(&sandbox.fence).unwrap();
    let failure = organizer
        .apply(&plan, &OrganizePolicy::recommended(), &plan_fence(&gate))
        .unwrap_err();
    assert_eq!(failure.stop.reason, Reason::Changed);
    assert_eq!(failure.outcome, Outcome::default());
    assert!(sandbox.path("work/a.jpg").exists());
    assert!(!sandbox.path("work/.ads-backup").exists());
}

#[test]
fn a_second_run_of_the_same_plan_refuses() {
    let sandbox = Sandbox::new("organize-twice");
    sandbox.file("work/a.jpg", "jpeg-a");
    let plan = planned(&sandbox, &["a.jpg"]);
    let outcome = apply(&sandbox, &plan).unwrap();
    assert_eq!(outcome.moved.len(), 1);
    let after = work_tree(&sandbox);
    let failure = apply(&sandbox, &plan).unwrap_err();
    assert_eq!(failure.stop.reason, Reason::Changed);
    assert_eq!(failure.outcome, Outcome::default());
    assert_eq!(work_tree(&sandbox), after);
}
