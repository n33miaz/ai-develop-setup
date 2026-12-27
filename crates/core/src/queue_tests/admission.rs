use super::*;

#[test]
fn task_admission_uses_the_origin_after_a_retry_or_restart() {
    use AdmissionRefusal::{AdmissionLimit, AttemptCeiling, OriginRepeated, TaskIdUsed};
    let base = creation();
    let mut alternate = serde_json::to_value(&base).unwrap();
    alternate["data"]["task_id"] = "task-02".into();
    let duplicate = serde_json::from_value(alternate.clone()).unwrap();
    alternate["data"]["origin"]["request_id"] = "request-02".into();
    let independent = serde_json::from_value(alternate.clone()).unwrap();
    alternate["data"]["queue_id"] = "queue-02".into();
    alternate["stream"] = "queue/queue-02".into();
    alternate["data"]["task_id"] = "task-03".into();
    let different_queue = serde_json::from_value(alternate.clone()).unwrap();
    alternate["data"]["task_id"] = "task-01".into();
    let same_id_other_queue = serde_json::from_value(alternate.clone()).unwrap();
    alternate["data"]["task_id"] = "task-04".into();
    alternate["data"]["attempt_limit"] = 3.into();
    let above_ceiling = serde_json::from_value(alternate).unwrap();
    let limited = |admission: usize| QueuePolicy {
        admission_limit: std::num::NonZeroUsize::new(admission).unwrap(),
        ..policy()
    };
    for (candidate, admission, expected) in [
        (&base, 2, Err(TaskIdUsed)),
        (&duplicate, 2, Err(OriginRepeated)),
        (&independent, 2, Ok(())),
        (&independent, 1, Err(AdmissionLimit)),
        (&different_queue, 1, Ok(())),
        (&same_id_other_queue, 2, Err(TaskIdUsed)),
        (&above_ceiling, 2, Err(AttemptCeiling)),
    ] {
        assert_eq!(
            admit_as_owner(candidate, [&base], &limited(admission), &base.ts, None),
            expected
        );
    }
    assert_eq!(admit_as_owner(&base, [], &policy(), &base.ts, None), Ok(()));
}

#[test]
fn admission_limits_each_bug_rule_and_the_automatic_origins_within_the_window() {
    let history = [
        admitted(
            "task-01",
            rule("rule-01", "target-01"),
            "2030-01-02T03:00:00Z",
        ),
        admitted(
            "task-02",
            rule("rule-01", "target-02"),
            "2030-01-02T03:30:00Z",
        ),
    ];
    let same_rule = admitted(
        "task-03",
        rule("rule-01", "target-03"),
        "2030-01-02T03:59:59Z",
    );
    let other_rule = admitted(
        "task-03",
        rule("rule-02", "target-03"),
        "2030-01-02T03:59:59Z",
    );
    let later = admitted(
        "task-03",
        rule("rule-01", "target-03"),
        "2030-01-02T04:00:00Z",
    );
    assert_eq!(
        admit_now(&same_rule, &history),
        Err(AdmissionRefusal::BugRuleWindowFull)
    );
    assert_eq!(admit_now(&other_rule, &history), Ok(()));
    assert_eq!(admit_now(&later, &history), Ok(()), "the window clears");

    let full = [
        admitted("task-01", issue(1), "2030-01-02T03:00:00Z"),
        admitted(
            "task-02",
            rule("rule-01", "target-01"),
            "2030-01-02T03:10:00Z",
        ),
        admitted(
            "task-03",
            rule("rule-02", "target-01"),
            "2030-01-02T03:20:00Z",
        ),
    ];
    let next = admitted("task-04", issue(4), "2030-01-02T03:59:59Z");
    let after = admitted("task-04", issue(4), "2030-01-02T04:00:00Z");
    let next_day = admitted("task-04", issue(4), "2030-01-03T03:20:00Z");
    assert_eq!(admit_now(&next, &full), Err(AdmissionRefusal::WindowFull));
    assert_eq!(admit_now(&after, &full), Ok(()));
    assert_eq!(admit_now(&next_day, &full), Ok(()));
}

#[test]
fn automatic_origins_never_use_up_the_manual_window() {
    let rules_full = [
        admitted(
            "task-01",
            rule("rule-01", "target-01"),
            "2030-01-02T03:00:00Z",
        ),
        admitted(
            "task-02",
            rule("rule-02", "target-01"),
            "2030-01-02T03:01:00Z",
        ),
        admitted(
            "task-03",
            rule("rule-03", "target-01"),
            "2030-01-02T03:02:00Z",
        ),
    ];
    let request = admitted("task-04", manual("request-04"), "2030-01-02T03:03:00Z");
    assert_eq!(admit_now(&request, &rules_full), Ok(()));
    let manual_full = [
        admitted("task-01", manual("request-01"), "2030-01-02T03:00:00Z"),
        admitted("task-02", manual("request-02"), "2030-01-02T03:01:00Z"),
    ];
    let third = admitted("task-03", manual("request-03"), "2030-01-02T03:02:00Z");
    let automatic = admitted("task-03", issue(3), "2030-01-02T03:02:00Z");
    assert_eq!(
        admit_now(&third, &manual_full),
        Err(AdmissionRefusal::WindowFull)
    );
    assert_eq!(admit_now(&automatic, &manual_full), Ok(()));
}

#[test]
fn a_manual_request_needs_a_device_of_the_queue_owner() {
    let request = admitted("task-01", manual("request-01"), "2030-01-02T03:00:00Z");
    let by = |kind: &str, actor: &str| {
        let mut value = serde_json::to_value(&request).unwrap();
        value["actor"] = serde_json::json!({ "kind": kind, "id": actor });
        serde_json::from_value::<EventQueueTaskCreatedV1>(value).unwrap()
    };
    let policy = policy();
    let owner = id("owner-01");
    let check = |candidate: &EventQueueTaskCreatedV1, author: Option<&AuthenticatedDevice>| {
        let context = AdmissionContext {
            policy: &policy,
            now: &candidate.ts,
            queue_owner: &owner,
            author,
            anchor: None,
        };
        can_admit_task(candidate, [], &context)
    };
    let owner_device = device("device-01", "owner-01", LocalUi);
    let other_owner = device("device-02", "owner-02", LocalUi);
    let other_device = device("phone-01", "owner-01", RemoteDevice);
    let refused = Err(AdmissionRefusal::ManualNotOwnerDevice);
    assert_eq!(check(&request, Some(&owner_device)), Ok(()));
    assert_eq!(check(&request, None), refused);
    assert_eq!(check(&request, Some(&other_owner)), refused);
    assert_eq!(check(&request, Some(&other_device)), refused, "actor id");
    for (kind, actor) in [("daemon", "device-01"), ("agent", "device-01")] {
        assert_eq!(check(&by(kind, actor), Some(&owner_device)), refused);
    }
    let from_issue = admitted("task-01", issue(1), "2030-01-02T03:00:00Z");
    assert_eq!(check(&from_issue, None), Ok(()));
}

#[test]
fn admission_refuses_a_stamp_ahead_of_the_core_clock_or_behind_the_log() {
    use AdmissionRefusal::{AheadOfClock, BehindLastAdmission};
    let history = [
        admitted("task-01", issue(1), "2030-01-02T03:00:00Z"),
        admitted("task-02", issue(2), "2030-01-02T03:10:00Z"),
        admitted("task-03", issue(3), "2030-01-02T03:20:00Z"),
    ];
    // A stamp a day ahead would leave the whole history out of the window.
    let ahead = admitted("task-04", issue(4), "2030-01-03T03:20:00Z");
    let clock = ts("2030-01-02T03:30:00Z");
    let admit = |candidate: &EventQueueTaskCreatedV1, policy: &QueuePolicy| {
        admit_as_owner(candidate, &history, policy, &clock, None)
    };
    assert_eq!(admit(&ahead, &windowed()), Err(AheadOfClock));
    let within_skew = admitted("task-04", issue(4), "2030-01-02T03:30:05Z");
    let past_skew = admitted("task-04", issue(4), "2030-01-02T03:30:06Z");
    let policy = QueuePolicy {
        window_admissions: NonZeroUsize::new(4).unwrap(),
        ..windowed()
    };
    assert_eq!(admit(&within_skew, &policy), Ok(()));
    assert_eq!(admit(&past_skew, &policy), Err(AheadOfClock));
    let within_rewind = admitted("task-04", issue(4), "2030-01-02T03:15:00Z");
    let past_rewind = admitted("task-04", issue(4), "2030-01-02T03:14:59Z");
    assert_eq!(admit(&within_rewind, &policy), Ok(()));
    assert_eq!(admit(&past_rewind, &policy), Err(BehindLastAdmission));
    let same_instant = admitted("task-04", issue(4), "2030-01-02T03:20:00Z");
    assert_eq!(admit(&same_instant, &policy), Ok(()));
    let no_rewind = QueuePolicy {
        clock_rewind_seconds: 0,
        ..policy
    };
    let behind = admitted("task-04", issue(4), "2030-01-02T03:19:59Z");
    assert_eq!(admit(&behind, &no_rewind), Err(BehindLastAdmission));
    // Within the rewind, a later prior still fills the window of the candidate.
    let full = QueuePolicy {
        window_admissions: NonZeroUsize::new(3).unwrap(),
        ..no_rewind
    };
    let rewound = QueuePolicy {
        clock_rewind_seconds: 300,
        ..full
    };
    assert_eq!(
        admit(&within_rewind, &rewound),
        Err(AdmissionRefusal::WindowFull)
    );
}

#[test]
fn the_longest_window_never_clears() {
    let policy = QueuePolicy {
        window_seconds: NonZeroU64::new(u64::MAX).unwrap(),
        window_admissions: NonZeroUsize::new(1).unwrap(),
        ..policy()
    };
    let history = [admitted("task-01", issue(1), "1970-01-01T00:00:00Z")];
    let candidate = admitted("task-02", issue(2), "9999-12-31T23:59:59Z");
    assert_eq!(
        admit_as_owner(&candidate, &history, &policy, &candidate.ts, None),
        Err(AdmissionRefusal::WindowFull)
    );
    assert_eq!(
        admit_as_owner(&candidate, [], &policy, &candidate.ts, None),
        Ok(())
    );
}

#[test]
fn epoch_seconds_follow_the_calendar() {
    for (text, seconds) in [
        ("1970-01-01T00:00:00Z", 0),
        ("2000-03-01T00:00:00Z", 951_868_800),
        ("2030-01-02T03:04:05.5Z", 1_893_553_445),
        ("2024-02-29T23:59:60Z", 1_709_251_200),
    ] {
        assert_eq!(epoch_seconds(ts(text).as_str()), Some(seconds), "{text}");
    }
}
