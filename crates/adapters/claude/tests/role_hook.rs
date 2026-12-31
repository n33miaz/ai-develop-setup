//! Runs the hook program with synthetic payloads; no configuration of any tool is read.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use ads_adapter_claude::role_log::summarize_dir;
use ads_core::role_check::event::{RoleEvent, summarize};
use ads_core::role_check::policy::{Mode, Role, Rule};
use ads_private_dir::{ControlDir, Identity};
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

fn run_summary(args: &[&str]) -> (bool, Option<Value>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ads-role-hook"))
        .args(args)
        .output()
        .unwrap();
    let summary = (!output.stdout.is_empty())
        .then(|| serde_json::from_slice(&output.stdout).expect("summary is JSON"));
    (
        output.status.success(),
        summary,
        String::from_utf8(output.stderr).unwrap(),
    )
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
fn a_monitor_command_is_judged_like_a_shell_command() {
    let push = json!({"command": "git push origin work", "description": "watch"});
    let reason = decision(&["--role", "audit"], "Monitor", push.clone()).unwrap();
    assert!(reason.contains("Publish"), "{reason}");
    let allowed = ["--role", "worker", "--can-publish", "true"];
    assert_eq!(decision(&allowed, "Monitor", push), None);
    // A socket source runs no command.
    let socket = json!({"ws": {"url": "wss://example.invalid"}, "description": "watch"});
    let (answer, error) = run(&["--role", "audit"], &call("Monitor", socket));
    assert_eq!((answer, error.as_str()), (None, ""));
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

const LOG: &str = "role-events.jsonl";
const SECRET: &str = "secret-remote";

/// A folder of one test, with the instructions that restrict `restricted` inside it.
struct Sandbox(PathBuf);

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("role-log-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("restricted")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        let sandbox = Self(root);
        let shipped = include_str!("../../../../defaults/instructions.toml").replace("\r\n", "\n");
        let empty = "\nrestricted_paths = []\n";
        assert!(shipped.contains(empty));
        let list = format!(
            "\nrestricted_paths = [{}]\n",
            json!(sandbox.path("restricted"))
        );
        let text = shipped.replace(empty, &list);
        fs::write(sandbox.0.join("instructions.toml"), text).unwrap();
        sandbox
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }

    fn run(&self, role: &str, cwd: &str, tool: &str, input: Value) -> (Option<Value>, String) {
        let (events, instructions) = (self.path("events"), self.path("instructions.toml"));
        let args = [
            "--role",
            role,
            "--events",
            &events,
            "--instructions",
            &instructions,
        ];
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "cwd": self.path(cwd),
            "tool_name": tool,
            "tool_input": input,
        });
        run(&args, payload.to_string().as_bytes())
    }

    fn log(&self) -> String {
        fs::read_to_string(self.0.join("events").join(LOG)).unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("events").join(LOG));
        let _ = fs::remove_file(self.0.join("instructions.toml"));
        let _ = fs::remove_file(self.0.join("summary-policy.toml"));
        for folder in ["events", "restricted", "work", ""] {
            let _ = fs::remove_dir(self.0.join(folder));
        }
    }
}

#[test]
fn denials_and_warnings_are_recorded_without_the_command_or_paths() {
    let sandbox = Sandbox::new("recorded");
    let command = format!("git push origin main '{SECRET}'");
    let push = json!({"command": command});
    assert!(sandbox.run("worker", "work", "Bash", push).0.is_some());
    let file = json!({"file_path": sandbox.path("work/private-name.rs"), "content": SECRET});
    assert!(sandbox.run("audit", "work", "Write", file).0.is_some());

    let log = sandbox.log();
    for hidden in [SECRET, "main", "private-name", "role-log-"] {
        assert!(!log.contains(hidden), "{hidden}: {log}");
    }
    let events: Vec<RoleEvent> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let fragments: Vec<_> = events.iter().map(|event| event.fragment.as_str()).collect();
    assert_eq!(fragments, ["git push origin", "*.rs"]);
    let now = events.iter().map(|event| event.at).max().unwrap();
    let counts: Vec<_> = summarize(&events, now, 1).into_iter().collect();
    assert_eq!(
        counts,
        [
            ((Role::Worker, Rule::Publish, Mode::Deny), 1),
            ((Role::Audit, Rule::AuditEdit, Mode::Deny), 1),
        ]
    );
}

#[test]
fn a_warning_is_recorded_with_its_mode() {
    let sandbox = Sandbox::new("warned");
    let policy = sandbox.0.join("role-check.toml");
    let text = include_str!("../../../../defaults/role-check.toml")
        .replace("publish = \"deny\"", "publish = \"warn\"");
    fs::write(&policy, text).unwrap();
    let (events, instructions) = (sandbox.path("events"), sandbox.path("instructions.toml"));
    let args = [
        "--role",
        "worker",
        "--policy",
        policy.to_str().unwrap(),
        "--events",
        &events,
        "--instructions",
        &instructions,
    ];
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "cwd": sandbox.path("work"),
        "tool_name": "Bash",
        "tool_input": {"command": "git push origin main"},
    });
    assert!(run(&args, payload.to_string().as_bytes()).0.is_some());
    fs::remove_file(&policy).unwrap();
    let event: RoleEvent = serde_json::from_str(sandbox.log().trim()).unwrap();
    assert_eq!(event.mode, Mode::Warn);
}

#[test]
fn allowed_calls_and_restricted_folders_are_not_recorded() {
    let sandbox = Sandbox::new("restricted");
    let status = json!({"command": "git status"});
    assert_eq!(sandbox.run("worker", "work", "Bash", status).0, None);
    let push = json!({"command": "git push origin main"});
    let inside = json!({"file_path": sandbox.path("restricted/a.rs")});
    let relative = json!({"file_path": "../restricted/a.rs"});
    let named = json!({"command": "cd ../Restricted && git push origin main"});
    for (role, cwd, tool, input) in [
        ("worker", "restricted", "Bash", push.clone()),
        ("audit", "work", "Write", inside),
        ("audit", "work", "Edit", relative),
        ("worker", "work", "Bash", named),
    ] {
        let (answer, error) = sandbox.run(role, cwd, tool, input);
        assert!(answer.is_some(), "{cwd} {tool}");
        assert_eq!(error, "");
    }
    assert_eq!(sandbox.log(), "");
    // The same call elsewhere is recorded, so the empty log above is not a failed one.
    assert!(sandbox.run("worker", "work", "Bash", push).0.is_some());
    assert_eq!(sandbox.log().lines().count(), 1);
}

#[test]
fn a_log_that_cannot_be_written_leaves_the_answer_unchanged() {
    let sandbox = Sandbox::new("unwritable");
    let push = json!({"command": format!("git push {SECRET}")});
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "cwd": sandbox.path("work"),
        "tool_name": "Bash",
        "tool_input": push,
    })
    .to_string()
    .into_bytes();
    let expected = run(&["--role", "worker"], &payload).0;
    assert!(expected.is_some());
    // A file where the folder should be.
    fs::write(sandbox.0.join("events"), "").unwrap();
    let (answer, error) = sandbox.run("worker", "work", "Bash", push.clone());
    assert_eq!(answer, expected);
    assert!(error.contains("not logged: Folder"), "{error}");
    assert!(!error.contains(SECRET), "{error}");
    fs::remove_file(sandbox.0.join("events")).unwrap();

    let events = sandbox.path("events");
    let instructions = sandbox.path("instructions.toml");
    let cases: [(&[&str], &str); 3] = [
        (&["--events", &events], "Instructions"),
        (
            &["--events", &events, "--instructions", "a.toml"],
            "Instructions",
        ),
        (
            &["--events", "a", "--instructions", &instructions],
            "Folder",
        ),
    ];
    for (options, why) in cases {
        let args = [&["--role", "worker"], options].concat();
        let (answer, error) = run(&args, &payload);
        assert_eq!(answer, expected, "{options:?}");
        assert!(error.contains(why), "{options:?}: {error}");
    }
    assert_eq!(sandbox.log(), "");
}

#[test]
fn a_bad_logging_option_stops_the_log_but_not_the_check() {
    let push = call("Bash", json!({"command": "git push origin main"}));
    let expected = run(&["--role", "worker"], &push).0;
    assert!(expected.is_some());
    let cases: [&[&str]; 3] = [
        &["--events"],
        &["--events", "a", "--events", "b"],
        &["--instructions", "a", "--instructions", "b"],
    ];
    for options in cases {
        let args = [&["--role", "worker"], options].concat();
        let (answer, error) = run(&args, &push);
        assert_eq!(answer, expected, "{options:?}");
        assert!(
            error.contains("not logged: Arguments"),
            "{options:?}: {error}"
        );
    }
}

#[test]
fn calls_that_may_reach_a_restricted_folder_unnamed_are_not_recorded() {
    let sandbox = Sandbox::new("unnamed");
    for command in [
        r"cat restric\ted/a.rs && git push origin main",
        "cd sub && git push origin main",
        "git -C sub push origin main",
        "git -C //server/share push origin main",
        "cat //server/share/a.rs && git push origin main",
    ] {
        let input = json!({"command": command});
        let (answer, error) = sandbox.run("worker", "work", "Bash", input);
        assert!(answer.is_some(), "{command}");
        assert_eq!(error, "", "{command}");
        assert_eq!(sandbox.log(), "", "{command}");
    }
}

#[test]
fn a_call_from_a_folder_that_cannot_be_placed_is_not_recorded() {
    let sandbox = Sandbox::new("unplaced");
    let (events, instructions) = (sandbox.path("events"), sandbox.path("instructions.toml"));
    let args = [
        "--role",
        "worker",
        "--events",
        &events,
        "--instructions",
        &instructions,
    ];
    let missing = sandbox.path("missing");
    for cwd in [".", "sub", "/c/missing/folder", "C:folder", &missing] {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "cwd": cwd,
            "tool_name": "Bash",
            "tool_input": {"command": "git push origin main"},
        });
        let (answer, error) = run(&args, payload.to_string().as_bytes());
        assert!(answer.is_some(), "{cwd}");
        assert_eq!(error, "", "{cwd}");
        assert_eq!(sandbox.log(), "", "{cwd}");
    }
}

#[test]
fn escaped_folder_changes_and_names_are_not_recorded() {
    let sandbox = Sandbox::new("escaped");
    for (tool, command) in [
        ("Bash", r"c\d sub && git push origin main"),
        ("Bash", r"\cd sub && git push origin main"),
        ("Bash", r"git -\C sub push origin main"),
        ("Bash", "env -iCsub git push origin main"),
        (
            "PowerShell",
            "Get-Content ../restric`ted/a.rs; git push origin main",
        ),
        ("PowerShell", "Set`-Location sub; git push origin main"),
    ] {
        let input = json!({"command": command});
        let (answer, error) = sandbox.run("worker", "work", tool, input);
        assert!(answer.is_some(), "{command}");
        assert_eq!(error, "", "{command}");
        assert_eq!(sandbox.log(), "", "{command}");
    }
}

#[test]
fn summary_of_a_missing_log_is_empty_and_uses_policy_days() {
    let sandbox = Sandbox::new("summary-empty");
    let (success, summary, error) =
        run_summary(&["--summary", "--events", &sandbox.path("events")]);
    assert!(success, "{error}");
    assert_eq!(
        summary.unwrap(),
        json!({"days": 7, "counts": [], "skipped_records": 0})
    );

    let policy = sandbox.0.join("summary-policy.toml");
    let text = include_str!("../../../../defaults/role-check.toml")
        .replace("summary_days = 7", "summary_days = 3");
    fs::write(&policy, text).unwrap();
    let (success, summary, error) = run_summary(&[
        "--summary",
        "--events",
        &sandbox.path("events"),
        "--policy",
        policy.to_str().unwrap(),
    ]);
    assert!(success, "{error}");
    assert_eq!(summary.unwrap()["days"], 3);
}

#[test]
fn summary_rejects_bad_event_paths_and_days_without_exposing_paths() {
    let sandbox = Sandbox::new("summary-duplicates");
    let events = sandbox.path("events");
    let policy = sandbox.0.join("summary-policy.toml");
    fs::write(
        &policy,
        include_str!("../../../../defaults/role-check.toml"),
    )
    .unwrap();
    let policy = policy.to_str().unwrap();
    let valid_cases: [&[&str]; 3] = [
        &["--summary", "--events", &events],
        &["--summary", "--events", &events, "--days", "7"],
        &["--summary", "--events", &events, "--policy", policy],
    ];
    for args in valid_cases {
        let (success, summary, error) = run_summary(args);
        assert!(success, "{args:?}: {error}");
        assert!(summary.is_some(), "{args:?}");
    }

    let cases: [&[&str]; 8] = [
        &["--summary"],
        &["--summary", "--events", "relative"],
        // Only Windows reads it as a network path; elsewhere it is a missing local folder.
        #[cfg(windows)]
        &["--summary", "--events", "//server/share"],
        #[cfg(not(windows))]
        &["--summary", "--events", "server/share"],
        &["--summary", "--events", "absolute", "--days", "0"],
        &["--summary", "--events", "absolute", "--days", "3651"],
        &["--summary", "--events", &events, "--events", &events],
        &[
            "--summary",
            "--days",
            "7",
            "--days",
            "8",
            "--events",
            &events,
        ],
        &[
            "--summary",
            "--events",
            &events,
            "--policy",
            policy,
            "--policy",
            policy,
        ],
    ];
    for args in cases {
        let (success, summary, error) = run_summary(args);
        assert!(!success, "{args:?}");
        assert!(summary.is_none(), "{args:?}");
        assert!(
            !error.contains("absolute") && !error.contains("relative") && !error.contains("server"),
            "{error}"
        );
    }
}

#[test]
fn summary_of_a_missing_folder_does_not_create_it() {
    let sandbox = Sandbox::new("summary-missing");
    let events = sandbox.path("missing/events");
    let (success, summary, error) = run_summary(&["--summary", "--events", &events]);
    let created = sandbox.0.join("missing").exists();
    let _ = fs::remove_dir(&events);
    let _ = fs::remove_dir(sandbox.0.join("missing"));
    assert!(success, "{error}");
    assert_eq!(summary.unwrap()["counts"], json!([]));
    assert!(!created);
}

#[test]
fn summary_waits_for_an_event_that_is_being_written() {
    let sandbox = Sandbox::new("summary-locked");
    let folder = PathBuf::from(sandbox.path("events"));
    let control = ControlDir::open(&folder, &Identity::current().unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let event = RoleEvent {
        at: now,
        role: Role::Worker,
        rule: Rule::Publish,
        mode: Mode::Deny,
        fragment: String::new(),
    };
    let line = format!("{}\n", serde_json::to_string(&event).unwrap());
    let (start, end) = line.split_at(line.len() / 2);
    let mut log = control.lock_file(LOG).unwrap();
    log.lock().unwrap();
    log.write_all(start.as_bytes()).unwrap();

    let reader = std::thread::spawn(move || summarize_dir(&folder, now, 7));
    std::thread::sleep(std::time::Duration::from_millis(100));
    log.write_all(end.as_bytes()).unwrap();
    drop(log);

    let summary = reader.join().unwrap().unwrap();
    assert_eq!(summary.skipped_records, 0);
    assert_eq!(summary.counts[0].count, 1);
}

/// The path is swapped all the time, so a check of the path says nothing about the file read.
#[test]
fn summary_never_reads_a_policy_larger_than_the_limit() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let sandbox = Sandbox::new("summary-swapped");
    let shipped = include_str!("../../../../defaults/role-check.toml");
    let small = shipped.replace("summary_days = 7", "summary_days = 3");
    let large = shipped.replace("summary_days = 7", "summary_days = 5");
    let files = ["small.toml", "large.toml"].map(|name| sandbox.0.join("work").join(name));
    fs::write(&files[0], small).unwrap();
    fs::write(&files[1], format!("{large}\n#{}\n", "x".repeat(1 << 20))).unwrap();
    let policy = sandbox.0.join("summary-policy.toml");
    fs::hard_link(&files[0], &policy).unwrap();

    let (events, next) = (sandbox.path("events"), sandbox.0.join("work/next.toml"));
    let args = ["--summary", "--events", &events, "--policy"];
    let args = [&args[..], &[policy.to_str().unwrap()]].concat();
    let stop = AtomicBool::new(false);
    let days: Vec<Option<Value>> = std::thread::scope(|scope| {
        scope.spawn(|| {
            for file in files.iter().cycle() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Windows may refuse a swap while the file is open; the next one counts.
                let _ = fs::hard_link(file, &next);
                let _ = fs::rename(&next, &policy);
                let _ = fs::remove_file(&next);
            }
        });
        let days = (0..200)
            .map(|_| run_summary(&args).1.map(|summary| summary["days"].clone()))
            .collect();
        stop.store(true, Ordering::Relaxed);
        days
    });
    for file in files {
        let _ = fs::remove_file(file);
    }
    assert!(days.contains(&Some(json!(3))));
    assert!(!days.contains(&Some(json!(5))), "a large policy was read");
}

#[cfg(unix)]
#[test]
fn summary_counts_recorded_events_and_excludes_events_outside_days() {
    let sandbox = Sandbox::new("summary-window");
    let folder = PathBuf::from(sandbox.path("events"));
    let identity = Identity::current().unwrap();
    let control = ControlDir::open(&folder, &identity).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let recent = RoleEvent {
        at: now,
        role: Role::Worker,
        rule: Rule::Publish,
        mode: Mode::Deny,
        fragment: String::new(),
    };
    let old = RoleEvent {
        at: now - 10 * 86_400,
        ..recent.clone()
    };
    let contents = [recent, old]
        .iter()
        .map(|event| serde_json::to_string(event).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let mut log = control.lock_file(LOG).unwrap();
    log.write_all(format!("{contents}\n").as_bytes()).unwrap();

    let (success, summary, error) = run_summary(&[
        "--summary",
        "--events",
        &sandbox.path("events"),
        "--days",
        "7",
    ]);
    assert!(success, "{error}");
    let summary = summary.unwrap();
    assert_eq!(summary["days"], 7);
    assert_eq!(summary["counts"].as_array().unwrap().len(), 1);
    assert_eq!(summary["counts"][0]["role"], "worker");
    assert_eq!(summary["counts"][0]["rule"], "publish");
    assert_eq!(summary["counts"][0]["mode"], "deny");
    assert_eq!(summary["counts"][0]["count"], 1);
}

#[test]
fn an_event_after_a_cut_line_starts_on_its_own_line() {
    let sandbox = Sandbox::new("cut");
    let push = json!({"command": "git push origin main"});
    assert!(
        sandbox
            .run("worker", "work", "Bash", push.clone())
            .0
            .is_some()
    );
    let file = sandbox.0.join("events").join(LOG);
    let mut file = fs::OpenOptions::new().append(true).open(file).unwrap();
    file.write_all(b"{\"at\":1").unwrap();
    drop(file);
    assert!(sandbox.run("worker", "work", "Bash", push).0.is_some());
    let log = sandbox.log();
    let last = log.lines().last().unwrap();
    assert!(serde_json::from_str::<RoleEvent>(last).is_ok(), "{log}");
}
