//! Local SQLite storage, column encryption and chained audit.

pub mod anchor;
pub mod cipher;

pub mod config;
pub mod error;
pub mod log;
mod migrate;
pub mod open;
pub mod queue;
mod snapshot;
pub mod wal;
pub mod worker;
pub use config::{StorageConfig, VerifyOnAppend};
pub use error::StorageError;
pub use log::{
    Closable, EventLog, HandoffArtifact, HandoffArtifactKind, OpenRequest, Pending, PendingReads,
    Position, StoredEvent, Unreadable, Visit,
};
pub use open::AuditStore;

#[cfg(test)]
mod event_log_tests;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod worker_tests;

/// Package name as declared in the manifest.
pub const fn crate_name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(crate_name(), "ads-storage");
    }
}
