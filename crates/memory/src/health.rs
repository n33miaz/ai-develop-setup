//! Counts of the real store for the health check of the policy.

use crate::backup::{self, CopyError};
use crate::prune;
use crate::store::{MemoryError, Store};
use ads_core::memory_layers::{Breach, MemoryLayersPolicy, StoreCounts};
use ads_storage::StorageError;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, io};

/// What the health check found.
#[derive(Debug)]
pub struct Health {
    /// `backups` is 0 when the copies were not counted.
    pub counts: StoreCounts,
    pub breaches: Vec<Breach>,
    /// The counted copies: `None` without a configured folder, and the reason when `backup` refuses
    /// the folder, because of its path or because it is not private.
    pub copies: Result<Option<usize>, CopyError>,
}

impl Store {
    /// Counts for `MemoryLayersPolicy::health`, and the limits it says are crossed. Changes
    /// nothing. `logs` is the folder of the log files, when there is one. Every copy in the
    /// backup folder is read whole, because only valid ones count. A folder that `backup` refuses
    /// does not stop the other counts; a copy that cannot be read is an error.
    pub fn health(
        &self,
        policy: &MemoryLayersPolicy,
        logs: Option<&Path>,
        now_ms: i64,
    ) -> Result<Health, MemoryError> {
        let file = self.connection.path().unwrap_or_default();
        let mut counts = StoreCounts::default();
        for suffix in ["", "-wal"] {
            counts.store_bytes += match fs::metadata(format!("{file}{suffix}")) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                found => found.map_err(StorageError::from)?.len(),
            };
        }
        for filter in prune::stale(policy, now_ms) {
            counts.observations_older_than_limit += self.count(&filter)?;
        }
        if let Some(logs) = logs {
            let limit = prune::cutoff(now_ms, policy.retention.log_days);
            counts.log_files_older_than_limit = old_files(logs, limit)?;
        }
        let copies = match backup::refusal(policy) {
            Some(error) => Err(error),
            None => Ok(self.count_copies(policy)?),
        };
        if let Ok(Some(copies)) = copies {
            counts.backups = u32::try_from(copies).unwrap_or(u32::MAX);
        }
        Ok(Health {
            counts,
            breaches: policy.health(&counts),
            copies,
        })
    }
}

/// Files directly in `folder` last changed before `limit_ms`; none when it does not exist.
fn old_files(folder: &Path, limit_ms: i64) -> Result<u64, MemoryError> {
    let limit = UNIX_EPOCH + Duration::from_millis(limit_ms.max(0) as u64);
    let mut old = 0;
    for entry in backup::entries(folder)? {
        // The entry itself: a link is not followed.
        let meta = entry.metadata().map_err(StorageError::from)?;
        let changed = meta.modified().map_err(StorageError::from)?;
        old += u64::from(meta.is_file() && changed < limit);
    }
    Ok(old)
}
