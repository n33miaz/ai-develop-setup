use super::*;

pub(super) fn current_type(kind: &str) -> Option<&'static str> {
    match kind {
        "urn:ads:event:approval.requested:1" => Some(REQUESTED),
        "urn:ads:event:approval.granted:1" => Some(GRANTED),
        "urn:ads:event:approval.denied:1" => Some(CLOSING_TYPES[0]),
        "urn:ads:event:approval.expired:1" => Some(CLOSING_TYPES[1]),
        _ => None,
    }
}

fn decrypt(row: &mut Row, keys: &dyn KeyProvider) -> Result<EventEnvelopeV1, StorageError> {
    let ciphertext = row.take_ciphertext()?;
    let data =
        row.associated(|fields| cipher::decrypt(keys, &AssociatedData(fields), &ciphertext))?;
    row.envelope(&data)
}

fn valid(event: &EventEnvelopeV1) -> bool {
    let value = serde_json::to_value(event).expect("serializable envelope");
    ads_contracts::reencode(event.r#type.as_str(), value).is_some_and(|result| result.is_ok())
}

/// Resolve the entire approval stream even when a page contains only its decision.
/// An action may explicitly name the approval, or the request may cite the planned event.
fn owner(
    tx: &Transaction<'_>,
    keys: &dyn KeyProvider,
    approval: &str,
) -> Result<Option<String>, StorageError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {ROW_COLUMNS} FROM event WHERE approval_id = ?1 ORDER BY position LIMIT 5"
    ))?;
    let mut rows = statement.query([approval])?;
    let mut owner = None;
    let mut plan_hash = None;
    let mut requested = false;
    let mut count = 0;
    while let Some(record) = rows.next()? {
        count += 1;
        // One request, one decision, one start and one outcome can name this approval.
        if count > 4 {
            return Ok(None);
        }
        let mut row = Row::from_sql(record)?;
        let event = decrypt(&mut row, keys)?;
        let kind = event.r#type.as_str();
        if !valid(&event) {
            return Ok(None);
        }
        let Some(hash) = event.data.get("plan_hash").and_then(Value::as_str) else {
            return Ok(None);
        };
        if plan_hash.get_or_insert_with(|| hash.to_owned()) != hash {
            return Ok(None);
        }
        let mut named = row.action_id;
        match current_type(kind).unwrap_or(kind) {
            REQUESTED if event.seq.get() == 1 => {
                requested = true;
                if let Some(cause) = event.cause {
                    let plan = tx
                        .query_row(
                            &format!(
                                "SELECT {ROW_COLUMNS} FROM event WHERE id = ?1 AND position < ?2
                         AND type = 'urn:ads:event:action.planned:1'"
                            ),
                            params![cause.as_str(), row.position],
                            Row::from_sql,
                        )
                        .optional()?;
                    if let Some(mut plan) = plan {
                        let planned = decrypt(&mut plan, keys)?;
                        if !valid(&planned)
                            || planned.data.get("plan_hash") != event.data.get("plan_hash")
                            || named.is_some() && named != plan.action_id
                        {
                            return Ok(None);
                        }
                        named = plan.action_id;
                    }
                }
            }
            GRANTED | "urn:ads:event:approval.denied:2" | "urn:ads:event:approval.expired:2"
                if event.seq.get() == 2 && requested => {}
            "urn:ads:event:action.started:1" | "urn:ads:event:action.executed:1" if requested => {}
            _ => return Ok(None),
        }
        if let Some(id) = named
            && owner.get_or_insert_with(|| id.clone()) != &id
        {
            return Ok(None);
        }
    }
    Ok(owner)
}

pub(super) fn upgrade_page(
    tx: &Transaction<'_>,
    keys: &dyn KeyProvider,
    stream: &EventEnvelopeV1Stream,
    page: &mut [StoredEvent],
) -> Result<(), StorageError> {
    let Some(approval) = stream.as_str().strip_prefix("approval/") else {
        return Ok(());
    };
    let Some(action) = owner(tx, keys, approval)? else {
        return Ok(());
    };
    for row in page {
        if let Some(kind) = current_type(row.event.r#type.as_str()) {
            row.event.r#type =
                EventEnvelopeV1Type::new(kind).map_err(|_| StorageError::InvalidEvent)?;
            row.event
                .data
                .insert("action_id".into(), Value::String(action.clone()));
            if !valid(&row.event) {
                return Err(StorageError::InvalidEvent);
            }
        }
    }
    Ok(())
}
