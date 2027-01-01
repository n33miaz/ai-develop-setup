use std::{fs, io::Read, path::Path, sync::Arc};

use ads_contracts::CommonIdV1;
use ads_core::gate::{GatePolicy, HostFacts};
use ads_core::vault::{Secret, SecretName, Vault};
use ads_private_dir::ControlDir;
use ads_storage::{
    StorageError,
    cipher::{CipherError, KeyId, KeyProvider, SecretKey},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    approvals::{ApprovalDesk, ApprovalOwner},
    audit::{HeldLock, ProductLog, ProductLogError},
    gate::{SessionGate, unreachable_workdir_spellings, workdir_spellings},
    queue::{LocalQueue, QueueOpenError, QueueOwner},
    tool_launcher::Workdir,
};

const IDENTITIES: &str = "local-identities.toml";
const MAX_IDENTITY_BYTES: u64 = 1024;

#[derive(Debug)]
pub(crate) enum IdentityError {
    Unreadable,
    Invalid,
    Missing,
    Random,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocalIdentities {
    pub(crate) queue_id: CommonIdV1,
    owner_id: CommonIdV1,
    device_id: CommonIdV1,
}

impl LocalIdentities {
    pub(crate) fn load(dir: &ControlDir, first_use: bool) -> Result<Self, IdentityError> {
        let mut contents = String::new();
        match dir.open_private_file(IDENTITIES) {
            Ok(file) => {
                file.take(MAX_IDENTITY_BYTES + 1)
                    .read_to_string(&mut contents)
                    .map_err(|_| IdentityError::Invalid)?;
                if contents.len() as u64 > MAX_IDENTITY_BYTES {
                    return Err(IdentityError::Invalid);
                }
                toml::from_str(&contents).map_err(|_| IdentityError::Invalid)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !first_use {
                    return Err(IdentityError::Missing);
                }
                let ids = Self {
                    queue_id: random_id()?,
                    owner_id: random_id()?,
                    device_id: random_id()?,
                };
                let contents = toml::to_string(&ids).map_err(|_| IdentityError::Invalid)?;
                dir.publish(IDENTITIES, contents.as_bytes())
                    .map_err(|_| IdentityError::Unreadable)?;
                Ok(ids)
            }
            Err(_) => Err(IdentityError::Unreadable),
        }
    }
}

fn random_id() -> Result<CommonIdV1, IdentityError> {
    use std::fmt::Write;
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| IdentityError::Random)?;
    let mut id = String::with_capacity(32);
    for byte in bytes {
        write!(id, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(CommonIdV1::new(id).expect("hexadecimal id is valid"))
}

pub(crate) fn first_use(path: &Path, vault: &impl Vault) -> Result<bool, StorageError> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut candidate = path.as_os_str().to_owned();
        candidate.push(suffix);
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for name in [SecretName::AuditDatabase, SecretName::AuditAnchor] {
        if vault
            .read(name)
            .map_err(|_| StorageError::AnchorUnavailable)?
            .is_some()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) struct VaultKeys(Secret);

impl VaultKeys {
    pub(crate) fn load(vault: &impl Vault, first_use: bool) -> Result<Self, StorageError> {
        let name = SecretName::StorageKey;
        match vault.read(name).map_err(|_| StorageError::KeyUnavailable)? {
            Some(secret) if secret.expose().len() == 32 => Ok(Self(secret)),
            Some(_) => Err(StorageError::WrongKey),
            None if first_use => {
                let mut bytes = Zeroizing::new(vec![0; 32]);
                getrandom::fill(&mut bytes).map_err(|_| CipherError::Random)?;
                let secret = Secret::new(std::mem::take(&mut *bytes))
                    .map_err(|_| StorageError::KeyUnavailable)?;
                vault
                    .store(name, &secret)
                    .map_err(|_| StorageError::KeyUnavailable)?;
                Ok(Self(secret))
            }
            None => Err(StorageError::KeyUnavailable),
        }
    }
}

impl KeyProvider for VaultKeys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let id = KeyId::new(SecretName::StorageKey.as_str().as_ref())?;
        let key = self.by_id(&id)?;
        Ok((id, key))
    }

    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        let name = SecretName::StorageKey;
        if id.as_str() != name.as_str() {
            return Err(CipherError::KeyUnavailable);
        }
        let bytes = self
            .0
            .expose()
            .try_into()
            .map_err(|_| CipherError::KeyUnavailable)?;
        Ok(SecretKey::new(bytes))
    }
}

#[derive(Debug)]
pub(crate) enum StartupError {
    Audit(ProductLogError),
    /// The daemon goes on without its controls, and its runtime lock keeps the recovery out.
    AnchorMismatch(HeldLock),
    Identity(IdentityError),
    Queue(QueueOpenError),
    GateConfiguration,
}

impl std::fmt::Display for StartupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Audit(ProductLogError::Storage(error)) => write!(f, "{error}"),
            Self::AnchorMismatch(_) => write!(f, "{}", StorageError::AnchorMismatch),
            Self::Audit(ProductLogError::State(_)) => f.write_str("invalid audit product paths"),
            Self::Identity(error) => write!(f, "local identities: {error:?}"),
            Self::Queue(QueueOpenError::Storage(error)) => write!(f, "queue: {error}"),
            Self::Queue(error) => write!(f, "queue history could not be restored: {error:?}"),
            Self::GateConfiguration => f.write_str("invalid approval gate configuration"),
        }
    }
}

impl From<ProductLogError> for StartupError {
    fn from(error: ProductLogError) -> Self {
        Self::Audit(error)
    }
}

impl From<StorageError> for StartupError {
    fn from(error: StorageError) -> Self {
        Self::Audit(error.into())
    }
}

pub(crate) fn controls(
    log: ProductLog,
    ids: LocalIdentities,
    workdirs: &[Workdir],
    max_list_bytes: usize,
) -> Result<(Arc<LocalQueue>, Arc<ApprovalDesk>), StartupError> {
    let gates = gates(&log, workdirs)?;
    let now = crate::events::now_ts().map_err(|_| StorageError::InvalidEvent)?;
    let now = ads_core::gate::Timestamp::new(now).map_err(|_| StorageError::InvalidEvent)?;
    let skipped = log.log()?.fail_open_actions(now, || {
        let id = crate::events::new_id().map_err(|_| StorageError::InvalidEvent)?;
        ads_core::gate::Ulid::new(id).map_err(|_| StorageError::InvalidEvent)
    })?;
    for (action_id, reason) in skipped {
        crate::diagnostic::warn(format_args!(
            "open action {action_id} left open at startup: {}",
            reason.code()
        ));
    }
    let queue = LocalQueue::bind_or_pending(
        log.shared_log(),
        ids.queue_id,
        QueueOwner {
            owner_id: ids.owner_id.clone(),
            device_id: ids.device_id.clone(),
        },
        log.busy_timeout(),
    )
    .map_err(StartupError::Queue)?;
    let approvals = ApprovalDesk::new(
        log,
        gates,
        ApprovalOwner {
            owner_id: ids.owner_id,
            device_id: ids.device_id,
        },
        max_list_bytes,
    );
    Ok((Arc::new(queue), Arc::new(approvals)))
}

/// The shipped gate rules, bound to the home folder of this user.
pub(crate) fn default_gate_policy() -> Result<GatePolicy, StartupError> {
    let home = std::env::home_dir().ok_or(StartupError::GateConfiguration)?;
    let user_home = home.to_str().ok_or(StartupError::GateConfiguration)?;
    GatePolicy::defaults(&HostFacts { user_home }).map_err(|_| StartupError::GateConfiguration)
}

fn gates(log: &ProductLog, workdirs: &[Workdir]) -> Result<Vec<SessionGate>, StartupError> {
    if workdirs.is_empty() {
        return Ok(Vec::new());
    }
    let policy = default_gate_policy()?;
    let mut roots = Vec::new();
    let mut gates = Vec::new();
    for dir in workdirs {
        let spellings = if dir.unavailable {
            unreachable_workdir_spellings(&dir.path)
        } else {
            workdir_spellings(&dir.path)
        };
        for root in spellings.map_err(|_| StartupError::GateConfiguration)? {
            // Available gates still protect the quarantines of unavailable work roots.
            if !roots.contains(&root) {
                roots.push(root.clone());
            }
            if !dir.unavailable && !gates.iter().any(|(served, _)| served == &root) {
                gates.push((root, &dir.path));
            }
        }
    }
    gates
        .into_iter()
        .map(|(root, fence)| {
            SessionGate::new(root, roots.clone(), policy.clone(), log, fence)
                .map_err(|_| StartupError::GateConfiguration)
        })
        .collect()
}
