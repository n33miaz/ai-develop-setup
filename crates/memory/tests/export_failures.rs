//! An export whose write, publication or cleanup fails.

mod export_support;

use ads_memory::export::{ExportError, export};
#[cfg(unix)]
use ads_memory::store::Record;
use ads_memory::store::{Filter, MemoryError};
use export_support::*;
#[cfg(windows)]
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;
#[cfg(windows)]
use std::sync::{Arc, Mutex};

/// The handle does not let others remove the file, as those of some backup and scan programs.
#[cfg(windows)]
#[test]
fn a_reader_of_the_temporary_file_does_not_make_it_stay_unnoticed() {
    use std::os::windows::fs::OpenOptionsExt;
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
        let reader = Arc::new(Mutex::new(None));
        let (kept, inside) = (reader.clone(), folder.clone());
        let act = move || {
            let path = partial_file(&inside).expect("the export is running");
            let opened = fs::OpenOptions::new().read(true).share_mode(3).open(path);
            *kept.lock().unwrap() = Some(opened);
        };
        *keys.0.lock().unwrap() = Some((0, Box::new(act)));
        let target = folder.join("out.jsonl");
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert!(reader.lock().unwrap().is_some(), "the reader tried");
        let stayed = partial_file(&folder).is_some();
        assert_eq!(stayed, done == Err(ExportError::FileLeft(None)), "{done:?}");
        assert_eq!(target.exists(), done.is_ok());
        assert_eq!(done.is_ok(), !damaged && !stayed);
    }
}

/// Linux answers EPERM on such a disk, which is not a refusal of the private folder.
#[cfg(unix)]
#[test]
fn a_disk_without_hard_links_is_reported_as_one() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let target = folder.join("out.jsonl");
    let run = |code| {
        let failure = std::io::Error::from_raw_os_error(code);
        ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        assert!(names(&folder).is_empty(), "{code}");
        done
    };
    const NOT_PERMITTED: i32 = 1;
    const ACCESS_DENIED: i32 = 13;
    let no_link = ExportError::Store(MemoryError::NoHardLink);
    assert_eq!(run(NOT_PERMITTED), Err(no_link));
    let not_private = ExportError::Store(MemoryError::NotPrivate);
    assert_eq!(run(ACCESS_DENIED), Err(not_private));
}

/// A folder in the place of the temporary file can be neither published nor removed as a file.
#[cfg(unix)]
#[test]
fn a_temporary_file_that_cannot_be_removed_is_reported() {
    let folder = folder();
    let keys = Keys::default();
    let mut store = open_with(&folder, keys.clone());
    store.write(&many()).unwrap();
    let inside = folder.clone();
    let act = move || {
        let path = partial_file(&inside).expect("the export is running");
        fs::remove_file(&path).unwrap();
        fs::create_dir(path).unwrap();
    };
    *keys.0.lock().unwrap() = Some((0, Box::new(act)));
    let target = folder.join("out.jsonl");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    assert_eq!(done, Err(ExportError::FileLeft(None)));
    assert!(partial_file(&folder).is_some() && !target.exists());
}

/// Another program may take the temporary name after the file under it was checked. What it put
/// there stays.
#[cfg(unix)]
#[test]
fn a_file_that_takes_the_temporary_name_during_the_removal_is_kept() {
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let inside = folder.clone();
    let act = move || {
        let path = partial_file(&inside).expect("the export is running");
        fs::remove_file(&path).unwrap();
        fs::write(path, "other").unwrap();
    };
    ads_private_dir::AFTER_CHECK.with(|next| *next.borrow_mut() = Some(Box::new(act)));
    let target = folder.join("out.jsonl");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    assert_eq!(done, Err(ExportError::FileLeft(None)));
    let kept = partial_file(&folder).expect("the other file was removed");
    assert_eq!(fs::read_to_string(kept).unwrap(), "other");
    assert!(!target.exists());
}

/// The removal renames the file first, so a failure after that leaves it under a name that only
/// the error can tell.
#[cfg(unix)]
#[test]
fn a_temporary_file_that_is_left_under_another_name_is_named() {
    // The temporary name is removed after the file has its own, or after a failed export.
    for publish_fails in [false, true] {
        let folder = folder();
        let mut store = open(&folder);
        store.write(&many()).unwrap();
        if publish_fails {
            let failure = std::io::Error::from_raw_os_error(13);
            ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        }
        let failure = std::io::ErrorKind::PermissionDenied.into();
        ads_private_dir::ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        let target = folder.join("out.jsonl");
        let (policy, all) = (policy(true, &[]), Filter::default());
        let done = export(&store, &policy, &all, &target, PAGE);
        let Err(error @ ExportError::FileLeft(Some(left))) = done else {
            panic!("{publish_fails}: {done:?}");
        };
        let left = left.to_string();
        assert!(folder.join(&left).is_file(), "{publish_fails}");
        assert!(error.to_string().contains(&left), "{publish_fails}");
        assert!(!target.exists(), "{publish_fails}");
    }
}

/// The cleanup that follows a failed export must not replace the name it already has.
#[cfg(unix)]
#[test]
fn a_failed_cleanup_keeps_the_name_that_was_left() {
    use ads_private_dir::{AFTER_CHECK, ASIDE_FAILURE, RENAME_FAILURE};
    fn fail_the_rename() {
        let failure = std::io::ErrorKind::PermissionDenied.into();
        RENAME_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    }
    fn at_the_next_removal(act: impl FnOnce() + 'static) {
        AFTER_CHECK.with(|next| *next.borrow_mut() = Some(Box::new(act)));
    }
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    // The temporary name is not removed; the target is set aside and stays; then the cleanup of
    // the temporary name fails again.
    fail_the_rename();
    let failure = std::io::ErrorKind::PermissionDenied.into();
    ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    at_the_next_removal(|| at_the_next_removal(|| at_the_next_removal(fail_the_rename)));
    let target = folder.join("out.jsonl");
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &target, PAGE);
    let Err(ExportError::FileLeft(Some(left))) = done else {
        panic!("{done:?}");
    };
    assert!(folder.join(left.to_string()).is_file());
    assert!(!target.exists());
}

/// Windows renames the file, so no answer of that step is about hard links.
#[cfg(windows)]
#[test]
fn a_failed_rename_is_not_reported_as_a_disk_without_hard_links() {
    const INVALID_FUNCTION: i32 = 1;
    let folder = folder();
    let mut store = open(&folder);
    store.write(&many()).unwrap();
    let before = names(&folder);
    let failure = std::io::Error::from_raw_os_error(INVALID_FUNCTION);
    ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let (policy, all) = (policy(true, &[]), Filter::default());
    let done = export(&store, &policy, &all, &folder.join("out.jsonl"), PAGE);
    assert!(
        matches!(done, Err(ExportError::Store(MemoryError::Storage(_)))),
        "{done:?}"
    );
    assert_eq!(names(&folder), before);
}

const LIMITED: &str = "ADS_MEMORY_TEST_EXPORT_LIMITED";

/// The process below runs with a limit on the size of a file, so a real write fails half way.
#[cfg(unix)]
#[test]
fn a_write_that_fails_in_the_middle_leaves_no_file() {
    let folder = folder();
    let big = |i: i64| Record {
        body: "x".repeat(64 * 1024),
        ..record(&format!("e{i:02}"), "s", Some(HERON), i)
    };
    let mut store = open(&folder);
    store.write(&(0..40).map(big).collect::<Vec<_>>()).unwrap();
    drop(store);
    // The limit is in blocks of 512 or 1024 bytes: at most 1 MiB, for 2.5 MiB of bodies.
    let script = "trap '' XFSZ; ulimit -f 1024; exec \"$0\" --exact limited_process --nocapture";
    let output = std::process::Command::new("sh")
        .args(["-c", script])
        .arg(std::env::current_exe().unwrap())
        .env(LIMITED, &folder)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("refused half way"),
        "{text}"
    );
    assert!(names(&folder).is_empty());
    // Without the limit, the same export works.
    let target = folder.join("out.jsonl");
    let done = export(
        &open(&folder),
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert_eq!(done.unwrap().events, 40);
}

/// Does nothing unless the test above starts it.
#[test]
fn limited_process() {
    let Some(folder) = std::env::var_os(LIMITED).map(PathBuf::from) else {
        return;
    };
    let target = folder.join("out.jsonl");
    let store = open(&folder);
    let done = export(
        &store,
        &policy(true, &[]),
        &Filter::default(),
        &target,
        PAGE,
    );
    assert!(matches!(
        done,
        Err(ExportError::Store(MemoryError::Storage(_)))
    ));
    println!("refused half way");
}
