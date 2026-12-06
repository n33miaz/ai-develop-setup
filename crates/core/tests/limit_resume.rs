use ads_contracts::CommonIdV1;
use ads_core::limit_resume::{
    Account, Attempt, Cut, DEFAULT_POLICY, GiveUp, LimitResumePolicy, Plan, Start, Window,
};
use ads_core::tool_launch::SwitchMode;

const NOW: u64 = 1_000_000;
const MARGIN: u64 = 60;
const NOTICE: &str = "You've hit your session limit · resets 3pm (UTC)";

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text.to_owned()).unwrap()
}

fn policy() -> LimitResumePolicy {
    LimitResumePolicy::from_toml(DEFAULT_POLICY).unwrap()
}

fn with(key: &str, value: &str) -> LimitResumePolicy {
    let text = DEFAULT_POLICY
        .lines()
        .map(|line| {
            if line.starts_with(&format!("{key} =")) {
                format!("{key} = {value}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    LimitResumePolicy::from_toml(&text).unwrap()
}

fn rejects(key: &str, value: &str) {
    let text = DEFAULT_POLICY.replace(
        &DEFAULT_POLICY
            .lines()
            .find(|line| line.starts_with(&format!("{key} =")))
            .unwrap()
            .to_owned(),
        &format!("{key} = {value}"),
    );
    assert!(
        LimitResumePolicy::from_toml(&text).is_err(),
        "{key} = {value} must be rejected"
    );
}

fn cut<'a>(account: &'a CommonIdV1, resets_at: Option<u64>) -> Cut<'a> {
    Cut {
        account,
        resets_at_secs: resets_at,
        attempts: 0,
        context_tokens: Some(10_000),
    }
}

fn account(alias: &str, window: Window) -> Account {
    Account {
        alias: id(alias),
        window,
    }
}

fn run(alias: &str, at: u64, start: Start) -> Plan {
    Plan::Run(Attempt {
        account: id(alias),
        not_before_secs: at,
        start,
    })
}

fn propose(alias: &str, at: u64) -> Plan {
    Plan::Propose(Attempt {
        account: id(alias),
        not_before_secs: at,
        start: Start::Restart,
    })
}

#[test]
fn default_policy_loads() {
    policy();
}

#[test]
fn short_output_with_the_notice_is_a_cut() {
    let policy = policy();
    assert!(policy.is_cut_by_limit(NOTICE));
    assert!(policy.is_cut_by_limit(&format!("\n  {NOTICE}\n")));
    assert!(policy.is_cut_by_limit("You've hit your weekly limit"));
    assert!(policy.is_cut_by_limit("Reading the tests.\nYou've hit your limit · resets 9am"));
}

#[test]
fn notice_match_ignores_case_and_typographic_apostrophe() {
    let policy = policy();
    assert!(policy.is_cut_by_limit("you\u{2019}ve HIT YOUR usage LIMIT"));
}

#[test]
fn output_without_the_notice_is_not_a_cut() {
    let policy = policy();
    assert!(!policy.is_cut_by_limit(""));
    assert!(!policy.is_cut_by_limit("   \n"));
    assert!(!policy.is_cut_by_limit("Done. All tests pass."));
    assert!(!policy.is_cut_by_limit("You've hit your target"));
    assert!(!policy.is_cut_by_limit("limit You've hit your"));
}

#[test]
fn a_quote_inside_a_line_is_not_a_cut() {
    assert!(!policy().is_cut_by_limit("The log says \"You've hit your session limit\" at 14:02."));
}

#[test]
fn a_long_report_quoting_the_notice_is_not_a_cut() {
    let report = format!(
        "## Summary\n\n{}\n{NOTICE}\n",
        "Sessions that ended early were counted per day.\n".repeat(20)
    );
    assert!(!policy().is_cut_by_limit(&report));
}

#[test]
fn output_length_cap_is_inclusive() {
    let policy = with("max_output_chars", "100");
    let padded = |len: usize| format!("{NOTICE}{}", "x".repeat(len - NOTICE.chars().count()));
    assert!(policy.is_cut_by_limit(&padded(100)));
    assert!(!policy.is_cut_by_limit(&padded(101)));
}

#[test]
fn configured_notices_replace_the_default() {
    let text = DEFAULT_POLICY.replace("You've hit your", "Usage cap reached");
    let policy = LimitResumePolicy::from_toml(&text).unwrap();
    assert!(policy.is_cut_by_limit("Usage cap reached, limit resets at noon"));
    assert!(!policy.is_cut_by_limit(NOTICE));
}

#[test]
fn another_account_with_room_comes_first() {
    let current = id("main");
    let accounts = [
        account("busy", Window::Unknown),
        account("spare", Window::Open),
        account("later", Window::Open),
    ];
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW + 3600)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("spare", NOW, Start::Restart)
    );
}

#[test]
fn another_account_is_only_proposed_in_propose_mode() {
    let current = id("main");
    let accounts = [account("spare", Window::Open)];
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW + 3600)),
            SwitchMode::Propose,
            &accounts,
            NOW
        ),
        propose("spare", NOW)
    );
}

#[test]
fn manual_mode_waits_for_the_same_account() {
    let current = id("main");
    let accounts = [account("spare", Window::Open)];
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW + 3600)),
            SwitchMode::Manual,
            &accounts,
            NOW
        ),
        run("main", NOW + 3600 + MARGIN, Start::Resume)
    );
}

#[test]
fn by_default_another_account_wins_over_the_reset_same_account() {
    let current = id("main");
    let accounts = [account("spare", Window::Open)];
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW - MARGIN)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("spare", NOW, Start::Restart)
    );
}

#[test]
fn same_account_preference_keeps_the_reset_account_without_a_switch() {
    let current = id("main");
    let accounts = [account("spare", Window::Open)];
    let policy = with("prefer", "\"same-account\"");
    assert_eq!(
        policy.plan(
            &cut(&current, Some(NOW - MARGIN)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("main", NOW, Start::Resume)
    );
    assert_eq!(
        policy.plan(
            &cut(&current, Some(NOW - MARGIN + 1)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("spare", NOW, Start::Restart)
    );
}

#[test]
fn reset_same_account_runs_now_when_no_other_account_has_room() {
    let current = id("main");
    let accounts = [account("spare", Window::ResetsAt(NOW + 10))];
    for switch in [SwitchMode::Manual, SwitchMode::Auto] {
        assert_eq!(
            policy().plan(&cut(&current, Some(NOW - 7200)), switch, &accounts, NOW),
            run("main", NOW, Start::Resume)
        );
    }
}

#[test]
fn the_cut_account_in_the_list_is_never_a_target() {
    let current = id("main");
    let accounts = [account("main", Window::Open)];
    assert_eq!(
        policy().plan(&cut(&current, None), SwitchMode::Auto, &accounts, NOW),
        Plan::GiveUp(GiveUp::NoKnownReset)
    );
}

#[test]
fn without_room_waits_for_the_earliest_reset() {
    let current = id("main");
    let accounts = [
        account("slow", Window::ResetsAt(NOW + 900)),
        account("fast", Window::ResetsAt(NOW + 300)),
        account("unknown", Window::Unknown),
    ];
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW + 600)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("fast", NOW + 300 + MARGIN, Start::Restart)
    );
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW + 200)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("main", NOW + 200 + MARGIN, Start::Resume)
    );
    assert_eq!(
        policy().plan(&cut(&current, None), SwitchMode::Propose, &accounts, NOW),
        propose("fast", NOW + 300 + MARGIN)
    );
}

#[test]
fn reset_ties_prefer_the_same_account_then_list_order() {
    let current = id("main");
    let accounts = [
        account("first", Window::ResetsAt(NOW + 300)),
        account("second", Window::ResetsAt(NOW + 300)),
    ];
    assert_eq!(
        policy().plan(
            &cut(&current, Some(NOW + 300)),
            SwitchMode::Auto,
            &accounts,
            NOW
        ),
        run("main", NOW + 300 + MARGIN, Start::Resume)
    );
    assert_eq!(
        policy().plan(&cut(&current, None), SwitchMode::Auto, &accounts, NOW),
        run("first", NOW + 300 + MARGIN, Start::Restart)
    );
}

#[test]
fn reset_margin_is_configurable() {
    let current = id("main");
    assert_eq!(
        with("reset_margin_secs", "0").plan(
            &cut(&current, Some(NOW + 10)),
            SwitchMode::Manual,
            &[],
            NOW
        ),
        run("main", NOW + 10, Start::Resume)
    );
}

#[test]
fn no_known_reset_gives_up() {
    let current = id("main");
    let accounts = [account("spare", Window::Unknown)];
    assert_eq!(
        policy().plan(&cut(&current, None), SwitchMode::Auto, &accounts, NOW),
        Plan::GiveUp(GiveUp::NoKnownReset)
    );
}

#[test]
fn gives_up_after_the_attempt_limit() {
    let current = id("main");
    let plan = |attempts| {
        policy().plan(
            &Cut {
                attempts,
                ..cut(&current, Some(NOW + 10))
            },
            SwitchMode::Manual,
            &[],
            NOW,
        )
    };
    assert!(matches!(plan(3), Plan::Run(_)));
    assert_eq!(plan(4), Plan::GiveUp(GiveUp::AttemptsExhausted));
    assert_eq!(plan(5), Plan::GiveUp(GiveUp::AttemptsExhausted));
    assert_eq!(
        with("max_attempts", "1").plan(
            &Cut {
                attempts: 1,
                ..cut(&current, Some(NOW + 10))
            },
            SwitchMode::Manual,
            &[],
            NOW
        ),
        Plan::GiveUp(GiveUp::AttemptsExhausted)
    );
}

#[test]
fn disabled_policy_never_continues() {
    let current = id("main");
    assert_eq!(
        with("enabled", "false").plan(&cut(&current, Some(NOW)), SwitchMode::Auto, &[], NOW),
        Plan::GiveUp(GiveUp::Disabled)
    );
}

#[test]
fn same_account_restarts_only_above_the_context_threshold() {
    let current = id("main");
    let plan = |policy: &LimitResumePolicy, tokens| {
        policy.plan(
            &Cut {
                context_tokens: tokens,
                ..cut(&current, Some(NOW - MARGIN))
            },
            SwitchMode::Manual,
            &[],
            NOW,
        )
    };
    let policy = policy();
    assert_eq!(
        plan(&policy, Some(150_000)),
        run("main", NOW, Start::Resume)
    );
    assert_eq!(
        plan(&policy, Some(150_001)),
        run("main", NOW, Start::Restart)
    );
    assert_eq!(plan(&policy, None), run("main", NOW, Start::Resume));

    let lower = with("restart_above_tokens", "1000");
    assert_eq!(plan(&lower, Some(1001)), run("main", NOW, Start::Restart));

    let cautious = with("unknown_context", "\"restart\"");
    assert_eq!(plan(&cautious, None), run("main", NOW, Start::Restart));
    assert_eq!(plan(&cautious, Some(10)), run("main", NOW, Start::Resume));
}

#[test]
fn another_account_always_restarts() {
    let current = id("main");
    let accounts = [account("spare", Window::Open)];
    let plan = policy().plan(
        &Cut {
            context_tokens: Some(1),
            ..cut(&current, None)
        },
        SwitchMode::Auto,
        &accounts,
        NOW,
    );
    assert_eq!(plan, run("spare", NOW, Start::Restart));
}

#[test]
fn out_of_range_parameters_are_rejected() {
    rejects("max_attempts", "0");
    rejects("max_attempts", "11");
    rejects("max_output_chars", "0");
    rejects("restart_above_tokens", "0");
    rejects("reset_margin_secs", "3601");
    rejects("unknown_context", "\"guess\"");
    rejects("prefer", "\"any\"");
}

#[test]
fn notices_must_be_present_and_complete() {
    let without = DEFAULT_POLICY.split("[[notices]]").next().unwrap();
    assert!(LimitResumePolicy::from_toml(without).is_err());
    assert!(
        LimitResumePolicy::from_toml(
            &DEFAULT_POLICY.replace("contains = \"limit\"", "contains = \" \"")
        )
        .is_err()
    );
    assert!(LimitResumePolicy::from_toml(&format!("{DEFAULT_POLICY}token = \"x\"\n")).is_err());
}
