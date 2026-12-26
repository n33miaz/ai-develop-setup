use ads_core::role_check::event::{EventSettings, Folder, RoleEvent, Subject, summarize};
use ads_core::role_check::policy::{DEFAULT_POLICY, Decision, Mode, Role, RolePolicy, Rule};
use ads_core::role_check::shell::Dialect;

const DAY: i64 = 86_400;
const NOW: i64 = 1_800_000_000;

fn policy() -> RolePolicy {
    RolePolicy::from_toml(DEFAULT_POLICY).expect("default policy")
}

fn with_events(events: &str) -> Result<RolePolicy, toml::de::Error> {
    let text = DEFAULT_POLICY.replace("\r\n", "\n");
    let (head, rest) = text.split_once("\n[events]\n").expect("[events]");
    let tail = rest.find("\n[").map_or("", |at| &rest[at..]);
    RolePolicy::from_toml(&format!("{head}\n{events}\n{tail}"))
}

fn denied(rule: Rule) -> Decision {
    Decision::Deny { rule, reason: "" }
}

fn fragment_of(subject: Subject<'_>, fragment_chars: usize) -> String {
    let settings = EventSettings {
        fragment_chars,
        ..EventSettings::default()
    };
    let decision = denied(Rule::Publish);
    RoleEvent::new(
        &settings,
        NOW,
        Role::Worker,
        decision,
        subject,
        Folder::Open,
    )
    .expect("event")
    .fragment
}

fn event(at: i64, role: Role, rule: Rule, mode: Mode) -> RoleEvent {
    RoleEvent {
        at,
        role,
        rule,
        mode,
        fragment: String::new(),
    }
}

#[test]
fn a_refused_command_becomes_an_event() {
    let policy = policy();
    let command = "git push origin main";
    let session = policy.session(Role::Worker, Some(false));
    let decision = policy.evaluate_command(session, command, Dialect::Posix);
    let event = RoleEvent::new(
        policy.events(),
        NOW,
        session.role,
        decision,
        Subject::Command(command),
        Folder::Open,
    );
    let expected = RoleEvent {
        at: NOW,
        role: Role::Worker,
        rule: Rule::Publish,
        mode: Mode::Deny,
        fragment: "git push origin".to_owned(),
    };
    assert_eq!(event, Some(expected));
}

#[test]
fn a_warning_keeps_its_mode_and_an_allowed_call_leaves_no_event() {
    let record = |decision| {
        RoleEvent::new(
            policy().events(),
            NOW,
            Role::Coordinator,
            decision,
            Subject::Edit("src/main.rs"),
            Folder::Open,
        )
    };
    let warned = record(Decision::Warn {
        rule: Rule::CoordinatorProductEdit,
        reason: "",
    });
    assert_eq!(warned.expect("event").mode, Mode::Warn);
    assert_eq!(record(Decision::Allow), None);
}

#[test]
fn a_restricted_folder_leaves_no_event() {
    for subject in [Subject::Command("git push origin"), Subject::Edit("a/b.rs")] {
        for decision in [
            denied(Rule::Publish),
            Decision::Warn {
                rule: Rule::Publish,
                reason: "",
            },
        ] {
            let event = RoleEvent::new(
                policy().events(),
                NOW,
                Role::Worker,
                decision,
                subject,
                Folder::Restricted,
            );
            assert_eq!(event, None);
        }
    }
}

#[test]
fn the_fragment_is_never_the_full_command() {
    let cases = [
        ("git push", "git"),
        ("  git \t push \n", "git"),
        ("./commit-agente.sh", ""),
        ("gh pr merge 12", "gh pr merge"),
        ("cd x &&\ngit push\u{1b}[0m", "cd x"),
        ("", ""),
        (" \n ", ""),
    ];
    for (command, expected) in cases {
        assert_eq!(fragment_of(Subject::Command(command), 200), expected);
    }
}

#[test]
fn the_fragment_keeps_whole_words_within_the_limit() {
    let command = "git push origin main";
    for (limit, expected) in [
        (0, ""),
        (2, ""),
        (3, "git"),
        (7, "git"),
        (8, "git push"),
        (15, "git push origin"),
        (200, "git push origin"),
    ] {
        assert_eq!(fragment_of(Subject::Command(command), limit), expected);
    }
    // Characters, not bytes.
    assert_eq!(fragment_of(Subject::Command("ação útil x"), 9), "ação útil");
}

#[test]
fn the_fragment_hides_known_secret_shapes() {
    let value = "synthetic0value1";
    for (command, expected) in [
        (format!("GH_TOKEN={value} git push origin main"), ""),
        (
            format!("tool --password {value} && git push"),
            "tool --password",
        ),
    ] {
        assert_eq!(fragment_of(Subject::Command(&command), 200), expected);
    }
}

#[test]
fn the_fragment_ends_at_a_masked_value_with_an_escaped_space() {
    let command = r"PASSWORD=one\ two git push origin main";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
}

#[test]
fn the_fragment_ends_at_a_masked_value_with_a_quoted_new_line() {
    let command = "PASSWORD=\"one\ntwo\" git push origin main";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
}

#[test]
fn the_fragment_ends_at_the_mask_inside_a_word() {
    let command = r"PASSWORD=one\&two git push origin main";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
}

#[test]
fn the_fragment_ends_at_a_folder_after_an_option() {
    let command = "tool --out /srv/data/one --force now";
    assert_eq!(fragment_of(Subject::Command(command), 200), "tool --out");
}

#[test]
fn the_fragment_ends_at_a_folder_after_a_change_of_folder() {
    let command = "cd /srv/data/one && git push origin main";
    assert_eq!(fragment_of(Subject::Command(command), 200), "cd");
}

#[test]
fn the_fragment_ends_at_a_command_called_by_its_path() {
    let command = "/opt/tools/bin/git push origin main";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
}

#[test]
fn the_fragment_ends_at_a_windows_path() {
    let command = r"cd C:\data\one && git push origin";
    assert_eq!(fragment_of(Subject::Command(command), 200), "cd");
    let command = r".\one\tool.exe push origin";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
}

#[test]
fn the_fragment_ends_at_an_option_with_a_value() {
    let command = "tool run --out=/srv/data/one --force now";
    assert_eq!(fragment_of(Subject::Command(command), 200), "tool run");
}

#[test]
fn the_fragment_ends_at_an_appending_assignment() {
    let command = "NAME+=one git push origin";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
}

#[test]
fn a_separator_at_the_end_is_not_the_dropped_word() {
    for (command, expected) in [
        ("git push ;", "git"),
        ("git push &", "git"),
        ("git push;", ""),
        ("git checkout --", "git"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn a_comment_at_the_end_is_not_the_dropped_word() {
    for (command, expected) in [
        ("git push # one note", "git"),
        ("git push ;# one note", "git"),
        ("git push <# one note #>", "git"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn only_a_short_plain_extension_is_kept() {
    for (path, expected) in [
        ("a/one.markdowns", ""),
        ("a/one.markdown", "*.markdown"),
        ("a/one.RS", "*.rs"),
        ("a/one.a-b", ""),
        ("a/one.ação", ""),
    ] {
        assert_eq!(fragment_of(Subject::Edit(path), 200), expected, "{path}");
    }
}

#[test]
fn an_edit_keeps_only_the_kind_of_file() {
    for (path, expected) in [
        ("home/someone/project/main.rs", "*.rs"),
        (r"C:\some.one\project\view.test.tsx", "*.tsx"),
        ("main.rs", "*.rs"),
        ("some.one/Makefile", ""),
        (".env", ""),
        ("name.", ""),
        ("a.not an extension", ""),
        ("", ""),
    ] {
        assert_eq!(fragment_of(Subject::Edit(path), 200), expected, "{path}");
    }
    assert_eq!(fragment_of(Subject::Edit("a/main.rs"), 3), "");
}

#[test]
fn events_are_counted_by_role_rule_and_mode() {
    let events = [
        event(NOW, Role::Worker, Rule::Publish, Mode::Deny),
        event(NOW - 1, Role::Worker, Rule::Publish, Mode::Deny),
        event(NOW - 2, Role::Worker, Rule::Publish, Mode::Warn),
        event(NOW - 3, Role::Audit, Rule::Publish, Mode::Deny),
        event(NOW - 4, Role::Worker, Rule::DirectMerge, Mode::Deny),
    ];
    let counts: Vec<_> = summarize(&events, NOW, 1).into_iter().collect();
    assert_eq!(
        counts,
        [
            ((Role::Worker, Rule::DirectMerge, Mode::Deny), 1),
            ((Role::Worker, Rule::Publish, Mode::Deny), 2),
            ((Role::Worker, Rule::Publish, Mode::Warn), 1),
            ((Role::Audit, Rule::Publish, Mode::Deny), 1),
        ]
    );
    assert!(summarize(&[], NOW, 1).is_empty());
}

#[test]
fn only_events_inside_the_window_are_counted() {
    let count = |at, days| {
        let events = [event(at, Role::Worker, Rule::Publish, Mode::Deny)];
        summarize(&events, NOW, days).values().sum::<u64>()
    };
    assert_eq!(count(NOW, 7), 1);
    assert_eq!(count(NOW - 7 * DAY + 1, 7), 1);
    assert_eq!(count(NOW - 7 * DAY, 7), 0);
    assert_eq!(count(NOW - 7 * DAY, 8), 1);
    assert_eq!(count(NOW + 1, 7), 0);
    assert_eq!(count(NOW, 0), 0);
    assert!(summarize(&[], i64::MIN, u32::MAX).is_empty());
}

#[test]
fn event_settings_have_defaults_and_limits() {
    let default = EventSettings {
        fragment_chars: 40,
        summary_days: 7,
    };
    assert_eq!(*policy().events(), default);
    assert_eq!(*with_events("").expect("optional").events(), default);
    let partial = with_events("[events]\nsummary_days = 30").expect("partial");
    assert_eq!(
        *partial.events(),
        EventSettings {
            summary_days: 30,
            ..default
        }
    );
    for valid in [
        "fragment_chars = 0",
        "fragment_chars = 200",
        "summary_days = 1",
        "summary_days = 3650",
    ] {
        assert!(
            with_events(&format!("[events]\n{valid}")).is_ok(),
            "{valid}"
        );
    }
    for invalid in [
        "fragment_chars = 201",
        "fragment_chars = -1",
        "summary_days = 0",
        "summary_days = 3651",
        "summary_days = \"7\"",
        "other = 1",
    ] {
        assert!(
            with_events(&format!("[events]\n{invalid}")).is_err(),
            "{invalid}"
        );
    }
}
