use std::io::Write;
use std::process::{Command, Output, Stdio};

use ads_adapter_collectors::status_line::{Settings, render};

fn settings(args: &[&str]) -> Result<Settings, String> {
    Settings::from_args(args.iter().map(|a| (*a).to_owned()))
}

fn line(input: &str) -> Option<String> {
    render(input.as_bytes(), &settings(&[]).expect("defaults"))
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
fn command_stays_silent_on_unknown_input_and_fails_on_bad_options() {
    let unknown = run(&[], b"{}");
    assert!(unknown.status.success());
    assert!(unknown.stdout.is_empty() && unknown.stderr.is_empty());

    let invalid = run(&["--language", "xx"], b"{}");
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty() && !invalid.stderr.is_empty());
}
