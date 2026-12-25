//! Opening the memory database and writing records to it.

use crate::schema;
use ads_core::memory_layers::CaptureEvent;
use ads_private_dir::{ControlDir, Identity, is_network_path};
use ads_storage::StorageError;
use ads_storage::cipher::{
    AssociatedData, CipherError, Ciphertext, KeyId, KeyProvider, SecretKey, decrypt, encrypt_with,
    key_check_with, provider_is_consistent, verify_key_check_with,
};
use rusqlite::{Connection, OpenFlags, Row, TransactionBehavior, config::DbConfig};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, fs, io};

/// Categories only: never a path, an id or any other data of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    InvalidPath,
    NetworkPath,
    NotPrivate,
    ElevatedSession,
    WrongKey,
    NotAMemoryFile,
    SchemaTooNew { found: i64, supported: i64 },
    InvalidField(&'static str),
    Storage(StorageError),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidPath => "the file must have an absolute path",
            Self::NetworkPath => "the file must be on a local drive",
            Self::NotPrivate => "only your account may have access to the folder and its files",
            Self::ElevatedSession => ads_private_dir::ELEVATED_SESSION,
            Self::WrongKey => "the key does not open this file",
            Self::NotAMemoryFile => "the file is not a memory database",
            Self::SchemaTooNew { found, supported } => {
                return write!(
                    f,
                    "memory: update the program: the file has version {found}, newer than {supported}"
                );
            }
            Self::InvalidField(field) => return write!(f, "memory: invalid {field}"),
            Self::Storage(error) => return write!(f, "memory: {error:?}"),
        };
        write!(f, "memory: {text}")
    }
}

impl std::error::Error for MemoryError {}

impl From<StorageError> for MemoryError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Corrupt => Self::NotAMemoryFile,
            other => Self::Storage(other),
        }
    }
}

impl From<rusqlite::Error> for MemoryError {
    fn from(error: rusqlite::Error) -> Self {
        StorageError::from(error).into()
    }
}

impl From<CipherError> for MemoryError {
    fn from(error: CipherError) -> Self {
        StorageError::from(error).into()
    }
}

/// The original text names the path, so only its category is kept.
fn access_error(error: io::Error) -> MemoryError {
    match error.kind() {
        // Windows also denies, for a moment, a file that another process is removing.
        io::ErrorKind::PermissionDenied if cfg!(windows) && error.raw_os_error().is_some() => {
            StorageError::Busy.into()
        }
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory => MemoryError::NotPrivate,
        _ => StorageError::from(error).into(),
    }
}

const KINDS: [(CaptureEvent, &str); 6] = [
    (CaptureEvent::Start, "start"),
    (CaptureEvent::Prompt, "prompt"),
    (CaptureEvent::Tool, "tool"),
    (CaptureEvent::Failure, "failure"),
    (CaptureEvent::Stop, "stop"),
    (CaptureEvent::End, "end"),
];

/// One event of a session. `folder`, `title` and `body` are encrypted; the rest stays clear.
#[derive(Clone, PartialEq, Eq)]
pub struct Record {
    /// Unique in the file. Like `session` and `tool`: up to 128 ASCII letters, digits or `-_.:`.
    pub id: String,
    pub session: String,
    pub tool: String,
    pub kind: CaptureEvent,
    /// Milliseconds since 1970, UTC.
    pub time_ms: i64,
    /// Came from another recorder instead of being recorded here.
    pub imported: bool,
    /// `None`, or empty, when the source did not tell.
    pub folder: Option<String>,
    pub title: String,
    pub body: String,
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Record {{ kind: {:?}, .. }}", self.kind)
    }
}

impl Record {
    fn kind_name(&self) -> &'static str {
        let known = KINDS.iter().find(|(kind, _)| *kind == self.kind);
        known.expect("every kind has a name").1
    }

    fn origin(&self) -> &'static str {
        if self.imported {
            "imported"
        } else {
            "recorded"
        }
    }

    /// Ties the value of `column` to its table, row, column and the clear columns of the row.
    fn associated_data(&self, column: &str) -> Vec<u8> {
        let row = (&self.id, &self.session, &self.tool, self.time_ms);
        serde_json::json!(["event", column, row, self.kind_name(), self.origin()])
            .to_string()
            .into_bytes()
    }

    fn check_names(&self) -> Result<(), MemoryError> {
        let valid = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte);
        for (field, name) in [
            ("id", &self.id),
            ("session", &self.session),
            ("tool", &self.tool),
        ] {
            if name.is_empty() || name.len() > 128 || !name.bytes().all(valid) {
                return Err(MemoryError::InvalidField(field));
            }
        }
        Ok(())
    }
}

/// What a write did with each record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub added: u64,
    /// The id was already stored; the stored record stays as it was.
    pub repeated: u64,
}

/// `memory.db` in the private folder of the user, inside the data folder that the environment
/// names.
pub fn default_path(variable: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, MemoryError> {
    let folder = |name| {
        variable(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let data = if cfg!(windows) {
        folder("LOCALAPPDATA")
    } else {
        folder("XDG_DATA_HOME").or_else(|| Some(folder("HOME")?.join(".local/share")))
    };
    Ok(data.ok_or(MemoryError::InvalidPath)?.join("ads/memory.db"))
}

/// Opens the folder of `path`, creating it private when missing, and checks where it is.
fn hold_folder(path: &Path) -> Result<ControlDir, MemoryError> {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.starts_with("//") || is_network_path(path) {
        return Err(MemoryError::NetworkPath);
    }
    let folder = path.parent().filter(|_| path.is_absolute());
    let folder = folder.ok_or(MemoryError::InvalidPath)?;
    if !Identity::current().map_err(access_error)?.creates_as_user() {
        return Err(MemoryError::ElevatedSession);
    }
    // The nearest folder that exists tells the real drive before anything is created.
    let existing = folder.ancestors().find_map(|path| path.canonicalize().ok());
    if existing.is_some_and(|path| is_network_path(&path)) {
        return Err(MemoryError::NetworkPath);
    }
    ControlDir::open_user_owned(folder, true).map_err(access_error)
}

/// Checks one file of the store and tells whether it exists.
fn check_file(folder: &ControlDir, name: &str) -> Result<bool, MemoryError> {
    #[cfg(windows)]
    let checked = folder.check_user_owned_file_if_present(name);
    #[cfg(windows)]
    checked.map_err(access_error)?;
    // Not opened: on Unix, closing a second handle releases the locks SQLite has on the file.
    let meta = match fs::symlink_metadata(folder.path().join(name)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        found => found.map_err(access_error)?,
    };
    #[cfg(unix)]
    let private = {
        use std::os::unix::fs::MetadataExt;
        let owner = Identity::current().map_err(access_error)?.user;
        meta.uid().to_string() == owner && meta.mode() & 0o077 == 0
    };
    #[cfg(windows)]
    let private = true;
    if !meta.is_file() || !private {
        return Err(MemoryError::NotPrivate);
    }
    Ok(true)
}

/// One open at a time in this process, so a new file is closed before SQLite locks it.
static OPENING: Mutex<()> = Mutex::new(());

/// The open memory database of one user.
pub struct Store {
    connection: Connection,
    keys: Box<dyn KeyProvider + Send>,
    key: FileKey,
    /// Held so that the folder is not replaced while the file is open.
    _folder: ControlDir,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Store { .. }")
    }
}

impl Store {
    /// Opens the file, creating it when missing. A refused file is not changed.
    pub fn open(
        path: &Path,
        keys: Box<dyn KeyProvider + Send>,
        busy_timeout: Duration,
    ) -> Result<Self, MemoryError> {
        let name = path.file_name().and_then(|name| name.to_str());
        // A colon would name a stream of another file on Windows.
        let name = name.filter(|name| !name.contains(':'));
        let name = name.ok_or(MemoryError::InvalidPath)?;
        let _one = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = hold_folder(path)?;
        let deadline = Instant::now() + busy_timeout;
        // SQLite does not wait for every lock while a file is created or its last user leaves.
        let (connection, key) = loop {
            match connect(&folder, name, &*keys, busy_timeout) {
                Err(MemoryError::Storage(StorageError::Busy)) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => break result?,
            }
        };
        Ok(Self {
            connection,
            keys,
            key,
            _folder: folder,
        })
    }

    /// Writes all the records or, on an error, none.
    pub fn write(&mut self, records: &[Record]) -> Result<Written, MemoryError> {
        // Encrypted before the transaction, so other writers wait less.
        let sealed = records.iter().map(|record| self.seal(record));
        let sealed = sealed.collect::<Result<Vec<_>, _>>()?;
        let behavior = TransactionBehavior::Immediate;
        let tx = self.connection.transaction_with_behavior(behavior)?;
        let mut written = Written::default();
        for (record, [folder, title, body]) in records.iter().zip(&sealed) {
            let added = tx.execute(
                "INSERT INTO event VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (id) DO NOTHING",
                (
                    &record.id,
                    &record.session,
                    &record.tool,
                    record.kind_name(),
                    record.time_ms,
                    record.body.len() as i64,
                    record.origin(),
                    folder,
                    title,
                    body,
                ),
            )?;
            written.added += added as u64;
            written.repeated += u64::from(added == 0);
        }
        tx.commit()?;
        Ok(written)
    }

    /// The events of a session, oldest first.
    pub fn session(&self, session: &str) -> Result<Vec<Record>, MemoryError> {
        let sql = "SELECT * FROM event WHERE session = ?1 ORDER BY time_ms, rowid";
        let mut query = self.connection.prepare(sql)?;
        let rows = query.query_and_then([session], |row| self.unseal(row))?;
        rows.collect()
    }

    fn seal(&self, record: &Record) -> Result<[Vec<u8>; 3], MemoryError> {
        record.check_names()?;
        let seal = |column, text: &str| -> Result<Vec<u8>, MemoryError> {
            let data = record.associated_data(column);
            let data = AssociatedData(&[Some(&data)]);
            let (id, key) = &self.key;
            Ok(join(&encrypt_with(id, key, &data, text.as_bytes())?))
        };
        Ok([
            seal("folder", record.folder.as_deref().unwrap_or_default())?,
            seal("title", &record.title)?,
            seal("body", &record.body)?,
        ])
    }

    fn unseal(&self, row: &Row<'_>) -> Result<Record, MemoryError> {
        let altered = MemoryError::Storage(StorageError::Tampered);
        let kind: String = row.get("kind")?;
        let kind = KINDS.iter().find(|(_, name)| *name == kind);
        let mut record = Record {
            id: row.get("id")?,
            session: row.get("session")?,
            tool: row.get("tool")?,
            kind: kind.ok_or(altered)?.0,
            time_ms: row.get("time_ms")?,
            imported: row.get::<_, String>("origin")? == "imported",
            folder: None,
            title: String::new(),
            body: String::new(),
        };
        let open = |column| -> Result<String, MemoryError> {
            let sealed = split(&self.key.0, &row.get::<_, Vec<u8>>(column)?)?;
            let data = record.associated_data(column);
            let text = decrypt(&*self.keys, &AssociatedData(&[Some(&data)]), &sealed)?;
            String::from_utf8(text.to_vec()).map_err(|_| altered)
        };
        let (folder, title, body) = (open("folder")?, open("title")?, open("body")?);
        if row.get::<_, i64>("size")? != body.len() as i64 {
            return Err(altered);
        }
        let folder = Some(folder).filter(|folder| !folder.is_empty());
        (record.folder, record.title, record.body) = (folder, title, body);
        Ok(record)
    }
}

/// How a nonce and its ciphertext are kept in one column.
fn join(sealed: &Ciphertext) -> Vec<u8> {
    [&sealed.nonce[..], &sealed.bytes].concat()
}

fn split(key_id: &KeyId, value: &[u8]) -> Result<Ciphertext, MemoryError> {
    let (nonce, bytes) = value.split_first_chunk().ok_or(StorageError::Tampered)?;
    Ok(Ciphertext {
        key_id: KeyId::new(key_id.as_str())?,
        nonce: *nonce,
        bytes: bytes.to_vec(),
    })
}

/// The one key of a file, under the name the file keeps.
type FileKey = (KeyId, SecretKey);

/// The key of an existing file, already checked; `None` for an empty file. Only reads.
fn read_key(c: &Connection, keys: &dyn KeyProvider) -> Result<Option<FileKey>, MemoryError> {
    if !schema::exists(c)? {
        return Ok(None);
    }
    let (id, check): (String, Vec<u8>) =
        c.query_row("SELECT key_id, key_check FROM file", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    let id = KeyId::new(&id)?;
    let key = keys.by_id(&id)?;
    verify_key_check_with(&key, &split(&id, &check)?).map_err(|_| MemoryError::WrongKey)?;
    Ok(Some((id, key)))
}

fn create(c: &Connection, keys: &dyn KeyProvider) -> Result<(), MemoryError> {
    if !provider_is_consistent(keys)? {
        return Err(MemoryError::WrongKey);
    }
    let (id, key) = keys.current()?;
    let check = join(&key_check_with(&id, &key)?);
    schema::create(c)?;
    c.execute("INSERT INTO file VALUES (1, ?1, ?2)", (id.as_str(), check))?;
    Ok(())
}

fn connect(
    folder: &ControlDir,
    name: &str,
    keys: &dyn KeyProvider,
    busy_timeout: Duration,
) -> Result<(Connection, FileKey), MemoryError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        check_file(folder, &format!("{name}{suffix}"))?;
    }
    if !check_file(folder, name)? {
        // Created private here; on Unix, SQLite gives its other files the access of this one.
        folder.lock_file(name).map_err(access_error)?;
    }
    let path = folder.path().join(name);
    let mut c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    c.busy_timeout(busy_timeout)?;
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    // Until the file is accepted, closing must not write the log back to it.
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    c.pragma_update(None, "trusted_schema", false)?;
    c.pragma_update(None, "cell_size_check", true)?;
    // In one transaction, or a file being created now could be seen half made.
    let mut key = read_key(&*c.unchecked_transaction()?, keys)?;
    let mode: String = c.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    let erases: i64 = c.query_row("PRAGMA secure_delete = ON", [], |row| row.get(0))?;
    c.pragma_update(None, "synchronous", "FULL")?;
    if mode != "wal" || erases != 1 {
        return Err(StorageError::PragmaMismatch.into());
    }
    if key.is_none() {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Another process may have created the tables since the first look.
        if !schema::exists(&tx)? {
            create(&tx, keys)?;
        }
        key = read_key(&tx, keys)?;
        tx.commit()?;
    }
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    Ok((c, key.ok_or(MemoryError::NotAMemoryFile)?))
}
