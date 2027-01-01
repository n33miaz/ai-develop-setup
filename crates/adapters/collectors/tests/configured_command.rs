//! Runs the command each tool is configured with, through a shell, on the JSON the tool documents.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use ads_core::status_line::{command_line, shared_role};

struct Tool {
    defaults: &'static str,
    /// The example input in the tool's documentation, trimmed and with a neutral model name.
    documented: &'static str,
    line: &'static str,
}

const TOOLS: [Tool; 3] = [
    Tool {
        defaults: include_str!("../../../../defaults/claude-status-line.toml"),
        documented: CLAUDE_INPUT,
        line: "Model A | context 15k/250k | switch in 235k\n",
    },
    Tool {
        defaults: include_str!("../../../../defaults/qwen-status-line.toml"),
        documented: QWEN_INPUT,
        line: "Model A | context 45k/250k | switch in 205k\n",
    },
    Tool {
        defaults: include_str!("../../../../defaults/antigravity-status-line.toml"),
        documented: ANTIGRAVITY_INPUT,
        line: "Model A | context 84k/250k | switch in 166k\n",
    },
];

// https://code.claude.com/docs/en/statusline
const CLAUDE_INPUT: &str = r#"{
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

// https://qwenlm.github.io/qwen-code-docs/en/users/features/status-line/
const QWEN_INPUT: &str = r#"{
  "session_id": "abc-123",
  "version": "0.14.1",
  "model": {"display_name": "Model A", "reasoning_effort": "high"},
  "context_window": {
    "context_window_size": 131072,
    "used_percentage": 34.3,
    "remaining_percentage": 65.7,
    "current_usage": 45000,
    "total_input_tokens": 30000,
    "total_output_tokens": 5000
  },
  "workspace": {"current_dir": "/home/user/project"},
  "git": {"branch": "main"},
  "vim": {"mode": "INSERT"}
}"#;

// https://antigravity.google/docs/cli/statusline
const ANTIGRAVITY_INPUT: &str = r#"{
  "cwd": "/home/user/my-project",
  "session_id": "12345678-abcd-ef01-2345-6789abcdef01",
  "transcript_path": "/path/to/transcript.jsonl",
  "model": {"id": "model-a", "display_name": "Model A", "effort": "medium"},
  "workspace": {"current_dir": "/home/user/my-project", "project_dir": "/home/user/my-project"},
  "version": "1.4.5",
  "context_window": {
    "total_input_tokens": 88244,
    "total_output_tokens": 61074,
    "context_window_size": 1048576,
    "used_percentage": 14.24,
    "remaining_percentage": 85.76,
    "current_usage": {
      "input_tokens": 63382,
      "output_tokens": 346,
      "cache_creation_input_tokens": 0,
      "cache_read_input_tokens": 20857
    }
  },
  "exceeds_200k_tokens": false,
  "agent_state": "idle",
  "terminal_width": 111
}"#;

fn configured_command(tool: &Tool) -> String {
    let defaults: toml::Table = toml::from_str(tool.defaults).expect("shipped defaults");
    let role = defaults.get("role").and_then(toml::Value::as_str);
    let program = defaults["command"].as_str().expect("command");
    command_line(program, role.unwrap_or(&shared_role()))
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

/// Runs every tool's command on the input and expected output that `case_of` picks for it.
fn assert_prints<'a>(shell: &[&str], case_of: impl Fn(&Tool) -> (&'a str, &'a str)) -> bool {
    TOOLS.iter().all(|tool| {
        let command = configured_command(tool);
        let (input, expected) = case_of(tool);
        let Some(output) = run_in(shell, &command, input) else {
            return false;
        };
        let case = format!("{shell:?} {command} {input}");
        assert!(output.status.success(), "{case}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{case}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{case}");
        true
    })
}

fn documented(tool: &Tool) -> (&'static str, &'static str) {
    (tool.documented, tool.line)
}

/// The shell every machine of this platform has.
const SYSTEM_SHELL: &[&str] = if cfg!(windows) {
    &["cmd.exe", "/d", "/c"]
} else {
    &["sh", "-c"]
};

#[cfg(unix)]
#[test]
fn configured_command_prints_the_line_in_sh() {
    assert!(assert_prints(&["sh", "-c"], documented), "sh");
}

#[cfg(windows)]
#[test]
fn configured_command_prints_the_line_in_cmd() {
    assert!(assert_prints(SYSTEM_SHELL, documented), "cmd.exe");
}

#[test]
fn configured_command_prints_the_line_in_powershell() {
    if !assert_prints(&["pwsh", "-NoProfile", "-Command"], documented) {
        eprintln!("skipped: pwsh is not installed");
    }
}

#[test]
fn configured_command_prints_nothing_while_the_usage_is_empty() {
    // After a compaction the tool sends `null` or zeros until the next response; both mean empty.
    let empty = CLAUDE_INPUT
        .replace("8500", "0")
        .replace(": 1200", ": 0")
        .replace("5000,\n", "0,\n")
        .replace("2000\n", "0\n");
    let status: serde_json::Value = serde_json::from_str(&empty).expect("JSON");
    let usage = status["context_window"]["current_usage"].as_object();
    assert!(usage.expect("usage").values().all(|tokens| tokens == 0));
    assert!(
        assert_prints(SYSTEM_SHELL, |_| (&empty, "")),
        "system shell"
    );
}
