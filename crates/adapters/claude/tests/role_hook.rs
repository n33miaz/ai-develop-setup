//! Runs the hook program with synthetic payloads; no configuration of any tool is read.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

/// The printed answer and the error text of one call; the exit code must be 0.
fn run(args: &[&str], payload: &[u8]) -> (Option<Value>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-role-hook"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(payload).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let answer = (!output.stdout.is_empty())
        .then(|| serde_json::from_slice(&output.stdout).expect("answer is JSON"));
    (answer, String::from_utf8(output.stderr).unwrap())
}

fn call(tool: &str, input: Value) -> Vec<u8> {
    json!({"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input})
        .to_string()
        .into_bytes()
}

fn decision(args: &[&str], tool: &str, input: Value) -> Option<String> {
    let (answer, _) = run(args, &call(tool, input));
    answer.map(|a| {
        let output = &a["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "PreToolUse");
        output["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .to_owned()
    })
}

#[test]
fn a_shell_command_is_judged_by_the_role() {
    let push = json!({"command": "git push origin work"});
    for shell in ["Bash", "PowerShell"] {
        let reason = decision(&["--role", "worker"], shell, push.clone()).unwrap();
        assert!(reason.contains("Publish"), "{reason}");
        assert!(!reason.contains("origin"), "{reason}");
    }
    let allowed = ["--role", "worker", "--can-publish", "true"];
    assert_eq!(decision(&allowed, "Bash", push.clone()), None);
    assert_eq!(decision(&["--role", "one_off"], "Bash", push), None);
}

#[test]
fn an_edit_is_judged_by_the_role_and_other_tools_pass() {
    let file = json!({"file_path": "/work/src/lib.rs", "content": "x"});
    let notebook = json!({"notebook_path": "/work/a.ipynb"});
    for tool in ["Edit", "Write"] {
        assert!(decision(&["--role", "audit"], tool, file.clone()).is_some());
        assert!(decision(&["--role", "coordinator"], tool, file.clone()).is_some());
        assert_eq!(decision(&["--role", "worker"], tool, file.clone()), None);
    }
    assert!(decision(&["--role", "audit"], "NotebookEdit", notebook).is_some());
    assert_eq!(decision(&["--role", "audit"], "Read", file), None);
}

#[test]
fn a_warning_adds_context_without_a_permission_decision() {
    let folder = std::env::temp_dir().join(format!("ads-role-hook-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let policy = folder.join("role-check.toml");
    let text = include_str!("../../../../defaults/role-check.toml")
        .replace("audit_edit = \"deny\"", "audit_edit = \"warn\"");
    std::fs::write(&policy, text).unwrap();
    let args = ["--role", "audit", "--policy", policy.to_str().unwrap()];
    let (answer, _) = run(&args, &call("Edit", json!({"file_path": "a.txt"})));
    std::fs::remove_file(&policy).unwrap();
    std::fs::remove_dir(&folder).unwrap();
    let output = answer.unwrap()["hookSpecificOutput"].take();
    assert!(
        output["additionalContext"]
            .as_str()
            .unwrap()
            .contains("AuditEdit")
    );
    assert!(output.get("permissionDecision").is_none());
}

#[test]
fn a_call_that_cannot_be_judged_passes_and_says_why() {
    let push = call("Bash", json!({"command": "git push secret-remote"}));
    let cases: [(&[&str], &[u8], &str); 7] = [
        (&[], &push, "Arguments"),
        (&["--role", "boss"], &push, "Arguments"),
        (&["--role", "audit", "--role", "audit"], &push, "Arguments"),
        (
            &["--role", "audit", "--can-publish", "yes"],
            &push,
            "Arguments",
        ),
        (
            &["--role", "audit", "--policy", "relative.toml"],
            &push,
            "Policy",
        ),
        (&["--role", "audit"], b"git push secret-remote", "Input"),
        (&["--role", "audit"], b"{\"tool_name\":\"Bash\"}", "Input"),
    ];
    for (args, payload, why) in cases {
        let (answer, error) = run(args, payload);
        assert_eq!(answer, None, "{args:?}");
        assert!(error.contains(why), "{args:?}: {error}");
        assert!(!error.contains("secret-remote"), "{error}");
    }
}

#[test]
fn a_cut_character_or_a_large_file_does_not_hide_the_call() {
    let cut = br#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"git push \ud83d"}}"#;
    assert!(run(&["--role", "audit"], cut).0.is_some());
    let large = json!({"file_path": "a.txt", "content": "x".repeat(2 << 20)});
    assert!(decision(&["--role", "audit"], "Write", large).is_some());
}
