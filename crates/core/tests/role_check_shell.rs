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
