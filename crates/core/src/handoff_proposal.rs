//! Build the proposal of a handoff by context limit and gate every offer, the account switch
//! included, on its state document.

use std::error::Error;
use std::fmt;

use ads_contracts::{
    CommonIdV1, ContractError, EventSessionHandoffProposedV2Data,
    EventSessionHandoffProposedV2DataContextPct as ContextPct,
    EventSessionHandoffProposedV2DataFields, EventSessionHandoffProposedV2DataNumber as Number,
    EventSessionHandoffProposedV2DataThresholdPct as ThresholdPct, RecordSessionHandoffV2,
    RecordSessionHandoffV2Trigger as Trigger,
};

use crate::handoff::{
    Consent, ContextUsage, Decision, HandoffPolicy, PredecessorError, validate_predecessor,
};
use crate::handoff_check::{CheckFailure, FileAccess, cold_check};
use crate::handoff_document::HandoffDocument;

#[derive(Debug)]
pub enum ProposalError {
    /// Sessions of a chain are numbered from 1.
    InvalidNumber,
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
            Self::InvalidNumber => f.write_str("session numbers start at 1"),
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

/// Names a state document that passed [`cold_check`], with its place in the chain. Only the offers
/// of this crate create it, so holding one proves the check ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedDocument {
    id: CommonIdV1,
    number: u64,
    previous_document_id: Option<CommonIdV1>,
}

impl CheckedDocument {
    pub fn id(&self) -> &CommonIdV1 {
        &self.id
    }

    pub(crate) fn is_named_by(&self, record: &RecordSessionHandoffV2) -> bool {
        record.state_document_id == self.id && record.number.get() == self.number
    }

    /// Whether the last handoff of `chain` carries the document that opened the checked session.
    pub(crate) fn follows(&self, chain: &[RecordSessionHandoffV2]) -> bool {
        chain.last().map(|record| &record.state_document_id) == self.previous_document_id.as_ref()
    }
}

/// A due handoff by context limit: the event data and the document the acceptance must refer to.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub data: EventSessionHandoffProposedV2Data,
    pub document: CheckedDocument,
}

/// The state document of the session that would hand off, with its place in the chain.
pub struct SessionState<'a> {
    /// Number of the current session.
    pub number: u64,
    pub previous_document_id: Option<CommonIdV1>,
    pub document: Option<&'a HandoffDocument>,
    /// Answers for each file the document cites.
    pub access: &'a dyn Fn(&str) -> FileAccess,
}

impl SessionState<'_> {
    pub(crate) fn validate_chain_position(&self) -> Result<(), ProposalError> {
        chain_position(self.number, self.previous_document_id.as_ref())
    }

    /// The document must belong to this session of the chain and pass [`cold_check`].
    pub(crate) fn check(&self, policy: &HandoffPolicy) -> Result<CheckedDocument, ProposalError> {
        check_document(
            policy,
            self.number,
            self.previous_document_id.as_ref(),
            self.document.ok_or(ProposalError::MissingDocument)?,
            self.access,
        )
    }
}

fn chain_position(
    number: u64,
    previous_document_id: Option<&CommonIdV1>,
) -> Result<(), ProposalError> {
    if number == 0 {
        return Err(ProposalError::InvalidNumber);
    }
    validate_predecessor(number, previous_document_id).map_err(|error| match error {
        PredecessorError::Unexpected => ProposalError::FirstWithPredecessor,
        PredecessorError::Missing => ProposalError::MissingPredecessor,
    })
}

fn check_document(
    policy: &HandoffPolicy,
    number: u64,
    previous_document_id: Option<&CommonIdV1>,
    document: &HandoffDocument,
    access: impl Fn(&str) -> FileAccess,
) -> Result<CheckedDocument, ProposalError> {
    if number.checked_add(1) != Some(document.number)
        || document.previous_document_id.as_ref() != previous_document_id
    {
        return Err(ProposalError::OtherDocument);
    }
    cold_check(document, policy, access).map_err(ProposalError::ColdCheck)?;
    Ok(CheckedDocument {
        id: document.document_id.clone(),
        number: document.number,
        previous_document_id: document.previous_document_id.clone(),
    })
}

/// The checked document of an account switch handoff, or `None` when the policy proposes none.
/// The switch may be offered only with it, and [`crate::handoff_chain::append_handoff`] requires
/// it. The caller must first apply the account-switch policy.
/// An invalid pair of number and previous document is an error even when nothing is proposed.
pub fn account_switch(
    policy: &HandoffPolicy,
    state: &SessionState<'_>,
) -> Result<Option<CheckedDocument>, ProposalError> {
    state.validate_chain_position()?;
    if policy.evaluate(Trigger::AccountSwitch, None, Consent::Pending) != Decision::Propose {
        return Ok(None);
    }
    state.check(policy).map(Some)
}

/// Data of `session.handoff_proposed:2` with its checked document, or `None` when the policy does
/// not propose a handoff for the measured context. An invalid pair of number and previous document
/// is an error even then.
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
) -> Result<Option<Proposal>, ProposalError> {
    chain_position(number.get(), previous_document_id.as_ref())?;
    let Some(usage) = usage.filter(|usage| proposes(policy, *usage)) else {
        return Ok(None);
    };
    let document = document().ok_or(ProposalError::MissingDocument)?;
    let document = check_document(
        policy,
        number.get(),
        previous_document_id.as_ref(),
        &document,
        access,
    )?;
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
    .map(|data| Some(Proposal { data, document }))
    .map_err(ProposalError::Contract)
}

fn proposes(policy: &HandoffPolicy, usage: ContextUsage) -> bool {
    policy.is_enabled()
        && u128::from(usage.used) * 100
            >= u128::from(usage.capacity.get()) * u128::from(policy.context_threshold_pct())
}
