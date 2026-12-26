use ads_core::role_check::event::{EventSettings, Folder, RoleEvent, Subject, summarize};
use ads_core::role_check::policy::{DEFAULT_POLICY, Decision, Mode, Role, RolePolicy, Rule};
use ads_core::role_check::shell::{Dialect, parse};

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
        Subject::Command(command, Some(Dialect::Posix)),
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
    for subject in [
        Subject::Command("git push origin", None),
        Subject::Edit("a/b.rs"),
    ] {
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
        assert_eq!(fragment_of(Subject::Command(command, None), 200), expected);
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
        assert_eq!(
            fragment_of(Subject::Command(command, None), limit),
            expected
        );
    }
    // Characters, not bytes.
    assert_eq!(
        fragment_of(Subject::Command("ação útil x", None), 9),
        "ação útil"
    );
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
        assert_eq!(fragment_of(Subject::Command(&command, None), 200), expected);
    }
}

#[test]
fn the_fragment_ends_at_a_masked_value_with_an_escaped_space() {
    let command = r"PASSWORD=one\ two git push origin main";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "");
}

#[test]
fn the_fragment_ends_at_a_masked_value_with_a_quoted_new_line() {
    let command = "PASSWORD=\"one\ntwo\" git push origin main";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "");
}

#[test]
fn the_fragment_ends_at_the_mask_inside_a_word() {
    let command = r"PASSWORD=one\&two git push origin main";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "");
}

#[test]
fn the_fragment_ends_at_a_folder_after_an_option() {
    let command = "tool --out /srv/data/one --force now";
    assert_eq!(
        fragment_of(Subject::Command(command, None), 200),
        "tool --out"
    );
}

#[test]
fn the_fragment_ends_at_a_folder_after_a_change_of_folder() {
    let command = "cd /srv/data/one && git push origin main";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "cd");
}

#[test]
fn the_fragment_ends_at_a_command_called_by_its_path() {
    let command = "/opt/tools/bin/git push origin main";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "");
}

#[test]
fn the_fragment_ends_at_a_windows_path() {
    let command = r"cd C:\data\one && git push origin";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "cd");
    let command = r".\one\tool.exe push origin";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "");
}

#[test]
fn the_fragment_ends_at_an_option_with_a_value() {
    let command = "tool run --out=/srv/data/one --force now";
    assert_eq!(
        fragment_of(Subject::Command(command, None), 200),
        "tool run"
    );
}

#[test]
fn the_fragment_ends_at_an_appending_assignment() {
    let command = "NAME+=one git push origin";
    assert_eq!(fragment_of(Subject::Command(command, None), 200), "");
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
            fragment_of(Subject::Command(command, None), 200),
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
            fragment_of(Subject::Command(command, None), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn a_no_break_space_stays_inside_its_word() {
    for (command, expected) in [
        ("git push one\u{a0}two origin main", "git push"),
        ("git push origin\u{a0}main", "git"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command, None), 200),
            expected,
            "{command:?}"
        );
    }
}

#[test]
fn a_control_character_stays_inside_its_word() {
    for (command, expected) in [
        ("git push one\u{1}two origin main", "git push"),
        ("git push origin\u{b}main", "git"),
        ("git push one\rtwo origin main", "git push"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command, None), 200),
            expected,
            "{command:?}"
        );
    }
}

#[test]
fn settings_built_in_code_do_not_pass_the_ceiling() {
    let command = "word ".repeat(100);
    let fragment = fragment_of(Subject::Command(&command, None), 300);
    assert_eq!(fragment, "word ".repeat(40).trim_end());
    assert!(fragment.chars().count() <= 200);
}

#[test]
fn a_ceiling_of_zero_keeps_nothing() {
    assert_eq!(
        fragment_of(Subject::Command("git push origin main", None), 0),
        ""
    );
    assert_eq!(fragment_of(Subject::Edit("a/main.rs"), 0), "");
}

#[test]
fn a_hash_inside_a_word_does_not_start_a_comment() {
    for (command, expected) in [
        ("git push team#blue final", "git push"),
        ("git push team#blue", "git"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command, None), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn a_hash_after_a_separator_starts_a_comment() {
    for separator in [";", "&", "|", "(", ")", "&&"] {
        let command = format!("git status {separator}#note final");
        assert_eq!(
            fragment_of(Subject::Command(&command, None), 200),
            "git",
            "{command}"
        );
    }
}

#[test]
fn a_comment_after_a_no_break_space_is_not_the_dropped_word() {
    let command = "git push \u{a0}# note";
    for (dialect, expected) in [
        (Some(Dialect::Powershell), "git"),
        // Here `\u{a0}#` is an argument and `note` is the last word.
        (Some(Dialect::Posix), "git push"),
        (None, "git"),
    ] {
        let subject = Subject::Command(command, dialect);
        assert_eq!(fragment_of(subject, 200), expected, "{dialect:?}");
    }
}

#[test]
fn a_separator_inside_quotes_does_not_start_a_comment() {
    let command = "git push 'team;#blue' final";
    for dialect in [Some(Dialect::Posix), Some(Dialect::Powershell), None] {
        let subject = Subject::Command(command, dialect);
        assert_eq!(fragment_of(subject, 200), "git push", "{dialect:?}");
    }
}

#[test]
fn an_incomplete_script_keeps_at_most_the_first_word() {
    for (command, expected) in [
        ("git push origin 'main", "git"),
        ("git push origin $(main", "git"),
        ("./git push origin 'main", ""),
        ("git 'main", ""),
    ] {
        for dialect in [Some(Dialect::Posix), Some(Dialect::Powershell), None] {
            let subject = Subject::Command(command, dialect);
            assert_eq!(fragment_of(subject, 200), expected, "{command} {dialect:?}");
        }
    }
}

#[test]
fn the_fragment_ends_at_a_redirection_or_a_separator() {
    for (command, expected) in [
        ("git push >out origin main", "git push"),
        ("git push 2>&1 origin main", "git push"),
        ("git push;git pull origin", "git"),
        ("(git push origin main)", ""),
    ] {
        for dialect in [Some(Dialect::Posix), Some(Dialect::Powershell), None] {
            let subject = Subject::Command(command, dialect);
            assert_eq!(fragment_of(subject, 200), expected, "{command} {dialect:?}");
        }
    }
}

/// The words of a fragment are the first ones of the analyser, and stop before its last plain one.
#[test]
fn the_fragment_has_only_whole_words_of_the_analyser() {
    let plain = |word: &String| {
        word.contains(char::is_alphanumeric)
            && word
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    };
    let commands = [
        "git push origin main",
        "git push 'origin main' final",
        "git push \"origin main\" final",
        "git push 'team;#blue' final",
        "git push \"team #blue\" final",
        "git pu'sh' origin main",
        "git push ''# final",
        "git push origin\\ main final",
        "git push origin` main final",
        "git push \\\n origin main",
        "git push `\n origin main",
        "gi\\\nt push origin main",
        "git push # note",
        "git push\t# note",
        "git push#note final",
        "# note\ngit push origin",
        "git push <# note #> origin main",
        "git push <# note ; # more #>",
        "git push<# note #> origin",
        "git push;#note",
        "git push;git pull origin",
        "git push&&git pull origin",
        "git push|cat one two",
        "git push&cat one two",
        "(git push origin)",
        "{ git push origin; }",
        "git push\ngit pull origin",
        "git push\r\ngit pull origin",
        "git push >out origin main",
        "git push 2>&1 origin main",
        "git push $(cat one two) final",
        "git push ${one} final",
        "git push <<EOF\none two\nEOF\n",
        "git push --% one two",
        "git push . 'one' two",
        "git push \u{a0}# note",
        "git push\u{a0}origin main",
        "git push\u{2003}origin main",
        "git push\u{3000}# note",
        "git push\u{85}origin\u{2028}main",
        "\u{a0}git push origin",
        "git push 'origin main",
        "case one in two) git push ;; esac",
    ];
    for command in commands {
        let known = [Dialect::Posix, Dialect::Powershell].map(|dialect| {
            let script = parse(command, dialect, 3);
            let inner = |i| script.fed.iter().any(|fed| fed.contains(&i));
            let own = script.commands.iter().enumerate();
            let words: Vec<_> = own
                .filter(|(i, _)| !inner(*i))
                .flat_map(|(_, words)| words.clone())
                .collect();
            let last = words.iter().rposition(plain).unwrap_or(0);
            let fragment = fragment_of(Subject::Command(command, Some(dialect)), 200);
            let kept: Vec<_> = fragment.split_whitespace().collect();
            assert!(kept.len() <= last, "{command:?} {dialect:?}: {fragment}");
            assert_eq!(kept, words[..kept.len()], "{command:?} {dialect:?}");
            fragment
        });
        let unknown = fragment_of(Subject::Command(command, None), 200);
        let shorter = known.iter().min_by_key(|f| f.len());
        assert_eq!(Some(&unknown), shorter, "{command:?}");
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
fn a_window_before_the_first_time_has_no_start() {
    let events = [event(i64::MIN, Role::Worker, Rule::Publish, Mode::Deny)];
    let count = |now, days| summarize(&events, now, days).values().sum::<u64>();
    assert_eq!(count(i64::MIN, 7), 1);
    assert_eq!(count(i64::MIN + DAY - 1, 1), 1);
    // The window starts at the first time, which it leaves out.
    assert_eq!(count(i64::MIN + DAY, 1), 0);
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
