//! Tables and versions of the memory database.

use crate::store::MemoryError;
use ads_storage::StorageError;
use rusqlite::{Connection, Row};

/// Marks the file as a memory database ("ADSM").
pub const APPLICATION_ID: i64 = 0x4144_534d;
pub const SCHEMA_VERSION: i64 = 1;

/// `folder`, `title` and `body` hold a nonce followed by the ciphertext. Everything else is clear.
/// `project` is a keyed hash of the folder, null when the folder is unknown or not absolute.
/// `tombstone` keeps the id of a deleted event and when it was deleted, never its content.
const STATEMENTS: &str = "
CREATE TABLE file (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    key_id TEXT NOT NULL,
    key_check BLOB NOT NULL
) STRICT;
CREATE TABLE event (
    id TEXT NOT NULL UNIQUE,
    session TEXT NOT NULL,
    tool TEXT NOT NULL,
    kind TEXT NOT NULL,
    time_ms INTEGER NOT NULL,
    size INTEGER NOT NULL,
    origin TEXT NOT NULL,
    project BLOB,
    folder BLOB NOT NULL,
    title BLOB NOT NULL,
    body BLOB NOT NULL
) STRICT;
CREATE INDEX event_session ON event (session, time_ms);
CREATE INDEX event_project ON event (project, time_ms, id);
CREATE INDEX event_time ON event (time_ms, id);
CREATE TABLE tombstone (
    id TEXT NOT NULL PRIMARY KEY,
    time_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
";

/// Whether the file already holds this schema; `false` for an empty file. Refuses a file with any
/// other object, or without the one row of `file` or `recovery`. Only reads.
pub(crate) fn exists(c: &Connection) -> Result<bool, MemoryError> {
    let integer = |name| c.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
    let version = integer("user_version")?;
    let objects: i64 = c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    if !accepts(integer("application_id")?, version, objects == 0)? {
        return Ok(false);
    }
    let reference = Connection::open_in_memory()?;
    reference.execute_batch(STATEMENTS)?;
    let recovery = has_recovery(c)?;
    if recovery {
        reference.execute_batch(RECOVERY)?;
    }
    let filled = |table| {
        let sql = format!("SELECT EXISTS (SELECT 1 FROM {table})");
        c.query_row(&sql, [], |row| row.get::<_, bool>(0))
    };
    let known = objects_of(c)? == objects_of(&reference)?
        && filled("file")?
        && (!recovery || filled("recovery")?);
    known
        .then_some(true)
        .ok_or(StorageError::UnsupportedSchema.into())
}

type Object = (String, String, String, Option<String>);

fn objects_of(c: &Connection) -> Result<Vec<Object>, MemoryError> {
    let sql = "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name";
    let mut query = c.prepare(sql)?;
    let row = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
    let rows = query.query_map([], row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether a file with these marks holds this schema; `false` for one that holds nothing yet.
pub(crate) fn accepts(id: i64, version: i64, no_objects: bool) -> Result<bool, MemoryError> {
    match id {
        0 if version == 0 && no_objects => return Ok(false),
        APPLICATION_ID if version > 0 => {}
        _ => return Err(MemoryError::NotAMemoryFile),
    }
    if version > SCHEMA_VERSION {
        return Err(MemoryError::SchemaTooNew {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(true)
}

pub(crate) fn create(c: &Connection) -> Result<(), MemoryError> {
    c.execute_batch(STATEMENTS)?;
    c.pragma_update(None, "application_id", APPLICATION_ID)?;
    c.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// The memory key sealed under the recovery code: a nonce followed by the ciphertext. The table
/// is made with the first code, so its absence says that there is none. Programs that do not
/// know it ignore it, so the version of the file stays the same.
const RECOVERY: &str = "
CREATE TABLE IF NOT EXISTS recovery (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    sealed BLOB NOT NULL
) STRICT;
";

pub(crate) fn has_recovery(c: &Connection) -> Result<bool, MemoryError> {
    let sql =
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'recovery')";
    Ok(c.query_row(sql, [], |row| row.get(0))?)
}

/// Keeps `sealed` in place of the previous one, if any.
pub(crate) fn put_recovery(c: &Connection, sealed: &[u8]) -> Result<(), MemoryError> {
    c.execute_batch(RECOVERY)?;
    c.execute("INSERT OR REPLACE INTO recovery VALUES (1, ?1)", [sealed])?;
    Ok(())
}
