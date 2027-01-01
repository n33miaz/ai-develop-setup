use ads_contracts::{CommonIdV1, CommonTimestampV1, EventEnvelopeV1};
use ads_core::worker_enrollment::{EnrollmentRefusal, WorkerRegistry};
use serde_json::{Value, json};

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

/// A canonical key that starts with `first`.
fn key(first: char) -> String {
    format!("{first}{}=", "A".repeat(42))
}

/// The devices each owner acts from; workers are not listed here.
fn owner_at(device: &CommonIdV1, _: &CommonTimestampV1) -> Option<CommonIdV1> {
    match device.as_str() {
        "main-1" | "phone-1" => Some(id("owner-1")),
        "main-2" => Some(id("owner-2")),
        _ => None,
    }
}

fn event(seq: u64, kind: &str, actor: &str, data: Value) -> EventEnvelopeV1 {
    serde_json::from_value(json!({
        "id": format!("01ARZ3NDEKTSV4RR{seq:010}"),
        "type": format!("urn:ads:event:worker.{kind}"),
        "ts": "2030-01-02T03:04:05Z", "stream": "worker/registry", "seq": seq,
        "actor": {"kind": "device", "id": actor}, "cause": null,
        "data_class": "internal", "data": data
    }))
    .unwrap()
}

/// `n` is the owner; its main machine is the actor.
fn enroll(seq: u64, n: u8, device: &str, key: &str) -> EventEnvelopeV1 {
    let data = json!({
        "device_id": device, "owner_id": format!("owner-{n}"), "via": "local_ui",
        "signing_key": key, "queues": ["queue-01"], "workspace_aliases": ["docs"],
        "tools": ["tool-a"], "max_leases": 2
    });
    event(seq, "enrolled:1", &format!("main-{n}"), data)
}

fn revoke(seq: u64, n: u8, device: &str) -> EventEnvelopeV1 {
    let data = json!({"device_id": device, "owner_id": format!("owner-{n}"), "via": "local_ui"});
    event(seq, "revoked:1", &format!("main-{n}"), data)
}

fn replay(events: &[EventEnvelopeV1]) -> Result<WorkerRegistry, EnrollmentRefusal> {
    WorkerRegistry::replay(events, owner_at)
}

/// What `event` gets as the next one of a stream that holds.
fn refusal(mut log: Vec<EventEnvelopeV1>, event: EventEnvelopeV1) -> Option<EnrollmentRefusal> {
    replay(&log).expect("the earlier events hold");
    log.push(event);
    replay(&log).err()
}

#[test]
fn an_enrolled_worker_has_what_the_owner_granted_until_revoked() {
    let mut registry = replay(&[enroll(1, 1, "worker-a", &key('B'))]).unwrap();
    let worker = &registry.workers()[0];
    assert_eq!(worker.device_id, id("worker-a"));
    assert_eq!(worker.owner_id, id("owner-1"));
    assert!(!worker.revoked);
    assert_eq!(worker.queues, [id("queue-01")]);
    assert_eq!(worker.workspace_aliases[0].as_str(), "docs");
    assert_eq!(worker.tools, [id("tool-a")]);
    assert_eq!(worker.max_leases.map(|max| max.get()), Some(2));
    let signing = registry.signing_key(&id("worker-a")).unwrap();
    assert_eq!(signing.as_str(), key('B'));
    assert_eq!(registry.signing_key(&id("worker-b")), None);

    registry.apply(&revoke(2, 1, "worker-a"), owner_at).unwrap();
    assert!(registry.workers()[0].revoked);
    assert_eq!(registry.signing_key(&id("worker-a")), None);
    assert_eq!(registry.head(), 2);
}

#[test]
fn a_device_or_key_is_enrolled_once_even_after_revocation_or_by_another_owner() {
    let first = || enroll(1, 1, "worker-a", &key('B'));
    for (log, seq) in [
        (vec![first()], 2),
        (vec![first(), revoke(2, 1, "worker-a")], 3),
    ] {
        for owner in [1, 2] {
            let same_device = enroll(seq, owner, "worker-a", &key('C'));
            let same_key = enroll(seq, owner, "worker-b", &key('B'));
            assert_eq!(
                refusal(log.clone(), same_device),
                Some(EnrollmentRefusal::DeviceInUse)
            );
            assert_eq!(
                refusal(log.clone(), same_key),
                Some(EnrollmentRefusal::KeyInUse)
            );
        }
        let other = enroll(seq, 1, "worker-b", &key('C'));
        assert_eq!(refusal(log, other), None);
    }
}

#[test]
fn only_a_device_of_the_owner_named_enrolls_or_revokes() {
    let enrolled = || vec![enroll(1, 1, "worker-a", &key('B'))];
    for actor in ["main-2", "unknown", "worker-a"] {
        for mut event in [
            enroll(2, 1, "worker-b", &key('C')),
            revoke(2, 1, "worker-a"),
        ] {
            event.actor.id = id(actor);
            assert_eq!(
                refusal(enrolled(), event),
                Some(EnrollmentRefusal::NotOwnerDevice),
                "{actor}"
            );
        }
    }
}

#[test]
fn a_worker_never_acts_as_an_owner_device() {
    let mut registry = replay(&[enroll(1, 1, "worker-a", &key('B'))]).unwrap();
    let mut by_worker = revoke(2, 1, "worker-a");
    by_worker.actor.id = id("worker-a");
    // Even if the device registry came to list it.
    let refused = registry.apply(&by_worker, |_, _| Some(id("owner-1")));
    assert_eq!(refused, Err(EnrollmentRefusal::NotOwnerDevice));
}

#[test]
fn a_device_the_owner_acts_from_is_not_enrolled() {
    for device in ["main-1", "phone-1", "main-2"] {
        let event = enroll(1, 1, device, &key('B'));
        assert_eq!(
            refusal(vec![], event),
            Some(EnrollmentRefusal::DeviceInUse),
            "{device}"
        );
    }
}

#[test]
fn an_owner_does_not_reach_the_worker_of_another() {
    let log = || vec![enroll(1, 1, "worker-a", &key('B'))];
    let unknown = Some(EnrollmentRefusal::UnknownWorker);
    assert_eq!(refusal(log(), revoke(2, 2, "worker-a")), unknown);
    // The same answer as for a worker that does not exist.
    assert_eq!(refusal(log(), revoke(2, 2, "worker-b")), unknown);
}

#[test]
fn a_revocation_is_final() {
    let log = vec![
        enroll(1, 1, "worker-a", &key('B')),
        revoke(2, 1, "worker-a"),
    ];
    assert_eq!(
        refusal(log, revoke(3, 1, "worker-a")),
        Some(EnrollmentRefusal::AlreadyRevoked)
    );
}

#[test]
fn a_gap_an_unknown_version_or_a_broken_event_refuses_the_stream() {
    let first = || enroll(1, 1, "worker-a", &key('B'));
    for seq in [1, 3] {
        assert_eq!(
            refusal(vec![first()], revoke(seq, 1, "worker-a")),
            Some(EnrollmentRefusal::SeqGap)
        );
    }
    assert_eq!(
        refusal(vec![], revoke(2, 1, "worker-a")),
        Some(EnrollmentRefusal::SeqGap)
    );
    let data = revoke(2, 1, "worker-a").data;
    let later = event(2, "revoked:2", "main-1", json!(data));
    assert_eq!(
        refusal(vec![first()], later),
        Some(EnrollmentRefusal::UnknownType)
    );
    // The same key written another way in base64 is not canonical.
    let twin = format!("B{}B=", "A".repeat(41));
    assert_eq!(
        refusal(vec![first()], enroll(2, 1, "worker-b", &twin)),
        Some(EnrollmentRefusal::Invalid)
    );
    let mut remote = first();
    remote.data["via"] = "remote_device".into();
    assert_eq!(refusal(vec![], remote), Some(EnrollmentRefusal::Invalid));
}

#[test]
fn a_refused_event_leaves_the_registry_as_it_was() {
    let log = [enroll(1, 1, "worker-a", &key('B'))];
    let mut registry = replay(&log).unwrap();
    for event in [
        enroll(2, 1, "worker-a", &key('C')),
        enroll(2, 1, "worker-b", &key('B')),
        revoke(2, 2, "worker-a"),
        revoke(3, 1, "worker-a"),
    ] {
        assert!(registry.apply(&event, owner_at).is_err());
        assert_eq!(registry, replay(&log).unwrap());
    }
}
