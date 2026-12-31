//! The pairing code never reaches an output that something could keep.

use std::process::{Command, Output, Stdio};

fn daemon(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ads-daemon"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn refusal(args: &[&str]) -> String {
    let output = daemon(args);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(!text.contains("Pairing code:"), "{text}");
    text
}

#[test]
fn a_redirected_output_gets_no_code() {
    for args in [
        &["--pairing-code"][..],
        &["--desktop", "--without-storage", "--pairing-code"],
        &["--pairing-code", "--pairing-code-seconds", "60"],
    ] {
        let text = refusal(args);
        assert!(text.contains("only on a terminal"), "{text}");
    }
}

#[test]
fn an_invalid_validity_stops_the_start() {
    let text = refusal(&["--pairing-code", "--pairing-code-seconds", "601"]);
    assert!(text.contains("from 30 to 600"), "{text}");
}

#[test]
fn the_validity_alone_does_not_turn_the_code_on() {
    let text = refusal(&["--pairing-code-seconds", "60"]);
    assert!(text.contains("invalid daemon arguments"), "{text}");
}
