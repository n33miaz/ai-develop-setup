//! Build the proposal of a handoff by context limit.

use std::error::Error;
use std::fmt;

use ads_contracts::{
    CommonIdV1, ContractError, EventSessionHandoffProposedV2Data,
    EventSessionHandoffProposedV2DataContextPct as ContextPct,
    EventSessionHandoffProposedV2DataFields, EventSessionHandoffProposedV2DataNumber as Number,
    EventSessionHandoffProposedV2DataThresholdPct as ThresholdPct,
};

use crate::handoff::{ContextUsage, HandoffPolicy, PredecessorError, validate_predecessor};
use crate::handoff_check::{CheckFailure, FileAccess, cold_check};
use crate::handoff_document::HandoffDocument;

#[derive(Debug)]
pub enum ProposalError {
    /// The first session of a chain has no previous document.
    FirstWithPredecessor,
    /// From the second session on, the document that opened the session is required.
    MissingPredecessor,
    /// A handoff is due but there is no state document to offer.
    MissingDocument,
    /// The state document was not generated for this session of the chain.
    OtherDocument,
    /// The handoff is withheld: these items of the state document failed.
    ColdCheck(Vec<CheckFailure>),
    Contract(ContractError),
}

impl fmt::Display for ProposalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FirstWithPredecessor => f.write_str("the first session has no previous document"),
            Self::MissingPredecessor => f.write_str("the previous document is missing"),
            Self::MissingDocument => f.write_str("there is no state document to offer"),
            Self::OtherDocument => f.write_str("the state document belongs to another session"),
            Self::ColdCheck(failures) => {
                write!(f, "the state document failed the cold check: {failures:?}")
            }
            Self::Contract(error) => write!(f, "the proposal is outside the contract: {error}"),
        }
    }
}

impl Error for ProposalError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Contract(error) => Some(error),
            _ => None,
        }
    }
}

/// Data of `session.handoff_proposed:2`, or `None` when the policy does not propose a handoff for
/// the measured context. An invalid pair of number and previous document is an error even then.
///
/// `document` is asked for only when a handoff is due, and nothing is proposed unless it passes
/// [`cold_check`]; `access` answers for each file it cites.
pub fn proposed(
    policy: &HandoffPolicy,
    session_id: CommonIdV1,
    usage: Option<ContextUsage>,
    number: Number,
    previous_document_id: Option<CommonIdV1>,
    document: impl FnOnce() -> Option<HandoffDocument>,
    access: impl Fn(&str) -> FileAccess,
) -> Result<Option<EventSessionHandoffProposedV2Data>, ProposalError> {
    validate_predecessor(number.get(), previous_document_id.as_ref()).map_err(
        |error| match error {
            PredecessorError::Unexpected => ProposalError::FirstWithPredecessor,
            PredecessorError::Missing => ProposalError::MissingPredecessor,
        },
    )?;
    let Some(usage) = usage.filter(|usage| proposes(policy, *usage)) else {
        return Ok(None);
    };
    let document = document().ok_or(ProposalError::MissingDocument)?;
    if document.number != number.get() + 1 || document.previous_document_id != previous_document_id
    {
        return Err(ProposalError::OtherDocument);
    }
    cold_check(&document, policy, access).map_err(ProposalError::ColdCheck)?;
    let threshold = policy.context_threshold_pct();
    let measured = u128::from(usage.used) * 100 / u128::from(usage.capacity.get());
    // A proposal implies at least 1%, so only usage above the capacity needs a limit.
    let context = measured.min(100) as u16;
    EventSessionHandoffProposedV2Data::new(EventSessionHandoffProposedV2DataFields {
        session_id,
        threshold_pct: ThresholdPct::new(u16::from(threshold)).map_err(ProposalError::Contract)?,
        context_pct: ContextPct::new(context).map_err(ProposalError::Contract)?,
        number,
        previous_document_id,
    })
    .map(Some)
    .map_err(ProposalError::Contract)
}

fn proposes(policy: &HandoffPolicy, usage: ContextUsage) -> bool {
    policy.is_enabled()
        && u128::from(usage.used) * 100
            >= u128::from(usage.capacity.get()) * u128::from(policy.context_threshold_pct())
}
