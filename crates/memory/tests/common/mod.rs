//! A synthetic store, policy and clock for the retention, health and copy tests.
#![allow(dead_code)]

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::backup::{CopyError, KeyEntry, Restored, restore};
use ads_memory::store::{MemoryError, Normalize, Record, Store};
use ads_private_dir::ControlDir;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub const DAY: i64 = 86_400_000;
/// 2026-01-15T08:00:00.000Z
pub const NOW: i64 = 1_768_464_000_000;
pub const SENTINEL: &str = "heron-sentinel-phrase";
/// Stands for the user profile; no test folder is inside it.
pub const PROFILE: &str = if cfg!(windows) {
    r"C:\no-such-profile"
} else {
    "/no-such-profile"
};

pub struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((
            KeyId::new(&SecretName::MemoryKey.as_str())?,
            SecretKey::new(&[7; 32]),
        ))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[7; 32]))
    }
}

pub fn private_folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("copy-{}-{stamp}-{next}", std::process::id()));
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder
}

/// The private folder of the program, apart from the folder of the store.
fn home() -> ControlDir {
    ControlDir::open_user_owned(&private_folder(), false).unwrap()
}

fn absolute() -> Normalize {
    Box::new(|folder| folder.starts_with('/').then(|| folder.to_owned()))
}

pub fn try_open(path: &Path) -> Result<Store, MemoryError> {
    open_as(Store::open, path, Box::new(Keys))
}

/// `Store::open` or `Store::open_existing`.
pub type Open = fn(
    &Path,
    &ControlDir,
    Box<dyn KeyProvider + Send>,
    Normalize,
    Duration,
) -> Result<Store, MemoryError>;

pub fn open_as(
    open: Open,
    path: &Path,
    keys: Box<dyn KeyProvider + Send>,
) -> Result<Store, MemoryError> {
    open(path, &home(), keys, absolute(), Duration::from_secs(10))
}

pub fn open(path: &Path) -> Store {
    try_open(path).unwrap()
}

/// The key of `Keys`, which nothing replaces.
struct KeyVault;

impl Vault for KeyVault {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        panic!("stored")
    }
    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        Secret::new(vec![7; 32]).map(Some)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        panic!("removed")
    }
}

/// Restores a copy with the key of its store.
pub fn restore_to(copy: &Path, target: &Path) -> Result<Restored, CopyError> {
    let entry = KeyEntry {
        vault: &KeyVault,
        name: SecretName::MemoryKey,
        key_id: "memory-key",
        admits: &|_| false,
    };
    restore(&home(), copy, target, &entry, None)
}

pub fn record(id: &str, time_ms: i64, imported: bool) -> Record {
    Record {
        id: id.into(),
        session: "session-1".into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms,
        imported,
        folder: Some("/work/heron".into()),
        title: SENTINEL.into(),
        body: SENTINEL.repeat(40),
    }
}

/// The default policy with some lines replaced; each one must exist.
pub fn policy(changes: &[(&str, &str)]) -> MemoryLayersPolicy {
    let mut text = DEFAULT_POLICY.to_owned();
    for (old, new) in changes {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        text = text.replace(old, new);
    }
    MemoryLayersPolicy::from_toml(&text).unwrap()
}

/// The line that sets the backup folder.
pub fn directory(folder: &Path) -> String {
    format!("directory = '{}'", folder.display())
}

/// The names in a folder, without the lock of a backup.
pub fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let name = |entry: std::io::Result<fs::DirEntry>| entry.unwrap().file_name();
    let mut names: Vec<_> = entries.map(|e| name(e).into_string().unwrap()).collect();
    names.retain(|name| name != "memory-backup.lock");
    names.sort();
    names
}

/// A file with the name of a temporary copy of `name`, older than any copy takes to write.
pub fn old_neighbor(folder: &Path, name: &str) -> PathBuf {
    let path = folder.join(format!("{name}.12-345.tmp"));
    fs::write(&path, "mine").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(old).unwrap();
    path
}
