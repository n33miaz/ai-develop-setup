//! Opening the memory database, writing records to it and reading them back.

use crate::{inspect, schema};
use ads_core::memory_layers::CaptureEvent;
use ads_private_dir::{ControlDir, Identity, is_network_path, same_name};
use ads_storage::StorageError;
use ads_storage::cipher::{
    AssociatedData, ChainKey, CipherError, Ciphertext, KeyId, KeyProvider, SecretKey, decrypt,
    encrypt_with, key_check_with, provider_is_consistent, verify_key_check_with,
};
use rusqlite::types::Value;
use rusqlite::{
    Connection, OpenFlags, Row, TransactionBehavior, config::DbConfig, params_from_iter,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, io};
use zeroize::Zeroizing;

/// The usual name of the store, in the private folder of the user.
pub const STORE_FILE: &str = "memory.db";

/// Categories only: never a path, an id or any other data of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    InvalidPath,
    NetworkPath,
    /// The place is in the private folder of the memory, and is not the usual one of the store.
    Reserved,
    /// SQLite would take the store for a file of its own.
    ManagedName,
    NotPrivate,
    ElevatedSession,
    WrongKey,
    NotAMemoryFile,
    /// The file has the mark of a backup copy.
    IsCopy,
    /// The file is missing or empty, and the caller asked for a store that exists.
    NoStore,
    SchemaTooNew {
        found: i64,
        supported: i64,
    },
    InvalidField(&'static str),
    /// The code is of another selection, or the selection changed since.
    CodeRefused,
    /// The disk has no hard links, so there is no safe way to name the new file.
    NoHardLink,
    Storage(StorageError),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidPath => {
                "the file must have an absolute path that ends with the name of the file"
            }
            Self::NetworkPath => "the file must be on a local drive",
            Self::Reserved => "the private folder of the memory takes only its own store",
            Self::ManagedName => "SQLite manages the files with such a name; choose another name",
            Self::NotPrivate => "only your account may have access to the folder and its files",
            Self::ElevatedSession => ads_private_dir::ELEVATED_SESSION,
            Self::WrongKey => "the key does not open this file",
            Self::NotAMemoryFile => "the file is not a memory database",
            Self::IsCopy => "the file is a backup copy; `restore` makes a store from it",
            Self::NoStore => "the file is missing or empty, so there is no store in it",
            Self::SchemaTooNew { found, supported } => {
                return write!(
                    f,
                    "memory: update the program: the file has version {found}, newer than {supported}"
                );
            }
            Self::CodeRefused => "the code does not match what would be deleted now",
            Self::NoHardLink => "use a folder on a disk with hard links; nothing was written",
            Self::InvalidField(field) => return write!(f, "memory: invalid {field}"),
            Self::Storage(error) => return write!(f, "memory: {error:?}"),
        };
        write!(f, "memory: {text}")
    }
}

impl std::error::Error for MemoryError {}

impl From<StorageError> for MemoryError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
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

/// The original text names the path, so only its category is kept. What another process holds for
/// a moment is busy.
fn access_error(error: io::Error) -> MemoryError {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    const DELETE_PENDING: i32 = 303;
    let held = [SHARING_VIOLATION, LOCK_VIOLATION, DELETE_PENDING].map(Some);
    if cfg!(windows) && held.contains(&error.raw_os_error()) {
        return StorageError::Busy.into();
    }
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory => MemoryError::NotPrivate,
        _ => StorageError::from(error).into(),
    }
}

/// `access_error` for a file of the store. Windows also denies, for a moment, a file that another
/// process is removing.
pub(crate) fn file_error(error: io::Error) -> MemoryError {
    let denied = error.kind() == io::ErrorKind::PermissionDenied;
    if cfg!(windows) && denied && error.raw_os_error().is_some() {
        return StorageError::Busy.into();
    }
    access_error(error)
}

const KINDS: [(CaptureEvent, &str); 6] = [
    (CaptureEvent::Start, "start"),
    (CaptureEvent::Prompt, "prompt"),
    (CaptureEvent::Tool, "tool"),
    (CaptureEvent::Failure, "failure"),
    (CaptureEvent::Stop, "stop"),
    (CaptureEvent::End, "end"),
];

fn kind_name(kind: CaptureEvent) -> &'static str {
    let known = KINDS.iter().find(|(known, _)| *known == kind);
    known.expect("every kind has a name").1
}

/// The names of `Record::imported` in the column `origin`.
const ORIGINS: [(bool, &str); 2] = [(false, "recorded"), (true, "imported")];

fn origin_name(imported: bool) -> &'static str {
    let known = ORIGINS.iter().find(|(known, _)| *known == imported);
    known.expect("both origins have a name").1
}

/// One name for all spellings of a folder; `None` when it is not absolute. The caller gives
/// `MemoryLayersPolicy::folder_name`, so that the store has no second normalization.
pub type Normalize = Box<dyn Fn(&str) -> Option<String> + Send>;

/// Stands for a folder in the clear column `project`: a keyed hash, useless without the key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProjectKey(pub [u8; 32]);

impl fmt::Debug for ProjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProjectKey { .. }")
    }
}

const PROJECT_LABEL: &[u8] = b"urn:ads:memory:project-key:1";

/// Events by their clear columns. An absent field does not restrict.
#[derive(Clone, Default)]
pub struct Filter {
    pub session: Option<String>,
    pub project: Option<ProjectKey>,
    pub tool: Option<String>,
    pub kind: Option<CaptureEvent>,
    /// First millisecond of the period.
    pub from_ms: Option<i64>,
    /// First millisecond after the period.
    pub until_ms: Option<i64>,
    pub imported: Option<bool>,
}

impl fmt::Debug for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Filter { .. }")
    }
}

impl Filter {
    /// The condition after `WHERE` and the values of its parameters.
    pub(crate) fn condition(&self) -> (String, Vec<Value>) {
        let text = |text: &str| Value::Text(text.to_owned());
        let parts = [
            ("session =", self.session.as_deref().map(text)),
            (
                "project =",
                self.project.map(|key| Value::Blob(key.0.into())),
            ),
            ("tool =", self.tool.as_deref().map(text)),
            ("kind =", self.kind.map(|kind| text(kind_name(kind)))),
            ("time_ms >=", self.from_ms.map(Value::Integer)),
            ("time_ms <", self.until_ms.map(Value::Integer)),
            (
                "origin =",
                self.imported.map(|imported| text(origin_name(imported))),
            ),
        ];
        let (mut condition, mut values) = ("true".to_owned(), Vec::new());
        for (part, value) in parts {
            if let Some(value) = value {
                condition += &format!(" AND {part} ?");
                values.push(value);
            }
        }
        (condition, values)
    }
}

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
    /// Ties the value of `column` to its table, row, column and the clear columns of the row.
    fn associated_data(&self, column: &str, project: Option<ProjectKey>) -> Vec<u8> {
        let row = (&self.id, &self.session, &self.tool, self.time_ms);
        let (kind, origin) = (kind_name(self.kind), origin_name(self.imported));
        let project = project.map(|key| key.0);
        serde_json::json!(["event", column, row, kind, origin, project])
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
    /// The id was deleted before, so the record was not stored again.
    pub deleted_before: u64,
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
    Ok(data
        .ok_or(MemoryError::InvalidPath)?
        .join("ads")
        .join(STORE_FILE))
}

/// The folder and the name of a new file or of a store. Checks where it is and creates nothing.
pub(crate) fn location(path: &Path) -> Result<(&Path, &str), MemoryError> {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.starts_with("//") || is_network_path(path) {
        return Err(MemoryError::NetworkPath);
    }
    let folder = path.parent().filter(|_| path.is_absolute());
    let name = path.file_name().and_then(|name| name.to_str());
    // A colon would name a stream of another file on Windows.
    // `ControlDir` opens no file with a backslash in its name.
    let name = name.filter(|name| !name.contains([':', '\\']));
    // `file_name` drops a final separator or `.`, and with either the path names a folder.
    let given = path.as_os_str().as_encoded_bytes();
    let name = name.filter(|name| given.ends_with(name.as_bytes()));
    let (folder, name) = folder.zip(name).ok_or(MemoryError::InvalidPath)?;
    #[cfg(windows)]
    ads_private_dir::check_child_name(name).map_err(|_| MemoryError::InvalidPath)?;
    if !Identity::current().map_err(access_error)?.creates_as_user() {
        return Err(MemoryError::ElevatedSession);
    }
    // The nearest folder that exists tells the real drive before anything is created.
    if nearest(folder).is_some_and(|path| is_network_path(&path)) {
        return Err(MemoryError::NetworkPath);
    }
    Ok((folder, name))
}

/// The real path of the nearest folder that exists.
fn nearest(folder: &Path) -> Option<PathBuf> {
    let mut folders = folder.ancestors();
    folders.find_map(|path| path.canonicalize().ok())
}

/// Whether the real path `folder` is `home` or below it: whoever owns that private folder may
/// replace or remove what is in it.
pub(crate) fn is_reserved(folder: &Path, home: &ControlDir) -> io::Result<bool> {
    Ok(folder.starts_with(home.real_path()?))
}

/// Refuses the file `name` of `folder`, by its real path, when the place is reserved and is not the
/// usual one of the store.
pub(crate) fn check_reserved(
    folder: &Path,
    name: &str,
    home: &ControlDir,
) -> Result<(), MemoryError> {
    let reserved = nearest(folder).map_or(Ok(false), |real| is_reserved(&real, home));
    if !reserved.map_err(access_error)? {
        return Ok(());
    }
    let real = home.real_path().map_err(access_error)?;
    let usual = same_name(name, STORE_FILE) && folder.canonicalize().is_ok_and(|to| to == real);
    usual.then_some(()).ok_or(MemoryError::Reserved)
}

/// `check_reserved` for a held folder, by the path it has now: a link in the given path may lead to
/// another folder since that one was checked. Runs before a file is created or opened in it.
pub(crate) fn check_held_place(
    folder: &ControlDir,
    name: &str,
    home: &ControlDir,
) -> Result<(), MemoryError> {
    check_reserved(&folder.real_path().map_err(access_error)?, name, home)
}

/// The name of the database whose journal would have this name.
pub(crate) fn journal_of(name: &str) -> Option<&str> {
    let (file, suffix) = name.rsplit_once('-')?;
    let mut journals = ["journal", "wal", "shm"].iter();
    let named = journals.any(|known| suffix.eq_ignore_ascii_case(known));
    named.then_some(file)
}

/// The folder and the name of a store at `path`, given the private folder `home` of the user. The
/// one check of a path that a store is to have, before anything is created.
pub(crate) fn place<'a>(
    path: &'a Path,
    home: &ControlDir,
) -> Result<(&'a Path, &'a str), MemoryError> {
    let (folder, name) = location(path)?;
    check_reserved(folder, name, home)?;
    if journal_of(name).is_some() {
        return Err(MemoryError::ManagedName);
    }
    Ok((folder, name))
}

/// Refuses a path that no store may have, given the private folder `home` of the user.
pub fn check_place(path: &Path, home: &ControlDir) -> Result<(), MemoryError> {
    place(path, home).map(drop)
}

/// Checks one file of the store and tells whether it exists.
pub(crate) fn check_file(folder: &ControlDir, name: &str) -> Result<bool, MemoryError> {
    folder.has_private_file(name).map_err(file_error)
}

/// One open at a time in this process, so a new file is closed before SQLite locks it.
static OPENING: Mutex<()> = Mutex::new(());

/// The open memory database of one user.
pub struct Store {
    pub(crate) connection: Connection,
    pub(crate) keys: Box<dyn KeyProvider + Send>,
    pub(crate) key: FileKey,
    normalize: Normalize,
    /// Held so that the folder is not replaced while the file is open.
    _folder: ControlDir,
    /// The file that is open, as in `EntryInfo::id`.
    pub(crate) file: [u64; 3],
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Store { .. }")
    }
}

impl Store {
    /// Opens the file, creating it when missing. A refused file is not changed. In `home`, the
    /// private folder of the user, only the usual place of the store is accepted.
    pub fn open(
        path: &Path,
        home: &ControlDir,
        keys: Box<dyn KeyProvider + Send>,
        normalize: Normalize,
        busy_timeout: Duration,
    ) -> Result<Self, MemoryError> {
        Self::open_with(path, home, keys, normalize, busy_timeout, true)
    }

    /// `open` for a store that already exists: a missing or empty file is refused with `NoStore`
    /// and stays as it is.
    pub fn open_existing(
        path: &Path,
        home: &ControlDir,
        keys: Box<dyn KeyProvider + Send>,
        normalize: Normalize,
        busy_timeout: Duration,
    ) -> Result<Self, MemoryError> {
        Self::open_with(path, home, keys, normalize, busy_timeout, false)
    }

    fn open_with(
        path: &Path,
        home: &ControlDir,
        keys: Box<dyn KeyProvider + Send>,
        normalize: Normalize,
        busy_timeout: Duration,
        create: bool,
    ) -> Result<Self, MemoryError> {
        let _one = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = Instant::now() + busy_timeout;
        // SQLite does not wait for every lock while a file is created or its last user leaves.
        let (folder, file, connection, key) = loop {
            let opened = place(path, home).and_then(|(folder, name)| {
                let folder = ControlDir::open_user_owned(folder, create);
                let folder = folder.map_err(|error| match error.kind() {
                    io::ErrorKind::NotFound if !create => MemoryError::NoStore,
                    _ => access_error(error),
                })?;
                check_held_place(&folder, name, home)?;
                let (connection, key) =
                    connect(&folder, name, &*keys, busy_timeout, deadline, create)?;
                let file = folder.entry_info(name).map_err(file_error)?.id;
                Ok((folder, file, connection, key))
            });
            match opened {
                Err(MemoryError::Storage(StorageError::Busy)) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                // Only here: damage found later is damage to a file already known as a memory one.
                Err(MemoryError::Storage(StorageError::Corrupt)) => {
                    return Err(MemoryError::NotAMemoryFile);
                }
                result => break result?,
            }
        };
        Ok(Self {
            connection,
            keys,
            key,
            normalize,
            _folder: folder,
            file,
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
        for (record, (project, [folder, title, body])) in records.iter().zip(&sealed) {
            let sql = "SELECT EXISTS (SELECT 1 FROM tombstone WHERE id = ?1)";
            if tx.query_row(sql, [&record.id], |row| row.get(0))? {
                written.deleted_before += 1;
                continue;
            }
            let added = tx.execute(
                "INSERT INTO event VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (id) DO NOTHING",
                (
                    &record.id,
                    &record.session,
                    &record.tool,
                    kind_name(record.kind),
                    record.time_ms,
                    record.body.len() as i64,
                    origin_name(record.imported),
                    project.map(|key| key.0),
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

    /// How many events match.
    pub fn count(&self, filter: &Filter) -> Result<u64, MemoryError> {
        let (condition, values) = filter.condition();
        let sql = format!("SELECT count(*) FROM event WHERE {condition}");
        let mut query = self.connection.prepare(&sql)?;
        let count: i64 = query.query_row(params_from_iter(values), |row| row.get(0))?;
        Ok(count as u64)
    }

    /// Up to `limit` matching events, newest first. The next page starts after the time and id
    /// of the last event of this one.
    pub fn page(
        &self,
        filter: &Filter,
        after: Option<(i64, &str)>,
        limit: u32,
    ) -> Result<Vec<Record>, MemoryError> {
        let (mut condition, mut values) = filter.condition();
        if let Some((time_ms, id)) = after {
            condition += " AND (time_ms, id) < (?, ?)";
            values.extend([Value::Integer(time_ms), Value::Text(id.to_owned())]);
        }
        values.push(Value::Integer(limit.into()));
        let sql =
            format!("SELECT * FROM event WHERE {condition} ORDER BY time_ms DESC, id DESC LIMIT ?");
        let mut query = self.connection.prepare(&sql)?;
        let rows = query.query_and_then(params_from_iter(values), |row| self.unseal(row))?;
        rows.collect()
    }

    /// The key of a folder; `None` when the folder is not absolute.
    pub fn project_key(&self, folder: &str) -> Option<ProjectKey> {
        let name = (self.normalize)(folder)?;
        Some(ProjectKey(
            self.mac(PROJECT_LABEL, &[Some(name.as_bytes())]),
        ))
    }

    /// Keyed hash of `fields`, with a key derived from the memory key under `label`.
    pub(crate) fn mac(&self, label: &[u8], fields: &[Option<&[u8]>]) -> [u8; 32] {
        let derived = Zeroizing::new(ChainKey::derive(&self.key.1).mac(&[Some(label)]));
        ChainKey::derive(&SecretKey::new(&derived)).mac(fields)
    }

    fn seal(&self, record: &Record) -> Result<(Option<ProjectKey>, [Vec<u8>; 3]), MemoryError> {
        record.check_names()?;
        let folder = record.folder.as_deref().unwrap_or_default();
        let project = self.project_key(folder);
        let seal = |column, text: &str| -> Result<Vec<u8>, MemoryError> {
            let data = record.associated_data(column, project);
            let data = AssociatedData(&[Some(&data)]);
            let (id, key) = &self.key;
            Ok(join(&encrypt_with(id, key, &data, text.as_bytes())?))
        };
        let sealed = [
            seal("folder", folder)?,
            seal("title", &record.title)?,
            seal("body", &record.body)?,
        ];
        Ok((project, sealed))
    }

    fn unseal(&self, row: &Row<'_>) -> Result<Record, MemoryError> {
        unseal(row, &self.key.0, &*self.keys)
    }
}

/// The event of a row, opened with the key `id` of its file.
pub(crate) fn unseal(
    row: &Row<'_>,
    id: &KeyId,
    keys: &dyn KeyProvider,
) -> Result<Record, MemoryError> {
    let altered = MemoryError::Storage(StorageError::Tampered);
    let kind: String = row.get("kind")?;
    let kind = KINDS.iter().find(|(_, name)| *name == kind);
    let origin: String = row.get("origin")?;
    let origin = ORIGINS.iter().find(|(_, name)| *name == origin);
    let project = row.get::<_, Option<[u8; 32]>>("project");
    let project = project.map_err(|_| altered)?.map(ProjectKey);
    let mut record = Record {
        id: row.get("id")?,
        session: row.get("session")?,
        tool: row.get("tool")?,
        kind: kind.ok_or(altered)?.0,
        time_ms: row.get("time_ms")?,
        imported: origin.ok_or(altered)?.0,
        folder: None,
        title: String::new(),
        body: String::new(),
    };
    let open = |column| -> Result<String, MemoryError> {
        let sealed = split(id, &row.get::<_, Vec<u8>>(column)?)?;
        let data = record.associated_data(column, project);
        let text = decrypt(keys, &AssociatedData(&[Some(&data)]), &sealed)?;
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
pub(crate) fn read_key(
    c: &Connection,
    keys: &dyn KeyProvider,
) -> Result<Option<FileKey>, MemoryError> {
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

/// `read_key` for a file that is to be a store. Call it in a transaction: the file that was looked at
/// before the opening may be another one by now, so its mark is read again here, with the key.
fn store_key(c: &Connection, keys: &dyn KeyProvider) -> Result<Option<FileKey>, MemoryError> {
    if schema::mark(c)? == schema::COPY_ID {
        return Err(MemoryError::IsCopy);
    }
    read_key(c, keys)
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

/// Opens the file `name` of the held folder in SQLite, which takes only a path: the one the
/// folder has right now, checked again before SQLite reads or writes anything.
pub(crate) fn open_held(
    folder: &ControlDir,
    name: &str,
    flags: OpenFlags,
) -> Result<(Connection, PathBuf), MemoryError> {
    let real = folder.real_path().map_err(access_error)?;
    let connection = Connection::open_with_flags(real.join(name), flags);
    folder.check_path(&real).map_err(access_error)?;
    Ok((connection?, real))
}

fn connect(
    folder: &ControlDir,
    name: &str,
    keys: &dyn KeyProvider,
    busy_timeout: Duration,
    deadline: Instant,
    create_missing: bool,
) -> Result<(Connection, FileKey), MemoryError> {
    // The path of the folder that was checked, without the links that were in the given one. Windows
    // refuses it here, before a file is created, when a link leads to another folder by now.
    if is_network_path(&folder.real_path().map_err(access_error)?) {
        return Err(MemoryError::NetworkPath);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        check_file(folder, &format!("{name}{suffix}"))?;
    }
    inspect::wait(folder, name, deadline)?;
    if !check_file(folder, name)? {
        if !create_missing {
            return Err(MemoryError::NoStore);
        }
        // Created private here; on Unix, SQLite gives its other files the access of this one.
        drop(folder.lock_file(name).map_err(file_error)?);
    }
    // A backup names its file with a URI: see `backup::vacuum_into`.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI;
    let (mut c, real) = open_held(folder, name, flags)?;
    c.busy_timeout(busy_timeout)?;
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    // Until the file is accepted, closing must not write the log back to it.
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    c.pragma_update(None, "trusted_schema", false)?;
    c.pragma_update(None, "cell_size_check", true)?;
    // In one transaction, or a file being created now could be seen half made.
    let mut key = store_key(&*c.unchecked_transaction()?, keys)?;
    // Before the journal mode, which writes the header of an empty file.
    if key.is_none() && !create_missing {
        return Err(MemoryError::NoStore);
    }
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
        key = store_key(&tx, keys)?;
        tx.commit()?;
    }
    // SQLite opened its other files by the path meanwhile.
    folder.check_path(&real).map_err(access_error)?;
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    Ok((c, key.ok_or(MemoryError::NotAMemoryFile)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_denied_file_can_be_busy() {
        // What the system answers when access is denied.
        let denied = || io::Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 });
        assert_eq!(access_error(denied()), MemoryError::NotPrivate);
        let file = if cfg!(windows) {
            StorageError::Busy.into()
        } else {
            MemoryError::NotPrivate
        };
        assert_eq!(file_error(denied()), file);
    }

    struct Keys;

    impl KeyProvider for Keys {
        fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
            Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
        }
        fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
            Ok(SecretKey::new(&[7; 32]))
        }
    }

    /// The database is opened, or created, in the folder that was checked and is held.
    #[test]
    fn a_link_that_changes_after_the_folder_is_held_does_not_move_the_store() {
        let connect = |folder: &ControlDir| {
            let wait = Duration::from_secs(5);
            connect(
                folder,
                "memory.db",
                &Keys,
                wait,
                Instant::now() + wait,
                true,
            )
        };
        for existing in [true, false] {
            let links = crate::links::Links::new("store-link");
            for path in [&links.first, &links.second] {
                let folder = ControlDir::open_user_owned(path, false).unwrap();
                if existing {
                    let c = connect(&folder).unwrap().0;
                    let mark = path == &links.first;
                    c.execute("INSERT INTO tombstone VALUES (?1, 0)", [mark.to_string()])
                        .unwrap();
                }
            }
            let held = links.hold();
            links.change();
            let opened = connect(&held);
            if !cfg!(target_os = "linux") {
                // Only Linux tells where the held folder is, so the store is refused.
                let refused = MemoryError::Storage(StorageError::Io);
                assert_eq!(opened.err(), Some(refused));
                for path in [&links.first, &links.second] {
                    assert_eq!(path.join("memory.db").exists(), existing);
                }
                continue;
            }
            let c = opened.unwrap().0;
            if existing {
                let sql = "SELECT id FROM tombstone";
                let mark: String = c.query_row(sql, [], |row| row.get(0)).unwrap();
                assert_eq!(mark, "true");
            } else {
                assert!(links.first.join("memory.db").exists());
                assert!(crate::links::names(&links.second).is_empty());
            }
        }
    }

    /// The look at the given path does not decide: the folder that is held does.
    #[test]
    fn a_link_that_changes_after_the_place_is_checked_does_not_lead_a_store_into_the_reserved_one()
    {
        let links = crate::links::Links::new("store-reserved");
        let home = ControlDir::open_user_owned(&links.second, false).unwrap();
        let path = links.held.join("other.db");
        assert_eq!(check_place(&path, &home), Ok(()));
        links.change();
        let wait = Duration::from_secs(5);
        for open in [Store::open, Store::open_existing] {
            let opened = open(&path, &home, Box::new(Keys), Box::new(|_| None), wait);
            assert_eq!(opened.err(), Some(MemoryError::Reserved));
            assert!(crate::links::names(&links.second).is_empty());
        }
    }

    #[test]
    fn a_store_takes_no_name_that_sqlite_manages() {
        let links = crate::links::Links::new("store-managed");
        let home = ControlDir::open_user_owned(&links.second, false).unwrap();
        let managed = Err(MemoryError::ManagedName);
        for (name, expected) in [
            ("live.db-journal", managed),
            ("live.db-WAL", managed),
            ("-shm", managed),
            ("memory-backup-20260115T080000000Z.db", Ok(())),
            ("live-wal.db", Ok(())),
            ("journal", Ok(())),
        ] {
            assert_eq!(
                check_place(&links.first.join(name), &home),
                expected,
                "{name}"
            );
        }
    }

    /// Another folder may take the path between the look at the held folder and SQLite.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_that_takes_the_path_before_sqlite_stays_untouched() {
        use crate::links::{Links, contents};
        let wait = Duration::from_secs(5);
        for (existing, call) in [(true, 1), (false, 1), (true, 2), (false, 2)] {
            let links = Links::new("store-replaced");
            if existing {
                for path in [&links.first, &links.second] {
                    let folder = ControlDir::open_user_owned(path, false).unwrap();
                    let deadline = Instant::now() + wait;
                    drop(connect(&folder, "memory.db", &Keys, wait, deadline, true).unwrap());
                }
            }
            let before = contents(&links.second);
            let held = ControlDir::open_user_owned(&links.first, false).unwrap();
            links.replace_after(call);
            let opened = connect(&held, "memory.db", &Keys, wait, Instant::now() + wait, true);
            assert!(links.moved().exists(), "the folder was not replaced");
            assert_eq!(contents(&links.first), before, "{existing} {call}");
            // Asked again right before SQLite, the path is the new one; after that, it is refused.
            let refused = (call == 2).then_some(MemoryError::Storage(StorageError::Io));
            assert_eq!(opened.err(), refused);
        }
    }

    /// The first opening and the next ones take the same names.
    #[cfg(unix)]
    #[test]
    fn a_name_with_a_backslash_is_refused_before_the_file_exists() {
        let links = crate::links::Links::new("store-name");
        let path = links.first.join("a\\b.db");
        for _ in 0..2 {
            let wait = Duration::from_secs(5);
            let home = ControlDir::open_user_owned(&links.second, false).unwrap();
            let opened = Store::open(&path, &home, Box::new(Keys), Box::new(|_| None), wait);
            assert_eq!(opened.err(), Some(MemoryError::InvalidPath));
            assert!(crate::links::names(&links.first).is_empty());
        }
    }

    #[test]
    fn a_file_held_by_another_process_is_busy() {
        let expected = if cfg!(windows) {
            StorageError::Busy
        } else {
            StorageError::Io
        };
        for code in [32, 33, 303] {
            let error = || io::Error::from_raw_os_error(code);
            assert_eq!(file_error(error()), expected.into(), "{code}");
            assert_eq!(access_error(error()), expected.into(), "{code}");
        }
        // A failure of the device, on Windows.
        let failed = io::Error::from_raw_os_error(1117);
        assert_eq!(file_error(failed), StorageError::Io.into());
    }
}
