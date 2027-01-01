use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use ads_core::vault::VaultError;
use ads_storage::cipher::{CipherError, KeyId, SecretKey};

use super::*;

#[path = "audit_tests/anchor_edges.rs"]
mod anchor_edges;
#[path = "audit_tests/anchors.rs"]
mod anchors;
#[path = "audit_tests/database_paths.rs"]
mod database_paths;
#[cfg(windows)]
#[path = "audit_tests/database_pin.rs"]
mod database_pin;
#[path = "audit_tests/file_execution.rs"]
mod file_execution;
#[path = "audit_tests/local_product.rs"]
mod local_product;
#[path = "audit_tests/locks.rs"]
mod locks;
#[path = "audit_tests/organize.rs"]
mod organize;
#[path = "audit_tests/product_state.rs"]
mod product_state;
#[path = "audit_tests/walk_mutation.rs"]
mod walk_mutation;
#[path = "audit_tests/workdirs.rs"]
mod workdirs;

#[path = "audit_tests/gate_mutation.rs"]
mod gate_mutation;

#[derive(Clone, Default)]
struct MemoryVault(Arc<Mutex<BTreeMap<String, Secret>>>);

impl Vault for MemoryVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.0.lock().unwrap().insert(
            name.as_str().into_owned(),
            Secret::new(secret.expose().to_vec())?,
        );
        Ok(())
    }

    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        self.0
            .lock()
            .unwrap()
            .get(name.as_str().as_ref())
            .map(|secret| Secret::new(secret.expose().to_vec()))
            .transpose()
    }

    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        assert_eq!(
            name,
            SecretName::StorageKey,
            "the audit anchor must never be removed"
        );
        self.0.lock().unwrap().remove(name.as_str().as_ref());
        Ok(())
    }
}

struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let id = KeyId::new("audit-key")?;
        let key = self.by_id(&id)?;
        Ok((id, key))
    }

    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        if *id != KeyId::new("audit-key")? {
            return Err(CipherError::KeyUnavailable);
        }
        Ok(SecretKey::new(&[17; 32]))
    }
}

struct Fixture {
    path: PathBuf,
    directories: Vec<PathBuf>,
}

impl Fixture {
    fn new(name: &str, subdirs: &[&str]) -> Self {
        let worktree = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let root = worktree.join(".test-tmp");
        fs::create_dir_all(&root).unwrap();
        assert_eq!(root.canonicalize().unwrap(), root);
        let mut unique = [0_u8; 16];
        getrandom::fill(&mut unique).unwrap();
        let path = root.join(format!("{name}-{:032x}", u128::from_be_bytes(unique)));
        ads_private_dir::create_dir(&path, &ads_private_dir::Identity::current().unwrap()).unwrap();
        let directories = subdirs.iter().map(|subdir| path.join(subdir)).collect();
        Self { path, directories }
    }

    fn track_staging(&mut self, report: &ads_adapter_fs::Report) {
        let directories = report
            .staging
            .iter()
            .rev()
            .filter(|entry| {
                entry.what == ads_adapter_fs::Scaffold::Folder
                    && matches!(
                        entry.status,
                        ads_adapter_fs::Laid::Made | ads_adapter_fs::Laid::Unconfirmed { .. }
                    )
            })
            .filter_map(|entry| Path::new(&entry.path).canonicalize().ok())
            .filter(|path| path != &self.path && path.starts_with(&self.path));
        self.directories.splice(..0, directories);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.path.canonicalize().as_ref().ok() != Some(&self.path) {
            return;
        }
        for dir in self.directories.iter().chain([&self.path]) {
            if dir.canonicalize().as_ref().ok() != Some(dir) {
                continue;
            }
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if let Ok(kind) = entry.file_type() {
                        if kind.is_file() {
                            let _ = fs::remove_file(entry.path());
                        } else if kind.is_symlink() {
                            #[cfg(windows)]
                            {
                                use std::os::windows::fs::FileTypeExt;
                                if kind.is_symlink_dir() {
                                    let _ = fs::remove_dir(entry.path());
                                    continue;
                                }
                            }
                            let _ = fs::remove_file(entry.path());
                        }
                    }
                }
            }
            let _ = fs::remove_dir(dir);
        }
    }
}

impl std::ops::Deref for Fixture {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

fn fixture() -> Fixture {
    Fixture::new(
        "audit-anchor",
        &[
            "absent",
            "ads",
            "custom",
            "first",
            "moved",
            "old",
            "private",
            "profile/ads",
            "profile",
            "second",
            "work/private",
            "work",
        ],
    )
}

#[test]
fn audit_fixture_removes_its_listed_directories() {
    let sibling = fixture();
    let keep = sibling.join("keep");
    fs::write(&keep, b"keep").unwrap();
    let folder = fixture();
    let path = folder.to_path_buf();
    let database = folder.join("private").join("audit.db");
    drop(
        open_configured(
            &database,
            &configured_for(&database),
            &MemoryVault::default(),
        )
        .unwrap(),
    );
    drop(folder);
    assert!(!path.exists(), "fixture remained at {path:?}");
    assert_eq!(fs::read(keep).unwrap(), b"keep");
}

fn open_with(path: &Path, vault: &MemoryVault, canonical: bool) -> Result<EventLog, StorageError> {
    let anchor = VaultAnchor::new(vault.clone(), &normalized_path(path)?, canonical)?;
    EventLog::open(
        path,
        &StorageConfig::defaults(),
        Box::new(Keys),
        Box::new(anchor),
    )
}

fn event(seq: u64) -> ads_contracts::EventEnvelopeV1 {
    serde_json::from_value(serde_json::json!({
        "id": format!("01J{seq:023}"),
        "type": "urn:ads:event:task.noted:1",
        "ts": "2026-11-19T12:00:00Z",
        "stream": "task/t1",
        "seq": seq,
        "actor": {"kind": "device", "id": "test-device"},
        "cause": null,
        "data_class": "private",
        "data": {}
    }))
    .unwrap()
}

struct LocalFixture {
    root: Fixture,
    storage: StorageConfig,
    vault: Arc<TestVault>,
}

impl LocalFixture {
    fn new() -> Self {
        let root = Fixture::new("local-product", &["vault", "audit"]);
        let database = root.path.join("audit/audit.db");
        let storage = StorageConfig::from_toml_str(&format!(
            "audit_database_path = {}",
            serde_json::to_string(&database).unwrap()
        ))
        .unwrap();
        Self {
            root,
            storage,
            vault: Arc::new(TestVault::default()),
        }
    }

    fn open(
        &self,
    ) -> Result<(ProductLog, crate::product::LocalIdentities), crate::product::StartupError> {
        open_local_product_in(
            &self.root.path.join("vault"),
            &self.storage,
            self.vault.clone(),
            None,
            &[],
        )
    }

    fn identities(&self) -> PathBuf {
        self.root.path.join("vault/local-identities.toml")
    }
}

/// Creates a link at `link` to the folder `target`: a junction on Windows.
fn link_folder(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Removes a link made by [`link_folder`], never what it points to.
fn unlink_folder(link: &Path) {
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
}

/// An in-memory vault whose stores can be made to fail, now or after a number of them:
/// a refused store refuses the append that publishes the anchor.
#[derive(Clone, Default)]
pub(crate) struct TestVault {
    vault: MemoryVault,
    /// Stores still accepted; `usize::MAX` (the default after `accept_all`) never fails.
    accepted: Arc<std::sync::atomic::AtomicUsize>,
    armed: Arc<std::sync::atomic::AtomicBool>,
    /// Stores still to refuse before the others are accepted again.
    refused: Arc<std::sync::atomic::AtomicUsize>,
}

impl TestVault {
    /// Accepts `stores` more stores, then refuses every other one.
    pub(crate) fn fail_after(&self, stores: usize) {
        use std::sync::atomic::Ordering;
        self.accepted.store(stores, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
    }

    /// Refuses the next `stores` stores and accepts the ones after them.
    pub(crate) fn refuse_next(&self, stores: usize) {
        self.refused
            .store(stores, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn accept_all(&self) {
        self.armed.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Vault for TestVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        use std::sync::atomic::Ordering;
        if self
            .refused
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(VaultError::Unavailable);
        }
        if self.armed.load(Ordering::SeqCst)
            && self
                .accepted
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_err()
        {
            return Err(VaultError::Unavailable);
        }
        self.vault.store(name, secret)
    }

    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        self.vault.read(name)
    }

    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        self.vault.remove(name)
    }
}

pub(super) fn product_log(root: &Path, storage: &str, vault: &TestVault) -> ProductLog {
    let database = root.join("audit").join("audit.db");
    let config = StorageConfig::from_toml_str(&format!(
        "audit_database_path = {}\n{storage}",
        serde_json::to_string(&database).unwrap()
    ))
    .unwrap();
    open_product_in(
        &root.join("vault"),
        &database,
        &config,
        Box::new(Keys),
        vault.clone(),
        None,
        &[],
    )
    .unwrap()
}

fn configured_for(path: &Path) -> StorageConfig {
    StorageConfig::from_toml_str(&format!(
        "audit_database_path = {}",
        serde_json::to_string(path).unwrap()
    ))
    .unwrap()
}

fn open_configured(
    path: &Path,
    config: &StorageConfig,
    vault: &MemoryVault,
) -> Result<EventLog, StorageError> {
    let (path, anchor) = canonical_anchor(path, config, true, vault.clone(), &[])?;
    EventLog::open(&path, config, Box::new(Keys), Box::new(anchor))
}
