//! Backup copies: writing, checking, rotating and restoring them.

use crate::lock::{self, BACKUP_LOCK, KEY_LOCK, RESTORE_LOCK};
use crate::recovery::{self, Code, KeyFields, RecoveryError};
use crate::schema::{self, APPLICATION_ID, COPY_ID};
use crate::store::{
    MemoryError, Store, check_held_place, check_reserved, open_held, place, read_key, unseal,
};
use ads_core::memory_layers::{BackupError, MemoryLayersPolicy, RecoveryCode};
use ads_core::vault::{Secret, SecretName, Vault};
use ads_private_dir::{
    ControlDir, EntryInfo, Identity, LeftName, created_id, is_held, lacks_hard_links, left_name,
};
use ads_storage::StorageError;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use rusqlite::{Connection, OpenFlags};
use std::cell::Cell;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};
use time::OffsetDateTime;

const PREFIX: &str = "memory-backup-";
const SUFFIX: &str = ".db";
/// A copy starts again when the store changed meanwhile, up to this many times.
const ATTEMPTS: u32 = 3;

/// Categories only: never a path, a code or any other data of the caller. A `LeftName` is a name
/// that the removal made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyError {
    Location(BackupError),
    /// The policy requires a recovery code, and the store has none.
    CodeRequired,
    Damaged,
    Exists,
    /// It failed, and a new file, the temporary one or the key in the vault could not be removed.
    /// The name is of a file that the removal left under it, in the folder of the new file.
    NotUndone(Option<LeftName>),
    /// As `NotUndone`, when the removal left two files: the temporary one and the new one.
    BothLeft(LeftName, LeftName),
    /// Something waits for the store that the key of the copy does not open: see `KeyEntry::admits`.
    KeyNotAdmitted,
    /// The copy is of a store whose key has another name than the one of the store it is for.
    OtherKeyName,
    /// The disk has no hard links, so there is no safe way to name the new file.
    NoHardLink,
    Memory(MemoryError),
    Recovery(RecoveryError),
}

impl fmt::Display for CopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Location(BackupError::NotAbsolute) => "set backup.directory to an absolute path",
            Self::Location(BackupError::ProfileUnknown) => {
                "the user profile is not a folder that backup.directory can be compared with"
            }
            Self::Location(BackupError::InsideProfile) => {
                "set backup.directory outside the user profile"
            }
            Self::Location(BackupError::InsideStoreVolume) => {
                "set backup.directory outside the volume of the store"
            }
            Self::CodeRequired => "backup.recovery_code requires a recovery code and there is none",
            Self::Damaged => "the copy is damaged or is not a memory copy",
            Self::Exists => "the file already exists; it was not replaced",
            Self::NotUndone(None) => "it failed and left a new file, or the key in the vault",
            Self::NotUndone(Some(left)) => {
                return write!(f, "memory: it failed and left the file {left}");
            }
            Self::BothLeft(first, second) => {
                return write!(
                    f,
                    "memory: it failed and left the files {first} and {second}"
                );
            }
            Self::KeyNotAdmitted => "events wait that the key of the copy does not open",
            Self::OtherKeyName => "the copy belongs to a store whose key has another name",
            Self::NoHardLink => "use a folder on a disk with hard links; nothing was written",
            Self::Memory(error) => return error.fmt(f),
            Self::Recovery(error) => return error.fmt(f),
        };
        write!(f, "memory: {text}")
    }
}

impl std::error::Error for CopyError {}

impl From<MemoryError> for CopyError {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

impl From<RecoveryError> for CopyError {
    fn from(error: RecoveryError) -> Self {
        match error {
            RecoveryError::Memory(error) => Self::Memory(error),
            other => Self::Recovery(other),
        }
    }
}

fn io_error(error: io::Error) -> MemoryError {
    if is_held(&error) {
        return StorageError::Busy.into();
    }
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory => MemoryError::NotPrivate,
        _ => StorageError::from(error).into(),
    }
}

fn lock_error(error: io::Error) -> MemoryError {
    match error.kind() {
        io::ErrorKind::TimedOut => StorageError::Busy.into(),
        _ => io_error(error),
    }
}

/// A copy that was written, reopened and checked.
#[derive(Debug)]
pub struct Backup {
    /// Where the copy is, also when the folder moved meanwhile.
    pub path: PathBuf,
    pub events: u64,
    /// Older copies removed because of `retention.backups_kept`.
    pub removed: u64,
    /// `false` when the folder could not be listed, a file that might have to leave could not be
    /// told from an older copy, or an older copy could not be removed. The new copy is good anyway.
    pub rotated: bool,
    /// Files that a failed removal of those left in the folder of the copy, under a new name.
    /// No later call removes them.
    pub left: Vec<LeftName>,
}

/// What a file has in common with the one it is made from, but for what `publish` changes.
#[derive(PartialEq, Eq)]
pub(crate) struct Contents {
    mark: i64,
    events: i64,
    tombstones: i64,
    pub(crate) key: KeyFields,
    pub(crate) sealed_key: Option<Vec<u8>>,
}

pub(crate) fn contents(c: &Connection) -> Result<Contents, MemoryError> {
    if !schema::exists(c)? {
        return Err(MemoryError::NotAMemoryFile);
    }
    let mark = schema::mark(c)?;
    let (key, sealed_key) = (recovery::key_fields(c)?, recovery::sealed_key(c)?);
    let sql = "SELECT (SELECT count(*) FROM event), (SELECT count(*) FROM tombstone)";
    Ok(c.query_row(sql, [], |row| {
        Ok(Contents {
            mark,
            events: row.get(0)?,
            tombstones: row.get(1)?,
            key,
            sealed_key,
        })
    })?)
}

/// Opens a copy in the held folder and checks it as `open_copy` does.
fn check_held(folder: &ControlDir, name: &str) -> Result<(Connection, Contents), CopyError> {
    let opened = open_held(folder, name, OpenFlags::SQLITE_OPEN_READ_ONLY);
    checked(opened.map(|(c, _)| c))
}

/// Opens a copy for reading and checks its whole structure.
fn open_copy(path: &Path) -> Result<(Connection, Contents), CopyError> {
    // Absolute, so that SQLite does not take the path itself for a URI: see `vacuum_into`.
    let path = std::path::absolute(path).map_err(io_error)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    checked(Connection::open_with_flags(path, flags).map_err(MemoryError::from))
}

fn checked(opened: Result<Connection, MemoryError>) -> Result<(Connection, Contents), CopyError> {
    let check = || -> Result<_, MemoryError> {
        let c = opened?;
        c.pragma_update(None, "trusted_schema", false)?;
        c.pragma_update(None, "cell_size_check", true)?;
        let contents = contents(&c)?;
        let state: String = c.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        let sound = (state == "ok").then_some((c, contents));
        sound.ok_or(MemoryError::NotAMemoryFile)
    };
    check().map_err(damage)
}

fn damage(error: MemoryError) -> CopyError {
    match error {
        MemoryError::NotAMemoryFile
        | MemoryError::Storage(StorageError::Corrupt | StorageError::UnsupportedSchema) => {
            CopyError::Damaged
        }
        other => other.into(),
    }
}

/// The key that a restore puts, or finds, in the vault.
struct EntryKey<'a>(&'a Secret);

impl KeyProvider for EntryKey<'_> {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Err(CipherError::KeyUnavailable)
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        let bytes = self.0.expose().try_into();
        Ok(SecretKey::new(
            bytes.map_err(|_| CipherError::KeyUnavailable)?,
        ))
    }
}

/// Refuses a copy whose key has another name than `used`, the only one that the store it is for, open
/// or to be restored, is opened with.
fn check_key_name(copy: &KeyFields, used: &str) -> Result<(), CopyError> {
    (copy.id == used)
        .then_some(())
        .ok_or(CopyError::OtherKeyName)
}

/// The only answer to whether a copy with these key fields can be restored with the key that `keys`
/// has under the name `used`: that name, its key mark and every event, read as a search does. A key
/// that `keys` does not give is its failure, not damage. The caller already checked the structure.
fn check_restorable(
    c: &Connection,
    copy: &KeyFields,
    used: &str,
    keys: &dyn KeyProvider,
) -> Result<(), CopyError> {
    check_key_name(copy, used)?;
    let refused = |error| match error {
        MemoryError::Storage(StorageError::Tampered) => CopyError::Damaged,
        other => damage(other),
    };
    let sql_error = |error: rusqlite::Error| damage(error.into());
    let (id, _) = read_key(c, keys)
        .map_err(refused)?
        .ok_or(CopyError::Damaged)?;
    let mut query = c.prepare("SELECT * FROM event").map_err(sql_error)?;
    let mut rows = query.query([]).map_err(sql_error)?;
    while let Some(row) = rows.next().map_err(sql_error)? {
        unseal(row, &id, keys).map_err(|error| match error {
            MemoryError::Storage(StorageError::KeyUnavailable) => error.into(),
            _ => CopyError::Damaged,
        })?;
    }
    Ok(())
}

/// The entries of a folder; none when it does not exist.
pub(crate) fn entries(folder: &Path) -> Result<Vec<fs::DirEntry>, MemoryError> {
    match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        found => found.and_then(Iterator::collect).map_err(io_error),
    }
}

/// `memory-backup-20260115T080000000Z.db`: the time in UTC, up to the millisecond.
fn copy_name(now_ms: i64) -> Result<String, MemoryError> {
    let invalid = MemoryError::InvalidField("time");
    let time = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000);
    let time = time.map_err(|_| invalid)?;
    let (year, month, day) = time.to_calendar_date();
    let (hour, minute, second, milli) = time.to_hms_milli();
    let name = format!(
        "{PREFIX}{year:04}{:02}{day:02}T{hour:02}{minute:02}{second:02}{milli:03}Z{SUFFIX}",
        u8::from(month)
    );
    is_copy_name(&name).then_some(name).ok_or(invalid)
}

/// Whether the rotation looks at a file with this name. The file itself says whether it is a copy.
fn is_copy_name(name: &str) -> bool {
    let time = name.strip_prefix(PREFIX);
    let time = time.and_then(|name| name.strip_suffix(SUFFIX));
    time.is_some_and(|time| {
        let shape = time
            .bytes()
            .map(|b| if b.is_ascii_digit() { b'0' } else { b });
        shape.eq(*b"00000000T000000000Z")
    })
}

/// What a file of the backup folder is to a store.
enum Found {
    /// A copy of it that `restore` accepts, with its identity and, on Unix, the open file: see
    /// `hold_entry`.
    Copy([u64; 3], Option<File>),
    /// Not a copy, one that `restore` refuses, one of another store, or the open store itself.
    Other,
    /// It cannot be told now.
    Unknown(MemoryError),
}

/// Tells what `name` is to `store`, whose key fields are `key`: a copy has the mark of one and the
/// key check of the store. Reads every event of a copy.
fn look(folder: &ControlDir, name: &str, store: &Store, key: &KeyFields) -> Found {
    let candidate = |info: &EntryInfo| info.plain && info.id != store.file;
    // Only looked at first: outside Linux, to hold the open store and let it go drops its locks.
    let held = folder.entry_info(name).and_then(|info| {
        let held = candidate(&info).then(|| folder.hold_entry(name));
        held.transpose()
    });
    let (id, held) = match held {
        Ok(Some((info, held))) if candidate(&info) => (info.id, held),
        Ok(_) => return Found::Other,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Found::Other,
        Err(error) => return Found::Unknown(io_error(error)),
    };
    // On Unix, the identity of a file that is not held is not its own.
    if cfg!(unix) && held.is_none() {
        return Found::Unknown(StorageError::CantOpen.into());
    }
    let own = check_held(folder, name).and_then(|(c, copy)| {
        let own = copy.mark == COPY_ID && copy.key.check == key.check;
        if own {
            check_restorable(&c, &copy.key, store.key.0.as_str(), &*store.keys)?;
        }
        Ok(own)
    });
    match own {
        Ok(true) => Found::Copy(id, held),
        Ok(false)
        | Err(
            CopyError::Damaged | CopyError::OtherKeyName | CopyError::Memory(MemoryError::WrongKey),
        ) => Found::Other,
        Err(CopyError::Memory(error)) => Found::Unknown(error),
        Err(_) => Found::Unknown(StorageError::Io.into()),
    }
}

/// The names of the folder that a copy may have, newest first.
fn copy_names(folder: &ControlDir) -> io::Result<Vec<String>> {
    let names = folder.names()?.into_iter();
    let names = names.filter_map(|name| name.into_string().ok());
    let mut names: Vec<_> = names.filter(|name| is_copy_name(name)).collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    Ok(names)
}

/// Removes the copies that `look` finds in the held folder, except `new` and the `kept` others
/// whose names come last. One file at a time is held, from its check to its removal. Files are read
/// only while one of them may have to leave. `false` when the folder or one of the files that were
/// read could not be handled.
fn remove_older(
    folder: &ControlDir,
    store: &Store,
    key: &KeyFields,
    new: &str,
    mut kept: usize,
    left: &mut Vec<LeftName>,
) -> (u64, bool) {
    let Ok(mut names) = copy_names(folder) else {
        return (0, false);
    };
    names.retain(|name| name != new);
    let (mut removed, mut done) = (0, true);
    for (index, name) in names.iter().enumerate() {
        if names.len() - index <= kept {
            break;
        }
        let (id, _held) = match look(folder, name, store, key) {
            Found::Copy(id, held) => (id, held),
            Found::Other => continue,
            Found::Unknown(_) => {
                done = false;
                continue;
            }
        };
        if kept > 0 {
            kept -= 1;
            continue;
        }
        let gone = folder.remove_file(name, id);
        left.extend(gone.as_ref().err().and_then(left_name));
        removed += u64::from(matches!(gone, Ok(true)));
        done &= gone.is_ok();
    }
    (removed, done)
}

/// Opens a private folder of the user, creating its last part when missing.
fn hold(folder: &Path) -> Result<ControlDir, MemoryError> {
    if !Identity::current().map_err(io_error)?.creates_as_user() {
        return Err(MemoryError::ElevatedSession);
    }
    ControlDir::open_user_owned(folder, true).map_err(io_error)
}

/// The file that this operation creates, under its temporary name and then the final one. Only
/// that file is removed, never another that has one of the names.
struct Part<'a> {
    folder: &'a ControlDir,
    name: &'a str,
    /// The file created last; `None` before the first one.
    id: Option<[u64; 3]>,
    /// The temporary name is still to be removed: once, by `remove` or when this is dropped.
    pending: bool,
    /// Kept open on Unix, so that no other file gets the same identity. On Windows, where an
    /// identity is not used again, it would keep SQLite out.
    _open: Option<File>,
}

impl<'a> Part<'a> {
    fn new(folder: &'a ControlDir, name: &'a str) -> Self {
        Self {
            folder,
            name,
            id: None,
            pending: false,
            _open: None,
        }
    }

    /// Creates the file, private and empty.
    fn create(&mut self) -> Result<(), CopyError> {
        let file = self.folder.create_new_file(self.name);
        let file = file.map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => CopyError::Exists,
            _ => io_error(error).into(),
        })?;
        let id = created_id(&file).map_err(|error| {
            match self.folder.remove_new_file(&file, self.name) {
                Ok(()) => io_error(error).into(),
                Err(removal) => CopyError::NotUndone(left_name(&removal)),
            }
        })?;
        (self.id, self.pending) = (Some(id), true);
        self._open = cfg!(unix).then_some(file);
        Ok(())
    }

    /// Refuses another file under the temporary name.
    fn check(&self) -> Result<(), CopyError> {
        let info = self.folder.entry_info(self.name).map_err(io_error)?;
        let same = info.plain && Some(info.id) == self.id;
        same.then_some(()).ok_or(CopyError::Damaged)
    }

    fn remove(&mut self) -> Result<(), CopyError> {
        if std::mem::take(&mut self.pending) {
            self.remove_name(self.name)?;
        }
        Ok(())
    }

    fn remove_name(&self, name: &str) -> Result<(), CopyError> {
        let Some(id) = self.id else { return Ok(()) };
        let removed = self.folder.remove_file(name, id);
        let failed = |error| CopyError::NotUndone(left_name(&error));
        removed.map(drop).map_err(failed)
    }

    /// Removes the file from under its final name `target`, after `error`.
    fn undo<T>(&self, target: &str, error: CopyError) -> Result<T, CopyError> {
        let undone = self.remove_name(target);
        match (error, undone) {
            (CopyError::NotUndone(Some(first)), Err(CopyError::NotUndone(Some(second)))) => {
                Err(CopyError::BothLeft(first, second))
            }
            // The name of the file that an earlier removal left is not to be lost.
            (error @ CopyError::NotUndone(Some(_)), _) | (error, Ok(())) => Err(error),
            (_, Err(undone)) => Err(undone),
        }
    }
}

impl Drop for Part<'_> {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

/// Gives `part` its final name, never over another file. On Unix it keeps the first name as well.
fn name_new(folder: &ControlDir, part: &str, target: &str) -> Result<(), CopyError> {
    let file = folder.reopen_new_file(part).map_err(io_error)?;
    let named = folder.name_new_file(&file, part, target);
    named.map_err(link_error)
}

fn link_error(error: io::Error) -> CopyError {
    // Windows also says ERROR_NOT_SUPPORTED on a disk without hard links.
    let not_supported = cfg!(windows) && error.raw_os_error() == Some(50);
    match error.kind() {
        io::ErrorKind::AlreadyExists => CopyError::Exists,
        _ if not_supported || lacks_hard_links(&error) => CopyError::NoHardLink,
        _ => io_error(error).into(),
    }
}

/// Gives a new file the mark of `new` and, when `new` has no sealed key, takes it out of the file,
/// also from its free space.
fn finish(folder: &ControlDir, name: &str, new: &Contents) -> Result<(), MemoryError> {
    let (c, _) = open_held(folder, name, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    c.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA secure_delete = ON")?;
    if new.sealed_key.is_none() {
        c.execute_batch("DROP TABLE IF EXISTS recovery")?;
    }
    Ok(c.pragma_update(None, "application_id", new.mark)?)
}

/// Copies `source` to the empty file `name` of the held folder and gives its path. As a URI with
/// `mode=rw`, that path never creates a file, so another folder that has it by now gets none.
/// `source` must be open with `SQLITE_OPEN_URI`.
fn vacuum_into(
    source: &Connection,
    folder: &ControlDir,
    name: &str,
) -> Result<PathBuf, MemoryError> {
    let real = folder.real_path().map_err(io_error)?;
    let path = real.join(name);
    let mut uri = "file:".to_owned();
    for byte in path.to_str().ok_or(MemoryError::InvalidPath)?.bytes() {
        match byte {
            b'/' | b'-' | b'.' | b'_' => uri.push(byte.into()),
            _ if byte.is_ascii_alphanumeric() => uri.push(byte.into()),
            _ => uri += &format!("%{byte:02X}"),
        }
    }
    let copied = source.execute("VACUUM INTO ?1", [uri + "?mode=rw"]);
    folder.check_path(&real).map_err(io_error)?;
    copied?;
    Ok(path)
}

/// Refuses a name that is taken, also by a file that SQLite keeps beside a database.
fn check_free(folder: &ControlDir, name: &str) -> Result<(), CopyError> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let taken = folder.has_entry(&format!("{name}{suffix}"));
        if taken.map_err(io_error)? {
            return Err(CopyError::Exists);
        }
    }
    Ok(())
}

/// Writes all of `source` to the new file `name`, which appears only after it was reopened and
/// checked. `change` says what it has other than `source`: its mark, or no sealed key. `written`
/// runs on each attempt, before the checks; `ready`, after them, with the open copy, and before the
/// file gets its name. `named` runs after that, with what became of the temporary name, and only it
/// decides whether an error takes the new file away. After any other error than `NotUndone` there is
/// none.
///
/// Only the temporary file of this call is removed. One that an interrupted call left has nothing
/// but its name to tell it from a file of the person, so it stays.
fn publish(
    source: &Connection,
    folder: &ControlDir,
    name: &str,
    change: impl Fn(&mut Contents),
    written: impl Fn(&Path),
    ready: impl FnOnce(&Connection, &Contents) -> Result<(), CopyError>,
    named: impl FnOnce(&Part<'_>, Result<(), CopyError>) -> Result<(), CopyError>,
) -> Result<Contents, CopyError> {
    check_free(folder, name)?;
    let stamp = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let file = format!("{name}.{}-{stamp}.tmp", std::process::id());
    let mut part = Part::new(folder, &file);
    let made = fill(source, &mut part, change, written).and_then(|(copy, contents)| {
        ready(&copy, &contents)?;
        // Windows gives no other name to a file that is open.
        drop(copy);
        check_free(folder, name)?;
        name_new(folder, &file, name)?;
        Ok(contents)
    });
    let removed = part.remove();
    match made {
        Ok(contents) => named(&part, removed).map(|()| contents),
        Err(error) => Err(removed.err().unwrap_or(error)),
    }
}

fn fill(
    source: &Connection,
    part: &mut Part<'_>,
    change: impl Fn(&mut Contents),
    written: impl Fn(&Path),
) -> Result<(Connection, Contents), CopyError> {
    let version = || source.pragma_query_value(None, "data_version", |row| row.get::<_, i64>(0));
    let (folder, name) = (part.folder, part.name);
    for _ in 0..ATTEMPTS {
        // Created private here; SQLite accepts an existing file when it is empty.
        part.create()?;
        let before = version().map_err(MemoryError::from)?;
        let mut expected = contents(source)?;
        change(&mut expected);
        let path = vacuum_into(source, folder, name)?;
        finish(folder, name, &expected)?;
        written(&path);
        if version().map_err(MemoryError::from)? != before {
            part.remove()?;
            continue;
        }
        part.check()?;
        let file = folder.lock_file(name).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        let copy = check_held(folder, name)?;
        return if copy.1 == expected {
            Ok(copy)
        } else {
            Err(CopyError::Damaged)
        };
    }
    Err(MemoryError::Storage(StorageError::Busy).into())
}

/// A store that was restored, reopened and compared with its copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    /// Where the store is, also when a link in the given path leads elsewhere by now.
    pub path: PathBuf,
    pub events: u64,
    /// The key was put into the vault, which had none.
    pub key_stored: bool,
    /// The flush of the folder answered an error. `false` only says that no failure was reported,
    /// not that the file is on the disk.
    pub flush_failed: bool,
    /// The temporary file of this restore, when it could not be removed. Another file that has its
    /// name by now is not named; a name that cannot be looked at is. No later call removes it.
    pub left: Option<String>,
}

/// Where the memory key is, and what an empty entry may receive.
pub struct KeyEntry<'a> {
    pub vault: &'a dyn Vault,
    pub name: SecretName,
    /// What the provider that opens the restored store calls the key: `KeyId::as_str`.
    pub key_id: &'a str,
    /// Whether the empty entry may receive this key: not while something waits for the store that
    /// it does not open. Asked while `KEY_LOCK` is held.
    pub admits: &'a dyn Fn(&Secret) -> bool,
}

/// Restores `copy` to the new file `target`, in a private folder of the user. The memory key is
/// the one of `entry` or, with `code`, the one sealed in the copy; then an empty entry receives it,
/// if it admits it. `code` is the one that was current when the copy was made. A copy of a store whose
/// key has another name than `KeyEntry::key_id` is refused with `OtherKeyName`.
///
/// Nothing is written before the copy and the key are checked. An existing file or another key
/// in the vault is refused and stays as it was. After an error there is neither a new file nor a
/// new key; `NotUndone` says when one of them could not be removed. The exception is the key while
/// something else took the name of `target` meanwhile: it stays, because that store may depend on it,
/// and a new try accepts it. When that name cannot be looked at, the key stays and the answer is
/// `NotUndone`. A process that is killed may leave a `.tmp` file, which nothing removes later, or the
/// key; the same call then works.
///
/// Once the new file has its name, a recorder may write to it, so this removes neither the file nor
/// the key, and what fails is told in `Restored`: `flush_failed` and `left`.
///
/// `home` is the private folder of the user. In it, `target` may only be the usual place of the
/// store. One restore runs in it at a time: another one waits for a short time and is refused with
/// `Busy`. `KEY_LOCK` is held from the first look at the vault to the end, so a hook that needs the
/// key waits and is refused too. A hook or a command that already has the key shares that lock until
/// it ends; a restore waits for it for the same short time and is then refused with `Busy`. When
/// the vault already has the key, this never removes it, and shares that lock with the hooks after
/// the first look. The new file holds what the copy holds, so events deleted after the copy was
/// made are there again.
pub fn restore(
    home: &ControlDir,
    copy: &Path,
    target: &Path,
    entry: &KeyEntry<'_>,
    code: Option<&Code>,
) -> Result<Restored, CopyError> {
    let flush = ControlDir::sync_directory;
    restore_with(home, copy, target, entry, code, flush)
}

fn restore_with(
    home: &ControlDir,
    copy: &Path,
    target: &Path,
    entry: &KeyEntry<'_>,
    code: Option<&Code>,
    flush: impl FnOnce(&ControlDir) -> io::Result<()>,
) -> Result<Restored, CopyError> {
    let KeyEntry {
        vault,
        name,
        key_id,
        admits,
    } = *entry;
    let (folder, file) = place(target, home)?;
    // SQLite takes the path as text; refused here, before the folder is created.
    folder.to_str().ok_or(MemoryError::InvalidPath)?;
    let (source, mut checked) = open_copy(copy)?;
    let change = |new: &mut Contents| new.mark = APPLICATION_ID;
    change(&mut checked);
    check_key_name(&checked.key, key_id)?;
    let _alone = lock::hold(home, RESTORE_LOCK).map_err(lock_error)?;
    let lock = lock::hold(home, KEY_LOCK).map_err(lock_error)?;
    let read = || vault.read(name).map_err(RecoveryError::Vault);
    let held = read()?;
    let had_key = held.is_some();
    if had_key {
        lock::downgrade(&lock).map_err(lock_error)?;
    }
    let key = match code {
        Some(code) => {
            let key = recovery::open_key(code, &checked)?;
            if held.is_some_and(|held| recovery::check_key(&held, &checked.key).is_err()) {
                return Err(RecoveryError::OtherKey.into());
            }
            key
        }
        None => {
            let key = held.ok_or(RecoveryError::NoKey)?;
            recovery::check_key(&key, &checked.key)?;
            key
        }
    };

    let stored = Cell::new(false);
    let ready = |copy: &Connection, restored: &Contents| {
        if *restored != checked {
            return Err(CopyError::Damaged);
        }
        check_restorable(copy, &restored.key, key_id, &EntryKey(&key))?;
        // Read again: another process may have put a key there meanwhile.
        match read()? {
            Some(held) => Ok(
                recovery::check_key(&held, &checked.key).map_err(|_| RecoveryError::OtherKey)?
            ),
            // Only whoever holds the lock alone may store it.
            None if had_key => Err(RecoveryError::NoKey.into()),
            None if !admits(&key) => Err(CopyError::KeyNotAdmitted),
            None => {
                stored.set(true);
                Ok(vault.store(name, &key).map_err(RecoveryError::Vault)?)
            }
        }
    };
    let folder = hold(folder)?;
    check_held_place(&folder, file, home)?;
    // Outside Linux, nothing tells it any more once a link in the given path changed.
    let real = folder.real_path().map_err(io_error)?;
    let (mut flush_failed, mut left) = (false, None);
    let named = |part: &Part<'_>, removed: Result<(), CopyError>| {
        left = removed.err().and_then(|error| match (error, part.check()) {
            (CopyError::NotUndone(Some(left)), _) => Some(left.to_string()),
            // Another file has the name, or none.
            (_, Err(CopyError::Damaged)) => None,
            (_, Err(CopyError::Memory(MemoryError::Storage(StorageError::CantOpen)))) => None,
            _ => Some(part.name.to_owned()),
        });
        flush_failed = flush(&folder).is_err();
        Ok(())
    };
    let result = publish(&source, &folder, file, change, |_| {}, ready, named);
    // Whoever took that name meanwhile may depend on the key. When that cannot be told, the key
    // stays too, and the answer says so.
    if result.is_err() && stored.get() {
        match folder.has_entry(file) {
            Ok(false) if vault.remove(name).is_ok() => {}
            Ok(true) => {}
            _ => {
                let named = matches!(result, Err(CopyError::NotUndone(Some(_))));
                let error = result.err().filter(|_| named);
                return Err(error.unwrap_or(CopyError::NotUndone(None)));
            }
        }
    }
    Ok(Restored {
        events: result?.events as u64,
        path: folder.current_path().unwrap_or(real).join(file),
        key_stored: stored.get(),
        flush_failed,
        left,
    })
}

/// The backup folder of the policy, `None` when it has none. The policy accepts the paths of every
/// system, and this one would complete the others, so they are refused.
pub fn directory(policy: &MemoryLayersPolicy) -> Result<Option<&Path>, BackupError> {
    let folder = policy.backup_directory().map(Path::new);
    match folder {
        Some(folder) if !folder.is_absolute() => Err(BackupError::NotAbsolute),
        _ => Ok(folder),
    }
}

/// Why `backup` refuses the backup folder as it is now: its path, or who can reach it. `None` also
/// for one that does not exist or is not configured.
pub(crate) fn refusal(policy: &MemoryLayersPolicy) -> Option<CopyError> {
    let folder = match directory(policy) {
        Err(error) => return Some(CopyError::Location(error)),
        Ok(folder) => folder?,
    };
    let error = io_error(ControlDir::open_user_owned(folder, false).err()?);
    (error == MemoryError::NotPrivate).then(|| error.into())
}

impl Store {
    /// How many copies of this store that `restore` accepts the backup folder has now; `None`
    /// without a configured folder. Reads every event of every copy. A folder that `directory`
    /// refuses is an error.
    pub fn count_copies(&self, policy: &MemoryLayersPolicy) -> Result<Option<usize>, MemoryError> {
        let folder = directory(policy);
        let folder = folder.map_err(|_| MemoryError::InvalidField("backup.directory"))?;
        let Some(folder) = folder else {
            return Ok(None);
        };
        let folder = match ControlDir::open_user_owned(folder, false) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Some(0)),
            found => found.map_err(io_error)?,
        };
        let key = recovery::key_fields(&self.connection)?;
        let mut count = 0;
        for name in copy_names(&folder).map_err(io_error)? {
            match look(&folder, &name, self, &key) {
                Found::Copy(..) => count += 1,
                Found::Other => {}
                Found::Unknown(error) => return Err(error),
            }
        }
        Ok(Some(count))
    }

    /// Writes a new copy to `backup.directory` and, only when it was reopened and found good,
    /// removes the copies of this store over `retention.backups_kept`. `profile` is the folder
    /// of the user profile; `store_volume`, the container volume that holds the store, if any.
    /// One backup runs at a time in that folder, whatever its store: another one waits for a short
    /// time and is refused with `Busy`. It may have created the folder, but writes no copy.
    pub fn backup(
        &self,
        policy: &MemoryLayersPolicy,
        profile: &str,
        store_volume: Option<&str>,
        now_ms: i64,
    ) -> Result<Backup, CopyError> {
        self.backup_with(policy, profile, store_volume, now_ms, None, |_| {})
    }

    /// As `backup`, but refuses a `backup.directory` that is `home`, the private folder of the
    /// user, or below it, by the real paths of both.
    pub fn backup_outside(
        &self,
        policy: &MemoryLayersPolicy,
        profile: &str,
        store_volume: Option<&str>,
        now_ms: i64,
        home: &ControlDir,
    ) -> Result<Backup, CopyError> {
        self.backup_with(policy, profile, store_volume, now_ms, Some(home), |_| {})
    }

    fn backup_with(
        &self,
        policy: &MemoryLayersPolicy,
        profile: &str,
        store_volume: Option<&str>,
        now_ms: i64,
        home: Option<&ControlDir>,
        written: impl Fn(&Path),
    ) -> Result<Backup, CopyError> {
        // The policy compares the paths of every system; the profile has to be one of this system.
        if !Path::new(profile).is_absolute() {
            return Err(MemoryError::InvalidField("profile").into());
        }
        let directory = directory(policy).and_then(|folder| folder.ok_or(BackupError::NotAbsolute));
        let directory = directory.map_err(CopyError::Location)?;
        let location = policy.check_backup_location(profile, store_volume.unwrap_or_default());
        location.map_err(CopyError::Location)?;
        let with_code = policy.recovery_code() == RecoveryCode::Required;
        if with_code && !self.has_recovery_code()? {
            return Err(CopyError::CodeRequired);
        }
        let name = copy_name(now_ms)?;
        if let Some(home) = home {
            check_reserved(directory, &name, home)?;
        }
        let folder = hold(directory)?;
        if let Some(home) = home {
            check_held_place(&folder, &name, home)?;
        }
        let _alone = lock::hold(&folder, BACKUP_LOCK).map_err(lock_error)?;
        let mut path = PathBuf::new();
        let copy = publish(
            &self.connection,
            &folder,
            &name,
            |new| {
                new.mark = COPY_ID;
                new.sealed_key.take_if(|_| !with_code);
            },
            written,
            |copy, new| check_restorable(copy, &new.key, self.key.0.as_str(), &*self.keys),
            // Nobody opens a copy as a store, so one that is not whole on the disk can go.
            |part, removed| {
                let flushed = removed.and_then(|()| {
                    folder.sync_directory().map_err(io_error)?;
                    path = folder.current_path().map_err(io_error)?.join(&name);
                    Ok(())
                });
                flushed.or_else(|error| part.undo(&name, error))
            },
        );
        let copy = copy?;
        // The new copy counts as kept even when the clock went back and its name is not the last.
        let kept = policy.retention.backups_kept.saturating_sub(1) as usize;
        let mut left = Vec::new();
        let (removed, rotated) = remove_older(&folder, self, &copy.key, &name, kept, &mut left);
        // The folder may have moved since.
        let path = folder.current_path().map_or(path, |now| now.join(&name));
        Ok(Backup {
            path,
            events: copy.events as u64,
            removed,
            rotated,
            left,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/backup.rs"]
mod tests;
