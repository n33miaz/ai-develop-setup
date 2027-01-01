//! The `ads-memory` binary as a caller sees it: exit code, standard output and standard error.

use std::io::{ErrorKind, Write};
use std::process::{Command, Output, Stdio};

mod support;

const NO_HOME: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-home");

/// Absolute on every system; never written.
const TARGET: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/none.jsonl");

const UNFINISHED: [&str; 2] = ["spool", "import"];
const READY: [&str; 9] = [
    "backup",
    "restore",
    "search",
    "export",
    "delete",
    "health",
    "prune",
    "recovery-code",
    "hooks-print",
];

fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-memory"))
        .args(args)
        // A folder that does not exist, so that no policy of the user is read.
        .env("LOCALAPPDATA", NO_HOME)
        .env("XDG_DATA_HOME", NO_HOME)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start ads-memory");
    // The process may end before it reads its input.
    match child.stdin.take().expect("stdin").write_all(input) {
        Err(error) if !matches!(error.kind(), ErrorKind::BrokenPipe) => panic!("{error}"),
        _ => {}
    }
    child.wait_with_output().expect("wait for ads-memory")
}

#[test]
fn unfinished_commands_say_so_and_exit_2() {
    for name in UNFINISHED {
        for args in [&[name][..], &[name, "--any", "value"]] {
            let output = run(args, b"");
            let error = String::from_utf8(output.stderr).expect("utf-8");
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stdout.is_empty(), "{args:?}");
            assert_eq!(
                error.trim_end(),
                format!("ads-memory: `{name}` is not implemented yet")
            );
        }
    }
}

#[test]
fn a_command_of_the_owner_reports_on_standard_error() {
    for name in READY {
        let output = run(&[name, "--synthetic-secret", "value"], b"");
        let error = String::from_utf8(output.stderr).expect("utf-8");
        assert_eq!(output.status.code(), Some(2), "{name}");
        assert!(output.stdout.is_empty(), "{name}");
        let shown = if name == "hooks-print" {
            "hooks print"
        } else {
            name
        };
        assert!(error.contains(&format!("usage: ads-memory {shown}")));
        assert!(!error.contains("synthetic-secret"));
    }
    for args in [
        &["search", "word"][..],
        &["export", "--to", TARGET],
        &["delete", "--session", "session-1"],
    ] {
        let output = run(args, b"");
        let error = String::from_utf8(output.stderr).expect("utf-8");
        assert_eq!(output.status.code(), Some(3), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert_eq!(error.trim_end(), "ads-memory: nothing is recorded yet");
    }
    assert!(!std::path::Path::new(NO_HOME).exists());
}

/// Without the profile, a folder inside it could not be told from one outside it.
#[test]
fn a_backup_needs_the_profile_of_the_user() {
    let run = |profile: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ads-memory"));
        command
            .arg("backup")
            .env("LOCALAPPDATA", NO_HOME)
            .env("XDG_DATA_HOME", NO_HOME);
        for name in ["HOME", "USERPROFILE"] {
            match profile {
                Some(profile) => command.env(name, profile),
                None => command.env_remove(name),
            };
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(3), "{profile:?}");
        assert!(output.stdout.is_empty(), "{profile:?}");
        String::from_utf8(output.stderr).unwrap()
    };
    for unknown in [None, Some(""), Some("synthetic-profile")] {
        let error = run(unknown);
        assert!(error.contains("no profile folder"), "{error}");
        assert!(!error.contains("synthetic-profile"), "{error}");
    }
    assert!(run(Some(NO_HOME)).contains("nothing is recorded yet"));
    assert!(!std::path::Path::new(NO_HOME).exists());
}

/// Runs `recovery-code` where it could create the store, and checks that it refused.
#[track_caller]
fn refuses_to_show_a_code(input: Stdio, output: Stdio) {
    let fixture = support::Fixture::empty();
    fixture.set_policy_with_code("required", support::ISOLATION);
    let child = Command::new(env!("CARGO_BIN_EXE_ads-memory"))
        .arg("recovery-code")
        .env("LOCALAPPDATA", &fixture.root)
        .env("XDG_DATA_HOME", &fixture.root)
        .stdin(input)
        .stdout(output)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(output.stdout.is_empty());
    assert!(error.contains("only in a terminal"), "{error}");
    assert_eq!(std::fs::read_dir(&fixture.home).unwrap().count(), 1);
}

#[test]
fn a_recovery_code_is_not_shown_outside_a_terminal() {
    refuses_to_show_a_code(Stdio::null(), Stdio::piped());
}

/// Without a terminal nothing is read, so a code cannot come from a file or another program.
#[test]
fn a_restore_reads_no_code_outside_a_terminal() {
    let fixture = support::Fixture::empty();
    let copy = fixture.root.join("copy.db");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-memory"))
        .args(["restore", copy.to_str().unwrap(), "--code"])
        .env("LOCALAPPDATA", &fixture.root)
        .env("XDG_DATA_HOME", &fixture.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The process may end before it reads its input.
    let _ = child.stdin.take().unwrap().write_all(b"synthetic-code\n");
    let output = child.wait_with_output().unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(output.stdout.is_empty());
    assert!(error.contains("only in a terminal"), "{error}");
    assert!(!error.contains("synthetic-code"), "{error}");
    assert_eq!(std::fs::read_dir(&fixture.home).unwrap().count(), 0);
}

/// The free end of a new terminal is a terminal too.
#[cfg(target_os = "linux")]
#[test]
fn one_end_that_is_a_terminal_is_not_enough_for_a_recovery_code() {
    let terminal = || {
        let mut options = std::fs::File::options();
        Stdio::from(options.read(true).write(true).open("/dev/ptmx").unwrap())
    };
    refuses_to_show_a_code(terminal(), Stdio::piped());
    refuses_to_show_a_code(Stdio::null(), terminal());
}

#[test]
fn hook_exits_0_in_silence_for_any_input() {
    let large = vec![b'x'; 1 << 20];
    let inputs: [&[u8]; 5] = [
        b"",
        b"{}",
        b"{\"prompt\":\"synthetic\"}",
        b"\xff\x00{[",
        &large,
    ];
    for input in inputs {
        for args in [&["hook"][..], &["hook", "--unknown", ""]] {
            let output = run(args, input);
            assert_eq!(output.status.code(), Some(0), "{args:?}");
            assert!(output.stdout.is_empty(), "{args:?}");
            assert!(output.stderr.is_empty(), "{args:?}");
        }
    }
}

#[test]
fn missing_or_unknown_command_shows_the_usage_without_echoing_it() {
    for args in [&[][..], &["synthetic-secret"], &["HOOK"], &["hooks_print"]] {
        let output = run(args, b"");
        let error = String::from_utf8(output.stderr).expect("utf-8");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!error.contains("synthetic-secret"));
        for name in UNFINISHED.iter().chain(&READY).chain(&["hook"]) {
            assert!(error.contains(name), "usage misses {name}");
        }
    }
}
