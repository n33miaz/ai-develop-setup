use std::io::{Read, Write};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use ads_adapter_collectors::status_line::{Settings, read_within, render};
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
        &["--read-deadline-ms"],
        &["--read-deadline-ms", "soon"],
        &["--read-deadline-ms", "0"],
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
    // The writer never sees a closed pipe, whatever the options and the size.
    let written = child.stdin.take().expect("stdin").write_all(input);
    written.expect("the command reads its input to the end");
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

fn assert_silent_success(output: &Output, case: &str) {
    assert_eq!(output.status.code(), Some(0), "{case}");
    assert!(output.stdout.is_empty(), "{case}");
    assert!(output.stderr.is_empty(), "{case}");
}

#[test]
fn command_is_silent_and_succeeds_on_unusable_input() {
    for input in [
        "",
        "not json",
        "{}",
        r#"{"context_window":{"current_usage":-1}}"#,
    ] {
        assert_silent_success(&run(&[], input.as_bytes()), input);
    }
}

#[test]
fn command_is_silent_and_succeeds_on_bad_options() {
    let input = br#"{"context_window":{"current_usage":5000}}"#;
    for args in [
        &["--language", "xx"][..],
        &["--role", "missing"],
        &["--budget-tokens", "many"],
        &["--other"],
    ] {
        assert_silent_success(&run(args, input), &args.join(" "));
    }
}

#[test]
fn command_refuses_input_above_the_limit() {
    let mut input = br#"{"context_window":{"current_usage":5000}}"#.to_vec();
    // Valid JSON even when cut at the limit, so only the size can refuse it.
    input.resize((1 << 20) + 1, b' ');
    assert_silent_success(&run(&[], &input), "above the limit");
    input.pop();
    assert_eq!(
        run(&[], &input).stdout,
        b"context 5k/250k | switch in 245k\n"
    );
}

#[test]
fn command_with_a_bad_option_reads_its_input_to_the_end() {
    // More than a pipe holds, so a command that does not read breaks the write.
    let input = vec![b' '; 200 * 1024];
    assert_silent_success(&run(&["--other", "1"], &input), "bad option");
}

#[test]
fn command_reads_what_passes_the_limit_to_the_end() {
    let mut input = br#"{"context_window":{"current_usage":5000}}"#.to_vec();
    input.resize(input.len() + (5 << 20), b' ');
    assert_silent_success(&run(&[], &input), "5 MiB after the document");
}

#[test]
fn command_ends_when_the_input_never_closes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-status-line"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(b"{\"context_window\":").expect("write");
    let limit = Instant::now() + Duration::from_secs(20);
    while child.try_wait().expect("wait").is_none() {
        if Instant::now() > limit {
            child.kill().expect("kill");
            child.wait().expect("wait");
            panic!("the command kept waiting for its input");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("output");
    drop(stdin);
    assert_silent_success(&output, "open input");
}

struct Stuck;

impl Read for Stuck {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        loop {
            std::thread::park();
        }
    }
}

#[test]
fn read_deadline_is_configurable() {
    let settings = settings(&["--read-deadline-ms", "10"]).expect("valid option");
    let start = Instant::now();
    assert_eq!(settings.read(Stuck), None);
    // The shipped deadline is 2 s.
    assert!(start.elapsed() < Duration::from_millis(1900));
}

#[test]
fn read_within_bounds_size_and_time() {
    let wait = Duration::from_secs(20);
    assert_eq!(read_within(&b"1234"[..], 4, wait), Some(b"1234".to_vec()));
    assert_eq!(read_within(&b"12345"[..], 4, wait), None);

    let short = Duration::from_millis(10);
    assert_eq!(read_within(std::io::repeat(b' '), 4, short), None);
    assert_eq!(read_within(Stuck, 4, short), None);
}

#[test]
fn enormous_numbers_never_wrap() {
    let max = u64::MAX;
    for window in [
        format!(r#"{{"current_usage":{max}}}"#),
        format!(r#"{{"used_percentage":100,"context_window_size":{max}}}"#),
    ] {
        let line = line(&format!(r#"{{"context_window":{window}}}"#)).expect("line");
        assert!(line.ends_with("k/250k | switch now"), "{line}");
    }
    for window in [
        format!(r#"{{"current_usage":{max}0}}"#),
        format!(r#"{{"current_usage":{{"input_tokens":{max},"cache_read_input_tokens":1}}}}"#),
        r#"{"used_percentage":-1,"context_window_size":200000}"#.to_owned(),
        r#"{"used_percentage":50,"context_window_size":-200000}"#.to_owned(),
        r#"{"current_usage":{"input_tokens":-1}}"#.to_owned(),
    ] {
        assert_eq!(line(&format!(r#"{{"context_window":{window}}}"#)), None);
    }
}

#[test]
fn past_the_budget_asks_to_switch() {
    let input = r#"{"context_window":{"current_usage":312000}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("context 312k/250k | switch now")
    );
}

#[test]
fn line_names_no_file_folder_or_session() {
    let input = r#"{"session_id":"session-x","session_name":"name-x",
        "transcript_path":"/folder-x/file-x.jsonl","cwd":"/folder-x",
        "workspace":{"current_dir":"/folder-x","project_dir":"/folder-x"},
        "model":{"id":"model-x","display_name":"Model A"},
        "context_window":{"current_usage":173000}}"#;
    assert_eq!(
        line(input).as_deref(),
        Some("Model A | context 173k/250k | switch in 77k")
    );
}
