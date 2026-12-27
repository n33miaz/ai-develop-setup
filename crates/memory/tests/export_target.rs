//! Which targets an export refuses, and in which folder it puts the file.

mod export_support;

use ads_memory::export::{DEFAULT_PAGE_EVENTS, ExportError, export};
use ads_memory::store::{Filter, MemoryError};
use ads_private_dir::ControlDir;
use ads_storage::StorageError;
use export_support::*;
use rusqlite::Connection;
use std::fs;
use std::path::Path;

#[test]
fn an_existing_target_is_refused_and_stays_as_it_was() {
    let folder = folder();
    let store = open(&folder);
    let target = folder.join("out.jsonl");
    fs::write(&target, "mine").unwrap();
    let run = |target: &Path| {
        let (policy, filter) = (policy(true, &[]), Filter::default());
        export(&store, &policy, &filter, target, DEFAULT_PAGE_EVENTS)
    };
    assert_eq!(run(&target), Err(ExportError::TargetExists));
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    assert_eq!(names(&folder), ["out.jsonl"]);
    #[cfg(unix)]
    {
        let link = folder.join("link.jsonl");
        std::os::unix::fs::symlink(folder.join("nowhere"), &link).unwrap();
        assert_eq!(run(&link), Err(ExportError::TargetExists));
        assert_eq!(names(&folder), ["link.jsonl", "out.jsonl"]);
    }
}

#[test]
fn a_target_that_appears_during_the_export_is_not_replaced() {
    let folder = folder();
    let keys = Keys::default();
    let mut store = open_with(&folder, keys.clone());
    store.write(&many()).unwrap();
    let target = folder.join("out.jsonl");
    let other = target.clone();
    let act = Box::new(move || fs::write(other, "mine").unwrap());
    *keys.0.lock().unwrap() = Some((60, act));
    let done = export(
        &store,
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert_eq!(done, Err(ExportError::TargetExists));
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    assert_eq!(names(&folder), ["out.jsonl"]);
}

#[test]
fn a_target_in_an_excluded_folder_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let inside = folder.join("inside");
    ControlDir::open_user_owned(&inside, true).unwrap();
    for enabled in [true, false] {
        let policy = policy(enabled, &[folder.to_str().unwrap()]);
        for target in [folder.join("out.jsonl"), inside.join("out.jsonl")] {
            let done = export(&store, &policy, &Filter::default(), &target, PAGE);
            assert_eq!(done, Err(ExportError::TargetExcluded));
        }
    }
    assert_eq!(names(&folder), ["inside"]);
    assert!(names(&inside).is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_does_not_hide_an_excluded_target() {
    let folder = folder();
    let store = open(&folder);
    let real = folder.join("real");
    ControlDir::open_user_owned(&real, true).unwrap();
    ControlDir::open_user_owned(&real.join("sub"), true).unwrap();
    std::os::unix::fs::symlink(&real, folder.join("link")).unwrap();
    let policy = policy(true, &[real.to_str().unwrap()]);
    let target = folder.join("link/sub/out.jsonl");
    let done = export(&store, &policy, &Filter::default(), &target, PAGE);
    assert_eq!(done, Err(ExportError::TargetExcluded));
    assert!(names(&real.join("sub")).is_empty());
}

/// The checks and the file are of one folder, whatever the link in the way becomes.
#[test]
fn a_link_that_changes_before_the_folder_is_opened_does_not_hide_an_excluded_one() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let [first, second, link] = two_folders_and_a_link(&folder);
    let policy = policy(true, &[second.to_str().unwrap()]);
    let target = link.join("sub/out.jsonl");
    let to = second.clone();
    ads_private_dir::BEFORE_OPEN.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || point(&link, &to)));
    });
    let done = export(&store, &policy, &Filter::default(), &target, PAGE);
    assert_eq!(done, Err(ExportError::TargetExcluded));
    for path in [first, second] {
        assert!(names(&path.join("sub")).is_empty(), "{path:?}");
    }
}

/// The file is published, or removed, in the folder that was checked.
#[test]
fn a_link_that_changes_during_the_export_does_not_move_the_file() {
    for damaged in [false, true] {
        let folder = folder();
        let keys = Keys::default();
        let mut store = open_with(&folder, keys.clone());
        store.write(&many()).unwrap();
        if damaged {
            let raw = Connection::open(folder.join("memory.db")).unwrap();
            let sql = "UPDATE event SET title = zeroblob(64) WHERE id = 'e00'";
            assert_eq!(raw.execute(sql, []).unwrap(), 1);
        }
        let [first, second, link] = two_folders_and_a_link(&folder);
        let target = link.join("sub/out.jsonl");
        let (checked, to) = (first.join("sub"), second.clone());
        let act = move || {
            assert!(partial_file(&checked).is_some(), "the export is running");
            point(&link, &to);
        };
        *keys.0.lock().unwrap() = Some((60, Box::new(act)));
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert!(keys.0.lock().unwrap().is_none(), "the link changed");
        let expected: &[&str] = if damaged {
            let tampered = MemoryError::Storage(StorageError::Tampered);
            assert_eq!(done, Err(ExportError::Store(tampered)));
            &[]
        } else {
            assert_eq!(done.unwrap().events, 40);
            assert_eq!(read_back(&first.join("sub/out.jsonl")).1.len(), 40);
            &["out.jsonl"]
        };
        assert_eq!(names(&first.join("sub")), expected);
        assert!(names(&second.join("sub")).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn the_folder_must_be_private_and_the_file_is() {
    use std::os::unix::fs::PermissionsExt;
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let shared = folder.join("shared");
    ControlDir::open_user_owned(&shared, true).unwrap();
    let access = |mode| fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
    let target = shared.join("out.jsonl");
    let run = || {
        let (policy, filter) = (policy(true, &[]), Filter::default());
        export(&store, &policy, &filter, &target, PAGE)
    };
    for mode in [0o755, 0o770, 0o701] {
        access(mode);
        assert_eq!(run(), Err(ExportError::Store(MemoryError::NotPrivate)));
        assert!(names(&shared).is_empty(), "{mode:o}");
    }
    access(0o700);
    run().unwrap();
    let mode = fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_target_without_an_absolute_existing_folder_is_refused() {
    let folder = folder();
    let store = open(&folder);
    let run = |target: &Path| {
        let (policy, filter) = (policy(true, &[]), Filter::default());
        export(&store, &policy, &filter, target, PAGE)
    };
    for bad in [Path::new("out.jsonl"), Path::new("/")] {
        let refused = Err(ExportError::Store(MemoryError::InvalidPath));
        assert_eq!(run(bad), refused);
    }
    assert!(run(&folder.join("missing/out.jsonl")).is_err());
    assert!(names(&folder).is_empty(), "no folder is created");
}

/// Windows drops a final dot or space from a path, and takes some names as devices, so the file
/// would not be at the path that was given.
#[cfg(windows)]
#[test]
fn a_target_name_that_windows_reads_as_another_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    for name in ["out.jsonl.", "out.jsonl ", "nul", "NUL.jsonl", "com1"] {
        let target = folder.join(name);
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
            "{name:?}"
        );
        assert!(names(&folder).is_empty(), "{name:?}");
    }
}

#[test]
fn a_target_written_as_a_folder_is_refused() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let before = names(&folder);
    for end in ["/", "//", "/."] {
        let mut target = folder.join("out.jsonl").into_os_string();
        target.push(end);
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, Path::new(&target), PAGE);
        assert_eq!(done, Err(MemoryError::InvalidPath.into()), "{end}");
        assert_eq!(names(&folder), before, "{end}");
    }
}
