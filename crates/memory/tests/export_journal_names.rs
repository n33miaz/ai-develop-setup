//! Targets named as the journals of a store.

mod export_support;

use ads_memory::export::{ExportError, export};
use ads_memory::store::{Filter, MemoryError};
use ads_private_dir::ControlDir;
use export_support::*;
#[cfg(unix)]
use std::fs;

#[test]
fn a_target_with_the_name_of_a_journal_of_the_store_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    for suffix in ["-journal", "-wal", "-shm"] {
        let target = folder.join(format!("memory.db{suffix}"));
        let done = export(
            &store,
            &policy(true, &[]),
            &Filter::default(),
            &target,
            PAGE,
        );
        assert_eq!(
            done,
            Err(ExportError::Store(MemoryError::InvalidPath)),
            "{suffix}"
        );
    }
    drop(store);
    assert_eq!(open(&folder).count(&Filter::default()).unwrap(), 40);
    // In another folder the name means nothing.
    let other = folder.join("other");
    ControlDir::open_user_owned(&other, true).unwrap();
    let target = other.join("memory.db-journal");
    export(
        &open(&folder),
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    )
    .unwrap();
}

/// Without its suffix each name is one that no file can have.
#[test]
fn a_journal_name_of_a_file_that_cannot_exist_is_free() {
    let names: &[&str] = if cfg!(windows) {
        &["nul-wal", "com1-shm", "out.-journal", "out -wal"]
    } else {
        &[".-wal", "..-journal", ".-shm"]
    };
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    for name in names {
        let target = folder.join(name);
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert_eq!(done.map(|done| done.events), Ok(40), "{name:?}");
        assert!(target.exists(), "{name:?}");
    }
}

/// Windows keeps such a name when it is given with the prefix that turns its path rules off.
#[cfg(windows)]
#[test]
fn a_journal_name_of_a_file_that_ordinary_programs_do_not_find_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let literal = folder.canonicalize().unwrap().join("out.");
    std::fs::write(&literal, "mine").unwrap();
    for name in ["out.-journal", "OUT.-wal"] {
        let target = folder.join(name);
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert_eq!(done, Err(MemoryError::InvalidPath.into()), "{name}");
        assert!(!target.exists(), "{name}");
    }
    std::fs::remove_file(&literal).unwrap();
}

/// The store is where it was opened, whatever the link in the way becomes.
#[test]
fn a_link_that_changes_after_the_store_opens_does_not_free_the_name_of_a_journal() {
    for other_store in [false, true] {
        let folder = folder();
        let [first, second, link] = two_folders_and_a_link(&folder);
        if other_store {
            drop(open(&second.join("sub")));
        }
        let mut store = open(&link.join("sub"));
        store.write(&many()).unwrap();
        point(&link, &second);
        for suffix in ["-journal", "-wal", "-shm"] {
            let target = first.join(format!("sub/memory.db{suffix}"));
            let (policy, all) = (policy(true, &[]), Filter::default());
            let done = export(&store, &policy, &all, &target, PAGE);
            let refused = ExportError::Store(MemoryError::InvalidPath);
            assert_eq!(done, Err(refused), "{suffix} {other_store}");
        }
    }
}

/// The store goes with its folder, and another one may take the old path. Windows refuses to
/// rename a folder with open files.
#[cfg(unix)]
#[test]
fn a_store_folder_that_moves_keeps_the_names_of_its_journals() {
    let folder = folder();
    let [first, second, _] = two_folders_and_a_link(&folder);
    let mut store = open(&first.join("sub"));
    store.write(&many()).unwrap();
    let moved = folder.join("moved");
    fs::rename(&first, &moved).unwrap();
    fs::rename(&second, &first).unwrap();
    drop(open(&first.join("sub")));
    let target = moved.join("sub/memory.db-journal");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    assert_eq!(done, Err(ExportError::Store(MemoryError::InvalidPath)));
    assert!(!target.exists());
}
