use ads_core::role_check::shell::{Dialect, Script, parse};

fn commands(input: &str, dialect: Dialect) -> Vec<Vec<String>> {
    parse(input, dialect, 3).commands
}

fn words(list: &[&[&str]]) -> Vec<Vec<String>> {
    list.iter()
        .map(|c| c.iter().map(|w| (*w).to_owned()).collect())
        .collect()
}

const POSIX: &[(&str, &[&[&str]])] = &[
    ("git push origin x", &[&["git", "push", "origin", "x"]]),
    (
        "a; b && c || d | e & f",
        &[&["a"], &["b"], &["c"], &["d"], &["e"], &["f"]],
    ),
    ("a\nb", &[&["a"], &["b"]]),
    ("a \\\n  b", &[&["a", "b"]]),
    ("(cd x && git push)", &[&["cd", "x"], &["git", "push"]]),
    ("echo 'git push'", &[&["echo", "git push"]]),
    (
        "echo \"gh pr merge\" done",
        &[&["echo", "gh pr merge", "done"]],
    ),
    ("echo a'b c'd", &[&["echo", "ab cd"]]),
    ("echo \"a \\\"b\\\" c\"", &[&["echo", "a \"b\" c"]]),
    ("echo $'it\\'s'", &[&["echo", "it's"]]),
    ("echo \\; git push", &[&["echo", ";", "git", "push"]]),
    ("# git push\ngit status", &[&["git", "status"]]),
    ("git status # git push", &[&["git", "status"]]),
    ("echo a#b", &[&["echo", "a#b"]]),
    ("echo $(git push)", &[&["git", "push"], &["echo", ""]]),
    (
        "echo \"x $(git push) y\"",
        &[&["git", "push"], &["echo", "x  y"]],
    ),
    ("echo `git push`", &[&["git", "push"], &["echo", ""]]),
    (
        "echo $(echo 'git push')",
        &[&["echo", "git push"], &["echo", ""]],
    ),
    ("echo $((1 + 2))", &[&["echo", ""]]),
    ("echo ${HOME:-x}", &[&["echo", ""]]),
    (
        "diff <(git push) b",
        &[&["git", "push"], &["diff", "", "b"]],
    ),
    (
        "git push 2>&1 | tail -n 5",
        &[&["git", "push"], &["tail", "-n", "5"]],
    ),
    (
        "echo x > out.txt; cat < in.txt",
        &[&["echo", "x"], &["cat"]],
    ),
    ("> push.log git status", &[&["git", "status"]]),
    ("cat <<< 'git push'", &[&["cat"]]),
];

const POWERSHELL: &[(&str, &[&[&str]])] = &[
    (
        "git push; Write-Host done",
        &[&["git", "push"], &["Write-Host", "done"]],
    ),
    (
        "& \"C:\\Git\\git.exe\" push",
        &[&["C:\\Git\\git.exe", "push"]],
    ),
    ("git push origin `\n  x", &[&["git", "push", "origin", "x"]]),
    (
        "Write-Host \"a `\"b`\" c\"",
        &[&["Write-Host", "a \"b\" c"]],
    ),
    (
        "Write-Host \"$(git push)\"",
        &[&["git", "push"], &["Write-Host", ""]],
    ),
    ("<# git push #> git status", &[&["git", "status"]]),
    (
        "$b = @'\ngit push\n'@\ngit status",
        &[&["$b", "=", "git push"], &["git", "status"]],
    ),
    (
        "$b = @\"\n$(git push)\n\"@",
        &[&["git", "push"], &["$b", "=", "$(git push)"]],
    ),
    ("git log 2>$null", &[&["git", "log"]]),
];

#[test]
fn posix_splits_into_commands_that_run() {
    for (input, expected) in POSIX {
        assert_eq!(
            commands(input, Dialect::Posix),
            words(expected),
            "{input:?}"
        );
    }
}

#[test]
fn powershell_splits_into_commands_that_run() {
    for (input, expected) in POWERSHELL {
        assert_eq!(
            commands(input, Dialect::Powershell),
            words(expected),
            "{input:?}"
        );
    }
}

#[test]
fn heredoc_bodies_are_data() {
    let quoted = parse(
        "cat <<'EOF' | git commit -F -\ngit push\n$(git push)\nEOF\ngit status",
        Dialect::Posix,
        3,
    );
    assert_eq!(
        quoted,
        Script {
            commands: words(&[&["cat"], &["git", "commit", "-F", "-"], &["git", "status"]]),
            bodies: vec![vec!["git push\n$(git push)\n".to_owned()], vec![], vec![]],
            literal: vec![vec![true], vec![true; 4], vec![true; 2]],
            input: vec![Some(true), None, None],
            writes: false,
            incomplete: false,
        }
    );
    let tabs = parse("cat <<-EOF\n\tgit push\n\tEOF\necho", Dialect::Posix, 3);
    assert_eq!(tabs.commands, words(&[&["cat"], &["echo"]]));
    assert_eq!(tabs.bodies, [vec!["git push\n".to_owned()], vec![]]);
}

#[test]
fn a_value_belongs_to_the_command_that_holds_it() {
    for (input, dialect, expected) in [
        ("> \"$f\"; a", Dialect::Posix, &[false][..]),
        ("a \"$f\"; b", Dialect::Posix, &[true, false]),
        (
            "case x in $p) a;; $q) b $r;; esac",
            Dialect::Posix,
            &[false, false, true, false],
        ),
        ("a '@user' \"@user\"", Dialect::Powershell, &[false]),
        ("a @user; b", Dialect::Powershell, &[true, false]),
    ] {
        let script = parse(input, dialect, 3);
        let values: Vec<bool> = (script.literal.iter().map(|w| w.contains(&false))).collect();
        assert_eq!(values, expected, "{input}");
    }
}

#[test]
fn a_word_is_literal_only_when_each_piece_is_on_the_list() {
    let posix = [
        "fix",
        "ação-1_a./:=+,@%",
        "'a $x `y` \\'",
        "'it'\\''s'",
        "\"a 'b' * ? ~ {c,d} \\n\"",
        "\"\\$x \\`y\\` \\\"z\\\" \\\\\"",
        "--file='a b'\"c\"",
        "''",
        "{",
        "!",
        "\"$(cat <<'EOF'\n$x\nEOF\n)\"",
        "\"$(cat <<-\"EOF\"\n\t$x\n\tEOF\n)\"",
    ];
    let posix_not = [
        "$x",
        "\"$x\"",
        "'a'$x",
        "'\\'$x",
        "'\\'\"$x\"",
        "\"\\\\$x\"",
        "\"`a`\"",
        "`a`",
        "a?",
        "a*",
        "[ab]",
        "~",
        "=ls",
        "a\\ b",
        "$'a'",
        "$\"a\"",
        "<(a)",
        "a@(b)",
        "x$(cat <<'EOF'\na\nEOF\n)",
        "$(cat <<'EOF'\na\nEOF\n)",
        "\"$(cat <<EOF\na\nEOF\n)\"",
        "\"$(cat <<'EOF'\na\nEOF\nb)\"",
        "\"$(cat <<'EOF'\na\nEOF\n)\"b",
    ];
    let powershell = [
        "fix",
        "C:\\a-1_./:=+",
        "=ok",
        "'a $x `y`'",
        "'it''s'",
        "\"a 'c' b\"",
        "'ab\\'",
        "'a b\\c'",
        "@'\n$x 'a'\n'@",
        "@\"\na 'b'\n\"@",
        "'a\tb\nc'",
        "'a --%'",
        "-ab",
        "--a.b:c",
        "-a'b.c:d'",
        "'-a.b'",
    ];
    let powershell_not = [
        "$x",
        "=$x",
        "\"$x\"",
        "\"a`tb\"",
        "a`tb",
        "a,b",
        "@a",
        "%a%",
        "a*",
        "'a'.Length",
        "(a)",
        "{a}",
        "@\"\n$x\n\"@",
        "@\"\na`tb\n\"@",
        "''",
        "\"\"",
        "'a\"b'",
        "'a b\\'",
        "'a\tb\\\\'",
        "\"a \"\"b\"\" 'c' \\\"",
        "@\"\na \"b\"\n\"@",
        "@'\na\nb\\\n'@",
        "'--%'",
        "\"--%a\"",
        "'a\0b'",
        "'a\u{7f}b'",
        "@'\na\u{b}b\n'@",
        "-a.b",
        "-a:b",
    ];
    for (rows, dialect, literal) in [
        (&posix[..], Dialect::Posix, true),
        (&posix_not[..], Dialect::Posix, false),
        (&powershell[..], Dialect::Powershell, true),
        (&powershell_not[..], Dialect::Powershell, false),
    ] {
        for word in rows {
            let script = parse(&format!("run {word}"), dialect, 3);
            let first = script
                .commands
                .iter()
                .position(|c| c[0] == "run")
                .expect(word);
            let found = !script.literal[first].contains(&false);
            assert_eq!(found, literal, "{dialect:?} {word}");
        }
    }
}

#[test]
fn unquoted_heredoc_runs_its_substitutions() {
    let script = parse(
        "cat <<EOF\ngit push\n$(gh pr merge 1)\n`git push`\nEOF",
        Dialect::Posix,
        3,
    );
    assert_eq!(
        script.commands,
        words(&[&["cat"], &["gh", "pr", "merge", "1"], &["git", "push"]])
    );
}

#[test]
fn substitutions_stop_at_the_depth() {
    let input = "echo $(echo $(echo $(git push)))";
    let deep = parse(input, Dialect::Posix, 3);
    assert!(deep.commands.contains(&words(&[&["git", "push"]])[0]));
    let shallow = parse(input, Dialect::Posix, 2);
    assert!(!shallow.commands.contains(&words(&[&["git", "push"]])[0]));
    assert!(parse("echo $(git push)", Dialect::Posix, 0).commands == words(&[&["echo", ""]]));
}

fn has(input: &str, dialect: Dialect, depth: u32, cmd: &[&str]) -> bool {
    parse(input, dialect, depth)
        .commands
        .contains(&words(&[cmd])[0])
}

#[test]
fn powershell_keeps_the_typographic_quote_that_was_written() {
    let single = ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];
    let double = ['"', '\u{201c}', '\u{201d}', '\u{201e}'];
    let check = |word: String, value: String| {
        let script = parse(&format!("run {word}; next"), Dialect::Powershell, 3);
        assert!(!script.incomplete, "{word}");
        let expected = words(&[&["run", &value], &["next"]]);
        assert_eq!(script.commands, expected, "{word}");
        assert_eq!(script.literal[0][1], !value.contains('"'), "{word}");
    };
    for (quotes, others) in [(&single[..], &double[..]), (&double[..], &single[..])] {
        for open in quotes {
            for close in quotes {
                check(format!("{open}a b{close}"), "a b".to_owned());
                // Of two that stand for one, the second is kept.
                check(format!("{open}a{open}{close}b{open}"), format!("a{close}b"));
                check(format!("@{open}\na{open}b\n{close}@"), format!("a{open}b"));
            }
            for other in others {
                check(format!("{open}a{other}b{open}"), format!("a{other}b"));
            }
        }
    }
    let body = "bash -c @'\necho l\u{2019}été\n'@";
    let value = "echo l\u{2019}été";
    assert_eq!(
        commands(body, Dialect::Powershell),
        words(&[&["bash", "-c", value]])
    );
    assert_eq!(
        commands("echo \u{2018}a b\u{2019}", Dialect::Posix),
        words(&[&["echo", "\u{2018}a", "b\u{2019}"]])
    );
}

#[test]
fn powershell_single_quotes_double_the_apostrophe() {
    assert_eq!(
        commands("Write-Output 'it''s'", Dialect::Powershell),
        words(&[&["Write-Output", "it's"]])
    );
    assert_eq!(
        commands("echo 'a''b'", Dialect::Posix),
        words(&[&["echo", "ab"]])
    );
}

#[test]
fn backtick_bodies_keep_backslashes_the_shell_keeps() {
    let printf = &["printf", ";", "git", "push"];
    for input in [
        "echo `printf \\; git push`",
        "echo \"`printf \\; git push`\"",
        "cat <<EOF\n`printf \\; git push`\nEOF",
    ] {
        assert!(has(input, Dialect::Posix, 3, printf), "{input:?}");
        assert!(
            !has(input, Dialect::Posix, 3, &["git", "push"]),
            "{input:?}"
        );
    }
}

#[test]
fn posix_double_quotes_escape_only_special_characters() {
    assert_eq!(
        commands("git \"\\push\"", Dialect::Posix),
        words(&[&["git", "\\push"]])
    );
    assert_eq!(
        commands("git \"pu\\\nsh\"", Dialect::Posix),
        words(&[&["git", "push"]])
    );
}

#[test]
fn arithmetic_expansion_runs_its_substitutions() {
    assert_eq!(
        commands("echo $(( $(printf 1) + 2 ))", Dialect::Posix),
        words(&[&["printf", "1"], &["echo", ""]])
    );
    assert!(has(
        "echo \"$(( $(git push) + 2 ))\"",
        Dialect::Posix,
        3,
        &["git", "push"]
    ));
}

#[test]
fn ansi_c_quotes_decode_escapes() {
    assert_eq!(
        commands("git $'\\x70ush'", Dialect::Posix),
        words(&[&["git", "push"]])
    );
    assert_eq!(
        commands("git $'\\160ush\\u0021'", Dialect::Posix),
        words(&[&["git", "push!"]])
    );
}

#[test]
fn nested_substitutions_keep_their_own_quote_context() {
    assert!(has(
        "echo $(echo \"$(printf \"x)\"; git push)\")",
        Dialect::Posix,
        3,
        &["git", "push"]
    ));
}

#[test]
fn parentheses_in_comments_do_not_close_substitutions() {
    assert!(has(
        "echo $(echo a # (\n) ; $(git push)",
        Dialect::Posix,
        1,
        &["git", "push"]
    ));
}

#[test]
fn process_substitution_can_be_a_redirection_target() {
    for input in ["> >(cat) git push", "< <(cat) git push"] {
        assert!(has(input, Dialect::Posix, 3, &["git", "push"]), "{input:?}");
    }
    assert_eq!(
        commands("diff <(git push) b", Dialect::Posix),
        words(&[&["git", "push"], &["diff", "", "b"]])
    );
}

#[test]
fn escaped_heredoc_delimiter_characters_stay_together() {
    let script = parse("cat <<E\\;OF\nbody\nE;OF\ngit push", Dialect::Posix, 3);
    assert_eq!(script.commands, words(&[&["cat"], &["git", "push"]]));
    assert_eq!(script.bodies, [vec!["body\n".to_owned()], vec![]]);
}

#[test]
fn escaped_powershell_substitutions_stay_literal() {
    assert_eq!(
        commands("$b = @\"\n`$(git push)\n\"@", Dialect::Powershell),
        words(&[&["$b", "=", "`$(git push)"]])
    );
}

#[test]
fn unterminated_input_never_panics() {
    let inputs = [
        "'git push",
        "\"$(git push",
        "cat <<EOF\ngit push",
        "`",
        "$(",
        "${",
        "<<",
        "\\",
        "@'",
        "@\"",
        "<#",
        "2>",
        "$'",
        "<(",
        "a\\",
    ];
    for input in inputs {
        for dialect in [Dialect::Posix, Dialect::Powershell] {
            let _ = parse(input, dialect, 3);
        }
    }
    assert_eq!(
        commands("echo 'git push", Dialect::Posix),
        words(&[&["echo", "git push"]])
    );
}

const GIT_PUSH: &[&str] = &["git", "push"];

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            for unit in ["$(( ", "$(\"", "$( ", "\"${x:-", "`"] {
                parse(&unit.repeat(3000), Dialect::Posix, 0);
                parse(&unit.repeat(3000), Dialect::Powershell, 0);
            }
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn posix_subshell_inside_substitution_is_not_arithmetic() {
    assert!(has("echo $((git push) )", Dialect::Posix, 3, GIT_PUSH));
    assert!(has(
        "echo $((git push); echo ok)",
        Dialect::Posix,
        3,
        GIT_PUSH
    ));
    assert!(!has("echo $((1 + 2))", Dialect::Posix, 3, &["1", "+", "2"]));
}

#[test]
fn close_paren_inside_a_substitution_does_not_end_it() {
    let posix = [
        "echo \"$(case x in x) git push ;; esac)\"",
        "echo \"$(echo ${x:-)}; git push)\"",
        "echo \"$(printf $'\\')'; git push)\"",
        "echo \"$(echo `echo \\\\)`; echo '`' ; git push)\"",
        "echo \"$(cat <<'EOF'\n)\nEOF\ngit push)\"",
    ];
    for input in posix {
        assert!(has(input, Dialect::Posix, 3, GIT_PUSH), "{input:?}");
    }
    let pwsh = [
        "Write-Output $( <# ) #> git push )",
        "Write-Output $(Write-Output ok # ) '\ngit push)",
        "Write-Output $(\n$x = @'\n')\n'@\ngit push\n)",
    ];
    for input in pwsh {
        assert!(has(input, Dialect::Powershell, 3, GIT_PUSH), "{input:?}");
    }
}

#[test]
fn parameter_expansion_in_double_quotes_nests_quotes() {
    for input in [
        "echo \"${x:-\" # \"}\"; git push",
        "echo \"${x:-\"'\"}\" ; git push",
    ] {
        assert!(has(input, Dialect::Posix, 3, GIT_PUSH), "{input:?}");
    }
}

#[test]
fn heredoc_delimiters_follow_shell_quoting() {
    for input in [
        "cat <<\"E\\\\OF\"\nbody\nE\\OF\ngit push",
        "cat <<$'EOF'\nbody\nEOF\ngit push",
    ] {
        assert!(has(input, Dialect::Posix, 3, GIT_PUSH), "{input:?}");
    }
    assert!(has(
        "$x=@'\n'\n'@\ngit push",
        Dialect::Powershell,
        3,
        GIT_PUSH
    ));
}

#[test]
fn command_splitting_gaps_are_closed() {
    assert!(has("git &>/dev/null push", Dialect::Posix, 3, GIT_PUSH));
    assert!(has("git `\r\npush", Dialect::Powershell, 3, GIT_PUSH));
    assert!(has("&{git push}", Dialect::Powershell, 3, GIT_PUSH));
    assert!(has(
        "Write-Output \u{201c}'\u{201d}; git push",
        Dialect::Powershell,
        3,
        GIT_PUSH
    ));
    assert!(has(
        "cmd /c echo --% '\ngit push",
        Dialect::Powershell,
        3,
        GIT_PUSH
    ));
}

#[test]
fn quoting_decodes_like_the_shell() {
    assert_eq!(
        commands("git $\"push\"", Dialect::Posix),
        words(&[GIT_PUSH])
    );
    assert_eq!(
        commands("git $'push\\0ignored'", Dialect::Posix),
        words(&[GIT_PUSH])
    );
    assert_eq!(
        commands("git \"p`u{75}sh\"", Dialect::Powershell),
        words(&[GIT_PUSH])
    );
    assert_eq!(
        commands("Write-Output \"a\"\"b\"", Dialect::Powershell),
        words(&[&["Write-Output", "a\"b"]])
    );
    assert_eq!(
        commands("git *>$null push", Dialect::Powershell),
        words(&[GIT_PUSH])
    );
}

const PUSH: &[&str] = &["git", "push"];

#[test]
fn case_arms_keep_their_subshells_and_boundaries() {
    for input in [
        "case x in x) (git push) ;; esac",
        "false && 'case' x in; (git push)",
        "echo \"$(case x\nin\nx) git push ;;\nesac)\"",
        "echo \"$(if true; then case x in x) git push ;; esac; fi)\"",
        "echo \"$(case x in (x) echo ok ;; esac)\"; git push",
        "echo \"$(case x in x) echo ok ;; esac >/dev/null)\"; git push",
        "{ case x in x) git push;; esac; }",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn nesting_limit_marks_the_script_incomplete() {
    let braces = format!(
        "echo {}a{}; git push",
        "\"${x:-".repeat(33),
        "}\"".repeat(33)
    );
    let posix = format!(
        "echo {}echo ok{}; git push",
        "$( ".repeat(36),
        " )".repeat(36)
    );
    let ps = format!(
        "Write-Output {}1{}; git push",
        "$(".repeat(36),
        ")".repeat(36)
    );
    assert!(parse(&braces, Dialect::Posix, 3).incomplete);
    assert!(parse(&posix, Dialect::Posix, 3).incomplete);
    assert!(parse(&ps, Dialect::Powershell, 3).incomplete);
    assert!(parse("echo $(echo $(git push))", Dialect::Posix, 1).incomplete);
    assert!(!parse("echo $(git push)", Dialect::Posix, 3).incomplete);
}

#[test]
fn braced_names_and_expansions_keep_their_boundaries() {
    for input in ["${'}; git push", "${\"}; git push"] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
    for input in [
        "echo ${x:-{}; git push",
        "echo \"${x:-\"$(case x in x) echo '\"' ;; esac)\"}\"; git push",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn powershell_stop_parsing_needs_an_unquoted_token_and_ends_at_and() {
    for input in [
        "Write-Output '--%' ; git push",
        "Write-Output \"--%\" ; git push",
        "cmd.exe /c echo --% a && git push",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
}

#[test]
fn powershell_word_and_statement_boundaries() {
    for input in [
        "Write-Output a<#; git push",
        "Write-Output ok\rgit push",
        "git\u{a0}push",
        "git\u{b}push",
        "git\u{c}push",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
    assert_eq!(
        commands("git p`u{75}sh", Dialect::Powershell),
        words(&[PUSH])
    );
}

#[test]
fn posix_line_continuations_hide_nothing() {
    for input in [
        "echo \"$\\\n(git push)\"",
        "cat <<EOF\n$\\\n(git push)\nEOF",
        "cat <<E\\\nOF\n$(git push)\nEOF",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
    for input in [
        "cat <<\"E\\\nOF\"\nbody\nEOF\ngit push",
        "cat <<\"\\$EOF\"\nbody\n$EOF\ngit push",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn ansi_c_octal_wraps_and_bad_escapes_stay_whole() {
    assert_eq!(
        commands("git $'push\\400ignored'", Dialect::Posix),
        words(&[PUSH])
    );
    assert_eq!(
        commands("echo $'\\uD800'", Dialect::Posix),
        words(&[&["echo", "\\uD800"]])
    );
}

#[test]
fn named_descriptors_and_quoted_numbers_follow_the_shell() {
    assert_eq!(
        commands("git {fd}>/dev/null push", Dialect::Posix),
        words(&[PUSH])
    );
    assert_eq!(
        commands("echo \"2\">out", Dialect::Posix),
        words(&[&["echo", "2"]])
    );
    assert_eq!(
        commands("git -C ${x}2>/dev/null push", Dialect::Posix),
        words(&[&["git", "-C", "2", "push"]])
    );
}

#[test]
fn many_sibling_substitutions_stay_fast() {
    let start = std::time::Instant::now();
    parse(&"$(a)".repeat(20_000), Dialect::Posix, 3);
    assert!(start.elapsed().as_secs() < 5);
}

fn reaches(input: &str, dialect: Dialect) -> bool {
    let script = parse(input, dialect, 3);
    script.incomplete || script.commands.contains(&words(&[PUSH])[0])
}

#[test]
fn case_tracking_follows_the_shell_grammar() {
    assert!(has(
        "Write-Output \"$(case x in 2>$null)\" ; git push",
        Dialect::Powershell,
        3,
        PUSH
    ));
    for input in [
        "echo \"$({ case x in x) git push ;; esac; })\"",
        "echo \"$(time -p case x in x) git push ;; esac)\"",
        "echo \"$(coproc case x in x) git push ;; esac)\"",
        "echo \"$(function f { case x in x) git push ;; esac; }; f)\"",
        "echo \"$(case z in x) case y in y) echo ok ;; esac ;; z) git push ;; esac)\"",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn arithmetic_detection_respects_quotes() {
    assert!(has(
        "echo \"$((echo '('); (git push))\"",
        Dialect::Posix,
        3,
        PUSH
    ));
    assert_eq!(
        commands("echo $(( (1+2) * 3 ))", Dialect::Posix),
        words(&[&["echo", ""]])
    );
}

#[test]
fn powershell_carriage_returns_end_lines_everywhere() {
    for input in [
        "# comment\rgit push",
        "$x = @'\nhello\r'@; git push",
        "$x = @'\rhello\r'@; git push",
        "$x = @'\u{a0}\n'\n'@; git push",
        "git `\rpush",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
    assert_eq!(
        commands("g`\rit push", Dialect::Powershell),
        words(&[&["g\rit", "push"]])
    );
}

#[test]
fn a_carriage_return_alone_leaves_a_powershell_script_incomplete() {
    for input in [
        "a\rb",
        "a\r",
        "a\r\r\nb",
        "# a\rb",
        "a 'b\rc'",
        "$x = @'\ra\r'@",
        "$x = @'\ra\nb\n'@",
        "$x = @\"\r\na\rb\r\n\"@",
    ] {
        assert!(parse(input, Dialect::Powershell, 3).incomplete, "{input:?}");
        let paired = input.replace("\r\n", "\n").replace('\r', "\n");
        for text in [paired.replace('\n', "\r\n"), paired] {
            assert!(!parse(&text, Dialect::Powershell, 3).incomplete, "{text:?}");
        }
    }
}

#[test]
fn powershell_comments_and_here_strings_start_at_token_boundaries() {
    for input in [
        "$x=<#'#>1; git push",
        "$x+=<#'#>1; git push",
        "$x=1#'\ngit push",
        "$x#'\ngit push",
        "Write-Host 'a'<#'#>; git push",
        "Write-Host 'a'#'\ngit push",
        "Write-Host 1,<#'#>2; git push",
        "Write-Host a@'\n'; git push",
        "Write-Host a#b; git push",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
}

#[test]
fn posix_line_continuations_split_no_operator() {
    for input in [
        "cat <<\\\n<'EOF'\ngit push",
        "cat <\\\n<'EOF'\n'\nEOF\ngit push",
        "cat <<\\\n-EOF\n\tEOF\ngit push",
        "echo \"$(case y in x) echo ok ;\\\n; y) git push ;; esac)\"",
        "echo ${x:-$\\\n(echo ok # '\n)}; git push",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn braced_expansions_close_after_quotes_and_backquotes() {
    for input in [
        "echo ${x:-$'\\''}; git push",
        "echo ${x:-`echo ok # '\n`}; git push",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
    assert!(reaches("echo \"${x:-'}\"; git push", Dialect::Posix));
    assert!(!parse("echo \"${x:-'a'}\"", Dialect::Posix, 3).incomplete);
}

#[test]
fn ansi_c_quote_ends_where_bash_ends_it() {
    for input in ["echo $'\\c\\\\'; git push", "echo $'\\c\\'x'; git push"] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
    assert_eq!(
        commands("echo $'\\c\\'x'", Dialect::Posix),
        words(&[&["echo", "\u{1c}'x"]])
    );
}

#[test]
fn nested_substitutions_within_depth_are_complete() {
    assert!(!parse("echo $(echo $(date))", Dialect::Posix, 3).incomplete);
    assert!(
        !parse(
            "Write-Output $(Write-Output $(Get-Date))",
            Dialect::Powershell,
            3
        )
        .incomplete
    );
}

#[test]
fn powershell_quoted_tokens_and_block_comments_end_words() {
    for (input, expected) in [
        ("&'git'push", &["git", "push"][..]),
        ("&\"git\"push", &["git", "push"]),
        ("&'git'\"push\"", &["git", "push"]),
        ("&'git'<#x#>push", &["git", "push"]),
        (
            "git \"-c\"<#x#>\"a.b=1\"<#x#>push",
            &["git", "-c", "a.b=1", "push"],
        ),
        ("show a'b'c", &["show", "abc"]),
        ("show 'a''b'", &["show", "a'b"]),
    ] {
        assert_eq!(
            commands(input, Dialect::Powershell),
            words(&[expected]),
            "{input:?}"
        );
    }
}

#[test]
fn powershell_angle_brackets_inside_a_word_are_text() {
    assert_eq!(
        commands("git -c a.b=x< push", Dialect::Powershell),
        words(&[&["git", "-c", "a.b=x<", "push"]])
    );
    assert_eq!(
        commands("git -c a.b=x> push", Dialect::Powershell),
        words(&[&["git", "-c", "a.b=x>", "push"]])
    );
    assert_eq!(
        commands("show 'a'>f 2>g x", Dialect::Powershell),
        words(&[&["show", "a", "x"]])
    );
}

#[test]
fn powershell_ambiguous_comments_and_here_strings_fail_closed() {
    for input in [
        "[string]@'\n'\n'@; git push",
        "[string]@\"\n\"\n\"@; git push",
        "'a'+@'\n'\n'@; git push",
        "Write-Output $x.a#'\ngit push",
        "Write-Output $x.a<#'#>; git push",
        "Write-Output $x[0]#'\ngit push",
        "Write-Output $x.a<#$(#>; git push",
    ] {
        assert!(reaches(input, Dialect::Powershell), "{input:?}");
    }
    assert!(!parse("Write-Host http://x/#a", Dialect::Powershell, 3).incomplete);
}

#[test]
fn posix_carriage_returns_follow_both_shell_readings() {
    assert!(reaches("echo a\r#'\necho '\ngit push", Dialect::Posix));
    assert!(reaches(
        "cat <<'EOF'\nEOF\r\necho '\nEOF\ngit push",
        Dialect::Posix
    ));
    assert!(reaches("echo \r#'\necho '\ngit push", Dialect::Posix));
    assert_eq!(
        commands("git push\r\necho ok\r\n", Dialect::Posix),
        words(&[PUSH, &["echo", "ok"]])
    );
    let crlf = parse(
        "cat <<EOF\r\nbody\r\nEOF\r\ngit push\r\n",
        Dialect::Posix,
        3,
    );
    assert!(!crlf.incomplete);
    assert!(crlf.commands.contains(&words(&[PUSH])[0]));
}

#[test]
fn posix_line_continuations_reach_heredocs_and_backquotes() {
    for input in [
        "cat <<\\\n EOF\n\necho '\nEOF\ngit push",
        "cat <<$\\\n'EOF'\n$EOF\necho '\nEOF\ngit push",
        "cat <<$\\\n\"EOF\"\n$EOF\necho '\nEOF\ngit push",
        "echo `echo $'\\\\\\\n'' ; git push`",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn case_patterns_after_a_paren_and_more_prefixes() {
    for input in [
        "echo \"$(case esac in (esac) git push ;; esac)\"",
        "echo \"$(case x in (esac|x) git push ;; esac)\"",
        "echo \"$(coproc foo { case x in x) git push ;; esac; }; cat <&${foo[0]})\"",
        "echo \"$(time -- case x in x) git push ;; esac)\"",
        "echo \"$(time -p -- case x in x) git push ;; esac)\"",
        "echo \"$(function f case x in x) git push ;; esac; f)\"",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
}

#[test]
fn backquotes_in_heredocs_and_arithmetic_follow_both_shells() {
    for input in [
        "echo \"$(( `echo \\\"'\\\"; git push; echo 1` ))\"",
        "cat <<EOF\n`echo \\\"'\\\"; git push`\nEOF",
    ] {
        assert!(reaches(input, Dialect::Posix), "{input:?}");
    }
}

fn fast(input: &str, dialect: Dialect) -> bool {
    let start = std::time::Instant::now();
    parse(input, dialect, 3);
    start.elapsed().as_secs() < 5
}

#[test]
fn posix_shift_operators_open_no_heredoc() {
    for input in [
        "(( 1 << 2 ))\ngit push",
        "(( x <<= 2 ))\ngit push",
        "(\\\n( 1 <\\\n< 2 ))\ngit push",
        "if (( 1 << 2 )); then\ngit push\nfi",
        "for (( i=0; i < (1 << 1); i++ ))\ndo\ngit push\ndone",
        "case x in x) (( 1 << 2 )) ;; esac\ngit push",
        "echo $(( 1 << 2\n))\ngit push",
        "echo \"$(( 1 << 2\n))\"\ngit push",
        "echo \"$(echo $(( 1 << 2\n)) ; git push)\"",
        "echo ${x:-$(( 1 << 2\n))}\ngit push",
        "echo \"${x:-\"$(( 1 << 2\n))\"}\"\ngit push",
        "echo \"$(( a[1 << 2\n] ))\"\ngit push",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
    }
    for input in [
        "(( 1 << \"2\" ))\necho $(git push)",
        "(( 1 <(1 << 2\n) ))\ngit push",
        "echo \"$[ 1 << 2\n]\"\ngit push",
        "echo \"${x:-$[ 1 << 2\n]}\"\ngit push",
        "a[1<<2]=3\ngit push",
        "a[1 << 2]=3\ngit push",
        "a[1|2<<3]=x\ngit push",
        "a[(1+2)<<3]=x\ngit push",
        "a[b[0] << 2]=x\ngit push",
        "x=([ 1<<2 ]=a)\ngit push",
        "x=([(1+2)<<3]=a)\ngit push",
    ] {
        assert!(reaches(input, Dialect::Posix), "{input:?}");
    }
    let shift = parse("echo $(( 1 << 2 ))\ngit push", Dialect::Posix, 3);
    assert!(!shift.incomplete);
    assert_eq!(shift.commands, words(&[&["echo", ""], PUSH]));
}

#[test]
fn posix_arithmetic_text_is_not_shell_syntax() {
    for input in [
        "(( 1 # 2 )); git push",
        "(( '$(git push)' ))",
        "(( $'\\x24(git push)' ))",
        "echo $(( $'\\x24(git push)' ))",
        "a['$(git push)']=1",
        "declare -A a; a[1 # 2]=3; git push",
        "declare -A a; a=([1 # 2]=x); git push",
        "declare -A a; echo \"$(a[)]=3)\" ; git push # \"",
        "echo \"$( (( case x in )) )\" ; git push # \"",
        "echo \"$(case x in x) for ((;;)); do break; done;; esac)\" ; git push # \"",
        "echo \"$(case x in x) (( esac )) ;; y) echo ;; esac)\" ; git push # \"",
        "echo $((cat <<E\nhi\nE\n); git push)",
        "((cat <<E\nhi\nE\n) ; git push)",
        "echo \"$((echo a); case x in x) echo \" ; git push",
        "echo $((echo a); echo b # )\ngit push\n)",
    ] {
        assert!(reaches(input, Dialect::Posix), "{input:?}");
    }
    for input in [
        "(( x > 2 )) && git push",
        "for ((i=0; i<3; i++))\ndo\ngit push\ndone",
        "echo $(( 16#ff )); git push",
        "((echo a); git push)",
        "((awk '{print $1}' f) | cat); git push",
        "echo $((awk '{print $1}' f) | cat); git push",
        "x=(a b # note\n); git push",
        "[[ $x =~ ^(a|b)$ ]] && git push",
        "a[0]=1; cat <<E\nbody\nE\ngit push",
    ] {
        assert!(has(input, Dialect::Posix, 3, PUSH), "{input:?}");
        assert!(!parse(input, Dialect::Posix, 3).incomplete, "{input:?}");
    }
}

#[test]
fn powershell_block_comments_after_an_expression_hide_nothing() {
    for input in [
        "Write-Host $x.a<# # #>; git push",
        "Write-Host $x.a<# #>; git push",
        "Write-Host $x.a<# --% #>; git push",
        "Write-Host $(Write-Host $x.a<# ) #>; git push)",
        "Write-Host $x[0]<# # #>; git push",
        "Write-Host $(1)<# # #>; git push",
        "Write-Host @'\nhi\n'@<# # #>; git push",
        "[void]1<# # #>; git push",
        "Write-Host $x.a# <#\ngit push\n#>",
        "Write-Host $x.a# `\ngit push",
    ] {
        assert!(reaches(input, Dialect::Powershell), "{input:?}");
    }
}

#[test]
fn powershell_hash_inside_an_argument_is_text() {
    for input in [
        "Write-Host a'b'#c; git push",
        "Write-Host a\"b\"#c; git push",
        "Write-Host a','#c; git push",
        "$x = Write-Output 1#c; git push",
        "$x = Write-Output 1<#c; git push #>",
        "$y = git = 1#c; git push",
        "$a=b=1#c; git push",
        "$a=`1#c; git push",
        "Write-Host $x.a()1#c; git push",
        "Write-Host (1) 1#c; git push",
        "Write-Host @{} 1#c; git push",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
    for input in ["$x = 1#c; git push", "$x=$a#c; git push"] {
        assert!(!has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
}

#[test]
fn powershell_stop_parsing_starts_at_any_delimiter() {
    for delimiter in [";", "(", ")", "{", "}", ",", "&", " "] {
        let input = format!("cmd /c echo --%{delimiter}'\ngit push");
        let script = parse(&input, Dialect::Powershell, 3);
        let raw = format!("{}'", delimiter.trim());
        assert_eq!(
            script.commands,
            words(&[&["cmd", "/c", "echo", "--%", &raw], PUSH]),
            "{input:?}"
        );
        assert!(!script.incomplete, "{input:?}");
    }
    for input in [
        "cmd /c echo --%&& git push",
        "cmd /c echo --%|git push",
        "cmd /c echo `\n--% '\ngit push",
        "` git push",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
}

#[test]
fn powershell_decrement_and_modulo_are_not_stop_parsing() {
    for input in [
        "$x --% 3; git push",
        "$x --%(3); git push",
        "$x[(0)] --% 3; git push",
        "$x.\na --% 3; git push",
        "return $x --% 3; git push",
        "\"a\" + $x --% 3; git push",
        "@{a = $x --% 3; b = (git push)}",
    ] {
        assert!(reaches(input, Dialect::Powershell), "{input:?}");
    }
    for input in [
        "Write-Host $x.a--%;'\ngit push",
        "Write-Host $x['a']--% '\ngit push",
        "Write-Host $x.a--% # | git push",
        "Write-Host a#b $x.a--% # | git push",
        "Write-Host ${x}--%;'\n'\ngit push #'",
    ] {
        assert!(reaches(input, Dialect::Powershell), "{input:?}");
    }
    let acl = parse(
        "icacls C:\\x --% /grant Users:(OI)F",
        Dialect::Powershell,
        3,
    );
    assert!(!acl.incomplete);
}

#[test]
fn powershell_dot_invokes_like_the_call_operator() {
    for input in [
        ".'git'push",
        ".\"git\"push",
        ".'git' push",
        ". 'git'push",
        ". git push",
        "Get-Date;.'git'push",
        "if ($x) {.'git'push}",
        "$y=.'git'push",
        "$y = .'git'push",
        "${y}=.'git'push",
        "$y['a']=.'git'push",
        "[string] $y=. git push",
        "return .'git'push",
        "foreach ($i in . git push) {}",
    ] {
        assert!(has(input, Dialect::Powershell, 3, PUSH), "{input:?}");
    }
    for (input, expected) in [
        ("git -C .'push'", &["git", "-C", ".", "push"][..]),
        ("git -C . push", &["git", "-C", ".", "push"]),
        ("git -C ..'a' push", &["git", "-C", "..a", "push"]),
        ("git add .", &["git", "add", "."]),
        (".\\git push", &[".\\git", "push"]),
        ("show a=.'b'c", &["show", "a=.bc"]),
    ] {
        assert_eq!(
            commands(input, Dialect::Powershell),
            words(&[expected]),
            "{input:?}"
        );
    }
}

#[test]
fn bash_array_elements_name_descriptors() {
    for input in [
        "{a[0]}>/dev/null git push",
        "git {a[0]}>/dev/null push",
        "git {m[k]}</dev/null push",
        "git {a[b[0]]}>/dev/null push",
    ] {
        assert_eq!(commands(input, Dialect::Posix), words(&[PUSH]), "{input:?}");
    }
    assert!(has(
        "echo \"$(case x in x) echo ok ;; esac {a[0]}>/dev/null ; echo hi)\" ; git push # \"",
        Dialect::Posix,
        3,
        PUSH
    ));
    for input in [
        "git {a[${x:-0}]}>/dev/null push",
        "git {a[\"0\"]}>/dev/null push",
    ] {
        assert!(reaches(input, Dialect::Posix), "{input:?}");
    }
    for name in ["{a[0][1]}", "{a[0]]}"] {
        assert_eq!(
            commands(&format!("git -C {name}>/dev/null push"), Dialect::Posix),
            words(&[&["git", "-C", name, "push"]])
        );
    }
}

#[test]
fn repeated_mid_word_characters_stay_fast() {
    for unit in ["a<#", "a#", "1+a#", "a--% "] {
        assert!(fast(&unit.repeat(20_000), Dialect::Powershell), "{unit:?}");
    }
    assert!(fast(&"\r".repeat(60_000), Dialect::Posix));
}

#[test]
fn every_separator_after_esac_starts_a_command() {
    for case in [
        "case x in x) ;; esac",
        "case x in esac",
        "case x in x) : ;; esac",
    ] {
        for separator in ["|", "|&", "||", "&&", "&", ";", "\n", ">f |", " 2>&1 |"] {
            for space in ["", " "] {
                let line = format!("{case}{space}{separator} git push");
                for input in [line.clone(), format!("echo \"$({line})\"")] {
                    let script = parse(&input, Dialect::Posix, 3);
                    assert!(script.commands.contains(&words(&[PUSH])[0]), "{input:?}");
                    assert!(!script.incomplete, "{input:?}");
                }
            }
        }
    }
}

#[test]
fn reserved_words_after_esac_start_a_command() {
    assert_eq!(
        commands("if case x in x) ;; esac then git push; fi", Dialect::Posix),
        words(&[
            &["if", "case", "x", "in"],
            &["esac"],
            &["then", "git", "push"],
            &["fi"]
        ])
    );
    assert!(has(
        "echo \"$(if case x in x) ;; esac then case y in y) git push ;; esac; fi)\"",
        Dialect::Posix,
        3,
        PUSH
    ));
    assert_eq!(
        commands("case x in (esac | x) git push ;; esac", Dialect::Posix),
        words(&[&["case", "x", "in"], PUSH, &["esac"]])
    );
}

#[test]
fn continued_heredoc_lines_are_joined_before_the_delimiter() {
    for input in [
        "cat <<EOF\nE\\\nOF\ngit push",
        "cat <<EOF\n\\\nEOF\ngit push",
        "cat <<EOF\nE\\\n\\\nOF\ngit push",
        "cat <<-EOF\n\tE\\\nOF\ngit push",
        "cat <<-EOF\n\\\n\tEOF\ngit push",
        "echo \"$(cat <<EOF\nE\\\nOF\ngit push)\"",
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert!(script.commands.contains(&words(&[PUSH])[0]), "{input:?}");
        // dash does not join here, so it still reads a body.
        assert!(script.incomplete, "{input:?}");
    }
    for (input, body) in [
        ("cat <<EOF\nfoo\\\nEOF\ngit push\nEOF", "fooEOF\ngit push\n"),
        (
            "cat <<-EOF\n\tE\\\n\tOF\ngit push\nEOF",
            "E\tOF\ngit push\n",
        ),
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert_eq!(script.commands, words(&[&["cat"]]), "{input:?}");
        assert_eq!(script.bodies, [[body]], "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
}

#[test]
fn heredoc_backslashes_that_continue_no_line_keep_the_delimiter() {
    for input in [
        "cat <<EOF\nfoo\\\\\nEOF\ngit push",
        "cat <<'EOF'\nfoo\\\nEOF\ngit push",
        "cat <<EOF\n$(date \\\n -u)\nEOF\ngit push",
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert!(script.commands.contains(&words(&[PUSH])[0]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
}

#[test]
fn heredoc_continuations_that_shells_read_differently_fail_closed() {
    for input in [
        "cat <<EOF\n$(# a \\\n)\ngit push\n)\nEOF",
        "cat <<EOF\n$(# a \\\ngit push\n)\nEOF",
        "cat <<EOF\nfoo\\\r\nEOF\ngit push",
        "cat <<EOF\nE\\\r\nOF\ngit push",
    ] {
        assert!(parse(input, Dialect::Posix, 3).incomplete, "{input:?}");
    }
}

#[test]
fn powershell_redirection_targets_and_lone_dollars_open_no_comment() {
    for input in [
        "2>$null#;git push",
        ">$null1#;git push",
        "> $null#;git push",
        ">1#;git push",
        "$#;git push",
        "$x=$#;git push",
        "$.#;git push",
        "$>#;git push",
        "$@#;git push",
        "$1>1#;git push",
        "$x==#;git push",
        "$x = =#;git push",
        "$x=%#;git push",
        "$x = *#;git push",
        "=.'b'#;git push",
        ">$null $x#;git push",
        ">'b'$x#;git push",
        ".$x#;git push",
        "& $x#;git push",
        ".$x<#\ngit push",
        ">$null<#\ngit push",
        "$<#\ngit push",
        ">$null@'\n;git push\n'@",
    ] {
        assert!(reaches(input, Dialect::Powershell), "{input:?}");
    }
    for input in ["$x#;git push", "> $null #;git push", "2>$null;#;git push"] {
        let script = parse(input, Dialect::Powershell, 3);
        assert!(!script.commands.contains(&words(&[PUSH])[0]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
}

#[test]
fn powershell_words_that_only_look_like_redirections_or_assignments_open_no_comment() {
    for input in [
        "echo 7>#;git push",
        "echo 0>#;git push",
        "echo 12>#;git push",
        "echo 1`2>#;git push",
        "`2>#;git push",
        "&12>#;git push",
        "&12><#\ngit push",
        "&${x}*>#;git push",
        "$x=+=#;git push",
        "$x=-=#;git push",
        "$x = -=#;git push",
        "=[0]=.'b'\"b\"<#\ngit push",
        "1`$x = 0#;git push",
        "$x`a = 0#;git push",
        "7@$x = $y<#\ngit push",
    ] {
        assert!(reaches(input, Dialect::Powershell), "{input:?}");
    }
    for input in [
        "echo 2>f #;git push",
        "$x=$y=1#;git push",
        "$x.a[0] = 1#;git push",
        "$x+=$y-=1#;git push",
    ] {
        let script = parse(input, Dialect::Powershell, 3);
        assert!(!script.commands.contains(&words(&[PUSH])[0]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
    assert_eq!(
        commands("git 1>a push 6>$null *>b", Dialect::Powershell),
        words(&[PUSH])
    );
}

/// Forms whose text the lexer does not turn into a command: some shell runs `git push` in each.
const UNSPLIT_POSIX: &[&str] = &[
    // Only bash 5.3 and later run the first two.
    "echo ${ git push; }",
    "echo ${| git push; }",
    "cat <<EOF\n${ git push; }\nEOF",
    "${x:-git push}",
    "${x:-\"git\" push}",
    "${x:-${y:-git push}}",
    "echo ${x:-\"`git push`\"}",
    "echo ${x[$(git push)]}",
    "echo ${x:-$(git push)}",
    "echo \"${x:-\"$(git push)\"}\"",
    "echo \"$(cat <<EOF\nbody\nEOF)\"\ngit push",
    "echo \"$(cat <<EOF\nbody\nEOF)\"\ngit push\necho \"$(cat <<EOF\nEOF\n)\"",
    "echo \"$(cat <<EOF)\"\ngit push\nEOF",
    "cat <<$(x y)\nbody\n$(x y)\ngit push",
    "cat <<$(x y)\nbody\n$(x y)\ngit push\n$",
    "cat <<${x y}\nbody\n${x y}\ngit push\n${x",
    "cat <<`x y`\nbody\n`x y`\ngit push\n`x",
    "cat <<a<(x y)\nbody\na<(x y)\ngit push\na",
    "true &>/dev/null git push",
    "<&-git push",
    "{git,push}",
    "{git,\"push\"}",
    "{{x}git,push}; {git,push}",
    "g{i..i}t push",
    "echo $$'\\'; git push #'",
    "echo \"$${\"; git push; echo \"}\"",
    "echo $'\\'; git push #'",
    // A process substitution is part of its word.
    "echo <(:)#; git push",
    "echo >(:)#; git push",
    "echo a<(:)#; git push",
    "x=(<(:)#); git push",
    "2<(:)#; git push",
    "cat < <(:)#; git push",
    "cat <<< <(:)#; git push",
    "echo a >>>(:)#; git push",
    "echo a <>>(:)#; git push",
    "echo $(case <(:) in *) git push;; esac)",
    "case x in <(:)#) ;; x) git push;; esac",
    // bash finds the `-` that closes a descriptor after blanks too.
    ">& -git push",
    "<& -git push",
    "2>&\t-git push",
    ">&\\\n-git push",
    ">& \\\n -git push",
    // A pattern or a regular expression is text.
    "[[ x == @(#) ]]; git push",
    "[[ x =~ (#) ]]; git push",
    "[[ x == !(#) ]] && git push",
    "[[ x =~ (a\n#) ]]; git push",
    "[[ x =~ (<<a) ]]\ngit push\na",
    "[[ x =~ a|#b ]]; git push",
    "[[ x =~ a|(#) ]]; git push",
    "[[ x =~ a|]]|(#) ]]; git push",
    "[[ x =~ (a)]]|(#) ]]; git push",
    "[[ x =~ ]]|(#) ]]; git push",
    "[[ a && (a =~ (#)|a) ]] && git push",
    "shopt -s extglob\necho @(#); git push",
    "shopt -s extglob\necho a*(b|#); git push",
    "shopt -s extglob\n!(#); git push",
    "shopt -s extglob\nx=(@(#)); git push",
    "shopt -s extglob\ncase x in @(x|#)) git push;; esac",
    "shopt -s extglob\ncase x in @(x|<<a))\ngit push;; esac\na",
    "echo \"$(case z in x) [[ y =~ (esac) ]]; echo a;; y) echo ;; z) git push;; esac)\"",
    "echo \"$(case z in x) [[ y =~ a|esac ]]; echo a;; y) echo ;; z) git push;; esac)\"",
    "echo \"$(case z in z) [[ y =~ (;;) ]];; esac)\"; git push; echo \")\"",
    // The word goes on after the `)` of a pattern or an array.
    "shopt -s extglob\necho @(a)#; git push",
    "shopt -s extglob\necho \"$(case z in x) echo @(a)esac;; y) echo ;; z) git push;; esac)\"",
    "x=(a)#; git push",
    "a[1]=(b)\\\n#; git push",
    "echo \"$(case z in x) x=(a)esac;; y) echo ;; z) git push;; esac)\"",
    "!(:)# it's\ngit push #'",
    "echo \"$(if !(false)then case z in a) echo ;; z) git push;; esac; fi)\"",
    // A newline inside one word or one test does not start the heredoc.
    "cat <<E; [[ x != @(a\n) ]] && git push\nE\n",
    "cat <<E; (( 1\n)); git push\nE\n",
    "cat <<E; a[1\n]=1; git push\nE\n",
    "shopt -s extglob\ncat <<E; case x in @(x|a\n)) git push;; esac\nE\n",
    // Subscripts and offsets are arithmetic, which runs what single quotes hold.
    "a=(1 2); echo ${a['$(git push)']}",
    "a=(1 2); echo ${#a['$(git push)']}",
    "echo ${!a['$(git push)']}",
    "echo ${a['`git push`']}",
    "echo ${a[$'\\x24(git push)']}",
    "echo ${a[${y:-'$(git push)'}]}",
    "x=abc; echo ${x:'$(git push)'}",
    "x=abc; echo ${x:$'$(git push)'}",
    "x=abc; echo ${x:0:'$(git push)'}",
    "x=abc; echo ${x\\\n:\\\n'$(git push)'}",
    "x=abc; echo ${x:${y:-'$(git push)'}}",
    "set a b; echo ${1:'$(git push)'} ${@:'$(git push)'}",
    "echo ${#:'$(git push)'}",
    "echo ${$:'$(git push)'}",
    "(( ${y:-'$(git push)'} ))",
    "a[${y:-'$(git push)'}]=1",
    "x=([\"\\$(git push)\"]=1)",
    "x=([\"\\`git push\\`\"]=1)",
    // `case` is an ordinary word after a redirection, an array, a pattern group or a test.
    ">f case a in; (git push)",
    ">f case a in || (git push)",
    ">f case a in | (git push)",
    ">f case a in x | git push",
    ">f case a in\n(git push)\n:\nesac",
    "2>&1 case a in; (git push)",
    "&>f case a in; (git push)",
    "<<<b case a in; (git push)",
    "<<E case a in; (git push)\nb\nE",
    "{ >f case a in; (git push); }",
    "x=(a) case b in; (git push)",
    "shopt -s extglob\necho @(a) case b in; (git push)",
    "[[ x ]] case a in; (git push)",
    "echo [[ a ]] case a in; (git push)",
    "if [[ x ]] then case a in; (git push); then :; fi",
    // Only bash reserves the words before these.
    "time case a in; (git push)",
    "time -x case a in; (git push)",
    "coproc case a in; (git push)",
    "function f case a in; (git push)",
    // The same places make `esac` an ordinary word.
    "echo \"$(case x in z) >f esac;; x) git push;; esac)\"",
    "echo \"$(case x in z) y=(esac);; x) git push;; esac)\"",
    "echo \"$(case x in z) y=(a) esac;; x) git push;; esac)\"",
    "shopt -s extglob\necho \"$(case x in z) echo @(a) esac;; x) git push;; esac)\"",
    "echo \"$(case x in z) [[ a ]] esac;; x) git push;; esac)\"",
    // A `case` that is not seen lets the `)` of its arm end the substitution.
    "echo \"$(if { :; } then case a in a) git push;; esac; fi)\"",
    "echo \"$(if if :; then :; fi then case a in a) git push;; esac; fi)\"",
    "echo \"$(if case a in a) if :; then :; fi esac then case b in b) git push;; esac; fi)\"",
    "echo \"$(set a; for x do case a in a) git push;; esac; done)\"",
    "shopt -s extglob\necho \"$(case @(a|b) in @*) git push;; esac)\"",
    "shopt -s extglob\necho \"$(case a@(b)c in a*) git push;; esac)\"",
    // dash takes `-#` as the target and still expands the rest of the command.
    "echo a >&-# `git push`",
    "echo a >&-# $(git push)",
    "echo a <&-# $(git push)",
    "echo a >& -# $(git push)",
    "echo a >&-\\\n# $(git push)",
];

const UNSPLIT_POWERSHELL: &[&str] = &[
    "git status --'%' '| git push #'",
    "git status '--%' -x '| git push #'",
    ">&git push",
    "Write-Output a >&git push",
    "git status --% \"a | b\" | git push\n# \"",
    "git status --% \"a && b\" | git push\n# \"",
    "git status --% \"a\"\" | b\" | git push\n# \"",
    "git status --% \u{201c}a | b\u{201d} | git push\n# \"",
];

#[test]
fn text_the_lexer_skips_is_split_or_reported() {
    let rows = UNSPLIT_POSIX
        .iter()
        .map(|input| (*input, Dialect::Posix))
        .chain(
            UNSPLIT_POWERSHELL
                .iter()
                .map(|input| (*input, Dialect::Powershell)),
        );
    let hidden: Vec<_> = rows
        .filter(|(input, dialect)| !reaches(input, *dialect))
        .collect();
    assert!(hidden.is_empty(), "{hidden:#?}");
}

#[test]
fn unterminated_text_is_reported() {
    let posix = [
        "echo 'a",
        "echo \"a",
        "echo $'a",
        "echo `a",
        "echo $(a",
        "echo ${a",
        "echo \"${a",
        "echo $((1",
        "cat <<EOF",
        "cat <<EOF\nbody",
        "cat <<\"EOF\nbody",
        "(echo a",
        "x=(a",
        "[[ a",
        "[[ x =~ (a ]]",
        "echo \"$(echo [[ a)\"",
    ];
    let powershell = [
        "echo 'a",
        "echo \"a",
        "echo $(a",
        "echo ${a",
        "echo <# a",
        "$x = @'\na",
        "$x = @\"\na",
        "(Get-Date",
    ];
    let silent: Vec<_> = posix
        .iter()
        .map(|input| (*input, Dialect::Posix))
        .chain(powershell.iter().map(|input| (*input, Dialect::Powershell)))
        .filter(|(input, dialect)| !parse(input, *dialect, 3).incomplete)
        .collect();
    assert!(silent.is_empty(), "{silent:#?}");
}

#[test]
fn a_here_string_is_a_body_in_posix_and_a_word_in_powershell() {
    let posix = parse("bash <<< 'git push'", Dialect::Posix, 3);
    assert!(!posix.incomplete);
    assert_eq!(posix.bodies, [["git push"]]);
    for input in [
        "$x = @'\ngit push\n'@",
        "$x = @\"\ngit push\n\"@",
        "$x = @' \r\ngit push\r\n'@",
    ] {
        let script = parse(input, Dialect::Powershell, 3);
        assert!(!script.incomplete, "{input:?}");
        assert_eq!(script.commands, words(&[&["$x", "=", "git push"]]));
        assert_eq!(script.bodies, [[""; 0]], "{input:?}");
    }
}

#[test]
fn a_body_is_kept_with_its_command() {
    for (input, bodies) in [
        (
            "a <<'A' $(b <<< x); c <<'C' <<< y\n1\nA\n2\nC\nd",
            &[&["x"][..], &["1\n"], &["y", "2\n"], &[]][..],
        ),
        (
            "a <<'A'; b <<'B'; c <<'C'\n1\nA\n2\nB\n3\nC",
            &[&["1\n"], &["2\n"], &["3\n"]],
        ),
        ("a <<'A' <<'B'; b\n1\nA\n2\nB", &[&["1\n", "2\n"], &[]]),
        // The input of a group has no command of its own.
        ("(a) <<< x; b", &[&[], &["x"], &[]]),
        ("(a) <<'A'; b\n1\nA", &[&[], &["1\n"], &[]]),
        // The text of a whole quoted `cat` goes to the command around it.
        (
            "a \"$(cat <<'A'\n1\nA\n)\"; b \"$(cat <<'A'\n2\nA\n) c\"",
            &[&[], &["1\n"], &["2\n"], &[]],
        ),
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert!(!script.incomplete, "{input:?}");
        assert_eq!(script.bodies, bodies, "{input:?}");
        assert_eq!(script.commands.len(), bodies.len(), "{input:?}");
        assert_eq!(script.input.len(), bodies.len(), "{input:?}");
        assert_eq!(script.literal.len(), bodies.len(), "{input:?}");
    }
}

#[test]
fn a_command_given_an_input_is_never_alone_without_one() {
    let alone = |input: &str| parse(input, Dialect::Posix, 3).input == [None];
    for input in [
        "a | b",
        "a |& b",
        "a \\|| b",
        "(a) < x",
        "a < x",
        "a 0>&3",
        "a > >(b)",
        "x=$(a | b)",
        "a || b",
        "a && b",
        "a; b &",
    ] {
        assert!(!alone(input), "{input:?}");
    }
    for input in ["a", "a > x 2>&1", "a >| x", "a '|' b", "a \\| b", "a &"] {
        assert!(alone(input), "{input:?}");
    }
}

#[test]
fn harmless_text_is_neither_a_command_nor_reported() {
    for input in [
        "echo 'git push'",
        "echo \"git push\"",
        "git commit -F - <<'EOF'\ngh pr merge 1\ngit push\nEOF",
        "git commit -m \"$(cat <<'EOF'\ngh pr merge 1\ngit push\nEOF\n)\"",
        "echo ${x}",
        "echo ${x:-value}",
        "${x:-value}",
        "echo ${#x}",
        "echo ${x%.*} ${x##*/} ${x//a/b} ${x:0:3} ${a[@]} ${!x} ${1:-} ${?}",
        "echo ${x:-$HOME/.config} ${x:-${y:-z}} ${x:-$((1 + 2))} ${x:-\"a b\"}",
        "echo \"${x:-git push}\"",
        "echo $$ \"$$\"",
        "make &>/dev/null; make &>>log | cat",
        "make >/dev/null 2>&1 <&-",
        "for i in {1..10}; do echo a; done",
        "echo '{\"a\":1,\"b\":2}' \"{a,b}\" \\{a,b} {a} HEAD@{1}..HEAD",
        "{ echo a,b; }",
        "echo ${a[0]} ${a['k']} ${a[$i]:-x} ${x:$((n - 1)):2} ${x/'$(git push)'/} ${x:-'$(git push)'}",
        "x='$(git push)'; echo ${x#'$('}",
        "[[ $f == *.@(js|ts) && ! -e $f ]] # git push",
        "[[ ( $x =~ ^(a|b)$ || -n $y ) ]] || (echo a) # git push",
        "case $f in *.@(js|ts)) echo a;; esac",
        "ls !(a|b).txt *.@(js|ts)* && x=(a b) y=(c) # git push",
        "diff <(sort a) <(sort b) >out 2>& 1 # git push",
        "echo case a in b >f; >f echo case a in b # git push",
        "case $x in (a|b) echo c >f;; *.@(js|ts) | 'd e') echo f;; esac >f # git push",
        "if [[ $x ]]; then case $y in a) echo >f;; esac; fi # git push",
        "case $x in\n  a | b)\n    echo >&- # git push\n    ;;\nesac",
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert!(!script.incomplete, "{input:?}");
        for hidden in [PUSH, &["gh", "pr", "merge", "1"]] {
            assert!(!script.commands.contains(&words(&[hidden])[0]), "{input:?}");
        }
    }
    for input in ["Write-Host ${x} 2>&1", "a *>&1 | b", "a 2>&1; b"] {
        assert!(
            !parse(input, Dialect::Powershell, 3).incomplete,
            "{input:?}"
        );
    }
}

#[test]
fn process_substitutions_keep_their_place_in_the_command() {
    for (input, expected) in [
        ("git <(:) push", &[&[":"][..], &["git", "", "push"]][..]),
        ("git a<(:)b push", &[&[":"], &["git", "ab", "push"]]),
        ("git >(:) push", &[&[":"], &["git", "", "push"]]),
        ("git 2<(:) push", &[&[":"], &["git", "2", "push"]]),
        ("git push < <(:)", &[&[":"], &["git", "push"]]),
        ("git push > >(:) 2>&1", &[&[":"], &["git", "push"]]),
        ("cat <((git push))", &[&["git", "push"], &["cat", ""]]),
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert_eq!(script.commands, words(expected), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
}

#[test]
fn a_closed_descriptor_leaves_the_program_in_front() {
    for input in [
        ">& -git push",
        "<& -git push",
        "2>& \t-git push",
        ">&\\\n-git push",
        "git >& - push",
        "git >&- push",
        "git 2>& 1 push",
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert_eq!(script.commands, words(&[PUSH]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
    // Git Bash drops the `\r`, other builds keep it in the target.
    assert!(parse(">&\r-git push", Dialect::Posix, 3).incomplete);
}

#[test]
fn a_test_ends_at_its_closing_word() {
    for (input, expected) in [
        (
            "if [[ a ]] then git push; fi",
            &[
                &["if", "[[", "a", "]]"][..],
                &["then", "git", "push"],
                &["fi"],
            ][..],
        ),
        (
            "case x in x) [[ a =~ b|c ]] ;; esac; git push",
            &[
                &["case", "x", "in"],
                &["[[", "a", "=~", "b"],
                &["c", "]]"],
                &["esac"],
                PUSH,
            ],
        ),
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert_eq!(script.commands, words(expected), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
    for input in ["[[ x =~ a|\r]]|(#) ]]; git push", "[[ a # b ]]; git push"] {
        assert!(parse(input, Dialect::Posix, 3).incomplete, "{input:?}");
    }
}

#[test]
fn powershell_stop_parsing_keeps_quoted_operators() {
    for (input, raw) in [
        (
            "cmd /c echo --% \"a | b\" | git push",
            &["\"a", "|", "b\""][..],
        ),
        (
            "cmd /c echo --% \"a && b\" && git push",
            &["\"a", "&&", "b\""],
        ),
        ("cmd /c echo --% \"a | b\ngit push", &["\"a", "|", "b"]),
        ("cmd /c echo --% 'a | git push", &["'a"]),
    ] {
        let script = parse(input, Dialect::Powershell, 3);
        let first = [&["cmd", "/c", "echo", "--%"], raw].concat();
        assert_eq!(script.commands, words(&[&first, PUSH]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
}

/// The caller has to take these words off before it looks at the program.
#[test]
fn prefixes_stay_in_front_of_the_program() {
    for prefix in [
        "if", "then", "elif", "else", "while", "until", "do", "!", "{", "time", "coproc",
    ] {
        let input = format!("{prefix} git push");
        assert_eq!(
            commands(&input, Dialect::Posix),
            words(&[&[prefix, "git", "push"]])
        );
    }
    for prefix in ["return", "throw", "exit"] {
        let input = format!("{prefix} git push");
        assert_eq!(
            commands(&input, Dialect::Powershell),
            words(&[&[prefix, "git", "push"]])
        );
    }
    assert_eq!(
        commands("foreach ($i in git push) {}", Dialect::Powershell),
        words(&[&["foreach"], &["$i", "in", "git", "push"]])
    );
}

#[test]
fn powershell_strings_that_stand_alone_are_text_and_not_commands() {
    for (input, bodies) in [
        ("'Get-Date'", &["Get-Date"][..]),
        ("\"Get-Date\"", &["Get-Date"]),
        ("\u{2018}Get-Date\u{2019}", &["Get-Date"]),
        ("if ('git' -eq $x) {}", &["git", "-eq", "$x"]),
        ("'git' + ' push'", &["git", "+", " push"]),
        ("& {'git'}", &["git"]),
        ("''", &[]),
        ("@'\ngit push\n'@", &["git push"]),
    ] {
        let script = parse(input, Dialect::Powershell, 3);
        let named = script.commands.iter().flatten().any(|w| w != "if");
        assert!(!named, "{input:?}: {:?}", script.commands);
        assert_eq!(script.bodies.concat(), bodies, "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
    for input in [
        "& 'Get-Date'",
        "&'Get-Date'",
        ". 'Get-Date'",
        ".\"Get-Date\"",
        "& ('Get-Date')",
        "& (('Get-Date'))",
    ] {
        assert_eq!(
            commands(input, Dialect::Powershell),
            words(&[&["Get-Date"]]),
            "{input:?}"
        );
    }
    for input in ["& $('Get-Date')", "& \"$('Get-Date')\""] {
        assert!(
            has(input, Dialect::Powershell, 3, &["Get-Date"]),
            "{input:?}"
        );
    }
    let fed = parse("\"$(git push)\" | b", Dialect::Powershell, 3);
    assert_eq!(fed.commands, words(&[PUSH, &[], &["b"]]));
}

#[test]
fn powershell_keeps_typographic_quotes_that_delimit_nothing() {
    for (input, word) in [
        ("show \"A\u{2019}B\"", "A\u{2019}B"),
        ("show 'A\u{201d}B'", "A\u{201d}B"),
        ("show `\u{2019}", "\u{2019}"),
        ("show \"`\u{201d}\"", "\u{201d}"),
        ("show \u{2018}a\u{201b}", "a"),
        ("show \u{201c}a\u{201e}", "a"),
        ("show a\u{2018}b c\u{2019}d", "ab cd"),
        // Of a doubled quote PowerShell keeps the second one.
        ("show 'a\u{2019}\u{2018}b'", "a\u{2018}b"),
        ("show \"a\u{201d}\"b\"", "a\"b"),
    ] {
        let script = parse(input, Dialect::Powershell, 3);
        assert_eq!(script.commands, words(&[&["show", word]]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
    let here = "$x = @\u{2018}\nit\u{2019}s \u{201c}ok\u{201d}\n\u{2019}@";
    let script = parse(here, Dialect::Powershell, 3);
    assert_eq!(
        script.commands,
        words(&[&["$x", "=", "it\u{2019}s \u{201c}ok\u{201d}"]])
    );
    assert!(!script.incomplete);
}

#[test]
fn powershell_control_escapes_decode_in_and_out_of_quotes() {
    for (escape, decoded) in [
        ("`0", "\0"),
        ("`a", "\u{7}"),
        ("`b", "\u{8}"),
        ("`e[", "\u{1b}["),
        ("`f", "\u{c}"),
        ("`n", "\n"),
        ("`r", "\r"),
        ("`t", "\t"),
        ("`v", "\u{b}"),
        ("`u{e9}", "\u{e9}"),
        ("`z", "z"),
        ("`$", "$"),
    ] {
        let word = format!("a{decoded}b");
        for input in [format!("show \"a{escape}b\""), format!("show a{escape}b")] {
            let script = parse(&input, Dialect::Powershell, 3);
            assert_eq!(script.commands, words(&[&["show", &word]]), "{input:?}");
            assert!(!script.incomplete, "{input:?}");
        }
    }
    // Windows PowerShell has no escape character here and reads `merge`.
    for input in ["gh pr m`erge", "gh pr \"m`erge\""] {
        assert!(parse(input, Dialect::Powershell, 3).incomplete, "{input:?}");
    }
}

#[test]
fn powershell_here_string_bodies_leave_out_the_delimiter_lines() {
    for (lines, body) in [
        ("\nok\n", "ok"),
        ("  \n  ok  \n\n", "  ok  \n"),
        ("\na\nb\n", "a\nb"),
        ("\n\n", ""),
        ("\n", ""),
    ] {
        for quote in ['\'', '"'] {
            for newline in ["\n", "\r\n"] {
                let input = format!("$x = @{quote}{lines}{quote}@").replace('\n', newline);
                let script = parse(&input, Dialect::Powershell, 3);
                let body = body.replace('\n', newline);
                assert_eq!(script.commands, words(&[&["$x", "=", &body]]), "{input:?}");
                assert!(!script.incomplete, "{input:?}");
            }
        }
    }
}

#[test]
fn ansi_c_byte_escapes_are_joined_into_utf8_text() {
    for (input, text) in [
        ("show $'\\xC3\\xA9'", "\u{e9}"),
        ("show $'\\303\\251'", "\u{e9}"),
        ("show $'a\\xe2\\202\\xACb'", "a\u{20ac}b"),
        ("show $'\\u00e9\u{e9}\\x41\\101'", "\u{e9}\u{e9}AA"),
        ("show $'a\\xFFb'", "a\u{fffd}b"),
        ("show $'\\xC3\\xA9\\x00c'", "\u{e9}"),
    ] {
        let script = parse(input, Dialect::Posix, 3);
        assert_eq!(script.commands, words(&[&["show", text]]), "{input:?}");
        assert!(!script.incomplete, "{input:?}");
    }
}

#[test]
fn powershell_blocks_without_their_brace_are_reported() {
    for input in [
        "if ($true) { Write-Output ok",
        "if ($a) { if ($b) { Write-Output ok }",
        "if ($a) { Write-Output '}'",
        "if ($a) { Write-Output `}",
        "if ($a) { # }",
        "$x = @{a = 1",
        "Write-Output $(if ($a) { b)",
        "Write-Output }",
        "Write-Output ({)}",
        "{ ( } )",
    ] {
        assert!(parse(input, Dialect::Powershell, 3).incomplete, "{input:?}");
    }
    for input in [
        "if ($a) { if ($b) { Write-Output ok } }",
        "Write-Output '{' \"{\" `{ ${a{} # {",
        "$x = @{a = @{b = (c { d })}}",
        "Write-Output $(if ($a) { b })",
        "$x = @'\n{\n'@",
    ] {
        assert!(
            !parse(input, Dialect::Powershell, 3).incomplete,
            "{input:?}"
        );
    }
}

/// Runs the rows in the shells of this machine, with a stub as the only `git` they can find.
#[cfg(unix)]
mod real_shells {
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    fn find(shell: &str) -> Option<PathBuf> {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|dir| dir.join(shell))
            .find(|path| path.is_file())
    }

    fn runs_push(shell: &Path, args: &[&str], input: &str, dir: &Path) -> bool {
        let log = dir.join("log");
        let _ = fs::remove_file(&log);
        Command::new(shell)
            .args(args)
            .arg(input)
            .current_dir(dir)
            .env_clear()
            .env("PATH", dir.join("bin"))
            .env("HOME", dir)
            .env("STUB_LOG", &log)
            .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        fs::read_to_string(&log).is_ok_and(|ran| ran.lines().any(|line| line == "push"))
    }

    /// A folder this call created, so removing it cannot take anyone else's files.
    fn scratch(name: &str) -> PathBuf {
        for n in 0.. {
            let dir = std::env::temp_dir()
                .join(format!("ads-role-check-{name}-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{}: {error}", dir.display()),
            }
        }
        unreachable!()
    }

    /// A child writes the stub: a write descriptor held here would be inherited by whatever
    /// another thread spawns, and the stub cannot be executed while one is open.
    fn write_stub(dir: &Path) -> PathBuf {
        let stub = dir.join("bin/git");
        let script = r#"printf '%s\n' '#!/bin/sh' 'echo "$*" >> "$STUB_LOG"' > "$1""#;
        let written = Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .arg(&stub)
            .status()
            .unwrap();
        assert!(written.success(), "the stub was not written");
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        stub
    }

    #[test]
    fn stub_runs_while_other_threads_spawn() {
        let dir = scratch("spawn");
        fs::create_dir(dir.join("bin")).unwrap();
        let done = AtomicBool::new(false);
        let failure = std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        let _ = Command::new("true").status();
                    }
                });
            }
            let failure = (0..200).find_map(|_| {
                Command::new(write_stub(&dir))
                    .env("STUB_LOG", dir.join("log"))
                    .status()
                    .err()
            });
            done.store(true, Ordering::Relaxed);
            failure
        });
        fs::remove_dir_all(&dir).unwrap();
        assert!(failure.is_none(), "the stub did not start: {failure:?}");
    }

    fn check(shell: &str, args: &[&str], rows: &[&str], dialect: Dialect) {
        let Some(path) = find(shell) else {
            eprintln!("skipped: {shell} is not on this machine");
            return;
        };
        let dir = scratch(shell);
        fs::create_dir(dir.join("bin")).unwrap();
        write_stub(&dir);
        let works = runs_push(&path, args, "git push", &dir);
        let mut hidden = Vec::new();
        for input in rows {
            let ran = runs_push(&path, args, input, &dir);
            eprintln!(
                "{shell} {} {input:?}",
                if ran { "runs" } else { "does not run" }
            );
            if ran && !reaches(input, dialect) {
                hidden.push(input);
            }
        }
        fs::remove_dir_all(&dir).unwrap();
        assert!(works, "{shell} does not reach the stub");
        assert!(hidden.is_empty(), "{shell}: {hidden:#?}");
    }

    #[test]
    fn bash_runs_nothing_unreported() {
        check("bash", &["-c"], UNSPLIT_POSIX, Dialect::Posix);
    }

    #[test]
    fn dash_runs_nothing_unreported() {
        check("dash", &["-c"], UNSPLIT_POSIX, Dialect::Posix);
    }

    #[test]
    fn powershell_runs_nothing_unreported() {
        let args = ["-NoProfile", "-NonInteractive", "-Command"];
        check("pwsh", &args, UNSPLIT_POWERSHELL, Dialect::Powershell);
    }
}
