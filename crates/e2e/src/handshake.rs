//! Turn order of the handshake and the contract of the key agreement behind it.

use zeroize::Zeroizing;

use crate::frame::{self, Kind};
use crate::{Error, Limits, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Sends the first handshake message.
    Initiator,
    Responder,
}

/// The agreement refused a message or could not produce one. It gives no detail on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgreementError;

/// What a finished key agreement hands to the session.
pub struct SessionSecrets {
    pub initiator_to_responder: Zeroizing<[u8; 32]>,
    pub responder_to_initiator: Zeroizing<[u8; 32]>,
    /// Digest of the whole exchange, equal on both sides. Not secret.
    pub transcript_hash: [u8; 32],
}

/// Cryptographic half of the handshake, such as a Noise pattern.
///
/// Messages alternate, starting with the initiator. An implementation must authenticate the
/// peer, refuse altered messages, return fresh keys for every run and meet the key exchange
/// required by ADR 0023. This crate cannot check any of that.
pub trait KeyAgreement {
    /// Total messages of the exchange, both sides together. Constant and at least 1.
    fn message_count(&self) -> u8;
    fn write_message(&mut self) -> Result<Vec<u8>, AgreementError>;
    fn read_message(&mut self, message: &[u8]) -> Result<(), AgreementError>;
    /// Called once, after the last message.
    fn finish(self) -> Result<SessionSecrets, AgreementError>;
}

/// State of one handshake. A frame refused before reaching the agreement changes nothing;
/// a refusal by the agreement discards it.
pub struct Handshake<A> {
    agreement: Option<A>,
    role: Role,
    next: u8,
    count: u8,
    limits: Limits,
}

impl<A: KeyAgreement> Handshake<A> {
    pub fn new(role: Role, agreement: A, limits: Limits) -> Result<Self, Error> {
        let count = agreement.message_count();
        if count == 0 {
            return Err(Error::Contract);
        }
        Ok(Self {
            agreement: Some(agreement),
            role,
            next: 0,
            count,
            limits,
        })
    }

    pub fn is_complete(&self) -> bool {
        self.agreement.is_some() && self.next == self.count
    }

    /// Whether the next message is ours to write.
    pub fn is_our_turn(&self) -> bool {
        let initiator_turn = self.next.is_multiple_of(2);
        self.agreement.is_some()
            && self.next < self.count
            && initiator_turn == (self.role == Role::Initiator)
    }

    pub fn write(&mut self) -> Result<Vec<u8>, Error> {
        let our_turn = self.is_our_turn();
        let agreement = self.agreement.as_mut().ok_or(Error::Agreement)?;
        if !our_turn {
            return Err(Error::OutOfTurn);
        }
        let message = match agreement.write_message() {
            Ok(message) if message.len() <= self.limits.max_handshake_bytes => message,
            outcome => {
                self.agreement = None;
                return Err(match outcome {
                    Ok(_) => Error::TooLarge,
                    Err(AgreementError) => Error::Agreement,
                });
            }
        };
        let mut bytes = frame::header(Kind::Handshake, u64::from(self.next)).to_vec();
        bytes.extend_from_slice(&message);
        self.next += 1;
        Ok(bytes)
    }

    pub fn read(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let expects_peer = self.next < self.count && !self.is_our_turn();
        let agreement = self.agreement.as_mut().ok_or(Error::Agreement)?;
        let frame = frame::parse(bytes, Kind::Handshake, self.limits.max_handshake_bytes)?;
        if !expects_peer || frame.sequence != u64::from(self.next) {
            return Err(Error::OutOfTurn);
        }
        if agreement.read_message(frame.body).is_err() {
            self.agreement = None;
            return Err(Error::Agreement);
        }
        self.next += 1;
        Ok(())
    }

    /// The side that wrote the last message has no proof the peer received it, or is live,
    /// until a data frame from the peer opens.
    pub fn into_session(self) -> Result<Session, Error> {
        let agreement = self.agreement.ok_or(Error::Agreement)?;
        if self.next != self.count {
            return Err(Error::Incomplete);
        }
        let secrets = agreement.finish().map_err(|_| Error::Agreement)?;
        Session::new(self.role, secrets, self.limits)
    }
}
