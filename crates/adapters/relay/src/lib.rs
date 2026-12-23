//! Adapter for the relay transport.
//!
//! Carries end-to-end encrypted envelopes (`urn:ads:relay:envelope:1`) between devices through a
//! [`RelayTransport`]. The adapter checks addresses and ciphertext size only: it never decodes,
//! decrypts or logs the ciphertext.

mod config;
mod link;
mod transport;

pub use config::{
    ConfigError, DEFAULT_POLICY, MAX_CIPHERTEXT_CEILING, MAX_FRAMES_CEILING, RelayConfig,
};
pub use link::{Dropped, Received, RelayLink, SendError};
pub use transport::{RelayTransport, TransportError};

/// Package name as declared in the manifest.
pub const fn crate_name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(crate_name(), "ads-adapter-relay");
    }
}
