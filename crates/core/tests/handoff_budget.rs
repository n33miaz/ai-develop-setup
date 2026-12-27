use ads_core::handoff::{self, HandoffPolicy};
use ads_core::handoff_budget::{
    Action, DEFAULT_POLICY, HandoffBudget, Notified, Observation, PlanError, PolicyError,
};

fn budget() -> HandoffBudget {
    HandoffBudget::from_toml(DEFAULT_POLICY).unwrap()
}

fn handoff_on() -> HandoffPolicy {
    HandoffPolicy::from_toml(handoff::DEFAULT_POLICY).unwrap()
}

fn tokens(value: u64) -> Observation {
    Observation {
        context_tokens: Some(value),
        transcript_bytes: None,
    }
}

fn step(role: &str, observation: Observation, notified: Notified) -> (Action, Notified) {
    let plan = budget()
        .plan(&handoff_on(), role, observation, notified)
        .unwrap();
    (plan.action, plan.notified)
}

#[test]
fn default_policy_matches_the_documented_budgets() {
    let budget = budget();
    let interactive = budget.role("interactive").unwrap();
    assert_eq!(interactive.warn_tokens(), 200_000);
    assert_eq!(interactive.switch_tokens(), Some(250_000));
    assert_eq!(interactive.switch_transcript_bytes(), Some(15_000_000));
    let headless = budget.role("headless").unwrap();
    assert_eq!(headless.warn_tokens(), 150_000);
    assert_eq!(headless.switch_tokens(), Some(200_000));
    let short = budget.role("short").unwrap();
    assert_eq!(short.switch_tokens(), None);
    assert_eq!(short.switch_transcript_bytes(), None);
}

#[test]
fn stays_silent_below_the_warning() {
    assert_eq!(
        step("interactive", tokens(199_999), Notified::Nothing),
        (Action::Silent, Notified::Nothing)
    );
}

#[test]
fn warns_once_at_the_warning_point() {
    assert_eq!(
        step("interactive", tokens(200_000), Notified::Nothing),
        (Action::Warn, Notified::Warning)
    );
    assert_eq!(
        step("interactive", tokens(240_000), Notified::Warning),
        (Action::Silent, Notified::Warning)
    );
}

#[test]
fn asks_to_switch_at_the_switch_point() {
    assert_eq!(
        step("interactive", tokens(250_000), Notified::Warning),
        (
            Action::Switch,
            Notified::Switch {
                at_tokens: Some(250_000)
            }
        )
    );
}

#[test]
fn a_jump_past_both_points_asks_to_switch_without_warning_first() {
    assert_eq!(
        step("headless", tokens(260_000), Notified::Nothing).0,
        Action::Switch
    );
}

#[test]
fn repeats_the_switch_request_after_each_step_of_growth() {
    let asked = Notified::Switch {
        at_tokens: Some(250_000),
    };
    assert_eq!(
        step("interactive", tokens(274_999), asked),
        (Action::Silent, asked)
    );
    assert_eq!(
        step("interactive", tokens(275_000), asked),
        (
            Action::Switch,
            Notified::Switch {
                at_tokens: Some(275_000)
            }
        )
    );
}

fn asked_at(at_tokens: u64) -> Notified {
    Notified::Switch {
        at_tokens: Some(at_tokens),
    }
}

fn past_transcript_limit(context_tokens: Option<u64>) -> Observation {
    Observation {
        context_tokens,
        transcript_bytes: Some(20_000_000),
    }
}

#[test]
fn a_shrinking_context_lowers_the_base_but_keeps_the_stage() {
    assert_eq!(
        step("interactive", tokens(90_000), asked_at(250_000)),
        (Action::Silent, asked_at(90_000))
    );
    assert_eq!(
        step("interactive", tokens(210_000), Notified::Warning),
        (Action::Silent, Notified::Warning)
    );
}

#[test]
fn asks_to_switch_again_in_each_cycle_after_a_compaction() {
    let mut notified = asked_at(275_000);
    for _ in 0..2 {
        let (action, compacted) =
            step("interactive", past_transcript_limit(Some(80_000)), notified);
        assert_eq!((action, compacted), (Action::Silent, asked_at(80_000)));
        let (action, grown) = step(
            "interactive",
            past_transcript_limit(Some(279_000)),
            compacted,
        );
        assert_eq!((action, grown), (Action::Switch, asked_at(279_000)));
        notified = grown;
    }
}

#[test]
fn a_small_drop_stays_silent_until_the_growth_is_reached() {
    let (action, dropped) = step("interactive", tokens(270_000), asked_at(275_000));
    assert_eq!((action, dropped), (Action::Silent, asked_at(270_000)));
    assert_eq!(
        step("interactive", tokens(294_999), dropped),
        (Action::Silent, asked_at(270_000))
    );
    assert_eq!(
        step("interactive", tokens(295_000), dropped),
        (Action::Switch, asked_at(295_000))
    );
}

#[test]
fn a_base_at_the_maximum_stays_silent_without_growth() {
    assert_eq!(
        step("interactive", tokens(u64::MAX), asked_at(u64::MAX)),
        (Action::Silent, asked_at(u64::MAX))
    );
}

#[test]
fn an_unmeasured_context_keeps_the_base() {
    for observation in [Observation::default(), past_transcript_limit(None)] {
        assert_eq!(
            step("interactive", observation, asked_at(275_000)),
            (Action::Silent, asked_at(275_000))
        );
    }
}

#[test]
fn transcript_size_asks_to_switch_without_token_measurement() {
    let observation = Observation {
        context_tokens: None,
        transcript_bytes: Some(15_000_000),
    };
    assert_eq!(
        step("interactive", observation, Notified::Nothing),
        (Action::Switch, Notified::Switch { at_tokens: None })
    );
    assert_eq!(
        step(
            "interactive",
            observation,
            Notified::Switch { at_tokens: None }
        )
        .0,
        Action::Silent
    );
    let measured = Observation {
        context_tokens: Some(120_000),
        transcript_bytes: Some(15_000_001),
    };
    assert_eq!(
        step(
            "interactive",
            measured,
            Notified::Switch { at_tokens: None }
        ),
        (
            Action::Switch,
            Notified::Switch {
                at_tokens: Some(120_000)
            }
        )
    );
}

#[test]
fn transcript_size_counts_only_for_roles_that_set_it() {
    let observation = Observation {
        context_tokens: Some(10),
        transcript_bytes: Some(u64::MAX),
    };
    assert_eq!(
        step("headless", observation, Notified::Nothing).0,
        Action::Silent
    );
}

#[test]
fn short_roles_only_get_the_warning() {
    assert_eq!(
        step("short", tokens(150_000), Notified::Nothing).0,
        Action::Warn
    );
    assert_eq!(
        step("short", tokens(5_000_000), Notified::Warning).0,
        Action::Silent
    );
}

#[test]
fn no_measurement_stays_silent() {
    assert_eq!(
        step("interactive", Observation::default(), Notified::Nothing),
        (Action::Silent, Notified::Nothing)
    );
}

#[test]
fn reports_tokens_left_before_the_switch_point() {
    let budget = budget();
    let handoff = handoff_on();
    let plan = budget
        .plan(&handoff, "interactive", tokens(231_000), Notified::Warning)
        .unwrap();
    assert_eq!(plan.tokens_to_switch, Some(19_000));
    let past = budget
        .plan(&handoff, "interactive", tokens(300_000), Notified::Warning)
        .unwrap();
    assert_eq!(past.tokens_to_switch, Some(0));
    let short = budget
        .plan(&handoff, "short", tokens(1), Notified::Nothing)
        .unwrap();
    assert_eq!(short.tokens_to_switch, None);
}

#[test]
fn handoffs_off_silence_every_notice() {
    let off = HandoffPolicy::from_toml(
        &handoff::DEFAULT_POLICY.replace("mode = \"propose\"", "mode = \"off\""),
    )
    .unwrap();
    let plan = budget()
        .plan(&off, "interactive", tokens(400_000), Notified::Warning)
        .unwrap();
    assert_eq!(plan.action, Action::Silent);
    assert_eq!(plan.notified, Notified::Warning);
    let plan = budget()
        .plan(&off, "interactive", tokens(80_000), asked_at(275_000))
        .unwrap();
    assert_eq!(plan.notified, asked_at(275_000));
}

#[test]
fn unknown_role_is_refused() {
    let error = budget()
        .plan(&handoff_on(), "reviewer", tokens(1), Notified::Nothing)
        .unwrap_err();
    assert_eq!(error, PlanError::UnknownRole("reviewer".to_owned()));
}

fn parse(text: &str) -> Result<HandoffBudget, PolicyError> {
    HandoffBudget::from_toml(text)
}

#[test]
fn rejects_invalid_policies() {
    let role = |body: &str| format!("repeat_every_tokens = 25000\n[roles.main]\n{body}\n");
    assert_eq!(
        parse("repeat_every_tokens = 25000\n[roles]\n").unwrap_err(),
        PolicyError::NoRoles
    );
    assert_eq!(
        parse("repeat_every_tokens = 999\n[roles.main]\nwarn_tokens = 1\n").unwrap_err(),
        PolicyError::Repeat(999)
    );
    assert_eq!(
        parse("repeat_every_tokens = 1000001\n[roles.main]\nwarn_tokens = 1\n").unwrap_err(),
        PolicyError::Repeat(1_000_001)
    );
    assert!(matches!(
        parse(&role("warn_tokens = 0")).unwrap_err(),
        PolicyError::Warn { value: 0, .. }
    ));
    assert!(matches!(
        parse(&role("warn_tokens = 10000001")).unwrap_err(),
        PolicyError::Warn { .. }
    ));
    assert!(matches!(
        parse(&role("warn_tokens = 100\nswitch_tokens = 100")).unwrap_err(),
        PolicyError::Switch { value: 100, .. }
    ));
    assert!(matches!(
        parse(&role("warn_tokens = 100\nswitch_tokens = 10000001")).unwrap_err(),
        PolicyError::Switch { .. }
    ));
    assert!(matches!(
        parse(&role("warn_tokens = 100\nswitch_transcript_bytes = 0")).unwrap_err(),
        PolicyError::TranscriptBytes { .. }
    ));
    assert!(matches!(
        parse(&role("warn_tokens = 100\nextra = 1")).unwrap_err(),
        PolicyError::Parse(_)
    ));
    assert!(matches!(
        parse("repeat_every_tokens = 25000\nother = 1\n[roles.main]\nwarn_tokens = 1\n")
            .unwrap_err(),
        PolicyError::Parse(_)
    ));
}

#[test]
fn rejects_invalid_role_names() {
    for name in ["Main", "-main", "main-", "ma_in", "\"\""] {
        let text = format!("repeat_every_tokens = 25000\n[roles.{name}]\nwarn_tokens = 1\n");
        assert!(
            matches!(parse(&text).unwrap_err(), PolicyError::RoleName(_)),
            "{name}"
        );
    }
    let long = "a".repeat(65);
    let text = format!("repeat_every_tokens = 25000\n[roles.{long}]\nwarn_tokens = 1\n");
    assert!(matches!(
        parse(&text).unwrap_err(),
        PolicyError::RoleName(_)
    ));
    let max = "a".repeat(64);
    let text = format!("repeat_every_tokens = 25000\n[roles.{max}]\nwarn_tokens = 1\n");
    assert!(parse(&text).is_ok());
}
