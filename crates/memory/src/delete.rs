//! Deleting records and keeping their content-free marks.

use crate::store::{Filter, MemoryError, ProjectKey, Store};
use rusqlite::{Connection, TransactionBehavior, params_from_iter};
use std::fmt;

const CODE_LABEL: &[u8] = b"urn:ads:memory:delete-code:1";
/// Bytes of the code, shown as twice as many hexadecimal digits.
const CODE_BYTES: usize = 8;

/// What to delete.
#[derive(Clone, PartialEq, Eq)]
pub enum Selection {
    Session(String),
    Project(ProjectKey),
    /// The project of this folder, in any spelling. Folders below it are other projects.
    Folder(String),
    /// From the first millisecond up to, and not including, the second one.
    Period {
        from_ms: i64,
        until_ms: i64,
    },
}

impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Selection { .. }")
    }
}

/// What a deletion would remove, and the code that confirms exactly that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub events: u64,
    pub code: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deleted {
    pub events: u64,
    /// `false` when another user of the file held the log: the events are deleted, but their
    /// encrypted bytes may stay in the log until `truncate_log` succeeds.
    pub log_truncated: bool,
}

fn empty_log(c: &Connection) -> Result<bool, MemoryError> {
    let sql = "PRAGMA wal_checkpoint(TRUNCATE)";
    let (blocked, frames, moved): (i64, i64, i64) = c.query_row(sql, [], |row| row.try_into())?;
    // Without a write-ahead log, both counts are -1.
    Ok(blocked == 0 && frames >= 0 && moved == frames)
}

impl Store {
    /// Counts the selection and gives its code. Changes nothing.
    pub fn preview(&self, selection: &Selection) -> Result<Preview, MemoryError> {
        let filter = self.filter(selection)?;
        self.confirmation(&self.connection, selection, &filter)
    }

    /// Deletes the selection when `code` is the one `preview` gives for it now. `now_ms` is kept
    /// in the marks, for the retention to remove them later.
    pub fn delete(
        &mut self,
        selection: &Selection,
        code: &str,
        now_ms: i64,
    ) -> Result<Deleted, MemoryError> {
        let filter = self.filter(selection)?;
        let behavior = TransactionBehavior::Immediate;
        let tx = rusqlite::Transaction::new_unchecked(&self.connection, behavior)?;
        // Compared with the write lock held, so nothing enters the selection afterwards.
        let current = self.confirmation(&tx, selection, &filter)?;
        if current.code != code {
            return Err(MemoryError::CodeRefused);
        }
        let (condition, values) = filter.condition();
        let mark =
            format!("INSERT INTO tombstone SELECT id, {now_ms} FROM event WHERE {condition}");
        tx.execute(&mark, params_from_iter(&values))?;
        let delete = format!("DELETE FROM event WHERE {condition}");
        tx.execute(&delete, params_from_iter(&values))?;
        tx.commit()?;
        Ok(Deleted {
            events: current.events,
            // The deletion is already done, so a failure here must not look like its failure.
            log_truncated: self.truncate_log().unwrap_or(false),
        })
    }

    /// Moves the write-ahead log into the file and empties it. `false` when another user of the
    /// file held it for longer than the timeout, or when the file has no such log now.
    pub fn truncate_log(&self) -> Result<bool, MemoryError> {
        empty_log(&self.connection)
    }

    fn filter(&self, selection: &Selection) -> Result<Filter, MemoryError> {
        let mut filter = Filter::default();
        match selection {
            Selection::Session(session) => filter.session = Some(session.clone()),
            Selection::Project(key) => filter.project = Some(*key),
            Selection::Folder(folder) => {
                let key = self.project_key(folder);
                filter.project = Some(key.ok_or(MemoryError::InvalidField("folder"))?);
            }
            Selection::Period { from_ms, until_ms } if from_ms < until_ms => {
                (filter.from_ms, filter.until_ms) = (Some(*from_ms), Some(*until_ms));
            }
            Selection::Period { .. } => return Err(MemoryError::InvalidField("period")),
        }
        Ok(filter)
    }

    /// The code covers the selection and the id of every event in it.
    fn confirmation(
        &self,
        c: &Connection,
        selection: &Selection,
        filter: &Filter,
    ) -> Result<Preview, MemoryError> {
        let (condition, values) = filter.condition();
        let sql = format!("SELECT id FROM event WHERE {condition} ORDER BY id");
        let mut query = c.prepare(&sql)?;
        let ids = query.query_map(params_from_iter(values), |row| row.get::<_, String>(0))?;
        let ids = ids.collect::<Result<Vec<_>, _>>()?;
        let (kind, value) = match selection {
            Selection::Session(session) => ("session", session.clone().into_bytes()),
            Selection::Project(key) => ("project", key.0.to_vec()),
            Selection::Folder(_) => {
                let key = filter.project.map(|key| key.0.to_vec());
                ("folder", key.unwrap_or_default())
            }
            Selection::Period { from_ms, until_ms } => {
                let ends = [from_ms.to_be_bytes(), until_ms.to_be_bytes()];
                ("period", ends.concat())
            }
        };
        let mut fields = vec![Some(kind.as_bytes()), Some(&value[..])];
        fields.extend(ids.iter().map(|id| Some(id.as_bytes())));
        let code = self.mac(CODE_LABEL, &fields);
        let digits = code[..CODE_BYTES].iter();
        Ok(Preview {
            events: ids.len() as u64,
            code: digits.map(|byte| format!("{byte:02x}")).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_a_log_has_none_to_empty() {
        let c = Connection::open_in_memory().unwrap();
        let mode: String = c
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_ne!(mode, "wal");
        assert!(!empty_log(&c).unwrap());
    }
}
