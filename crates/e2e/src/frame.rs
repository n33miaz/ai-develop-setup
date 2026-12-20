//! Wire format: `version (1) | kind (1) | sequence (8, big endian) | body`.
//! The transport delimits frames, so there is no length field.

use crate::Error;

const VERSION: u8 = 1;
pub(crate) const HEADER_BYTES: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Handshake = 1,
    Data = 2,
}

pub(crate) struct Frame<'a> {
    pub sequence: u64,
    pub header: &'a [u8],
    pub body: &'a [u8],
}

pub(crate) fn header(kind: Kind, sequence: u64) -> [u8; HEADER_BYTES] {
    let mut header = [0; HEADER_BYTES];
    header[0] = VERSION;
    header[1] = kind as u8;
    header[2..].copy_from_slice(&sequence.to_be_bytes());
    header
}

/// Checks the size before anything else is read, so an oversized input costs nothing.
pub(crate) fn parse(bytes: &[u8], expected: Kind, max_body: usize) -> Result<Frame<'_>, Error> {
    let (header, body) = bytes
        .split_at_checked(HEADER_BYTES)
        .ok_or(Error::Malformed)?;
    if body.len() > max_body {
        return Err(Error::TooLarge);
    }
    if header[0] != VERSION {
        return Err(Error::Malformed);
    }
    if header[1] != expected as u8 {
        let known = header[1] == Kind::Handshake as u8 || header[1] == Kind::Data as u8;
        return Err(if known {
            Error::UnexpectedKind
        } else {
            Error::Malformed
        });
    }
    let mut sequence = [0; 8];
    sequence.copy_from_slice(&header[2..]);
    Ok(Frame {
        sequence: u64::from_be_bytes(sequence),
        header,
        body,
    })
}
