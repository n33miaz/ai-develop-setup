//! Runs the real program on synthetic payloads and files of its own.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let id = std::process::id();
        let path = std::env::temp_dir().join(format!("ads-output-size-{name}-{id}"));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn run(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-output-size"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // `report` does not read stdin and may have ended already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn record(log: &str, more: &[&str], session: &str, tool: &str, response: Value) -> String {
    let payload = json!({
        "hook_event_name": "PostToolUse",
        "session_id": session,
        "tool_name": tool,
        "tool_input": {"command": "secret-command"},
        "tool_response": response,
    });
    let args = [&["record", "--log", log], more].concat();
    let output = run(&args, &payload.to_string());
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    String::from_utf8(output.stderr).unwrap()
}

fn report(before: &str, after: &str) -> Output {
    let args = [
        "report", "--role", "executor", "--before", before, "--after", after,
    ];
    run(&args, "")
}

#[test]
fn the_sizes_of_each_session_become_the_comparison() {
    let folder = Folder::new("compare");
    let (before, after) = (folder.file("before.sizes"), folder.file("after.sizes"));
    for (session, output) in [("a", "1234567890"), ("a", "1234567890"), ("b", "1234")] {
        record(&before, &[], session, "Bash", json!({"stdout": output}));
    }
    record(&after, &[], "c", "Bash", json!("123"));
    assert_eq!(fs::read_to_string(&before).unwrap(), "a\t10\na\t10\nb\t4\n");
    let mut file = fs::OpenOptions::new().append(true).open(&after).unwrap();
    file.write_all(b"torn li").unwrap();

    let output = report(&before, &after);
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"role": "executor", "skipped_lines": 1, "comparison": {
            "before": {"sessions": 2, "median_bytes": 12},
            "after": {"sessions": 1, "median_bytes": 3},
            "saved_bytes": 9,
            "saved_percent": 75.0,
        }})
    );
}

#[test]
fn a_failed_call_counts_and_an_unlisted_tool_does_not() {
    let folder = Folder::new("tools");
    let log = folder.file("s.sizes");
    let only_bash = ["--tool", "Bash"];
    let skipped = record(&log, &only_bash, "a", "Read", json!("12345"));
    assert!(skipped.contains("NotCounted"));
    assert!(!Path::new(&log).exists());

    let failure = json!({"hook_event_name": "PostToolUseFailure", "session_id": "a",
        "tool_name": "Bash", "error": "Exit code 1"});
    run(&["record", "--log", &log], &failure.to_string());
    assert_eq!(fs::read_to_string(&log).unwrap(), "a\t11\n");
}

#[test]
fn a_file_without_the_extension_or_a_bad_session_is_not_written() {
    let folder = Folder::new("refused");
    let other = folder.file("settings.json");
    fs::write(&other, "{}").unwrap();
    let refused = record(&other, &[], "a", "Bash", json!("x"));
    assert!(refused.contains("Arguments"));
    assert_eq!(fs::read_to_string(&other).unwrap(), "{}");

    let log = folder.file("s.sizes");
    let refused = record(&log, &[], "a\tb\n", "Bash", json!("x"));
    assert!(refused.contains("Input"));
    assert!(!Path::new(&log).exists());
}

#[test]
fn a_missing_side_is_an_error_and_an_empty_one_has_no_comparison() {
    let folder = Folder::new("empty");
    let (before, after) = (folder.file("before.sizes"), folder.file("after.sizes"));
    record(&before, &[], "a", "Bash", json!("x"));
    assert!(!report(&before, &after).status.success());

    fs::write(&after, "").unwrap();
    let output = report(&before, &after);
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(found["comparison"], Value::Null);
}
