use std::{
    borrow::Cow,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use ads_contracts::CommonTimestampV1;
use ads_core::{
    memory_event::{MARK, MemoryEvent, cut, redact, replace_halves},
    memory_layers::{Capture, CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy},
};

fn capture(from: &str, to: &str) -> Capture {
    assert!(DEFAULT_POLICY.contains(from), "{from} not in defaults");
    MemoryLayersPolicy::from_toml(&DEFAULT_POLICY.replace(from, to))
        .unwrap()
        .capture
}

fn event(title: &str, body: &str) -> MemoryEvent {
    MemoryEvent {
        tool: "tool-a".into(),
        session_id: "session-1".into(),
        kind: CaptureEvent::Tool,
        time: CommonTimestampV1::new("2026-01-02T03:04:05Z").unwrap(),
        folder: "C:/dev/app".into(),
        title: title.into(),
        body: body.into(),
    }
}

fn pem(label: &str) -> String {
    format!(
        "-----BEGIN {label}-----\n{}\n{}\n-----END {label}-----",
        "Zm9v".repeat(16),
        "YmFy".repeat(16)
    )
}

const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE62: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const BASE64: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64URL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BASE32: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const BECH32: &str = "QPZRY9X8GF2TVDW0S3JN54KHCE6MUA7L";
const HEX: &str = "0123456789abcdef";

/// Each prefix with the alphabet and the length its issuer uses.
const TOKENS: &[(&str, &str, usize)] = &[
    ("ghp_", BASE62, 36),
    ("gho_", BASE62, 36),
    ("ghu_", BASE62, 36),
    ("ghs_", BASE62, 36),
    ("ghr_", BASE62, 36),
    ("github_pat_", BASE62, 82),
    ("glpat-", BASE64URL, 20),
    ("sk-", BASE62, 48),
    ("sk-", LETTERS, 48),
    ("sk-ant-api03-", BASE64URL, 95),
    ("sk-proj-", BASE64URL, 120),
    ("sk_live_", BASE62, 24),
    ("sk_test_", BASE62, 24),
    ("rk_live_", BASE62, 24),
    ("rk_test_", BASE62, 24),
    ("whsec_", BASE62, 32),
    ("whsec_", BASE64, 32),
    ("xoxa-", BASE62, 24),
    ("xoxb-", BASE62, 24),
    ("xoxe-", BASE62, 24),
    ("xoxp-", BASE62, 24),
    ("xoxr-", BASE62, 24),
    ("xoxs-", BASE62, 24),
    ("xapp-", BASE62, 24),
    ("AIza", BASE64URL, 35),
    ("AKIA", BASE32, 16),
    ("ASIA", BASE32, 16),
    ("GOCSPX-", BASE64URL, 28),
    ("ya29.", BASE64URL, 100),
    ("SG.", BASE64URL, 66),
    ("npm_", BASE62, 36),
    ("npm_", LETTERS, 36),
    ("pypi-AgE", BASE64URL, 150),
    ("hf_", LETTERS, 34),
    ("hf_", BASE62, 34),
    ("shpat_", HEX, 32),
    ("dop_v1_", HEX, 64),
    ("AGE-SECRET-KEY-1", BECH32, 58),
];

/// `length` characters of the alphabet, spread over it from `first` on.
fn spread(alphabet: &str, length: usize, first: usize) -> String {
    let bytes = alphabet.as_bytes();
    (0..length)
        .map(|at| char::from(bytes[(first + at * 7) % bytes.len()]))
        .collect()
}

/// The value alone is the secret. Tokens are assembled here so that no file holds one.
fn standalone() -> Vec<String> {
    let mut all: Vec<String> = TOKENS
        .iter()
        .map(|(prefix, alphabet, length)| format!("{prefix}{}", spread(alphabet, *length, 0)))
        .collect();
    let part = spread(BASE64URL, 40, 0);
    all.push(format!("eyJ{part}.eyJ{part}.{part}"));
    all.push(format!("whsec_{}=", spread(BASE64, 43, 0)));
    for label in [
        "PRIVATE KEY",
        "RSA PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
        "PGP PRIVATE KEY BLOCK",
    ] {
        all.push(pem(label));
    }
    all
}

/// Secrets known by what surrounds them: `(before, secret, after)`.
const IN_CONTEXT: &[(&str, &str, &str)] = &[
    ("password=", "hunter2", ""),
    ("DB_PASSWORD=", "x", ""),
    ("password: ", "correcthorse", ""),
    ("password: ", "abc123", ""),
    ("password: ", "a(b1", ""),
    ("Senha: ", "abacaxi99", ""),
    ("api key: ", "abcd1234", ""),
    ("client_secret = ", "correcthorse", ""),
    ("AccountKey=", "Zm9vYmFy+/==", ""),
    ("passphrase := \"", "two words", "\""),
    ("'token' => '", "opaque", "'"),
    ("{\"password\": \"", "hunter2", "\", \"user\": \"ann\"}"),
    ("{\"password\":\"", "hun\\\"ter2", "\"}"),
    ("{\\\"apiKey\\\": \\\"", "hunter2", "\\\", \\\"n\\\": 1}"),
    ("password = b\"", "hunter two", "\""),
    ("password = String::from(\"", "hunter two", "\")"),
    ("https://h/p?access_token=", "opaque", "&page=2"),
    ("--password ", "hunter2", " --verbose"),
    ("--api-key \"", "two words", "\" run"),
    ("Authorization: Basic ", "Zm9vOmJhcg==", ""),
    ("curl -H \"Authorization: Bearer ", "opaque", "\" h"),
    ("used bearer ", "abcdefgh12345678", " there"),
    ("Cookie: ", "sid=one; other=two", "\nnext"),
    ("Cookie: ", "sid=\"one two\"; other=two", "\r\nnext"),
    ("{\\\"Cookie\\\": \\\"", "sid=one; other=two", "\\\"}"),
    ("Authorization: Bearer \"", "opaque", "\""),
    ("password = r#\"", "a \"b\" c", "\"#"),
    ("password = \"\"\"", "\ntwo\nlines\n", "\"\"\""),
    ("used Bearer ", "ab+cd1234567890~ef/gh==", " there"),
    ("postgres://ann:", "p#s?s@w", "@db.example/app"),
];

#[test]
fn each_shape_is_replaced_at_the_start_in_the_middle_and_at_the_end() {
    for secret in standalone() {
        for (before, after) in [
            ("", " and more"),
            ("some text ", " and more"),
            ("some text ", ""),
        ] {
            assert_eq!(
                redact(&format!("{before}{secret}{after}")),
                format!("{before}{MARK}{after}")
            );
        }
    }
    for (before, secret, after) in IN_CONTEXT {
        for (start, end) in [
            ("", "\nlast line"),
            ("ação\n", "\nlast line"),
            ("ação\n", ""),
        ] {
            let text = format!("{start}{before}{secret}{after}{end}");
            let clean = redact(&text);
            assert!(!clean.contains(secret), "{text:?} -> {clean:?}");
            assert!(clean.contains(MARK), "{text:?} -> {clean:?}");
            assert!(
                clean.starts_with(start) && clean.ends_with(end),
                "{clean:?}"
            );
        }
    }
}

#[test]
fn context_around_a_secret_stays_readable() {
    for (text, expected) in [
        (
            "{\"password\": \"hunter2\", \"user\": \"ann\"}",
            "{\"password\": \"[redacted]\", \"user\": \"ann\"}",
        ),
        (
            "{\\\"token\\\": \\\"hunter2\\\", \\\"n\\\": 1}",
            "{\\\"token\\\": \\\"[redacted]\\\", \\\"n\\\": 1}",
        ),
        (
            "https://h/p?access_token=opaque&page=2",
            "https://h/p?access_token=[redacted]&page=2",
        ),
        (
            "postgres://ann:pass@db.example/app",
            "postgres://ann:[redacted]@db.example/app",
        ),
        (
            "run --token abc --verbose",
            "run --token [redacted] --verbose",
        ),
    ] {
        assert_eq!(redact(text), expected);
    }
}

#[test]
fn a_secret_after_an_escaped_line_break_is_replaced() {
    for secret in standalone() {
        let clean = redact(&format!("{{\"out\":\"done\\n{secret}\"}}")).into_owned();
        assert_eq!(clean, format!("{{\"out\":\"done\\n{MARK}\"}}"));
    }
}

#[test]
fn a_private_key_without_its_end_or_inside_an_assignment_is_replaced_whole() {
    let key = pem("RSA PRIVATE KEY");
    let open = key.split("-----END").next().unwrap();
    assert_eq!(redact(&format!("a {open}")), format!("a {MARK}"));
    for before in [
        "private_key = \"",
        "PRIVATE_KEY=",
        "private_key = \"\"\"",
        "secret: ",
    ] {
        for key in [&key, open] {
            let clean = redact(&format!("{before}{key}")).into_owned();
            assert!(
                !clean.contains("Zm9v") && !clean.contains("YmFy"),
                "{clean:?}"
            );
        }
    }
}

#[test]
fn every_character_of_a_token_alphabet_is_taken() {
    for (prefix, alphabet, length) in TOKENS {
        for first in 0..alphabet.len() {
            let token = format!("{prefix}{}", spread(alphabet, *length, first));
            assert_eq!(
                redact(&format!("using {token}, ok")),
                format!("using {MARK}, ok")
            );
        }
    }
}

fn assert_clean(cases: &[(&str, &str)]) {
    for (text, expected) in cases {
        let clean = redact(text);
        assert_eq!(clean, *expected, "{text}");
        assert_eq!(redact(&clean), *expected, "again: {text}");
    }
}

#[test]
fn cookie_headers_are_replaced_whole() {
    assert_clean(&[
        (
            r#"{\"Cookie\": \"sid=secret123; auth=xyz\"}"#,
            r#"{\"Cookie\": \"[redacted]\"}"#,
        ),
        (
            r#"{\"Set-Cookie\": \"sid=\\\"a b\\\"; Secure\", \"n\": 1}"#,
            r#"{\"Set-Cookie\": \"[redacted]\", \"n\": 1}"#,
        ),
        (
            r#"Cookie: sid="secret123"; other=xyz"#,
            "Cookie: [redacted]",
        ),
        (
            r#"Set-Cookie: sid="secret123"; HttpOnly"#,
            "Set-Cookie: [redacted]",
        ),
        (
            r#"Cookie: p={"a": "b", "c": "d"}; e=f"#,
            "Cookie: [redacted]",
        ),
        (
            "Cookie: sid=one\r\nHost: a",
            "Cookie: [redacted]\r\nHost: a",
        ),
        (
            r#"curl -H "Cookie: a=b; c=d" url"#,
            r#"curl -H "Cookie: [redacted]" url"#,
        ),
        (
            r#"curl -H 'Cookie: a="b c"; d=e' url"#,
            "curl -H 'Cookie: [redacted]' url",
        ),
        (
            r#"curl -H "Cookie: a=\"b c\"; d=e" url"#,
            r#"curl -H "Cookie: [redacted]" url"#,
        ),
        (
            r#"got "Cookie: a="b c"; d=e" here"#,
            r#"got "Cookie: [redacted]"#,
        ),
        (
            r#"{"cmd":"curl -H \"Cookie: a=b; c=d\" url"}"#,
            r#"{"cmd":"curl -H \"Cookie: [redacted]\" url"}"#,
        ),
        (
            r#"{"set-cookie": ["a=b; Secure", "c=d"]}"#,
            r#"{"set-cookie": [redacted]"#,
        ),
        (
            r#"h["Cookie"] = "a=b; c=d";"#,
            r#"h["Cookie"] = "[redacted]";"#,
        ),
        (r#"{"Cookie": b"a=b; c=d"}"#, r#"{"Cookie": b"[redacted]"}"#),
    ]);
}

#[test]
fn authorization_schemes_reach_their_whole_credential() {
    assert_clean(&[
        (
            r#"Authorization: Bearer "secret12345678""#,
            r#"Authorization: Bearer "[redacted]""#,
        ),
        (
            r#"{\"a\": \"b\"} Authorization: Basic \"opaque\" x"#,
            r#"{\"a\": \"b\"} Authorization: Basic \"[redacted]\" x"#,
        ),
        (
            "Authorization: Bearer opaque then",
            "Authorization: [redacted] then",
        ),
        (
            "Authorization: Negotiate opaque then",
            "Authorization: [redacted] then",
        ),
        (
            "Authorization: Digest username=\"ann\", response=\"opaque\"\nnext",
            "Authorization: [redacted]\nnext",
        ),
        (
            r#"curl -H "Authorization: AWS4-HMAC-SHA256 Credential=a/b, Signature=c" url"#,
            r#"curl -H "Authorization: [redacted]" url"#,
        ),
        (
            "used Bearer ab+cd1234567890ef/gh==",
            "used Bearer [redacted]",
        ),
        (
            "used Bearer abcdefgh12345678+rest/of/token==.",
            "used Bearer [redacted].",
        ),
        (
            r#"used Bearer "abcdefgh~12345678" x"#,
            r#"used Bearer "[redacted]" x"#,
        ),
    ]);
}

#[test]
fn string_literals_and_joined_quotes_are_replaced_whole() {
    assert_clean(&[
        (
            r##"password = r#"hunter2"#"##,
            r##"password = r#"[redacted]"#"##,
        ),
        (
            r###"password = br##"a"#b"##;"###,
            r###"password = br##"[redacted]"##;"###,
        ),
        (
            r#"password = br"hunter two""#,
            r#"password = br"[redacted]""#,
        ),
        (
            r#"password = Rb'hunter two'"#,
            r#"password = Rb'[redacted]'"#,
        ),
        (
            r#"password = Secret::new(b"hunter2")"#,
            "password = [redacted]",
        ),
        (
            r##"password = Some(Secret::new(r#"a "b" c"#));"##,
            "password = [redacted]",
        ),
        (
            "password = read(\n    \"hunter two\")",
            "password = read(\n    \"[redacted]\")",
        ),
        (
            r#"password = &"hunter two";"#,
            r#"password = &"[redacted]";"#,
        ),
        (
            r#"{\"password\": b\"hunter two\"}"#,
            r#"{\"password\": b\"[redacted]\"}"#,
        ),
        (r#"password=abc"secret 123" x"#, "password=[redacted]"),
        (r#"password: x"abc" y"#, "password: [redacted]"),
        (r#"password="abc"def x"#, "password=[redacted]"),
        (r#"password=""abc x"#, "password=[redacted]"),
        (r"password='it'\''s two' x", "password=[redacted]"),
        (r#"'password="abc"', 'b'"#, "'password=[redacted]"),
        (
            r#"password: "abc".into(), b"#,
            r#"password: "[redacted]".into(), b"#,
        ),
        (
            "password = \"open\r\nnext",
            "password = \"[redacted]\r\nnext",
        ),
    ]);
}

#[test]
fn triple_quotes_end_at_their_closing_triple() {
    assert_clean(&[
        (
            "password = \"\"\"\nsome\nlines\n\"\"\"\nnext",
            "password = \"\"\"[redacted]\"\"\"\nnext",
        ),
        (
            "password = \"\"\"a \"b\" c\"\"\"",
            "password = \"\"\"[redacted]\"\"\"",
        ),
        ("password = '''a\n'b''' x", "password = '''[redacted]''' x"),
        ("password = \"\"\"a\nno end", "password = \"\"\"[redacted]"),
        (
            r#"{"code": "password = \"\"\"a \\\"b\\\"\nc\"\"\"", "n": 1}"#,
            r#"{"code": "password = [redacted]"#,
        ),
    ]);
}

#[test]
fn a_token_between_a_name_and_its_value_is_replaced() {
    let token = format!("ghp_{}", spread(LETTERS, 36, 0));
    for (before, after, rest) in [
        ("https://", ":x-basic@example.org/a", "@example.org/a"),
        ("password: ", "(\"opaque\")", ""),
    ] {
        let clean = redact(&format!("{before}{token}{after}")).into_owned();
        assert_eq!(clean, format!("{before}{MARK}{rest}"));
    }
    assert_eq!(
        redact("password=hunter2(\"x\")"),
        format!("password={MARK}")
    );
}

#[test]
fn a_prefix_before_dots_only_is_not_a_token() {
    let text = format!("ghp_{}", ".".repeat(20));
    assert_eq!(redact(&text), text);
}

#[test]
fn ordinary_text_is_unchanged() {
    for text in [
        "",
        "Ação concluída: 3 testes, 0 falhas. 日本 🦀",
        "The password field is required; a token expires.",
        "max_tokens: 4096, tokens=12, tokenizer=fast",
        "fn read(token: &str, secret: Secret) -> Secret::new(vec![])",
        "let password = \"\";",
        "PWD=/home/dev/app",
        "docker login --password-stdin --token --verbose",
        "a task-list with disk-usage-of-the-volume and sk-learn",
        "npm_config_registry=https://registry.example/",
        "npm_package_devDependencies_typescript_version",
        "hf_transformers_tokenizers_loading_backend_utilities",
        "fn read<'a>(token: &'a str, user: &'a str)",
        "{\"credentials\": {\"user\": \"ann\"}}",
        "Secret::new(\"\") and password = r#\"\"#;",
        "https://example.org:8080/a/b?c=d#e and mail ann@example.org",
        "ssh://git@example.org/app.git",
        "basic understanding, bearer authentication-mechanisms",
        "-----BEGIN CERTIFICATE-----\nZm9v\n-----END CERTIFICATE-----",
        "commit 0123456789abcdef0123456789abcdef01234567",
        "-----BEGIN",
        "password=",
        "secret:",
        "--password",
        "://",
        "AKIA",
    ] {
        let clean = redact(text);
        assert_eq!(clean, text);
        assert!(matches!(clean, Cow::Borrowed(_)));
    }
}

#[test]
fn redacting_twice_changes_nothing_more() {
    let mut text = standalone().join("\n");
    for (before, secret, after) in IN_CONTEXT {
        text.push_str(&format!("\n{before}{secret}{after}"));
    }
    let once = redact(&text).into_owned();
    assert_eq!(redact(&once), once);
}

#[test]
fn a_secret_that_crosses_the_limit_does_not_escape() {
    let capture = capture("max_body_bytes = 16384", "max_body_bytes = 256");
    let contextual = IN_CONTEXT
        .iter()
        .map(|(before, secret, after)| (*before, format!("{secret}{after}")));
    for (before, secret) in standalone().into_iter().map(|s| ("", s)).chain(contextual) {
        // The limit falls on the second byte of the secret.
        let padding = ".".repeat(256 - before.len() - 2) + " ";
        let tail = "\n".repeat(64);
        let mut event = event("title", &format!("{padding}{before}{secret}{tail}"));
        let left_out = event.clean(&capture);
        assert_eq!(event.body.len(), 256);
        assert!(left_out > 0);
        let rest = event.body.strip_prefix(&padding).unwrap();
        let (kept, mark) = rest.split_at(rest.find('[').unwrap());
        let mark = mark.trim_end();
        assert!(before.starts_with(kept) && MARK.starts_with(mark), "{rest}");
    }
}

#[test]
fn cleaning_follows_the_policy() {
    let secret = "password=hunter2";
    let mut on = event(secret, secret);
    assert_eq!(on.clean(&capture("redact = true", "redact = true")), 0);
    assert_eq!(
        (on.title.as_str(), on.body.as_str()),
        ("password=[redacted]", "password=[redacted]")
    );

    let mut off = event(secret, &secret.repeat(20));
    let text = DEFAULT_POLICY
        .replace("redact = true", "redact = false")
        .replace("max_body_bytes = 16384", "max_body_bytes = 256");
    let policy = MemoryLayersPolicy::from_toml(&text).unwrap();
    assert_eq!(off.clean(&policy.capture), 320 - 256);
    assert_eq!(off.title, secret);
    assert_eq!(off.body, secret.repeat(16));
}

#[test]
fn cut_never_splits_a_character() {
    let text = "aé日🦀zß€𝄞";
    for max in 0..=text.len() + 2 {
        let result = cut(text, max);
        assert!(result.text.len() <= max);
        assert!(text.starts_with(result.text));
        assert_eq!(result.text.len() + result.left_out, text.len());
        // Nothing more would fit: the next character passes the limit.
        if let Some(next) = text[result.text.len()..].chars().next() {
            assert!(result.text.len() + next.len_utf8() > max);
        }
    }
    let none = cut(text, 0);
    assert_eq!((none.text, none.left_out), ("", text.len()));
    let whole = cut("short", 256);
    assert_eq!((whole.text, whole.left_out), ("short", 0));
    assert_eq!(cut("", 0).left_out, 0);
}

#[test]
fn debug_prints_no_field_content() {
    let event = MemoryEvent {
        tool: "sentinel-tool".into(),
        session_id: "sentinel-session".into(),
        kind: CaptureEvent::Prompt,
        time: CommonTimestampV1::new("2031-07-08T09:10:11Z").unwrap(),
        folder: "sentinel-folder".into(),
        title: "sentinel-title".into(),
        body: "sentinel-body".into(),
    };
    for debug in [format!("{event:?}"), format!("{event:#?}")] {
        assert!(
            !debug.contains("sentinel") && !debug.contains("2031"),
            "{debug}"
        );
        assert!(debug.contains("Prompt"), "{debug}");
    }
}

#[test]
fn event_kinds_and_policy_events_are_the_same_list() {
    // A new kind stops compiling here until it has a name in the policy.
    let name = |kind| match kind {
        CaptureEvent::Start => "start",
        CaptureEvent::Prompt => "prompt",
        CaptureEvent::Tool => "tool",
        CaptureEvent::Failure => "failure",
        CaptureEvent::Stop => "stop",
        CaptureEvent::End => "end",
    };
    let all = capture("redact = true", "redact = true").events;
    let names: Vec<&str> = all.iter().map(|kind| name(*kind)).collect();
    assert_eq!(names, ["start", "prompt", "tool", "failure", "stop", "end"]);
    for kind in all {
        let mut event = event("", "");
        event.kind = kind;
        let only = capture(
            "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]",
            &format!("events = [\"{}\"]", name(event.kind)),
        );
        assert_eq!(only.events, [event.kind]);
    }
}

#[test]
fn two_mebibytes_are_redacted_in_a_bounded_time() {
    let _alone = TIMED.lock().unwrap_or_else(PoisonError::into_inner);
    const SIZE: usize = 2 * 1024 * 1024;
    let units = [
        "plain words ",
        "a",
        " ",
        "-",
        "\\",
        "sk-",
        "eyJ-",
        "://",
        "://a:",
        "token",
        "token:",
        "token: ",
        "token=\"",
        "token \\\"",
        "--token ",
        "bearer ",
        "bearer token: ",
        "-----BEGIN ",
        "-----BEGIN PRIVATE KEY",
        "password=x ",
        "password=\"\"",
        "password=\"\"\"",
        "password=r#\"",
        "password=a\"",
        "password=a\"b",
        "password=&(",
        "password='\\''",
        "\"",
        "\"'",
        "authorization:r#\"\"#,",
        "authorization:br#\"\"#:",
        "password=r###\"\"\"",
        "password: #\"",
        "password=read(\n",
        "Cookie: ",
        "\"Cookie: ",
        "\"Cookie: \"a",
        "Cookie: a=\"b\"; ",
        "Authorization: Digest ",
        "token: bearer ",
        "bearer \"",
        "bearer r#\"",
        "bearer r#\"1",
        "bearer \"\"\"a'",
        "bearer +/",
    ];
    // Few at a time, so that a pattern is not timed while it waits for the others.
    for group in units.chunks(4) {
        std::thread::scope(|scope| {
            for unit in group {
                scope.spawn(move || {
                    // Also as one value, whose end is searched for in another way.
                    for before in ["", "password="] {
                        let text = format!("{before}{}", unit.repeat(SIZE / unit.len()));
                        let start = Instant::now();
                        let clean = redact(&text);
                        let spent = start.elapsed();
                        assert!(clean.len() <= text.len() * 3);
                        assert!(spent < Duration::from_secs(20), "{unit:?} took {spent:?}");
                    }
                });
            }
        });
    }
}

#[test]
fn a_doubtful_end_takes_the_rest_of_the_line() {
    assert_clean(&[
        ("password=abc\"secret123\"", "password=[redacted]"),
        (r"password='it'\'' s two' x", "password=[redacted]"),
        (r"password='foo'\'';secret_tail' x", "password=[redacted]"),
        (
            "password='foo'\" bar_secret\" x\nnext",
            "password=[redacted]\nnext",
        ),
        (
            r#"password = Secret::new(" two words") x"#,
            "password = [redacted]",
        ),
        (
            "password = dedent(\"\"\"\ntwo\nlines\n\"\"\")\nnext",
            "password = [redacted]\nnext",
        ),
        (
            "password = Some(Key::new(r#\"two\nlines\"#))\nnext",
            "password = [redacted]\nnext",
        ),
        (
            "password = x\"\"\"\ntwo\nlines\"\"\" y\nnext",
            "password = [redacted]\nnext",
        ),
        (
            "password: #\"set via env\"\nhost: db.example.com\nport: 5432",
            "password: [redacted]\nhost: db.example.com\nport: 5432",
        ),
        (
            "password=#\"comment\"\nnext=value\nmore=lines",
            "password=[redacted]\nnext=value\nmore=lines",
        ),
        (r#"secret: {b"two words"} x"#, "secret: [redacted]"),
        (
            "password=hunter2(\n\"next\"",
            "password=[redacted]\n\"next\"",
        ),
        ("secret: ( \n'two words')", "secret: ( \n'[redacted]')"),
        (r#"password=$" two words" x"#, "password=[redacted]"),
        // The accepted limit: `"password=abc" next` has the same form.
        (
            r#"password=abc" secret_tail" x"#,
            r#"password=[redacted]" secret_tail" x"#,
        ),
        (r#""password=abc" next"#, r#""password=[redacted]" next"#),
    ]);
    let far = format!("password={}two words\nnext", " ".repeat(70));
    let clean = redact(&far).into_owned();
    assert!(!clean.contains("two") && !clean.contains("words") && clean.ends_with("\nnext"));
}

#[test]
fn a_header_reaches_the_end_of_its_line_or_of_the_quote_around_it() {
    assert_clean(&[
        (
            r#"Cookie: "a=b"; sid=secret_session_token"#,
            "Cookie: [redacted]",
        ),
        (
            r#"curl -H "Cookie: \"a=b\"; sid=secret_session_token" https://example.com"#,
            r#"curl -H "Cookie: [redacted]" https://example.com"#,
        ),
        (
            "Cookie: 'a'=1; sid=secret_session_token",
            "Cookie: [redacted]",
        ),
        (
            "Cookie: b'1'=x; sid=secret_session_token",
            "Cookie: [redacted]",
        ),
        (
            r#"Authorization: "Digest" username="ann", response="opaque""#,
            "Authorization: [redacted]",
        ),
        ("cookie=\"a=b\"; c=d\nnext", "cookie=[redacted]\nnext"),
    ]);
}

#[test]
fn escaped_quotes_close_at_their_own_level() {
    assert_clean(&[
        (
            r#"{"code": "{\"password\": \"abc\\\\\", \"user\": \"ann\"}"}"#,
            r#"{"code": "{\"password\": \"[redacted]\", \"user\": \"ann\"}"}"#,
        ),
        (
            r#"{"code": "password = \"secret\\", "next": "hello"}"#,
            r#"{"code": "password = \"[redacted]\\", "next": "hello"}"#,
        ),
        (
            r#"{\"password\": \"a\\\" b\", \"n\": 1}"#,
            r#"{\"password\": \"[redacted]\", \"n\": 1}"#,
        ),
    ]);
}

#[test]
fn every_private_key_that_starts_in_a_value_is_replaced_whole() {
    let (begin, end) = (
        "-----BEGIN RSA PRIVATE KEY-----",
        "-----END RSA PRIVATE KEY-----",
    );
    let certificate = "-----BEGIN CERTIFICATE-----";
    for first in [
        format!("{begin} {certificate}"),
        format!("{certificate} {begin}"),
        format!("{begin} Zm9v {end} {begin}"),
    ] {
        assert_eq!(
            redact(&format!("secret = \"{first}\nMIIE_SECRET_BODY\n{end}\"")),
            format!("secret = \"{MARK}\"")
        );
    }
}

#[test]
fn texts_that_cost_the_most_keep_their_result() {
    let empty = "authorization:r#\"\"#,".repeat(100);
    assert_eq!(redact(&empty), empty);
    for (count, expected) in [
        (3, "password=r###\"[redacted]"),
        (2000, "password=[redacted]"),
    ] {
        let text = format!("password=r{}{}", "#".repeat(count), "\"".repeat(count));
        assert_eq!(redact(&text), expected);
    }
    let letters = spread(LETTERS, 34, 0);
    assert_eq!(
        redact(&format!("using hf_{letters}")),
        format!("using {MARK}")
    );
}

#[test]
fn a_long_authority_is_replaced_without_looking_for_its_end() {
    let long = "a1".repeat(60);
    for (before, secret, after) in [
        ("db://ann:", long.as_str(), "@host/x"),
        (&format!("db://{long}:"), "opaque", "@host/x"),
        ("db://ann:", &long, " x"),
    ] {
        assert_eq!(
            redact(&format!("{before}{secret}{after}")),
            format!("{before}{MARK}{after}")
        );
    }
}

const NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "senha",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "accountkey",
    "privatekey",
    "secretkey",
    "credential",
    "credentials",
    "authorization",
    "cookie",
];
const SEPARATORS: &[&str] = &["=", ":", ": ", " = ", ":=", " => ", "\": ", "\\\": "];

/// Every opening of a quote, escaped by 0 to 3 backslashes.
fn openings() -> Vec<String> {
    let slashes = ["", "\\", "\\\\", "\\\\\\"];
    slashes
        .iter()
        .flat_map(|slashes| ["\"", "'", "`"].map(|quote| format!("{slashes}{quote}")))
        .collect()
}

#[test]
fn a_secret_after_any_name_separator_and_quote_never_appears() {
    let secret = spread(BASE62, 20, 0);
    let mut before: Vec<String> = vec![String::new()];
    for quote in openings() {
        for form in [
            "{q}",
            "{q}{q}{q}",
            "{q}a{q}",
            "{q}{q}",
            "a{q}",
            "a{q}b{q}",
            "{q}a{q}\\{q}",
            "b{q}",
            "br{q}",
            "x{q}",
            "f({q}",
            "f( {q}",
            "A::b(c({q} ",
            "&{q}a b ",
            "[{q}",
            "{{q}",
            "{q} ",
            "{q}a b;",
            "Bearer {q}",
            "Digest a={q}b{q}, c={q}",
        ] {
            // `&'a` is a lifetime, and `{"` after a blank starts an object.
            if !(form.starts_with('&') && quote == "'") && form != "{{q}" {
                before.push(form.replace("{q}", &quote));
            }
        }
    }
    for hashes in ["#", "##", "###"] {
        for letters in ["", "r", "br", "cr", "fr", "rf", "rb"] {
            before.push(format!("{letters}{hashes}\""));
        }
    }
    let names = NAMES.iter().flat_map(|name| {
        let flag = [format!("--{name} ")];
        let assigned = SEPARATORS
            .iter()
            .map(move |separator| format!("{name}{separator}"));
        flag.into_iter().chain(assigned)
    });
    for name in names {
        for before in &before {
            // A flag is not a header.
            if name.starts_with("--") && before.starts_with("Digest") {
                continue;
            }
            // The quote around a header ends it, as in `"Cookie: a=b" next`.
            let closes_header = name.starts_with("cookie") && before.ends_with("\" ");
            for start in ["", "\"", "x "] {
                if closes_header && start == "\"" {
                    continue;
                }
                for after in ["", "\" x", "' x", "\\\"}\"}", "\nnext"] {
                    let text = format!("{start}{name}{before}{secret}{after}");
                    let clean = redact(&text);
                    assert!(!clean.contains(&secret), "{text:?} -> {clean:?}");
                }
            }
        }
    }
}

/// Held by each test that measures time, so that they do not slow each other.
static TIMED: Mutex<()> = Mutex::new(());

fn time(text: &str) -> Duration {
    let start = Instant::now();
    std::hint::black_box(redact(text));
    start.elapsed()
}

/// Whether the longer text costs less than three times the other, by the fastest
/// of a few runs. Below the floor a busy machine weighs more than the text: linear
/// work takes tens of milliseconds at these sizes, and quadratic work seconds.
fn grows_with_the_text(short: &str, long: &str) -> bool {
    const FLOOR: Duration = Duration::from_millis(500);
    let (mut one, mut two) = (Duration::MAX, Duration::MAX);
    (0..5).any(|_| {
        two = two.min(time(long));
        two < FLOOR || {
            one = one.min(time(short));
            two < one * 3
        }
    })
}

#[test]
fn twice_the_text_costs_less_than_three_times_the_work() {
    let _alone = TIMED.lock().unwrap_or_else(PoisonError::into_inner);
    const SIZE: usize = 32 * 1024;
    let mut singles: Vec<String> = Vec::new();
    for name in NAMES {
        singles.extend(
            SEPARATORS
                .iter()
                .map(|separator| format!("{name}{separator}")),
        );
    }
    singles.extend(TOKENS.iter().map(|(prefix, ..)| (*prefix).to_string()));
    // Pairs take one name of each kind; the others are read by the same code.
    let mut pieces: Vec<String> = Vec::new();
    for name in ["token", "authorization", "cookie"] {
        pieces.extend(["=", ": "].map(|separator| format!("{name}{separator}")));
    }
    pieces.extend(openings());
    let others = [
        "r#\"\"#",
        "r#\"",
        "####",
        "\"\"\"\"",
        "''''",
        "\\",
        "-----BEGIN ",
        "bearer ",
        "digest ",
        "://",
        "--token ",
        "eyJ",
        "whsec_",
        "ghp_",
        "(",
        "&",
        "a",
        "1",
        ",",
        " ",
        "\n",
    ];
    pieces.extend(others.map(String::from));
    singles.extend(pieces.iter().cloned());

    let mut shapes: Vec<(String, String)> = Vec::new();
    for piece in &singles {
        shapes.push((String::new(), piece.clone()));
    }
    for first in &pieces {
        for second in &pieces {
            shapes.push((String::new(), format!("{first}{second}")));
        }
    }
    // Also a run of one and then a run of the other, as one value.
    for first in ["#", "\\", " ", "a", "."] {
        for second in ["\"", "\\", "\"#", "#", "\"\"\"", "password=", ". "] {
            for start in [
                "password=r",
                "password=\"",
                "token: ",
                "bearer 1",
                "ghp_",
                "://",
            ] {
                shapes.push((format!("{start}|{first}"), second.into()));
            }
        }
    }
    let build = |(start, unit): &(String, String), size: usize| match start.split_once('|') {
        Some((start, first)) => {
            let half = |unit: &str| unit.repeat(size / 2 / unit.len());
            format!("{start}{}{}", half(first), half(unit))
        }
        None => unit.repeat(size / unit.len()),
    };
    let build = &build;
    std::thread::scope(|scope| {
        for group in shapes.chunks(shapes.len().div_ceil(4)) {
            scope.spawn(move || {
                for shape in group {
                    let (one, two) = (build(shape, SIZE), build(shape, 2 * SIZE));
                    assert!(grows_with_the_text(&one, &two), "{shape:?}");
                }
            });
        }
    });
}

#[test]
fn only_lone_halves_of_a_surrogate_pair_are_replaced() {
    let cases = [
        (r#"{"\ud83d": "\ude00"}"#, r#"{"\ufffd": "\ufffd"}"#),
        (r"\uD83D\uD83D\uDE00", r"\ufffd\uD83D\uDE00"),
        (r"\ude00\ud83d", r"\ufffd\ufffd"),
        (r"\udbff\udfff \ud800\udc00", r"\udbff\udfff \ud800\udc00"),
        (r"\\ud83d \\\ud83d", r"\\ud83d \\\ufffd"),
        (r"\ud83d\n\ud7ff\ue000", r"\ufffd\n\ud7ff\ue000"),
        (r"\ud83 \ud83g \ud83", r"\ud83 \ud83g \ud83"),
        ("\\", "\\"),
        ("", ""),
    ];
    for (json, expected) in cases {
        assert_eq!(
            replace_halves(json.as_bytes()),
            expected.as_bytes(),
            "{json}"
        );
    }
}
