//! Checks a state document must pass before its handoff is offered (ADR 0027).

use crate::handoff::HandoffPolicy;
use crate::handoff_document::HandoffDocument;

/// A failed item. It never carries text of the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckFailure {
    TooLarge { bytes: usize, max: u32 },
}

/// Refuse a document whose UTF-8 size is above `max_state_document_bytes`.
pub fn check_size(document: &HandoffDocument, policy: &HandoffPolicy) -> Result<(), CheckFailure> {
    let bytes = document.markdown.len();
    let max = policy.max_state_document_bytes();
    if bytes as u64 > u64::from(max) {
        return Err(CheckFailure::TooLarge { bytes, max });
    }
    Ok(())
}
