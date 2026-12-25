//! What happens when a copy is damaged, or the store changes, while the copy is made.

use super::*;
use crate::store::Record;
use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY};
use ads_core::vault::{Secret, VaultError};
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use std::cell::Cell;
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

fn folder(name: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("ads-memory-{name}-{}-{stamp}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder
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
        assert_eq!(fs::read_dir(&copies).unwrap().count(), 1);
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
    assert_eq!(refused.unwrap_err(), CopyError::NotUndone);
    drop(store);
    for entry in fs::read_dir(&copies).unwrap() {
        fs::remove_dir(entry.unwrap().path()).unwrap();
    }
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
    let mut found: Vec<_> = fs::read_dir(&copies)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let mut kept = strangers.to_vec();
    kept.extend([recent, copy_name(0).unwrap()]);
    found.sort();
    kept.sort();
    assert_eq!(found, kept);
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

#[test]
fn the_key_stays_while_the_restored_file_does() {
    let (home, copies) = (folder("stays-store"), folder("stays-copies"));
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
    let copy = copy.unwrap().path;
    drop(store);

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
        assert_eq!(error == CopyError::NotUndone, !removable, "{error:?}");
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
    assert_eq!(fs::read_dir(&copies).unwrap().count(), 1);
    drop((store, writer));
    remove(&home);
    remove(&copies);
}

#[test]
fn a_name_comes_only_from_a_hard_link() {
    let folder = folder("name");
    let (part, target) = (folder.join("part"), folder.join("target"));
    // A link that cannot be made keeps its cause and leaves nothing under the final name.
    let missing = MemoryError::Storage(StorageError::CantOpen);
    assert_eq!(name_new(&part, &target), Err(missing.into()));
    assert!(!target.exists());
    fs::write(&part, "new").unwrap();
    fs::write(&target, "mine").unwrap();
    assert_eq!(name_new(&part, &target), Err(CopyError::Exists));
    assert_eq!(fs::read(&target).unwrap(), b"mine");
    fs::remove_file(&target).unwrap();
    name_new(&part, &target).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    remove(&folder);
}

#[test]
fn only_a_disk_without_hard_links_is_reported_as_one() {
    let error = |code| link_error(io::Error::from_raw_os_error(code));
    // "Operation not permitted" on Linux; "incorrect function" and "not supported" on Windows.
    assert_eq!(error(1), CopyError::NoHardLink);
    // On other systems, 50 is an error of its own.
    let on_50 = if cfg!(windows) {
        CopyError::NoHardLink
    } else {
        MemoryError::Storage(StorageError::Io).into()
    };
    assert_eq!(error(50), on_50);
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
