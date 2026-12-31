//! Adapter configuration: the documented defaults with the user's overrides, validated.

use std::fmt;
use std::num::NonZeroUsize;

use serde::Deserialize;

/// Documented defaults, embedded so a missing key always has a value.
pub const DEFAULT_POLICY: &str = include_str!("../../../../defaults/relay.toml");

/// Highest accepted `max_ciphertext_bytes`.
pub const MAX_CIPHERTEXT_CEILING: usize = 16 * 1024 * 1024;
/// Highest accepted `oversized_room_bytes`.
pub const OVERSIZED_ROOM_CEILING: usize = 16 * 1024 * 1024;
/// Highest accepted `max_frames_per_receive`.
pub const MAX_FRAMES_CEILING: usize = 1024;

// The shortest ciphertext the envelope Schema accepts.
const MIN_CIPHERTEXT_BYTES: usize = 4;
// Room for the envelope fields around the ciphertext; the Schema keeps them below 300 bytes.
const MIN_OVERSIZED_ROOM_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub field: String,
    pub reason: &'static str,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ConfigError {}

fn invalid(field: impl Into<String>, reason: &'static str) -> ConfigError {
    ConfigError {
        field: field.into(),
        reason,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    max_ciphertext_bytes: i64,
    oversized_room_bytes: i64,
    max_frames_per_receive: i64,
    allow_approvals: bool,
}

/// Validated relay adapter settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayConfig {
    max_ciphertext_bytes: usize,
    oversized_room_bytes: usize,
    max_frames_per_receive: NonZeroUsize,
    allow_approvals: bool,
}

impl RelayConfig {
    /// The defaults with `overrides` (TOML text, possibly empty) on top.
    pub fn from_toml(overrides: &str) -> Result<Self, ConfigError> {
        let mut table = parse_table(DEFAULT_POLICY)?;
        for (key, value) in parse_table(overrides)? {
            table.insert(key, value);
        }
        for key in table.keys() {
            if !matches!(
                key.as_str(),
                "max_ciphertext_bytes"
                    | "oversized_room_bytes"
                    | "max_frames_per_receive"
                    | "allow_approvals"
            ) {
                return Err(invalid(key.as_str(), "is not a relay setting"));
            }
        }
        let raw: Raw = toml::Value::Table(table)
            .try_into()
            .map_err(|_| invalid("relay", "a setting has the wrong type"))?;
        Ok(Self {
            max_ciphertext_bytes: bounded(
                "max_ciphertext_bytes",
                raw.max_ciphertext_bytes,
                MIN_CIPHERTEXT_BYTES,
                MAX_CIPHERTEXT_CEILING,
            )?,
            oversized_room_bytes: bounded(
                "oversized_room_bytes",
                raw.oversized_room_bytes,
                MIN_OVERSIZED_ROOM_BYTES,
                OVERSIZED_ROOM_CEILING,
            )?,
            max_frames_per_receive: NonZeroUsize::new(bounded(
                "max_frames_per_receive",
                raw.max_frames_per_receive,
                1,
                MAX_FRAMES_CEILING,
            )?)
            .ok_or_else(|| invalid("max_frames_per_receive", "must be at least 1"))?,
            allow_approvals: raw.allow_approvals,
        })
    }

    pub fn max_ciphertext_bytes(&self) -> usize {
        self.max_ciphertext_bytes
    }

    pub fn oversized_room_bytes(&self) -> usize {
        self.oversized_room_bytes
    }

    pub fn max_frames_per_receive(&self) -> NonZeroUsize {
        self.max_frames_per_receive
    }

    pub fn allow_approvals(&self) -> bool {
        self.allow_approvals
    }
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self::from_toml("").expect("embedded relay defaults are valid")
    }
}

fn parse_table(text: &str) -> Result<toml::Table, ConfigError> {
    toml::from_str(text).map_err(|_| invalid("relay", "is not valid TOML"))
}

fn bounded(field: &str, value: i64, min: usize, max: usize) -> Result<usize, ConfigError> {
    usize::try_from(value)
        .ok()
        .filter(|value| (min..=max).contains(value))
        .ok_or_else(|| invalid(field, "is outside the documented range"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_defaults_load() {
        let config = RelayConfig::default();
        assert_eq!(config.max_ciphertext_bytes(), 65_536);
        assert_eq!(config.max_frames_per_receive().get(), 64);
        assert_eq!(config.oversized_room_bytes(), 1_048_576);
        assert!(!config.allow_approvals());
    }

    #[test]
    fn an_override_replaces_only_its_key() {
        let config = RelayConfig::from_toml("max_frames_per_receive = 8").unwrap();
        assert_eq!(config.max_frames_per_receive().get(), 8);
        assert_eq!(config.max_ciphertext_bytes(), 65_536);
    }

    #[test]
    fn unknown_keys_are_refused() {
        let error = RelayConfig::from_toml("endpoint = \"wss://example.invalid\"").unwrap_err();
        assert_eq!(error.field, "endpoint");
    }

    #[test]
    fn values_outside_the_range_are_refused() {
        for (text, field) in [
            ("max_frames_per_receive = 0", "max_frames_per_receive"),
            ("max_frames_per_receive = 1025", "max_frames_per_receive"),
            ("max_ciphertext_bytes = 3", "max_ciphertext_bytes"),
            ("max_ciphertext_bytes = -1", "max_ciphertext_bytes"),
            ("max_ciphertext_bytes = 16777217", "max_ciphertext_bytes"),
            ("oversized_room_bytes = 1023", "oversized_room_bytes"),
            ("oversized_room_bytes = 16777217", "oversized_room_bytes"),
        ] {
            assert_eq!(
                RelayConfig::from_toml(text).unwrap_err().field,
                field,
                "{text}"
            );
        }
    }

    #[test]
    fn range_edges_are_accepted() {
        let config =
            RelayConfig::from_toml("max_ciphertext_bytes = 4\nmax_frames_per_receive = 1024")
                .unwrap();
        assert_eq!(config.max_ciphertext_bytes(), 4);
        assert_eq!(config.max_frames_per_receive().get(), 1024);
    }

    #[test]
    fn wrong_types_and_bad_syntax_are_refused() {
        assert!(RelayConfig::from_toml("max_frames_per_receive = \"8\"").is_err());
        assert!(RelayConfig::from_toml("allow_approvals = \"true\"").is_err());
        assert!(RelayConfig::from_toml("allow_approvals = 1").is_err());
        assert!(RelayConfig::from_toml("max_frames_per_receive =").is_err());
    }
}
