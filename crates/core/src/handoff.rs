//! Session handoff rules.

use std::error::Error;
use std::fmt;
use std::num::NonZeroU64;

use ads_contracts::{
    CommonIdV1, CommonTimestampV1, EventSessionHandoffV4, EventSessionHandoffV4DataStatus,
    RecordSessionHandoffV2, RecordSessionHandoffV2Trigger as Trigger,
};
use serde::{Deserialize, Deserializer, de};

use crate::device::{DeviceRefusal, check_owner_device};
use crate::timestamp::{epoch_seconds, instant_key};

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/handoff.toml");

const DEFAULT_CLOCK_DRIFT_SECS: u16 = 5;
const MAX_CLOCK_DRIFT_SECS: u16 = 300;
const DEFAULT_DOCUMENT_BYTES: u32 = 8192;
const MIN_DOCUMENT_BYTES: u32 = 256;
const MAX_DOCUMENT_BYTES: u32 = 1_048_576;
const DEFAULT_REFERENCED_FILES: u8 = 2;
const MAX_REFERENCED_FILES: u8 = 50;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Off,
    Propose,
    AutoWithConsent,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffPolicy {
    mode: Mode,
    #[serde(deserialize_with = "deserialize_threshold")]
    context_threshold_pct: u8,
    #[serde(
        default = "default_clock_drift",
        deserialize_with = "deserialize_clock_drift"
    )]
    max_consent_clock_drift_secs: u16,
    #[serde(
        default = "default_document_bytes",
        deserialize_with = "deserialize_document_bytes"
    )]
    max_state_document_bytes: u32,
    #[serde(
        default = "default_referenced_files",
        deserialize_with = "deserialize_referenced_files"
    )]
    max_referenced_files: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct ContextUsage {
    pub used: u64,
    pub capacity: NonZeroU64,
}

#[derive(Clone, Copy, Debug)]
pub enum Consent {
    Pending,
    Granted,
    Declined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    None,
    Propose,
    Proceed,
}

impl HandoffPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    pub fn context_threshold_pct(&self) -> u8 {
        self.context_threshold_pct
    }

    pub fn max_consent_clock_drift_secs(&self) -> u16 {
        self.max_consent_clock_drift_secs
    }

    pub fn max_state_document_bytes(&self) -> u32 {
        self.max_state_document_bytes
    }

    pub fn max_referenced_files(&self) -> u8 {
        self.max_referenced_files
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.mode != Mode::Off
    }

    /// Consent must already have been verified for this handoff by the caller, with
    /// [`verify_consent`] or, after a model refusal, [`crate::refusal::Offer::accept`].
    /// For account switches, the caller must first apply the account-switch policy and offer only
    /// with the document checked by [`crate::handoff_proposal::account_switch`].
    pub fn evaluate(
        &self,
        trigger: Trigger,
        usage: Option<ContextUsage>,
        consent: Consent,
    ) -> Decision {
        if self.mode == Mode::Off || matches!(consent, Consent::Declined) {
            return Decision::None;
        }

        if trigger == Trigger::ContextLimit
            && !usage.is_some_and(|usage| {
                u128::from(usage.used) * 100
                    >= u128::from(usage.capacity.get()) * u128::from(self.context_threshold_pct)
            })
        {
            return Decision::None;
        }

        // A refusal never starts on its own; consent for the specific handoff lets any trigger proceed.
        match consent {
            Consent::Granted => Decision::Proceed,
            Consent::Pending | Consent::Declined => Decision::Propose,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PredecessorError {
    Unexpected,
    Missing,
}

pub(crate) fn validate_predecessor(
    current_number: u64,
    previous_document_id: Option<&CommonIdV1>,
) -> Result<(), PredecessorError> {
    match (current_number, previous_document_id) {
        (1, Some(_)) => Err(PredecessorError::Unexpected),
        (2.., None) => Err(PredecessorError::Missing),
        _ => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsentError {
    /// A model refusal is accepted only with its offer, which names the chosen alternative.
    ModelRefusal,
    /// An agent or the daemon cannot accept.
    NotDevice,
    /// The device was not registered to the lineage owner at the instant of the event.
    NotOwnerDevice,
    NotAccepted,
    OtherHandoff,
    OtherSession,
    OtherTrigger,
    OtherChannel,
    /// The event is not the one the consent of the record refers to.
    OtherEvent,
    /// The consent of the record names a user other than the lineage owner.
    OtherUser,
    /// The event is later than the creation of the record by more than the allowed clock drift.
    AfterRecord,
    /// The event or record timestamp cannot be read as an instant.
    UnreadableInstant,
}

impl fmt::Display for ConsentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ModelRefusal => "a model refusal is accepted only with its offer",
            Self::NotDevice => "only a device can accept",
            Self::NotOwnerDevice => "the device does not belong to the lineage owner",
            Self::NotAccepted => "the handoff was not accepted",
            Self::OtherHandoff => "the record and the acceptance name different handoffs",
            Self::OtherSession => "the record and the acceptance name different source sessions",
            Self::OtherTrigger => "the record and the acceptance name different triggers",
            Self::OtherChannel => "the acceptance does not name the recorded channel",
            Self::OtherEvent => "the record refers to another acceptance event",
            Self::OtherUser => "the record names a user other than the lineage owner",
            Self::AfterRecord => "the acceptance is later than the creation of the record",
            Self::UnreadableInstant => "a consent timestamp cannot be read as an instant",
        })
    }
}

impl Error for ConsentError {}

/// Confirms, before a handoff is appended, that `event` is the acceptance the record refers to,
/// issued for the recorded trigger and channel by a device of the lineage owner, no later than
/// the record creation plus the clock drift of `policy`.
/// The caller supplies the owner and the event from its authenticated log.
/// `owner_at` reads the device registry at the instant of the event.
pub fn verify_consent(
    record: &RecordSessionHandoffV2,
    owner_id: &CommonIdV1,
    event: &EventSessionHandoffV4,
    policy: &HandoffPolicy,
    owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
) -> Result<(), ConsentError> {
    if record.trigger == Trigger::ModelRefusal {
        return Err(ConsentError::ModelRefusal);
    }
    check_owner_device(&event.actor, &event.ts, owner_id, owner_at).map_err(
        |refusal| match refusal {
            DeviceRefusal::NotDevice => ConsentError::NotDevice,
            DeviceRefusal::NotOwnerDevice => ConsentError::NotOwnerDevice,
        },
    )?;
    if event.data.status != EventSessionHandoffV4DataStatus::Accepted {
        return Err(ConsentError::NotAccepted);
    }
    check_consent_record(record, owner_id, event, policy)
}

pub(crate) fn check_consent_record(
    record: &RecordSessionHandoffV2,
    owner_id: &CommonIdV1,
    event: &EventSessionHandoffV4,
    policy: &HandoffPolicy,
) -> Result<(), ConsentError> {
    if event.data.handoff_id != record.id {
        return Err(ConsentError::OtherHandoff);
    }
    if event.data.source_session_id != record.source_session_id {
        return Err(ConsentError::OtherSession);
    }
    if event.id != record.consent.event_id {
        return Err(ConsentError::OtherEvent);
    }
    if record.consent.user_id != *owner_id {
        return Err(ConsentError::OtherUser);
    }
    if event.data.trigger.as_str() != record.trigger.as_str() {
        return Err(ConsentError::OtherTrigger);
    }
    if event
        .data
        .channel
        .is_none_or(|channel| channel.as_str() != record.consent.channel.as_str())
    {
        return Err(ConsentError::OtherChannel);
    }
    let accepted = micros(&event.ts).ok_or(ConsentError::UnreadableInstant)?;
    let created = micros(&record.created_at).ok_or(ConsentError::UnreadableInstant)?;
    if accepted - created > i64::from(policy.max_consent_clock_drift_secs) * 1_000_000 {
        return Err(ConsentError::AfterRecord);
    }
    Ok(())
}

fn micros(timestamp: &CommonTimestampV1) -> Option<i64> {
    let text = timestamp.as_str();
    let (_, fraction) = instant_key(text)?;
    Some(epoch_seconds(text)? * 1_000_000 + i64::from(fraction))
}

fn default_clock_drift() -> u16 {
    DEFAULT_CLOCK_DRIFT_SECS
}

fn deserialize_clock_drift<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let secs = u16::deserialize(deserializer)?;
    if secs <= MAX_CLOCK_DRIFT_SECS {
        Ok(secs)
    } else {
        Err(de::Error::custom(format!(
            "max_consent_clock_drift_secs must be between 0 and {MAX_CLOCK_DRIFT_SECS}"
        )))
    }
}

fn default_document_bytes() -> u32 {
    DEFAULT_DOCUMENT_BYTES
}

fn deserialize_document_bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let bytes = u32::deserialize(deserializer)?;
    if (MIN_DOCUMENT_BYTES..=MAX_DOCUMENT_BYTES).contains(&bytes) {
        Ok(bytes)
    } else {
        Err(de::Error::custom(format!(
            "max_state_document_bytes must be between {MIN_DOCUMENT_BYTES} and {MAX_DOCUMENT_BYTES}"
        )))
    }
}

fn default_referenced_files() -> u8 {
    DEFAULT_REFERENCED_FILES
}

fn deserialize_referenced_files<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u8, D::Error> {
    let files = u8::deserialize(deserializer)?;
    if files <= MAX_REFERENCED_FILES {
        Ok(files)
    } else {
        Err(de::Error::custom(format!(
            "max_referenced_files must be between 0 and {MAX_REFERENCED_FILES}"
        )))
    }
}

fn deserialize_threshold<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let threshold = u8::deserialize(deserializer)?;
    if (1..=100).contains(&threshold) {
        Ok(threshold)
    } else {
        Err(de::Error::custom(
            "context_threshold_pct must be between 1 and 100",
        ))
    }
}
