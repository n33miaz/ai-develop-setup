//! Handoff chain validation and append operations.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::num::NonZeroU64;

use ads_contracts::{
    CommonIdV1, CommonTimestampV1, EventSessionHandoffV4, RecordSessionHandoffV2,
    RecordSessionHandoffV2Number,
};

use crate::handoff::{
    Consent, ConsentError, ContextUsage, Decision, HandoffPolicy, verify_consent,
};
use crate::handoff_proposal::CheckedDocument;
use crate::refusal::{AcceptError, Offer};
use crate::routing::Route;
use crate::timestamp::instant_key;

/// Whether two timestamps name the same instant, however their fraction is spelled.
pub fn same_instant(left: &CommonTimestampV1, right: &CommonTimestampV1) -> bool {
    instant_key(left.as_str()).is_some_and(|key| instant_key(right.as_str()) == Some(key))
}

fn next_number(current: u64) -> Option<RecordSessionHandoffV2Number> {
    RecordSessionHandoffV2Number::new(current.checked_add(1)?).ok()
}

pub fn next_session_name(
    lineage: &CommonIdV1,
    current: u64,
    timestamp: &CommonTimestampV1,
) -> Result<String, ChainError> {
    let number = next_number(current).ok_or(ChainError::Number)?;
    let date = &timestamp.as_str()[..10];
    Ok(format!("{} n{} · {date}", lineage.as_str(), number.get()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainError {
    RepeatedHandoff,
    RepeatedSession,
    PreviousHandoff,
    SourceSession,
    Lineage,
    Number,
    /// The consent comes from a user other than the one of the first handoff.
    User,
    /// The creation instant is earlier than the one of the previous handoff.
    CreatedAt,
    /// The creation timestamp cannot be read as an instant.
    UnreadableInstant,
    RepeatedStateDocument,
    RepeatedOpeningPrompt,
}

impl fmt::Display for ChainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RepeatedHandoff => "a handoff id repeats in the chain",
            Self::RepeatedSession => "a session repeats in the chain",
            Self::PreviousHandoff => "a handoff does not point to the previous one",
            Self::SourceSession => {
                "a handoff does not start in the session the previous one created"
            }
            Self::Lineage => "a handoff belongs to another lineage",
            Self::Number => "a session number is out of sequence or out of range",
            Self::User => "a handoff has the consent of another user",
            Self::CreatedAt => "a handoff was created before the previous one",
            Self::UnreadableInstant => "a creation timestamp cannot be read as an instant",
            Self::RepeatedStateDocument => "a state document repeats in the chain",
            Self::RepeatedOpeningPrompt => "an opening prompt repeats in the chain",
        })
    }
}

impl Error for ChainError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendError {
    Consent(ConsentError),
    /// The offer refused the acceptance of a handoff after a model refusal.
    Accept(AcceptError),
    /// The handoff policy does not allow a context or account-switch handoff.
    Policy,
    /// The record or the chain does not match the checked document and its place.
    OtherDocument,
    Chain(ChainError),
}

impl fmt::Display for AppendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Consent(error) => write!(f, "handoff consent refused: {error}"),
            Self::Accept(error) => write!(f, "refusal handoff not accepted: {error}"),
            Self::Policy => f.write_str("the handoff policy does not allow the handoff"),
            Self::OtherDocument => f.write_str("the record names another state document"),
            Self::Chain(error) => write!(f, "invalid handoff chain: {error}"),
        }
    }
}

impl Error for AppendError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Consent(error) => Some(error),
            Self::Accept(error) => Some(error),
            Self::Chain(error) => Some(error),
            Self::Policy | Self::OtherDocument => None,
        }
    }
}

/// Appends a context or account-switch handoff after validating consent, policy, state document and
/// the full chain. `document` comes from the offer: [`crate::handoff_proposal::proposed`] or
/// [`crate::handoff_proposal::account_switch`].
/// The caller supplies the lineage owner and the acceptance from its authenticated log.
pub fn append_handoff(
    chain: &mut Vec<RecordSessionHandoffV2>,
    record: RecordSessionHandoffV2,
    document: &CheckedDocument,
    owner_id: &CommonIdV1,
    policy: &HandoffPolicy,
    event: &EventSessionHandoffV4,
    owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
) -> Result<(), AppendError> {
    verify_consent(&record, owner_id, event, policy, owner_at).map_err(AppendError::Consent)?;
    // The context threshold gates the proposal, not an accepted handoff: full usage clears it.
    let full = ContextUsage {
        used: 1,
        capacity: NonZeroU64::MIN,
    };
    if policy.evaluate(record.trigger, Some(full), Consent::Granted) != Decision::Proceed {
        return Err(AppendError::Policy);
    }
    if !document.is_named_by(&record) {
        return Err(AppendError::OtherDocument);
    }
    push_validated(chain, record, document)
}

/// Appends a model refusal handoff once `offer` accepts the record and the full chain is valid,
/// and returns the accepted route. The caller supplies the acceptance from its authenticated log.
pub fn append_refusal_handoff(
    chain: &mut Vec<RecordSessionHandoffV2>,
    record: RecordSessionHandoffV2,
    offer: &Offer,
    policy: &HandoffPolicy,
    event: &EventSessionHandoffV4,
    choice: &CommonIdV1,
    owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
) -> Result<Route, AppendError> {
    let route = offer
        .accept(policy, &record, event, choice, owner_at)
        .map_err(AppendError::Accept)?;
    push_validated(chain, record, &offer.document)?;
    Ok(route)
}

/// Leaves the chain unchanged unless it stays valid with `record` at its end and `document` was
/// checked against its last handoff.
fn push_validated(
    chain: &mut Vec<RecordSessionHandoffV2>,
    record: RecordSessionHandoffV2,
    document: &CheckedDocument,
) -> Result<(), AppendError> {
    let follows = document.follows(chain);
    chain.push(record);
    let mut result = validate_chain(chain).map_err(AppendError::Chain);
    if result.is_ok() && !follows {
        result = Err(AppendError::OtherDocument);
    }
    if result.is_err() {
        chain.pop();
    }
    result
}

/// Place of a session in its chain: its number and the document that opened it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPosition {
    pub number: u64,
    /// `None` only for the first session.
    pub previous_document_id: Option<CommonIdV1>,
}

/// Where `session_id` stands in `chain`, after validating the whole chain.
///
/// With no handoff yet the session is the first one. `None` means a chain that does not contain the
/// session, so it is never mistaken for a new lineage.
pub fn session_position(
    chain: &[RecordSessionHandoffV2],
    session_id: &CommonIdV1,
) -> Result<Option<SessionPosition>, ChainError> {
    validate_chain(chain)?;
    let opened = chain
        .iter()
        .find(|record| &record.target_session_id == session_id);
    if let Some(record) = opened {
        return Ok(Some(SessionPosition {
            number: record.number.get(),
            previous_document_id: Some(record.state_document_id.clone()),
        }));
    }
    let first = chain
        .first()
        .is_none_or(|record| &record.source_session_id == session_id);
    Ok(first.then_some(SessionPosition {
        number: 1,
        previous_document_id: None,
    }))
}

/// Validate a complete chain in order from the first handoff.
pub fn validate_chain(chain: &[RecordSessionHandoffV2]) -> Result<(), ChainError> {
    let Some(first) = chain.first() else {
        return Ok(());
    };
    let mut handoffs = HashSet::new();
    let mut sessions = HashSet::from([first.source_session_id.as_str()]);
    let mut documents = HashSet::new();
    let mut prompts = HashSet::new();
    let mut previous: Option<&RecordSessionHandoffV2> = None;
    let mut previous_instant = None;

    for record in chain {
        if !handoffs.insert(record.id.as_str()) {
            return Err(ChainError::RepeatedHandoff);
        }
        if !sessions.insert(record.target_session_id.as_str()) {
            return Err(ChainError::RepeatedSession);
        }
        if record.previous_handoff_id.as_ref() != previous.map(|record| &record.id) {
            return Err(ChainError::PreviousHandoff);
        }
        if previous.is_some_and(|previous| record.source_session_id != previous.target_session_id) {
            return Err(ChainError::SourceSession);
        }
        if record.lineage != first.lineage {
            return Err(ChainError::Lineage);
        }
        let current = previous.map_or(1, |record| record.number.get());
        if next_number(current) != Some(record.number) {
            return Err(ChainError::Number);
        }
        if record.consent.user_id != first.consent.user_id {
            return Err(ChainError::User);
        }
        let instant =
            instant_key(record.created_at.as_str()).ok_or(ChainError::UnreadableInstant)?;
        if previous_instant.is_some_and(|previous| instant < previous) {
            return Err(ChainError::CreatedAt);
        }
        if !documents.insert(record.state_document_id.as_str()) {
            return Err(ChainError::RepeatedStateDocument);
        }
        if !prompts.insert(record.opening_prompt_id.as_str()) {
            return Err(ChainError::RepeatedOpeningPrompt);
        }
        previous = Some(record);
        previous_instant = Some(instant);
    }
    Ok(())
}
