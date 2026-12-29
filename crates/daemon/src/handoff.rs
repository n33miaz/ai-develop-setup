//! Raises the handoff proposal of a session from the context its tool reports.

use std::error::Error;
use std::fmt;

use ads_adapter_collectors::context::context_usage;
use ads_contracts::{
    CommonIdV1, EventSessionHandoffProposedV2DataNumber as Number,
    RecordSessionHandoffV2Trigger as Trigger,
};
use ads_core::handoff::{Consent, Decision, HandoffPolicy};
use ads_core::handoff_check::FileAccess;
use ads_core::handoff_document::HandoffDocument;
use ads_core::handoff_proposal::{ProposalError, proposed};
use serde_json::json;

use crate::{api::ApiError, events::EventLog};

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
