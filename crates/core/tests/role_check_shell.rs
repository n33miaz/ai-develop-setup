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
    ("diff <(git push) b", &[&["git", "push"], &["diff", "b"]]),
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
        &[&["$b", "=", ""], &["git", "status"]],
    ),
    (
        "$b = @\"\n$(git push)\n\"@",
        &[&["git", "push"], &["$b", "=", ""]],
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
            bodies: vec!["git push\n$(git push)\n".to_owned()],
            incomplete: false,
        }
    );
    let tabs = parse("cat <<-EOF\n\tgit push\n\tEOF\necho", Dialect::Posix, 3);
    assert_eq!(tabs.commands, words(&[&["cat"], &["echo"]]));
    assert_eq!(tabs.bodies, vec!["git push\n".to_owned()]);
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
        words(&[&["git", "push"], &["diff", "b"]])
    );
}

#[test]
fn escaped_heredoc_delimiter_characters_stay_together() {
    let script = parse("cat <<E\\;OF\nbody\nE;OF\ngit push", Dialect::Posix, 3);
    assert_eq!(script.commands, words(&[&["cat"], &["git", "push"]]));
    assert_eq!(script.bodies, vec!["body\n".to_owned()]);
}

#[test]
fn escaped_powershell_substitutions_stay_literal() {
    assert_eq!(
        commands("$b = @\"\n`$(git push)\n\"@", Dialect::Powershell),
        words(&[&["$b", "=", ""]])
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
