use ads_contracts::RecordUsageEventV1Role as Role;
use ads_core::output_compaction::{
    DEFAULT_POLICY, OutputCompactionPolicy, Refusal, Request, ScanRecord, ScanRefusal,
    SettingRequest, SettingRules, named_paths,
};

const ROLES: [Role; 5] = [
    Role::Executor,
    Role::Reviewer,
    Role::Router,
    Role::Advisor,
    Role::Orchestrator,
];

fn parse(text: &str) -> OutputCompactionPolicy {
    OutputCompactionPolicy::from_toml(text).unwrap()
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from} not in defaults");
    text.replace(from, to)
}

fn executor_text() -> String {
    replaced(
        DEFAULT_POLICY,
        "enabled_roles = []",
        "enabled_roles = [\"executor\"]",
    )
}

fn executor() -> OutputCompactionPolicy {
    parse(&executor_text())
}

fn decide_in(
    policy: &OutputCompactionPolicy,
    command: &str,
    cwd: &str,
    work_folders: &[&str],
    restricted: &[&str],
) -> Result<(), Refusal> {
    let restricted: Vec<String> = restricted.iter().map(|f| (*f).to_owned()).collect();
    policy.decide(&Request {
        role: Role::Executor,
        command,
        cwd,
        work_folders,
        restricted_folders: &restricted,
    })
}

fn decide(policy: &OutputCompactionPolicy, command: &str) -> Result<(), Refusal> {
    decide_in(policy, command, "/home/user/project", &[], &[])
}

#[test]
fn every_role_is_off_by_default() {
    let policy = parse(DEFAULT_POLICY);
    for role in ROLES {
        let request = Request {
            role,
            command: "git status",
            cwd: "/home/user/project",
            work_folders: &[],
            restricted_folders: &[],
        };
        assert_eq!(policy.decide(&request), Err(Refusal::RoleDisabled));
    }
}

#[test]
fn enabling_one_role_does_not_enable_the_others() {
    let policy = executor();
    for role in ROLES {
        let request = Request {
            role,
            command: "git status",
            cwd: "/home/user/project",
            work_folders: &[],
            restricted_folders: &[],
        };
        let expected = if role == Role::Executor {
            Ok(())
        } else {
            Err(Refusal::RoleDisabled)
        };
        assert_eq!(policy.decide(&request), expected);
    }
}

#[test]
fn listed_commands_are_compactable() {
    for command in [
        "git status",
        "git status -sb",
        "git log -20 --oneline",
        "git log --color --pretty=format:%h HEAD~3",
        "git log -Supdate",
        "git log -wGupdate",
        "git log -n5 -wOorder",
        "git log --format=%h:sub",
        "git --no-pager log main..topic",
        "git -C sub status",
        "ls -la",
    ] {
        assert_eq!(decide(&executor(), command), Ok(()), "{command}");
    }
}

#[test]
fn diff_output_is_excluded_by_default() {
    for command in [
        "git diff",
        "git diff --stat",
        "git -C sub --no-pager diff HEAD~1",
        "git log -p",
        "git log -u -3",
        "git log -U8",
        "git log -pw",
        "git log -wp",
        "git log -zp",
        "git log -wu",
        "git log -wc",
        "git log -wU1",
        "git log -wL1:file.rs",
        "git log --patch",
        "git log --pat",
        "git log --patch-with-stat",
        "git log --cc",
        "git log -L10:file.rs",
        "git log --word-diff=plain",
        "git status -v",
        "git status -sv",
        "git status --verbose",
    ] {
        assert_eq!(
            decide(&executor(), command),
            Err(Refusal::Diff),
            "{command}"
        );
    }
}

#[test]
fn diff_output_can_be_included() {
    let policy = parse(&replaced(
        &executor_text(),
        "include_diffs = false",
        "include_diffs = true",
    ));
    for command in ["git diff", "git log -p", "git status -v"] {
        assert_eq!(decide(&policy, command), Ok(()), "{command}");
    }
    let policy = policy.without_diffs();
    for command in ["git diff", "git log -p", "git status -v"] {
        assert_eq!(decide(&policy, command), Err(Refusal::Diff), "{command}");
    }
    assert_eq!(decide(&policy, "git log"), Ok(()));
}

#[test]
fn the_command_list_is_a_parameter() {
    let policy = parse(&replaced(
        &executor_text(),
        "\"git status\", \"git log\", \"ls\"",
        "\"ls\"",
    ));
    assert_eq!(decide(&policy, "ls"), Ok(()));
    assert_eq!(decide(&policy, "git status"), Err(Refusal::NotListed));
}

#[test]
fn a_document_without_the_telemetry_key_loads_with_it_off() {
    let text = replaced(&executor_text(), "proxy_telemetry = false", "");
    let work = ["/home/user/open"];
    let rules = setting(&parse(&text), Role::Executor, &work, &[]).unwrap();
    assert!(!rules.proxy_telemetry);
}

#[test]
fn unchecked_commands_cannot_be_listed() {
    let text = replaced(DEFAULT_POLICY, "\"ls\"", "\"git show\"");
    assert!(OutputCompactionPolicy::from_toml(&text).is_err());
}

#[test]
fn forms_that_cannot_be_checked_are_refused() {
    for command in [
        "",
        "git",
        "cat file",
        "git show HEAD",
        "git -c status.verbose=true status",
        "git --git-dir=/other/.git log",
        "git status && git diff",
        "git status; git diff",
        "git log | head",
        "git log\ngit diff",
        "ls $HOME",
        "ls %USERPROFILE%",
        "git log --color=%NAME%",
        "git log --format=%h:%s",
        "git log --format=%h --date=%NAME",
        "git -C -%NAME log --format=%h",
        "git log -OC:order",
        "ls ~/notes",
        "ls *",
        "ls \"a b\"",
        "ls a,b",
        "ls C:notes",
        "git log -- :/notes",
    ] {
        assert_eq!(
            decide(&executor(), command),
            Err(Refusal::Unrecognized),
            "{command:?}"
        );
    }
}

#[test]
fn restricted_working_folders_are_always_excluded() {
    let policy = parse(&replaced(
        &executor_text(),
        "include_diffs = false",
        "include_diffs = true",
    ));
    let restricted = ["C:/work/restricted"];
    for cwd in [
        "C:/work/restricted",
        "C:\\Work\\Restricted\\repo",
        "/c/work/restricted/repo",
        "C:/work/open/../restricted",
        "C:/work",
        "relative/folder",
        "",
    ] {
        assert_eq!(
            decide_in(&policy, "git status", cwd, &[], &restricted),
            Err(Refusal::RestrictedFolder),
            "{cwd:?}"
        );
    }
    assert_eq!(
        decide_in(&policy, "git status", "C:/work/open", &[], &restricted),
        Ok(())
    );
}

#[test]
fn a_profile_that_works_in_a_restricted_folder_is_excluded_everywhere() {
    assert_eq!(
        decide_in(
            &executor(),
            "git status",
            "/home/user/open",
            &["/home/user/open", "/srv/restricted/repo"],
            &["/srv/restricted"],
        ),
        Err(Refusal::RestrictedFolder)
    );
}

#[test]
fn arguments_cannot_reach_a_restricted_folder() {
    for command in [
        "ls /srv/restricted",
        "ls ../../../srv/restricted/repo",
        "ls -R /srv",
        "git -C /srv/restricted status",
        "git -C /srv -C restricted log",
        "git log -- /srv/restricted/file",
        "git diff --no-index /srv/restricted/a b",
        "ls --hide=x /srv/restricted",
        "ls ../../../..",
        "git log -O../../../srv/restricted/order",
        "git log -O/srv/restricted/order",
        "git log -wO../../../srv/restricted/order",
        "git log -zwO/srv/restricted/order",
        "git log -L1:../../../srv/restricted/a:b",
        "git log --stat -O --/../../../../srv/restricted/order",
        "git log --stat -O -1/../../../../srv/restricted/order",
        "git log --stat -O -./../../../../srv/restricted/order",
        "git log --stat -O -_/../../../../srv/restricted/order",
        "git log --stat --output --/../../../../srv/restricted/order",
        "git log --stat --output -1/../../../../srv/restricted/order",
        "git log --stat --output -./../../../../srv/restricted/order",
        "git log --stat --output -_/../../../../srv/restricted/order",
    ] {
        assert_eq!(
            decide_in(
                &executor(),
                command,
                "/home/user/open",
                &[],
                &["/srv/restricted"],
            ),
            Err(Refusal::RestrictedFolder),
            "{command}"
        );
    }
}

#[test]
fn listings_that_follow_links_are_refused() {
    let decide = |command| decide_in(&executor(), command, "/srv/open", &[], &["/srv/restricted"]);
    for command in [
        "ls -L",
        "ls -H",
        "ls -lL",
        "ls -Ll",
        "ls -lH sub",
        "ls -RL",
        "ls sub -a -L",
        "ls --dereference",
        "ls -l --dereference-command-line sub",
        "ls -l --dereference-command-line-symlink-to-dir sub",
        "ls -R --deref",
        // What the link leads to decides the color, the indicator or the address of its name.
        "ls --color",
        "ls -l --color=always",
        "ls -l --color=auto",
        "ls -F",
        "ls -lF",
        "ls -l --classify",
        "ls -l --file-type",
        "ls -l --indicator-style=file-type",
        "ls --hyperlink",
        "ls --group-directories-first",
        // Not on the list, or not by its whole name.
        "ls -ly",
        "ls --unknown",
        "ls --al",
        "ls --color=neve",
        "ls --all=x",
    ] {
        assert_eq!(decide(command), Err(Refusal::Unrecognized), "{command}");
    }
    for command in [
        "ls",
        "ls -la",
        "ls -R",
        "ls -lh sub",
        "ls -AlhrtS1dR sub",
        "ls --all --almost-all --directory --human-readable --reverse",
        "ls --recursive",
        "ls -l --color=never sub",
        "ls -l -- -x/a",
    ] {
        assert_eq!(decide(command), Ok(()), "{command}");
    }
    let unrestricted = decide_in(&executor(), "ls -lF --color", "/srv/open", &[], &[]);
    assert_eq!(unrestricted, Ok(()));
}

#[test]
fn a_command_gives_the_paths_it_names() {
    for (command, expected) in [
        ("ls sub/a", &["/srv/open/sub/a"][..]),
        ("ls /var/a", &["/var/a"]),
        ("ls C:/var/a", &["C:/var/a"]),
        ("git log -wOsub/order", &["/srv/open/sub/order"]),
        ("git log -O -/order", &["/srv/open/-/order"]),
        ("git log --output=sub/a", &["/srv/open/sub/a"]),
        ("git log HEAD:sub/a", &["/srv/open/sub/a"]),
        (
            "git -C sub -C ../other log -- a",
            &[
                "/srv/open/sub",
                "/srv/open/sub/../other",
                "/srv/open/sub/../other/a",
            ],
        ),
    ] {
        let paths = named_paths(command, "/srv/open").unwrap();
        for path in expected {
            assert!(paths.iter().any(|found| found == path), "{command}: {path}");
        }
    }
    assert_eq!(named_paths("ls", "/srv/open"), Some(Vec::new()));
    // Two separators at the start would name a server.
    assert_eq!(named_paths("ls sub", "/"), Some(vec!["/sub".to_owned()]));
    for command in ["cat a", "ls a; ls b", "ls C:a"] {
        assert_eq!(named_paths(command, "/srv/open"), None, "{command}");
    }
}

#[test]
fn paths_without_a_drive_cannot_reach_a_restricted_folder() {
    let policy = executor();
    let restricted = ["C:/work/restricted"];
    for command in [
        "git -C /work/restricted status",
        "git -C /work -C restricted status",
        "git -C /c/work/restricted status",
        "git log -- /work/restricted/file",
        "ls /work/restricted",
        "ls /work/open/../restricted",
        "ls /",
        "git log -O/work/restricted/order",
        "git log -O../restricted/order",
        "git log -OC:/work/restricted/order",
        "git log -wOC:/work/restricted/order",
    ] {
        for cwd in ["C:/work/open", "/c/work/open"] {
            assert_eq!(
                decide_in(&policy, command, cwd, &[], &restricted),
                Err(Refusal::RestrictedFolder),
                "{command} in {cwd}"
            );
        }
    }
    for command in [
        "ls /work/open",
        "ls /c/work/open",
        "ls D:/work/restricted",
        "git log -Oorder",
        "git log -O../other/order",
        "git log -OC:/work/other/order",
        "git log -n5 -20 -Supdate",
        "git log -n5",
        "git log --stat",
        "git status -sb",
        "ls -la",
    ] {
        assert_eq!(
            decide_in(&policy, command, "C:/work/open", &[], &restricted),
            Ok(()),
            "{command}"
        );
    }
}

#[test]
fn either_side_may_omit_the_drive() {
    let policy = executor();
    for (cwd, restricted) in [
        ("/work/restricted/repo", "C:/work/restricted"),
        ("C:/work/restricted/repo", "/work/restricted"),
        ("C:/c/restricted", "/c/restricted"),
        ("/c/restricted", "C:/c/restricted"),
    ] {
        assert_eq!(
            decide_in(&policy, "git status", cwd, &[], &[restricted]),
            Err(Refusal::RestrictedFolder),
            "{cwd} with {restricted}"
        );
    }
}

#[test]
fn device_paths_cannot_reach_a_restricted_folder() {
    let policy = executor();
    let restricted = ["C:/work/restricted"];
    for command in [
        "git -C //./C:/work/restricted status",
        "git log -- //./C:/work/restricted/file",
        "ls //./C:/work/restricted",
    ] {
        assert_eq!(
            decide_in(&policy, command, "C:/work/open", &[], &restricted),
            Err(Refusal::RestrictedFolder),
            "{command}"
        );
    }
    for cwd in [r"\\?\C:\work\restricted", r"\\.\C:\work\restricted"] {
        assert_eq!(
            decide_in(&policy, "git status", cwd, &[], &restricted),
            Err(Refusal::RestrictedFolder),
            "{cwd}"
        );
    }
}

#[test]
fn an_unresolvable_restricted_folder_fails_closed() {
    assert_eq!(
        decide_in(&executor(), "ls", "/home/user/open", &[], &["secrets"]),
        Err(Refusal::RestrictedFolder)
    );
}

#[test]
fn path_case_follows_the_parameter() {
    let sensitive = parse(&replaced(
        &executor_text(),
        "case_sensitive_paths = false",
        "case_sensitive_paths = true",
    ));
    let run = |policy: &OutputCompactionPolicy| {
        decide_in(policy, "ls", "/srv/Restricted", &[], &["/srv/restricted"])
    };
    assert_eq!(run(&executor()), Err(Refusal::RestrictedFolder));
    assert_eq!(run(&sensitive), Ok(()));
}

fn setting(
    policy: &OutputCompactionPolicy,
    role: Role,
    work_folders: &[&str],
    restricted: &[&str],
) -> Result<SettingRules, Refusal> {
    let restricted: Vec<String> = restricted.iter().map(|f| (*f).to_owned()).collect();
    policy.decide_setting(&SettingRequest {
        role,
        settings_file: "/var/product/settings.json",
        work_folders,
        restricted_folders: &restricted,
    })
}

#[test]
fn the_setting_is_off_by_default_and_per_role() {
    for role in ROLES {
        let work = ["/home/user/open"];
        assert_eq!(
            setting(&parse(DEFAULT_POLICY), role, &work, &[]),
            Err(Refusal::RoleDisabled)
        );
        assert_eq!(
            setting(&executor(), role, &work, &[]).is_ok(),
            role == Role::Executor
        );
    }
}

#[test]
fn the_setting_leaves_diffs_and_telemetry_out_by_default() {
    let work = ["/home/user/open"];
    let rules = setting(&executor(), Role::Executor, &work, &[]).unwrap();
    assert_eq!(rules.commands, ["git status", "git log", "ls"]);
    assert!(!rules.proxy_telemetry);

    let text = replaced(
        &executor_text(),
        "include_diffs = false",
        "include_diffs = true",
    );
    let text = replaced(&text, "proxy_telemetry = false", "proxy_telemetry = true");
    let rules = setting(&parse(&text), Role::Executor, &work, &[]).unwrap();
    assert!(rules.commands.contains(&"git diff"));
    assert!(rules.proxy_telemetry);

    let none = replaced(&executor_text(), "\"git status\", \"git log\", \"ls\"", "");
    assert_eq!(
        setting(&parse(&none), Role::Executor, &work, &[]),
        Err(Refusal::NotListed)
    );
}

#[test]
fn the_setting_is_refused_for_restricted_or_unknown_folders() {
    let check = |work: &[&str], restricted: &[&str]| {
        setting(&executor(), Role::Executor, work, restricted).map(|_| ())
    };
    let open = "/home/user/open";
    assert_eq!(check(&[open], &["/srv/restricted"]), Ok(()));
    assert_eq!(check(&[], &[]), Err(Refusal::UnknownWorkFolders));
    for (work, restricted) in [
        (&[open, "/srv/restricted/repo"][..], "/srv/restricted"),
        (&["/srv"][..], "/srv/restricted"),
        (&[open][..], "/var/product"),
    ] {
        assert_eq!(
            check(work, &[restricted]),
            Err(Refusal::RestrictedFolder),
            "{work:?}"
        );
    }
}

#[test]
fn the_scan_gate_ties_the_record_to_the_binary() {
    let policy = parse(DEFAULT_POLICY);
    let scan = |commit: &str, sessions: bool| {
        let record: ScanRecord = toml::from_str(&format!(
            "binary_sha256 = \"ab\"\nsource_commit = \"{commit}\"\n\
             binary_origin = \"published_checksum\"\nreported = 0\n\
             reads_session_stores = {sessions}\n"
        ))
        .unwrap();
        policy.decide_scan(&record, "AB")
    };
    let commit = "0".repeat(40);
    assert_eq!(scan(&commit, false), Ok(()));
    assert_eq!(scan("main", false), Err(ScanRefusal::NoSourceCommit));
    assert_eq!(scan(&commit, true), Err(ScanRefusal::ReadsSessionStores));
}

/// The caller runs the command again when the compactor fails after running it.
#[test]
fn only_commands_that_are_safe_to_repeat_are_accepted() {
    let text = replaced(
        &executor_text(),
        "include_diffs = false",
        "include_diffs = true",
    );
    let policy = parse(&text);
    for command in [
        "git log -1 --output=report.txt",
        "git log -1 --output report.txt",
        "git log --outp=report.txt",
        "git log -p --output=report.txt",
        // Git takes the first `--` here as the value of the option before it.
        "git log --decorate-refs -- --output=report.txt",
        "git log -L -- --output=report.txt",
        "git log -- --output=report.txt",
        "git diff --output=report.txt",
        "git diff --output report.txt HEAD",
        "git status --output=report.txt",
        // These run another program.
        "git log --ext-diff",
        "git diff --ext-diff",
        "git log --show-signature",
        "git log --format=%GK",
        // Not known, or abbreviated.
        "git log --unknown",
        "git log --onel",
        "git log -wo",
        "git status --unknown",
        "git status -sx",
        "git diff --unknown",
    ] {
        let refused = Err(Refusal::NotRepeatable);
        assert_eq!(decide(&policy, command), refused, "{command}");
    }
    for command in [
        "git log --oneline --graph --all --decorate --stat -n 5",
        "git log --since=2.weeks --author=someone --no-merges -i",
        "git log -p -U3 -M90% -- src -x/a",
        "git log -Soutput -Goutput",
        "git diff --cached --name-only HEAD",
        "git diff -wb --stat",
        "git status --short --branch --untracked-files=no",
        "git status -sbuno --porcelain=v2",
        "ls -la --color=auto --sort=size output",
    ] {
        assert_eq!(decide(&policy, command), Ok(()), "{command}");
    }
}

/// A signature placeholder may carry a modifier, and a stream is empty when read again.
#[test]
fn signature_modifiers_and_stream_operands_are_not_repeated() {
    let text = replaced(
        &executor_text(),
        "include_diffs = false",
        "include_diffs = true",
    );
    let policy = parse(&text);
    for command in [
        "git log -1 --format=%+GS",
        "git log -1 --format=%-GS",
        "git log -1 --pretty=%+GK",
        "git diff --no-index --numstat - src/a",
        "git diff --no-index -- src/a -",
        "git diff - src/a",
        "git diff --no-index /dev/stdin src/a",
        "git diff --no-index //dev/fd/0 src/a",
        "git diff --no-index /proc/self/fd/0 src/a",
        "git diff --no-index ../../dev/stdin src/a",
    ] {
        let refused = Err(Refusal::NotRepeatable);
        assert_eq!(decide(&policy, command), refused, "{command}");
    }
    for command in [
        "git log -1 --format=%+s",
        "git diff --no-index /dev/null src/a",
        "git diff --stat -- src/dev/a ./-",
    ] {
        assert_eq!(decide(&policy, command), Ok(()), "{command}");
    }
}
