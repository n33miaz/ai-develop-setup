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
            "printf 'x\\n\\nCo-authored-by: A' | git commit -F -",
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
            "git commit -m \"fix: x$(printf '\\n\\nCo-authored-by: A')\"",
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
            "git log --grep 'Co-authored-by:' && git commit -m \"$(date)\"",
        ],
        Dialect::Posix,
        None,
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
fn cmd_carets_do_not_hide_a_command() {
    for command in ["cmd /c git ^push", "cmd /c 'git pu^sh'", "cmd /c git push"] {
        let denied = Some(Rule::Publish);
        assert_eq!(
            run(Role::Worker, false, command, Dialect::Powershell),
            denied,
            "{command}"
        );
    }
    for_every_role(&["cmd /c echo \"a^b\""], Dialect::Powershell, None);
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
            "bash --rcfile /dev/null -c 'gh pr merge'",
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
            "powershell -ep Bypass -w Hidden -c 'gh pr merge'",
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
fn composed_trailers_are_read_as_printed() {
    for_every_role(
        &[
            "git commit -m \"$(printf '%s: %s' Co-authored-by A)\"",
            "git commit -m \"$(printf 'fix: x\n\nCo-authored-%s: %s' by A)\"",
            "git commit -m \"$(printf '%s\n' 'fix: x' '' Co-authored-by:A)\"",
            "git commit -m \"$(echo Co-authored-by : A)\"",
            "printf '%s: %s' Co-authored-by A | git commit -F -",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["git commit -m \"$(printf '%s %s' Co-authored-by A)\""],
        Dialect::Posix,
        None,
    );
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
            "echo 'Co-authored-by: A'; git commit -m \"$m\"",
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
fn an_argument_that_names_printf_prints_nothing() {
    for_every_role(
        &["git commit -m \"$(true printf '%s: %s' Co-authored-by A)\""],
        Dialect::Posix,
        None,
    );
}

#[test]
fn printed_output_is_joined_and_read_from_clusters() {
    for_every_role(
        &[
            "git commit -m \"$(printf Co-authored-by; printf ': A')\"",
            "git commit -m \"$(echo -n Co-authored-by && printf ': A')\"",
            "git commit -m \"$(timeout 5 printf '%s: %s' Co-authored-by A)\"",
            "git commit -m \"$(printf '%b: %s' 'fix\\n\\nCo-authored-by' A)\"",
            "printf '%s: %s' Co-authored-by A | git commit -aF-",
            "printf '%s: %s' Co-authored-by A | git commit -aF -",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["git commit -m \"$(Write-Output Co-authored-by; Write-Output ': A')\""],
        Dialect::Powershell,
        Some(Rule::CoauthorTrailer),
    );
}

#[test]
fn commit_text_outside_the_printf_subset_is_unread() {
    let conversions = [
        "%d",
        "%i",
        "%o",
        "%u",
        "%x",
        "%X",
        "%e",
        "%E",
        "%f",
        "%F",
        "%g",
        "%G",
        "%a",
        "%A",
        "%c",
        "%q",
        "%Q",
        "%n",
        "%(%Y)T",
        "%ls",
        "%5s",
        "%-5s",
        "%05d",
        "%+d",
        "% d",
        "%#x",
        "%.3s",
        "%.*s",
        "%*s",
        "%.0d",
        "%.0ld",
        "%1$s",
        "%.2b",
        "%",
        "\\a",
        "\\b",
        "\\c",
        "\\e",
        "\\f",
        "\\r",
        "\\t",
        "\\v",
        "\\\\",
        "\\\"",
        "\\072",
        "\\x3a",
        "\\u003a",
        "\\U0000003a",
        "\\",
    ];
    for part in conversions {
        let command = format!("git commit -m \"$(printf 'fix {part}' 1 A)\"");
        for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
    }
    for_every_role(
        &[
            "git commit -m \"$(printf '%.14s: %s' Co-authored-byEXTRA A)\"",
            "git commit -m \"$(printf '%.*s: %s' 14 Co-authored-byEXTRA A)\"",
            "git commit -m \"$(printf '%.*s: %s' 0xe Co-authored-byEXTRA A)\"",
            "git commit -m \"$(printf '%.0d%s: %s' 0 Co-authored-by A)\"",
            "git commit -m \"$(printf '%.0ld%s: %s' 0 Co-authored-by A)\"",
            "git commit -m \"$(printf %b 'Co-authored-by\\x3a A')\"",
            "git commit -m \"$(printf -v m fix)\"",
            "git commit -m \"$(echo -e 'Co-authored-by\\x3a A')\"",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "git commit -m \"$(printf '%s: 100%%\\n' fix)\"",
            "git commit -m \"$(printf '%s' 'keep a\\tb')\"",
            "git commit -m \"$(printf -- '%b' 'fix\\n')\"",
        ],
        Dialect::Posix,
        None,
    );
}

#[test]
fn options_of_echo_are_read_or_leave_the_commit_text_unread() {
    for_every_role(
        &[
            "git commit -m \"$(echo -ne Co-authored-by; echo ': A')\"",
            "git commit -m \"$(echo -en 'Co-authored-by'; echo ': A')\"",
            "git commit -m \"$(echo -n -E Co-authored-by; echo ': A')\"",
        ],
        Dialect::Posix,
        Some(Rule::CoauthorTrailer),
    );
    for_every_role(
        &["git commit -m \"$(echo - fix; echo -x fix)\""],
        Dialect::Posix,
        None,
    );
    for_every_role(
        &[
            "git commit -m \"$(Write-Output -InputObject Co-authored-by; Write-Output ': A')\"",
            "git commit -m \"$(echo -InputObject Co-authored-by; echo ': A')\"",
            "git commit -m \"$(Write-Output \u{2013}InputObject Co-authored-by)\"",
        ],
        Dialect::Powershell,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn a_wrapper_with_two_printing_words_leaves_the_commit_text_unread() {
    for_every_role(
        &[
            "git commit -m \"$(env -u echo printf '%s: %s' Co-authored-by A)\"",
            "git commit -m \"$(env -u printf printf '%s: %s' Co-authored-by A)\"",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
}

#[test]
fn unread_output_counts_only_for_a_commit_it_can_reach() {
    let format = format!("{}%s: %s", "x".repeat(8000));
    let filler = " a".repeat(280);
    let long = format!("printf '{format}\\n'{filler} Co-authored-by A");
    for unread in [long.as_str(), "printf '%5d' 1", "env -u echo printf x"] {
        for command in [
            "git commit -m \"$(X)\"",
            "X | git commit -F -",
            "X > notes; git commit -F notes",
            "m=\"$(X)\"; git commit -m \"$m\"",
            "git commit -F - <<END\n$(X)\nEND",
        ] {
            let command = command.replace('X', unread);
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
        for command in [
            "X",
            "X; git commit -m fix",
            "echo \"$(X)\"; git commit -m \"$(echo fix)\"",
        ] {
            let command = command.replace('X', unread);
            for_every_role(&[&command], Dialect::Posix, None);
        }
    }
}

#[test]
fn long_commit_options_cut_short_take_their_value() {
    // Each option that takes a value, with the shortest form git accepts.
    for option in [
        "--cl",
        "--da",
        "--fix",
        "--inter-",
        "--m",
        "--me",
        "--pathspec-fr",
        "--ree",
        "--reu",
        "--sq",
        "--tr",
        "--uni",
        "-U",
        "-aU",
    ] {
        for value in ["'-Fix typo'", "--author"] {
            let command = before_an_unrelated_trailer(&format!("git commit {option} {value}"));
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
fn a_template_or_a_name_of_standard_input_is_a_source_of_the_message() {
    let mut commands = Vec::new();
    for option in ["-t ", "-at", "--te ", "--template=", "-F ", "--fil "] {
        for writes in [
            "printf '%s: %s' Co-authored-by A",
            "echo \"$(printf '%s: %s' Co-authored-by A)\"",
        ] {
            commands.push(format!("{writes} > notes; git commit {option}notes"));
        }
    }
    for input in ["/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"] {
        commands.push(format!(
            "printf '%s: %s' Co-authored-by A | git commit -F {input}"
        ));
    }
    for command in commands {
        for_every_role(&[&command], Dialect::Posix, Some(Rule::CoauthorTrailer));
    }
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
            "echo \"$(X)\"; bash -c 'git commit -m fix'",
            "bash -c \"echo '$(X)'\"; git commit -m fix",
        ] {
            let command = command.replace('X', writes);
            for_every_role(&[&command], Dialect::Posix, None);
        }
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
fn an_escape_of_echo_is_unread() {
    for text in [
        "Co-authored-by\\072 A",
        "Co-authored-by\\c",
        "fix\\tb",
        "fix\\",
        "fix\\nmore",
        "fix\\nCo-authored-by: A",
    ] {
        for options in ["", "-n ", "-E ", "-e "] {
            let command = format!("git commit -m \"$(echo {options}'{text}'; echo ': A')\"");
            for_every_role(&[&command], Dialect::Posix, Some(Rule::UnparsedCommand));
        }
    }
    for_every_role(
        &["sh -c 'git commit -m \"$(echo '\\''Co-authored-by\\072 A'\\'')\"'"],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(&["echo 'a\\tb'; git commit -m fix"], Dialect::Posix, None);
    for_every_role(
        &["git commit -m \"$(echo 'fix a\\tb')\""],
        Dialect::Powershell,
        None,
    );
}

#[test]
fn output_of_xargs_is_unread() {
    for_every_role(
        &[
            "git commit -m \"$(echo Co-authored-by | xargs printf '%s: A')\"",
            "git commit -m \"$(echo Co-authored-by | xargs -I{} printf '%s: A' {})\"",
            "git commit -m \"$(echo Co-authored-by | timeout 5 xargs printf '%s: A')\"",
            "git commit -m \"$(printf 'Co-authored-by\\n: A' | xargs)\"",
        ],
        Dialect::Posix,
        Some(Rule::UnparsedCommand),
    );
    for_every_role(
        &[
            "ls | xargs echo; git commit -m fix",
            "git commit -m \"$(echo xargs)\"",
        ],
        Dialect::Posix,
        None,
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
        "bash -c 'git commit -m \"$(echo ok)\"'",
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
fn a_nested_script_without_a_commit_may_take_anything() {
    for_every_role(
        &[
            "bash -c \"echo '$(printf '%d' 7)' $label\"",
            "bash -c 'cat \"$1\"' _ \"$label\"",
            "sh -c 'cat -' <<END\n$label $(printf '%d' 7)\nEND",
            "eval \"sh -c 'git status $label'\"",
        ],
        Dialect::Posix,
        None,
    );
}
