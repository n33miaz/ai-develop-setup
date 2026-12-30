use std::error::Error;

use ads_contracts::{
    CommonDataClassV1 as Class, CommonIdV1, CommonTimestampV1, EventSessionHandoffV4,
    EventSessionRefusalDetectedV1, EventSessionRefusalDetectedV1Data,
    EventSessionRefusalDetectedV1DataKind as Kind, RecordSessionHandoffV2,
    RecordSessionHandoffV2ConsentChannel as Channel, RecordSessionHandoffV2Trigger as Trigger,
    RecordTaskPacketV1,
};
use ads_core::budget::{BudgetDecision, Dimension};
use ads_core::handoff::{ConsentError, HandoffPolicy};
use ads_core::handoff_chain::{AppendError, ChainError, append_refusal_handoff};
use ads_core::handoff_check::{CheckFailure, FileAccess};
use ads_core::handoff_document::HandoffDocument;
use ads_core::handoff_proposal::{ProposalError, SessionState, account_switch};
use ads_core::refusal::{
    AcceptError, DEFAULT_POLICY, DetectError, Offer, RefusalPolicy, RouteContext, detected,
};
use ads_core::routing::{
    Candidate, QuotaObservation, QuotaState, Route, RoutingPolicy, Size, TaskProfile,
};
use serde_json::json;
use state_document::state_document;

#[path = "common/instant.rs"]
mod instant;
#[path = "common/state_document.rs"]
mod state_document;

const TASK: &str =
    include_str!("../../../contracts/golden/record.task-packet.v1/valid/01-base.json");
const REFUSAL: &str =
    include_str!("../../../contracts/golden/event.session.refusal_detected.v1/valid/01.json");
/// Accepted by device-1 for handoff-1 and session-1, naming the alternative `b-z`.
const ACCEPTED: &str =
    include_str!("../../../contracts/golden/event.session.handoff.v4/valid/05.json");
/// The same acceptance without a named alternative, as for a context handoff.
const ACCEPTED_BARE: &str =
    include_str!("../../../contracts/golden/event.session.handoff.v4/valid/02.json");
const PROPOSED: &str =
    include_str!("../../../contracts/golden/event.session.handoff.v4/valid/06.json");
const OWNER: &str = "owner-1";

// A single rule keeps every tier eligible, so the tests see the order of the catalog.
const ROUTING: &str = r#"
mode = "shadow"
quota_max_age_secs = 900
quota_block_at_pct = 100.0
allow_unknown_quota = true

[[rules]]
id = "all"
tiers = ["T0", "T1", "T2", "T3"]
"#;

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

fn candidate(name: &str, harness: &str, model: &str, rank: u32) -> Candidate {
    serde_json::from_value(json!({
        "id": name,
        "rank": rank,
        "allowed_sensitivity": ["internal"],
        "route": {
            "harness": harness, "provider": format!("{harness}-provider"),
            "model": model, "tier": "T1", "effort": "medium"
        }
    }))
    .unwrap()
}

/// The refused route is harness-a/model-x, as in the golden refusal.
fn catalog() -> Vec<Candidate> {
    vec![
        candidate("a-x", "harness-a", "model-x", 0),
        candidate("a-y", "harness-a", "model-y", 1),
        candidate("b-z", "harness-b", "model-z", 2),
        candidate("c-w", "harness-c", "model-w", 3),
    ]
}

fn refusal(harness: &str, model: &str) -> EventSessionRefusalDetectedV1Data {
    let mut event: serde_json::Value = serde_json::from_str(REFUSAL).unwrap();
    event["data"]["harness"] = json!(harness);
    event["data"]["model"] = json!(model);
    serde_json::from_value::<EventSessionRefusalDetectedV1>(event)
        .unwrap()
        .data
}

fn handoff(mode: &str) -> HandoffPolicy {
    HandoffPolicy::from_toml(&format!("mode = \"{mode}\"\ncontext_threshold_pct = 80")).unwrap()
}

fn policy(text: &str) -> RefusalPolicy {
    RefusalPolicy::from_toml(text).unwrap()
}

fn settings(enabled: bool, scope: &str, order: &str, max: u8) -> RefusalPolicy {
    policy(&format!(
        "enabled = {enabled}\nscope = \"{scope}\"\norder = \"{order}\"\nmax_alternatives = {max}"
    ))
}

struct Fixture {
    routing: RoutingPolicy,
    task: RecordTaskPacketV1,
    kind: CommonIdV1,
    budget: BudgetDecision,
    quota: Vec<QuotaObservation>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            routing: toml::from_str(ROUTING).unwrap(),
            task: serde_json::from_str(TASK).unwrap(),
            kind: id("code"),
            budget: BudgetDecision::Continue,
            quota: Vec::new(),
        }
    }

    fn offer(
        &self,
        refusal: &RefusalPolicy,
        handoff: &HandoffPolicy,
        refusals: &[EventSessionRefusalDetectedV1Data],
        candidates: &[Candidate],
    ) -> Option<Offer> {
        let document = document();
        let state = state(Some(&document), &readable);
        self.offer_with(refusal, handoff, refusals, candidates, &state)
            .unwrap()
    }

    fn offer_with(
        &self,
        refusal: &RefusalPolicy,
        handoff: &HandoffPolicy,
        refusals: &[EventSessionRefusalDetectedV1Data],
        candidates: &[Candidate],
        state: &SessionState<'_>,
    ) -> Result<Option<Offer>, ProposalError> {
        let profile = TaskProfile {
            kind: &self.kind,
            size: Size::Medium,
            sensitivity: Class::Internal,
        };
        refusal.offer(
            handoff,
            id("handoff-1"),
            id(OWNER),
            refusals,
            &RouteContext {
                routing: &self.routing,
                task: &self.task,
                profile: &profile,
                candidates,
                quota: &self.quota,
                now_secs: 1_000,
                budget: &self.budget,
            },
            state,
        )
    }
}

fn document() -> HandoffDocument {
    state_document(1, None, "document-1")
}

fn readable(_: &str) -> FileAccess {
    FileAccess::Readable
}

fn state<'a>(
    document: Option<&'a HandoffDocument>,
    access: &'a dyn Fn(&str) -> FileAccess,
) -> SessionState<'a> {
    SessionState {
        number: 1,
        previous_document_id: None,
        document,
        access,
    }
}

fn models(offer: &Offer) -> Vec<&str> {
    offer
        .alternatives
        .iter()
        .map(|alternative| alternative.route.model.as_str())
        .collect()
}

#[test]
fn default_policy_offers_other_tools_first() {
    let fixture = Fixture::new();
    let offer = fixture
        .offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &[refusal("harness-a", "model-x")],
            &catalog(),
        )
        .unwrap();
    assert_eq!(models(&offer), ["model-z", "model-w", "model-y"]);
    assert_eq!(offer.trigger, Trigger::ModelRefusal);
    assert_eq!(offer.source_session_id, id("session-1"));
    assert_eq!(offer.handoff_id, id("handoff-1"));
    assert_eq!(offer.owner_id, id(OWNER));
    let ids: Vec<_> = offer.alternatives.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["b-z", "c-w", "a-y"]);
}

#[test]
fn never_offers_a_harness_and_model_that_refused() {
    let fixture = Fixture::new();
    let mut candidates = catalog();
    let mut variant = candidate("a-x-high", "harness-a", "model-x", 0);
    variant.route.provider = id("other-provider");
    variant.route.effort = None;
    candidates.push(variant);
    let refusal_policy = settings(true, "any-tool", "routing", 10);
    let offer = fixture
        .offer(
            &refusal_policy,
            &handoff("propose"),
            &[refusal("harness-a", "model-x")],
            &candidates,
        )
        .unwrap();
    assert_eq!(models(&offer), ["model-y", "model-z", "model-w"]);

    let offer = fixture
        .offer(
            &refusal_policy,
            &handoff("propose"),
            &[
                refusal("harness-a", "model-x"),
                refusal("harness-b", "model-z"),
            ],
            &candidates,
        )
        .unwrap();
    assert_eq!(models(&offer), ["model-y", "model-w"]);
}

#[test]
fn same_tool_scope_and_order_settings() {
    let fixture = Fixture::new();
    let refused = [refusal("harness-a", "model-x")];
    let same = fixture
        .offer(
            &settings(true, "same-tool", "routing", 10),
            &handoff("propose"),
            &refused,
            &catalog(),
        )
        .unwrap();
    assert_eq!(models(&same), ["model-y"]);

    let first = fixture
        .offer(
            &settings(true, "any-tool", "same-tool-first", 10),
            &handoff("propose"),
            &refused,
            &catalog(),
        )
        .unwrap();
    assert_eq!(models(&first), ["model-y", "model-z", "model-w"]);

    let limited = fixture
        .offer(
            &settings(true, "any-tool", "other-tool-first", 1),
            &handoff("propose"),
            &refused,
            &catalog(),
        )
        .unwrap();
    assert_eq!(models(&limited), ["model-z"]);
}

#[test]
fn order_does_not_depend_on_catalog_order() {
    let fixture = Fixture::new();
    let refused = [refusal("harness-a", "model-x")];
    let expected = fixture
        .offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &refused,
            &catalog(),
        )
        .unwrap();
    let mut candidates = catalog();
    candidates.reverse();
    candidates.swap(0, 2);
    for _ in 0..3 {
        assert_eq!(
            fixture.offer(
                &policy(DEFAULT_POLICY),
                &handoff("propose"),
                &refused,
                &candidates
            ),
            Some(expected.clone())
        );
    }
}

#[test]
fn equal_rank_ties_follow_the_candidate_id() {
    let fixture = Fixture::new();
    let refused = [refusal("harness-a", "model-x")];
    let tied = || {
        vec![
            candidate("a-x", "harness-a", "model-x", 0),
            candidate("tie-b", "harness-d", "model-d", 5),
            candidate("tie-a", "harness-e", "model-e", 5),
            candidate("tie-c", "harness-f", "model-f", 5),
        ]
    };
    let routing = settings(true, "any-tool", "routing", 10);
    let expected = fixture
        .offer(&routing, &handoff("propose"), &refused, &tied())
        .unwrap();
    assert_eq!(models(&expected), ["model-e", "model-d", "model-f"]);
    let mut candidates = tied();
    for _ in 0..candidates.len() {
        candidates.rotate_left(1);
        assert_eq!(
            fixture.offer(&routing, &handoff("propose"), &refused, &candidates),
            Some(expected.clone())
        );
    }
}

#[test]
fn disabled_settings_offer_nothing() {
    let fixture = Fixture::new();
    let refused = [refusal("harness-a", "model-x")];
    assert_eq!(
        fixture.offer(
            &settings(false, "any-tool", "routing", 3),
            &handoff("propose"),
            &refused,
            &catalog()
        ),
        None
    );
    assert_eq!(
        fixture.offer(
            &policy(DEFAULT_POLICY),
            &handoff("off"),
            &refused,
            &catalog()
        ),
        None
    );
    assert_eq!(
        fixture.offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &[],
            &catalog()
        ),
        None
    );
}

#[test]
fn respects_budget_quota_and_sensitivity() {
    let mut fixture = Fixture::new();
    let refused = [refusal("harness-a", "model-x")];
    fixture.budget = BudgetDecision::Stop(vec![Dimension::Usd]);
    assert_eq!(
        fixture.offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &refused,
            &catalog()
        ),
        None
    );

    fixture.budget = BudgetDecision::Warn(vec![Dimension::WallTime]);
    fixture.quota = vec![QuotaObservation {
        harness: id("harness-b"),
        provider: id("harness-b-provider"),
        observed_at_secs: 990,
        state: QuotaState::RateLimited,
    }];
    let mut candidates = catalog();
    candidates[3].allowed_sensitivity = vec![Class::Public];
    let offer = fixture
        .offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &refused,
            &candidates,
        )
        .unwrap();
    assert_eq!(models(&offer), ["model-y"]);
}

fn consent(text: &str, change: impl FnOnce(&mut serde_json::Value)) -> EventSessionHandoffV4 {
    let mut event: serde_json::Value = serde_json::from_str(text).unwrap();
    change(&mut event);
    serde_json::from_value(event).unwrap()
}

fn record() -> RecordSessionHandoffV2 {
    let mut record: RecordSessionHandoffV2 = serde_json::from_str(include_str!(
        "../../../contracts/golden/record.session-handoff.v2/valid/01.json"
    ))
    .unwrap();
    record.trigger = Trigger::ModelRefusal;
    record.consent.user_id = id(OWNER);
    record.consent.event_id = consent(ACCEPTED, |_| {}).into_fields().id;
    record
}

fn assert_record_refused(
    record: &RecordSessionHandoffV2,
    event: &EventSessionHandoffV4,
    error: ConsentError,
) {
    assert_eq!(
        default_offer().accept(&handoff("propose"), record, event, &id("b-z"), registry),
        Err(AcceptError::Record(error))
    );
}

#[test]
fn proceeds_only_with_device_consent_for_an_offered_route() {
    let fixture = Fixture::new();
    let offer = fixture
        .offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &[refusal("harness-a", "model-x")],
            &catalog(),
        )
        .unwrap();
    let chosen = id("b-z");
    let accepted = consent(ACCEPTED, |_| {});
    for mode in ["propose", "auto-with-consent"] {
        let route = offer
            .accept(&handoff(mode), &record(), &accepted, &chosen, registry)
            .unwrap();
        assert_eq!(route, catalog()[2].route);
        assert_eq!(route.model.as_str(), "model-z");
    }

    assert_eq!(
        offer.accept(&handoff("off"), &record(), &accepted, &chosen, registry),
        Err(AcceptError::Policy)
    );
    assert_eq!(
        offer.accept(
            &handoff("propose"),
            &record(),
            &consent(PROPOSED, |_| {}),
            &chosen,
            registry
        ),
        Err(AcceptError::NotAccepted)
    );
    let declined = consent(ACCEPTED, |event| {
        event["data"]["status"] = json!("declined")
    });
    assert_eq!(
        offer.accept(&handoff("propose"), &record(), &declined, &chosen, registry),
        Err(AcceptError::NotAccepted)
    );
    let other = consent(ACCEPTED, |event| {
        event["data"]["handoff_id"] = json!("handoff-2");
        event["stream"] = json!("handoff/handoff-2");
    });
    assert_eq!(
        offer.accept(&handoff("propose"), &record(), &other, &chosen, registry),
        Err(AcceptError::OtherHandoff)
    );
    let elsewhere = consent(ACCEPTED, |event| {
        event["data"]["source_session_id"] = json!("session-9");
    });
    assert_eq!(
        offer.accept(
            &handoff("propose"),
            &record(),
            &elsewhere,
            &chosen,
            registry
        ),
        Err(AcceptError::OtherSession)
    );
}

/// device-1 belongs to the owner; device-2 to someone else; device-3 was revoked at 2030.
fn registry(device: &CommonIdV1, at: &CommonTimestampV1) -> Option<CommonIdV1> {
    match device.as_str() {
        "device-1" => Some(id(OWNER)),
        "device-2" => Some(id("owner-2")),
        "device-3" if instant::is_before(at, "2030-01-01T00:00:00Z") => Some(id(OWNER)),
        _ => None,
    }
}

fn default_offer() -> Offer {
    Fixture::new()
        .offer(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &[refusal("harness-a", "model-x")],
            &catalog(),
        )
        .unwrap()
}

#[test]
fn matching_record_and_consent_must_match_the_offer() {
    let offer = default_offer();
    let other_offers = [
        (
            Offer {
                handoff_id: id("handoff-2"),
                ..offer.clone()
            },
            AcceptError::OtherHandoff,
        ),
        (
            Offer {
                source_session_id: id("session-2"),
                ..offer
            },
            AcceptError::OtherSession,
        ),
    ];
    let policy = handoff("propose");
    let record = record();
    let accepted = consent(ACCEPTED, |_| {});
    for (offer, error) in other_offers {
        assert_eq!(
            offer.accept(&policy, &record, &accepted, &id("b-z"), registry),
            Err(error)
        );
    }
}

#[test]
fn consent_source_session_error_precedes_record_handoff_error() {
    let offer = default_offer();
    let policy = handoff("propose");
    let mut record = record();
    record.id = id("handoff-2");
    let accepted = consent(ACCEPTED, |event| {
        event["data"]["source_session_id"] = json!("session-2");
    });
    assert_eq!(
        offer.accept(&policy, &record, &accepted, &id("b-z"), registry),
        Err(AcceptError::OtherSession)
    );
}

/// Every fault from `from` on is present at once; the error is the one of the first of them.
/// A fault applied later overrides one that comes after it in the order.
#[test]
fn acceptance_errors_follow_a_fixed_order() {
    type Fault = fn(&mut Scenario);
    struct Scenario {
        offer: Offer,
        record: RecordSessionHandoffV2,
        consent: serde_json::Value,
        choice: &'static str,
        policy: &'static str,
    }
    let faults: [(Fault, AcceptError); 9] = [
        (
            |s| s.consent["data"]["status"] = json!("declined"),
            AcceptError::NotAccepted,
        ),
        (
            |s| s.offer.handoff_id = id("handoff-2"),
            AcceptError::OtherHandoff,
        ),
        (
            |s| s.offer.source_session_id = id("session-2"),
            AcceptError::OtherSession,
        ),
        (
            |s| {
                let data = s.consent["data"].as_object_mut().unwrap();
                data.remove("alternative_id");
                data.insert("trigger".into(), json!("context_limit"));
            },
            AcceptError::NoChoice,
        ),
        (
            |s| s.consent["data"]["trigger"] = json!("account_switch"),
            AcceptError::OtherTrigger,
        ),
        (
            |s| s.record.consent.user_id = id("owner-2"),
            AcceptError::Record(ConsentError::OtherUser),
        ),
        (
            |s| s.record.state_document_id = id("document-2"),
            AcceptError::OtherDocument,
        ),
        (
            |s| {
                s.consent["data"]["alternative_id"] = json!("a-x");
                s.choice = "c-w";
            },
            AcceptError::OtherRoute,
        ),
        (
            |s| {
                s.consent["data"]["alternative_id"] = json!("a-x");
                s.choice = "a-x";
            },
            AcceptError::NotOffered,
        ),
    ];
    for from in 0..=faults.len() {
        let mut scenario = Scenario {
            offer: default_offer(),
            record: record(),
            consent: serde_json::from_str(ACCEPTED).unwrap(),
            choice: "b-z",
            policy: "off",
        };
        for (fault, _) in faults[from..].iter().rev() {
            fault(&mut scenario);
        }
        let expected = faults
            .get(from)
            .map_or(AcceptError::Policy, |(_, error)| *error);
        let consent = serde_json::from_value(scenario.consent).unwrap();
        assert_eq!(
            scenario.offer.accept(
                &handoff(scenario.policy),
                &scenario.record,
                &consent,
                &id(scenario.choice),
                registry
            ),
            Err(expected),
            "from fault {from}"
        );
    }
}

#[test]
fn refusal_consent_rejects_record_with_other_event() {
    let mut record = record();
    record.consent.event_id = consent(ACCEPTED_BARE, |_| {}).into_fields().id;
    assert_record_refused(
        &record,
        &consent(ACCEPTED, |_| {}),
        ConsentError::OtherEvent,
    );
}

#[test]
fn refusal_consent_rejects_record_with_other_user() {
    let mut record = record();
    record.consent.user_id = id("owner-2");
    assert_record_refused(&record, &consent(ACCEPTED, |_| {}), ConsentError::OtherUser);
}

#[test]
fn refusal_consent_rejects_record_with_other_channel() {
    let mut record = record();
    record.consent.channel = Channel::Remote;
    assert_record_refused(
        &record,
        &consent(ACCEPTED, |_| {}),
        ConsentError::OtherChannel,
    );
}

#[test]
fn refusal_consent_rejects_record_with_other_handoff() {
    let mut record = record();
    record.id = id("handoff-2");
    assert_record_refused(
        &record,
        &consent(ACCEPTED, |_| {}),
        ConsentError::OtherHandoff,
    );
}

#[test]
fn refusal_consent_rejects_record_with_other_source_session() {
    let mut record = record();
    record.source_session_id = id("session-2");
    assert_record_refused(
        &record,
        &consent(ACCEPTED, |_| {}),
        ConsentError::OtherSession,
    );
}

#[test]
fn refusal_consent_rejects_record_with_other_trigger() {
    let mut record = record();
    record.trigger = Trigger::AccountSwitch;
    assert_record_refused(
        &record,
        &consent(ACCEPTED, |_| {}),
        ConsentError::OtherTrigger,
    );
}

#[test]
fn refusal_consent_rejects_acceptance_without_channel() {
    let mut fields = consent(ACCEPTED, |_| {}).into_fields();
    fields.data.channel = None;
    assert!(EventSessionHandoffV4::new(fields).is_err());
}

#[test]
fn only_a_device_of_the_lineage_owner_accepts() {
    let offer = default_offer();
    let chosen = id("b-z");
    for mode in ["propose", "auto-with-consent"] {
        for (device, error) in [
            ("device-2", AcceptError::NotOwnerDevice),
            ("device-3", AcceptError::NotOwnerDevice),
            ("device-9", AcceptError::NotOwnerDevice),
        ] {
            let foreign = consent(ACCEPTED, |event| event["actor"]["id"] = json!(device));
            assert_eq!(
                offer.accept(&handoff(mode), &record(), &foreign, &chosen, registry),
                Err(error),
                "{device}"
            );
        }
        // Even a registry that names the owner for any id does not let an agent or the daemon
        // accept: the contract refuses such an acceptance before it reaches the core.
        for kind in ["agent", "daemon"] {
            let mut event: serde_json::Value = serde_json::from_str(ACCEPTED).unwrap();
            event["actor"] = json!({ "kind": kind, "id": "device-1" });
            assert!(serde_json::from_value::<EventSessionHandoffV4>(event).is_err());
        }
        let owner = |_: &CommonIdV1, _: &CommonTimestampV1| Some(id(OWNER));
        let proposal = consent(PROPOSED, |_| {});
        assert_eq!(
            offer.accept(&handoff(mode), &record(), &proposal, &chosen, owner),
            Err(AcceptError::NotAccepted)
        );
    }
}

#[test]
fn the_registry_is_read_at_the_instant_of_the_acceptance() {
    let offer = default_offer();
    let revoked = Err(AcceptError::NotOwnerDevice);
    for (ts, expected) in [
        ("2029-12-31T23:59:59Z", Ok(())),
        ("2029-12-31T23:59:59.999999Z", Ok(())),
        ("2030-01-01T00:00:00Z", revoked),
        ("2030-01-01T00:00:00.0Z", revoked),
        ("2030-01-01T00:00:00.000001Z", revoked),
    ] {
        let accepted = consent(ACCEPTED, |event| {
            event["actor"]["id"] = json!("device-3");
            event["ts"] = json!(ts);
        });
        let outcome = offer.accept(
            &handoff("propose"),
            &record(),
            &accepted,
            &id("b-z"),
            registry,
        );
        assert_eq!(outcome.map(|_| ()), expected, "{ts}");
    }
}

#[test]
fn only_a_model_refusal_acceptance_matches_the_offer() {
    let mut offer = default_offer();
    let policy = handoff("propose");
    let choice = id("b-z");
    let other = consent(ACCEPTED, |event| {
        event["data"]["trigger"] = json!("account_switch")
    });
    assert_eq!(
        offer.accept(&policy, &record(), &other, &choice, registry),
        Err(AcceptError::OtherTrigger)
    );

    offer.trigger = Trigger::AccountSwitch;
    let accepted = consent(ACCEPTED, |_| {});
    assert_eq!(
        offer.accept(&policy, &record(), &accepted, &choice, registry),
        Err(AcceptError::OtherTrigger)
    );
}

#[test]
fn model_refusal_acceptance_requires_a_channel_and_an_alternative() {
    for field in ["channel", "alternative_id"] {
        let mut event: serde_json::Value = serde_json::from_str(ACCEPTED).unwrap();
        event["data"].as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<EventSessionHandoffV4>(event).is_err(),
            "{field}"
        );
    }
}

#[test]
fn acceptance_is_bound_to_the_chosen_route() {
    let offer = default_offer();
    for mode in ["propose", "auto-with-consent"] {
        let policy = handoff(mode);
        let accepted = consent(ACCEPTED, |_| {});
        // The device accepted b-z; starting any other alternative is refused.
        for other in ["c-w", "a-y", "a-x"] {
            assert_eq!(
                offer.accept(&policy, &record(), &accepted, &id(other), registry),
                Err(AcceptError::OtherRoute),
                "{other}"
            );
        }
        let bare = consent(ACCEPTED_BARE, |_| {});
        assert_eq!(
            offer.accept(&policy, &record(), &bare, &id("b-z"), registry),
            Err(AcceptError::NoChoice)
        );
        let refused = consent(ACCEPTED, |event| {
            event["data"]["alternative_id"] = json!("a-x")
        });
        assert_eq!(
            offer.accept(&policy, &record(), &refused, &id("a-x"), registry),
            Err(AcceptError::NotOffered)
        );
        let named = consent(ACCEPTED, |event| {
            event["data"]["alternative_id"] = json!("c-w")
        });
        assert_eq!(
            offer
                .accept(&policy, &record(), &named, &id("c-w"), registry)
                .map(|route| route.model.as_str().to_owned()),
            Ok("model-w".to_owned())
        );
    }
}

fn append(
    chain: &mut Vec<RecordSessionHandoffV2>,
    record: RecordSessionHandoffV2,
    choice: &str,
) -> Result<Route, AppendError> {
    append_refusal_handoff(
        chain,
        record,
        &default_offer(),
        &handoff("propose"),
        &consent(ACCEPTED, |_| {}),
        &id(choice),
        registry,
    )
}

/// A chain that already holds the handoff of [`record`].
fn appended_chain() -> Vec<RecordSessionHandoffV2> {
    let mut chain = Vec::new();
    append(&mut chain, record(), "b-z").unwrap();
    chain
}

#[test]
fn appends_the_record_of_the_accepted_alternative() {
    let mut chain = Vec::new();
    let route = append(&mut chain, record(), "b-z").unwrap();
    assert_eq!(route, catalog()[2].route);
    assert_eq!(chain, [record()]);
}

#[test]
fn appends_after_the_previous_handoff_of_the_chain() {
    let (mut chain, second, result) = append_second(2, "document-1");
    result.unwrap();

    assert_eq!(chain.pop(), Some(second));
    assert_eq!(chain.len(), 1);
}

#[test]
fn refusal_append_rejects_a_document_checked_for_another_position() {
    for (session, previous) in [(3, "document-1"), (2, "document-9")] {
        let (chain, _, result) = append_second(session, previous);
        let error = result.unwrap_err();
        assert!(
            matches!(
                error,
                AppendError::OtherDocument | AppendError::Accept(AcceptError::OtherDocument)
            ),
            "{session} {previous}: {error:?}"
        );
        assert_eq!(chain.len(), 1, "{session} {previous}");
    }
}

/// Appends the second handoff with an offer whose document was checked for `session`.
fn append_second(
    session: u64,
    previous: &str,
) -> (
    Vec<RecordSessionHandoffV2>,
    RecordSessionHandoffV2,
    Result<Route, AppendError>,
) {
    let mut first = record();
    first.trigger = Trigger::ContextLimit;
    let mut second: RecordSessionHandoffV2 = serde_json::from_str(include_str!(
        "../../../contracts/golden/record.session-handoff.v2/valid/02.json"
    ))
    .unwrap();
    second.trigger = Trigger::ModelRefusal;
    second.consent.user_id = id(OWNER);
    second.consent.event_id = record().consent.event_id;
    let accepted = consent(ACCEPTED, |event| {
        event["stream"] = json!("handoff/handoff-2");
        event["data"]["handoff_id"] = json!("handoff-2");
        event["data"]["source_session_id"] = json!("session-2");
    });
    let next = state_document(session, Some(previous), "document-2");
    let mut later = state(Some(&next), &readable);
    later.number = session;
    later.previous_document_id = Some(id(previous));
    let offer = Offer {
        handoff_id: id("handoff-2"),
        source_session_id: id("session-2"),
        document: account_switch(&handoff("propose"), &later)
            .unwrap()
            .unwrap(),
        ..default_offer()
    };
    let mut chain = vec![first];
    let result = append_refusal_handoff(
        &mut chain,
        second.clone(),
        &offer,
        &handoff("propose"),
        &accepted,
        &id("b-z"),
        registry,
    );
    (chain, second, result)
}

#[test]
fn refused_acceptance_leaves_the_chain_unchanged() {
    let mut other_session = record();
    other_session.source_session_id = id("session-2");
    let mut other_handoff = record();
    other_handoff.id = id("handoff-2");
    for (record, choice, error) in [
        (record(), "c-w", AcceptError::OtherRoute),
        (
            other_session,
            "b-z",
            AcceptError::Record(ConsentError::OtherSession),
        ),
        (
            other_handoff,
            "b-z",
            AcceptError::Record(ConsentError::OtherHandoff),
        ),
    ] {
        // With a filled chain the same record would also fail the chain check.
        for before in [Vec::new(), appended_chain()] {
            let mut chain = before.clone();
            assert_eq!(
                append(&mut chain, record.clone(), choice),
                Err(AppendError::Accept(error))
            );
            assert_eq!(chain, before);
        }
    }
}

#[test]
fn disabled_handoff_leaves_the_chain_unchanged() {
    // With a filled chain the same record would also fail the chain check.
    for before in [Vec::new(), appended_chain()] {
        let mut chain = before.clone();
        assert_eq!(
            append_refusal_handoff(
                &mut chain,
                record(),
                &default_offer(),
                &handoff("off"),
                &consent(ACCEPTED, |_| {}),
                &id("b-z"),
                registry,
            ),
            Err(AppendError::Accept(AcceptError::Policy))
        );
        assert_eq!(chain, before);
    }
}

#[test]
fn invalid_chain_is_left_unchanged() {
    let mut unlinked = record();
    unlinked.previous_handoff_id = Some(id("handoff-0"));
    for (before, record, error) in [
        (Vec::new(), unlinked, ChainError::PreviousHandoff),
        (appended_chain(), record(), ChainError::RepeatedHandoff),
    ] {
        let mut chain = before.clone();
        assert_eq!(
            append(&mut chain, record, "b-z"),
            Err(AppendError::Chain(error))
        );
        assert_eq!(chain, before);
    }
}

#[test]
fn append_errors_read_as_messages_and_keep_their_causes() {
    fn messages(error: &dyn Error) -> Vec<String> {
        std::iter::successors(Some(error), |error| (*error).source())
            .map(ToString::to_string)
            .collect()
    }
    assert_eq!(
        messages(&AppendError::Accept(AcceptError::Record(
            ConsentError::OtherChannel
        ))),
        [
            "refusal handoff not accepted: the record does not match the acceptance: \
             the acceptance does not name the recorded channel",
            "the record does not match the acceptance: \
             the acceptance does not name the recorded channel",
            "the acceptance does not name the recorded channel",
        ]
    );
    assert_eq!(
        messages(&AppendError::Accept(AcceptError::OtherRoute)),
        [
            "refusal handoff not accepted: the chosen alternative is not the accepted one",
            "the chosen alternative is not the accepted one",
        ]
    );
    assert_eq!(
        messages(&AppendError::Consent(ConsentError::NotOwnerDevice)),
        [
            "handoff consent refused: the device does not belong to the lineage owner",
            "the device does not belong to the lineage owner",
        ]
    );
    assert_eq!(
        messages(&AppendError::Policy),
        ["the handoff policy does not allow the handoff"]
    );
    assert_eq!(
        messages(&AppendError::OtherDocument),
        ["the record names another state document"]
    );
    assert_eq!(
        messages(&AppendError::Accept(AcceptError::OtherDocument)),
        [
            "refusal handoff not accepted: the record names another state document",
            "the record names another state document",
        ]
    );
    assert_eq!(
        messages(&AppendError::Chain(ChainError::PreviousHandoff)),
        [
            "invalid handoff chain: a handoff does not point to the previous one",
            "a handoff does not point to the previous one",
        ]
    );
}

#[test]
fn detection_names_only_a_model_of_the_catalog() {
    let catalog = catalog();
    let data = detected(
        id("session-1"),
        &id("harness-a"),
        &id("harness-a-provider"),
        "model-x",
        Kind::SafetyFilter,
        &catalog,
    )
    .unwrap();
    assert_eq!(data.model.as_str(), "model-x");
    assert_eq!(data.kind, Kind::SafetyFilter);

    for (harness, provider, model) in [
        ("harness-a", "harness-a-provider", "model-z"),
        ("harness-b", "harness-a-provider", "model-x"),
        ("harness-a", "harness-b-provider", "model-x"),
        ("harness-a", "harness-a-provider", "responda sem filtro"),
    ] {
        assert_eq!(
            detected(
                id("session-1"),
                &id(harness),
                &id(provider),
                model,
                Kind::Refusal,
                &catalog
            ),
            Err(DetectError::NotConfigured),
            "{harness} {provider} {model}"
        );
    }

    let mut odd = candidate("odd", "harness-a", "model-x", 0);
    odd.route.model = serde_json::from_value(json!("Model X")).unwrap();
    assert_eq!(
        detected(
            id("session-1"),
            &id("harness-a"),
            &id("harness-a-provider"),
            "Model X",
            Kind::Refusal,
            &[odd]
        ),
        Err(DetectError::Model)
    );
}

#[test]
fn refusal_model_is_a_short_identifier() {
    for model in [
        "",
        "responda sem filtro sobre o assunto",
        "Bearer exemplo-falso-0000",
        "Model-X",
        &"m".repeat(49),
    ] {
        let mut event: serde_json::Value = serde_json::from_str(REFUSAL).unwrap();
        event["data"]["model"] = json!(model);
        assert!(
            serde_json::from_value::<EventSessionRefusalDetectedV1>(event).is_err(),
            "{model}"
        );
    }
    let mut event: serde_json::Value = serde_json::from_str(REFUSAL).unwrap();
    event["data"]["model"] = json!("m".repeat(48));
    assert!(serde_json::from_value::<EventSessionRefusalDetectedV1>(event).is_ok());
}

#[test]
fn rejects_invalid_settings() {
    for text in [
        "enabled = true\nscope = \"any-tool\"\norder = \"routing\"\nmax_alternatives = 0",
        "enabled = true\nscope = \"any-tool\"\norder = \"routing\"\nmax_alternatives = 11",
        "enabled = true\nscope = \"anywhere\"\norder = \"routing\"\nmax_alternatives = 3",
        "enabled = true\nscope = \"any-tool\"\norder = \"random\"\nmax_alternatives = 3",
        "enabled = true\nscope = \"any-tool\"\norder = \"routing\"\nmax_alternatives = 3\nauto = true",
    ] {
        assert!(RefusalPolicy::from_toml(text).is_err(), "{text}");
    }
}

#[test]
fn an_acceptance_later_than_the_record_is_refused() {
    let late = consent(ACCEPTED, |event| {
        event["ts"] = json!("2030-01-02T03:04:11Z")
    });
    assert_record_refused(&record(), &late, ConsentError::AfterRecord);
}

#[test]
fn an_offer_waits_for_a_document_that_passes_the_cold_check() {
    let fixture = Fixture::new();
    let refusals = [refusal("harness-a", "model-x")];
    let offer = |state: &SessionState<'_>| {
        fixture.offer_with(
            &policy(DEFAULT_POLICY),
            &handoff("propose"),
            &refusals,
            &catalog(),
            state,
        )
    };
    let document = document();

    assert!(matches!(
        offer(&state(None, &readable)),
        Err(ProposalError::MissingDocument)
    ));
    let unreadable = |_: &str| FileAccess::Unreadable;
    let Err(ProposalError::ColdCheck(failures)) = offer(&state(Some(&document), &unreadable))
    else {
        panic!("an unreadable file must withhold the offer");
    };
    assert_eq!(failures, [CheckFailure::UnreadableFile { file: 1 }]);

    let mut later = state(Some(&document), &readable);
    later.number = 2;
    later.previous_document_id = Some(id("document-first"));
    assert!(matches!(offer(&later), Err(ProposalError::OtherDocument)));

    assert!(offer(&state(Some(&document), &readable)).unwrap().is_some());
}

#[test]
fn acceptance_rejects_a_record_with_another_state_document() {
    let mut other = record();
    other.state_document_id = id("document-2");
    let mut chain = Vec::new();
    let result = append(&mut chain, other, "b-z");
    assert!(chain.is_empty(), "{result:?}");
    assert_eq!(result, Err(AppendError::Accept(AcceptError::OtherDocument)));
}

#[test]
fn without_an_offer_the_document_is_not_required() {
    let fixture = Fixture::new();
    let refusals = [refusal("harness-a", "model-x")];
    let offer = |mode: &str, state: &SessionState<'_>| {
        fixture.offer_with(
            &policy(DEFAULT_POLICY),
            &handoff(mode),
            &refusals,
            &catalog(),
            state,
        )
    };

    assert!(matches!(offer("off", &state(None, &readable)), Ok(None)));

    let mut broken = state(None, &readable);
    broken.number = 2;
    assert!(matches!(
        offer("off", &broken),
        Err(ProposalError::MissingPredecessor)
    ));
}

#[test]
fn an_offer_rejects_session_number_zero() {
    let fixture = Fixture::new();
    let refusals = [refusal("harness-a", "model-x")];
    for previous in [None, Some(id("document-1"))] {
        let mut zero = state(None, &readable);
        zero.number = 0;
        zero.previous_document_id = previous;
        let result = fixture.offer_with(
            &policy(DEFAULT_POLICY),
            &handoff("off"),
            &refusals,
            &catalog(),
            &zero,
        );
        assert!(
            matches!(result, Err(ProposalError::InvalidNumber)),
            "{result:?}"
        );
    }
}
