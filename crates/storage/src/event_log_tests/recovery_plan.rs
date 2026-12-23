use super::*;
use crate::anchor::{AnchorStore, Commitment, DatabaseId, RecoveryAnchor};
use serde_json::json;

/// Answers every recovery question with one fixed record.
struct Fixed(RecoveryAnchor);

impl AnchorStore for Fixed {
    fn can_create(&self) -> Result<bool, StorageError> {
        Ok(true)
    }
    fn read(&self, _id: DatabaseId) -> Result<Option<Commitment>, StorageError> {
        Ok(None)
    }
    fn store(&self, _id: DatabaseId, _commitment: &Commitment) -> Result<(), StorageError> {
        Ok(())
    }
    fn recovery_anchor(&self, _id: DatabaseId) -> Result<RecoveryAnchor, StorageError> {
        Ok(RecoveryAnchor { ..self.0 })
    }
}

fn record(
    previous_id: Option<DatabaseId>,
    commitment: Option<Commitment>,
    locations: Option<(u8, u8)>,
) -> RecoveryAnchor {
    RecoveryAnchor {
        previous_id,
        commitment,
        previous_location: locations.map(|(old, _)| [old; 32]),
        proposed_location: locations.map(|(_, new)| [new; 32]),
    }
}

#[test]
fn a_moved_log_with_another_history_is_the_only_refused_recovery() {
    let path = fixture();
    open(&path)
        .append(&event("task/t1", 1, 1, json!({})))
        .unwrap();
    let plan = |previous: RecoveryAnchor| {
        EventLog::plan_reanchor(
            &path,
            &StorageConfig::defaults(),
            keys("key-a", 1),
            &Fixed(previous),
        )
    };
    let probe = plan(record(None, None, None)).unwrap();
    let (id, current) = (probe.id, probe.proposed);
    let mut other_id = id;
    other_id[0] ^= 1;
    let mut stale = current;
    stale[0] ^= 1;

    assert_eq!(
        plan(record(Some(id), Some(stale), Some((1, 2)))).err(),
        Some(StorageError::AnchorMismatch)
    );
    for accepted in [
        record(Some(id), Some(stale), Some((1, 1))),
        record(Some(id), Some(current), Some((1, 2))),
        record(Some(other_id), Some(stale), Some((1, 2))),
    ] {
        let case = format!("{accepted:?}");
        assert!(plan(accepted).is_ok(), "{case}");
    }

    // An unnamed record is taken as this database only when it holds its current history.
    for (previous_id, commitment, expected) in [
        (None, current, Some(id)),
        (None, stale, None),
        (Some(other_id), current, Some(other_id)),
    ] {
        let found = plan(record(previous_id, Some(commitment), None)).unwrap();
        assert_eq!(found.previous.previous_id, expected);
    }
}
