//! Listing of the approvals still waiting for a decision.
use super::{EventLog, GATE_ROW_FORMAT, StoredEvent, readable_gate, stream_sizes_in};
use crate::StorageError;
use ads_contracts::EventEnvelopeV1Stream;
use ads_core::gate::GateHistory;
use rusqlite::{Transaction, params};

/// One pending approval as [`EventLog::visit_pending_approvals`] hands it over.
pub enum Pending {
    History(GateHistory),
    /// A gate request whose history does not read; its `action_id` as stored and why.
    Unreadable(String, Unreadable),
}

/// Why a stored gate history is not used. The codes are stable and name no content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// The rows do not decode: an id that is not one, a row this core does not know, or more
    /// rows than a history holds.
    Undecodable,
    /// The rows decode, but the events do not replay through the gate machine.
    ReplayFailed,
}

impl Unreadable {
    pub fn code(self) -> &'static str {
        match self {
            Self::Undecodable => "history_undecodable",
            Self::ReplayFailed => "history_replay_failed",
        }
    }
}

/// What the visitor of [`EventLog::visit_pending_approvals`] does with an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visit {
    /// Counts toward the limit.
    Take,
    Skip,
    Stop,
}

/// Reads in the transaction of [`EventLog::visit_pending_approvals`].
pub struct PendingReads<'a> {
    log: &'a EventLog,
    tx: &'a Transaction<'a>,
}

impl PendingReads<'_> {
    /// [`EventLog::read_stream`] in the listing's transaction.
    pub fn read_stream(
        &self,
        stream: &EventEnvelopeV1Stream,
        from_seq: u64,
        limit: u32,
    ) -> Result<Vec<StoredEvent>, StorageError> {
        self.log.read_stream_in(self.tx, stream, from_seq, limit)
    }

    /// [`EventLog::stream_sizes`] in the listing's transaction.
    pub fn stream_sizes(
        &self,
        stream: &EventEnvelopeV1Stream,
        from_seq: u64,
        limit: u32,
    ) -> Result<Vec<usize>, StorageError> {
        let limit = limit.min(self.log.config.read_page_limit);
        stream_sizes_in(self.tx, stream, from_seq, limit)
    }
}

impl EventLog {
    /// The histories of the actions whose approval was requested and has no decision yet
    /// (granted, denied or expired) and that `keep` accepts, oldest request first, at most
    /// `limit` (capped by `read_page_limit`). Collects [`Self::visit_pending_approvals`]; an
    /// unreadable history is left out.
    pub fn pending_approvals(
        &self,
        limit: u32,
        keep: &mut dyn FnMut(&GateHistory) -> bool,
    ) -> Result<Vec<GateHistory>, StorageError> {
        let mut kept = Vec::new();
        self.visit_pending_approvals(limit, &mut |entry, _, full| match entry {
            _ if full => Visit::Stop,
            Pending::History(history) if keep(&history) => {
                kept.push(history);
                Visit::Take
            }
            _ => Visit::Skip,
        })?;
        Ok(kept)
    }

    /// Hands the pending approvals to `visit` one at a time, oldest request first, until it
    /// answers [`Visit::Stop`]. After `limit` entries are taken (capped by `read_page_limit`),
    /// the visitor receives `full = true` and can look for another eligible entry. Only gate
    /// rows count: a request or a decision of another row format neither lists nor hides an
    /// action. Each history is read only when its turn comes. Skipped histories do not count
    /// toward the page limit. `reads` serves other streams in the same transaction. A gate history that
    /// does not read comes as [`Pending::Unreadable`], once per action, and the walk goes on.
    /// It runs under the write lock after the anchor and the whole chain were
    /// checked once. A validity that is over without an `approval.expired` still counts as
    /// waiting: the caller judges the clock.
    pub fn visit_pending_approvals(
        &self,
        limit: u32,
        visit: &mut dyn FnMut(Pending, &PendingReads<'_>, bool) -> Visit,
    ) -> Result<(), StorageError> {
        let limit = usize::try_from(limit.min(self.config.read_page_limit)).unwrap_or(usize::MAX);
        self.read_anchored(|log, tx| {
            let mut statement = tx.prepare(
                "WITH pending AS NOT MATERIALIZED (
                     SELECT asked.action_id, asked.position FROM event AS asked
                     WHERE asked.type = ?1 AND asked.format = ?5 AND asked.action_id IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM event AS failed
                                       WHERE failed.action_id = asked.action_id AND failed.format = ?5
                                         AND failed.type = 'urn:ads:event:action.failed:1')
                       AND NOT EXISTS (SELECT 1 FROM event AS decided
                                       WHERE decided.approval_id = asked.approval_id
                                         AND decided.format = ?5
                                         AND decided.type IN (?2, ?3, ?4))
                 )
                 SELECT candidate.action_id FROM pending AS candidate
                 WHERE candidate.position = (
                     SELECT earlier.position FROM pending AS earlier
                     WHERE earlier.action_id = candidate.action_id
                     ORDER BY earlier.position LIMIT 1
                 )
                 ORDER BY candidate.position",
            )?;
            let mut rows = statement.query(params![
                "urn:ads:event:approval.requested:2",
                "urn:ads:event:approval.granted:2",
                "urn:ads:event:approval.denied:2",
                "urn:ads:event:approval.expired:2",
                GATE_ROW_FORMAT,
            ])?;
            let reads = PendingReads { log, tx };
            let mut taken = 0;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let entry = match readable_gate(tx, &*log.keys, &id)? {
                    Ok(history) => Pending::History(history),
                    Err(reason) => Pending::Unreadable(id, reason),
                };
                let full = taken == limit;
                match visit(entry, &reads, full) {
                    Visit::Take if full => break,
                    Visit::Take => taken += 1,
                    Visit::Skip => {}
                    Visit::Stop => break,
                }
            }
            Ok(())
        })
    }
}
