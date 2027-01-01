use crate::{
    EventLog, StorageError,
    event_log_tests::{MemoryAnchor, data_ct, tamper},
    queue_tests::{Fixture, open},
    worker::worker_stream,
};
use ads_contracts::{CommonIdV1, CommonTimestampV1, EventEnvelopeV1};
use ads_core::worker_enrollment::WorkerRegistry;
use serde_json::{Value, json};

const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

fn event(seq: u64, kind: &str, stream: &str, data: Value) -> EventEnvelopeV1 {
    serde_json::from_value(json!({
        "id": format!("01ARZ3NDEKTSV4RR{seq:010}"), "type": format!("urn:ads:event:{kind}"),
        "ts": "2030-01-02T03:04:05Z", "stream": stream, "seq": seq,
        "actor": {"kind": "device", "id": "device-01"}, "cause": null,
        "data_class": "internal", "data": data
    }))
    .unwrap()
}

fn enrolled(seq: u64) -> EventEnvelopeV1 {
    let data = json!({
        "device_id": "device-worker", "owner_id": "owner-01", "via": "local_ui",
        "signing_key": KEY, "queues": ["queue-01"], "workspace_aliases": ["docs"],
        "tools": ["tool-a"], "max_leases": null
    });
    event(seq, "worker.enrolled:1", "worker/registry", data)
}

fn revoked(seq: u64) -> EventEnvelopeV1 {
    let data = json!({"device_id": "device-worker", "owner_id": "owner-01", "via": "local_ui"});
    event(seq, "worker.revoked:1", "worker/registry", data)
}

fn replay(log: &EventLog) -> WorkerRegistry {
    let stored = log.read_workers().unwrap();
    let owner_at = |device: &CommonIdV1, _: &CommonTimestampV1| {
        (device.as_str() == "device-01").then(|| CommonIdV1::new("owner-01").unwrap())
    };
    WorkerRegistry::replay(stored.iter().map(|stored| &stored.event), owner_at).unwrap()
}

#[test]
fn an_enrollment_and_its_revocation_survive_reopening() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let device = CommonIdV1::new("device-worker").unwrap();

    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    assert!(log.read_workers().unwrap().is_empty());
    log.append(&enrolled(1)).unwrap();
    drop(log);

    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    let registry = replay(&log);
    assert!(!registry.workers()[0].revoked);
    assert_eq!(registry.signing_key(&device).unwrap().as_str(), KEY);
    log.append(&revoked(2)).unwrap();
    drop(log);

    // A page of one event crosses the page boundary of the stream.
    for config in ["", "read_page_limit = 1"] {
        let log = open(&fixture.db(), &anchor, config).unwrap();
        let registry = replay(&log);
        assert!(registry.workers()[0].revoked, "{config}");
        assert_eq!(registry.signing_key(&device), None, "{config}");
        assert_eq!(registry.head(), log.head(&worker_stream()).unwrap());
    }
}

#[test]
fn two_changes_decided_on_the_same_head_do_not_both_enter() {
    let fixture = Fixture::new();
    let mut log = open(&fixture.db(), &MemoryAnchor::default(), "").unwrap();
    log.append(&enrolled(1)).unwrap();
    let mut late = enrolled(1);
    late.id = revoked(9).id;
    assert_eq!(log.append(&late), Err(StorageError::Conflict));
    assert_eq!(log.read_workers().unwrap().len(), 1);
}

#[test]
fn worker_events_and_the_registry_stream_go_only_together() {
    let fixture = Fixture::new();
    let mut log = open(&fixture.db(), &MemoryAnchor::default(), "").unwrap();
    for (kind, stream) in [
        ("worker.enrolled:1", "worker/device-worker"),
        ("worker.enrolled:1", "task/registry"),
        ("worker.revoked:1", "host/registry"),
        ("task.created:1", "worker/registry"),
        ("task.created:1", "worker/other"),
    ] {
        let data = json!({"task_id": "registry"});
        let refused = log.append(&event(1, kind, stream, data));
        assert_eq!(refused, Err(StorageError::InvalidEvent), "{kind} {stream}");
    }
    assert!(log.read_workers().unwrap().is_empty());
}

#[test]
fn the_key_and_the_grants_are_encrypted_at_rest() {
    let fixture = Fixture::new();
    let mut log = open(&fixture.db(), &MemoryAnchor::default(), "").unwrap();
    log.append(&enrolled(1)).unwrap();
    drop(log);
    let sealed = data_ct(&fixture.db(), 1);
    for clear in [KEY, "queue-01", "tool-a"] {
        let found = sealed.windows(clear.len()).any(|w| w == clear.as_bytes());
        assert!(!found, "{clear}");
    }
}

#[test]
fn a_log_without_its_last_revocation_is_refused() {
    let fixture = Fixture::new();
    let anchor = MemoryAnchor::default();
    let mut log = open(&fixture.db(), &anchor, "").unwrap();
    log.append(&enrolled(1)).unwrap();
    log.append(&revoked(2)).unwrap();
    tamper(&fixture.db(), "DELETE FROM event WHERE position = 2", None);
    assert_eq!(log.read_workers().err(), Some(StorageError::AnchorMismatch));
    drop(log);
    let reopened = open(&fixture.db(), &anchor, "");
    assert_eq!(reopened.err(), Some(StorageError::AnchorMismatch));
}
