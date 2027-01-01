//! The worker registry: one stream of the anchored log for the whole main machine (ADR 0038).
use crate::{EventLog, StorageError, StoredEvent};
use ads_contracts::{EventEnvelopeV1Stream, EventWorkerEnrolledV1Stream};

const WORKER_FAMILY: &str = "worker";

/// One stream for all owners, so that the `seq` of an append also guards against the same device
/// or key being enrolled twice at once.
pub const WORKER_REGISTRY: &str = EventWorkerEnrolledV1Stream::VALUE;

/// A `worker.*` type only in the registry, and only such types there.
pub(crate) fn check_binding(type_family: &str, stream: &str) -> Result<(), StorageError> {
    let family = stream.split_once('/').map_or(stream, |(family, _)| family);
    let worker = type_family == WORKER_FAMILY;
    if worker != (family == WORKER_FAMILY) || (worker && stream != WORKER_REGISTRY) {
        return Err(StorageError::InvalidEvent);
    }
    Ok(())
}

pub fn worker_stream() -> EventEnvelopeV1Stream {
    EventEnvelopeV1Stream::new(WORKER_REGISTRY).expect("the registry is a stream id")
}

impl EventLog {
    /// Every event of the registry, with the checks of [`Self::read_queue`]: a cut tail, which
    /// could hide a revocation, is `AnchorMismatch`. The caller replays them with
    /// `WorkerRegistry` of `ads-core`, and appends at the `seq` after its head.
    pub fn read_workers(&self) -> Result<Vec<StoredEvent>, StorageError> {
        self.read_whole_stream(&worker_stream())
    }
}
