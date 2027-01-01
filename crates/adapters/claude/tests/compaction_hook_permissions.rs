//! The permission rules of the user are matched against the rewritten command. This file covers
//! that the ones written for the original command still apply to it, without reading any settings.

mod common;

use common::{Sandbox, answer};

/// The documented matching of a `Bash(...)` deny or ask rule: it applies when any subcommand
/// matches it, exactly or, with ` *` at its end, by its start.
fn matches(rule: &str, command: &str) -> bool {
    command
        .split(['&', '|', ';', '\n'])
        .map(str::trim)
        .any(|part| match rule.strip_suffix(" *") {
            Some(start) => {
                let rest = part.strip_prefix(start);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
            }
            None => part == rule,
        })
}

fn rewritten(sandbox: &Sandbox, command: &str) -> String {
    let answer = answer(&sandbox.call(command, "open"));
    let output = &answer["hookSpecificOutput"];
    // An `allow` would skip the confirmation of the user.
    assert!(output.get("permissionDecision").is_none());
    let command = &output["updatedInput"]["command"];
    command.as_str().unwrap().to_owned()
}

#[test]
fn deny_and_ask_rules_for_the_command_match_the_rewritten_one() {
    let sandbox = Sandbox::new("permission-rules");
    for (command, rules) in [
        ("git log -20", ["git log *", "git log -20", "git *"]),
        ("git status", ["git status *", "git status", "git *"]),
        ("ls -la sub", ["ls *", "ls -la sub", "ls -la *"]),
        (
            "git -C sub log",
            ["git -C *", "git -C sub log", "git -C sub *"],
        ),
        ("  git log -3 ", ["git log *", "git log -3", "git *"]),
    ] {
        let rewritten = rewritten(&sandbox, command);
        // Whole and last: a quoted argument of the compactor would not be a subcommand.
        let original = format!(" || {}", command.trim());
        assert!(rewritten.ends_with(&original), "{rewritten}");
        for rule in rules {
            assert!(matches(rule, command), "{rule} is for {command}");
            assert!(matches(rule, &rewritten), "{rule} misses {rewritten}");
        }
        assert!(!matches("git push *", &rewritten));
    }
}

/// The original command is there for the rules, and runs only when the compactor fails.
#[cfg(unix)]
#[test]
fn the_command_runs_once_unless_the_compactor_fails() {
    let mut sandbox = Sandbox::new("permission-run");
    sandbox.write("open/sub/file", "");
    let compactor = sandbox.path("compactor");
    for (script, expected) in [
        (
            "#!/bin/sh\necho compacted\nexec \"$@\"\n",
            "compacted\nfile\n",
        ),
        ("#!/bin/sh\nexit 3\n", "file\n"),
    ] {
        sandbox.write("compactor", script);
        common::make_executable(compactor.as_ref());
        sandbox.set("--compactor-sha256", &common::sha256(&compactor));
        let output = std::process::Command::new("sh")
            .args(["-c", &rewritten(&sandbox, "ls sub")])
            .current_dir(sandbox.path("open"))
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    }
}

/// The compactor runs the command, its file is moved away, and only then it fails: a second run
/// would write the file again.
#[cfg(unix)]
#[test]
fn a_command_that_writes_is_not_repeated_when_the_compactor_fails_after_it() {
    let mut sandbox = Sandbox::new("permission-write");
    let folder = sandbox.path("open");
    let run = |program: &str, args: &[&str]| {
        let mut command = std::process::Command::new(program);
        common::without_git_variables(&mut command);
        let output = command.args(args).current_dir(&folder);
        let output = output.output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    run("git", &["init", "-q"]);
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = ["-c", "commit.gpgsign=false", "commit", "-qm", "one"];
    run(
        "git",
        &[&identity[..], &commit, &["--allow-empty"]].concat(),
    );

    let script = "#!/bin/sh\n\"$@\"\nmv report.txt first.txt\nexit 3\n";
    sandbox.write("compactor", script);
    let compactor = sandbox.path("compactor");
    common::make_executable(compactor.as_ref());
    sandbox.set("--compactor-sha256", &common::sha256(&compactor));
    for command in [
        "git log -1 --output=report.txt",
        "git log -1 --output report.txt",
        "git log -1 --decorate-refs -- --output=report.txt",
    ] {
        for file in ["report.txt", "first.txt"] {
            let _ = std::fs::remove_file(sandbox.root.join("open").join(file));
        }
        // No answer leaves the command as it was written.
        let output = sandbox.call(command, "open");
        let given = if output.stdout.is_empty() {
            command.to_owned()
        } else {
            rewritten(&sandbox, command)
        };
        run("sh", &["-c", &given]);
        let wrote = |file: &str| sandbox.root.join("open").join(file).exists();
        let times = usize::from(wrote("report.txt")) + usize::from(wrote("first.txt"));
        assert_eq!(times, 1, "{given}");
    }
}

#[test]
fn a_command_that_may_write_is_left_as_it_is() {
    let sandbox = Sandbox::new("permission-may-write");
    for command in [
        "git log -1 --output=report.txt",
        "git log -1 --output report.txt",
        "git log -1 --decorate-refs -- --output=report.txt",
        "git -C sub log --output=report.txt",
        "git log --ext-diff",
        "git status --unknown",
    ] {
        sandbox.unchanged(command, "open", "Refused(NotRepeatable)");
    }
}
