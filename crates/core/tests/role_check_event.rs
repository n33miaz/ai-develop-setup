use ads_core::memory_event::redact;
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
        ("  git   push \n", "git"),
        ("git \t push origin", ""),
        ("./commit-agente.sh", ""),
        ("gh pr merge 12", "gh pr merge"),
        ("cd x &&\ngit push\u{1b}[0m", "cd"),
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
}

#[test]
fn the_fragment_hides_known_secret_shapes() {
    let value = "synthetic0value1";
    for (command, expected) in [
        (format!("GH_TOKEN={value} git push origin main"), ""),
        (format!("tool --password {value} && git push"), "tool"),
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
    assert_eq!(fragment_of(Subject::Command(command), 200), "tool");
}

#[test]
fn the_fragment_ends_at_a_folder_after_a_change_of_folder() {
    let command = "cd /srv/data/one && git push origin main";
    assert_eq!(fragment_of(Subject::Command(command), 200), "");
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
fn the_fragment_drops_the_name_of_a_folder() {
    for (command, expected) in [
        ("git -C client-private push origin main", "git -C"),
        ("git --git-dir client-private push origin", "git --git-dir"),
        ("cd client-private ", "cd"),
        ("Set-Location client-private -PassThru now", "Set-Location"),
        ("pushd client-private && git push", "pushd"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn the_fragment_drops_a_folder_attached_to_its_option() {
    for (command, expected) in [
        ("git -Cclient-private push origin main", "git"),
        ("env -Cclient-private git push origin main", "env"),
        ("env -iCclient-private git push origin", "env"),
        ("env -iC client-private git push", "env -iC"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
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
fn the_word_before_a_separator_is_dropped() {
    for (command, expected) in [
        ("git push ;", "git"),
        ("git push &", "git"),
        ("git push;", "git"),
        ("git push;git pull origin", "git"),
        ("(git push origin main)", ""),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn the_word_before_a_comment_is_dropped() {
    for (command, expected) in [
        ("git push # one note", "git"),
        ("git push ;# one note", "git"),
        ("git push <# one note #>", "git"),
        ("git push \u{a0}# note", "git"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command:?}"
        );
    }
}

#[test]
fn a_word_cut_by_a_character_outside_ascii_is_dropped() {
    for (command, expected) in [
        ("git push one\u{a0}two origin main", "git push"),
        ("git push origin\u{a0}main", "git push"),
        ("git push ação now", "git push"),
        ("ação now", ""),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command:?}"
        );
    }
}

#[test]
fn a_word_cut_by_a_control_character_is_dropped() {
    for (command, expected) in [
        ("git push one\u{1}two origin main", "git push"),
        ("git push origin\u{b}main", "git push"),
        ("git push one\rtwo origin main", "git push"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command:?}"
        );
    }
}

#[test]
fn settings_built_in_code_do_not_pass_the_ceiling() {
    let command = "word ".repeat(100);
    let fragment = fragment_of(Subject::Command(&command), 300);
    assert_eq!(fragment, "word ".repeat(40).trim_end());
    assert!(fragment.chars().count() <= 200);
}

#[test]
fn a_ceiling_of_zero_keeps_nothing() {
    assert_eq!(fragment_of(Subject::Command("git push origin main"), 0), "");
    assert_eq!(fragment_of(Subject::Edit("a/main.rs"), 0), "");
}

#[test]
fn a_word_cut_by_a_hash_is_dropped() {
    for (command, expected) in [
        ("git push team#blue final", "git push"),
        ("git push team#blue", "git push"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn the_fragment_ends_at_a_quote_or_a_substitution() {
    for (command, expected) in [
        ("git push 'team;#blue' final", "git"),
        ("git push origin 'main", "git push"),
        ("git push origin $(main", "git push"),
        ("git pu'sh' origin main", "git"),
        ("git 'main", ""),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn the_fragment_ends_at_a_new_line() {
    for (command, expected) in [
        ("git push\ngit status", "git"),
        ("git push \rteam main", "git"),
        ("git push\r\ngit status", "git"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command:?}"
        );
    }
}

#[test]
fn the_fragment_ends_at_a_parenthesis() {
    let command = "case one in blue ) echo yes ;; esac";
    assert_eq!(fragment_of(Subject::Command(command), 200), "case one in");
}

#[test]
fn the_fragment_ends_at_a_redirection() {
    for (command, expected) in [
        ("git push >out origin main", "git"),
        ("git push 2>&1 origin main", "git push"),
    ] {
        assert_eq!(
            fragment_of(Subject::Command(command), 200),
            expected,
            "{command}"
        );
    }
}

#[test]
fn the_fragment_is_a_start_of_the_command_followed_by_a_word() {
    for command in [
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
        "git push \rteam main",
        "git push\ngit status",
        "case one in blue ) echo yes ;; esac",
        "  git   push  origin  main",
        "git checkout --",
        "tool --password synthetic0value1 now",
        "",
    ] {
        let text = redact(command);
        let words: Vec<_> = text.split(' ').filter(|word| !word.is_empty()).collect();
        let text = words.join(" ");
        for limit in [3, 8, 200] {
            let fragment = fragment_of(Subject::Command(command), limit);
            if fragment.is_empty() {
                continue;
            }
            let rest = text.strip_prefix(&fragment);
            let next = rest.and_then(|rest| rest.strip_prefix(' '));
            assert!(
                next.is_some_and(|next| !next.trim().is_empty()),
                "{command:?}: {fragment}"
            );
        }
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
