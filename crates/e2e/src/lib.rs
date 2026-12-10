//! End-to-end encrypted session of the remote transport.
//!
//! The key agreement is supplied through [`KeyAgreement`]; this crate orders its messages,
//! frames them and protects the data that follows. It does no network or file access.

mod frame;
mod handshake;
mod limits;
mod session;

pub use handshake::{AgreementError, Handshake, KeyAgreement, Role, SessionSecrets};
pub use limits::{DEFAULT_LIMITS, Limits, LimitsError};
pub use session::Session;

/// Why a frame or an operation was refused. Carries no key or plaintext material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Too short, of an unknown version or of an unknown kind.
    Malformed,
    /// A data frame during the handshake, or a handshake frame after it.
    UnexpectedKind,
    TooLarge,
    /// The handshake expects the other side, a different message, or none.
    OutOfTurn,
    /// The handshake has not exchanged all its messages.
    Incomplete,
    /// The key agreement refused a message; the handshake cannot be used again.
    Agreement,
    /// The key agreement broke its contract, such as one key for both directions.
    Contract,
    /// The sequence was already accepted or is older than one that was.
    Replayed,
    /// More frames are missing than the limits tolerate.
    Gap,
    /// The direction used all its frames; a new handshake is needed.
    Exhausted,
    /// Altered frame or wrong key.
    Authentication,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Malformed => "malformed frame",
            Self::UnexpectedKind => "unexpected frame kind",
            Self::TooLarge => "message exceeds the configured size",
            Self::OutOfTurn => "handshake message out of turn",
            Self::Incomplete => "handshake is incomplete",
            Self::Agreement => "key agreement failed",
            Self::Contract => "key agreement broke its contract",
            Self::Replayed => "frame was already accepted or is too old",
            Self::Gap => "too many frames are missing",
            Self::Exhausted => "session needs a new handshake",
            Self::Authentication => "frame authentication failed",
        })
    }
}

impl std::error::Error for Error {}

/// Package name as declared in the manifest.
pub const fn crate_name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(crate_name(), "ads-e2e");
    }
}
