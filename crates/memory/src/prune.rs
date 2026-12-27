//! Removing what is past the retention of the policy.

use crate::store::{Filter, MemoryError, Store};
use ads_core::memory_layers::MemoryLayersPolicy;
use rusqlite::{Connection, ToSql, Transaction, TransactionBehavior, params_from_iter};
use sha2::{Digest, Sha256};

const CODE_LABEL: &[u8] = b"urn:ads:memory:prune-code:1";
/// Bytes of the code, shown as twice as many hexadecimal digits.
const CODE_BYTES: usize = 8;
const DAY_MS: i64 = 86_400_000;

/// First millisecond that is still within `days`: what is exactly at the limit stays.
pub(crate) fn cutoff(now_ms: i64, days: u32) -> i64 {
    now_ms.saturating_sub(i64::from(days) * DAY_MS)
}

/// Events past their limit: the ones recorded here, then the imported ones.
pub(crate) fn stale(policy: &MemoryLayersPolicy, now_ms: i64) -> [Filter; 2] {
    let limits = &policy.retention;
    let days = [
        (false, limits.observation_days),
        (true, limits.imported_days),
    ];
    days.map(|(imported, days)| Filter {
        imported: Some(imported),
        until_ms: Some(cutoff(now_ms, days)),
        ..Filter::default()
    })
}

/// What a pruning would remove, and the code that confirms exactly that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pruning {
    /// Events recorded here, older than `retention.observation_days`.
    pub observations: u64,
    /// Imported events older than `retention.imported_days`.
    pub imported: u64,
    /// Marks of deleted events older than `delete.keep_tombstones_days`.
    pub tombstones: u64,
    pub code: String,
}

/// What `reclaim_space` did. The disk has the space back only when both steps worked.
#[derive(Debug)]
pub struct Reclaimed {
    /// The file was rewritten without the freed space.
    pub rewritten: Result<(), MemoryError>,
    /// `false` when the log could not be emptied: until it is, the file keeps its size.
    pub log_emptied: bool,
}

impl Store {
    /// Counts what is past its limit and gives the code of it. Changes nothing.
    pub fn preview_prune(
        &self,
        policy: &MemoryLayersPolicy,
        now_ms: i64,
    ) -> Result<Pruning, MemoryError> {
        self.pruning(&self.connection, policy, now_ms)
    }

    /// Removes what `preview_prune` counts now, when `code` is the one it gives. Only imported
    /// events leave a mark, so that another import does not bring them back. `false` when the
    /// removal is done but the log could not be emptied: see `truncate_log`.
    pub fn prune(
        &mut self,
        policy: &MemoryLayersPolicy,
        code: &str,
        now_ms: i64,
    ) -> Result<bool, MemoryError> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        if self.pruning(&tx, policy, now_ms)?.code != code {
            return Err(MemoryError::CodeRefused);
        }
        let marks = cutoff(now_ms, policy.delete.keep_tombstones_days);
        tx.execute("DELETE FROM tombstone WHERE time_ms < ?1", [marks])?;
        for filter in stale(policy, now_ms) {
            let (condition, values) = filter.condition();
            if filter.imported == Some(true) {
                let mark = format!(
                    "INSERT INTO tombstone SELECT id, {now_ms} FROM event WHERE {condition}"
                );
                tx.execute(&mark, params_from_iter(&values))?;
            }
            let delete = format!("DELETE FROM event WHERE {condition}");
            tx.execute(&delete, params_from_iter(&values))?;
        }
        tx.commit()?;
        Ok(self.truncate_log().unwrap_or(false))
    }

    /// Rewrites the file without the space that removed events left. Needs free disk space for
    /// a second file and blocks other writers meanwhile. The log is emptied also when that fails.
    pub fn reclaim_space(&mut self) -> Reclaimed {
        let rewritten = self.connection.execute_batch("VACUUM");
        Reclaimed {
            rewritten: rewritten.map_err(MemoryError::from),
            log_emptied: self.truncate_log().unwrap_or(false),
        }
    }

    fn pruning(
        &self,
        c: &Connection,
        policy: &MemoryLayersPolicy,
        now_ms: i64,
    ) -> Result<Pruning, MemoryError> {
        // The code covers the ids and not the clock, so it lives until the selection changes.
        let digest = |sql: &str, values: &[&dyn ToSql]| -> Result<(u64, Sha256), MemoryError> {
            let (mut count, mut hash) = (0, Sha256::new());
            let mut query = c.prepare(sql)?;
            let mut rows = query.query(values)?;
            while let Some(row) = rows.next()? {
                count += 1;
                // An id has no line break, so the list has one reading.
                hash.update(row.get::<_, String>(0)?);
                hash.update(b"\n");
            }
            Ok((count, hash))
        };
        let events = |filter: &Filter| {
            let (condition, values) = filter.condition();
            let sql = format!("SELECT id FROM event WHERE {condition} ORDER BY id");
            let values: Vec<_> = values.iter().map(|value| value as &dyn ToSql).collect();
            digest(&sql, &values)
        };
        let [own, imported] = stale(policy, now_ms);
        let marks = cutoff(now_ms, policy.delete.keep_tombstones_days);
        let sql = "SELECT id FROM tombstone WHERE time_ms < ?1 ORDER BY id";
        let parts = [events(&own)?, events(&imported)?, digest(sql, &[&marks])?];
        let [observations, imported, tombstones] = [0, 1, 2].map(|part: usize| parts[part].0);
        let hashes = parts.map(|(_, hash)| hash.finalize());
        let code = self.mac(
            CODE_LABEL,
            &[0, 1, 2].map(|part: usize| Some(&hashes[part][..])),
        );
        let digits = code[..CODE_BYTES].iter();
        Ok(Pruning {
            observations,
            imported,
            tombstones,
            code: digits.map(|byte| format!("{byte:02x}")).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::Links;
    use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::time::Duration;

    struct Keys;

    impl KeyProvider for Keys {
        fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
            Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
        }
        fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
            Ok(SecretKey::new(&[7; 32]))
        }
    }

    /// A failure of one step must not look like a failure of the other.
    #[test]
    fn the_rewrite_and_the_log_are_told_apart() {
        let links = Links::new("reclaim");
        let path = links.first.join("memory.db");
        let wait = Duration::from_secs(5);
        let (home, keys) = (links.hold(), Box::new(Keys));
        let mut store = Store::open(&path, &home, keys, Box::new(|_| None), wait).unwrap();
        let mut reclaim = |refused: fn(AuthAction<'_>) -> bool| {
            let rule = move |context: AuthContext<'_>| match refused(context.action) {
                true => Authorization::Deny,
                false => Authorization::Allow,
            };
            store.connection.authorizer(Some(rule)).unwrap();
            let done = store.reclaim_space();
            (done.rewritten.is_ok(), done.log_emptied)
        };
        assert_eq!(reclaim(|_| false), (true, true));
        let log = |action: AuthAction<'_>| matches!(action, AuthAction::Pragma { pragma_name, .. } if pragma_name == "wal_checkpoint");
        assert_eq!(reclaim(log), (true, false));
        // SQLite attaches the new file to write it.
        let rewrite = |action: AuthAction<'_>| matches!(action, AuthAction::Attach { .. });
        assert_eq!(reclaim(rewrite), (false, true));
    }
}
