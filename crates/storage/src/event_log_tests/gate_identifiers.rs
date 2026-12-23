use super::*;
use serde_json::json;

#[test]
fn an_event_with_an_invalid_referenced_gate_id_is_not_appended() {
    let path = fixture();
    let mut log = open(&path);
    for (kind, stream, data) in [
        (
            "urn:ads:event:action.started:1",
            "action/a1",
            json!({"action_id": "a1", "approval_id": "invalid id"}),
        ),
        (
            "urn:ads:event:approval.granted:2",
            "approval/ap1",
            json!({"action_id": "invalid id", "approval_id": "ap1"}),
        ),
    ] {
        let mut invalid = event(stream, 1, 1, data);
        invalid.r#type = EventEnvelopeV1Type::new(kind).unwrap();
        assert_eq!(log.append(&invalid), Err(StorageError::InvalidEvent));
        assert_eq!(log.head(&invalid.stream), Ok(0));
    }
    assert_eq!(log.verify_chain(), Ok(0));
}
