use ads_core::role_check::policy::{DEFAULT_POLICY, Decision, Role, RolePolicy, Rule};
use ads_core::role_check::shell::Dialect;

const ROLES: [Role; 4] = [Role::Coordinator, Role::Worker, Role::Audit, Role::OneOff];

fn policy() -> RolePolicy {
    RolePolicy::from_toml(DEFAULT_POLICY).expect("default policy")
}

fn rule(decision: Decision) -> Option<Rule> {
    match decision {
        Decision::Allow => None,
        Decision::Deny { rule, .. } => Some(rule),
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
    let allow = DEFAULT_POLICY.replace(
        "unparsed_command = \"deny\"",
        "unparsed_command = \"allow\"",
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
        DEFAULT_POLICY.replace("unparsed_command = \"deny\"", "unparsed_command = \"warn\""),
        DEFAULT_POLICY.replace("\ncan_publish = false", "\ncan_publish = \"no\""),
        DEFAULT_POLICY.replace("[\"gh pr merge\"]", "[\" \"]"),
        DEFAULT_POLICY.replace("merge_commands = [\"gh pr merge\"]", ""),
    ];
    for text in cases {
        assert!(RolePolicy::from_toml(&text).is_err());
    }
}
