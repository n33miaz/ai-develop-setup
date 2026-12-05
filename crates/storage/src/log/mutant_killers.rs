use super::*;
use serde_json::json;

fn privacy_row() -> Row {
    Row {
        position: 1,
        format: ROW_FORMAT,
        id: "01J00000000000000000000001".into(),
        kind: "urn:ads:event:action.started:1".into(),
        ts: "2026-11-19T12:00:00Z".into(),
        stream: "action/a1".into(),
        seq: 1,
        actor_kind: "device".into(),
        actor_id: "phone".into(),
        cause: None,
        data_class: "private".into(),
        action_id: Some("a1".into()),
        approval_id: None,
        key_id: "key-a".into(),
        nonce: Vec::new(),
        data_ct: Vec::new(),
        prev_chain: vec![0; 32],
        chain: Vec::new(),
    }
}

#[test]
fn envelope_decodes_every_actor_and_data_class_arm() {
    let cases = [
        ("device", CommonActorV1Kind::Device),
        ("agent", CommonActorV1Kind::Agent),
        ("daemon", CommonActorV1Kind::Daemon),
    ];
    for (text, expected) in cases {
        let mut row = privacy_row();
        row.actor_kind = text.into();
        let event = row.envelope_with_plan(br#"{"action_id":"a1"}"#).unwrap().0;
        assert_eq!(event.actor.kind, expected);
    }

    let cases = [
        ("public", CommonDataClassV1::Public),
        ("internal", CommonDataClassV1::Internal),
        ("private", CommonDataClassV1::Private),
        ("secret", CommonDataClassV1::Secret),
    ];
    for (text, expected) in cases {
        let mut row = privacy_row();
        row.data_class = text.into();
        let event = row.envelope_with_plan(br#"{"action_id":"a1"}"#).unwrap().0;
        assert_eq!(event.data_class, expected);
    }

    for actor in ["human", "", "unknown"] {
        let mut row = privacy_row();
        row.actor_kind = actor.into();
        assert!(matches!(
            row.envelope_with_plan(br#"{"action_id":"a1"}"#),
            Err(StorageError::Corrupt)
        ));
    }
    for data_class in ["top-secret", "", "unknown"] {
        let mut row = privacy_row();
        row.data_class = data_class.into();
        assert!(matches!(
            row.envelope_with_plan(br#"{"action_id":"a1"}"#),
            Err(StorageError::Corrupt)
        ));
    }
}

#[test]
fn gate_payload_round_trips_event_and_optional_plan() {
    let mut row = privacy_row();
    row.format = GATE_ROW_FORMAT;
    let data = br#"{"event":{"action_id":"a1"},"plan":null}"#;
    let (event, plan) = row.envelope_with_plan(data).unwrap();
    assert_eq!(
        event.data,
        serde_json::from_value::<Map<String, Value>>(json!({"action_id": "a1"})).unwrap()
    );
    assert!(plan.is_none());

    let data = br#"{"event":{"action_id":"a1"},"plan":5}"#;
    assert!(matches!(
        row.envelope_with_plan(data),
        Err(StorageError::Corrupt)
    ));
}

#[test]
fn gate_ids_cover_all_family_and_id_branches() {
    let action = "urn:ads:event:action.started:1";
    let approval = "urn:ads:event:approval.requested:2";
    let noted = "urn:ads:event:task.noted:1";

    let action_data = serde_json::from_value::<Map<String, Value>>(
        json!({"action_id": "a1", "approval_id": "ap1"}),
    )
    .unwrap();
    assert_eq!(
        gate_ids(action, "action/a1", &action_data),
        Ok((Some("a1".into()), Some("ap1".into())))
    );

    let approval_data = serde_json::from_value::<Map<String, Value>>(
        json!({"action_id": "a1", "approval_id": "ap1"}),
    )
    .unwrap();
    assert_eq!(
        gate_ids(approval, "approval/ap1", &approval_data),
        Ok((Some("a1".into()), Some("ap1".into())))
    );

    assert_eq!(gate_ids(noted, "task/t1", &Map::new()), Ok((None, None)));

    let mismatches = [
        (action, "approval/ap1", &action_data),
        (approval, "action/a1", &approval_data),
        (action, "action/a2", &action_data),
        (approval, "approval/ap2", &approval_data),
    ];
    for (kind, stream, data) in mismatches {
        assert_eq!(
            gate_ids(kind, stream, data),
            Err(StorageError::InvalidEvent)
        );
    }
}

#[test]
fn journal_error_maps_integrity_conflict_busy_and_fallback() {
    let integrity = [
        StorageError::Conflict,
        StorageError::Constraint,
        StorageError::AnchorMismatch,
        StorageError::AnchorMissing,
        StorageError::DuplicateDatabaseIdentity,
        StorageError::NonCanonicalDatabase,
        StorageError::ChainBroken { position: 1 },
        StorageError::HistoryChanged { position: 1 },
        StorageError::Corrupt,
        StorageError::Tampered,
        StorageError::UnsupportedSchema,
        StorageError::InvalidEvent,
    ];
    for error in integrity {
        let expected = if matches!(error, StorageError::Conflict | StorageError::Constraint) {
            JournalError::Conflict
        } else {
            JournalError::Integrity
        };
        assert_eq!(journal_error(error), expected);
    }
    assert_eq!(journal_error(StorageError::Busy), JournalError::Busy);
    assert_eq!(
        journal_error(StorageError::Unavailable),
        JournalError::Unavailable
    );
}

#[test]
fn unreadable_history_has_one_closed_integrity_set() {
    assert!(unreadable_history(&StorageError::Corrupt));
    assert!(unreadable_history(&StorageError::InvalidEvent));
    assert!(unreadable_history(&StorageError::UnsupportedSchema));
    assert!(!unreadable_history(&StorageError::Tampered));
    assert!(!unreadable_history(&StorageError::Unavailable));
    assert!(!unreadable_history(&StorageError::Busy));
}

#[test]
fn stream_sizes_in_preserves_sequence_and_ciphertext_length() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE event (stream TEXT NOT NULL, seq INTEGER NOT NULL, data_ct BLOB NOT NULL);
             INSERT INTO event VALUES ('task/t1', 1, X'0102');
             INSERT INTO event VALUES ('task/t1', 2, X'010203');
             INSERT INTO event VALUES ('task/t1', 4, X'01020304');
             INSERT INTO event VALUES ('other/t1', 3, X'ffff');",
        )
        .unwrap();
    let stream: EventEnvelopeV1Stream = serde_json::from_value(json!("task/t1")).unwrap();
    assert_eq!(
        stream_sizes_in(&connection, &stream, 2, 10).unwrap(),
        [3, 4]
    );
    assert_eq!(stream_sizes_in(&connection, &stream, 2, 1).unwrap(), [3]);
    assert_eq!(
        stream_sizes_in(&connection, &stream, 5, 10).unwrap(),
        Vec::<usize>::new()
    );
}
