//! Backup copies: writing, checking, rotating and restoring them.

use crate::lock::{self, KEY_LOCK};
use crate::recovery::{self, Code, KeyFields, RecoveryError};
use crate::schema;
use crate::store::{MemoryError, Store, location};
use ads_core::memory_layers::{BackupError, MemoryLayersPolicy, RecoveryCode};
use ads_core::vault::{SecretName, Vault};
use ads_private_dir::{ControlDir, Identity, is_held};
use ads_storage::StorageError;
use rusqlite::{Connection, OpenFlags};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fmt, fs, io};
use time::OffsetDateTime;

const PREFIX: &str = "memory-backup-";
const SUFFIX: &str = ".db";
/// A copy starts again when the store changed meanwhile, up to this many times.
const ATTEMPTS: u32 = 3;
/// A temporary copy this old was left by a process that ended while writing it.
const ABANDONED: Duration = Duration::from_secs(3600);

/// Categories only: never a path, a code or any other data of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    Location(BackupError),
    /// The policy requires a recovery code, and the store has none.
    CodeRequired,
    Damaged,
    Exists,
    /// It failed, and a new file, the temporary one or the key in the vault could not be removed.
    NotUndone,
    /// The disk has no hard links, so there is no safe way to name the new file.
    NoHardLink,
    Memory(MemoryError),
    Recovery(RecoveryError),
}

impl fmt::Display for CopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Location(BackupError::NotAbsolute) => "set backup.directory to an absolute path",
            Self::Location(BackupError::InsideProfile) => {
                "set backup.directory outside the user profile"
            }
            Self::Location(BackupError::InsideStoreVolume) => {
                "set backup.directory outside the volume of the store"
            }
            Self::CodeRequired => "backup.recovery_code requires a recovery code and there is none",
            Self::Damaged => "the copy is damaged or is not a memory copy",
            Self::Exists => "the file already exists; it was not replaced",
            Self::NotUndone => "it failed and left a new file, or the key in the vault",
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

/// A copy that was written, reopened and checked.
#[derive(Debug)]
pub struct Backup {
    pub path: PathBuf,
    pub events: u64,
    /// Older copies removed because of `retention.backups_kept`.
    pub removed: u64,
    /// `false` when the folder could not be listed, or an older copy or an abandoned temporary one
    /// could not be removed. The new copy is good anyway.
    pub rotated: bool,
}

/// What a copy must have in common with its source.
#[derive(PartialEq, Eq)]
pub(crate) struct Contents {
    events: i64,
    tombstones: i64,
    pub(crate) key: KeyFields,
    pub(crate) sealed_key: Option<Vec<u8>>,
}

pub(crate) fn contents(c: &Connection) -> Result<Contents, MemoryError> {
    if !schema::exists(c)? {
        return Err(MemoryError::NotAMemoryFile);
    }
    let (key, sealed_key) = (recovery::key_fields(c)?, recovery::sealed_key(c)?);
    let sql = "SELECT (SELECT count(*) FROM event), (SELECT count(*) FROM tombstone)";
    Ok(c.query_row(sql, [], |row| {
        Ok(Contents {
            events: row.get(0)?,
            tombstones: row.get(1)?,
            key,
            sealed_key,
        })
    })?)
}

fn check_copy(path: &Path) -> Result<Contents, CopyError> {
    Ok(open_copy(path)?.1)
}

/// Opens a copy for reading and checks its whole structure.
fn open_copy(path: &Path) -> Result<(Connection, Contents), CopyError> {
    let open = || -> Result<_, MemoryError> {
        let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        c.pragma_update(None, "trusted_schema", false)?;
        c.pragma_update(None, "cell_size_check", true)?;
        let contents = contents(&c)?;
        let state: String = c.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        let sound = (state == "ok").then_some((c, contents));
        sound.ok_or(MemoryError::NotAMemoryFile)
    };
    open().map_err(|error| match error {
        MemoryError::NotAMemoryFile
        | MemoryError::Storage(StorageError::Corrupt | StorageError::UnsupportedSchema) => {
            CopyError::Damaged
        }
        other => other.into(),
    })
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

/// Whether `name` is the one of a temporary copy of a file that `of` accepts: see `publish`.
fn is_part_name(name: &str, of: impl Fn(&str) -> bool) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let stem = name.strip_suffix(".tmp");
    let stem = stem.and_then(|stem| stem.rsplit_once('.'));
    stem.is_some_and(|(file, tag)| {
        let tag = tag.split_once('-');
        tag.is_some_and(|(process, stamp)| digits(process) && digits(stamp)) && of(file)
    })
}

/// Removes the temporary copies that a process left when it ended. A recent one may be of a
/// process that is still writing it. `false` when the folder or one of them could not be handled.
fn remove_abandoned(folder: &ControlDir, of: impl Fn(&str) -> bool) -> bool {
    let Ok(entries) = entries(folder.path()) else {
        return false;
    };
    let mut done = true;
    for entry in entries {
        let name = entry.file_name();
        if !name.to_str().is_some_and(|name| is_part_name(name, &of)) {
            continue;
        }
        let old = entry.metadata().and_then(|meta| {
            let age = meta.modified()?.elapsed().unwrap_or_default();
            Ok(meta.is_file() && age > ABANDONED)
        });
        done &= match old {
            Ok(true) => fs::remove_file(entry.path()).is_ok(),
            old => old.is_ok(),
        };
    }
    done
}

/// The valid copies of the store that has `store` as its contents, newest name first.
pub(crate) fn copies(folder: &Path, store: &Contents) -> Result<Vec<PathBuf>, MemoryError> {
    let mut found = Vec::new();
    for entry in entries(folder)? {
        let name = entry.file_name();
        let plain = entry.file_type().map_err(io_error)?.is_file();
        if plain && name.to_str().is_some_and(is_copy_name) {
            found.push(entry.path());
        }
    }
    found.sort_unstable_by(|a, b| b.cmp(a));
    found.retain(|path| check_copy(path).is_ok_and(|copy| copy.key.check == store.key.check));
    Ok(found)
}

/// Opens a private folder of the user, creating its last part when missing.
fn hold(folder: &Path) -> Result<ControlDir, MemoryError> {
    if !Identity::current().map_err(io_error)?.creates_as_user() {
        return Err(MemoryError::ElevatedSession);
    }
    ControlDir::open_user_owned(folder, true).map_err(io_error)
}

/// The temporary file of one attempt. Dropping it removes it too, whatever stops the attempt.
struct Part(PathBuf);

impl Part {
    fn remove(self) -> Result<(), CopyError> {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(CopyError::NotUndone),
            _ => Ok(()),
        }
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Gives `part` its final name, never over another file: only a hard link does that at once.
fn name_new(part: &Path, target: &Path) -> Result<(), CopyError> {
    fs::hard_link(part, target).map_err(link_error)
}

fn link_error(error: io::Error) -> CopyError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => CopyError::Exists,
        io::ErrorKind::Unsupported => CopyError::NoHardLink,
        // What Linux (EPERM) and Windows (ERROR_INVALID_FUNCTION) say on such a disk.
        _ if error.raw_os_error() == Some(1) => CopyError::NoHardLink,
        // ERROR_NOT_SUPPORTED.
        _ if cfg!(windows) && error.raw_os_error() == Some(50) => CopyError::NoHardLink,
        _ => io_error(error).into(),
    }
}

/// Removes the new file `target` after `error`.
fn undo<T>(target: &Path, error: CopyError) -> Result<T, CopyError> {
    Err(fs::remove_file(target).map_or(CopyError::NotUndone, |()| error))
}

/// Takes the sealed key out of a copy, also from its free space.
fn drop_sealed_key(path: &Path) -> Result<(), MemoryError> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let sql = "PRAGMA journal_mode = MEMORY; PRAGMA secure_delete = ON;
        DROP TABLE IF EXISTS recovery";
    Ok(c.execute_batch(sql)?)
}

/// Refuses a name that is taken, also by a file that SQLite keeps beside a database.
fn check_free(folder: &ControlDir, name: &str) -> Result<(), CopyError> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match fs::symlink_metadata(folder.path().join(format!("{name}{suffix}"))) {
            Ok(_) => return Err(CopyError::Exists),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error).into()),
        }
    }
    Ok(())
}

/// Writes all of `source` to the new file `name`, which appears only after it was reopened and
/// checked. `written` runs on each attempt, before the checks; `ready`, after them and before
/// the file gets its name; `flush`, after that. After an error other than `NotUndone` there is no
/// new file.
fn publish(
    source: &Connection,
    folder: &ControlDir,
    name: &str,
    with_sealed_key: bool,
    written: impl Fn(&Path),
    ready: impl FnOnce(&Contents) -> Result<(), CopyError>,
    flush: impl FnOnce(&ControlDir) -> io::Result<()>,
) -> Result<Contents, CopyError> {
    let target = folder.path().join(name);
    check_free(folder, name)?;
    let stamp = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let file = format!("{name}.{}-{stamp}.tmp", std::process::id());
    let part = Part(folder.path().join(&file));
    let named = fill(source, folder, &file, with_sealed_key, written).and_then(|contents| {
        ready(&contents)?;
        check_free(folder, name)?;
        name_new(&part.0, &target)?;
        Ok(contents)
    });
    let removed = part.remove();
    let contents = match (named, removed) {
        (Ok(contents), Ok(())) => contents,
        (Ok(_), Err(error)) => return undo(&target, error),
        (Err(error), removed) => return Err(removed.err().unwrap_or(error)),
    };
    match flush(folder) {
        Ok(()) => Ok(contents),
        Err(error) => undo(&target, io_error(error).into()),
    }
}

fn fill(
    source: &Connection,
    folder: &ControlDir,
    part: &str,
    with_sealed_key: bool,
    written: impl Fn(&Path),
) -> Result<Contents, CopyError> {
    let version = || source.pragma_query_value(None, "data_version", |row| row.get::<_, i64>(0));
    let path = folder.path().join(part);
    let text = path.to_str().ok_or(MemoryError::InvalidPath)?;
    for _ in 0..ATTEMPTS {
        // Created private here; SQLite accepts an existing file when it is empty.
        drop(folder.lock_file(part).map_err(io_error)?);
        let before = version().map_err(MemoryError::from)?;
        let mut expected = contents(source)?;
        let copied = source.execute("VACUUM INTO ?1", [text]);
        copied.map_err(MemoryError::from)?;
        if !with_sealed_key {
            drop_sealed_key(&path)?;
            expected.sealed_key = None;
        }
        written(&path);
        if version().map_err(MemoryError::from)? != before {
            fs::remove_file(&path).map_err(io_error)?;
            continue;
        }
        let file = folder.lock_file(part).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        let copy = check_copy(&path)?;
        return if copy == expected {
            Ok(copy)
        } else {
            Err(CopyError::Damaged)
        };
    }
    Err(MemoryError::Storage(StorageError::Busy).into())
}

/// A store that was restored, reopened and compared with its copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Restored {
    pub events: u64,
    /// The key was put into the vault, which had none.
    pub key_stored: bool,
}

/// Restores `copy` to the new file `target`, in a private folder of the user. The memory key is
/// the entry `name` of `vault` or, with `code`, the one sealed in the copy; then an empty entry
/// receives it. `code` is the one that was current when the copy was made.
///
/// Nothing is written before the copy and the key are checked. An existing file or another key
/// in the vault is refused and stays as it was. After an error there is neither a new file nor a
/// new key; `NotUndone` says when one of them could not be removed. The exception is the key while
/// there is a file under the name of `target`, taken meanwhile or not removed: it stays, because
/// that store may depend on it, and a new try accepts it. A process that is killed may leave a
/// `.tmp` file, which a later restore of `target` removes when it is old, or the key; the same call
/// then works.
///
/// `home` is the private folder of the user. Its `KEY_LOCK` is held from the first look at the
/// vault to the end, so another restore, or a hook that would create the key, waits for a short
/// time and is refused: here with `Busy`. The new file holds what the copy holds, so events deleted
/// after the copy was made are there again.
pub fn restore(
    home: &ControlDir,
    copy: &Path,
    target: &Path,
    vault: &dyn Vault,
    name: SecretName,
    code: Option<&Code>,
) -> Result<Restored, CopyError> {
    let flush = ControlDir::sync_directory;
    restore_with(home, copy, target, vault, name, code, flush)
}

fn restore_with(
    home: &ControlDir,
    copy: &Path,
    target: &Path,
    vault: &dyn Vault,
    name: SecretName,
    code: Option<&Code>,
    flush: impl FnOnce(&ControlDir) -> io::Result<()>,
) -> Result<Restored, CopyError> {
    let (folder, file) = location(target)?;
    // SQLite takes the path as text; refused here, before the folder is created.
    folder.to_str().ok_or(MemoryError::InvalidPath)?;
    let (source, checked) = open_copy(copy)?;
    let _lock = lock::hold(home, KEY_LOCK).map_err(|error| match error.kind() {
        io::ErrorKind::TimedOut => StorageError::Busy.into(),
        _ => io_error(error),
    })?;
    let read = || vault.read(name).map_err(RecoveryError::Vault);
    let held = read()?;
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
    let ready = |restored: &Contents| {
        if *restored != checked {
            return Err(CopyError::Damaged);
        }
        // Read again: another process may have put a key there meanwhile.
        match read()? {
            Some(held) => Ok(
                recovery::check_key(&held, &checked.key).map_err(|_| RecoveryError::OtherKey)?
            ),
            None => {
                stored.set(true);
                Ok(vault.store(name, &key).map_err(RecoveryError::Vault)?)
            }
        }
    };
    let folder = hold(folder)?;
    // Only garbage of an earlier restore: this one does not depend on it.
    remove_abandoned(&folder, |of| of == file);
    let result = publish(&source, &folder, file, true, |_| {}, ready, flush);
    // A store under that name, of another process or not removed, may depend on the key.
    let unused = || check_free(&folder, file).is_ok();
    if result.is_err() && stored.get() && unused() && vault.remove(name).is_err() {
        return Err(CopyError::NotUndone);
    }
    Ok(Restored {
        events: result?.events as u64,
        key_stored: stored.get(),
    })
}

impl Store {
    /// Writes a new copy to `backup.directory` and, only when it was reopened and found good,
    /// removes the copies of this store over `retention.backups_kept`. `profile` is the folder
    /// of the user profile; `store_volume`, the container volume that holds the store, if any.
    pub fn backup(
        &self,
        policy: &MemoryLayersPolicy,
        profile: &str,
        store_volume: Option<&str>,
        now_ms: i64,
    ) -> Result<Backup, CopyError> {
        self.backup_with(policy, profile, store_volume, now_ms, |_| {})
    }

    fn backup_with(
        &self,
        policy: &MemoryLayersPolicy,
        profile: &str,
        store_volume: Option<&str>,
        now_ms: i64,
        written: impl Fn(&Path),
    ) -> Result<Backup, CopyError> {
        // The policy skips a root that is not absolute, so an unknown profile would pass.
        if !Path::new(profile).is_absolute() {
            return Err(MemoryError::InvalidField("profile").into());
        }
        let location = policy.check_backup_location(profile, store_volume.unwrap_or_default());
        location.map_err(CopyError::Location)?;
        let directory = policy.backup_directory();
        let directory = directory.ok_or(CopyError::Location(BackupError::NotAbsolute))?;
        let with_code = policy.recovery_code() == RecoveryCode::Required;
        if with_code && !self.has_recovery_code()? {
            return Err(CopyError::CodeRequired);
        }
        let name = copy_name(now_ms)?;
        let folder = hold(Path::new(directory))?;
        let cleaned = remove_abandoned(&folder, is_copy_name);
        let copy = publish(
            &self.connection,
            &folder,
            &name,
            with_code,
            written,
            |_| Ok(()),
            ControlDir::sync_directory,
        )?;
        let path = folder.path().join(&name);

        // The new copy counts as kept even when the clock went back and its name is not the last.
        let older = copies(folder.path(), &copy);
        let mut rotated = cleaned && older.is_ok();
        let mut removed = 0;
        let older = older.unwrap_or_default().into_iter();
        let kept = policy.retention.backups_kept.saturating_sub(1) as usize;
        for old in older.filter(|old| *old != path).skip(kept) {
            let gone = fs::remove_file(old).is_ok();
            removed += u64::from(gone);
            rotated &= gone;
        }
        Ok(Backup {
            path,
            events: copy.events as u64,
            removed,
            rotated,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/backup.rs"]
mod tests;
