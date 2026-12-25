use std::io::Write;
use std::process::{Command, Output, Stdio};

use ads_adapter_collectors::status_line::{Settings, render};
use ads_core::handoff_budget::{DEFAULT_POLICY, HandoffBudget};

fn settings(args: &[&str]) -> Result<Settings, String> {
    Settings::from_args(args.iter().map(|a| (*a).to_owned()))
}

fn line(input: &str) -> Option<String> {
    render(input.as_bytes(), &settings(&[]).expect("defaults"))
}

fn line_with_policy(policy: &str, args: &[&str], tokens: u64) -> Option<String> {
    let args = args.iter().map(|a| (*a).to_owned());
    let settings = Settings::with_policy(policy, args).expect("valid options");
    let input = format!(r#"{{"context_window":{{"current_usage":{tokens}}}}}"#);
    render(input.as_bytes(), &settings)
}

const POLICY: &str = "repeat_every_tokens = 25000\n\
    [roles.interactive]\nwarn_tokens = 90000\nswitch_tokens = 120000\n\
    [roles.headless]\nwarn_tokens = 50000\nswitch_tokens = 80000\n\
    [roles.short]\nwarn_tokens = 60000\n";

#[test]
fn default_limit_is_the_interactive_switch_point_of_the_shipped_policy() {
    let policy = HandoffBudget::from_toml(DEFAULT_POLICY).expect("shipped policy");
    let switch = policy.role("interactive").and_then(|r| r.switch_tokens());
    let switch = switch.expect("interactive switch point") / 1000;
    let expected = format!("context 1k/{switch}k | switch in {}k", switch - 1);
    let input = r#"{"context_window":{"current_usage":1000}}"#;
    assert_eq!(line(input), Some(expected));
}

#[test]
fn limits_follow_the_policy_and_the_role() {
    for (args, tokens, expected) in [
        (&[][..], 100_000, "context 100k/120k | switch in 20k"),
        (&[], 120_000, "context 120k/120k | switch now"),
        (
            &["--role", "headless"],
            70_000,
            "context 70k/80k | switch in 10k",
        ),
        (
            &["--role", "headless", "--budget-tokens", "200000"],
            70_000,
            "context 70k/200k | switch in 130k",
        ),
    ] {
        let line = line_with_policy(POLICY, args, tokens);
        assert_eq!(line.as_deref(), Some(expected), "{args:?}");
    }
}

#[test]
fn switch_is_decided_on_exact_tokens_and_rounded_only_for_display() {
    let uneven = POLICY.replace("switch_tokens = 120000", "switch_tokens = 120500");
    for (args, tokens, expected) in [
        (&[][..], 120_499, "context 120k/120k | switch in 1k"),
        (&[], 120_500, "context 120k/120k | switch now"),
        (
            &["--budget-tokens", "1500"],
            1499,
            "context 1k/1k | switch in 1k",
        ),
        (
            &["--budget-tokens", "1500"],
            1500,
            "context 1k/1k | switch now",
        ),
        // The time left rounds up, so it never reads 0k before the limit.
        (&[], 119_999, "context 119k/120k | switch in 1k"),
    ] {
        let line = line_with_policy(&uneven, args, tokens);
        assert_eq!(line.as_deref(), Some(expected), "{args:?} {tokens}");
    }
}

#[test]
fn role_without_switch_point_shows_the_warning_threshold_and_no_switch() {
    let role = ["--role", "short"];
    for (tokens, expected) in [(50_000, "context 50k/60k"), (70_000, "context 70k/60k")] {
        let line = line_with_policy(POLICY, &role, tokens);
        assert_eq!(line.as_deref(), Some(expected));
    }
}

#[test]
fn unusable_policy_prints_nothing_unless_the_budget_is_given() {
    let no_default_role =
        "repeat_every_tokens = 25000\n[roles.other]\nwarn_tokens = 1000\nswitch_tokens = 2000\n";
    let inverted = POLICY.replace("switch_tokens = 120000", "switch_tokens = 90000");
    let below_display_unit = "repeat_every_tokens = 25000\n\
        [roles.interactive]\nwarn_tokens = 1\nswitch_tokens = 999\n";
    for policy in [
        "",
        "not toml",
        no_default_role,
        inverted.as_str(),
        below_display_unit,
    ] {
        assert_eq!(line_with_policy(policy, &[], 5000), None, "{policy}");
        assert_eq!(
            line_with_policy(policy, &["--budget-tokens", "20000"], 5000).as_deref(),
            Some("context 5k/20k | switch in 15k"),
            "{policy}"
        );
    }
    assert_eq!(line_with_policy("", &["--role", "headless"], 5000), None);
}

#[test]
fn numeric_current_usage() {
    let input = r#"{"model":{"display_name":"Model A"},"context_window":{"current_usage":173400}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("Model A | context 173k/250k | switch in 77k")
    );
}

#[test]
fn object_current_usage_ignores_output_tokens() {
    let input = r#"{"context_window":{"current_usage":{"input_tokens":3000,
        "output_tokens":90000,"cache_creation_input_tokens":20000,
        "cache_read_input_tokens":150000},"used_percentage":1,"context_window_size":1000}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("context 173k/250k | switch in 77k")
    );
}

#[test]
fn null_usage_fields_count_as_absent() {
    for (window, expected) in [
        (
            r#"{"current_usage":{"input_tokens":173400,
                "cache_creation_input_tokens":null,"cache_read_input_tokens":null}}"#,
            "context 173k/250k | switch in 77k",
        ),
        (
            r#"{"current_usage":{"input_tokens":3000,
                "cache_creation_input_tokens":null,"cache_read_input_tokens":170400}}"#,
            "context 173k/250k | switch in 77k",
        ),
        (
            r#"{"current_usage":{"input_tokens":null},"used_percentage":25.5,
                "context_window_size":200000}"#,
            "context 51k/250k | switch in 199k",
        ),
    ] {
        let input = format!(r#"{{"context_window":{window}}}"#);
        assert_eq!(line(&input).as_deref(), Some(expected), "{input}");
    }
}

#[test]
fn percentage_of_window_size() {
    let input = r#"{"context_window":{"current_usage":null,"used_percentage":25.5,
        "context_window_size":200000}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("context 51k/250k | switch in 199k")
    );
}

#[test]
fn at_the_budget_asks_to_switch() {
    let input = r#"{"context_window":{"current_usage":250000}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("context 250k/250k | switch now")
    );
}

#[test]
fn unknown_shapes_print_nothing() {
    for input in [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"transcript_path":"/tmp/a.jsonl"}"#,
        r#"{"context_window":{}}"#,
        r#"{"context_window":{"current_usage":"173000"}}"#,
        r#"{"context_window":{"current_usage":-1}}"#,
        r#"{"context_window":{"current_usage":{"output_tokens":5}}}"#,
        r#"{"context_window":{"current_usage":{"input_tokens":"5"}}}"#,
        r#"{"context_window":{"current_usage":{"input_tokens":null}}}"#,
        r#"{"context_window":{"current_usage":{"input_tokens":5,"cache_read_input_tokens":"5"}}}"#,
        r#"{"context_window":{"used_percentage":50}}"#,
        r#"{"context_window":{"used_percentage":101,"context_window_size":200000}}"#,
        r#"{"context_window":{"used_percentage":50,"context_window_size":0}}"#,
    ] {
        assert_eq!(line(input), None, "{input}");
    }
}

#[test]
fn model_name_cannot_inject_terminal_sequences() {
    let input =
        r#"{"model":{"display_name":"A\u001b[2J\nB"},"context_window":{"current_usage":1000}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("A[2JB | context 1k/250k | switch in 249k")
    );
}

#[test]
fn budget_and_language_are_configurable() {
    let settings =
        settings(&["--budget-tokens", "200000", "--language", "pt-BR"]).expect("valid options");
    let input = br#"{"context_window":{"current_usage":150000}}"#;
    assert_eq!(
        render(input, &settings).as_deref(),
        Some("contexto 150k/200k | trocar em 50k")
    );
}

#[test]
fn invalid_options_are_rejected() {
    for args in [
        &["--budget-tokens"][..],
        &["--budget-tokens", "many"],
        &["--budget-tokens", "999"],
        &["--language", "xx"],
        &["--role"],
        &["--role", "missing"],
        &["--role", "missing", "--budget-tokens", "200000"],
        &["--other", "1"],
    ] {
        assert!(settings(args).is_err(), "{args:?}");
    }
}

fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-status-line"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    // A rejected option ends the process before it reads, so the write may fail.
    let _ = child.stdin.take().expect("stdin").write_all(input);
    child.wait_with_output().expect("output")
}

#[test]
fn command_reads_stdin_with_byte_order_mark() {
    let output = run(
        &[],
        b"\xef\xbb\xbf{\"context_window\":{\"current_usage\":5000}}",
    );
    assert!(output.status.success());
    assert_eq!(output.stdout, b"context 5k/250k | switch in 245k\n");
}

#[test]
fn command_accepts_a_role() {
    let output = run(
        &["--role", "headless"],
        br#"{"context_window":{"current_usage":5000}}"#,
    );
    assert!(output.status.success());
    assert_eq!(output.stdout, b"context 5k/200k | switch in 195k\n");
}

#[test]
fn command_stays_silent_on_unknown_input_and_fails_on_bad_options() {
    let unknown = run(&[], b"{}");
    assert!(unknown.status.success());
    assert!(unknown.stdout.is_empty() && unknown.stderr.is_empty());

    let invalid = run(&["--language", "xx"], b"{}");
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty() && !invalid.stderr.is_empty());
}
