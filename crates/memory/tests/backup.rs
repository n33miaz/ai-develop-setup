//! Copies of the store: where they go, what they hold and which ones leave.
//! Everything is synthetic.

mod common;

use ads_core::memory_layers::{BackupError, MemoryLayersPolicy};
use ads_memory::backup::CopyError;
use ads_memory::store::MemoryError;
use common::*;
use std::{fs, path::Path};

fn without_code(folder: &Path, kept: u32) -> MemoryLayersPolicy {
    policy(&[
        ("directory = \"\"", &directory(folder)),
        ("recovery_code = \"required\"", "recovery_code = \"off\""),
        ("backups_kept = 4", &format!("backups_kept = {kept}")),
    ])
}

#[test]
fn a_copy_is_dated_private_and_holds_what_the_store_holds() {
    let mut store = open(&private_folder().join("memory.db"));
    let events = [record("a", 1, false), record("b", 2, true)];
    store.write(&events).unwrap();
    let folder = private_folder();
    let copy = store
        .backup(&without_code(&folder, 4), PROFILE, None, NOW)
        .unwrap();
    assert_eq!((copy.events, copy.removed, copy.rotated), (2, 0, true));
    assert_eq!(names(&folder), ["memory-backup-20260115T080000000Z.db"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            copy.path.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let read = open(&copy.path).session("session-1").unwrap();
    assert_eq!(read, events);
}

#[test]
fn the_location_is_checked_before_anything_is_written() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let copies = folder.join("copies");
    let policy = without_code(&copies, 4);
    let root = folder.to_str().unwrap();
    let refused = |profile, volume| store.backup(&policy, profile, volume, NOW).unwrap_err();
    let inside = |error| CopyError::Location(error);
    assert_eq!(refused(root, None), inside(BackupError::InsideProfile));
    assert_eq!(
        refused(PROFILE, Some(root)),
        inside(BackupError::InsideStoreVolume)
    );
    // An unknown profile would make the check pass without checking anything.
    let unknown = CopyError::Memory(MemoryError::InvalidField("profile"));
    assert_eq!(refused("", None), unknown);
    assert!(!copies.exists());
}

#[test]
fn rotation_keeps_the_newest_and_leaves_other_files_alone() {
    let mut store = open(&private_folder().join("memory.db"));
    store.write(&[record("a", 1, false)]).unwrap();
    let mut other = open(&private_folder().join("memory.db"));
    other.write(&[record("a", 1, false)]).unwrap();
    let folder = private_folder();
    let policy = without_code(&folder, 2);
    let first = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let strangers = [
        "notes.txt",
        "memory-backup-20200101T000000000Z.db",
        "memory-backup-old.db",
        "memory-backup-20200101T000000000Z.db.bak",
    ];
    fs::write(folder.join(strangers[0]), "notes").unwrap();
    fs::write(folder.join(strangers[1]), "not a copy").unwrap();
    // Valid copies, but not under the name pattern of the product.
    fs::copy(&first, folder.join(strangers[2])).unwrap();
    fs::copy(&first, folder.join(strangers[3])).unwrap();
    // A valid copy of another store.
    let foreign = other
        .backup(&policy, PROFILE, None, NOW - DAY)
        .unwrap()
        .path;

    let second = store.backup(&policy, PROFILE, None, NOW + 1).unwrap();
    assert_eq!((second.removed, second.rotated), (0, true));
    let third = store.backup(&policy, PROFILE, None, NOW + 2).unwrap();
    assert_eq!((third.removed, third.rotated), (1, true));
    assert!(!first.exists());
    assert!(second.path.exists() && third.path.exists() && foreign.exists());
    assert!(strangers.iter().all(|name| folder.join(name).exists()));
}

#[test]
fn a_clock_that_went_back_does_not_remove_the_new_copy() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let policy = without_code(&folder, 1);
    let later = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let earlier = store
        .backup(&policy, PROFILE, None, NOW - DAY)
        .unwrap()
        .path;
    assert!(earlier.exists() && !later.exists());
}

#[test]
fn a_copy_is_never_written_over_another() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let policy = without_code(&folder, 4);
    let first = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let bytes = fs::read(&first).unwrap();
    let again = store.backup(&policy, PROFILE, None, NOW).unwrap_err();
    assert_eq!(again, CopyError::Exists);
    assert_eq!(fs::read(&first).unwrap(), bytes);
    assert_eq!(names(&folder).len(), 1);
}

#[test]
fn a_required_code_that_does_not_exist_stops_the_copy() {
    let store = open(&private_folder().join("memory.db"));
    let copies = private_folder().join("copies");
    let policy = policy(&[("directory = \"\"", &directory(&copies))]);
    let refused = store.backup(&policy, PROFILE, None, NOW).unwrap_err();
    assert_eq!(refused, CopyError::CodeRequired);
    assert!(!copies.exists());
}

#[test]
fn a_failed_flush_leaves_no_copy() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let failure = std::io::Error::other("synthetic");
    ads_private_dir::SYNC_DIRECTORY_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let refused = store.backup(&without_code(&folder, 4), PROFILE, None, NOW);
    assert!(matches!(refused.unwrap_err(), CopyError::Memory(_)));
    assert!(names(&folder).is_empty());
}
