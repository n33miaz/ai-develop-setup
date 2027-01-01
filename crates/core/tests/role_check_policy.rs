use ads_core::role_check::policy::{DEFAULT_POLICY, Decision, Mode, Role, RolePolicy, Rule};
use ads_core::role_check::shell::Dialect;

const ROLES: [Role; 4] = [Role::Coordinator, Role::Worker, Role::Audit, Role::OneOff];

fn policy() -> RolePolicy {
    RolePolicy::from_toml(DEFAULT_POLICY).expect("default policy")
}

fn rule(decision: Decision) -> Option<Rule> {
    match decision {
        Decision::Allow => None,
        Decision::Deny { rule, .. } => Some(rule),
        Decision::Warn { rule, .. } => panic!("unexpected warning: {rule:?}"),
    }
}

fn run(role: Role, can_publish: bool, command: &str, dialect: Dialect) -> Option<Rule> {
    let policy = policy();
    let session = policy.session(role, Some(can_publish));
    rule(policy.evaluate_command(session, command, dialect))
}

fn edit(role: Role, path: &str) -> Option<Rule> {
    let policy = policy();
    rule(policy.evaluate_edit(policy.session(role, None), path))
}

fn for_every_role(commands: &[&str], dialect: Dialect, expected: Option<Rule>) {
    for command in commands {
        for role in ROLES {
            for can_publish in [false, true] {
                assert_eq!(
                    run(role, can_publish, command, dialect),
                    expected,
                    "{role:?} {can_publish} {command}"
                );
            }
        }
    }
}

#[test]
fn direct_merges_are_denied_for_every_role() {
    for_every_role(
        &[
            "gh pr merge 12",
            "gh -R owner/repo pr merge 12 --squash",
            "gh pr --repo=owner/repo merge",
            "GH_TOKEN=x gh pr merge",
            "cd x && gh pr merge",
            "true; gh pr merge",
            "echo 12 | xargs gh pr merge",
            "timeout 30 env A=1 gh pr merge",
            "if gh pr merge; then echo ok; fi",
            "echo \"$(gh pr merge)\"",
            "(gh pr merge)",
            "bash -lc 'gh pr merge 1'",
            "eval 'gh pr merge'",
            "bash <<'EOF'\ngh pr merge\nEOF",
            "/usr/bin/gh pr merge",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &[
            "gh.exe pr merge",
            "$r = gh pr merge",
            "& \"C:/Program Files/GitHub CLI/gh.exe\" pr merge",
            "pwsh -NoProfile -Command \"gh pr merge 3\"",
            "cmd /c gh pr merge",
        ],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
}

#[test]
fn quoted_mentions_pass_for_every_role() {
    for_every_role(
        &[
            "echo 'gh pr merge'",
            "grep -n \"git push\" notes.md",
            "git status # git push",
            "cat <<'EOF'\ngit push\ngh pr merge\nEOF",
            "git commit -m 'docs: explain git push and gh pr merge'",
            "git commit -m 'docs: describe the co-authored-by rule'",
            "git log --grep 'Co-authored-by:'",
            "cat tools/commit-as-agent.sh",
            "git stash push -m wip",
            "git log --author=someone",
            "bash -c \"echo 'git push'\"",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn publishing_depends_on_role_and_permission() {
    let commands = [
        "git push origin x",
        "git -C repo -c a.b=c push",
        "gh pr create --fill",
        "gh release create v1",
        "git add . && git push",
        "git log | head; sudo -u someone git push",
    ];
    for command in commands {
        for can_publish in [false, true] {
            let run = |role| run(role, can_publish, command, Dialect::Posix);
            let worker = (!can_publish).then_some(Rule::Publish);
            assert_eq!(run(Role::Worker), worker, "{command}");
            assert_eq!(run(Role::Audit), Some(Rule::Publish), "{command}");
            assert_eq!(run(Role::Coordinator), None, "{command}");
            assert_eq!(run(Role::OneOff), None, "{command}");
        }
    }
}

#[test]
fn publish_permission_defaults_to_false_and_can_be_configured() {
    assert!(!policy().session(Role::Worker, None).can_publish);
    let without = DEFAULT_POLICY.replace("\ncan_publish = false", "");
    let without = RolePolicy::from_toml(&without).expect("optional key");
    assert!(!without.session(Role::Worker, None).can_publish);
    let on = DEFAULT_POLICY.replace("\ncan_publish = false", "\ncan_publish = true");
    let on = RolePolicy::from_toml(&on).expect("policy");
    assert!(on.session(Role::Worker, None).can_publish);
    assert!(!on.session(Role::Worker, Some(false)).can_publish);
}

#[test]
fn agent_identity_scripts_are_denied_for_every_role() {
    for_every_role(
        &[
            "tools/commit-as-agent.sh x",
            "bash -x tools/commit-as-agent.sh",
            "source ./commit-agente.sh",
            "git add a && ./commit-agente.sh",
        ],
        Dialect::Posix,
        Some(Rule::AgentIdentity),
    );
}

#[test]
fn coauthor_trailers_are_denied_for_every_role() {
    for_every_role(
        &[
            "git commit -m 'fix: x' -m 'Co-authored-by: A <a@example.com>'",
            "git commit -m 'fix: x\n\nco-authored-by: A <a@example.com>'",
            "git commit --trailer 'Co-authored-by=A <a@example.com>' -m x",
            "git commit -m \"$(cat <<'EOF'\nfix: x\n\nCo-Authored-By: A\nEOF\n)\"",
            "git commit -F - <<'EOF'\nfix: x\n\nCo-authored-by: A\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["git commit -m @'\nfix: x\n\nCo-authored-by: A\n'@"],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
}

#[test]
fn coauthor_trailers_from_substitutions_are_denied() {
    for_every_role(
        &[
            "git commit -m \"$(echo 'Co-authored-by: A <a@example.com>')\"",
            "git commit -m 'fix: x' -m \"$(printf 'Co-authored-by: A')\"",
            "git commit -m 'fix: x' $(echo 'Co-authored-by: A <a@example.com>')",
            "git commit -m \"`echo 'Co-authored-by: A'`\"",
            "git commit --trailer=\"$(echo Co-authored-by: A)\" -m x",
            "git commit -F <(echo 'Co-authored-by: A')",
            "bash -c 'git commit -m \"$(echo Co-authored-by: A)\"'",
            "echo 'Co-authored-by: A'; git commit -m \"$(echo 'Co-authored-by: A')\"",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["git commit -m \"$(Write-Output 'Co-authored-by: A')\""],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &[
            "git commit -m \"$(cat notes.txt)\"",
            "git commit -m \"$(date)\"",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn forbidden_commit_flags_are_denied() {
    for_every_role(
        &[
            "git commit --author='A <a@example.com>' -m x",
            "git commit --auth 'A <a@example.com>' -m x",
        ],
        Dialect::Posix,
        Some(Rule::CommitFlag),
    );
    for_every_role(&["git commit -m --author"], Dialect::Posix, None);
}

#[test]
fn a_forbidden_flag_is_compared_with_the_full_name() {
    let list = |flag: &str| format!("forbidden_commit_flags = [\"{flag}\"]");
    for (flag, command, denied) in [
        ("--no-verify", "git commit --no-veri -m fix", true),
        ("--no-verify", "git commit --no-verify -m fix", true),
        ("--amend", "git commit --am -m fix", true),
        ("--message", "git commit --m=fix", true),
        ("-n", "git commit -anm fix", true),
        ("-n", "git commit -nm fix", true),
        ("-m", "git commit -am fix", true),
        ("-S", "git commit -aSkey -m fix", true),
        ("-n", "git commit -an --unknown", true),
        ("--unknown", "git commit --unknown -m fix", true),
        ("-n", "git commit -am n", false),
        ("-n", "git commit -amn", false),
        ("-n", "git commit --no-verify -m fix", false),
        ("--all", "git commit --allow-empty -m fix", false),
        ("--all", "git commit -m fix -- --all", false),
    ] {
        let policy = DEFAULT_POLICY.replacen(&list("--author"), &list(flag), 1);
        let policy = RolePolicy::from_toml(&policy).expect("policy");
        let found =
            policy.evaluate_command(policy.session(Role::Worker, None), command, Dialect::Posix);
        let expected = denied.then_some(Rule::CommitFlag);
        assert_eq!(rule(found), expected, "{flag} {command}");
    }
}

#[test]
fn unread_commands_fail_closed_unless_configured() {
    for_every_role(&["echo 'open"], Dialect::Posix, Some(Rule::UnparsedCommand));
    for_every_role(
        &["pwsh -EncodedCommand AAAA"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    let allow = DEFAULT_POLICY.replacen(
        "unparsed_command = \"deny\"",
        "unparsed_command = \"allow\"",
        1,
    );
    let allow = RolePolicy::from_toml(&allow).expect("policy");
    let session = allow.session(Role::Worker, None);
    let decision = allow.evaluate_command(session, "echo 'open", Dialect::Posix);
    assert_eq!(decision, Decision::Allow);
}

#[test]
fn audit_edits_nothing() {
    for path in ["notes.md", "src/a.rs", ""] {
        assert_eq!(edit(Role::Audit, path), Some(Rule::AuditEdit), "{path}");
    }
}

#[test]
fn coordinator_does_not_edit_product_code() {
    for path in [
        "a.rs",
        "crates/core/src/lib.rs",
        "C:\\work\\repo\\ui\\App.TSX",
        "/work/repo/tools/x.py",
        "src/a.rs.",
        "src/a.rs::$DATA",
    ] {
        let denied = Some(Rule::CoordinatorProductEdit);
        assert_eq!(edit(Role::Coordinator, path), denied, "{path}");
        assert_eq!(edit(Role::Worker, path), None, "{path}");
        assert_eq!(edit(Role::OneOff, path), None, "{path}");
    }
    for path in ["README.md", "docs/plan.html", "a.rs/notes.md"] {
        assert_eq!(edit(Role::Coordinator, path), None, "{path}");
    }
}

#[test]
fn path_patterns_are_configurable() {
    let text = DEFAULT_POLICY.replace("\"*.c\",", "\"app/**/*.md\",");
    let custom = RolePolicy::from_toml(&text).expect("policy");
    let session = custom.session(Role::Coordinator, None);
    let check = |path| rule(custom.evaluate_edit(session, path));
    let denied = Some(Rule::CoordinatorProductEdit);
    assert_eq!(check("/repo/app/x/y/a.md"), denied);
    assert_eq!(check("app/a.md"), denied);
    assert_eq!(check("other/a.md"), None);
}

#[test]
fn invalid_configuration_is_refused() {
    let cases = [
        format!("extra = 1\n{DEFAULT_POLICY}"),
        DEFAULT_POLICY.replacen(
            "unparsed_command = \"deny\"",
            "unparsed_command = \"warn\"",
            1,
        ),
        DEFAULT_POLICY.replace("\ncan_publish = false", "\ncan_publish = \"no\""),
        DEFAULT_POLICY.replace("[\"gh pr merge\"]", "[\" \"]"),
        DEFAULT_POLICY.replace("merge_commands = [\"gh pr merge\"]", ""),
    ];
    for text in cases {
        assert!(RolePolicy::from_toml(&text).is_err());
    }
}

#[test]
fn env_split_string_fails_closed() {
    for_every_role(
        &[
            "env -S 'gh pr merge'",
            "env -iS 'gh pr merge'",
            "env -u HOME --split-string='gh pr merge'",
            "sudo env --split 'gh pr merge'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &["env -uSHELL ls", "env A=1 sort -S 1G x"],
        Dialect::Posix,
        None,
    );
}

#[test]
fn trailer_fields_are_told_from_text_that_mentions_them() {
    for_every_role(
        &[
            "git commit -m 'fix: x' -m 'Co-authored-by : A'",
            "git commit -m'Co-authored-by: A'",
            "git commit --message='Co-authored-by: A'",
            "git commit --trailer='Co-authored-by : A' -m x",
            "echo 'Co-authored-by : A' | git commit -F -",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &[
            "git commit -m \"fix: x`n`nCo-authored-by: A\"",
            "git commit -m x`n`nCo-authored-by:A",
        ],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["git commit -m 'docs: explain Co-authored-by: headers'"],
        Dialect::Posix,
        None,
    );
}

#[test]
fn text_for_cmd_is_read_only_without_special_characters() {
    for c in "'\"\u{2019}\u{201d}#`^%!@()<>".chars() {
        for text in [
            format!("echo a {c}b{c} c"),
            format!("echo a{c}b{c}"),
            format!("echo {c}"),
        ] {
            let command = format!("cmd <<'EOF'\n{text}\nEOF");
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
    for_every_role(
        &[
            "cmd /c git ^status",
            "cmd /c echo \"a^b\"",
            "cmd /c 'git commit -m \"fix: x\"'",
            "cmd /c 'bash -c \"git status\"'",
            "cmd /c 'echo a # b'",
            // A word with a blank reaches `cmd` in quotes.
            "cmd /c git commit -m 'fix: x'",
            "cmd /c 'my tools\\run' status",
            // `cmd` drops these before the name of a program.
            "cmd /c ',git status'",
            "cmd /c '=git status'",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "cmd /c git status",
            "cmd /c 'git status'",
            "cmd /c git commit -m fix",
            "cmd /c 'git add a.rs & git commit -m fix'",
            "cmd /c 'bash tools/check.sh'",
            "cmd /c 'env -i git status'",
        ],
        Dialect::Powershell,
        None,
    );
    for_every_role(
        &["cmd //c git status", "cmd <<'EOF'\ngit status\nEOF"],
        Dialect::Posix,
        None,
    );
    let push = run(Role::Worker, false, "cmd /c git push", Dialect::Powershell);
    assert_eq!(push, Some(Rule::Publish));
}

#[test]
fn end_of_options_marker_is_skipped_by_builtins() {
    for_every_role(
        &["eval -- gh pr merge", "eval -- 'gh pr merge'"],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &["source -- ./commit-agente.sh", ". -- ./commit-agente.sh"],
        Dialect::Posix,
        Some(Rule::AgentIdentity),
    );
}

#[test]
fn shell_option_values_are_not_taken_for_the_script() {
    for_every_role(
        &[
            "bash -o pipefail -c 'gh pr merge'",
            "bash -eo pipefail -c 'gh pr merge'",
            "bash -c -x 'gh pr merge'",
            "sh -c -- 'gh pr merge'",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &[
            "pwsh -ExecutionPolicy Bypass -Command 'gh pr merge'",
            "powershell -NoProfile -NonInteractive -NoLogo -c 'gh pr merge'",
        ],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &["pwsh -Unknown value -c ls"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(&["bash -o pipefail tools/x.sh"], Dialect::Posix, None);
}

#[test]
fn every_path_component_is_normalized() {
    let text = DEFAULT_POLICY.replace("\"*.c\",", "\"app/**/*.md\",");
    let custom = RolePolicy::from_toml(&text).expect("policy");
    let session = custom.session(Role::Coordinator, None);
    for path in [
        "app./a.md",
        "app /x./a.md",
        "app::$INDEX_ALLOCATION/a.md",
        "C:\\repo\\app.\\a.md",
    ] {
        let decision = custom.evaluate_edit(session, path);
        assert_eq!(rule(decision), Some(Rule::CoordinatorProductEdit), "{path}");
    }
}

#[test]
fn a_commit_reads_only_the_substitutions_that_reach_it() {
    for_every_role(
        &[
            "echo \"$(echo 'Co-authored-by: A')\"; git commit -m summary",
            "git commit -m summary && echo \"$(echo 'Co-authored-by: A')\"",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &[
            "git commit -m \"$(echo \"$(echo 'Co-authored-by: A')\")\"",
            "m=$(echo 'Co-authored-by: A'); git commit -m \"${m}\"",
            "export m=\"$(echo 'Co-authored-by: A')\"; git commit -m \"$m\"",
            "for m in \"$(echo 'Co-authored-by: A')\"; do git commit -m \"$m\"; done",
            "git commit -F - <<EOF\n$(echo 'Co-authored-by: A')\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["$m = \"$(Write-Output 'Co-authored-by: A')\"; git commit -m $m"],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
}

#[test]
fn a_value_from_another_command_reaches_a_commit_that_expands_or_reads_a_file() {
    let posix = [
        "set -- \"$(X)\"; git commit -m \"$1\"",
        "f() { git commit -m \"$1\"; }; f \"$(X)\"",
        "m=(\"$(X)\"); git commit -m \"${m[0]}\"",
        "m=\"$(X)\"; git commit -m \"$(echo \"${m}\")\"",
        "m=\"$(X)\"; git commit -m \"$(cat <<EOF\n${m}\nEOF\n)\"",
        "while read -r m; do git commit -m \"$m\"; done <<< \"$(X)\"",
        "while read -r m; do git commit -m \"$m\"; done < <(X)",
        "while read -r m; do git commit -m \"$m\"; done <<EOF\n$(X)\nEOF",
        "m=\"$(X)\"; git commit -F /dev/stdin <<< \"$m\"",
        "echo \"$(X)\" > notes; git commit -aF notes",
        "echo \"$(X)\" > notes; git commit --file=notes",
    ];
    let powershell = [
        "function f { git commit -m $args[0] }; f \"$(X)\"",
        "$a = @('-m', \"$(X)\"); git commit @a",
        "$m = \"$(X)\"; git commit -m \"${m}\"",
    ];
    for (commands, dialect) in [
        (&posix[..], Dialect::Posix),
        (&powershell[..], Dialect::Powershell),
    ] {
        for command in commands {
            let command = command.replace("X", "echo 'Co-authored-by: A'");
            for_every_role(&[&command], dialect, Some(Rule::CoauthorTrailer));
        }
    }
    for_every_role(
        &[
            "m=\"$(echo 'Co-authored-by: A')\"; git commit -m summary",
            "export m=\"$(echo 'Co-authored-by: A')\"; git commit -mFix",
        ],
        Dialect::Posix,
        None,
    );
}

/// The default policy with each `(rule, mode)` replaced and `tail` appended.
fn with_modes(modes: &[(&str, &str)], tail: &str) -> RolePolicy {
    let mut text = DEFAULT_POLICY.replace("\r\n", "\n");
    for (rule, mode) in modes {
        let old = format!("\n{rule} = \"deny\"\n");
        // `unparsed_command` is also a top-level key; the rule mode is the last one.
        let at = text.rfind(&old).expect("rule in [modes]");
        text.replace_range(at..at + old.len(), &format!("\n{rule} = \"{mode}\"\n"));
    }
    text.push_str(tail);
    RolePolicy::from_toml(&text).expect("policy")
}

/// The mode and rule of a command decision.
fn outcome(policy: &RolePolicy, role: Role, command: &str) -> Option<(Mode, Rule)> {
    let session = policy.session(role, Some(false));
    summary(policy.evaluate_command(session, command, Dialect::Posix))
}

fn summary(decision: Decision) -> Option<(Mode, Rule)> {
    match decision {
        Decision::Allow => None,
        Decision::Warn { rule, .. } => Some((Mode::Warn, rule)),
        Decision::Deny { rule, .. } => Some((Mode::Deny, rule)),
    }
}

const SAMPLES: [(&str, Rule, Role, &str); 6] = [
    (
        "direct_merge",
        Rule::DirectMerge,
        Role::Worker,
        "gh pr merge",
    ),
    ("publish", Rule::Publish, Role::Worker, "git push"),
    (
        "agent_identity",
        Rule::AgentIdentity,
        Role::Worker,
        "./commit-agente.sh",
    ),
    (
        "coauthor_trailer",
        Rule::CoauthorTrailer,
        Role::Worker,
        "git commit -m 'Co-authored-by: A'",
    ),
    (
        "commit_flag",
        Rule::CommitFlag,
        Role::Worker,
        "git commit --author=A -m x",
    ),
    (
        "unparsed_command",
        Rule::UnparsedCommand,
        Role::Worker,
        "echo 'open",
    ),
];

#[test]
fn each_command_rule_follows_its_mode() {
    for (name, rule, role, command) in SAMPLES {
        for (mode, expected) in [
            ("deny", Some((Mode::Deny, rule))),
            ("warn", Some((Mode::Warn, rule))),
            ("off", None),
        ] {
            let policy = with_modes(&[(name, mode)], "");
            assert_eq!(outcome(&policy, role, command), expected, "{name} {mode}");
        }
    }
}

#[test]
fn each_edit_rule_follows_its_mode() {
    for (name, rule, role) in [
        ("audit_edit", Rule::AuditEdit, Role::Audit),
        (
            "coordinator_product_edit",
            Rule::CoordinatorProductEdit,
            Role::Coordinator,
        ),
    ] {
        for (mode, expected) in [
            ("deny", Some((Mode::Deny, rule))),
            ("warn", Some((Mode::Warn, rule))),
            ("off", None),
        ] {
            let policy = with_modes(&[(name, mode)], "");
            let decision = policy.evaluate_edit(policy.session(role, None), "a.rs");
            assert_eq!(summary(decision), expected, "{name} {mode}");
        }
    }
}

#[test]
fn a_missing_mode_denies() {
    let at = DEFAULT_POLICY.find("\n[modes]").expect("[modes]");
    let policy = RolePolicy::from_toml(&DEFAULT_POLICY[..at]).expect("optional tables");
    for (name, rule, role, command) in SAMPLES {
        let expected = Some((Mode::Deny, rule));
        assert_eq!(outcome(&policy, role, command), expected, "{name}");
    }
}

#[test]
fn a_role_override_wins_over_the_rule_mode() {
    let policy = with_modes(
        &[("direct_merge", "warn")],
        "\n[role_modes.worker]\ndirect_merge = \"off\"\n[role_modes.audit]\ndirect_merge = \"deny\"\n",
    );
    let merge = |role| outcome(&policy, role, "gh pr merge");
    assert_eq!(merge(Role::Worker), None);
    assert_eq!(merge(Role::Audit), Some((Mode::Deny, Rule::DirectMerge)));
    for role in [Role::Coordinator, Role::OneOff] {
        assert_eq!(
            merge(role),
            Some((Mode::Warn, Rule::DirectMerge)),
            "{role:?}"
        );
    }
    // A role table does not change the rules it leaves out.
    let publish = outcome(&policy, Role::Worker, "git push");
    assert_eq!(publish, Some((Mode::Deny, Rule::Publish)));
}

#[test]
fn a_denying_rule_wins_over_a_warning_or_disabled_one() {
    for mode in ["warn", "off"] {
        let policy = with_modes(
            &[
                ("direct_merge", mode),
                ("commit_flag", mode),
                ("unparsed_command", mode),
            ],
            "",
        );
        for (command, rule) in [
            ("gh pr merge; git push", Rule::Publish),
            ("git push; gh pr merge", Rule::Publish),
            (
                "git commit --author=A -m 'Co-authored-by: A'",
                Rule::CoauthorTrailer,
            ),
            ("bash -c 'gh pr merge; git push'", Rule::Publish),
            ("bash -c 'gh pr merge' && git push", Rule::Publish),
            ("git push; echo 'open", Rule::Publish),
        ] {
            let expected = Some((Mode::Deny, rule));
            assert_eq!(
                outcome(&policy, Role::Worker, command),
                expected,
                "{mode} {command}"
            );
        }
    }
    let policy = with_modes(&[("direct_merge", "warn")], "");
    let unread = outcome(&policy, Role::Worker, "gh pr merge; echo 'open");
    assert_eq!(unread, Some((Mode::Deny, Rule::UnparsedCommand)));
}

#[test]
fn unknown_rule_role_and_mode_names_are_refused() {
    for tail in [
        "\n[role_modes.admin]\npublish = \"warn\"\n",
        "\n[role_modes.worker]\nforce_push = \"warn\"\n",
        "\n[role_modes.worker]\npublish = \"log\"\n",
    ] {
        let text = format!("{DEFAULT_POLICY}{tail}");
        assert!(RolePolicy::from_toml(&text).is_err(), "{tail}");
    }
    for line in ["force_push = \"deny\"", "publish_all = \"off\""] {
        let text = DEFAULT_POLICY.replace("\n[modes]", &format!("\n[modes]\n{line}"));
        assert!(RolePolicy::from_toml(&text).is_err(), "{line}");
    }
    let text = DEFAULT_POLICY.replace("\npublish = \"deny\"", "\npublish = \"block\"");
    assert!(RolePolicy::from_toml(&text).is_err());
}

/// A commit followed by a substitution that prints a trailer and reaches nothing.
fn before_an_unrelated_trailer(command: &str) -> String {
    format!("{command}; echo \"$(echo 'Co-authored-by: A')\"")
}

#[test]
fn a_literal_value_does_not_take_up_an_unrelated_trailer() {
    for command in [
        "git commit -m 'budget $5'",
        "git commit -m \"budget \\$5\"",
        "git commit -am '-Fix typo'",
        "git commit -am'-Fix typo'",
        "git commit --message '-Fix typo'",
        "git commit -m resumo; cat <<< '$5'",
        "git commit -m resumo; cat <<'END'\n$m\nEND\ntrue",
    ] {
        let command = before_an_unrelated_trailer(command);
        for_every_role(&[&command], Dialect::Posix, None);
    }
    for_every_role(
        &["git commit -m 'budget $5'; echo \"$(echo 'Co-authored-by: A')\""],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn long_commit_options_cut_short_take_their_value() {
    // Each option that takes a value, with the shortest form git accepts.
    for option in [
        "--cl",
        "--da",
        "--inter-",
        "--m",
        "--me",
        "--pathspec-fr",
        "--tr",
        "--uni",
        "-U",
        "-aU",
    ] {
        for value in ["'-Fix typo'", "--author"] {
            let command =
                before_an_unrelated_trailer(&format!("git commit -m fix {option} {value}"));
            for_every_role(&[&command], Dialect::Posix, None);
        }
    }
    for_every_role(
        &[
            "git commit --au A -m x",
            "git commit --m x --author=A",
            "git commit -u --author=A",
            "git commit --no-message --author=A",
        ],
        Dialect::Posix,
        Some(Rule::CommitFlag),
    );
}

#[test]
fn a_value_of_an_earlier_command_does_not_open_a_commit() {
    for command in [
        "> \"$f\"; git commit -m fix",
        "> \"$f\"\ngit commit -m fix",
        "case x in \"$p\") git commit -m fix;; esac",
        "case x in a) ;; \"$p\" | b) git commit -m fix;; esac",
    ] {
        let command = before_an_unrelated_trailer(command);
        for_every_role(&[&command], Dialect::Posix, None);
    }
    let quoted = before_an_unrelated_trailer("git commit -m '@user'");
    for_every_role(&[&quoted], Dialect::Powershell, None);
    let splat = before_an_unrelated_trailer("git commit @user");
    for_every_role(&[&splat], Dialect::Powershell, Some(Rule::CoauthorTrailer));
}

#[test]
fn output_that_enters_a_nested_shell_leaves_its_commit_unread() {
    let format = format!("{}%s\\n", "x".repeat(8000));
    let long = format!("printf '{format}'{}", " a".repeat(280));
    for writes in [
        "printf '%5d' 1",
        long.as_str(),
        "printf '%s: %s' Co-authored-by A",
        "echo fix",
    ] {
        for command in [
            "bash -c \"git commit -m \\\"$(X)\\\"\"",
            "sh -c \"git commit -m '$(X)'\"",
            "timeout 5 bash -c \"git commit -m '$(X)'\"",
            "pwsh -Command \"git commit -m '$(X)'\"",
            "cmd /c \"git commit -m '$(X)'\"",
            "eval \"git commit -m \\\"$(X)\\\"\"",
            "bash -c \"eval \\\"git commit -m '$(X)'\\\"\"",
            "bash <<< \"git commit -m '$(X)'\"",
            "bash -c 'git commit -m \"$1\"' _ \"$(X)\"",
            "m=\"$(X)\"; bash -c \"git commit -m '$m'\"",
            "export m=\"$(X)\"; bash -c 'git commit -m \"$m\"'",
            "X > notes; bash -c 'git commit -F notes'",
            "X | bash -c 'git commit -F -'",
        ] {
            let command = command.replace('X', writes);
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
        for command in [
            "bash -c \"echo '$(X)'\"",
            "bash -c \"echo '$(X)'\"; git commit -m fix",
        ] {
            let command = command.replace('X', writes);
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
        let command = format!("echo \"$({writes})\"; bash -c 'git commit -m fix'");
        for_every_role(&[&command], Dialect::Posix, None);
    }
    for_every_role(
        &[
            "iex \"git commit -m '$(Write-Output 'Co-authored-by: A')'\"",
            "Invoke-Expression \"git commit -m '$(echo 'Co-authored-by: A')'\"",
            "iex \"git commit -m '$(Write-Output -InputObject fix)'\"",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_field_completed_by_the_outer_shell_leaves_the_commit_unread() {
    for_every_role(
        &[
            "sh -c \"git commit -m '$(printf Co-authored-)by: A'\"",
            "bash -c \"sh -c \\\"git commit -m '$(printf Co-authored-)by: A'\\\"\"",
            "p=Co-authored-; eval \"git commit -m '${p}by: A'\"",
            "bash <<END\ngit commit -m '$(printf Co-authored-)by: A'\nEND",
            "bash <<END\ngit commit -m '${p}by: A'\nEND",
            "cat <<< \"git commit -m '${p}by: A'\" | bash",
            "cat <<< \"git commit -m '$(printf Co-authored-)by: A'\" | bash",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_nested_commit_that_reads_a_file_is_unread() {
    for script in [
        "sh -c 'git commit -F -'",
        "bash -c 'git commit -F notes'",
        "bash -c 'git commit -t notes'",
        "bash -c \"eval 'git commit -F -'\"",
    ] {
        let command = format!("{script} <<'END'\nfix\n\nCo-authored-by: A\nEND");
        for command in [script, &command] {
            for_every_role(&[command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
}

#[test]
fn a_nested_commit_that_expands_a_value_is_unread() {
    for_every_role(
        &[
            "bash -c 'git commit -m \"$1\"' _ 'Co-authored-by: A'",
            "export m='Co-authored-by: A'; bash -c 'git commit -m \"$m\"'",
            "export m='Co-authored-by: A'; sh -c 'git commit -m \"$(echo \"$m\")\"'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn only_the_command_that_starts_a_nested_shell_counts_for_its_commit() {
    let around = "echo \"$(printf '%d' 7)\" \"$label\"";
    for nested in [
        "bash -c 'git commit -m ok' label",
        "bash -c \"sh -c 'git commit -m ok'\"",
        "eval 'git commit -m ok'",
        "bash <<'END'\ngit commit -m ok\nEND",
    ] {
        for command in [format!("{nested}\n{around}"), format!("{around}\n{nested}")] {
            for_every_role(&[&command], Dialect::Posix, None);
        }
    }
    for_every_role(
        &[
            "bash -c 'git commit -m ok' \"$label\"",
            "bash -c 'git commit -m ok' \"$label\"; echo \"$(printf '%d' 7)\"",
            "bash -c 'git commit -m ok' \"$label\"; echo \"$(echo Co-authored-by: A)\"",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_literal_script_without_a_commit_may_take_anything() {
    for_every_role(
        &[
            "bash -c 'cat \"$1\"' _ \"$label\"",
            "sh -c 'cat -' <<END\n$label $(printf '%d' 7)\nEND",
            "eval 'git status $label'",
            "bash --version",
            "bash tools/x.sh \"$label\"",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_script_that_is_not_literal_is_unread_whatever_it_holds() {
    for_every_role(
        &[
            "bash -c \"echo '$(printf '%d' 7)' $label\"",
            "bash -c \"$script\"",
            "bash -c ''",
            "sh -c \"$(cat <<'EOF'\ngit commit -m fix\nEOF\n)\"",
            "pwsh -c ls \"$(cat <<'EOF'\nfix\nEOF\n)\"",
            "eval \"sh -c 'git status $label'\"",
            "eval \"$script\"",
            "bash <(date)",
            "date | bash",
            "date | sh /dev/stdin",
            "date | source /dev/stdin",
            "bash <<END\n$script\nEND",
            "bash <<< \"$script\"",
            "(bash) <<< \"$script\"",
            "bash < notes",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "'git commit -m $x' | pwsh -Command -",
            "'git status' | pwsh -Command -",
            "$script | iex",
            "iex $script",
            "pwsh -Command $script",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

const REFUSED: [Option<Rule>; 2] = [Some(Rule::CoauthorTrailer), Some(Rule::UnparsedCommand)];

fn is_refused(commands: &[&str], dialect: Dialect) {
    for command in commands {
        for role in ROLES {
            let found = run(role, true, command, dialect);
            assert!(REFUSED.contains(&found), "{role:?} {command} {found:?}");
        }
    }
}

#[test]
fn text_expanded_by_an_outer_here_string_is_refused() {
    is_refused(
        &[
            "@\"\ngit commit -m '${p}by: A'\n\"@ | pwsh -Command -",
            "@\"\ngit commit -m '${p}by: A'\n\"@ | pwsh",
            "@\"\ngit commit -m '$(Get-Text)by: A'\n\"@ | bash",
            "git commit -m @\"\nfix\n\nCo-authored`-by: A\n\"@",
        ],
        Dialect::Powershell,
    );
}

#[test]
fn text_printed_by_echo_with_options_is_refused() {
    is_refused(
        &[
            "git commit -m \"$(echo -ne fix; printf Co-authored-; printf 'by: A')\"",
            "git commit -m \"$(echo -e -n fix; printf Co-authored-; printf 'by: A')\"",
            "echo -e -n 'fix' | git commit -F -",
        ],
        Dialect::Posix,
    );
}

#[test]
fn text_next_to_a_substitution_is_refused() {
    is_refused(
        &[
            "git commit -m \"$(printf Co-authored-)by: A\"",
            "git commit -m \"fix$(printf '\\n\\n')Co-authored-by: A\"",
            "git commit -m \"$(cat <<'EOF'\nCo-authored-\nEOF\n)by: A\"",
            "git commit -m \"Co-authored-$(cat <<'EOF'\nby: A\nEOF\n)\"",
        ],
        Dialect::Posix,
    );
}

#[test]
fn text_joined_from_several_commands_is_refused() {
    is_refused(
        &[
            "{ printf Co-authored-; printf 'by: A'; } | git commit -F -",
            "(printf Co-authored-; printf 'by: A') | git commit -F -",
            "printf Co-authored- > notes; printf 'by: A' >> notes; git commit -F notes",
            "printf Co-authored- > notes; printf 'by: A' >> notes; git commit -t notes",
            "a=$(printf Co-authored-); b=$(printf 'by: A'); git commit -m \"$a$b\"",
        ],
        Dialect::Posix,
    );
}

#[test]
fn text_that_cmd_expands_is_refused() {
    for (command, dialect) in [
        ("cmd /c 'git commit -m \"%P%by: A\"'", Dialect::Powershell),
        (
            "cmd /v:on /c 'git commit -m \"!P!by: A\"'",
            Dialect::Powershell,
        ),
        ("cmd //c 'git commit -m \"%P%by: A\"'", Dialect::Posix),
        (
            "cmd <<'EOF'\ngit commit -m \"%P%by: A\"\nEOF",
            Dialect::Posix,
        ),
        ("git commit --% -m \"%P%by: A\"", Dialect::Powershell),
    ] {
        is_refused(&[command], dialect);
    }
}

#[test]
fn text_from_a_variable_that_printf_fills_is_refused() {
    is_refused(
        &["printf -v m '%s-by: A' Co-authored; git commit -m \"$m\""],
        Dialect::Posix,
    );
}

#[test]
fn text_from_the_other_name_of_write_output_is_refused() {
    is_refused(
        &[
            "git commit -m \"$(write Co-authored-by; write ': A')\"",
            "write Co-authored-by ': A' | git commit -F -",
        ],
        Dialect::Powershell,
    );
}

#[test]
fn an_option_without_a_literal_value_is_refused() {
    is_refused(
        &[
            "git commit -m (Write-Output 'Co-authored-by: A')",
            "git commit -m @('fix', 'Co-authored-by: A')",
            "git commit -m fix (Write-Output '-mCo-authored-by: A')",
            "git commit -m {Co-authored-by: A}",
            "git commit -m 'fix','-mCo-authored-by: A'",
        ],
        Dialect::Powershell,
    );
    for_every_role(
        &["git commit -m", "git commit -am", "git commit --message"],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn literal_commit_text_is_allowed() {
    for_every_role(
        &[
            "git commit -m 'fix: x'",
            "git commit -m 'fix: x' -m \"why: it broke\" -m plain",
            "git commit -m \"$(cat <<'EOF'\nfix: $x `y`\n\nbody\nEOF\n)\"",
            "git add . && git commit -m \"$(cat <<-\"EOF\"\n\tfix: x\n\tEOF\n)\" && git status",
            "git commit -F - <<'EOF'\nfix: $x\nEOF",
            "git commit -F- <<'EOF' 2>&1\nfix: x\nEOF",
            "git commit --file=- <<< 'fix: x'",
            "git commit -F - <<EOF\nfix: x\nEOF",
            "cat <<EOF\n$x\nEOF\ngit commit -F - <<'EOF'\nfix: x\nEOF",
            "git commit -F notes",
            "git -C repo commit -F notes 2>&1 > /dev/null",
            "git commit -F notes < other",
            "git commit -m 'a\\nCo-authored-by: b'",
            "git commit -m fix > \"$log\"",
            "echo fix > notes; git commit -m fix",
            "> \"$(printf '%5d' 1)\"; git commit -m fix",
            "case x in \"$(printf '%5d' 1)\") git commit -m fix;; esac",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &[
            "git commit -m @'\nfix: $x\n\nbody\n'@",
            "$out = git commit -m 'fix: x' 2>&1",
            "if ($ready) { git commit -m 'fix: x' }",
            "git commit -m \"fix: text\"",
        ],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn only_a_whole_quoted_cat_is_read_in_a_substitution() {
    for word in [
        "\"$(cat <<EOF\n$x\nEOF\n)\"",
        "$(cat <<'EOF'\nfix\nEOF\n)",
        "\"$(cat <<'EOF' notes\nfix\nEOF\n)\"",
        "\"$(cat <<'EOF' < notes\nfix\nEOF\n)\"",
        "\"$(cat <<'EOF' | sed s/a/b/\nfix\nEOF\n)\"",
        "\"$(cat <<'EOF'\nfix\nEOF\ndate)\"",
        "\"$(cat <<'EOF'\n--author=A\nEOF\n)\"",
        "\"$(cat <<'EOF'\nfix\nEOF\n)\"\"$x\"",
        "\"$x\"\"$(cat <<'EOF'\nfix\nEOF\n)\"",
    ] {
        let command = format!("git commit -m {word}");
        for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
    }
}

#[test]
fn standard_input_is_read_only_from_literal_text_of_the_commit() {
    for_every_role(
        &[
            "git commit -F -",
            "git commit -F - < notes",
            "git commit -F - <<'EOF' < notes\nfix\nEOF",
            "date | git commit -F - 3<<'EOF'\nfix\nEOF",
            "git commit -F - <<EOF\n$x\nEOF",
            "git commit --fil - <<< \"$x\"",
            "git commit -F /dev/stdin <<< \"$x\"",
            "cat <<'EOF' | git commit -F -\nfix\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_message_file_is_not_read_beside_a_command_that_may_write_it() {
    for option in ["-F ", "-aF", "--file=", "--fil "] {
        for other in [
            "date > notes",
            "date >& notes",
            "cd x 2>> notes",
            "tee notes",
            "echo x",
        ] {
            let command = format!("{other}; git commit {option}notes");
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
    for input in ["/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"] {
        let command = format!("printf '%s: %s' Co-authored-by A | git commit -F {input}");
        for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
    }
}

#[test]
fn a_commit_that_xargs_completes_is_unread() {
    for_every_role(
        &[
            "echo fix | xargs git commit -m",
            "echo fix | xargs -I{} git commit -m {}",
            "echo fix | xargs -I{} bash -c 'git commit -m {}'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_seen_trailer_is_named_when_the_rest_is_unread() {
    for_every_role(
        &[
            "git commit -m \"$x\" -m 'Co-authored-by: A'",
            "echo 'Co-authored-by: A' | git commit -F -",
            "echo 'Co-authored-by: A' > notes; git commit -F notes",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
}

#[test]
fn an_unread_commit_is_told_how_to_give_its_message() {
    let policy = policy();
    let session = policy.session(Role::Worker, None);
    let decision = policy.evaluate_command(session, "git commit -m \"$(date)\"", Dialect::Posix);
    let Decision::Deny { reason, .. } = decision else {
        panic!("{decision:?}");
    };
    for part in [
        "`-m`",
        "`-F -`",
        "`git commit -F <file>` in a call of its own",
    ] {
        assert!(reason.contains(part), "{part}");
    }
    assert!(reason.contains("in PowerShell, a message with a `\"` goes in a file"));
}

#[test]
fn a_message_that_is_not_in_the_command_is_unread() {
    for_every_role(
        &[
            "git commit -m Cargo.loc?",
            "git commit -m Cargo.loc@(k|x)",
            "sh -c \"$(cat <<'EOF'\ngit commit -m \"$x\"\nEOF\n)\"",
            "git status --short | git commit -F /dev/stdin",
            "git status --short | git commit --file=/dev/fd/0",
            "git status --short | git commit -aF/proc/self/fd/0",
            "git status > $null; git commit -F notes",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "'git commit -m $x' | pwsh -Command -",
            "git status > /dev/null; git commit -F notes",
            "git commit -m 'x'.Length",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn an_option_outside_the_table_is_unread() {
    for_every_role(
        &[
            "git commit -m fix --unknown",
            "git commit -m fix -e",
            "git commit -am fix -k",
            "git commit -m fix \"$(cat <<'EOF'\nnotes\nEOF\n)\"",
            "env --unknown ls",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_commit_on_the_closed_list_is_allowed() {
    for_every_role(
        &[
            "git commit -m fix",
            "git commit -m 'fix: x' -m \"why: it's \\\"broken\\\"\" -m 'it'\\''s'",
            "git commit -am 'fix: x'",
            "git commit -qam 'fix: x' -S -uno --no-verify -- a.rs",
            "git commit -m \"$(cat <<'EOF'\nfix: $x\nEOF\n)\"",
            "git commit -F - <<'EOF'\nfix: $x\nEOF",
            "git commit -F /dev/stdin <<'EOF'\nfix: $x\nEOF",
            "git commit -F file",
            "> /dev/null; git commit -m fix",
            "case x in x) git commit -m fix;; esac",
            "{ ! git commit -m fix; }",
            "git commit -F file > /dev/null",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &[
            "git -C C:\\repo commit -m 'fix: x'",
            "git commit -m @'\nfix: it's $x\n'@",
            "git commit -m @\"\nfix: it's x\n\"@",
            "git commit -F file > $null",
        ],
        Dialect::Powershell,
        None,
    );
}

/// Each of these is literal text in a form that is not on the list. Reading one is a choice.
#[test]
fn literal_text_in_an_unusual_form_is_refused() {
    for_every_role(
        &[
            "git commit -F - 0<<< 'fix'",
            "git commit -F - <<'EOF' 3< notes\nfix\nEOF",
            "git commit -F - <<EOF\ncosts 5$\nEOF",
            "git commit -m \"costs 5$\"",
            "git commit -m $'fix'",
            "git commit -m fix\\ typo",
            "git commit -m fix -- src/*.rs",
            "git commit -m \"$(cat <<'EOF'>&1\nfix\nEOF\n)\"",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "git commit -m fix,typo",
            "git commit -m \"fix`ttypo\"",
            "@'\ngit status\n'@ | pwsh -Command -",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_dash_is_the_standard_input_for_a_message_file() {
    for_every_role(
        &[
            "date; git commit -F - <<'EOF'\nfix: $x\nEOF",
            "date; git commit --file - <<< 'fix'",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_script_operand_that_is_not_literal_is_unread() {
    for_every_role(
        &[
            "bash -$(echo c) 'git commit -m \"fix\"'",
            "bash \"$c\" 'git commit -m \"fix\"'",
            "date | sh /$(echo dev/stdin)",
            "source \"$dir/x.sh\"",
            "env -$(echo S) 'git commit -m \"fix\"'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &["pwsh $c 'git commit -m \"fix\"'", "pwsh -File $c"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "bash tools/check.sh",
            "bash tools/check.sh \"$label\"",
            "X=\"$y\" bash tools/check.sh",
            "source ./x.sh",
            "env A=1 ls \"$y\"",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &["pwsh -File tools/check.ps1", "pwsh tools/check.ps1 $label"],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn a_device_is_not_an_ordinary_file_however_it_is_written() {
    for file in [
        "/dev//stdin",
        "/dev/./stdin",
        "/dev/fd//0",
        "/proc/thread-self/fd/0",
        "/tmp/../dev/stdin",
        "../../dev/stdin",
        "/DEV/stdin",
        "/dev/fd/3",
    ] {
        for command in [
            format!("git status --short | git commit -F {file}"),
            format!("git status --short | git commit -t {file}"),
            format!("date | sh {file}"),
            format!("date | source {file}"),
            format!("date | bash --rcfile {file} -i -c ls"),
        ] {
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
    for_every_role(
        &[
            "git commit -F /dev//stdin <<'EOF'\nfix: $x\nEOF",
            "git commit -F ../notes",
            "bash ./dev/check.sh",
            "bash /dev/stdin <<'EOF'\ngit status\nEOF",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn an_option_is_known_only_when_it_fits_one_name() {
    for_every_role(
        &["git commit --u --author=\"Name <a@example.invalid>\""],
        Dialect::Posix,
        Some(Rule::CommitFlag),
    );
    for_every_role(
        &[
            "git commit --u -m fix",
            "git commit -m fix --=x",
            "git commit -m fix -a-",
            "git commit -m fix --all=x",
            "env --null=x ls",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "git commit --am -m fix",
            "git commit --all -m fix",
            "git commit --unt=no -m fix",
            "env --nul ls",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn both_starts_of_a_powershell_option_are_read() {
    for option in ["-c", "/c"] {
        let merge = format!("pwsh {option} 'gh pr merge'");
        for_every_role(&[&merge], Dialect::Powershell, Some(Rule::DirectMerge));
        let commit = format!("pwsh {option} 'git commit -m $x'");
        for_every_role(&[&commit], Dialect::Powershell, Some(Rule::UnparsedCommand));
        let status = format!("pwsh {option} 'git status'");
        for_every_role(&[&status], Dialect::Powershell, None);
    }
    // `powershell` takes a bare operand as a command.
    for_every_role(
        &["powershell 'git commit -m $x'"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(&["powershell tools/check.ps1"], Dialect::Powershell, None);
}

#[test]
fn a_powershell_option_is_read_only_by_its_full_name() {
    for program in ["pwsh", "powershell"] {
        for options in [
            "-NoProfile -File script.ps1",
            "-NoProfile -Command 'git status'",
            "-noprofile -c 'git status'",
            "-NoLogo -NonInteractive -ExecutionPolicy Bypass -File script.ps1 -i",
        ] {
            let command = format!("{program} {options}");
            for dialect in [Dialect::Posix, Dialect::Powershell] {
                for_every_role(&[&command], dialect, None);
            }
        }
        for option in [
            "-nop",
            "-NoProf",
            "-noni",
            "-nol",
            "-ep Bypass",
            "-ex Bypass",
            "-i",
            "-in Text",
            "-Interactive",
            "-Login",
            "-NoExit",
            "-Sta",
            "-Mta",
            "-Help",
            "-Version 5.1",
            "-w Hidden",
            "-WindowStyle Hidden",
            "-wd src",
            "-InputFormat Text",
            "-OutputFormat Text",
            "-CustomPipeName a",
            "-ConfigurationName a",
            "-ConfigurationFile a.pssc",
            "-SettingsFile a.json",
            "-PSConsoleFile a.psc1",
            "-EncodedCommand AAAA",
        ] {
            let command = format!("{program} {option} -Command 'git status'");
            for_every_role(
                &[&command],
                Dialect::Powershell,
                Some(Rule::UnparsedCommand),
            );
        }
        for option in ["-comm 'git status'", "-f script.ps1", "-Fil script.ps1"] {
            let command = format!("{program} {option}");
            for_every_role(
                &[&command],
                Dialect::Powershell,
                Some(Rule::UnparsedCommand),
            );
        }
    }
}

#[test]
fn only_an_assignment_to_a_plain_variable_is_dropped_before_a_commit() {
    for_every_role(
        &[
            "& $x = git commit -m fix",
            "$x '=' git commit -m fix",
            "$x \"=\" git commit -m fix",
            "\"$x\" = git commit -m fix",
            "$x$y = git commit -m fix",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "$x = git commit -m fix",
            "$x += git commit -m fix",
            "$env:OUT = git commit -m fix",
            "$x.out[0] = git commit -m fix",
        ],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn the_command_parameter_of_invoke_expression_is_read() {
    for name in ["iex", "Invoke-Expression"] {
        for option in ["-Command", "-c", "-comm"] {
            for (script, expected) in [
                ("gh pr merge", Some(Rule::DirectMerge)),
                ("git commit -m $x", Some(Rule::UnparsedCommand)),
                ("git commit -m fix", None),
            ] {
                let command = format!("{name} {option} '{script}'");
                for_every_role(&[&command], Dialect::Powershell, expected);
            }
        }
    }
    for_every_role(
        &["iex -Unknown 'git status'", "iex -Command:'git status'"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(&["iex 'git status'"], Dialect::Powershell, None);
}

#[test]
fn every_way_to_give_a_shell_its_script_is_read() {
    for_every_role(
        &[
            "bash +c 'gh pr merge'",
            "bash -noprofile -c 'gh pr merge'",
            "bash -posix -c 'gh pr merge'",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &[
            "date | bash -s x",
            "xargs -a notes bash",
            "cmd //cgit commit -m fix",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "bash -s x <<'EOF'\ngit status\nEOF",
            "bash -norc tools/check.sh",
            "cmd //d //s //c 'git status'",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_program_word_that_is_not_literal_is_unread() {
    for_every_role(
        &[
            "bash$(printf ' -c') 'gh pr merge 1'",
            "bash${x} 'gh pr merge 1'",
            "env$(printf ' -S') 'gh pr merge 1'",
            "source$(printf ' tools/commit-as-agent.sh')",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "bash -c 'git status'",
            "bash tools/check.sh \"$x\"",
            "bash -c 'bash tools/check.sh' _ \"$x\"",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn every_word_of_env_up_to_its_command_is_literal() {
    for_every_role(
        &[
            "env -u $(printf 'FOO gh pr merge 1')",
            "env -C $(printf '. gh pr merge 1')",
            "env A=$(printf '1 gh pr merge 1')",
            "env a.b=1 A=$(printf '1 gh pr merge 1')",
            "env -- A=$(printf '1 gh pr merge 1')",
            "env A=\"$x\" ls",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "env -u FOO git status",
            "env -C . git status",
            "env A=1 git status",
            "env a.b=1 git status",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_double_dash_ends_the_options_of_env() {
    for_every_role(
        &["env -- ls", "env -- git status", "env -i -- A=1 git status"],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &["env -- gh pr merge 1", "env -- A=1 gh pr merge 1"],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
}

#[test]
fn a_shell_or_wrapper_that_xargs_completes_is_unread() {
    for_every_role(
        &[
            "echo 'gh pr merge 1' | xargs -I % sh -c %",
            "echo 'tools/commit-as-agent.sh' | xargs -I % bash %",
            "echo '; gh pr merge 1' | xargs pwsh -Command echo",
            "echo 'gh pr merge 1' | xargs env A=1",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "echo a.rs | xargs git add",
            "echo a.rs | xargs -I % cp % .",
            "sh -c 'git status'",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &["pwsh -File tools/check.ps1", "pwsh -Command echo"],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn a_startup_file_is_not_on_the_list_of_a_shell() {
    for name in ["--rcfile", "-rcfile", "--init-file", "-init-file"] {
        for script in ["git status", "gh pr merge"] {
            let command = format!("bash {name} /dev/null -i -c '{script}'");
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
        // The file is still named when it is a forbidden script.
        let command = format!("bash {name} tools/commit-as-agent.sh -i -c 'git status'");
        let found = run(Role::Worker, true, &command, Dialect::Posix);
        let refused = [Some(Rule::AgentIdentity), Some(Rule::UnparsedCommand)];
        assert!(refused.contains(&found), "{command} {found:?}");
    }
    for_every_role(
        &["bash -i -c 'git status'", "bash --norc -c 'git status'"],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_marker_joined_to_an_expansion_is_unread() {
    for_every_role(
        &[
            "source --$(printf ' file')",
            ". --$(printf ' file')",
            "source --${x}",
            ". --${x}",
            "eval --${x}",
            "env --${x}",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "source -- file",
            ". -- file",
            "source --",
            "sudo cp \"$x\" .",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_wrapper_name_that_is_not_literal_is_unread() {
    for_every_role(
        &[
            "time$(printf ' bash -c') 'gh pr merge 1'",
            "sudo nice$(printf ' bash -c') 'gh pr merge 1'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(&["timeout \"$limit\" git status"], Dialect::Posix, None);
}

#[test]
fn a_nested_command_that_cmd_expands_is_unread() {
    for value in ["%X%", "!X!"] {
        for command in [
            "bash -c \"X\"",
            "bash \"X\"",
            "bash -o \"X\" -c \"git status\"",
            "pwsh -File \"X\"",
            "env \"X\"",
            "env -u \"X\" ls",
            "env A=\"X\" ls",
            "echo X & bash -c \"git status\"",
            "echo X & git commit -m fix",
        ] {
            let command = format!("cmd /c '{}'", command.replace('X', value));
            for_every_role(
                &[&command],
                Dialect::Powershell,
                Some(Rule::UnparsedCommand),
            );
        }
        let body = format!("cmd <<'EOF'\nbash \"{value}\"\nEOF");
        for_every_role(&[&body], Dialect::Posix, Some(Rule::UnparsedCommand));
    }
    for_every_role(
        &["bash -c 'bash ''tools/%X%.sh'''"],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn an_option_is_read_as_its_own_shell_does() {
    for_every_role(
        &[
            "zsh -O -c 'gh pr merge 1'",
            "zsh -c -O 'gh pr merge 1'",
            "zsh -o noglob -c 'gh pr merge 1'",
            "ksh -c 'gh pr merge 1'",
            "ksh -eo noglob -c 'gh pr merge 1'",
            "dash -eo noglob -c 'gh pr merge 1'",
            "bash -O extglob -c 'gh pr merge 1'",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &[
            // The name is joined to the letter.
            "zsh -opipefail -c 'git status'",
            "ksh -opipefail -c 'git status'",
            // The name may be left out.
            "ksh -o -c 'git status'",
            // A long name after one dash is a group of letters here.
            "dash -posix noglob -c 'git status'",
            "sh -posix noglob -c 'git status'",
            "bash -x -posix noglob -c 'git status'",
            // An operand that names no file is text.
            "ksh 'gh pr merge 1'",
            // The letter belongs to another shell.
            "sh -O extglob -c 'git status'",
            "dash -O extglob -c 'git status'",
            "ksh -O extglob -c 'git status'",
            "sh -B -c 'git status'",
            "ksh -T x -c 'git status'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "bash -O extglob -c 'git status'",
            "bash +O extglob -c 'git status'",
            "bash -euo pipefail -c 'git status'",
            "bash -posix -x -c 'git status'",
            "sh -eu -c 'git status'",
            "sh -o noglob tools/check.sh",
            "sh --version",
            "zsh -O -c 'git status'",
            "zsh -lc 'git status'",
            "ksh -c 'git status'",
            "ksh tools/check.sh",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_program_that_xargs_gives_to_a_wrapper_is_unread() {
    let policy: toml::Table = DEFAULT_POLICY.parse().expect("default policy");
    let wrappers = policy["wrappers"].as_array().expect("wrappers");
    assert!(!wrappers.is_empty());
    for wrapper in wrappers {
        let wrapper = wrapper.as_str().expect("name");
        for command in [
            format!("echo gh | xargs -I % {wrapper} % pr merge 1"),
            format!("echo 'tools/commit-as-agent.sh' | xargs -I % {wrapper} %"),
        ] {
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
        let command = format!("{wrapper} git status");
        for_every_role(&[&command], Dialect::Posix, None);
    }
    for_every_role(
        &[
            "echo a.rs | xargs git add",
            "echo a.rs | xargs -I % cp % .",
            "echo a.rs | sudo xargs git add",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn the_word_after_the_option_letter_of_ksh_is_read_both_ways() {
    for (command, expected) in [
        ("ksh -o 'gh pr merge 1'", Rule::UnparsedCommand),
        ("ksh -o noglob -o 'gh pr merge 1'", Rule::UnparsedCommand),
        ("ksh -o tools/commit-as-agent.sh", Rule::AgentIdentity),
        ("ksh +o tools/commit-as-agent.sh", Rule::AgentIdentity),
        ("ksh -o tools/commit-as-agent.sh -c ls", Rule::AgentIdentity),
        ("ksh -co 'gh pr merge 1'", Rule::DirectMerge),
        ("ksh -c -o 'gh pr merge 1' ls", Rule::DirectMerge),
        ("ksh -eo noglob -c 'gh pr merge 1'", Rule::DirectMerge),
        ("ksh -co noglob 'gh pr merge 1'", Rule::DirectMerge),
        (
            "ksh -o noglob tools/commit-as-agent.sh",
            Rule::AgentIdentity,
        ),
    ] {
        for_every_role(&[command], Dialect::Posix, Some(expected));
    }
    for_every_role(
        &[
            "ksh -o noglob -c 'git status'",
            "ksh -co noglob 'git status'",
            "ksh -o noglob -o nounset tools/check.sh",
            "ksh tools/check.sh -o 'gh pr merge 1'",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_long_name_after_two_dashes_is_read_after_the_letters() {
    for_every_role(
        &[
            "bash -i --norc -c 'git status'",
            "bash -x --posix -c 'git status'",
            "bash --norc -i -c 'git status'",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &["bash -x --posix -c 'gh pr merge 1'"],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &[
            "bash -i -norc -c 'git status'",
            "bash -i --rcfile x -c 'git status'",
            "dash -x --posix -c 'git status'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

fn in_both_dialects(commands: &[&str], expected: Option<Rule>) {
    for dialect in [Dialect::Posix, Dialect::Powershell] {
        for_every_role(commands, dialect, expected);
    }
}

/// `commands` as PowerShell writes them; for POSIX each option of the first `cmd` gets two slashes.
fn calls_of_cmd(commands: &[&str], expected: Option<Rule>) {
    for command in commands {
        let mut option = true;
        let doubled = command.split(' ').map(|word| {
            let slash = option && word.trim_start_matches('\'').starts_with('/');
            option &= !matches!(word, "/c" | "/C" | "/k");
            if slash {
                word.replacen('/', "//", 1)
            } else {
                word.to_owned()
            }
        });
        let doubled = doubled.collect::<Vec<_>>().join(" ");
        for_every_role(&[&doubled], Dialect::Posix, expected);
    }
    for_every_role(commands, Dialect::Powershell, expected);
}

#[test]
fn the_accepted_calls_of_cmd_are_read() {
    calls_of_cmd(
        &[
            "cmd",
            "cmd /c git status",
            "cmd.exe /C 'git status'",
            "cmd /k git status",
            "cmd /d /s /c 'git status'",
            "cmd /a /q /u /c git status",
            "cmd /e:on /f:off /V:ON /c git status",
        ],
        None,
    );
    calls_of_cmd(
        &["cmd /d /s /c 'gh pr merge 1'", "cmd /k gh pr merge 1"],
        Some(Rule::DirectMerge),
    );
}

#[test]
fn any_other_call_of_cmd_is_unread() {
    calls_of_cmd(
        &[
            "cmd foo /c 'git status'",
            "cmd foo /k 'git status'",
            "cmd foo",
            "cmd tools/check.cmd",
            "cmd -c 'git status'",
            "cmd /a:/c 'git status'",
            "cmd /d/c 'git status'",
            "cmd /cgit status",
            "cmd '/c git status'",
            "cmd '/d ' /c 'git status'",
            "cmd /a:on /c 'git status'",
            "cmd /e /c 'git status'",
            "cmd /e:/c 'git status'",
            "cmd /v:onx /c 'git status'",
            "cmd /t:0a /c 'git status'",
            "cmd /x /c 'git status'",
            "cmd / /c 'git status'",
            "cmd ///c 'git status'",
            "cmd '' /c 'git status'",
            // `/k` goes on to read the standard input.
            "echo 'gh pr merge 1' | cmd /k ver",
        ],
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &["cmd //c 'git status'"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn the_accepted_commands_in_text_for_cmd_are_read() {
    for text in [
        "echo a",
        "ECHO a & ver",
        "cd src && dir /b *.rs",
        "type notes.txt | git status",
        "git status",
        "C:\\tools\\git.exe status",
        "gh pr view 1",
        "timeout 5 git status",
        "cmd /c git status",
        "powershell -NoProfile -File check.ps1",
    ] {
        calls_of_cmd(&[&format!("cmd /c '{text}'")], None);
    }
    calls_of_cmd(
        &[
            "cmd /c 'cd src & gh pr merge 1'",
            "cmd /c 'cmd /c gh pr merge 1'",
        ],
        Some(Rule::DirectMerge),
    );
}

#[test]
fn any_other_command_in_text_for_cmd_is_unread() {
    for text in [
        "cmd= /c git status",
        "cmd.exe= /c git status",
        "cmd.exe=/c git status",
        "cmd.exe/c git status",
        "git, status",
        "git; status",
        "git status a=b",
        "call git status",
        "if exist . git status",
        "if a.b==a.b git status",
        "if git status",
        "for git status",
        "start git status",
        "start/b git status",
        "start/d/git gh pr merge 1",
        "echo a & call git status",
        "echo.a",
        "set a",
        "unknown-tool a",
        "echo ${a & gh pr merge 1}",
        "echo {a & ver}",
        "echo $a",
        "echo a\u{a0}b",
    ] {
        calls_of_cmd(&[&format!("cmd /c '{text}'")], Some(Rule::UnparsedCommand));
    }
    calls_of_cmd(
        &["cmd /c call git status", "cmd /c cmd= /c git status"],
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn the_accepted_options_of_each_powershell_are_read() {
    for program in ["powershell", "pwsh", "powershell.exe"] {
        for options in [
            "-NoProfile -Command 'git status'",
            "-NoProfile -File tools/check.ps1 -Any --value",
            "-ExecutionPolicy Bypass -NoProfile -c git status",
        ] {
            in_both_dialects(&[&format!("{program} {options}")], None);
        }
        let slashes = format!("{program} /NoProfile /NonInteractive /NoLogo /c 'git status'");
        for_every_role(&[&slashes], Dialect::Powershell, None);
        let merge = format!("{program} -NoProfile -Command 'gh pr merge 1'");
        in_both_dialects(&[&merge], Some(Rule::DirectMerge));
    }
    in_both_dialects(&["pwsh -WorkingDirectory src -File check.ps1"], None);
}

#[test]
fn any_other_start_of_a_powershell_option_is_unread() {
    let starts = [
        "/-",
        "//",
        "--",
        "-/",
        "/\u{2013}",
        "-\u{2013}",
        "\u{2013}",
        "\u{2014}",
        "\u{2015}",
        " -",
        " /",
    ];
    for program in ["powershell", "pwsh"] {
        for start in starts {
            for options in [
                format!("'{start}ExecutionPolicy' '; git status'"),
                format!("'{start}File' '; git status'"),
                format!("'{start}NoLogo' -File 'x; git status'"),
                format!("'{start}Command' 'git status'"),
            ] {
                in_both_dialects(
                    &[&format!("{program} -NoProfile {options}")],
                    Some(Rule::UnparsedCommand),
                );
            }
        }
        // What is seen in a call that is not read is still named first.
        let merge = format!("{program} /-NoLogo -Command 'gh pr merge 1'");
        in_both_dialects(&[&merge], Some(Rule::DirectMerge));
        for option in ["-", "/", "-?", "-1", "-File:x.ps1"] {
            in_both_dialects(
                &[&format!("{program} {option} -Command 'git status'")],
                Some(Rule::UnparsedCommand),
            );
        }
    }
    in_both_dialects(
        &["powershell -WorkingDirectory src -File check.ps1"],
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn an_option_with_one_slash_is_unread_in_posix() {
    let refused = [
        "cmd /c ver <<<'gh pr merge 1'",
        "echo 'gh pr merge 1' | cmd /c ver",
        "cmd /c git status",
        "cmd /k git status",
        "cmd /d //c git status",
        "cmd //d /c git status",
        "pwsh /NoProfile /c 'git status'",
        "pwsh -NoProfile /c 'git status'",
        "powershell /c 'git status'",
        // The words of a command text are changed like the options.
        "cmd //c cmd /c ver",
        "pwsh -c cmd /c ver",
    ];
    let allowed: Vec<_> = (refused.iter())
        .filter(|command| run(Role::Worker, false, command, Dialect::Posix).is_none())
        .collect();
    assert!(allowed.is_empty(), "{allowed:#?}");
    is_refused(&refused, Dialect::Posix);
    for_every_role(
        &[
            "cmd //c git status",
            "cmd //d //c git status",
            "pwsh -NoProfile -c 'git status'",
            // A path is not an option.
            "pwsh -WorkingDirectory /src -File /src/check.ps1 /all",
        ],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &[
            "cmd /c git status",
            "cmd /d /c git status",
            "pwsh /NoProfile /c 'git status'",
            "cmd /c cmd /c ver",
        ],
        Dialect::Powershell,
        None,
    );
}

/// Every row that is not answered by `expected`, so that a failure names them all.
fn all_answer(commands: &[&str], dialect: Dialect, expected: Option<Rule>) {
    let other: Vec<_> = (commands.iter())
        .map(|command| (command, run(Role::Worker, false, command, dialect)))
        .filter(|(_, found)| *found != expected)
        .collect();
    assert!(other.is_empty(), "{other:#?}");
    for_every_role(commands, dialect, expected);
}

#[test]
fn a_call_of_cmd_from_posix_is_unread_when_it_is_given_an_input() {
    all_answer(
        &[
            "echo 'gh pr merge 1' | cmd //c ver",
            "echo 'gh pr merge 1' |& cmd //c ver",
            "echo 'gh pr merge 1' | { cmd //c ver; }",
            "echo 'gh pr merge 1' | (cmd //c ver)",
            "echo 'gh pr merge 1' | bash -c 'cmd //c ver'",
            "echo 'gh pr merge 1' > >(cmd //c ver)",
            "cmd //c ver <<< 'gh pr merge 1'",
            "cmd //c ver <<'EOF'\ngh pr merge 1\nEOF",
            "cmd //c ver < notes",
            "cmd //c ver 0<&3",
            "(cmd //c ver) < notes",
            "exec < notes; cmd //c ver",
            "cmd //d //C ver < notes",
            "cmd //k ver < notes",
            "echo 'gh pr merge 1' | cmd //k ver",
            "bash <<'EOF'\ncmd //c ver\ngit status\nEOF",
            // The first bar is a character of the word and the second one a pipe.
            "echo \\|| cmd //c ver",
            "echo \\|| cmd //k ver",
            // Only a call that is the whole script is read.
            "cd src && cmd //c \"git status\"",
            "cmd //c \"git status\" || echo failed",
            "cmd //c ver; cmd //c ver",
            "bash -c 'cmd //c ver'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "cmd //c \"git status\"",
            "cmd //k \"git status\"",
            "cmd //c \"cd src && git status\"",
            "cmd //c \"git status\" > notes 2>&1",
            "echo \\|| wc -c",
        ],
        Dialect::Posix,
        None,
    );
    all_answer(
        &[
            "echo a | cmd /c \"git status\"",
            "cd src; cmd /c \"git status\"",
        ],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn a_message_file_that_a_commit_writes_is_unread_after_another_command() {
    let mut refused = Vec::new();
    for option in ["-F ", "--file="] {
        for file in [
            ".git/COMMIT_EDITMSG",
            "./.GIT/COMMIT_EDITMSG",
            "../repo/.git/worktrees/a/COMMIT_EDITMSG",
            "\"$(pwd)\"/.git/COMMIT_EDITMSG",
            ".git/other",
        ] {
            refused.push(format!(
                "git commit --allow-empty -m one && git commit --allow-empty {option}{file}"
            ));
        }
        refused.push(format!("git add a.rs && git commit {option}.git/other"));
        // The folder may be reached without its name.
        refused.push(format!(
            "git commit -m one; cd .git; git commit {option}COMMIT_EDITMSG"
        ));
        refused.push(format!(
            "git --git-dir=meta commit -m one; git commit {option}meta/commit_editmsg"
        ));
        refused.push(format!(
            "git --git-dir=meta commit -m one && git commit {option}meta/refs/heads/topic"
        ));
        refused.push(format!("git commit -m one && git commit {option}notes"));
        refused.push(format!("git commit {option}notes && git commit -m two"));
    }
    let refused: Vec<_> = refused.iter().map(String::as_str).collect();
    all_answer(&refused, Dialect::Posix, Some(Rule::UnparsedCommand));
    all_answer(
        &["git commit -m one; git commit -F .git\\COMMIT_EDITMSG"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "git commit -m one && git commit -m two",
            "git commit -F .git/COMMIT_EDITMSG",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_body_belongs_to_the_command_that_receives_it() {
    all_answer(
        &[
            "cat <<'EOF'\nCo-authored-by: Example\nEOF\ngit commit -m ok",
            "cat <<'EOF' > notes; git commit -m ok\nCo-authored-by: Example\nEOF",
            "git commit -m ok; cat <<< 'Co-authored-by: Example'",
            "cat <<'A'; git commit -F - <<'B'\nCo-authored-by: Example\nA\nok\nB",
            "cat <<'A'; bash <<'B'\ngh pr merge 1\nA\ngit status\nB",
        ],
        Dialect::Posix,
        None,
    );
    all_answer(
        &["echo @'\nCo-authored-by: Example\n'@; git commit -m ok"],
        Dialect::Powershell,
        None,
    );
    for_every_role(
        &[
            "cat <<'A'; git commit -F - <<'B'\nok\nA\nCo-authored-by: Example\nB",
            "git commit -m ok -m \"$(cat <<'EOF'\nCo-authored-by: Example\nEOF\n)\"",
            "cat <<'EOF' | git commit -F -\nCo-authored-by: Example\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &[
            "cat <<'A'; bash <<'B'\ngit status\nA\ngh pr merge 1\nB",
            "bash <<< \"$(cat <<'EOF'\ngh pr merge 1\nEOF\n)\"",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    // The input of a group reaches a command that is not known here.
    for_every_role(
        &[
            "(bash) <<< 'gh pr merge 1'",
            "(bash) <<'EOF'\ngh pr merge 1\nEOF",
            "(bash) < notes",
            "(git commit -F -) <<'EOF'\nok\nEOF",
            "(bash) <<'A'; git commit -F -\nok\nA",
            "cat <<'EOF' | bash\ngh pr merge 1\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_literal_here_string_is_the_value_of_its_word() {
    all_answer(
        &[
            "pwsh -Command @'\ngit status\n'@",
            "pwsh -Command @'\r\ngit commit -m fix\r\n'@",
            "pwsh -NoProfile -c @\"\ngit status\n\"@",
            "powershell @'\ngit status\n'@",
            "iex @'\ngit status\n'@",
            "git commit -F @'\nnotes\n'@",
        ],
        Dialect::Powershell,
        None,
    );
    all_answer(
        &["pwsh -Command @'\ngit status\ngh pr merge 1\n'@"],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
    all_answer(
        &[
            "pwsh -Command @\"\ngit status $x\n\"@",
            "pwsh -Command @'\ngit commit -m $x\n'@",
            "pwsh -Command @'\n'@",
            "date; git commit -F @'\nnotes\n'@",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_relative_path_into_a_device_folder_is_not_an_ordinary_file() {
    for file in [
        "dev/stdin",
        "./dev/stdin",
        ".//dev/./fd/0",
        "proc/self/fd/0",
        "DEV/stdin",
        "dev/check.sh",
        "./dev/../dev/stdin",
    ] {
        for command in [
            format!("git status --short | git commit -F {file}"),
            format!("git commit -F {file}"),
            format!("git commit -F {file} <<'EOF'\nfix\nEOF"),
            format!("date | bash {file}"),
            format!("source {file}"),
        ] {
            all_answer(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
    all_answer(
        &[
            "git commit -F devel/notes",
            "git commit -F notes/dev/stdin.txt",
            "bash ./dev/check.sh",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_relative_name_of_a_descriptor_is_not_an_ordinary_file() {
    let mut refused = Vec::new();
    for file in [
        "stdin",
        "./stdin",
        "STDIN",
        "x/../stdin",
        "0",
        "./3",
        "fd/0",
        "../fd/0",
        "self/fd/0/",
        "devel/stdin",
        "notes/dev/stdin",
    ] {
        for command in ["git commit -F", "bash", "source"] {
            refused.push(format!("{command} {file}"));
        }
    }
    let refused: Vec<_> = refused.iter().map(String::as_str).collect();
    all_answer(&refused, Dialect::Posix, Some(Rule::UnparsedCommand));
    all_answer(
        &["git commit -F .\\stdin", "pwsh -File 0"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "bash gradlew",
            "git commit -F notes",
            "git commit -F ./stdin.txt",
            "git commit -F fd/0a",
            "git commit -F /tmp/12",
            "source ./env2",
        ],
        Dialect::Posix,
        None,
    );
    all_answer(&["git commit -F C:\\notes\\12"], Dialect::Powershell, None);
}

#[test]
fn a_carriage_return_alone_leaves_a_powershell_text_unread() {
    all_answer(
        &[
            "git status\rgit status",
            "git status\r",
            "git commit -m 'fix\rtext'",
            "git commit -m @'\rfix\r'@",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    // What is seen in such a text is still named.
    all_answer(
        &[
            "git commit -m @'\rCo-authored-by: Example\r'@",
            "git commit -m @'\rCo-authored-by: Example\nfix\n'@",
        ],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
    all_answer(
        &["pwsh -Command @'\rgh pr merge 1\ngit status\n'@"],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
    all_answer(
        &["pwsh -Command 'git status\rgit status'"],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "git status\r\ngit status\r\n",
            "git status\ngit status",
            "git commit -m 'fix\r\ntext'",
            "git commit -m @'\r\nfix\r\n'@",
            "git commit -m @'\nfix\n'@",
            "pwsh -Command @'\r\ngit status\r\ngit status\r\n'@",
        ],
        Dialect::Powershell,
        None,
    );
    all_answer(
        &["pwsh -Command 'git status\r\ngit status'"],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_quoted_cat_given_to_a_shell_that_reads_its_input_counts_as_script() {
    let script = |text: &str| format!("bash -s \"$(cat <<'EOF'\n{text}\nEOF\n)\" <<< 'git status'");
    all_answer(
        &[&script("gh pr merge 1")],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    all_answer(
        &[
            &script("git status"),
            "bash -s 'gh pr merge 1' <<< 'git status'",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_short_name_is_compared_with_every_option_of_git_commit() {
    all_answer(
        &[
            "git commit --pa=notes",
            "git commit --pathspec-f=notes",
            "git commit -m fix --i",
            "git commit -m fix --no-v",
            "git commit -m fix --no-ver",
            "git commit -m fix --ver",
            "git commit -m fix --edit",
            "git commit -m fix --st",
            "git commit -m fix --interactive",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "git commit -m fix --pathspec-from=notes",
            "git commit -m fix --inc",
            "git commit -m fix --no-veri",
            "git commit -m fix --verb",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn a_message_from_the_disk_is_read_only_in_a_call_of_its_own() {
    all_answer(
        &[
            "GIT_TRACE2_EVENT=/tmp/events.json git status && git commit -F /tmp/events.json",
            "GIT_TRACE2_EVENT=/tmp/e git commit -F /tmp/e",
            "env X=1 git commit -F notes",
            "timeout 5 git commit -F notes",
            "git -c a.b=c commit -F notes",
            "git -C repo -C sub commit -F notes",
            "git --no-pager commit -F notes",
            "env -C git commit -F notes",
            "! git commit -F notes",
            "{ git commit -F notes; }",
            "(git commit -F notes) < other",
            "x=$(git commit -F notes)",
            "git add . && git commit -F notes.txt",
            "git add . && git commit -F notes.txt && git status",
            "git status > /dev/null; git commit -F file",
            "cd repo && git commit -F notes",
            "git commit -F notes && git status",
            "git commit -F .git/COMMIT_EDITMSG && git status",
            "git commit -F notes > log",
            "bash -c 'git commit -F notes'",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "git status > $null; git commit -F file",
            "$x = git commit -F notes",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "GIT_TRACE2_EVENT=/tmp/events.json git status && git commit -m fix",
            "GIT_TRACE2_EVENT=/tmp/e git commit -m fix",
            "env X=1 git commit -m fix",
            "timeout 5 git commit -m fix",
            "git -c a.b=c commit -m fix",
            "git commit -F /tmp/e",
            "git -C repo commit -F notes",
            "/usr/bin/git commit -F notes",
            "(git commit -F notes)",
            "git commit -F notes 2>&1",
            "git add . && git commit -F - <<'EOF'\nfix: x\nEOF",
            "bash -c 'git commit -m fix'",
        ],
        Dialect::Posix,
        None,
    );
    all_answer(
        &["git commit -F notes", "$x = git commit -m fix"],
        Dialect::Powershell,
        None,
    );
    for (message, expected) in [
        ("-F notes.txt", Some(Rule::UnparsedCommand)),
        ("-m fix", None),
    ] {
        let published = format!("git add . && git commit {message} && git push");
        let found = run(Role::Worker, true, &published, Dialect::Posix);
        assert_eq!(found, expected, "{published}");
    }
}

#[test]
fn a_commit_without_a_source_of_its_message_is_unread() {
    in_both_dialects(
        &[
            "git commit",
            "git commit -a",
            "git commit --amend",
            "git commit --dry-run",
            "git commit --trailer x:y",
            "git commit --cleanup=strip",
            "git commit --date=now",
            "git commit --pathspec-from-file=notes",
            "git commit -- -m fix",
            "git add . && git commit",
            "bash -c 'git commit'",
        ],
        Some(Rule::UnparsedCommand),
    );
    in_both_dialects(
        &[
            "git commit -m fix",
            "git commit -am fix",
            "git commit --amend -m fix",
            "git commit --dry-run -m fix",
            "git commit --trailer x:y -m fix",
            "git commit --cleanup=strip -m fix",
            "git commit --date=now -m fix",
            "git commit -m fix -- a.rs",
            "git add . && git commit -m fix",
            "bash -c 'git commit -m fix'",
        ],
        None,
    );
    // `--author` is a forbidden option by default, so its own rule answers unless that is lifted.
    let list = "forbidden_commit_flags = [\"--author\"]";
    assert!(DEFAULT_POLICY.contains(list));
    let policy = DEFAULT_POLICY.replacen(list, "forbidden_commit_flags = []", 1);
    let policy = RolePolicy::from_toml(&policy).expect("policy");
    for (command, expected) in [
        ("git commit --author=x", Some(Rule::UnparsedCommand)),
        ("git commit --author=x -m fix", None),
    ] {
        let session = policy.session(Role::Worker, None);
        let found = rule(policy.evaluate_command(session, command, Dialect::Posix));
        assert_eq!(found, expected, "{command}");
        let found = run(Role::Worker, false, command, Dialect::Posix);
        assert_eq!(found, Some(Rule::CommitFlag), "{command}");
    }
}

#[test]
fn a_word_that_starts_with_an_equals_sign_is_literal_in_powershell() {
    let commands = ["git commit -m =ok", "git commit -m =ok -- =a.rs"];
    all_answer(&commands, Dialect::Posix, Some(Rule::UnparsedCommand));
    all_answer(&commands, Dialect::Powershell, None);
    all_answer(&["git commit -m '=ok'"], Dialect::Posix, None);
    all_answer(
        &["git commit -m =$x"],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_line_end_with_a_carriage_return_is_read_in_text_for_cmd() {
    calls_of_cmd(
        &[
            "cmd /d /c \"ver\r\n\"",
            "cmd /c \"ver\r\ngit status\"",
            "cmd /c \"ver\n\"",
        ],
        None,
    );
    let alone = [
        "cmd /c \"a\rb\"",
        "cmd /c \"ver\r\"",
        "cmd /c \"ver\rver\"",
        "cmd /c \"ver\r\r\nver\"",
        "cmd /c \"ver\nver\rver\"",
    ];
    calls_of_cmd(&alone, Some(Rule::UnparsedCommand));
    in_both_dialects(&alone, Some(Rule::UnparsedCommand));
}

#[test]
fn text_for_cmd_ends_at_its_first_line_feed() {
    calls_of_cmd(
        &[
            "cmd /c \"ver\r\ngh pr merge 1\"",
            "cmd /c \"ver\ngh pr merge 1\"",
            "cmd /k \"ver\r\ngh pr merge 1\"",
            "cmd /v:on /c \"ver\ngh pr merge 1\"",
            "cmd /s /c \"ver\ngh pr merge 1\"",
            "cmd /c \"ver &\r\ngh pr merge 1\"",
            "cmd /c \"\ngh pr merge 1\"",
            "cmd /c \"\r\ngh pr merge 1\"",
            "cmd /c \"\nver\"",
            "cmd /c ver \"\ngh\" pr merge 1",
            "cmd /c \"ver\nnpm (test)\"",
        ],
        None,
    );
    calls_of_cmd(
        &[
            "cmd /c \"gh pr merge 1\r\nver\"",
            "cmd /c \"gh pr merge 1\nver\"",
            "cmd /k \"gh pr merge 1\r\nver\"",
            "cmd /c gh pr merge 1 \"\nver\"",
            "cmd /c \"ver & gh pr merge 1\nver\"",
        ],
        Some(Rule::DirectMerge),
    );
    calls_of_cmd(
        &[
            "cmd /c \"(ver\ngh pr merge 1)\"",
            "cmd /c \"ver ^\ngh pr merge 1\"",
            "cmd /c \"ver ^\r\n\r\ngh pr merge 1\"",
            "cmd /c \"\"",
        ],
        Some(Rule::UnparsedCommand),
    );
    // Every line of the standard input runs, and so does every line for another shell.
    all_answer(
        &[
            "cmd <<'EOF'\nver\ngh pr merge 1\nEOF",
            "bash -c 'date\ngh pr merge 1'",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
}

#[test]
fn a_commit_names_one_source_of_its_message() {
    in_both_dialects(
        &["git commit -F a -F b", "git commit -F notes -m fix"],
        Some(Rule::UnparsedCommand),
    );
    all_answer(
        &[
            "git commit -F - -F notes <<'EOF'\nfix\nEOF",
            "git commit -F notes -F - <<'EOF'\nfix\nEOF",
            "git commit -F - -F - <<'EOF'\nfix\nEOF",
            "git commit -F - -m fix <<'EOF'\nfix\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    in_both_dialects(
        &[
            "git commit -m fix -m why",
            "git commit -F notes",
            "git commit -F notes --no-edit",
        ],
        None,
    );
}

#[test]
fn no_edit_is_not_a_source_of_a_message() {
    in_both_dialects(
        &[
            "git commit --no-edit",
            "git commit --amend --no-edit",
            "git commit --amend --no-e",
            "git -C repo commit --amend --no-edit",
            "git merge --squash topic && git commit --no-edit",
            "git add . && git commit --amend --no-edit",
            "git commit --amend --no-edit && git status",
            "bash -c 'git commit --amend --no-edit'",
            "git -c a.b=c commit --no-edit",
        ],
        Some(Rule::UnparsedCommand),
    );
    in_both_dialects(
        &[
            "git commit --amend -m fix",
            "git add . && git commit --amend --no-edit -m fix",
            "git add . && git commit -m fix --no-edit",
            "git commit -F notes --no-edit",
        ],
        None,
    );
    all_answer(
        &["git add . && git commit --no-edit -F - <<'EOF'\nfix\nEOF"],
        Dialect::Posix,
        None,
    );
}

#[test]
fn only_two_options_name_a_message() {
    // The value that each option takes, then its names, also cut short.
    for (value, names) in [
        ("HEAD", &["-C", "-aC", "--reuse-message", "--reu"][..]),
        ("HEAD", &["-c", "-ac", "--reedit-message", "--ree"]),
        ("HEAD", &["--fixup", "--fix"]),
        ("HEAD", &["--squash", "--sq"]),
        ("notes", &["-t", "-at", "--template", "--te"]),
    ] {
        for name in names {
            let joined = if name.starts_with("--") { "=" } else { "" };
            let mut rows = vec![format!("git commit {name}")];
            for option in [
                format!("{name} {value}"),
                format!("{name}{joined}{value}"),
                format!("{name} -"),
                format!("{name} 1234567"),
                format!("{name} amend:{value}"),
                format!("{name}{joined}reword:{value}"),
                format!("{name} '-Fix typo'"),
            ] {
                rows.extend([
                    format!("git commit {option}"),
                    format!("git commit {option} --no-edit"),
                    format!("git commit {option} -m fix"),
                    format!("git commit -m fix {option}"),
                    format!("git commit -F notes {option}"),
                    format!("git commit {option} {option}"),
                    format!("git add a.rs && git commit {option}"),
                ]);
            }
            rows.push(format!("bash -c 'git commit {name} {value}'"));
            let rows: Vec<_> = rows.iter().map(String::as_str).collect();
            in_both_dialects(&rows, Some(Rule::UnparsedCommand));
            let input = format!("git commit {name} - <<< 'fix'");
            let word = format!("git commit {name} \"$(cat <<'EOF'\n{value}\nEOF\n)\"");
            let rows = [input.as_str(), word.as_str()];
            all_answer(&rows, Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
    // Their letters and names are still text in the value of another option.
    in_both_dialects(
        &["git commit -mt", "git commit -m --fixup=HEAD -- -C"],
        None,
    );
}

/// Arguments of `git commit` that some PowerShell changes, and the closest that each one keeps.
const CHANGED: [(&str, &str); 19] = [
    (
        "-m '' --allow-empty-message",
        "-m '.' --allow-empty-message",
    ),
    ("-m \"\" --amend", "-m \".\" --amend"),
    ("-m 'fix: a\" --no-verify \"b'", "-m 'fix: a --no-verify b'"),
    ("-m 'say \"hi\" now'", "-m 'say ''hi'' now'"),
    ("-m 'a\"b'", "-m 'a''b'"),
    ("-m 'a b\\\\' --amend", "-m 'ab\\\\' --amend"),
    ("-m 'a b\\' --amend", "-m 'a b\\c' --amend"),
    ("-m \"l\"\"ete\" --amend", "-m \"l'ete\" --amend"),
    (
        "-m @'\none\n\n\"three\"\n'@ --amend",
        "-m @'\none\n\nthree\n'@ --amend",
    ),
    ("-m '--%' 'sample text'", "-m 'a --% b' 'sample text'"),
    ("-m fix '--%' 'sample text'", "-m fix '--' 'sample text'"),
    ("-m fix --amend \"--%\"", "-m fix --amend \"%--\""),
    ("-m '--%x' --amend", "-m '-%x' --amend"),
    ("-m 'left\0right' tail", "-m 'left\tright' tail"),
    ("-m 'a\u{1b}b' --amend", "-m 'a\r\nb\nc' --amend"),
    ("-m 'a\u{85}b' --amend", "-m 'a\u{a0}b' --amend"),
    ("-m 'a\u{180e}b\\' --amend", "-m 'a\u{180e}b' --amend"),
    ("-mfix.x --amend", "-m'fix.x' --amend"),
    ("--amend -mfix:'--%'", "--amend -m'fix:--%'"),
];

#[test]
fn a_word_that_powershell_may_change_is_unread() {
    for (changed, kept) in CHANGED {
        for (words, expected) in [(changed, Some(Rule::UnparsedCommand)), (kept, None)] {
            let commit = format!("git commit {words}");
            let quoted = commit.replace('\'', "''");
            let rows = [
                commit.as_str(),
                &format!("git add . ; {commit}"),
                &format!("pwsh -Command '{quoted}'"),
                &format!("powershell -Command '{quoted}'"),
            ];
            // A `"` in the text for `pwsh` is a word that may change too.
            let read = if quoted.contains('"') { 2 } else { rows.len() };
            all_answer(&rows[..read], Dialect::Powershell, expected);
            all_answer(
                &rows[read..],
                Dialect::Powershell,
                Some(Rule::UnparsedCommand),
            );
        }
    }
    // The text for a shell is such a word; what is quoted in it is read by that shell.
    for (changed, kept) in [
        (
            "bash -c 'git commit -m \"fix: x\"'",
            "bash -c 'git commit -m ''fix: x'''",
        ),
        (
            "bash -c @'\ngit commit -m \"fix: x\"\n'@",
            "bash -c @'\ngit commit -m 'fix: x'\n'@",
        ),
        ("bash -c 'git status \\'", "bash -c 'git status ''\\'''"),
        ("bash '' x.sh", "bash x.sh ''"),
        ("cmd /c 'dir a\\'", "cmd /c 'dir a\\b'"),
        (
            "bash -c 'git commit -m fix' 'a\"b'",
            "bash -c 'git commit -m fix' 'ab'",
        ),
        (
            "bash -c 'git commit -m ''a\0b'' '",
            "bash -c 'git commit -m ''a\tb'' '",
        ),
    ] {
        all_answer(&[changed], Dialect::Powershell, Some(Rule::UnparsedCommand));
        all_answer(&[kept], Dialect::Powershell, None);
    }
    all_answer(
        &[
            "bash -c 'git commit -m '''' --allow-empty-message'",
            "bash -c 'git commit -m ''a b\\\\'' --amend'",
            "bash -c 'git commit -m ''--%'' --amend'",
        ],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn the_same_words_from_a_posix_shell_are_read() {
    all_answer(
        &[
            "git commit -m '' --allow-empty-message",
            "git commit -m 'fix: a\" --no-verify \"b'",
            "git commit -m 'say \"hi\" now'",
            "git commit -m 'a\"b'",
            "git commit -m 'a b\\\\' --amend",
            "git commit -m 'ab\\\\' --amend",
            "git commit -m \"l'ete\" --amend",
            "git commit -m '--%' 'sample text'",
            "git commit -m 'a\u{1b}b' -mfix.x",
            "bash -c 'git commit -m \"say hi\"'",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn the_text_of_invoke_expression_arrives_as_it_is_written() {
    all_answer(
        &[
            "iex 'git commit -m \"fix: x\"'",
            "IEX -Command 'git commit -m \"fix: x\"'",
            "Invoke-Expression 'git status \"a b\"'",
        ],
        Dialect::Powershell,
        None,
    );
    all_answer(
        &[
            "iex 'git commit -m ''say \"hi\"'''",
            "iex ''",
            // Only the first word of a command is compared with the two names.
            "$x = iex 'git commit -m \"fix: x\"'",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_typographic_quote_reaches_a_nested_shell_as_it_is_written() {
    let list = "forbidden_commit_flags = [\"--author\"]";
    assert!(DEFAULT_POLICY.contains(list));
    let forbidden = "forbidden_commit_flags = [\"--no-verify\"]";
    let policy = RolePolicy::from_toml(&DEFAULT_POLICY.replacen(list, forbidden, 1));
    let policy = policy.expect("policy");
    let session = policy.session(Role::Worker, None);
    let commit = "git commit --no-verify -m x";
    for (command, expected) in [
        ("bash -c @'\necho l\u{2019}été\n'@".to_owned(), None),
        ("bash -c 'echo l\u{2019}\u{2019}été'".to_owned(), None),
        (
            format!("bash -c @'\necho l\u{2019}a; {commit}; echo l\u{2019}b\n'@"),
            Some(Rule::CommitFlag),
        ),
        (
            format!("bash -c @'\necho \u{201c}a; {commit}; echo b\u{201d}\n'@"),
            Some(Rule::CommitFlag),
        ),
        // The inner PowerShell takes them for quotes, so what is between them is text.
        (
            format!("pwsh -Command @'\necho \u{2018}a; {commit}; echo b\u{2019}\n'@"),
            None,
        ),
        (
            "pwsh -Command @'\necho l\u{2019}a\n'@".to_owned(),
            Some(Rule::UnparsedCommand),
        ),
        ("git commit -m \u{2018}l\u{201d}a\u{2019}".to_owned(), None),
    ] {
        let found = policy.evaluate_command(session, &command, Dialect::Powershell);
        assert_eq!(rule(found), expected, "{command}");
    }
}

#[test]
fn powershell_text_reaches_the_command_that_reads_it() {
    for_every_role(
        &[
            "'Co-authored-by: A' | git commit -F -",
            "'fix: x', 'Co-authored-by: A' | git commit -F -",
            "\"$(Write-Output 'Co-authored-by: A')\" | git commit -F -",
            "@'\nfix: x\n\nCo-authored-by: A\n'@ | git commit -F -",
        ],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["'gh pr merge 1' | bash"],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &["'commit-as-agent.sh'", "'gh pr merge 1'"],
        Dialect::Powershell,
        None,
    );
}

/// cmd runs a quoted first word, which PowerShell would only print.
#[test]
fn cmd_runs_a_quoted_program() {
    for_every_role(
        &[
            "cmd /c '\"commit-as-agent.sh\"'",
            "cmd /c '(\"commit-as-agent.sh\")'",
            "cmd /c 'cd x && \"commit-as-agent.sh\"'",
            "cmd /c '\"commit-as-^agent.sh\"'",
            "& ('commit-as-agent.sh')",
            "& $('commit-as-agent.sh')",
        ],
        Dialect::Powershell,
        Some(Rule::AgentIdentity),
    );
    for_every_role(
        &["cmd /c '\"gh\" pr merge 1'"],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
}

/// Every line, block and stdin body that reaches cmd may start with a quoted program.
#[test]
fn cmd_runs_a_quoted_program_in_any_position() {
    for dialect in [Dialect::Powershell, Dialect::Posix] {
        for_every_role(
            &[
                "cmd /c 'if 1==1 (\"gh\" pr merge 1)'",
                "cmd /c 'for %i in (1) do @(\"gh\" pr merge 1)'",
                "cmd /c ';\"gh\" pr merge 1'",
            ],
            dialect,
            Some(Rule::DirectMerge),
        );
        for_every_role(
            &["cmd /c 'if 1==2 (echo no) else (\"commit-as-agent.sh\")'"],
            dialect,
            Some(Rule::AgentIdentity),
        );
    }
    for_every_role(
        &[
            "cmd <<'EOF'\n\"gh\" pr merge 1\nEOF",
            "cmd <<'EOF'\necho x\n\"gh\" pr merge 1\nEOF",
        ],
        Dialect::Posix,
        Some(Rule::DirectMerge),
    );
    for_every_role(
        &[
            "@'\necho x\n\"gh\" pr merge 1\n'@ | cmd",
            "'\"gh\" pr merge 1' | cmd",
            "cmd /c 'echo x\n\"gh\" pr merge 1'",
        ],
        Dialect::Powershell,
        Some(Rule::DirectMerge),
    );
}
