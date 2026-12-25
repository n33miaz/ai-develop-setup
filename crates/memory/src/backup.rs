//! Backup copies: writing, checking and rotating them.

use crate::schema;
use crate::store::{MemoryError, Store};
use ads_core::memory_layers::{BackupError, MemoryLayersPolicy, RecoveryCode};
use ads_private_dir::{ControlDir, Identity};
use ads_storage::StorageError;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};
use time::OffsetDateTime;

const PREFIX: &str = "memory-backup-";
const SUFFIX: &str = ".db";
/// A copy starts again when the store changed meanwhile, up to this many times.
const ATTEMPTS: u32 = 3;

/// Categories only: never a path, a code or any other data of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    Location(BackupError),
    /// The policy requires a recovery code, and the store has none.
    CodeRequired,
    Damaged,
    Exists,
    Memory(MemoryError),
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
            Self::Memory(error) => return error.fmt(f),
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

fn io_error(error: io::Error) -> MemoryError {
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
    /// `false` when the folder could not be listed or an older copy could not be removed. The new
    /// copy is good anyway.
    pub rotated: bool,
}

/// What a copy must have in common with its source.
#[derive(PartialEq, Eq)]
pub(crate) struct Contents {
    events: i64,
    tombstones: i64,
    key_id: String,
    /// Sealed with a random nonce when the store is created, so it also tells stores apart.
    key_check: Vec<u8>,
}

pub(crate) fn contents(c: &Connection) -> Result<Contents, MemoryError> {
    if !schema::exists(c)? {
        return Err(MemoryError::NotAMemoryFile);
    }
    let sql = "SELECT (SELECT count(*) FROM event), (SELECT count(*) FROM tombstone),
        key_id, key_check FROM file";
    Ok(c.query_row(sql, [], |row| {
        Ok(Contents {
            events: row.get(0)?,
            tombstones: row.get(1)?,
            key_id: row.get(2)?,
            key_check: row.get(3)?,
        })
    })?)
}

/// Opens a copy for reading and checks its whole structure.
fn check_copy(path: &Path) -> Result<Contents, CopyError> {
    let open = || -> Result<_, MemoryError> {
        let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        c.pragma_update(None, "trusted_schema", false)?;
        c.pragma_update(None, "cell_size_check", true)?;
        let contents = contents(&c)?;
        let state: String = c.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        let sound = (state == "ok").then_some(contents);
        sound.ok_or(MemoryError::NotAMemoryFile)
    };
    open().map_err(|error| match error {
        MemoryError::NotAMemoryFile | MemoryError::Storage(StorageError::Corrupt) => {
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
    found.retain(|path| check_copy(path).is_ok_and(|copy| copy.key_check == store.key_check));
    Ok(found)
}

/// Opens a private folder of the user, creating its last part when missing.
fn hold(folder: &Path) -> Result<ControlDir, MemoryError> {
    if !Identity::current().map_err(io_error)?.creates_as_user() {
        return Err(MemoryError::ElevatedSession);
    }
    ControlDir::open_user_owned(folder, true).map_err(io_error)
}

/// Writes all of `source` to the new file `name`, which appears only after it was reopened and
/// checked. `written` runs on each attempt, before the checks.
fn publish(
    source: &Connection,
    folder: &ControlDir,
    name: &str,
    written: impl Fn(&Path),
) -> Result<Contents, CopyError> {
    let target = folder.path().join(name);
    let free = || {
        ["", "-wal", "-shm", "-journal"].iter().all(|suffix| {
            let found = fs::symlink_metadata(folder.path().join(format!("{name}{suffix}")));
            found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        })
    };
    if !free() {
        return Err(CopyError::Exists);
    }
    let stamp = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let part = format!("{name}.{}-{stamp}.tmp", std::process::id());
    let path = folder.path().join(&part);
    let publish = || {
        let contents = fill(source, folder, &part, written)?;
        if !free() {
            return Err(CopyError::Exists);
        }
        fs::rename(&path, &target).map_err(io_error)?;
        folder.sync_directory().map_err(io_error)?;
        Ok(contents)
    };
    let result = publish();
    if result.is_err() {
        // Only the file of this attempt; after the rename the name is gone.
        let _ = fs::remove_file(&path);
    }
    result
}

fn fill(
    source: &Connection,
    folder: &ControlDir,
    part: &str,
    written: impl Fn(&Path),
) -> Result<Contents, CopyError> {
    let version = || source.pragma_query_value(None, "data_version", |row| row.get::<_, i64>(0));
    let path = folder.path().join(part);
    let text = path.to_str().ok_or(MemoryError::InvalidPath)?;
    for _ in 0..ATTEMPTS {
        // Created private here; SQLite accepts an existing file when it is empty.
        drop(folder.lock_file(part).map_err(io_error)?);
        let before = version().map_err(MemoryError::from)?;
        let expected = contents(source)?;
        let copied = source.execute("VACUUM INTO ?1", [text]);
        copied.map_err(MemoryError::from)?;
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
        if policy.recovery_code() == RecoveryCode::Required {
            return Err(CopyError::CodeRequired);
        }
        let name = copy_name(now_ms)?;
        let folder = hold(Path::new(directory))?;
        let copy = publish(&self.connection, &folder, &name, written)?;
        let path = folder.path().join(&name);

        // The new copy counts as kept even when the clock went back and its name is not the last.
        let older = copies(folder.path(), &copy);
        let mut rotated = older.is_ok();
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
