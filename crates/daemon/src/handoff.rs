//! Raises the handoff proposal of a session from the context its tool reports.

use std::error::Error;
use std::fmt;

use ads_adapter_collectors::context::context_usage;
use ads_contracts::{
    CommonIdV1, CommonTimestampV1, EventSessionHandoffProposedV2DataNumber as Number,
    RecordSessionHandoffV2, RecordSessionHandoffV2Trigger as Trigger,
};
use ads_core::handoff::{Consent, Decision, HandoffPolicy};
use ads_core::handoff_chain::{ChainError, session_position};
use ads_core::handoff_check::FileAccess;
use ads_core::handoff_document::HandoffDocument;
use ads_core::handoff_document::OpeningPrompt;
use ads_core::handoff_proposal::{ProposalError, proposed};
use ads_storage::{
    EventLog as PersistentEventLog, HandoffArtifact, HandoffArtifactKind, StorageError,
};
use serde_json::json;

use crate::{api::ApiError, events::EventLog};

#[derive(Debug)]
pub enum PersistHandoffError<E> {
    InvalidArtifacts,
    Validation(E),
    Storage(StorageError),
}

/// Validates the record against a private chain copy, persists both artifacts, then publishes the
/// validated chain. The callback is where callers use `append_handoff` or
/// `append_refusal_handoff`; its failure cannot leave stored artifacts behind.
pub fn persist_handoff<E>(
    chain: &mut Vec<RecordSessionHandoffV2>,
    record: RecordSessionHandoffV2,
    document: &HandoffDocument,
    prompt: &OpeningPrompt,
    storage: &mut PersistentEventLog,
    validate: impl FnOnce(&mut Vec<RecordSessionHandoffV2>, RecordSessionHandoffV2) -> Result<(), E>,
) -> Result<(), PersistHandoffError<E>> {
    // The generated prompt quotes the ID in backticks; without them `state-1` matches `state-10`.
    let reference = format!("`{}`", document.document_id.as_str());
    if document.document_id != record.state_document_id || !prompt.0.contains(&reference) {
        return Err(PersistHandoffError::InvalidArtifacts);
    }
    let mut validated = chain.clone();
    validate(&mut validated, record.clone()).map_err(PersistHandoffError::Validation)?;
    if validated.len() != chain.len() + 1 || validated.last() != Some(&record) {
        return Err(PersistHandoffError::InvalidArtifacts);
    }
    let created_at: CommonTimestampV1 = record.created_at.clone();
    let user_id = record.consent.user_id.clone();
    let state = HandoffArtifact {
        artifact_id: record.state_document_id.clone(),
        user_id: user_id.clone(),
        kind: HandoffArtifactKind::StateDocument,
        created_at: created_at.clone(),
        body: document.markdown.clone(),
    };
    let opening = HandoffArtifact {
        artifact_id: record.opening_prompt_id,
        user_id,
        kind: HandoffArtifactKind::OpeningPrompt,
        created_at,
        body: prompt.0.clone(),
    };
    storage
        .store_handoff_artifacts(&state, &opening)
        .map_err(PersistHandoffError::Storage)?;
    *chain = validated;
    Ok(())
}

#[derive(Debug)]
pub enum WatchError {
    /// The session has no open stream here to carry the proposal.
    UnknownSession,
    /// The proposal is withheld; the next measurement tries again.
    Withheld(ProposalError),
    Event(ApiError),
}

impl fmt::Display for WatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSession => f.write_str("the session is not open"),
            Self::Withheld(error) => write!(f, "the handoff proposal is withheld: {error}"),
            Self::Event(error) => write!(f, "the handoff proposal was not recorded: {error:?}"),
        }
    }
}

impl Error for WatchError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Withheld(error) => Some(error),
            Self::UnknownSession | Self::Event(_) => None,
        }
    }
}

/// Watches the context of one session.
///
/// Tools repeat their status many times a minute, so a proposal is raised once and only again after
/// the context was measured below the threshold.
#[derive(Debug)]
pub struct ContextWatch {
    session_id: CommonIdV1,
    number: Number,
    previous_document_id: Option<CommonIdV1>,
    raised: bool,
}

impl ContextWatch {
    /// `number` and `previous_document_id` place the session in its handoff chain.
    pub fn new(
        session_id: CommonIdV1,
        number: Number,
        previous_document_id: Option<CommonIdV1>,
    ) -> Self {
        Self {
            session_id,
            number,
            previous_document_id,
            raised: false,
        }
    }

    /// Like [`ContextWatch::new`], reading the place of the session from the handoff chain of its
    /// lineage. `None` when a non-empty chain does not contain the session.
    pub fn in_chain(
        session_id: CommonIdV1,
        chain: &[RecordSessionHandoffV2],
    ) -> Result<Option<Self>, ChainError> {
        let Some(position) = session_position(chain, &session_id)? else {
            return Ok(None);
        };
        let number = Number::new(position.number).map_err(|_| ChainError::Number)?;
        Ok(Some(Self::new(
            session_id,
            number,
            position.previous_document_id,
        )))
    }

    /// Takes the status JSON the tool reported for this session and appends
    /// `session.handoff_proposed:2` to its stream when a handoff is due. Returns whether it did.
    ///
    /// A status without the used and total tokens changes nothing. `document` and `access` are as in
    /// [`proposed`]. The caller vouches that `status` belongs to this session.
    pub fn observe(
        &mut self,
        policy: &HandoffPolicy,
        log: &mut EventLog,
        status: &[u8],
        document: impl FnOnce() -> Option<HandoffDocument>,
        access: impl Fn(&str) -> FileAccess,
    ) -> Result<bool, WatchError> {
        let Some(usage) = context_usage(status) else {
            return Ok(false);
        };
        if policy.evaluate(Trigger::ContextLimit, Some(usage), Consent::Pending) == Decision::None {
            self.raised = false;
            return Ok(false);
        }
        if self.raised {
            return Ok(false);
        }
        if !log.accepts(self.session_id.as_str()) {
            return Err(WatchError::UnknownSession);
        }
        let Some(proposal) = proposed(
            policy,
            self.session_id.clone(),
            Some(usage),
            self.number,
            self.previous_document_id.clone(),
            document,
            access,
        )
        .map_err(WatchError::Withheld)?
        else {
            return Ok(false);
        };
        log.append_versioned(
            self.session_id.as_str(),
            "handoff_proposed:2",
            json!(proposal.data),
            None,
        )
        .map_err(WatchError::Event)?;
        self.raised = true;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
