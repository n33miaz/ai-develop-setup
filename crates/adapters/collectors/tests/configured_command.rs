//! Runs the command each tool is configured with, through a shell, on the JSON the tool documents.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use ads_core::status_line::{command_line, shared_role};

const TOOL_DEFAULTS: [&str; 3] = [
    include_str!("../../../../defaults/claude-status-line.toml"),
    include_str!("../../../../defaults/qwen-status-line.toml"),
    include_str!("../../../../defaults/antigravity-status-line.toml"),
];

// Trimmed from the full example in https://code.claude.com/docs/en/statusline
const DOCUMENTED: &str = r#"{
  "cwd": "/current/working/directory",
  "session_id": "abc123...",
  "transcript_path": "/path/to/transcript.jsonl",
  "model": {"id": "model-a", "display_name": "Model A"},
  "workspace": {"current_dir": "/current/working/directory", "added_dirs": []},
  "version": "2.1.90",
  "cost": {"total_cost_usd": 0.01234, "total_duration_ms": 45000},
  "context_window": {
    "total_input_tokens": 15500,
    "total_output_tokens": 1200,
    "context_window_size": 200000,
    "used_percentage": 8,
    "remaining_percentage": 92,
    "current_usage": {
      "input_tokens": 8500,
      "output_tokens": 1200,
      "cache_creation_input_tokens": 5000,
      "cache_read_input_tokens": 2000
    }
  },
  "exceeds_200k_tokens": false
}"#;

fn configured_commands() -> Vec<String> {
    TOOL_DEFAULTS
        .iter()
        .map(|defaults| {
            let defaults: toml::Table = toml::from_str(defaults).expect("shipped defaults");
            let role = defaults.get("role").and_then(toml::Value::as_str);
            let program = defaults["command"].as_str().expect("command");
            command_line(program, role.unwrap_or(&shared_role()))
        })
        .collect()
}

/// `None` when the machine does not have the shell.
fn run_in(shell: &[&str], command: &str, input: &str) -> Option<Output> {
    let program = Path::new(env!("CARGO_BIN_EXE_ads-status-line"));
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::iter::once(program.parent().expect("folder").to_path_buf())
        .chain(std::env::split_paths(&inherited));
    let path = std::env::join_paths(folders).expect("PATH");
    let spawned = Command::new(shell[0])
        .args(&shell[1..])
        .arg(command)
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        spawned => spawned.expect("spawn"),
    };
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(input.as_bytes()).expect("write");
    drop(stdin);
    Some(child.wait_with_output().expect("output"))
}

fn assert_prints(shell: &[&str], input: &str, expected: &str) -> bool {
    configured_commands().iter().all(|command| {
        let Some(output) = run_in(shell, command, input) else {
            return false;
        };
        let case = format!("{shell:?} {command}");
        assert!(output.status.success(), "{case}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{case}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{case}");
        true
    })
}

const LINE: &str = "Model A | context 15k/250k | switch in 235k\n";

/// The shell every machine of this platform has.
const SYSTEM_SHELL: &[&str] = if cfg!(windows) {
    &["cmd.exe", "/d", "/c"]
} else {
    &["sh", "-c"]
};

#[cfg(unix)]
#[test]
fn configured_command_prints_the_line_in_sh() {
    assert!(assert_prints(&["sh", "-c"], DOCUMENTED, LINE), "sh");
}

#[cfg(windows)]
#[test]
fn configured_command_prints_the_line_in_cmd() {
    assert!(assert_prints(SYSTEM_SHELL, DOCUMENTED, LINE), "cmd.exe");
}

#[test]
fn configured_command_prints_the_line_in_powershell() {
    if !assert_prints(&["pwsh", "-NoProfile", "-Command"], DOCUMENTED, LINE) {
        eprintln!("skipped: pwsh is not installed");
    }
}

#[test]
fn configured_command_prints_nothing_while_the_usage_is_empty() {
    // After a compaction the tool sends `null` or zeros until the next response; both mean empty.
    let empty = DOCUMENTED
        .replace("8500", "0")
        .replace(": 1200", ": 0")
        .replace("5000,\n", "0,\n")
        .replace("2000\n", "0\n");
    let status: serde_json::Value = serde_json::from_str(&empty).expect("JSON");
    let usage = status["context_window"]["current_usage"].as_object();
    assert!(usage.expect("usage").values().all(|tokens| tokens == 0));
    assert!(assert_prints(SYSTEM_SHELL, &empty, ""), "system shell");
}
