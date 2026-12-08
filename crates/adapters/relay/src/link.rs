//! One device's link to the relay: checks the envelope's addresses and size, never its payload.

use std::fmt;

use ads_contracts::{CommonIdV1, RelayEnvelopeV1};

use crate::config::RelayConfig;
use crate::transport::{RelayTransport, TransportError};

/// Why an envelope was not handed to the relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// The envelope names another device as its sender.
    ForeignSender,
    /// The envelope is addressed to the sending device itself.
    SelfAddressed,
    /// The ciphertext passes `max_ciphertext_bytes`.
    Oversized { bytes: usize, max: usize },
    /// The transport failed; see [`TransportError`] for whether it may have left.
    Transport(TransportError),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForeignSender => f.write_str("the envelope names another device as its sender"),
            Self::SelfAddressed => f.write_str("the envelope is addressed to its own sender"),
            Self::Oversized { bytes, max } => {
                write!(
                    f,
                    "the ciphertext has {bytes} bytes, above the {max} byte limit"
                )
            }
            Self::Transport(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SendError {}

/// Envelopes taken from the relay but not delivered, by reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dropped {
    /// Not addressed to this device, or sent by this device.
    pub misaddressed: usize,
    /// Ciphertext above `max_ciphertext_bytes`.
    pub oversized: usize,
    /// Returned by the transport beyond the requested limit.
    pub over_limit: usize,
}

impl Dropped {
    pub fn total(&self) -> usize {
        self.misaddressed + self.oversized + self.over_limit
    }
}

/// The result of one receive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    /// In the order the transport returned them, ciphertext untouched.
    pub envelopes: Vec<RelayEnvelopeV1>,
    pub dropped: Dropped,
}

/// Sends and receives envelopes for one local device through a [`RelayTransport`].
pub struct RelayLink<T> {
    transport: T,
    device: CommonIdV1,
    config: RelayConfig,
}

impl<T: RelayTransport> RelayLink<T> {
    pub fn new(transport: T, device: CommonIdV1, config: RelayConfig) -> Self {
        Self {
            transport,
            device,
            config,
        }
    }

    pub fn device(&self) -> &CommonIdV1 {
        &self.device
    }

    /// Hands `envelope` to the transport after checking its addresses and size.
    pub fn send(&mut self, envelope: &RelayEnvelopeV1) -> Result<(), SendError> {
        if envelope.from != self.device {
            return Err(SendError::ForeignSender);
        }
        if envelope.to == self.device {
            return Err(SendError::SelfAddressed);
        }
        let bytes = envelope.ciphertext.as_str().len();
        let max = self.config.max_ciphertext_bytes();
        if bytes > max {
            return Err(SendError::Oversized { bytes, max });
        }
        self.transport.send(envelope).map_err(SendError::Transport)
    }

    /// Takes the envelopes waiting for this device, keeping only well-addressed ones within limits.
    pub fn receive(&mut self) -> Result<Received, TransportError> {
        let limit = self.config.max_frames_per_receive();
        let taken = self.transport.receive(&self.device, limit)?;
        let mut dropped = Dropped {
            over_limit: taken.len().saturating_sub(limit.get()),
            ..Dropped::default()
        };
        let max = self.config.max_ciphertext_bytes();
        let mut envelopes = Vec::with_capacity(taken.len().min(limit.get()));
        for envelope in taken.into_iter().take(limit.get()) {
            if envelope.to != self.device || envelope.from == self.device {
                dropped.misaddressed += 1;
            } else if envelope.ciphertext.as_str().len() > max {
                dropped.oversized += 1;
            } else {
                envelopes.push(envelope);
            }
        }
        Ok(Received { envelopes, dropped })
    }
}
