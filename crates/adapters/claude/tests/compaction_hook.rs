//! Runs the real program against folders of its own. Nothing here reads the settings of a tool.
//! This file covers what is rewritten and how policy, options and input are taken.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{
    POLICY, Sandbox, answer, assert_unchanged, link, payload, replaced, run, sha256, text,
};
use serde_json::json;

#[test]
fn a_listed_command_goes_through_the_compactor_and_keeps_its_other_fields() {
    let sandbox = Sandbox::new("listed");
    let compactor = env!("CARGO_BIN_EXE_ads-compaction-hook");
    assert_eq!(
        answer(&sandbox.call("git log -20", "open")),
        json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {
                "command": format!("'{compactor}' git log -20"),
                "description": "d",
                "timeout": 5000,
            },
        }})
    );
    for command in ["git status", "ls -la sub", "git -C sub log --format=%h"] {
        sandbox.rewritten(command, "open");
    }
}

#[test]
fn a_compactor_that_changed_since_the_scan_is_not_run() {
    let mut sandbox = Sandbox::new("changed");
    let compactor = sandbox.path("compactor.exe");
    fs::copy(env!("CARGO_BIN_EXE_ads-compaction-hook"), &compactor).unwrap();
    sandbox.set("--compactor", &compactor);
    let answered = answer(&sandbox.call("git status", "open"));
    assert_eq!(
        answered["hookSpecificOutput"]["updatedInput"]["command"],
        format!("'{compactor}' git status")
    );
    let mut binary = fs::read(&compactor).unwrap();
    binary.push(0);
    fs::write(&compactor, binary).unwrap();
    sandbox.unchanged("git status", "open", "Compactor");
}

#[test]
fn the_shipped_policy_changes_nothing() {
    let sandbox = Sandbox::new("shipped");
    fs::write(sandbox.root.join("policy.toml"), POLICY).unwrap();
    sandbox.unchanged("git status", "open", "Refused(RoleDisabled)");
}

#[test]
fn another_role_changes_nothing() {
    let mut sandbox = Sandbox::new("role");
    sandbox.set("--role", "reviewer");
    sandbox.unchanged("git status", "open", "Refused(RoleDisabled)");
}

#[test]
fn diffs_are_never_rewritten_even_when_the_policy_includes_them() {
    let sandbox = Sandbox::new("diffs");
    for include in ["include_diffs = false", "include_diffs = true"] {
        let text = replaced(
            POLICY,
            "enabled_roles = []",
            "enabled_roles = [\"executor\"]",
        );
        let text = replaced(&text, "include_diffs = false", include);
        fs::write(sandbox.root.join("policy.toml"), text).unwrap();
        for command in [
            "git diff",
            "git -C sub diff HEAD~1",
            "git log -p",
            "git status -v",
        ] {
            sandbox.unchanged(command, "open", "Refused(Diff)");
        }
        sandbox.unchanged("git status && git diff", "open", "Refused(Unrecognized)");
        sandbox.unchanged("git show", "open", "Refused(Unrecognized)");
        sandbox.rewritten("git log -3", "open");
    }
}

#[test]
fn an_argument_named_status_does_not_make_the_command_git_status() {
    let sandbox = Sandbox::new("subcommand");
    let text = replaced(
        POLICY,
        "enabled_roles = []",
        "enabled_roles = [\"executor\"]",
    );
    let listed = "commands = [\"git status\", \"git log\", \"ls\"]";
    let text = replaced(&text, listed, "commands = [\"git log\"]");
    fs::write(sandbox.root.join("policy.toml"), text).unwrap();
    fs::create_dir_all(sandbox.root.join("open/status")).unwrap();
    let place = PathBuf::from(sandbox.path("open/link"));
    link(&PathBuf::from(sandbox.path("open/sub")), &place);
    for command in ["git log status", "git -C status log"] {
        sandbox.rewritten(command, "open");
    }
}

#[test]
fn a_file_the_system_cannot_run_is_not_a_compactor() {
    let mut sandbox = Sandbox::new("compactor");
    sandbox.set("--compactor", &sandbox.path("policy.toml"));
    sandbox.unchanged("git status", "open", "Compactor");

    let script = sandbox.root.join("compactor-script");
    fs::write(&script, "#!/bin/sh\nexec \"$@\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    sandbox.set("--compactor", &text(&script));
    sandbox.set("--compactor-sha256", &sha256(&text(&script)));
    answer(&sandbox.call("git status", "open"));
}

#[test]
fn malformed_input_changes_nothing() {
    let sandbox = Sandbox::new("malformed");
    let cwd = sandbox.path("open");
    let without = |pointer: &str, key: &str| {
        let mut payload = payload("git status", &cwd);
        let object = payload.pointer_mut(pointer).unwrap();
        object.as_object_mut().unwrap().remove(key);
        payload.to_string().into_bytes()
    };
    let mut number = payload("git status", &cwd);
    number["tool_input"]["command"] = json!(1);
    let mut list = payload("git status", &cwd);
    list["tool_input"] = json!(["git status"]);
    let whole = payload("git status", &cwd).to_string().into_bytes();
    for input in [
        Vec::new(),
        b"git status".to_vec(),
        b"null".to_vec(),
        b"[]".to_vec(),
        b"\xff\xfe".to_vec(),
        whole[..whole.len() - 1].to_vec(),
        [whole.as_slice(), b"{}"].concat(),
        number.to_string().into_bytes(),
        list.to_string().into_bytes(),
        without("", "cwd"),
        without("", "tool_name"),
        without("", "tool_input"),
        without("/tool_input", "command"),
    ] {
        assert_unchanged(&sandbox.send(&input), "Input");
    }
    // Valid JSON over the limit, read to its end so that the writer does not fail.
    let large = [whole, vec![b' '; 2 << 20]].concat();
    assert_unchanged(&sandbox.send(&large), "Input");
}

#[test]
fn other_events_and_tools_change_nothing() {
    let sandbox = Sandbox::new("other-tools");
    for (key, value) in [
        ("hook_event_name", "PostToolUse"),
        ("tool_name", "PowerShell"),
    ] {
        let mut payload = payload("git status", &sandbox.path("open"));
        payload[key] = json!(value);
        assert_unchanged(&sandbox.send(payload.to_string().as_bytes()), "NotShell");
    }
}

#[test]
fn a_bad_configuration_changes_nothing() {
    let missing = |sandbox: &Sandbox| sandbox.path("missing");
    for (option, reason) in [
        ("--policy", "Policy"),
        ("--instructions", "Instructions"),
        ("--compactor", "Compactor"),
    ] {
        let mut sandbox = Sandbox::new("configuration");
        for value in [
            missing(&sandbox),
            "Cargo.toml".to_owned(),
            sandbox.path("open"),
        ] {
            sandbox.set(option, &value);
            sandbox.unchanged("git status", "open", reason);
        }
    }
    let sandbox = Sandbox::new("configuration-text");
    fs::write(
        sandbox.root.join("instructions.toml"),
        "restricted_paths = []",
    )
    .unwrap();
    sandbox.unchanged("git status", "open", "Instructions");
    fs::write(sandbox.root.join("policy.toml"), "enabled_roles = 1").unwrap();
    sandbox.unchanged("git status", "open", "Policy");
}

#[test]
fn bad_options_change_nothing() {
    let mut sandbox = Sandbox::new("options");
    let input = payload("git status", &sandbox.path("open")).to_string();
    let args: Vec<&str> = sandbox
        .options
        .iter()
        .flat_map(|(name, value)| [*name, value.as_str()])
        .collect();
    let (without_work, _) = args.split_at(args.len() - 2);
    let unknown = [&args[..], &["--other", "x"]].concat();
    let repeated = [&args[..], &["--role", "executor"]].concat();
    for args in [
        &[][..],
        &args[2..],
        &args[..args.len() - 1],
        &unknown,
        &repeated,
    ] {
        assert_unchanged(&run(args, input.as_bytes()), "Arguments");
    }
    let reason = "Refused(UnknownWorkFolders)";
    assert_unchanged(&run(without_work, input.as_bytes()), reason);
    sandbox.set("--role", "unknown");
    sandbox.unchanged("git status", "open", "Arguments");
}
