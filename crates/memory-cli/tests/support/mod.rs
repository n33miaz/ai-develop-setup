//! What the tests of the hook share. Every folder, key and text is synthetic.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ads_core::memory_layers::{DEFAULT_POLICY, MemoryLayersPolicy};
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::recovery::Code;
use ads_memory::store::{Filter, Record, Store};
use ads_memory_cli::hook::{MemoryKey, Outcome, POLICY_FILE, Reason, Setup, folder_rule, record};
use ads_private_dir::ControlDir;
use rusqlite::Connection;

pub const SENTINEL: &str = "heron-sentinel-phrase";
pub const FOLDER: &str = "C:/dev/app";
/// Kept folder `C:/dev`, excluded folder `C:/corp`, short wait.
pub const ISOLATION: &str = r#"
[isolation]
work_folders = ["C:/corp"]
capture_folders = ["C:/dev"]
"#;

#[derive(Default)]
pub struct FakeVault {
    pub key: Mutex<Option<Vec<u8>>>,
    pub broken: bool,
}

impl Vault for FakeVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        assert_eq!(name, SecretName::MemoryKey);
        *self.key.lock().unwrap() = Some(secret.expose().to_vec());
        Ok(())
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        assert_eq!(name, SecretName::MemoryKey);
        if self.broken {
            return Err(VaultError::Unavailable);
        }
        let key = self.key.lock().unwrap().clone();
        if key.is_none() {
            // Lets other hooks see the missing key too, as a slow vault would.
            std::thread::sleep(Duration::from_millis(20));
        }
        key.map(Secret::new).transpose()
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        unreachable!("the hook removes nothing from the vault")
    }
}

pub struct Fixture {
    pub root: PathBuf,
    pub home: PathBuf,
    pub vault: FakeVault,
}

impl Fixture {
    /// A private folder with the recorder on and `policy` after it.
    pub fn new(policy: &str) -> Self {
        let fixture = Self::empty();
        fixture.set_policy(policy);
        fixture
    }

    /// The recorder on, without a recovery code.
    pub fn set_policy(&self, policy: &str) {
        self.set_policy_with_code("off", policy);
    }

    /// The recorder on, with this value of `backup.recovery_code`.
    pub fn set_policy_with_code(&self, code: &str, policy: &str) {
        let copies = backup_folder(&self.root.join("copies"));
        let backup = format!("[backup]\n{copies}\nrecovery_code = \"{code}\"\n");
        let text = format!("[recorder]\nenabled = true\n{backup}{policy}");
        self.write(POLICY_FILE, text.as_bytes());
    }

    /// Makes a recovery code with the library and confirms it.
    pub fn confirm_code(&self) -> Code {
        let mut store = self.store();
        let new = store.create_recovery_code(&self.vault, SecretName::MemoryKey);
        let new = new.unwrap();
        let code = Code::parse(&new.groups()).unwrap();
        store.confirm_recovery_code(&new, &code).unwrap();
        code
    }

    /// Leaves the code as a program without confirmation stored it.
    pub fn take_the_confirmation_back(&self) {
        let store = Connection::open(self.database()).unwrap();
        let sql = "UPDATE recovery SET sealed = substr(sealed, 2)";
        assert_eq!(store.execute(sql, []).unwrap(), 1);
    }

    pub fn empty() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hook-{}-{stamp}-{next}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let home = root.join("ads");
        ControlDir::open_user_owned(&home, true).unwrap();
        Self {
            root,
            home,
            vault: FakeVault::default(),
        }
    }

    pub fn folder(&self) -> ControlDir {
        ControlDir::open_user_owned(&self.home, false).unwrap()
    }

    pub fn write(&self, name: &str, bytes: &[u8]) {
        self.folder().publish(name, bytes).unwrap();
    }

    pub fn hook(&self, payload: &str) -> Outcome {
        self.hook_as("claude", payload.as_bytes())
    }

    pub fn hook_as(&self, tool: &str, mut payload: &[u8]) -> Outcome {
        let setup = Setup {
            home: &self.home,
            vault: &self.vault,
        };
        record(&setup, tool, &mut payload)
    }

    pub fn database(&self) -> PathBuf {
        self.home.join("memory.db")
    }

    pub fn store(&self) -> Store {
        let key = self.vault.key.lock().unwrap().clone().unwrap();
        let key = MemoryKey::new(key.try_into().unwrap());
        let normalize = folder_rule(
            MemoryLayersPolicy::from_toml(DEFAULT_POLICY)
                .unwrap()
                .into(),
        );
        let wait = Duration::from_secs(5);
        Store::open(
            &self.database(),
            &self.folder(),
            Box::new(key),
            normalize,
            wait,
        )
        .unwrap()
    }

    pub fn stored(&self) -> Vec<Record> {
        self.store().page(&Filter::default(), None, 1000).unwrap()
    }

    /// Names of the files in the spool.
    pub fn spooled(&self) -> Vec<String> {
        let folder = self.home.join(ads_memory_cli::spool::FOLDER);
        let entries = fs::read_dir(folder).into_iter().flatten();
        entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

/// The line of the policy that names the folder of the copies.
pub fn backup_folder(path: &Path) -> String {
    path_line("directory", path)
}

/// A line of the policy with a path, whatever characters it has.
pub fn path_line(key: &str, path: &Path) -> String {
    format!("{key} = {}", toml::Value::from(path.to_str().unwrap()))
}

/// The counter of `reason`, which has to be readable.
pub fn lost(home: &ControlDir, reason: Reason) -> u64 {
    ads_memory_cli::hook::lost(home, reason).unwrap()
}

/// Files below `folder` with `needle` in their name or content.
pub fn holding(folder: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(holding(&path, needle));
        } else {
            let bytes = fs::read(&path).unwrap();
            let named = path.file_name().unwrap().to_string_lossy().contains(needle);
            let mut windows = bytes.windows(needle.len());
            if named || windows.any(|part| part == needle.as_bytes()) {
                found.push(path);
            }
        }
    }
    found
}

/// A prompt written in `folder`.
pub fn prompt(folder: &str, text: &str) -> String {
    serde_json::json!({
        "session_id": "session-1",
        "cwd": folder,
        "hook_event_name": "UserPromptSubmit",
        "prompt": text,
    })
    .to_string()
}
