use super::*;

#[test]
fn policy_changes_require_the_authenticated_owner_and_current_sequence() {
    let owner = device("device-01", "owner-01", Tray);
    let other = device("device-02", "owner-02", Tray);
    let queue = stopped_record(id("queue-01"), &owner);
    let configured = policy();
    for (actor, seq, refusal) in [
        (None, 5, QueueRefusal::Unauthenticated),
        (Some(&other), 5, QueueRefusal::NotOwner),
        (Some(&owner), 4, QueueRefusal::StaleSeq),
    ] {
        assert_eq!(
            change_queue_policy(&queue, actor, Some(&configured), &configured, seq, 5),
            Err(refusal)
        );
    }
    let data = change_queue_policy(&queue, Some(&owner), None, &configured, 5, 5).unwrap();
    assert_eq!(data.queue_id, queue.id);
    assert_eq!(data.owner_id, owner.owner_id);
    assert_eq!(data.via, EventQueuePolicyChangedV1DataVia::Tray);
    assert_eq!(QueuePolicy::from_event(&data.policy), Some(configured));
}

const POLICY_LIMITS: [PolicyLimit; 9] = [
    PolicyLimit::AttemptLimit,
    PolicyLimit::AdmissionLimit,
    PolicyLimit::WindowSeconds,
    PolicyLimit::WindowAdmissions,
    PolicyLimit::ManualWindowAdmissions,
    PolicyLimit::BugRuleWindowAdmissions,
    PolicyLimit::ClockSkewSeconds,
    PolicyLimit::ClockRewindSeconds,
    PolicyLimit::HostConfirmSeconds,
];

/// The bundled policy with only `limit` moved one unit up or down.
fn moved(limit: PolicyLimit, up: bool) -> QueuePolicy {
    let shift = |value: u64| if up { value + 1 } else { value - 1 };
    let count = |value: NonZeroUsize| NonZeroUsize::new(shift(value.get() as u64) as usize);
    let mut moved = policy();
    match limit {
        PolicyLimit::AttemptLimit => {
            moved.attempt_limit = ads_contracts::RecordQueueTaskV2AttemptLimit::new(
                u16::try_from(shift(u64::from(moved.attempt_limit.get()))).unwrap(),
            )
            .unwrap();
        }
        PolicyLimit::AdmissionLimit => {
            moved.admission_limit = count(moved.admission_limit).unwrap()
        }
        PolicyLimit::WindowSeconds => {
            moved.window_seconds = NonZeroU64::new(shift(moved.window_seconds.get())).unwrap();
        }
        PolicyLimit::WindowAdmissions => {
            moved.window_admissions = count(moved.window_admissions).unwrap();
        }
        PolicyLimit::ManualWindowAdmissions => {
            moved.manual_window_admissions = count(moved.manual_window_admissions).unwrap();
        }
        PolicyLimit::BugRuleWindowAdmissions => {
            moved.bug_rule_window_admissions = count(moved.bug_rule_window_admissions).unwrap();
        }
        PolicyLimit::ClockSkewSeconds => moved.clock_skew_seconds = shift(moved.clock_skew_seconds),
        PolicyLimit::ClockRewindSeconds => {
            moved.clock_rewind_seconds = shift(moved.clock_rewind_seconds);
        }
        PolicyLimit::HostConfirmSeconds => {
            moved.host_confirm_seconds =
                NonZeroU64::new(shift(moved.host_confirm_seconds.get())).unwrap();
        }
    }
    moved
}

/// Which moves loosen `limit`: up for a ceiling or a tolerance, down for the window length,
/// and either way for the wait on the host and the clock skew, which have no stricter direction.
fn loosening_moves(limit: PolicyLimit) -> &'static [bool] {
    match limit {
        PolicyLimit::WindowSeconds => &[false],
        PolicyLimit::HostConfirmSeconds | PolicyLimit::ClockSkewSeconds => &[true, false],
        _ => &[true],
    }
}

/// Each limit is one field of the recorded policy, and together they cover every field.
#[test]
fn policy_limits_cover_every_recorded_field() {
    let base = serde_json::to_value(policy().event_data()).unwrap();
    let mut covered = HashSet::new();
    for limit in POLICY_LIMITS {
        for up in [true, false] {
            let next = serde_json::to_value(moved(limit, up).event_data()).unwrap();
            let changed: Vec<_> = base
                .as_object()
                .unwrap()
                .keys()
                .filter(|key| base[key.as_str()] != next[key.as_str()])
                .cloned()
                .collect();
            assert_eq!(changed.len(), 1, "{limit:?}");
            covered.insert(changed[0].clone());
        }
    }
    assert_eq!(covered.len(), base.as_object().unwrap().len());
}

/// A remote device may tighten each limit but never loosen it; a local channel may do both.
#[test]
fn remote_policy_change_refuses_every_loosened_limit() {
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let queue = stopped_record(id("queue-01"), &phone);
    let current = policy();
    for limit in POLICY_LIMITS {
        for up in [true, false] {
            let next = moved(limit, up);
            let remote = change_queue_policy(&queue, Some(&phone), Some(&current), &next, 5, 5);
            if loosening_moves(limit).contains(&up) {
                assert_eq!(
                    remote,
                    Err(QueueRefusal::RemotePolicyLoosens(limit)),
                    "{limit:?} up={up}"
                );
            } else {
                let data = remote.unwrap();
                assert_eq!(data.via, EventQueuePolicyChangedV1DataVia::RemoteDevice);
                assert_eq!(QueuePolicy::from_event(&data.policy), Some(next.clone()));
            }
            for local in [LocalUi, Tray] {
                let owner = device("device-01", "owner-01", local);
                assert!(
                    change_queue_policy(&queue, Some(&owner), Some(&current), &next, 5, 5).is_ok()
                );
            }
        }
    }
}

/// One loosened limit refuses the whole change, however many others it tightens.
#[test]
fn remote_policy_change_refuses_a_mixed_change() {
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let queue = stopped_record(id("queue-01"), &phone);
    let current = policy();
    let tightened = QueuePolicy {
        attempt_limit: ads_contracts::RecordQueueTaskV2AttemptLimit::new(1).unwrap(),
        admission_limit: NonZeroUsize::new(10).unwrap(),
        window_seconds: NonZeroU64::new(7200).unwrap(),
        window_admissions: NonZeroUsize::new(1).unwrap(),
        manual_window_admissions: NonZeroUsize::new(1).unwrap(),
        bug_rule_window_admissions: NonZeroUsize::new(1).unwrap(),
        clock_rewind_seconds: 0,
        ..current.clone()
    };
    let change = |next: &QueuePolicy| {
        change_queue_policy(&queue, Some(&phone), Some(&current), next, 5, 5).map(|_| ())
    };
    assert_eq!(change(&current), Ok(()), "an equal policy loosens nothing");
    assert_eq!(change(&tightened), Ok(()));
    let mixed = QueuePolicy {
        manual_window_admissions: NonZeroUsize::new(11).unwrap(),
        ..tightened.clone()
    };
    assert_eq!(
        change(&mixed),
        Err(QueueRefusal::RemotePolicyLoosens(
            PolicyLimit::ManualWindowAdmissions
        ))
    );
    let raised = QueuePolicy {
        host_confirm_seconds: NonZeroU64::new(61).unwrap(),
        ..tightened
    };
    assert_eq!(
        change(&raised),
        Err(QueueRefusal::RemotePolicyLoosens(
            PolicyLimit::HostConfirmSeconds
        ))
    );
}

/// Without a recorded policy there is nothing to compare with, so only a local channel sets one.
#[test]
fn remote_policy_change_needs_the_policy_in_force() {
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let queue = stopped_record(id("queue-01"), &phone);
    let lowered = moved(PolicyLimit::AttemptLimit, false);
    assert_eq!(
        change_queue_policy(&queue, Some(&phone), None, &lowered, 5, 5),
        Err(QueueRefusal::RemotePolicyUnknown)
    );
    let owner = device("device-01", "owner-01", Tray);
    assert!(change_queue_policy(&queue, Some(&owner), None, &lowered, 5, 5).is_ok());
}

/// A remote device may stop the queue but not enable it again, nor re-anchor its clock.
#[test]
fn remote_device_stops_but_neither_resumes_nor_reanchors() {
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let local = device("device-01", "owner-01", LocalUi);
    let queue = stopped_record(id("queue-01"), &phone);
    let (enabled, _, _) = change_queue_state(&queue, Some(&local), Enabled).unwrap();
    let (stopped, event, _) = change_queue_state(&enabled, Some(&phone), Stopped).unwrap();
    assert_eq!(stopped.state, Stopped);
    assert!(matches!(event, QueueStateEvent::Stopped(_)));
    assert_eq!(
        change_queue_state(&stopped, Some(&phone), Enabled).err(),
        Some(QueueRefusal::RemoteEnable)
    );

    let now = ts("2030-01-02T03:04:05Z");
    assert_eq!(
        reanchor_admission_clock(&queue, Some(&phone), &now, 5, 5),
        Err(QueueRefusal::RemoteReanchor)
    );
    for via in [LocalUi, Tray] {
        let owner = device("device-01", "owner-01", via);
        let anchor = reanchor_admission_clock(&queue, Some(&owner), &now, 5, 5).unwrap();
        assert_eq!(anchor.via(), via);
    }
    assert_eq!(
        owner_anchor("2030-01-02T03:04:05Z", 5).event_data().via,
        EventQueueClockReanchoredV1DataVia::Tray
    );
}

/// The log keeps the same rule: a remote tightening replays, a remote loosening, a remote
/// change without a recorded policy and a remote re-anchoring refuse the queue.
#[test]
fn replay_applies_the_remote_rule_to_the_log() {
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let lowered = moved(PolicyLimit::AttemptLimit, false);
    let tightened = Stream::new()
        .policy_changed(&policy())
        .policy_changed_by(&phone, Some(&policy()), &lowered)
        .admit("task-01", 1)
        .numbered();
    let replayed = replay_with_policy(&typed(tightened), None).unwrap();
    assert_eq!(replayed.policy, Some(lowered.clone()));

    let raised = moved(PolicyLimit::AttemptLimit, true);
    let mut loosened = Stream::new()
        .policy_changed(&policy())
        .policy_changed(&raised)
        .admit("task-01", 3)
        .numbered();
    loosened[2]["actor"]["id"] = "phone-01".into();
    loosened[2]["data"]["via"] = "remote_device".into();
    assert_eq!(
        replay_with_policy(&typed(loosened.clone()), None),
        Err(ReplayRefusal::RemoteChange(
            QueueRefusal::RemotePolicyLoosens(PolicyLimit::AttemptLimit)
        ))
    );
    loosened[2]["data"]["via"] = "tray".into();
    assert_eq!(
        replay_with_policy(&typed(loosened), None).unwrap().policy,
        Some(raised),
        "the same raise from a local channel replays"
    );

    let mut legacy = Stream::new().policy_changed(&lowered).numbered();
    legacy[1]["actor"]["id"] = "phone-01".into();
    legacy[1]["data"]["via"] = "remote_device".into();
    assert_eq!(
        replay_with_policy(&typed(legacy), None),
        Err(ReplayRefusal::RemoteChange(
            QueueRefusal::RemotePolicyUnknown
        ))
    );

    let reanchored = |actor: &str, via: &str| {
        Stream::new()
            .policy_changed(&policy())
            .push(
                "clock_reanchored",
                ("device", actor),
                serde_json::json!({ "queue_id": "queue-01", "owner_id": "owner-01", "via": via }),
            )
            .admit("task-01", 1)
            .numbered()
    };
    assert_eq!(
        replay_with_policy(&typed(reanchored("phone-01", "remote_device")), None),
        Err(ReplayRefusal::RemoteChange(QueueRefusal::RemoteReanchor))
    );
    let local = replay_with_policy(&typed(reanchored("device-01", "local_ui")), None).unwrap();
    assert_eq!(local.anchor.map(|anchor| anchor.via()), Some(LocalUi));
}

/// A smaller clock skew moves an anchored admission to the anchor and out of the window, so a
/// remote device never changes it: the live decision and the replay keep the refusal in force.
#[test]
fn a_remote_device_never_shrinks_the_clock_skew() {
    use AdmissionRefusal::WindowFull;
    let in_force = QueuePolicy {
        window_seconds: NonZeroU64::new(60).unwrap(),
        manual_window_admissions: NonZeroUsize::new(1).unwrap(),
        clock_skew_seconds: 5,
        ..policy()
    };
    let no_skew = QueuePolicy {
        clock_skew_seconds: 0,
        ..in_force.clone()
    };
    // Seconds after 03:00:00: an admission at 100 covered by an anchor at 0, a request at 96.
    let at = |second: u64| format!("2030-01-02T03:{:02}:{:02}Z", second / 60, second % 60);
    let covered = manual_at("task-01", &at(100), 3);
    let anchor = owner_anchor(&at(0), 3);
    let candidate = manual_at("task-02", &at(96), 5);
    let history = std::slice::from_ref(&covered);
    assert_eq!(
        admit_anchored(&candidate, history, &in_force, &anchor),
        Err(WindowFull)
    );
    assert_eq!(
        admit_anchored(&candidate, history, &no_skew, &anchor),
        Ok(()),
        "the smaller skew admits what the policy in force refuses"
    );
    let phone = device("phone-01", "owner-01", RemoteDevice);
    let queue = stopped_record(id("queue-01"), &phone);
    assert_eq!(
        change_queue_policy(&queue, Some(&phone), Some(&in_force), &no_skew, 5, 5),
        Err(QueueRefusal::RemotePolicyLoosens(
            PolicyLimit::ClockSkewSeconds
        ))
    );

    // The same history in the log, with the skew changed by `change` (actor, via) before the
    // request.
    let log = |change: Option<(&str, &str)>| {
        let mut stream = Stream::new()
            .policy_changed(&in_force)
            .admit("task-01", 1)
            .push(
                "clock_reanchored",
                OWNER_DEVICE,
                serde_json::to_value(anchor.event_data()).unwrap(),
            );
        if change.is_some() {
            stream = stream.policy_changed(&no_skew);
        }
        let mut values = stream.admit("task-02", 1).numbered();
        for (index, second) in [(0, 0), (1, 0), (2, 100), (3, 0)] {
            values[index]["ts"] = at(second).into();
        }
        let request = values.len() - 1;
        values[request]["ts"] = at(96).into();
        if let Some((actor, via)) = change {
            values[4]["ts"] = at(50).into();
            values[4]["actor"]["id"] = actor.into();
            values[4]["data"]["via"] = via.into();
        }
        typed(values)
    };
    assert_eq!(
        replay_with_policy(&log(None), None).err(),
        Some(ReplayRefusal::Admission(WindowFull))
    );
    assert!(
        replay_with_policy(&log(Some(("device-01", "local_ui"))), None).is_ok(),
        "the owner may still change it locally"
    );
    assert_eq!(
        replay_with_policy(&log(Some(("phone-01", "remote_device"))), None).err(),
        Some(ReplayRefusal::RemoteChange(
            QueueRefusal::RemotePolicyLoosens(PolicyLimit::ClockSkewSeconds)
        ))
    );
}

#[test]
fn queue_policy_validates_configured_limits() {
    let policy: QueuePolicy = toml::from_str(DEFAULT_POLICY).unwrap();
    assert_eq!(policy.attempt_limit.get(), 2);
    assert_eq!(policy.admission_limit.get(), 1000);
    assert_eq!(policy.window_seconds.get(), 3600);
    assert_eq!(policy.window_admissions.get(), 10);
    assert_eq!(policy.manual_window_admissions.get(), 10);
    assert_eq!(policy.bug_rule_window_admissions.get(), 3);
    assert_eq!(policy.clock_skew_seconds, 5);
    assert_eq!(policy.clock_rewind_seconds, 300);
    assert_eq!(policy.host_confirm_seconds.get(), 60);
    assert_eq!(policy.task_list_limit.get(), 100);
    for (key, value) in [
        ("attempt_limit", "0"),
        ("attempt_limit", "11"),
        ("admission_limit", "0"),
        ("window_seconds", "0"),
        ("window_admissions", "0"),
        ("manual_window_admissions", "0"),
        ("bug_rule_window_admissions", "0"),
        ("clock_skew_seconds", "-1"),
        ("clock_rewind_seconds", "-1"),
        ("host_confirm_seconds", "0"),
        ("task_list_limit", "0"),
        ("task_list_limit", "1001"),
    ] {
        let prefix = format!("{key} =");
        let settings: String = DEFAULT_POLICY
            .lines()
            .map(|line| {
                if line.starts_with(&prefix) {
                    format!("{key} = {value}\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        assert!(settings.contains(&format!("{key} = {value}\n")), "{key}");
        assert!(toml::from_str::<QueuePolicy>(&settings).is_err(), "{key}");
    }
}

#[test]
fn an_older_policy_file_loads_with_the_bundled_window_limits() {
    let older: QueuePolicy = toml::from_str("attempt_limit = 3\nadmission_limit = 50\n").unwrap();
    let bundled = policy();
    assert_eq!(older.attempt_limit.get(), 3);
    assert_eq!(older.admission_limit.get(), 50);
    assert_eq!(older.window_seconds, bundled.window_seconds);
    assert_eq!(older.window_admissions, bundled.window_admissions);
    assert_eq!(
        older.manual_window_admissions,
        bundled.manual_window_admissions
    );
    assert_eq!(
        older.bug_rule_window_admissions,
        bundled.bug_rule_window_admissions
    );
    assert_eq!(older.clock_skew_seconds, bundled.clock_skew_seconds);
    assert_eq!(older.clock_rewind_seconds, bundled.clock_rewind_seconds);
    assert_eq!(older.host_confirm_seconds, bundled.host_confirm_seconds);
    assert!(toml::from_str::<QueuePolicy>("attempt_limit = 3\n").is_err());
}
