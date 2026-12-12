//! Configurable bounds of a session, from `defaults/e2e.toml`.

use serde::Deserialize;

pub const DEFAULT_LIMITS: &str = include_str!("../../../defaults/e2e.toml");

const NOISE_MESSAGE_BYTES: usize = 65_535;
pub(crate) const TAG_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawLimits")]
pub struct Limits {
    pub(crate) max_handshake_bytes: usize,
    pub(crate) max_plaintext_bytes: usize,
    pub(crate) max_sequence_gap: u64,
    pub(crate) max_frames_per_direction: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    max_handshake_bytes: usize,
    max_plaintext_bytes: usize,
    max_sequence_gap: u64,
    max_frames_per_direction: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitsError {
    /// Not TOML, or a missing, unknown or mistyped key.
    Syntax(String),
    /// The named key is outside its range.
    Range(&'static str),
}

impl std::fmt::Display for LimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Syntax(reason) => write!(formatter, "invalid session limits: {reason}"),
            Self::Range(key) => write!(formatter, "session limit out of range: {key}"),
        }
    }
}

impl std::error::Error for LimitsError {}

impl TryFrom<RawLimits> for Limits {
    type Error = LimitsError;

    fn try_from(raw: RawLimits) -> Result<Self, LimitsError> {
        let ranges = [
            (
                "max_handshake_bytes",
                (1..=NOISE_MESSAGE_BYTES).contains(&raw.max_handshake_bytes),
            ),
            (
                "max_plaintext_bytes",
                (1..=NOISE_MESSAGE_BYTES - TAG_BYTES).contains(&raw.max_plaintext_bytes),
            ),
            ("max_frames_per_direction", raw.max_frames_per_direction > 0),
        ];
        match ranges.iter().find(|(_, valid)| !valid) {
            Some((key, _)) => Err(LimitsError::Range(key)),
            None => Ok(Self {
                max_handshake_bytes: raw.max_handshake_bytes,
                max_plaintext_bytes: raw.max_plaintext_bytes,
                max_sequence_gap: raw.max_sequence_gap,
                max_frames_per_direction: raw.max_frames_per_direction,
            }),
        }
    }
}

impl Limits {
    pub fn from_toml(text: &str) -> Result<Self, LimitsError> {
        let raw: RawLimits =
            toml::from_str(text).map_err(|error| LimitsError::Syntax(error.to_string()))?;
        Self::try_from(raw)
    }
}
