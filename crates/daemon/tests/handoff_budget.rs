use ads_core::handoff::{DEFAULT_POLICY as HANDOFF_POLICY, HandoffPolicy};
use ads_core::handoff_budget::{
    Action, DEFAULT_POLICY as BUDGET_POLICY, HandoffBudget, Notified, Observation, PlanError,
};
use ads_daemon::handoff_budget::BudgetWatch;

fn policies() -> (HandoffBudget, HandoffPolicy) {
    (
        HandoffBudget::from_toml(BUDGET_POLICY).unwrap(),
        HandoffPolicy::from_toml(HANDOFF_POLICY).unwrap(),
    )
}

#[test]
fn warning_is_emitted_once_until_switch() {
    let (budget, handoff) = policies();
    let mut watch = BudgetWatch::new("interactive");
    assert_eq!(
        watch
            .observe(
                &budget,
                &handoff,
                Observation {
                    context_tokens: Some(200_000),
                    transcript_bytes: None
                }
            )
            .unwrap()
            .action,
        Action::Warn
    );
    assert_eq!(
        watch
            .observe(
                &budget,
                &handoff,
                Observation {
                    context_tokens: Some(210_000),
                    transcript_bytes: None
                }
            )
            .unwrap()
            .action,
        Action::Silent
    );
}

#[test]
fn switch_and_repeat_follow_growth_from_minimum_context() {
    let (budget, handoff) = policies();
    let mut watch = BudgetWatch::new("interactive");
    assert_eq!(
        watch
            .observe(
                &budget,
                &handoff,
                Observation {
                    context_tokens: Some(250_000),
                    transcript_bytes: None
                }
            )
            .unwrap()
            .action,
        Action::Switch
    );
    assert_eq!(
        watch
            .observe(
                &budget,
                &handoff,
                Observation {
                    context_tokens: Some(240_000),
                    transcript_bytes: None
                }
            )
            .unwrap()
            .action,
        Action::Silent
    );
    assert_eq!(
        watch.notified(),
        Notified::Switch {
            at_tokens: Some(240_000)
        }
    );
    assert_eq!(
        watch
            .observe(
                &budget,
                &handoff,
                Observation {
                    context_tokens: Some(265_000),
                    transcript_bytes: None
                }
            )
            .unwrap()
            .action,
        Action::Switch
    );

    let mut transcript_watch = BudgetWatch::new("interactive");
    assert_eq!(
        transcript_watch
            .observe(
                &budget,
                &handoff,
                Observation {
                    context_tokens: Some(100_000),
                    transcript_bytes: Some(15_000_000)
                }
            )
            .unwrap()
            .action,
        Action::Switch
    );
}

#[test]
fn disabled_handoffs_stay_silent_and_preserve_state() {
    let (budget, _) = policies();
    let off = HandoffPolicy::from_toml("mode = \"off\"\ncontext_threshold_pct = 80").unwrap();
    let mut watch = BudgetWatch::new("interactive");
    watch
        .observe(
            &budget,
            &HandoffPolicy::from_toml(HANDOFF_POLICY).unwrap(),
            Observation {
                context_tokens: Some(200_000),
                transcript_bytes: None,
            },
        )
        .unwrap();
    let before = watch.notified();
    assert_eq!(
        watch
            .observe(
                &budget,
                &off,
                Observation {
                    context_tokens: Some(300_000),
                    transcript_bytes: Some(20_000_000)
                }
            )
            .unwrap()
            .action,
        Action::Silent
    );
    assert_eq!(watch.notified(), before);
}

#[test]
fn unknown_role_does_not_change_state() {
    let (budget, handoff) = policies();
    let mut watch = BudgetWatch::new("missing");
    assert!(matches!(
        watch.observe(
            &budget,
            &handoff,
            Observation {
                context_tokens: Some(300_000),
                transcript_bytes: None
            }
        ),
        Err(PlanError::UnknownRole(_))
    ));
    assert_eq!(watch.notified(), Notified::Nothing);
}

#[test]
fn observe_status_extracts_tokens_from_json() {
    let (budget, handoff) = policies();
    let mut watch = BudgetWatch::new("interactive");
    let status = br#"{"context_window":{"current_usage":{"input_tokens":199999,"cache_creation_input_tokens":1},"context_window_size":200000}}"#;
    assert_eq!(
        watch
            .observe_status(&budget, &handoff, status, None)
            .unwrap()
            .action,
        Action::Warn
    );
}
