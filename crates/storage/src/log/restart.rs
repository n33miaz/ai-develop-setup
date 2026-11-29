use super::*;

fn journal_error_to_storage(error: JournalError) -> StorageError {
    match error {
        JournalError::Unavailable => StorageError::Unavailable,
        JournalError::Busy => StorageError::Busy,
        JournalError::Conflict => StorageError::Conflict,
        JournalError::Missing => StorageError::InvalidEvent,
        JournalError::PolicyChanged => StorageError::InvalidEvent,
        JournalError::PlanNormalizationFailed => StorageError::InvalidEvent,
        JournalError::ClassificationBudgetExceeded(_) => StorageError::InvalidEvent,
        JournalError::Transition => StorageError::InvalidEvent,
        JournalError::OutOfOrder => StorageError::InvalidEvent,
        JournalError::HistoryOutOfOrder => StorageError::InvalidEvent,
        JournalError::Integrity => StorageError::InvalidEvent,
    }
}

impl EventLog {
    /// At startup, close open journal actions under one authenticated write lock.
    pub fn fail_open_actions(
        &mut self,
        now: Timestamp,
        mut new_id: impl FnMut() -> Result<CommonUlidV1, StorageError>,
    ) -> Result<(), StorageError> {
        let anchor = self
            .anchor
            .as_ref()
            .ok_or(StorageError::AnchorUnavailable)?;
        let tx = self
            .store
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (database, _) = anchored_in(&tx, &**anchor, &*self.keys)?;
        let mut changed = false;
        {
            let mut next = tx.prepare(
                "SELECT plan.position, plan.action_id FROM event AS plan
                 WHERE plan.position > ?1 AND plan.format = ?2 AND plan.type = 'urn:ads:event:action.planned:1'
                   AND NOT EXISTS (SELECT 1 FROM event AS terminal
                       WHERE terminal.action_id = plan.action_id AND terminal.format = ?2
                         AND terminal.type IN ('urn:ads:event:action.executed:1', 'urn:ads:event:action.failed:1',
                                               'urn:ads:event:approval.denied:2', 'urn:ads:event:approval.expired:2'))
                 ORDER BY plan.position LIMIT 1"
            )?;
            let mut position = 0_i64;
            while let Some((at, id)) = next
                .query_row(params![position, GATE_ROW_FORMAT], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .optional()?
            {
                position = at;
                // Unreadable histories already refuse execution and keep their manual closure.
                let Some(history) = readable_gate(&tx, &*self.keys, &id)? else {
                    continue;
                };
                // A history that decodes but fails replay (e.g. a duplicate approval.requested)
                // is skipped and remains open for manual closure. Other errors (auth, ID
                // generation, writes) still abort the transaction.
                let event = match history.restart_failure(new_id()?, now.clone()) {
                    Ok(event) => event,
                    Err(JournalError::Integrity) => continue,
                    Err(error) => return Err(journal_error_to_storage(error)),
                };
                let envelope = serde_json::from_value(event.to_json())
                    .map_err(|_| StorageError::InvalidEvent)?;
                let gate = GateAppend {
                    action_id: &history.plan.fields().action_id,
                    expected_events: history.events.len(),
                    plan: None,
                };
                let sealed = sealing(&*self.keys, &self.config, &envelope, Some(&gate))?;
                insert_in(&tx, &envelope, sealed, Some(&gate), &self.config)?;
                changed = true;
            }
        }
        if changed {
            anchor.store(database, &commitment(&tx)?)?;
        }
        tx.commit()?;
        Ok(())
    }
}
