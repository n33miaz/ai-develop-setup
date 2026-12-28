//! Copies of the store: where they go, what they hold and which ones leave.
//! Everything is synthetic.

mod common;

use ads_core::memory_layers::{BackupError, MemoryLayersPolicy};
use ads_memory::backup::CopyError;
use ads_memory::store::{MemoryError, Store};
use ads_private_dir::{AFTER_REAL_PATH, BEFORE_REMOVE};
use ads_storage::StorageError;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use common::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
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
    let target = private_folder().join("memory.db");
    restore_to(&copy.path, &target).unwrap();
    assert_eq!(open(&target).session("session-1").unwrap(), events);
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
    let above = if cfg!(windows) { r"C:\.." } else { "/.." };
    assert_eq!(refused(above, None), inside(BackupError::ProfileUnknown));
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

/// The folder is outside the profile only as text: the system would complete it by itself.
#[test]
fn a_folder_that_the_system_would_complete_is_refused() {
    let store = open(&private_folder().join("memory.db"));
    let copies = private_folder().join("copies");
    // A root without a drive on Windows, and a drive on the other systems.
    let incomplete = if cfg!(windows) {
        &copies.to_str().unwrap()[2..]
    } else {
        "D:/copies"
    };
    let refused = store.backup(&without_code(incomplete.as_ref(), 4), PROFILE, None, NOW);
    let expected = CopyError::Location(BackupError::NotAbsolute);
    assert_eq!(refused.unwrap_err(), expected);
    assert!(!copies.exists() && !Path::new(incomplete).exists());
}

/// Copies are counted only where `backup` would write them.
#[test]
fn a_folder_that_the_system_would_complete_is_not_counted() {
    let store = open(&private_folder().join("memory.db"));
    let copies = private_folder();
    // A root without a drive on Windows, and a drive on the other systems.
    let incomplete = if cfg!(windows) {
        &copies.to_str().unwrap()[2..]
    } else {
        "D:/copies"
    };
    let refused = store.count_copies(&without_code(incomplete.as_ref(), 4));
    assert_eq!(refused, Err(MemoryError::InvalidField("backup.directory")));

    let absent = without_code(&copies.join("absent"), 4);
    assert_eq!(store.count_copies(&absent), Ok(Some(0)));
    assert_eq!(store.count_copies(&policy(&[])), Ok(None));
}

/// The store has the name of a copy, and the key and the structure of one.
#[test]
fn a_store_with_the_name_of_a_copy_stays_and_is_not_counted() {
    let folder = private_folder();
    let path = folder.join("memory-backup-20250101T000000000Z.db");
    let mut store = open(&path);
    store.write(&[record("a", 1, false)]).unwrap();
    let policy = without_code(&folder, 1);
    let made = store.backup(&policy, PROFILE, None, NOW).unwrap();
    assert!(path.exists() && made.path.exists());
    assert_eq!((made.removed, made.rotated), (0, true));
    assert_eq!(store.count_copies(&policy), Ok(Some(1)));
    drop(store);
    assert_eq!(open(&path).session("session-1").unwrap().len(), 1);
}

/// The store is known by its file, not by the name or the path that opened it.
#[test]
fn another_name_of_the_store_is_not_a_copy() {
    let folder = private_folder();
    let path = private_folder().join("memory.db");
    let store = open(&path);
    let second = folder.join("memory-backup-20250101T000000000Z.db");
    fs::hard_link(&path, &second).unwrap();
    let policy = without_code(&folder, 1);
    assert_eq!(store.count_copies(&policy), Ok(Some(0)));
    let made = store.backup(&policy, PROFILE, None, NOW).unwrap();
    assert_eq!((made.removed, made.rotated), (0, true));
    assert!(second.exists());
}

#[test]
fn an_older_copy_that_cannot_be_read_now_stays_and_is_told() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let policy = without_code(&folder, 1);
    let old = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let other = rusqlite::Connection::open(&old).unwrap();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let made = store.backup(&policy, PROFILE, None, NOW + 1).unwrap();
    assert_eq!((made.removed, made.rotated), (0, false));
    assert!(old.exists() && made.path.exists());
    drop(other);
    let made = store.backup(&policy, PROFILE, None, NOW + 2).unwrap();
    assert_eq!((made.removed, made.rotated), (2, true));
    assert_eq!(names(&folder), ["memory-backup-20260115T080000002Z.db"]);
}

/// Its name proves nothing: only the temporary file of the run itself is removed.
#[test]
fn a_neighbor_with_a_temporary_name_stays_after_a_backup() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let policy = without_code(&folder, 4);
    let copy = "memory-backup-20260115T080000000Z.db";
    let neighbor = old_neighbor(&folder, copy);
    for expected in [Ok(()), Err(CopyError::Exists)] {
        let made = store.backup(&policy, PROFILE, None, NOW);
        assert_eq!(made.map(drop), expected);
        assert_eq!(fs::read(&neighbor).ok().as_deref(), Some(&b"mine"[..]));
        assert_eq!(names(&folder).len(), 2);
    }
}

/// The structure of the file is sound; only reading the event finds the size.
#[test]
fn a_store_with_an_event_that_cannot_be_read_gives_no_copy() {
    let path = private_folder().join("memory.db");
    let mut store = open(&path);
    store
        .write(&[record("a", 1, false), record("b", 2, false)])
        .unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute("UPDATE event SET size = size + 1 WHERE id = 'a'", [])
        .unwrap();
    let folder = private_folder();
    let made = store.backup(&without_code(&folder, 4), PROFILE, None, NOW);
    assert_eq!(made.map(drop), Err(CopyError::Damaged));
    assert!(names(&folder).is_empty());
}

/// Alters one row of a copy, whose structure stays sound.
fn change(copy: &Path, sql: &str) {
    let raw = rusqlite::Connection::open(copy).unwrap();
    assert_eq!(raw.execute(sql, []).unwrap(), 1);
}

#[test]
fn a_copy_with_an_unreadable_event_takes_no_place_of_the_rotation() {
    takes_no_place("UPDATE event SET size = size + 1");
}

#[test]
fn a_copy_without_the_name_of_its_key_takes_no_place_of_the_rotation() {
    takes_no_place("UPDATE file SET key_id = ''");
}

/// `restore` refuses the newer copy after `harm`, so the older one is the one that can still be
/// used.
fn takes_no_place(harm: &str) {
    let mut store = open(&private_folder().join("memory.db"));
    store.write(&[record("a", 1, false)]).unwrap();
    let folder = private_folder();
    let policy = without_code(&folder, 2);
    let older = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let newer = store.backup(&policy, PROFILE, None, NOW + 1).unwrap().path;
    change(&newer, harm);
    assert!(restore_to(&newer, &private_folder().join("memory.db")).is_err());
    let counts = || {
        let health = store.health(&policy, None, NOW).unwrap();
        (store.count_copies(&policy), health.counts.backups)
    };
    let before = counts();
    let made = store.backup(&policy, PROFILE, None, NOW + 2).unwrap();
    let there = [&older, &newer, &made.path].map(|path| path.exists());
    assert_eq!(
        (before, there, counts()),
        ((Ok(Some(1)), 1), [true; 3], (Ok(Some(2)), 2))
    );
    assert_eq!((made.removed, made.rotated), (0, true));
    // With the places taken by copies that open, the older one leaves as before.
    let made = store.backup(&policy, PROFILE, None, NOW + 3).unwrap();
    assert_eq!((made.removed, made.rotated), (1, true));
    assert!(!older.exists() && newer.exists());
}

/// Nothing can leave, so no older copy is read: not even one that another program holds.
#[test]
fn the_rotation_reads_no_copy_while_there_are_places_for_all() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let policy = without_code(&folder, 2);
    let old = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let other = rusqlite::Connection::open(&old).unwrap();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let made = store.backup(&policy, PROFILE, None, NOW + 1).unwrap();
    assert_eq!((made.removed, made.rotated), (0, true));
    assert!(old.exists());
}

/// The file says that it is a copy, whatever path leads to it.
#[test]
fn a_copy_is_refused_as_a_store_under_any_name() {
    let mut store = open(&private_folder().join("memory.db"));
    store.write(&[record("a", 1, false)]).unwrap();
    let folder = private_folder();
    let made = store.backup(&without_code(&folder, 4), PROFILE, None, NOW);
    let copy = made.unwrap().path;
    let bytes = fs::read(&copy).unwrap();
    let refused = |path: &Path| {
        let opened = try_open(path).map(drop);
        let text = opened.map_err(|error| error.to_string()).unwrap_err();
        assert!(text.contains("restore"), "{text}");
        assert_eq!(names(&folder).len(), 1);
        assert!(fs::read(path).unwrap() == bytes);
    };
    refused(&copy);
    let spelled = folder.join(names(&folder)[0].to_uppercase());
    // Only where the folder ignores the case of the letters.
    if spelled.exists() {
        refused(&spelled);
    }
    let renamed = folder.join("renamed.db");
    fs::rename(&copy, &renamed).unwrap();
    refused(&renamed);
}

/// Neither the name of a copy nor the key of the first store makes a copy of it.
#[test]
fn a_restored_store_records_and_stays_whatever_its_name() {
    let mut store = open(&private_folder().join("memory.db"));
    store.write(&[record("a", 1, false)]).unwrap();
    let folder = private_folder();
    let policy = without_code(&folder, 1);
    let copy = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let path = folder.join("memory-backup-20250101T000000000Z.db");
    restore_to(&copy, &path).unwrap();
    let mut restored = open(&path);
    restored.write(&[record("b", 2, false)]).unwrap();
    let own = without_code(&private_folder(), 1);
    let made = restored.backup(&own, PROFILE, None, NOW).unwrap();
    assert_eq!((made.events, restored.count_copies(&own)), (2, Ok(Some(1))));
    drop(restored);

    let made = store.backup(&policy, PROFILE, None, NOW + 1).unwrap();
    assert_eq!((made.removed, made.rotated), (1, true));
    assert_eq!(store.count_copies(&policy), Ok(Some(1)));
    assert_eq!(open(&path).session("session-1").unwrap().len(), 2);
}

/// As the copies were before they had a mark.
#[test]
fn a_copy_without_the_mark_is_restored_but_not_rotated() {
    let store = open(&private_folder().join("memory.db"));
    let folder = private_folder();
    let policy = without_code(&folder, 1);
    let old = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let raw = rusqlite::Connection::open(&old).unwrap();
    raw.pragma_update(None, "application_id", ads_memory::schema::APPLICATION_ID)
        .unwrap();
    drop(raw);
    assert_eq!(store.count_copies(&policy), Ok(Some(0)));
    let made = store.backup(&policy, PROFILE, None, NOW + 1).unwrap();
    assert_eq!((made.removed, made.rotated), (0, true));
    let target = private_folder().join("memory.db");
    restore_to(&old, &target).unwrap();
    open(&target);
}

/// Runs `act` in the `at`th call of `real_path` from now, and counts all of them in `calls`.
fn after_real_path(at: u32, calls: Rc<Cell<u32>>, act: Box<dyn FnOnce()>) {
    let hook = Box::new(move || {
        calls.set(calls.get() + 1);
        if calls.get() == at {
            act();
            after_real_path(0, calls, Box::new(|| ()));
        } else {
            after_real_path(at, calls, act);
        }
    });
    AFTER_REAL_PATH.with(|next| *next.borrow_mut() = Some(hook));
}

/// The last look at the folder is the one just before SQLite opens the file by its name.
#[test]
fn a_copy_that_appears_before_the_opening_is_refused() {
    const LAST: u32 = 5;
    for (open_it, existing) in [(Store::open as Open, false), (Store::open_existing, true)] {
        let mut store = open(&private_folder().join("memory.db"));
        store.write(&[record("a", 1, false)]).unwrap();
        let made = store.backup(&without_code(&private_folder(), 4), PROFILE, None, NOW);
        let copy = made.unwrap().path;
        let bytes = fs::read(&copy).unwrap();
        let folder = private_folder();
        let path = folder.join("memory.db");
        if existing {
            open(&path);
        }
        let calls = Rc::new(Cell::new(0));
        let target = path.clone();
        let publish = Box::new(move || fs::rename(copy, target).unwrap());
        after_real_path(LAST, calls.clone(), publish);
        let opened = open_as(open_it, &path, Box::new(Keys)).map(drop);
        AFTER_REAL_PATH.with(|next| next.borrow_mut().take());
        assert_eq!(calls.get(), LAST);
        assert_eq!(opened, Err(MemoryError::IsCopy), "{existing}");
        assert!(fs::read(&path).unwrap() == bytes);
        assert_eq!(names(&folder), ["memory.db"]);
    }
}

/// Fails once, after as many answers as the counter says.
struct Failing(Arc<AtomicU32>);

const NEVER: u32 = u32::MAX;

impl KeyProvider for Failing {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Keys.current()
    }
    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        match self.0.load(Relaxed) {
            NEVER => {}
            0 => {
                self.0.store(NEVER, Relaxed);
                return Err(CipherError::KeyUnavailable);
            }
            left => self.0.store(left - 1, Relaxed),
        }
        Keys.by_id(id)
    }
}

#[test]
fn a_key_that_is_missing_for_a_moment_hides_no_copy() {
    let answers = Arc::new(AtomicU32::new(NEVER));
    let keys = Box::new(Failing(answers.clone()));
    let path = private_folder().join("memory.db");
    let mut store = open_as(Store::open, &path, keys).unwrap();
    store.write(&[record("a", 1, false)]).unwrap();
    let folder = private_folder();
    let policy = without_code(&folder, 2);
    for now in [NOW, NOW + 1] {
        store.backup(&policy, PROFILE, None, now).unwrap();
    }
    let missing = MemoryError::Storage(StorageError::KeyUnavailable);
    // For each copy, the key is asked for its mark and for the three texts of its event.
    for before in 0..8 {
        answers.store(before, Relaxed);
        assert_eq!(store.count_copies(&policy), Err(missing), "{before}");
        answers.store(before, Relaxed);
        let health = store.health(&policy, None, NOW);
        assert_eq!(health.map(|found| found.counts.backups), Err(missing));
    }
    assert_eq!(store.count_copies(&policy), Ok(Some(2)));

    answers.store(0, Relaxed);
    let made = store.backup(&policy, PROFILE, None, NOW + 2);
    assert_eq!(made.map(drop), Err(missing.into()));
    // The first removal is of the temporary name of the new copy, just before the rotation.
    let fail = answers.clone();
    BEFORE_REMOVE.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || fail.store(0, Relaxed)));
    });
    let made = store.backup(&policy, PROFILE, None, NOW + 2).unwrap();
    assert_eq!((made.removed, made.rotated), (0, false));
    assert_eq!(store.count_copies(&policy), Ok(Some(3)));
    let made = store.backup(&policy, PROFILE, None, NOW + 3).unwrap();
    assert_eq!((made.removed, made.rotated), (2, true));
}
