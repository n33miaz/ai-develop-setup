//! What happens when a copy is damaged, or the store changes, while the copy is made.

use super::*;
use crate::folder::create as folder;
use crate::links::{Links, names};
use crate::lock::BETWEEN_LOCKS;
use crate::store::Record;
use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY};
use ads_core::vault::{Secret, VaultError};
use ads_private_dir::{BEFORE_CREATE, BEFORE_REMOVE, HAS_ENTRY_FAILURE};
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use std::cell::Cell;
use std::fs;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};

const PROFILE: &str = if cfg!(windows) {
    r"C:\no-such-profile"
} else {
    "/no-such-profile"
};

struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[7; 32]))
    }
}

fn open(path: &Path) -> Store {
    Store::open(
        path,
        Box::new(Keys),
        Box::new(|_| None),
        Duration::from_secs(5),
    )
    .unwrap()
}

fn record(id: &str) -> Record {
    Record {
        id: id.into(),
        session: "session-1".into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms: 1,
        imported: false,
        folder: None,
        title: "title".into(),
        body: "body".into(),
    }
}

fn policy(folder: &Path) -> MemoryLayersPolicy {
    let text = DEFAULT_POLICY
        .replace(
            "directory = \"\"",
            &format!("directory = '{}'", folder.display()),
        )
        .replace("recovery_code = \"required\"", "recovery_code = \"off\"")
        .replace("backups_kept = 4", "backups_kept = 1");
    MemoryLayersPolicy::from_toml(&text).unwrap()
}

fn remove(folder: &Path) {
    for entry in fs::read_dir(folder).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    fs::remove_dir(folder).unwrap();
}

#[test]
fn a_damaged_copy_is_refused_and_the_older_ones_stay() {
    let (home, copies) = (folder("damage-store"), folder("damage-copies"));
    let mut store = open(&home.join("memory.db"));
    store.write(&[record("a")]).unwrap();
    let policy = policy(&copies);
    let old = store.backup(&policy, PROFILE, None, 0).unwrap().path;
    let scribble = |path: &Path| {
        let mut bytes = fs::read(path).unwrap();
        bytes[4096..].fill(0xa5);
        fs::write(path, bytes).unwrap();
    };
    let cut = |path: &Path| fs::write(path, "").unwrap();
    // Whole and readable, but without an event the store has.
    let lose = |path: &Path| {
        let copy = rusqlite::Connection::open(path).unwrap();
        copy.execute("DELETE FROM event", []).unwrap();
    };
    for harm in [&scribble as &dyn Fn(&Path), &cut, &lose] {
        let refused = store.backup_with(&policy, PROFILE, None, 1, harm);
        assert_eq!(refused.unwrap_err(), CopyError::Damaged);
        assert_eq!(names(&copies).len(), 1);
        assert!(old.exists());
    }
    drop(store);
    remove(&home);
    remove(&copies);
}

#[test]
fn a_temporary_copy_that_stays_is_reported() {
    let (home, copies) = (folder("part-store"), folder("part-copies"));
    let store = open(&home.join("memory.db"));
    // A folder in its place cannot be removed as a file.
    let replace = |path: &Path| {
        fs::remove_file(path).unwrap();
        fs::create_dir(path).unwrap();
    };
    let refused = store.backup_with(&policy(&copies), PROFILE, None, 0, replace);
    assert_eq!(refused.unwrap_err(), CopyError::NotUndone(None));
    drop(store);
    for name in names(&copies) {
        fs::remove_dir(copies.join(name)).unwrap();
    }
    remove(&home);
    remove(&copies);
}

#[cfg(unix)]
fn fail_after_the_move() {
    let failure = io::ErrorKind::PermissionDenied.into();
    ads_private_dir::ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
}

/// Runs `act` before the removal that follows the one of the temporary name of a new copy.
#[cfg(unix)]
fn before_the_second_removal(act: impl FnOnce() + 'static) {
    let first = move || BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(Box::new(act)));
    BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(Box::new(first)));
}

#[cfg(unix)]
#[test]
fn a_temporary_copy_left_under_another_name_is_named() {
    let (home, copies) = (folder("left-store"), folder("left-copies"));
    let store = open(&home.join("memory.db"));
    fail_after_the_move();
    let refused = store.backup(&policy(&copies), PROFILE, None, 0);
    let Err(error @ CopyError::NotUndone(Some(left))) = refused else {
        panic!("{refused:?}");
    };
    assert!(error.to_string().contains(&left.to_string()));
    assert_eq!(names(&copies), [left.to_string()]);
    drop(store);
    remove(&home);
    remove(&copies);
}

#[cfg(unix)]
#[test]
fn an_old_file_left_under_another_name_is_in_the_report() {
    let (home, copies) = (folder("report-store"), folder("report-copies"));
    let store = open(&home.join("memory.db"));
    let policy = policy(&copies);
    // The rotation of an older copy.
    store.backup(&policy, PROFILE, None, 0).unwrap();
    before_the_second_removal(fail_after_the_move);
    let made = store.backup(&policy, PROFILE, None, 1).unwrap();
    assert_eq!((made.removed, made.rotated, made.left.len()), (0, false, 1));
    assert!(copies.join(made.left[0].to_string()).is_file());
    // An abandoned temporary copy.
    let part = copies.join(format!("{}.12-345.tmp", copy_name(2).unwrap()));
    let file = fs::File::create(part).unwrap();
    file.set_modified(SystemTime::now() - ABANDONED * 2)
        .unwrap();
    fail_after_the_move();
    let made = store.backup(&policy, PROFILE, None, 3).unwrap();
    assert_eq!((made.rotated, made.left.len()), (false, 1));
    assert!(copies.join(made.left[0].to_string()).is_file());
    drop(store);
    remove(&home);
    remove(&copies);
}

/// The identity of a listed file is only its own while the file is open.
#[cfg(target_os = "linux")]
#[test]
fn old_files_are_held_open_until_they_are_removed() {
    fn is_open(path: &Path) -> bool {
        let handles = fs::read_dir("/proc/self/fd").unwrap();
        let mut targets = handles.filter_map(|handle| fs::read_link(handle.ok()?.path()).ok());
        targets.any(|target| target == path)
    }
    let (home, copies) = (folder("open-store"), folder("open-copies"));
    let copies = copies.canonicalize().unwrap();
    let store = open(&home.join("memory.db"));
    let policy = policy(&copies);
    let held = std::rc::Rc::new(Cell::new(0));
    let look = |path: PathBuf| {
        let held = held.clone();
        move || held.set(held.get() + u32::from(is_open(&path)))
    };
    let old = store.backup(&policy, PROFILE, None, 0).unwrap().path;
    before_the_second_removal(look(old));
    assert_eq!(store.backup(&policy, PROFILE, None, 1).unwrap().removed, 1);
    assert_eq!(held.get(), 1, "rotation");
    let part = copies.join(format!("{}.12-345.tmp", copy_name(2).unwrap()));
    let file = fs::File::create(&part).unwrap();
    file.set_modified(SystemTime::now() - ABANDONED * 2)
        .unwrap();
    drop(file);
    let next = look(part.clone());
    BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(next)));
    store.backup(&policy, PROFILE, None, 3).unwrap();
    assert_eq!(held.get(), 2, "abandoned");
    drop(store);
    remove(&home);
    remove(&copies);
}

#[test]
fn old_temporary_copies_are_removed_and_other_files_stay() {
    let (home, copies) = (folder("old-store"), folder("old-copies"));
    let store = open(&home.join("memory.db"));
    let put = |name: &str, age: Duration| {
        let file = fs::File::create(copies.join(name)).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    };
    let old = ABANDONED + Duration::from_secs(60);
    let copy = "memory-backup-20250101T000000000Z.db";
    put(&format!("{copy}.12-345.tmp"), old);
    let strangers = [
        format!("{copy}.12-345.tmp.bak"),
        format!("{copy}.12.tmp"),
        format!("{copy}.a-345.tmp"),
        "memory-backup-old.db.12-345.tmp".to_owned(),
        "notes.12-345.tmp".to_owned(),
    ];
    strangers.iter().for_each(|name| put(name, old));
    // Another process may be writing it.
    let recent = format!("{copy}.12-346.tmp");
    put(&recent, Duration::ZERO);

    let made = store.backup(&policy(&copies), PROFILE, None, 0).unwrap();
    assert!(made.rotated);
    let mut kept = strangers.to_vec();
    kept.extend([recent, copy_name(0).unwrap()]);
    kept.sort();
    assert_eq!(names(&copies), kept);
    drop(store);
    remove(&home);
    remove(&copies);
}

/// Another process may remove the same old file, at any moment.
#[test]
fn an_old_temporary_copy_that_is_already_gone_counts_as_removed() {
    let path = folder("gone");
    let held = ControlDir::open_user_owned(&path, false).unwrap();
    let part = path.join("memory.db.12-345.tmp");
    let put = || {
        let file = fs::File::create(&part).unwrap();
        file.set_modified(SystemTime::now() - ABANDONED * 2)
            .unwrap();
    };
    // Between the list of the folder and the look at the file.
    put();
    let gone_first = |_: &str| {
        fs::remove_file(&part).unwrap();
        true
    };
    assert!(remove_abandoned(&held, gone_first, &mut Vec::new()));
    // Between that look and the removal.
    put();
    let gone = part.clone();
    BEFORE_REMOVE.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || fs::remove_file(gone).unwrap()));
    });
    assert!(remove_abandoned(&held, |_| true, &mut Vec::new()));
    assert!(BEFORE_REMOVE.with(|next| next.borrow().is_none()));
    assert!(!part.exists());
    // A folder cannot be removed as a file, and is not one that was left.
    fs::create_dir(&part).unwrap();
    assert!(remove_abandoned(&held, |_| true, &mut Vec::new()) && part.exists());
    fs::remove_dir(&part).unwrap();
    drop(held);
    remove(&path);
}

#[test]
fn the_temporary_copy_is_removed_only_once() {
    let (home, copies) = (folder("once-store"), folder("once-copies"));
    let store = open(&home.join("memory.db"));
    // A folder in its place cannot be removed as a file; a second try would run the next hook.
    let replace = |path: &Path| {
        // So that the copy is refused, and still has its temporary name.
        fs::write(path, "").unwrap();
        let path = path.to_owned();
        let first = move || {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(Box::new(|| ())));
        };
        BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(Box::new(first)));
    };
    let refused = store.backup_with(&policy(&copies), PROFILE, None, 0, replace);
    assert_eq!(refused.unwrap_err(), CopyError::NotUndone(None));
    let second = BEFORE_REMOVE.with(|next| next.borrow_mut().take());
    assert!(second.is_some(), "it was removed twice");
    drop(store);
    for name in names(&copies) {
        fs::remove_dir(copies.join(name)).unwrap();
    }
    remove(&home);
    remove(&copies);
}

/// The copy is written, checked, named and rotated in the folder that was checked.
#[test]
fn a_link_that_changes_during_the_copy_does_not_move_it() {
    let home = folder("link-store");
    let links = Links::new("link-copies");
    let store = open(&home.join("memory.db"));
    let policy = policy(&links.held);
    // Kept one copy: the older one leaves the folder that is held, and the other folder keeps its.
    let old = store.backup(&policy, PROFILE, None, 0).unwrap();
    let old = old.path.file_name().unwrap().to_owned();
    fs::copy(links.first.join(&old), links.second.join(&old)).unwrap();
    let made = store.backup_with(&policy, PROFILE, None, 1, |_| links.change());
    // Only Linux tells where the held folder is: elsewhere the copy is refused and undone.
    let kept = if !cfg!(target_os = "linux") {
        let refused = MemoryError::Storage(StorageError::Io);
        assert_eq!(made.unwrap_err(), refused.into());
        copy_name(0)
    } else {
        let made = made.unwrap();
        assert_eq!((made.removed, made.rotated), (1, true));
        assert!(made.path.is_file());
        copy_name(1)
    };
    assert_eq!(names(&links.first), [kept.unwrap()]);
    assert_eq!(names(&links.second), [copy_name(0).unwrap()]);
    drop(store);
    remove(&home);
}

/// Another folder may take the path at any step. The copy then follows the held folder or is
/// refused, and an older copy is judged by the file that would be removed.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_that_takes_the_path_during_the_copy_stays_untouched() {
    use crate::links::contents;
    let home = folder("replaced-store");
    let store = open(&home.join("memory.db"));
    let old = copy_name(0).unwrap();
    let (mut call, mut answers) = (0, [0, 0]);
    loop {
        call += 1;
        let links = Links::new("replaced-copies");
        let policy = policy(&links.first);
        let copy = store.backup(&policy, PROFILE, None, 0).unwrap().path;
        fs::rename(copy, links.second.join(&old)).unwrap();
        // Not a copy, so the rotation leaves it.
        fs::write(links.first.join(&old), "damaged").unwrap();
        let before = contents(&links.second);

        links.replace_after(call);
        let made = store.backup(&policy, PROFILE, None, 1);
        ads_private_dir::AFTER_REAL_PATH.with(|next| next.borrow_mut().take());
        if !links.moved().exists() {
            break;
        }
        assert_eq!(contents(&links.first), before, "{call}");
        let damaged = fs::read(links.moved().join(&old));
        assert_eq!(damaged.ok().as_deref(), Some(&b"damaged"[..]), "{call}");
        answers[usize::from(made.is_ok())] += 1;
        match made {
            Ok(made) => assert!(made.path.is_file(), "{call}"),
            Err(_) => assert_eq!(names(&links.moved()), [&*old], "{call}"),
        }
    }
    assert!(answers.iter().all(|count| *count > 0), "{answers:?}");
    drop(store);
    remove(&home);
}

/// A file that was there first is not one of the operation.
#[test]
fn a_file_that_has_the_temporary_name_stays() {
    let (home, copies) = (folder("taken-store"), folder("taken-copies"));
    let store = open(&home.join("memory.db"));
    BEFORE_CREATE.with(|next| {
        *next.borrow_mut() = Some(Box::new(|path| fs::write(path, "mine").unwrap()));
    });
    let refused = store.backup(&policy(&copies), PROFILE, None, 0);
    let kept = names(&copies);
    assert_eq!(kept.len(), 1, "{refused:?}");
    assert_eq!(fs::read(copies.join(&kept[0])).unwrap(), b"mine");
    assert_eq!(refused.unwrap_err(), CopyError::Exists);
    drop(store);
    remove(&home);
    remove(&copies);
}

/// One entry for the memory key.
#[derive(Default)]
struct OneKey(std::cell::RefCell<Option<Vec<u8>>>);

impl Vault for OneKey {
    fn store(&self, _: SecretName, secret: &Secret) -> Result<(), VaultError> {
        *self.0.borrow_mut() = Some(secret.expose().to_vec());
        Ok(())
    }
    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        self.0.borrow().clone().map(Secret::new).transpose()
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        *self.0.borrow_mut() = None;
        Ok(())
    }
}

/// A copy, its code, and the folders of the store and of the copy.
fn copy_with_code(label: &str) -> (PathBuf, Code, [PathBuf; 2]) {
    let home = folder(&format!("{label}-store"));
    let copies = folder(&format!("{label}-copies"));
    let mut store = open(&home.join("memory.db"));
    let vault = OneKey::default();
    let name = SecretName::MemoryKey;
    vault
        .store(name, &Secret::new(vec![7; 32]).unwrap())
        .unwrap();
    let new = store.create_recovery_code(&vault, name).unwrap();
    let code = Code::parse(&new.groups()).unwrap();
    store.confirm_recovery_code(&new, &code).unwrap();
    let policy = MemoryLayersPolicy::from_toml(&DEFAULT_POLICY.replace(
        "directory = \"\"",
        &format!("directory = '{}'", copies.display()),
    ));
    let copy = store.backup(&policy.unwrap(), PROFILE, None, 0);
    (copy.unwrap().path, code, [home, copies])
}

/// `restore_with` into an empty vault: its result and whether the key is there after it.
fn restored(
    from: &(PathBuf, Code, [PathBuf; 2]),
    target: &Path,
    flush: impl FnOnce(&ControlDir) -> io::Result<()>,
) -> (Result<Restored, CopyError>, bool) {
    let (copy, code, [home, _]) = from;
    let private = ControlDir::open_user_owned(home, false).unwrap();
    let vault = OneKey::default();
    let name = SecretName::MemoryKey;
    let result = restore_with(&private, copy, target, &vault, name, Some(code), flush);
    let stored = vault.0.borrow().is_some();
    (result, stored)
}

/// Only a file that is there keeps the key without a word.
#[test]
fn a_name_that_cannot_be_looked_at_is_reported_as_not_undone() {
    let from = copy_with_code("look");
    let folder = folder("look-restored");
    let look = |failure: Option<io::ErrorKind>| {
        restored(&from, &folder.join("memory.db"), move |_| {
            HAS_ENTRY_FAILURE.with(|next| *next.borrow_mut() = failure.map(io::Error::from));
            Err(io::Error::other("synthetic"))
        })
    };
    for failure in [io::ErrorKind::PermissionDenied, io::ErrorKind::Other] {
        let (result, stored) = look(Some(failure));
        assert_eq!(
            result.unwrap_err(),
            CopyError::NotUndone(None),
            "{failure:?}"
        );
        assert!(stored, "{failure:?}");
    }
    let (result, stored) = look(None);
    assert_eq!(
        result.unwrap_err(),
        MemoryError::Storage(StorageError::Io).into()
    );
    assert!(!stored);
    remove(&folder);
    from.2.iter().for_each(|folder| remove(folder));
}

/// The undoing removes the file that was restored, not another that has its name by then.
#[test]
fn a_file_that_replaced_the_restored_one_stays() {
    let from = copy_with_code("replaced");
    let folder = folder("replaced-restored");
    let target = folder.join("memory.db");
    let (result, stored) = restored(&from, &target, |_| {
        fs::remove_file(&target).unwrap();
        fs::write(&target, "mine").unwrap();
        Err(io::Error::other("synthetic"))
    });
    assert_eq!(fs::read(&target).ok().as_deref(), Some(&b"mine"[..]));
    assert_eq!(
        (result.unwrap_err(), stored),
        (CopyError::NotUndone(None), true)
    );
    remove(&folder);
    from.2.iter().for_each(|folder| remove(folder));
}

/// Only the database may depend on the key, not a file that SQLite keeps beside it.
#[test]
fn a_file_beside_the_database_does_not_keep_the_key() {
    let from = copy_with_code("beside");
    for suffix in ["-wal", "-shm", "-journal"] {
        let folder = folder("beside-restored");
        let beside = folder.join(format!("memory.db{suffix}"));
        let (result, stored) = restored(&from, &folder.join("memory.db"), |_| {
            fs::write(&beside, "mine").unwrap();
            Err(io::Error::other("synthetic"))
        });
        let failed = MemoryError::Storage(StorageError::Io);
        assert_eq!(result.unwrap_err(), failed.into(), "{suffix}");
        assert!(!stored, "{suffix}");
        assert_eq!(fs::read(&beside).unwrap(), b"mine");
        remove(&folder);
    }
    from.2.iter().for_each(|folder| remove(folder));
}

/// A file of the same name in the other folder is not the one that was restored.
#[test]
fn a_link_that_changes_during_the_restore_does_not_move_it() {
    let from = copy_with_code("link");
    for fails in [false, true] {
        let links = Links::new("link-restored");
        fs::write(links.second.join("memory.db"), "mine").unwrap();
        let (result, stored) = restored(&from, &links.held.join("memory.db"), |_| {
            links.change();
            let failure = Err(io::Error::other("synthetic"));
            if fails { failure } else { Ok(()) }
        });
        assert_eq!((result.is_err(), stored), (fails, !fails), "{result:?}");
        let expected: &[&str] = if fails { &[] } else { &["memory.db"] };
        assert_eq!(names(&links.first), expected);
        let other = fs::read(links.second.join("memory.db")).unwrap();
        assert_eq!(other, b"mine");
    }
    from.2.iter().for_each(|folder| remove(folder));
}

#[test]
fn the_key_stays_while_the_restored_file_does() {
    let (copy, code, [home, copies]) = copy_with_code("stays");
    let name = SecretName::MemoryKey;
    let private = ControlDir::open_user_owned(&home, false).unwrap();
    for removable in [true, false] {
        let restored = folder("stays-restored");
        let target = restored.join("memory.db");
        let vault = OneKey::default();
        let result = restore_with(&private, &copy, &target, &vault, name, Some(&code), |_| {
            if !removable {
                // A folder in its place cannot be removed as a file.
                fs::remove_file(&target).unwrap();
                fs::create_dir(&target).unwrap();
            }
            Err(io::Error::other("synthetic"))
        });
        let error = result.unwrap_err();
        assert_eq!(error == CopyError::NotUndone(None), !removable, "{error:?}");
        assert_eq!(target.exists(), !removable);
        assert_eq!(vault.0.borrow().is_some(), !removable);
        if !removable {
            fs::remove_dir(&target).unwrap();
        }
        remove(&restored);
    }
    // Windows does not remove a folder that is held.
    drop(private);
    remove(&home);
    remove(&copies);
}

/// The first restore stops where its lock on the key is neither exclusive nor shared, until the
/// second one is about to finish or is refused.
#[test]
fn a_second_restore_does_not_start_while_the_first_one_shares_the_key() {
    let (copy, _, [home, copies]) = copy_with_code("together");
    let targets = [folder("together-first"), folder("together-second")];
    let run = |target: &Path, flush: &dyn Fn()| {
        let private = ControlDir::open_user_owned(&home, false).unwrap();
        let vault = OneKey(Some(vec![7; 32]).into());
        let name = SecretName::MemoryKey;
        let target = target.join("memory.db");
        restore_with(&private, &copy, &target, &vault, name, None, |_| {
            flush();
            Ok(())
        })
    };
    let (start, started) = mpsc::channel::<()>();
    let (reach, reached) = mpsc::channel::<()>();
    let (resume, resumed) = mpsc::channel::<()>();
    let (first, second) = thread::scope(|scope| {
        let (run, second) = (&run, &targets[1]);
        let second = scope.spawn(move || {
            started.recv().unwrap();
            // Dropped at the end, so a refusal wakes the first one too.
            let reach = reach;
            run(second, &|| {
                reach.send(()).unwrap();
                let _ = resumed.recv();
            })
        });
        BETWEEN_LOCKS.with(|next| {
            *next.borrow_mut() = Some(Box::new(move || {
                start.send(()).unwrap();
                let _ = reached.recv();
            }));
        });
        let first = run(&targets[0], &|| ());
        drop(resume);
        (first, second.join().unwrap())
    });
    assert!(BETWEEN_LOCKS.with(|next| next.borrow().is_none()));
    assert!(first.is_ok(), "{first:?}");
    let busy = MemoryError::Storage(StorageError::Busy);
    assert_eq!(second.map(|done| done.events), Err(busy.into()));
    assert!(names(&targets[1]).is_empty());
    targets.iter().for_each(|folder| remove(folder));
    remove(&home);
    remove(&copies);
}

#[test]
fn a_store_that_changes_during_the_copy_is_copied_again() {
    let (home, copies) = (folder("change-store"), folder("change-copies"));
    let path = home.join("memory.db");
    let store = open(&path);
    let writer = std::cell::RefCell::new(open(&path));
    let tries = Cell::new(0);
    let change_once = |_: &Path| {
        tries.set(tries.get() + 1);
        if tries.get() == 1 {
            writer.borrow_mut().write(&[record("late")]).unwrap();
        }
    };
    let copy = store.backup_with(&policy(&copies), PROFILE, None, 0, change_once);
    assert_eq!((copy.unwrap().events, tries.get()), (1, 2));

    let change_always = |_: &Path| {
        tries.set(tries.get() + 1);
        let id = format!("late-{}", tries.get());
        writer.borrow_mut().write(&[record(&id)]).unwrap();
    };
    let copy = store.backup_with(&policy(&copies), PROFILE, None, 1, change_always);
    let busy = MemoryError::Storage(ads_storage::StorageError::Busy);
    assert_eq!(copy.unwrap_err(), CopyError::Memory(busy));
    assert_eq!(names(&copies).len(), 1);
    drop((store, writer));
    remove(&home);
    remove(&copies);
}

#[test]
fn a_name_is_never_taken_from_another_file() {
    let folder = folder("name");
    let held = ControlDir::open_user_owned(&folder, false).unwrap();
    let (part, target) = (folder.join("part"), folder.join("target"));
    let name_new = || name_new(&held, "part", "target");
    // A link that cannot be made keeps its cause and leaves nothing under the final name.
    let missing = MemoryError::Storage(StorageError::CantOpen);
    assert_eq!(name_new(), Err(missing.into()));
    assert!(!target.exists());
    drop(held.create_new_file("part").unwrap());
    fs::write(&part, "new").unwrap();
    fs::write(&target, "mine").unwrap();
    assert_eq!(name_new(), Err(CopyError::Exists));
    assert_eq!(fs::read(&target).unwrap(), b"mine");
    fs::remove_file(&target).unwrap();
    name_new().unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    drop(held);
    remove(&folder);
}

#[test]
fn only_a_disk_without_hard_links_is_reported_as_one() {
    let error = |code| link_error(io::Error::from_raw_os_error(code));
    // "Operation not permitted" on Linux.
    assert_eq!(error(1), CopyError::NoHardLink);
    // "The request is not supported" on Windows.
    #[cfg(windows)]
    assert_eq!(error(50), CopyError::NoHardLink);
    let unsupported = link_error(io::ErrorKind::Unsupported.into());
    assert_eq!(unsupported, CopyError::NoHardLink);
    let full = link_error(io::ErrorKind::StorageFull.into());
    assert_eq!(full, MemoryError::Storage(StorageError::Full).into());
    let denied = link_error(io::ErrorKind::PermissionDenied.into());
    assert_eq!(denied, MemoryError::NotPrivate.into());
}

#[test]
fn what_another_process_holds_for_a_moment_is_busy() {
    let held = if cfg!(windows) {
        StorageError::Busy
    } else {
        StorageError::Io
    };
    // Sharing violation, lock violation and pending deletion.
    for code in [32, 33, 303] {
        let error = io_error(io::Error::from_raw_os_error(code));
        assert_eq!(error, held.into(), "{code}");
    }
    let denied = io_error(io::ErrorKind::PermissionDenied.into());
    assert_eq!(denied, MemoryError::NotPrivate);
}

/// As `policy`, keeping `kept` copies.
#[cfg(unix)]
fn keeping(folder: &Path, kept: u32) -> MemoryLayersPolicy {
    let mut policy = policy(folder);
    policy.retention.backups_kept = kept;
    policy
}

/// A link and a socket cannot be opened on every system; neither is a copy.
#[cfg(target_os = "linux")]
#[test]
fn an_entry_that_is_not_a_plain_file_does_not_stop_the_rotation() {
    let (home, copies) = (folder("plain-store"), folder("plain-copies"));
    let store = open(&home.join("memory.db"));
    let policy = policy(&copies);
    store.backup(&policy, PROFILE, None, 0).unwrap();
    let link = copies.join(copy_name(1).unwrap());
    std::os::unix::fs::symlink("nowhere", &link).unwrap();
    let socket = copies.join(copy_name(2).unwrap());
    let _socket = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    ads_private_dir::PIN_BY_OPENING.set(true);
    let made = store.backup(&policy, PROFILE, None, 3).unwrap();
    ads_private_dir::PIN_BY_OPENING.set(false);
    assert_eq!((made.removed, made.rotated), (1, true));
    assert!(fs::symlink_metadata(&link).is_ok() && socket.exists());
    drop(store);
    remove(&home);
    remove(&copies);
}

/// However many copies there are, the rotation holds one at a time.
#[cfg(target_os = "linux")]
#[test]
fn the_rotation_holds_one_old_copy_at_a_time() {
    let (home, copies) = (folder("bound-store"), folder("bound-copies"));
    let copies = copies.canonicalize().unwrap();
    let store = open(&home.join("memory.db"));
    for now in 0..4 {
        store
            .backup(&keeping(&copies, 8), PROFILE, None, now)
            .unwrap();
    }
    let most = std::rc::Rc::new(Cell::new(0));
    let (seen, inside) = (most.clone(), copies.clone());
    let count = move || {
        let handles = fs::read_dir("/proc/self/fd").unwrap();
        let held = handles
            .filter_map(|handle| fs::read_link(handle.ok()?.path()).ok())
            .filter(|target| target.parent() == Some(inside.as_path()))
            .filter(|target| !target.ends_with(BACKUP_LOCK))
            .count();
        seen.set(held);
    };
    before_the_second_removal(count);
    let made = store.backup(&policy(&copies), PROFILE, None, 4).unwrap();
    assert_eq!((made.removed, made.rotated), (4, true));
    assert_eq!(most.get(), 1);
    drop(store);
    remove(&home);
    remove(&copies);
}

#[cfg(unix)]
#[test]
fn a_rollback_that_leaves_a_second_file_names_both() {
    let (home, copies) = (folder("both-store"), folder("both-copies"));
    let store = open(&home.join("memory.db"));
    fail_after_the_move();
    before_the_second_removal(fail_after_the_move);
    let error = store
        .backup(&policy(&copies), PROFILE, None, 0)
        .unwrap_err();
    let left = names(&copies);
    assert_eq!(left.len(), 2, "{left:?}");
    for name in left {
        assert!(error.to_string().contains(&name), "{name}: {error}");
    }
    drop(store);
    remove(&home);
    remove(&copies);
}

#[cfg(unix)]
#[test]
fn a_restore_reports_the_abandoned_copy_it_left() {
    let from = copy_with_code("abandoned");
    let folder = folder("abandoned-restored");
    let part = fs::File::create(folder.join("memory.db.12-345.tmp")).unwrap();
    part.set_modified(SystemTime::now() - ABANDONED * 2)
        .unwrap();
    fail_after_the_move();
    let (result, stored) = restored(&from, &folder.join("memory.db"), |_| Ok(()));
    let left = result.unwrap().left[0].to_string();
    assert!(folder.join(left).is_file() && stored);
    remove(&folder);
    from.2.iter().for_each(|folder| remove(folder));
}

/// The key that stays must not take the name of the file with it.
#[cfg(unix)]
#[test]
fn a_restore_keeps_the_left_name_when_the_key_stays() {
    let from = copy_with_code("named");
    let folder = folder("named-restored");
    fail_after_the_move();
    // Once the temporary name is about to go, the target can no longer be looked at.
    BEFORE_REMOVE.with(|next| {
        *next.borrow_mut() = Some(Box::new(|| {
            let failure = io::ErrorKind::Other.into();
            HAS_ENTRY_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        }));
    });
    let (result, stored) = restored(&from, &folder.join("memory.db"), |_| Ok(()));
    let Err(CopyError::NotUndone(Some(left))) = result else {
        panic!("{result:?}");
    };
    assert!(folder.join(left.to_string()).is_file() && stored);
    remove(&folder);
    from.2.iter().for_each(|folder| remove(folder));
}

#[test]
fn folders_with_the_same_label_are_different() {
    let (first, second) = (folder("same-label"), folder("same-label"));
    assert_ne!(first, second);
    remove(&first);
    remove(&second);
}

/// The second backup starts when the first copy has its name and nothing was rotated. It goes on
/// to the same point, and rotates only after the first one ended.
fn meet_before_the_rotation(path: &Path, other: &Path) {
    let copies = folder("meet-copies");
    let store = open(path);
    let run = |store: &Store, now| store.backup(&policy(&copies), PROFILE, None, now);
    let before_rotation = |act: Box<dyn FnOnce()>| {
        BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(act));
    };
    let (start, started) = mpsc::channel::<()>();
    let (reach, reached) = mpsc::channel::<()>();
    let (resume, resumed) = mpsc::channel::<()>();
    let (first, second) = thread::scope(|scope| {
        let run = &run;
        let second = scope.spawn(move || {
            started.recv().unwrap();
            before_rotation(Box::new(move || {
                reach.send(()).unwrap();
                let _ = resumed.recv();
            }));
            let made = run(&open(other), 1);
            // Dropped with the hook, so a refusal wakes the first one too.
            BEFORE_REMOVE.with(|next| next.borrow_mut().take());
            made
        });
        before_rotation(Box::new(move || {
            start.send(()).unwrap();
            let _ = reached.recv();
        }));
        let first = run(&store, 0);
        drop(resume);
        (first, second.join().unwrap())
    });
    assert_eq!(names(&copies), [copy_name(0).unwrap()]);
    let first = first.unwrap();
    assert!(first.path.exists());
    assert_eq!((first.removed, first.rotated), (0, true));
    let busy = MemoryError::Storage(StorageError::Busy);
    assert_eq!(second.map(|made| made.path), Err(busy.into()));

    assert_eq!(run(&store, 2).unwrap().removed, 1);
    assert_eq!(names(&copies), [copy_name(2).unwrap()]);
    assert!(copies.join(BACKUP_LOCK).is_file());
    drop(store);
    remove(&copies);
}

#[test]
fn two_backups_that_meet_before_the_rotation_leave_a_copy() {
    let home = folder("meet-store");
    let path = home.join("memory.db");
    meet_before_the_rotation(&path, &path);
    remove(&home);
}

/// A restored store takes the copies of the first one for its own.
#[test]
fn a_store_and_its_restored_copy_that_meet_leave_a_copy() {
    let from = copy_with_code("meet-first");
    let other = folder("meet-restored");
    let target = other.join("memory.db");
    restored(&from, &target, |_| Ok(())).0.unwrap();
    meet_before_the_rotation(&from.2[0].join("memory.db"), &target);
    remove(&other);
    from.2.iter().for_each(|folder| remove(folder));
}

/// An abandoned temporary copy of `name`, whose removal fails after the move.
#[cfg(unix)]
fn abandon(folder: &Path, name: &str) {
    let part = fs::File::create(folder.join(format!("{name}.12-345.tmp"))).unwrap();
    part.set_modified(SystemTime::now() - ABANDONED * 2)
        .unwrap();
    fail_after_the_move();
}

/// The error is `Exists` and names the file of `folder` that the cleaning left.
#[cfg(unix)]
#[track_caller]
fn assert_taken_and_left(error: &CopyError, folder: &Path) {
    let CopyError::WithLeft(cause, left) = error else {
        panic!("{error:?}");
    };
    assert_eq!((&**cause, left.len()), (&CopyError::Exists, 1));
    let left = left[0].to_string();
    assert!(folder.join(&left).is_file());
    assert!(error.to_string().contains(&left), "{error}");
}

#[cfg(unix)]
#[test]
fn a_backup_that_fails_still_names_the_abandoned_copy_it_left() {
    let (home, copies) = (folder("taken-store"), folder("taken-copies"));
    let store = open(&home.join("memory.db"));
    let policy = policy(&copies);
    store.backup(&policy, PROFILE, None, 0).unwrap();
    abandon(&copies, &copy_name(1).unwrap());
    let refused = store.backup(&policy, PROFILE, None, 0).unwrap_err();
    assert_taken_and_left(&refused, &copies);
    drop(store);
    remove(&home);
    remove(&copies);
}

#[cfg(unix)]
#[test]
fn a_restore_that_fails_still_names_the_abandoned_copy_it_left() {
    let from = copy_with_code("taken");
    let folder = folder("taken-restored");
    let target = folder.join("memory.db");
    fs::write(&target, "mine").unwrap();
    abandon(&folder, "memory.db");
    let (result, stored) = restored(&from, &target, |_| Ok(()));
    assert_taken_and_left(&result.unwrap_err(), &folder);
    assert!(!stored);
    assert_eq!(fs::read(&target).unwrap(), b"mine");
    remove(&folder);
    from.2.iter().for_each(|folder| remove(folder));
}
