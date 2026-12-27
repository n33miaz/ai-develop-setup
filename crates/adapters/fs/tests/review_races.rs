//! A swap after the last check, and a destination that appears at the last instant.
//! Always inside the folder of the test (see `common`).

mod common;
mod review_support;

use common::shared::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ads_adapter_fs::{ITEMS_DIR, Mutation, Reason, Status};

use common::{SEPARATOR, Sandbox, through_gate, tree};
#[cfg(windows)]
use review_support::QUARANTINE_OFF;
use review_support::{Moment, batch_of, delete, execute, hook, restore};

fn folder_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        common::junction(link, target);
        true
    }
    #[cfg(not(windows))]
    {
        common::symlink(link, target)
    }
}

fn touches_a_target(mutation: &Mutation) -> bool {
    matches!(mutation, Mutation::Rename { .. } | Mutation::Remove(_))
}

// ---- a swap after the last check ---------------------------------------------------------------

/// Between the opening of the handles and the system call, a folder on the way to the target
/// (or the fence itself) is replaced by a link to the sibling folder, which holds the same
/// names. The system call acts on what is open: the approved entry is the one changed, or the
/// call fails; the sibling is never touched. Where the system refuses the swap itself (a
/// folder with open handles below it, on Windows), there is nothing to redirect.
fn swap_after_the_last_check(name: &str, overrides: &'static str, swapped_folder: &str) {
    let sandbox = Sandbox::new(name);
    sandbox.file("work/a/data/file.txt", "inside");
    for under in ["data", "a/data", "work/a/data"] {
        let twin = sandbox.outside.join(under);
        fs::create_dir_all(&twin).unwrap();
        fs::write(twin.join("file.txt"), "outside").unwrap();
    }
    if !folder_link(&sandbox.path("work/probe"), &sandbox.outside) {
        return;
    }
    let outside_before = tree(&sandbox.outside);
    let flow = through_gate(
        &sandbox.policy(overrides),
        delete(&sandbox, "act-1", &["work/a/data"]),
    );
    let batch = match overrides {
        "" => batch_of(&sandbox, &flow, "act-1").0,
        _ => String::new(),
    };

    let (folder, aside) = if swapped_folder.is_empty() {
        (sandbox.fence.clone(), sandbox.root.join("fence-real"))
    } else {
        (
            sandbox.path(swapped_folder),
            sandbox.path(&format!("{swapped_folder}-real")),
        )
    };
    let swapped = Arc::new(Cell::new(false));
    let tried = Arc::new(Cell::new(false));
    let executor = hook(sandbox.executor(overrides), {
        let (swapped, tried) = (swapped.clone(), tried.clone());
        let (folder, aside, outside) = (folder.clone(), aside.clone(), sandbox.outside.clone());
        move |moment, mutation| {
            if moment == Moment::Opened && touches_a_target(mutation) && !tried.replace(true) {
                // The system may refuse to rename a folder that has open handles below it.
                if fs::rename(&folder, &aside).is_ok() {
                    assert!(folder_link(&folder, &outside));
                    swapped.set(true);
                }
            }
            Ok(())
        }
    });
    let mut executor = executor;
    let outcome = execute(&mut executor, flow);
    assert!(tried.get(), "the hook ran between the opening and the call");
    println!("{name}: swapped = {}", swapped.get());
    // Linux lets a folder with open handles be renamed: there the swap is real, and the
    // call has to land on the approved entry all the same.
    // The one case that stops is the work root swapped under a delete: the holding
    // folder is below it, and the way there is no longer plain.
    if cfg!(target_os = "linux") {
        assert!(swapped.get(), "{name}: the swap did not happen");
        let stops = swapped_folder == "work" && !overrides.is_empty();
        assert_eq!(
            outcome.is_err(),
            stops,
            "{name}: {:?}",
            outcome.as_ref().err()
        );
    }

    // Never the sibling, whatever happened.
    assert_eq!(tree(&sandbox.outside), outside_before);
    assert!(sandbox.sentinel_is_intact());

    // Where the approved entry really is now, by a path that does not go through the link.
    let below_swapped = |rel: &str| -> PathBuf {
        if !swapped.get() {
            return sandbox.path(rel);
        }
        if swapped_folder.is_empty() {
            let mut path = aside.clone();
            path.extend(rel.split('/'));
            path
        } else {
            let rest = rel.strip_prefix(swapped_folder).unwrap_or_else(|| {
                panic!("{rel} is not below {swapped_folder}");
            });
            PathBuf::from(format!("{}{rest}", aside.display()))
        }
    };
    let real = if swapped_folder.is_empty() || "work/a/data".starts_with(swapped_folder) {
        below_swapped("work/a/data/file.txt")
    } else {
        sandbox.path("work/a/data/file.txt")
    };
    match outcome {
        Ok(done) => {
            assert_eq!(done.report.steps[0].status, Status::Done);
            assert!(!real.exists(), "the approved entry is the one that went");
            if overrides.is_empty() {
                let stored = if swapped_folder.is_empty() {
                    below_swapped(&format!("{batch}/{ITEMS_DIR}/a/data/file.txt"))
                } else {
                    sandbox.path(&format!("{batch}/{ITEMS_DIR}/a/data/file.txt"))
                };
                assert_eq!(fs::read_to_string(stored).unwrap(), "inside");
            }
        }
        Err(failure) => {
            // The executor stopped: the approved entry is where it was, or whole where the
            // report says it was taken to (its batch, or its holding folder, when the way
            // there stopped being plain after the swap).
            println!("{name}: {failure}");
            let step = &failure.report.steps[0];
            let kept = fs::read_to_string(&real).is_ok_and(|text| text == "inside");
            let unconfirmed = matches!(step.status, Status::Unconfirmed { .. });
            let held = matches!(step.status, Status::Held { removed: 0, .. })
                && step.held.as_ref().is_some_and(|held| {
                    let rel = held
                        .strip_prefix(&sandbox.fence_text)
                        .unwrap()
                        .trim_start_matches(SEPARATOR)
                        .replace(SEPARATOR, "/");
                    let through = swapped_folder.is_empty() || rel.starts_with(swapped_folder);
                    let held = match through {
                        true => below_swapped(&rel),
                        false => sandbox.path(&rel),
                    };
                    fs::read_to_string(held.join("file.txt")).is_ok_and(|text| text == "inside")
                });
            assert!(kept || unconfirmed || held, "{failure}");
        }
    }
}

#[test]
#[cfg(windows)]
fn a_link_swapped_in_after_the_last_check_cannot_redirect_a_delete() {
    swap_after_the_last_check("lateswap-delete", QUARANTINE_OFF, "work/a");
}

#[test]
fn a_link_swapped_in_after_the_last_check_cannot_redirect_a_move() {
    swap_after_the_last_check("lateswap-move", "", "work/a");
}

#[test]
#[cfg(windows)]
fn the_work_root_swapped_after_the_last_check_cannot_redirect_a_delete() {
    swap_after_the_last_check("lateswap-root", QUARANTINE_OFF, "work");
}

#[test]
#[cfg(windows)]
fn the_fence_swapped_after_the_last_check_cannot_redirect_a_delete() {
    swap_after_the_last_check("lateswap-fence", QUARANTINE_OFF, "");
}

#[test]
fn the_fence_swapped_after_the_last_check_cannot_redirect_a_move() {
    swap_after_the_last_check("lateswap-fence-move", "", "");
}

// ---- a destination that appears at the last instant --------------------------------------------

#[test]
fn a_destination_created_at_the_last_instant_is_not_replaced() {
    for (at, as_folder) in [false, true].into_iter().enumerate() {
        let sandbox = Sandbox::new("latecollision");
        let policy = sandbox.policy("");
        sandbox.file("work/notes.txt", "old");
        let flow = through_gate(&policy, delete(&sandbox, "act-1", &["work/notes.txt"]));
        let (batch, batch_text) = batch_of(&sandbox, &flow, "act-1");
        execute(&mut sandbox.executor(""), flow).unwrap();
        assert!(!sandbox.path("work/notes.txt").exists());

        // Another process takes the place after the last check found it vacant.
        let place = sandbox.path("work/notes.txt");
        let created = Arc::new(Cell::new(false));
        let mut executor = hook(sandbox.executor(""), {
            let (place, created) = (place.clone(), created.clone());
            move |moment, mutation| {
                if moment == Moment::Opened && matches!(mutation, Mutation::Rename { .. }) {
                    if as_folder {
                        fs::create_dir(&place)?;
                    } else {
                        fs::write(&place, "new")?;
                    }
                    created.set(true);
                }
                Ok(())
            }
        });
        let flow = through_gate(&policy, restore(&sandbox, "act-2", &batch_text));
        let failure = execute(&mut executor, flow).unwrap_err();
        assert!(created.get(), "{at}");
        assert_eq!(failure.reason, Reason::RestorePlaceTaken, "{at}: {failure}");
        assert!(matches!(
            failure.report.steps[0].status,
            Status::Failed {
                reason: Reason::RestorePlaceTaken,
                ..
            }
        ));
        // What took the place is intact, and the item is still whole in quarantine.
        if as_folder {
            assert!(place.is_dir());
        } else {
            assert_eq!(fs::read_to_string(&place).unwrap(), "new");
        }
        let stored = sandbox.path(&format!("{batch}/{ITEMS_DIR}/notes.txt"));
        assert_eq!(fs::read_to_string(stored).unwrap(), "old");
    }
}

#[test]
fn a_quarantine_place_created_at_the_last_instant_is_not_replaced() {
    let sandbox = Sandbox::new("latecollision-in");
    sandbox.file("work/build/out.txt", "text");
    let flow = through_gate(
        &sandbox.policy(""),
        delete(&sandbox, "act-1", &["work/build"]),
    );
    let (batch, _) = batch_of(&sandbox, &flow, "act-1");
    let place = sandbox.path(&format!("{batch}/{ITEMS_DIR}/build"));
    let mut executor = hook(sandbox.executor(""), {
        let place = place.clone();
        move |moment, mutation| {
            if moment == Moment::Opened && matches!(mutation, Mutation::Rename { .. }) {
                fs::create_dir(&place)?;
            }
            Ok(())
        }
    });
    let failure = execute(&mut executor, flow).unwrap_err();
    assert_eq!(failure.reason, Reason::DestinationTaken, "{failure}");
    assert_eq!(
        fs::read_to_string(sandbox.path("work/build/out.txt")).unwrap(),
        "text"
    );
    assert!(fs::read_dir(&place).unwrap().next().is_none());
}
