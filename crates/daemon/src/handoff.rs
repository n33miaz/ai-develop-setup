//! Raises the handoff proposal of a session from the context its tool reports.

use std::error::Error;
use std::fmt;

use ads_adapter_collectors::context::context_usage;
use ads_contracts::{
    CommonIdV1, CommonTimestampV1, EventSessionHandoffProposedV2DataNumber as Number,
    RecordSessionHandoffV2, RecordSessionHandoffV2Trigger as Trigger,
};
use ads_core::handoff::{Consent, Decision, HandoffPolicy};
use ads_core::handoff_chain::{ChainError, same_instant, session_position};
use ads_core::handoff_check::FileAccess;
use ads_core::handoff_document::HandoffDocument;
use ads_core::handoff_document::{OpeningPrompt, opening_instruction};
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
    if document.document_id != record.state_document_id
        || !names_document(&prompt.0, &document.document_id)
    {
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

/// Citing the ID anywhere is not enough: the instruction itself must name the document. Stored
/// prompts outlive the current wording, so another one passes when the ID is all it quotes.
fn names_document(prompt: &str, document_id: &CommonIdV1) -> bool {
    let mut parts = prompt.split('`');
    let quoted = parts.nth(1);
    let only_quote = parts.next().is_some() && parts.next().is_none();
    prompt.ends_with(&opening_instruction(document_id))
        || (only_quote && quoted == Some(document_id.as_str()))
}

/// What a session created by a handoff starts from. It has no `Debug`, so its text stays out of
/// logs.
pub struct SessionOpening {
    /// First message of the session; it tells the session to read the state document.
    pub prompt: OpeningPrompt,
    pub state_document_id: CommonIdV1,
    pub state_document: String,
}

#[derive(Debug)]
pub enum OpeningError {
    Chain(ChainError),
    /// The chain does not contain the session or belongs to another user.
    UnknownSession,
    /// The handoff is in the chain, but one of its texts is not stored for the user.
    MissingArtifact,
    /// The stored texts are not the pair the handoff recorded.
    InvalidArtifacts,
    Storage(StorageError),
}

impl fmt::Display for OpeningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Chain(error) => write!(f, "invalid handoff chain: {error}"),
            Self::UnknownSession => f.write_str("the session is not in the handoff chain"),
            Self::MissingArtifact => f.write_str("a text of the handoff is not stored"),
            Self::InvalidArtifacts => f.write_str("the stored texts do not match the handoff"),
            Self::Storage(error) => write!(f, "the handoff texts cannot be read: {error}"),
        }
    }
}

impl Error for OpeningError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Chain(error) => Some(error),
            Self::Storage(error) => Some(error),
            Self::UnknownSession | Self::MissingArtifact | Self::InvalidArtifacts => None,
        }
    }
}

/// Reads the opening prompt and the state document of the handoff that created `session_id`.
///
/// `None` means the first session, which no handoff opened. `user_id` is the authenticated user
/// asking for the session. The caller must not start the session on an error.
pub fn read_opening(
    chain: &[RecordSessionHandoffV2],
    session_id: &CommonIdV1,
    user_id: &CommonIdV1,
    storage: &PersistentEventLog,
) -> Result<Option<SessionOpening>, OpeningError> {
    // The first record sets the user of the chain. Checked before the chain is validated, so its
    // defects are not reported to anyone else.
    let foreign = chain
        .first()
        .is_some_and(|record| &record.consent.user_id != user_id);
    if foreign {
        return Err(OpeningError::UnknownSession);
    }
    if session_position(chain, session_id)
        .map_err(OpeningError::Chain)?
        .is_none()
    {
        return Err(OpeningError::UnknownSession);
    }
    let Some(record) = chain
        .iter()
        .find(|record| &record.target_session_id == session_id)
    else {
        return Ok(None);
    };
    let read = |artifact_id: &CommonIdV1, kind: HandoffArtifactKind| {
        let artifact = storage
            .read_handoff_artifact(artifact_id, user_id)
            .map_err(OpeningError::Storage)?
            .ok_or(OpeningError::MissingArtifact)?;
        if artifact.kind != kind || !same_instant(&artifact.created_at, &record.created_at) {
            return Err(OpeningError::InvalidArtifacts);
        }
        Ok(artifact.body)
    };
    let state_document = read(
        &record.state_document_id,
        HandoffArtifactKind::StateDocument,
    )?;
    let prompt = read(
        &record.opening_prompt_id,
        HandoffArtifactKind::OpeningPrompt,
    )?;
    if !names_document(&prompt, &record.state_document_id) {
        return Err(OpeningError::InvalidArtifacts);
    }
    Ok(Some(SessionOpening {
        prompt: OpeningPrompt(prompt),
        state_document_id: record.state_document_id.clone(),
        state_document,
    }))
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
