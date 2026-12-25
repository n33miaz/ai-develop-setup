//! What happens when a copy is damaged, or the store changes, while the copy is made.

use super::*;
use crate::store::Record;
use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY};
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
    // "Operation not permitted" on Linux and "incorrect function" on Windows.
    assert_eq!(error(1), CopyError::NoHardLink);
    let unsupported = link_error(io::ErrorKind::Unsupported.into());
    assert_eq!(unsupported, CopyError::NoHardLink);
    let full = link_error(io::ErrorKind::StorageFull.into());
    assert_eq!(full, MemoryError::Storage(StorageError::Full).into());
    let denied = link_error(io::ErrorKind::PermissionDenied.into());
    assert_eq!(denied, MemoryError::NotPrivate.into());
}
