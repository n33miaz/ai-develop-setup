//! Counts of the real store for the health check of the policy.

use crate::store::{MemoryError, Store};
use crate::{backup, prune};
use ads_core::memory_layers::{Breach, MemoryLayersPolicy, StoreCounts};
use ads_storage::StorageError;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, io};

impl Store {
    /// Counts for `MemoryLayersPolicy::health`, and the limits it says are crossed. Changes
    /// nothing. `logs` is the folder of the log files, when there is one. Every copy in the
    /// backup folder is read whole, because only valid ones count. Without a folder, or with one
    /// that `backup::directory` refuses, the copies are not counted and `backups` is 0.
    pub fn health(
        &self,
        policy: &MemoryLayersPolicy,
        logs: Option<&Path>,
        now_ms: i64,
    ) -> Result<(StoreCounts, Vec<Breach>), MemoryError> {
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
        if backup::directory(policy).is_ok() {
            let copies = self.count_copies(policy)?.unwrap_or_default();
            counts.backups = u32::try_from(copies).unwrap_or(u32::MAX);
        }
        Ok((counts, policy.health(&counts)))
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
