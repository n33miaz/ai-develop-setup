use ads_core::handoff_budget::{DEFAULT_POLICY, HandoffBudget};
use ads_core::status_line::{command_line, is_safe_command, shared_role};

#[test]
fn the_shared_role_is_one_the_handoff_budget_has() {
    let policy = HandoffBudget::from_toml(DEFAULT_POLICY).unwrap();

    assert!(policy.role(&shared_role()).is_some());
    assert_eq!(
        command_line("ads-status-line", &shared_role()),
        "ads-status-line --role interactive"
    );
}

#[test]
fn only_a_bare_program_and_a_known_role_reach_the_shell() {
    assert!(is_safe_command("ads-status-line.exe", "headless"));
    for (program, role) in [
        ("", "headless"),
        ("dir/ads-status-line", "headless"),
        ("ads-status-line;id", "headless"),
        ("ads-status-line", "unknown"),
        ("ads-status-line", "headless;id"),
    ] {
        assert!(!is_safe_command(program, role), "{program:?} {role:?}");
    }
}
