//! Receives one event from a tool. Never fails, so the tool's session goes on, and prints only that
//! the private folder is refused.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::ops::Deref;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ads_core::memory_event::MemoryEvent;
use ads_core::memory_layers::{
    BACKUP_DIRECTORY_ERRORS, CaptureDecision, CaptureEvent, DEFAULT_POLICY, DropReason,
    MemoryLayersPolicy, RecoveryCode,
};
use ads_core::vault::{Secret, SecretName, Vault};
use ads_memory::lock::{self, KEY_LOCK, patiently};
use ads_memory::store::{
    MemoryError, Normalize, Record, STORE_FILE, Store, check_place, default_path,
};
use ads_private_dir::{ControlDir, is_held};
use ads_storage::StorageError;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::spool;

/// What to say when the private folder of the user is refused.
pub(crate) const FOLDER_REFUSED: &str = "only your account may have access to the data folder";
/// Largest payload read from the tool; a larger one is dropped.
pub const MAX_INPUT_BYTES: usize = 8 << 20;
/// What is still read of a payload that is too large, so that the tool can finish writing it.
const MAX_DISCARDED_BYTES: u64 = 256 << 20;
/// The user's own values over the default policy, in the private folder of the user.
pub const POLICY_FILE: &str = "memory-layers.toml";
/// One little-endian 64-bit counter for each [`Reason`]. No content.
const DROPS_FILE: &str = "memory-drops";
/// Passes of the redaction and the cut until the text stays the same; two are usual.
const MAX_PASSES: usize = 8;

/// Why an event was lost. The order is the format of the counter file: new reasons go at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    PolicyInvalid,
    ToolUnknown,
    InputTooLarge,
    InputInvalid,
    FolderMissing,
    WorkFolder,
    FolderNotAllowed,
    CitesWorkFolder,
    VaultUnavailable,
    StoreFailed,
    StoreBusy,
    SpoolFull,
    SpoolFailed,
    SpoolUnreadable,
    KindNotCaptured,
}

/// What happened to the event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The recorder is off or waits for a recovery code, or the adapter does not know this kind of
    /// event.
    Ignored,
    /// The private folder exists, but another account may reach it or it cannot be opened, so the
    /// policy in it is not read and nothing is counted.
    FolderRefused,
    Dropped(Reason),
    Stored,
    /// The store was busy; a later hook stores the event.
    Spooled,
}

/// The tools whose events are recorded, each defined by its adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Claude,
    Codex,
}

impl Tool {
    pub(crate) const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Claude => ads_adapter_claude::HARNESS_ID,
            Self::Codex => ads_adapter_codex::HARNESS_ID,
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.id() == id)
    }

    /// The names that the tool gives to the events that may produce `kind`.
    pub(crate) fn native_events(self, kind: CaptureEvent) -> Vec<&'static str> {
        match self {
            Self::Claude => ads_adapter_claude::native_events(kind).collect(),
            Self::Codex => ads_adapter_codex::native_events(kind).collect(),
        }
    }
}

/// What the hook works with. `home` is the private folder of the user.
pub struct Setup<'a> {
    pub home: &'a Path,
    pub vault: &'a dyn Vault,
}

/// Runs the hook body; even a panic ends in silence with exit code 0.
pub fn shielded(body: impl FnOnce()) -> ExitCode {
    panic::set_hook(Box::new(|_| {}));
    let _ = panic::catch_unwind(AssertUnwindSafe(body));
    ExitCode::SUCCESS
}

pub fn run(args: &[OsString]) {
    // First of all, or the tool would see a closed pipe.
    let input = read_input(&mut io::stdin().lock());
    let Some(home) = user_home() else {
        return;
    };
    let setup = Setup {
        home: &home,
        vault: &ads_adapter_vault::OsVault,
    };
    let tool = match args {
        [name, tool] if name == "--tool" => tool.to_str().unwrap_or_default(),
        _ => "",
    };
    if judge(&setup, tool, input) == Outcome::FolderRefused {
        // Never on the standard output, which a tool may give to its model.
        let _ = writeln!(
            io::stderr(),
            "ads-memory: {FOLDER_REFUSED}; nothing is recorded"
        );
    }
}

/// The private folder of the user, as the environment names it.
pub(crate) fn user_home() -> Option<PathBuf> {
    let store = default_path(|name| std::env::var_os(name)).ok()?;
    store.parent().map(Path::to_path_buf)
}

/// Reads one payload and records its event if the policy keeps it. A lost event is counted, unless
/// another process holds the folder.
pub fn record(setup: &Setup<'_>, tool: &str, input: &mut dyn Read) -> Outcome {
    judge(setup, tool, read_input(input))
}

fn judge(setup: &Setup<'_>, tool: &str, input: Result<Vec<u8>, Reason>) -> Outcome {
    // Without the folder there is no policy of the user, and the default records nothing.
    let home = match ControlDir::open_user_owned(setup.home, false) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Outcome::Ignored,
        // Not counted: the counter is in the folder.
        Err(error) if is_held(&error) => return Outcome::Dropped(Reason::StoreBusy),
        Err(_) => return Outcome::FolderRefused,
        Ok(home) => home,
    };
    let policy = policy(&home, toml::Table::new());
    let result = policy.or(Err(Reason::PolicyInvalid)).and_then(|policy| {
        let path = || store_path(&policy, &home);
        let absent = || path().is_ok_and(|path| matches!(path.try_exists(), Ok(false)));
        match recorder(&policy, None).or(Err(Reason::StoreFailed))? {
            Recorder::Off => Ok(Outcome::Ignored),
            Recorder::NeedsCode if absent() => Ok(Outcome::Ignored),
            _ => capture(setup, &home, policy, tool, &input?),
        }
    });
    result.unwrap_or_else(|reason| {
        count(&home, reason);
        Outcome::Dropped(reason)
    })
}

/// Whether the recorder may write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recorder {
    Off,
    /// The policy requires a recovery code, and the store has none confirmed.
    NeedsCode,
    On,
}

/// The only answer to whether the recorder may write to `store`. `None` is a store that does not
/// exist, which has no code.
pub(crate) fn recorder(
    policy: &MemoryLayersPolicy,
    store: Option<&Store>,
) -> Result<Recorder, MemoryError> {
    if !policy.recorder_enabled() {
        return Ok(Recorder::Off);
    }
    let confirmed = policy.recovery_code() == RecoveryCode::Off
        || store.map_or(Ok(false), Store::has_recovery_code)?;
    Ok(if confirmed {
        Recorder::On
    } else {
        Recorder::NeedsCode
    })
}

fn read_input(input: &mut dyn Read) -> Result<Vec<u8>, Reason> {
    let mut bytes = Vec::new();
    let limit = MAX_INPUT_BYTES as u64 + 1;
    let read = input.take(limit).read_to_end(&mut bytes);
    read.or(Err(Reason::InputInvalid))?;
    if bytes.len() > MAX_INPUT_BYTES {
        let _ = io::copy(&mut input.take(MAX_DISCARDED_BYTES), &mut io::sink());
        return Err(Reason::InputTooLarge);
    }
    Ok(bytes)
}

const POLICY_INVALID: &str = "memory-layers.toml is not valid";

/// The default policy with the values of the user's file, when there is one, and then `over`. The
/// error is a text for the person, without anything of the file: the one of the parser may quote it.
pub(crate) fn policy(home: &ControlDir, over: toml::Table) -> Result<MemoryLayersPolicy, String> {
    let invalid = |_| POLICY_INVALID.to_owned();
    let mut own = String::new();
    match home.open_private_file(POLICY_FILE) {
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        file => {
            let read = file.and_then(|mut file| file.read_to_string(&mut own));
            read.map_err(|_| POLICY_INVALID)?;
        }
    }
    let own: toml::Table = toml::from_str(&own).map_err(invalid)?;
    let mut policy: toml::Table = toml::from_str(DEFAULT_POLICY).map_err(invalid)?;
    for (section, values) in own.into_iter().chain(over) {
        match (policy.get_mut(&section), values) {
            (Some(toml::Value::Table(section)), toml::Value::Table(values)) => {
                section.extend(values);
            }
            _ => return Err(POLICY_INVALID.to_owned()),
        }
    }
    MemoryLayersPolicy::from_toml(&policy.to_string()).map_err(|error| {
        let mut known = BACKUP_DIRECTORY_ERRORS.iter();
        let known = known.find(|text| **text == error.message());
        known.map_or_else(
            || POLICY_INVALID.to_owned(),
            |text| format!("{POLICY_INVALID}: {text}"),
        )
    })
}

fn capture(
    setup: &Setup<'_>,
    home: &ControlDir,
    policy: MemoryLayersPolicy,
    tool: &str,
    input: &[u8],
) -> Result<Outcome, Reason> {
    let now = SystemTime::now();
    let Some(event) = parse(tool, input, now)? else {
        return Ok(Outcome::Ignored);
    };
    let mut record = to_record(event, now)?;
    apply(&policy, &mut record)?;

    let path = store_path(&policy, home).or(Err(Reason::StoreFailed))?;
    // Only a store that exists can have the code that the policy requires, so a new key is useless.
    // The key stays locked to the end, so that no restore replaces it before the event is kept.
    let needs_code = policy.recovery_code() == RecoveryCode::Required;
    let key = if needs_code {
        MemoryKey::read(setup.vault, home)?.ok_or(NoKey::Missing)?
    } else {
        MemoryKey::load(setup.vault, home, &path)?
    };
    let mut records = vec![record];
    let spool_max_mib = policy.capture.spool_max_mib;
    let busy_timeout = Duration::from_millis(policy.capture.busy_timeout_ms.into());
    let policy = Arc::new(policy);
    let rule = folder_rule(policy.clone());
    let open = if needs_code {
        Store::open_existing
    } else {
        Store::open
    };
    let opened = open(&path, home, Box::new(key.clone()), rule, busy_timeout)
        .and_then(|store| Ok((recorder(&policy, Some(&store))?, store)));
    let opened = match opened {
        Err(MemoryError::NoStore) => return Ok(Outcome::Ignored),
        // Without the answer about the code the event may not even wait.
        Err(MemoryError::Storage(StorageError::Busy)) if needs_code => {
            return Err(Reason::StoreBusy);
        }
        Ok((Recorder::On, store)) => Ok(store),
        Ok(_) => return Ok(Outcome::Ignored),
        Err(error) => Err(error),
    };
    let written = opened.and_then(|mut store| {
        let (refused, written) = write_kept(&policy, &mut store, &mut records);
        written.map(|()| (refused, store))
    });
    match written {
        Ok((refused, mut store)) => {
            if let Some((_, reason)) = refused.first() {
                return Err(*reason);
            }
            spool::drain(home, &key, &policy, &mut store);
            Ok(Outcome::Stored)
        }
        Err(MemoryError::Storage(StorageError::Busy)) => {
            spool::add(home, &key, &records[0], spool_max_mib).map(|()| Outcome::Spooled)
        }
        Err(MemoryError::InvalidField(_)) => Err(Reason::InputInvalid),
        Err(_) => Err(Reason::StoreFailed),
    }
}

/// The place of the store: the usual one, or the one of the policy when a store may be there.
pub(crate) fn store_path(
    policy: &MemoryLayersPolicy,
    home: &ControlDir,
) -> Result<PathBuf, MemoryError> {
    let Some(own_path) = policy.store_path().map(PathBuf::from) else {
        return Ok(home.path().join(STORE_FILE));
    };
    check_place(&own_path, home)?;
    Ok(own_path)
}

/// The rule of the policy as the store takes it.
pub fn folder_rule(policy: Arc<MemoryLayersPolicy>) -> Normalize {
    Box::new(move |folder| policy.folder_name(folder))
}

/// Refuses the record or leaves in it only what the policy keeps. Applying it again changes
/// nothing, so an event may pass here before it waits and after.
fn apply(policy: &MemoryLayersPolicy, record: &mut Record) -> Result<(), Reason> {
    let capture = &policy.capture;
    if !capture.events.contains(&record.kind) {
        return Err(Reason::KindNotCaptured);
    }
    decide(policy, record)?;
    if record.kind == CaptureEvent::Stop && !capture.assistant {
        record.body.clear();
    }
    let time = "1970-01-01T00:00:00Z".to_owned().try_into();
    let mut event = MemoryEvent {
        tool: String::new(),
        session_id: String::new(),
        kind: record.kind,
        // Only the texts are cleaned.
        time: time.or(Err(Reason::InputInvalid))?,
        folder: String::new(),
        title: std::mem::take(&mut record.title),
        body: std::mem::take(&mut record.body),
    };
    // What one pass leaves, or cuts, may look like a secret to the next one.
    for _ in 0..MAX_PASSES {
        let (title, body) = (event.title.clone(), event.body.clone());
        event.clean(capture);
        if event.title == title && event.body == body {
            break;
        }
    }
    (record.title, record.body) = (event.title, event.body);
    // A cut name or a replaced secret may leave the name of a work folder.
    decide(policy, record)
}

fn decide(policy: &MemoryLayersPolicy, record: &Record) -> Result<(), Reason> {
    let folder = record.folder.as_deref().unwrap_or_default();
    let text = format!("{}\n{}", record.title, record.body);
    let CaptureDecision::Drop(reason) = policy.capture_decision(folder, &text) else {
        return Ok(());
    };
    Err(match reason {
        // `judge` and `spool::drain` have already left when the recorder is off.
        DropReason::RecorderOff | DropReason::FolderNotAllowed => Reason::FolderNotAllowed,
        DropReason::FolderMissing => Reason::FolderMissing,
        DropReason::WorkFolder => Reason::WorkFolder,
        DropReason::CitesWorkFolder => Reason::CitesWorkFolder,
    })
}

/// The only way into the store: the policy of now applies to each record, the refused ones leave
/// `records` and are returned by id, whatever the store answers, and the others are written in one
/// transaction.
pub(crate) fn write_kept(
    policy: &MemoryLayersPolicy,
    store: &mut Store,
    records: &mut Vec<Record>,
) -> (Vec<(String, Reason)>, Result<(), MemoryError>) {
    let mut refused = Vec::new();
    records.retain_mut(|record| {
        let decision = apply(policy, record);
        refused.extend(decision.err().map(|reason| (record.id.clone(), reason)));
        decision.is_ok()
    });
    let written = match records.as_slice() {
        [] => Ok(()),
        kept => store.write(kept).map(drop),
    };
    (refused, written)
}

fn parse(tool: &str, input: &[u8], now: SystemTime) -> Result<Option<MemoryEvent>, Reason> {
    let invalid = Reason::InputInvalid;
    let time = OffsetDateTime::from(now).replace_nanosecond(0);
    let time = time.or(Err(invalid))?.format(&Rfc3339).or(Err(invalid))?;
    let time = time.try_into().or(Err(invalid))?;
    match Tool::from_id(tool).ok_or(Reason::ToolUnknown)? {
        Tool::Claude => ads_adapter_claude::parse(input, time).or(Err(invalid)),
        Tool::Codex => ads_adapter_codex::parse(input, time).or(Err(invalid)),
    }
}

fn to_record(event: MemoryEvent, now: SystemTime) -> Result<Record, Reason> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| Reason::StoreFailed)?;
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    Ok(Record {
        id: id.iter().map(|byte| format!("{byte:02x}")).collect(),
        session: event.session_id,
        tool: event.tool,
        kind: event.kind,
        time_ms: since.as_millis() as i64,
        imported: false,
        folder: Some(event.folder),
        title: event.title,
        body: event.body,
    })
}

/// Why there is no memory key to use. The hook counts every one as `VaultUnavailable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoKey {
    InUse,
    LockFailed,
    Vault,
    /// The vault has none, and a new one would not open what exists.
    Missing,
    /// As `Missing`, for events that wait.
    Waiting,
}

impl From<NoKey> for Reason {
    fn from(_: NoKey) -> Self {
        Self::VaultUnavailable
    }
}

impl NoKey {
    pub(crate) fn of_lock(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::TimedOut => Self::InUse,
            _ => Self::LockFailed,
        }
    }
}

/// The key of the memory, as the vault keeps it.
#[derive(Clone)]
pub struct MemoryKey(Zeroizing<[u8; 32]>);

/// The key of the vault with `KEY_LOCK`, shared since before it was read. Nobody replaces the key
/// while this lives.
pub(crate) struct LockedKey {
    pub(crate) key: MemoryKey,
    pub(crate) _lock: File,
}

impl Deref for LockedKey {
    type Target = MemoryKey;

    fn deref(&self) -> &MemoryKey {
        &self.key
    }
}

impl MemoryKey {
    pub fn new(key: [u8; 32]) -> Self {
        Self(Zeroizing::new(key))
    }

    /// Reads the key. It is created only while nothing that another key encrypted may exist.
    pub(crate) fn load(
        vault: &dyn Vault,
        home: &ControlDir,
        store: &Path,
    ) -> Result<LockedKey, NoKey> {
        if let Some(key) = Self::read(vault, home)? {
            return Ok(key);
        }
        // Two first hooks at once, or one beside a restore, must not create two keys.
        match lock::hold(home, KEY_LOCK).map_err(NoKey::of_lock) {
            Ok(_alone) => Self::create(vault, home, store)?,
            // Another first hook may share the lock already, with the key that it made.
            Err(NoKey::InUse) => {}
            Err(error) => return Err(error),
        }
        Self::read(vault, home)?.ok_or(NoKey::InUse)
    }

    /// Puts a new key into the vault, unless it has one by now. The caller holds `KEY_LOCK` alone.
    fn create(vault: &dyn Vault, home: &ControlDir, store: &Path) -> Result<(), NoKey> {
        if Self::entry(vault)?.is_some() {
            return Ok(());
        }
        let absent = |path: &Path| path.try_exists().is_ok_and(|exists| !exists);
        let default_store = home.path().join(STORE_FILE);
        if !absent(store) || !absent(&default_store) {
            return Err(NoKey::Missing);
        }
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|_| NoKey::Vault)?;
        let key = Self(key);
        if !spool::admits(home, &key) {
            return Err(NoKey::Waiting);
        }
        Secret::new(key.0.to_vec())
            .and_then(|secret| vault.store(SecretName::MemoryKey, &secret))
            .map_err(|_| NoKey::Vault)
    }

    /// Waits for a restore that may still take the key back.
    pub(crate) fn read(vault: &dyn Vault, home: &ControlDir) -> Result<Option<LockedKey>, NoKey> {
        let lock = lock::share(home, KEY_LOCK).map_err(NoKey::of_lock)?;
        let key = Self::entry(vault)?;
        Ok(key.map(|key| LockedKey { key, _lock: lock }))
    }

    /// The caller holds `KEY_LOCK`.
    fn entry(vault: &dyn Vault) -> Result<Option<Self>, NoKey> {
        let secret = vault.read(SecretName::MemoryKey);
        let Some(secret) = secret.map_err(|_| NoKey::Vault)? else {
            return Ok(None);
        };
        Self::of(&secret).map(Some).ok_or(NoKey::Vault)
    }

    pub(crate) fn of(secret: &Secret) -> Option<Self> {
        secret.expose().try_into().ok().map(Self::new)
    }
}

impl KeyProvider for MemoryKey {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let id = KeyId::new(&SecretName::MemoryKey.as_str())?;
        Ok((id, SecretKey::new(&self.0)))
    }

    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        if id.as_str() != SecretName::MemoryKey.as_str() {
            return Err(CipherError::KeyUnavailable);
        }
        Ok(SecretKey::new(&self.0))
    }
}

/// Counts a lost event. A counter that cannot be read or written stays as it is.
pub(crate) fn count(home: &ControlDir, reason: Reason) {
    let Ok(mut file) = lock::hold(home, DROPS_FILE) else {
        return;
    };
    let _ = add_one(&mut file, reason);
}

fn add_one(file: &mut File, reason: Reason) -> io::Result<()> {
    let value = read_count(file, reason)?.saturating_add(1);
    file.seek(slot(reason))?;
    file.write_all(&value.to_le_bytes())
}

fn slot(reason: Reason) -> SeekFrom {
    SeekFrom::Start(reason as u64 * 8)
}

/// Zero for a slot after the end of the file: it was never counted.
fn read_count(file: &mut File, reason: Reason) -> io::Result<u64> {
    let mut value = [0; 8];
    file.seek(slot(reason))?;
    match file.read_exact(&mut value) {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(0),
        read => read.map(|()| u64::from_le_bytes(value)),
    }
}

/// How many events were lost for `reason`, for the health check. An error is not a zero.
pub fn lost(home: &ControlDir, reason: Reason) -> io::Result<u64> {
    let mut file = match home.open_private_file(DROPS_FILE) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        file => file?,
    };
    patiently(|| file.try_lock_shared())?;
    read_count(&mut file, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counter_that_cannot_be_read_is_an_error_and_is_not_written_over() {
        let name = format!("ads-memory-count-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, 7_u64.to_le_bytes()).unwrap();
        // Open only for writing, so that every read fails.
        let mut file = File::options().write(true).open(&path).unwrap();
        let read = read_count(&mut file, Reason::PolicyInvalid);
        let added = add_one(&mut file, Reason::PolicyInvalid);
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(read.is_err() && added.is_err());
        assert_eq!(kept, 7_u64.to_le_bytes());
    }
}
