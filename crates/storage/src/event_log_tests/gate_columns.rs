use super::*;

#[test]
fn gate_ids_are_clear_columns_bound_to_the_row() {
    let path = fixture();
    let mut log = open(&path);
    log.append(&gate_event(
        "urn:ads:event:action.planned:1",
        "action/a1",
        1,
        1,
        serde_json::json!({ "action_id": "a1" }),
    ))
    .unwrap();
    log.append(&gate_event(
        "urn:ads:event:approval.requested:2",
        "approval/ap1",
        1,
        2,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&gate_event(
        "urn:ads:event:action.started:1",
        "action/a1",
        2,
        3,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&event(
        "task/t1",
        1,
        4,
        serde_json::json!({ "action_id": "a1" }),
    ))
    .unwrap();
    // The id named by data must be the stream's own.
    assert_eq!(
        log.append(&gate_event(
            "urn:ads:event:action.executed:1",
            "action/a1",
            3,
            5,
            serde_json::json!({ "action_id": "a2", "approval_id": "ap1" }),
        ))
        .unwrap_err(),
        StorageError::InvalidEvent
    );
    drop(log);
    let c = Connection::open(&path).unwrap();
    let ids: Vec<(Option<String>, Option<String>)> = c
        .prepare("SELECT action_id, approval_id FROM event ORDER BY position")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(
        ids,
        [
            (some("a1"), None),
            (some("a1"), some("ap1")),
            (some("a1"), some("ap1")),
            (None, None),
        ]
    );
    // The database refuses an action row whose clear id is not its stream's.
    refused(
        c.execute(
            "INSERT INTO event SELECT 5, format, '01J00000000000000000000005', type, ts, \
             stream, 3, actor_kind, actor_id, cause, data_class, 'a2', approval_id, key_id, \
             nonce, data_ct, (SELECT chain FROM event WHERE position = 4), chain \
             FROM event WHERE position = 3",
            [],
        ),
        "action_id of another stream",
    );
    drop(c);
    for (sql, read) in [
        (
            "UPDATE event SET approval_id = NULL WHERE position = 3",
            "action/a1",
        ),
        (
            "UPDATE event SET action_id = 'a9' WHERE position = 2",
            "approval/ap1",
        ),
    ] {
        let copy = fixture();
        std::fs::copy(&path, &copy).unwrap();
        tamper(&copy, sql, None);
        let log = open(&copy);
        assert_eq!(
            log.read_stream(&stream(read), 1, 10).unwrap_err(),
            StorageError::Tampered,
            "{sql}"
        );
        assert!(
            matches!(log.verify_chain(), Err(StorageError::ChainBroken { .. })),
            "{sql}"
        );
    }
}

/// `action/a1`, `approval/ap1` and `task/t1`, one event each.
fn gate_log(path: &Path) {
    let mut log = open(path);
    log.append(&gate_event(
        "urn:ads:event:action.planned:1",
        "action/a1",
        1,
        1,
        serde_json::json!({ "action_id": "a1" }),
    ))
    .unwrap();
    log.append(&gate_event(
        "urn:ads:event:approval.requested:2",
        "approval/ap1",
        1,
        2,
        serde_json::json!({ "action_id": "a1", "approval_id": "ap1" }),
    ))
    .unwrap();
    log.append(&event("task/t1", 1, 3, serde_json::json!({})))
        .unwrap();
}

/// Plain INSERT, triggers intact: a copy of position 1 continuing the chain
/// and the stream, with the given stream, type and clear ids.
fn insert_copy(
    c: &Connection,
    stream_name: &str,
    kind: &str,
    action_id: Option<&str>,
    approval_id: Option<&str>,
) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO event SELECT (SELECT max(position) FROM event) + 1, format, \
         printf('01J%023d', (SELECT max(position) FROM event) + 100), ?2, ts, ?1, \
         coalesce((SELECT max(seq) FROM event WHERE stream = ?1), 0) + 1, actor_kind, \
         actor_id, cause, data_class, ?3, ?4, key_id, nonce, data_ct, \
         (SELECT chain FROM event ORDER BY position DESC LIMIT 1), chain \
         FROM event WHERE position = 1",
        rusqlite::params![stream_name, kind, action_id, approval_id],
    )
}

#[test]
fn database_binds_gate_ids_and_type_family_to_the_stream_family() {
    let path = fixture();
    gate_log(&path);
    let c = Connection::open(&path).unwrap();
    let planned = "urn:ads:event:action.planned:1";
    let granted = "urn:ads:event:approval.granted:2";
    let noted = "urn:ads:event:task.noted:1";
    for (stream_name, kind, action_id, approval_id, what) in [
        (
            "approval/ap1",
            granted,
            Some("a1"),
            None,
            "approval id missing",
        ),
        (
            "approval/ap1",
            granted,
            Some("a1"),
            Some("ap2"),
            "approval id of another stream",
        ),
        ("action/a1", planned, None, None, "action id missing"),
        (
            "task/x",
            noted,
            None,
            Some("ap1"),
            "approval id outside the gate",
        ),
        (
            "task/x",
            noted,
            Some("a1"),
            None,
            "action id outside the gate",
        ),
        (
            "task/x",
            "urn:ads:event:action.started:1",
            None,
            None,
            "action type on task",
        ),
        ("task/x", granted, None, None, "approval type on task"),
        ("action/a1", noted, Some("a1"), None, "task type on action"),
        (
            "approval/ap1",
            noted,
            None,
            Some("ap1"),
            "task type on approval",
        ),
        (
            "action/a1",
            granted,
            Some("a1"),
            None,
            "approval type on action",
        ),
        (
            "approval/ap1",
            planned,
            Some("a1"),
            Some("ap1"),
            "action type on approval",
        ),
    ] {
        refused(
            insert_copy(&c, stream_name, kind, action_id, approval_id),
            what,
        );
    }
    // Controls: the same copy with consistent columns is taken by the database.
    for (stream_name, kind, action_id, approval_id) in [
        ("task/x", noted, None, None),
        ("approval/ap1", granted, Some("a1"), Some("ap1")),
        ("action/a1", planned, Some("a1"), None),
    ] {
        assert_eq!(
            insert_copy(&c, stream_name, kind, action_id, approval_id).unwrap(),
            1,
            "{stream_name}"
        );
    }
}
