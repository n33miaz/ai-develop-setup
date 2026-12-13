//! Data frames after the handshake: ChaCha20-Poly1305 with one key and counter per direction.

use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit,
    aead::{Aead, Payload},
};
use zeroize::Zeroizing;

use crate::frame::{self, Kind};
use crate::limits::TAG_BYTES;
use crate::{Error, Limits, Role, SessionSecrets};

pub struct Session {
    send: ChaCha20Poly1305,
    receive: ChaCha20Poly1305,
    next_send: u64,
    next_receive: u64,
    transcript_hash: [u8; 32],
    limits: Limits,
}

/// Noise nonce layout: four zero bytes, then the counter in little endian.
fn nonce(sequence: u64) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(&sequence.to_le_bytes());
    nonce
}

impl Session {
    pub(crate) fn new(role: Role, secrets: SessionSecrets, limits: Limits) -> Result<Self, Error> {
        // One key for both directions would reuse nonces and accept reflected frames.
        if *secrets.initiator_to_responder == *secrets.responder_to_initiator {
            return Err(Error::Contract);
        }
        let (send, receive) = match role {
            Role::Initiator => (
                &secrets.initiator_to_responder,
                &secrets.responder_to_initiator,
            ),
            Role::Responder => (
                &secrets.responder_to_initiator,
                &secrets.initiator_to_responder,
            ),
        };
        Ok(Self {
            send: ChaCha20Poly1305::new((&**send).into()),
            receive: ChaCha20Poly1305::new((&**receive).into()),
            next_send: 0,
            next_receive: 0,
            transcript_hash: secrets.transcript_hash,
            limits,
        })
    }

    pub fn transcript_hash(&self) -> &[u8; 32] {
        &self.transcript_hash
    }

    /// Returns the whole frame to hand to the transport.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        if plaintext.len() > self.limits.max_plaintext_bytes {
            return Err(Error::TooLarge);
        }
        if self.next_send >= self.limits.max_frames_per_direction {
            return Err(Error::Exhausted);
        }
        let header = frame::header(Kind::Data, self.next_send);
        let sealed = self
            .send
            .encrypt(
                (&nonce(self.next_send)).into(),
                Payload {
                    msg: plaintext,
                    aad: &header,
                },
            )
            .map_err(|_| Error::TooLarge)?;
        self.next_send += 1;
        let mut bytes = header.to_vec();
        bytes.extend_from_slice(&sealed);
        Ok(bytes)
    }

    /// A refused frame leaves the session as it was, so forged input cannot move the counter.
    pub fn open(&mut self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        if self.next_receive >= self.limits.max_frames_per_direction {
            return Err(Error::Exhausted);
        }
        let max_body = self.limits.max_plaintext_bytes + TAG_BYTES;
        let frame = frame::parse(bytes, Kind::Data, max_body)?;
        let missing = frame
            .sequence
            .checked_sub(self.next_receive)
            .ok_or(Error::Replayed)?;
        if frame.sequence >= self.limits.max_frames_per_direction
            || missing > self.limits.max_sequence_gap
        {
            return Err(Error::Gap);
        }
        let plaintext = self
            .receive
            .decrypt(
                (&nonce(frame.sequence)).into(),
                Payload {
                    msg: frame.body,
                    aad: frame.header,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Error::Authentication)?;
        // Cannot overflow: the sequence is below a u64 limit.
        self.next_receive = frame.sequence + 1;
        Ok(plaintext)
    }
}
