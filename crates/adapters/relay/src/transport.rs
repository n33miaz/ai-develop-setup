//! The port a relay connection implements. Nothing here opens a connection or reads a payload.

use std::fmt;
use std::num::NonZeroUsize;

use ads_contracts::{CommonIdV1, RelayEnvelopeV1};

/// Carries envelopes to and from the relay mailbox.
///
/// An implementation must:
///
/// - pass each envelope as it came, without decoding, logging or keeping its ciphertext;
/// - make at most one attempt per call: no retry, whatever the failure;
/// - return no more than `limit` envelopes from one `receive`, and remove from the mailbox only
///   the ones it returns.
pub trait RelayTransport {
    /// Hands one envelope to the relay.
    fn send(&mut self, envelope: &RelayEnvelopeV1) -> Result<(), TransportError>;

    /// Takes up to `limit` envelopes waiting for `device`.
    fn receive(
        &mut self,
        device: &CommonIdV1,
        limit: NonZeroUsize,
    ) -> Result<Vec<RelayEnvelopeV1>, TransportError>;
}

/// The relay could not be used. Carries no detail, so no address or ciphertext can travel in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    /// Certainly nothing left and nothing was taken from the mailbox.
    Unreachable,
    /// The relay may have received the envelope, or an envelope may have left the mailbox without
    /// being delivered. Any doubt belongs here.
    MaybeSent,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unreachable => "the relay could not be reached",
            Self::MaybeSent => "an envelope may have reached the relay or left its mailbox",
        })
    }
}

impl std::error::Error for TransportError {}
