use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

use ads_contracts::CommonTimestampV1;
use ads_core::{
    memory_event::{MARK, MemoryEvent, cut, redact},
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

/// The value alone is the secret. Tokens are assembled here so that no file holds one.
fn standalone() -> Vec<String> {
    let filler = "a1B2".repeat(12);
    let mut all: Vec<String> = [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "sk-",
        "sk-ant-api03-",
        "sk-proj-",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "rk_test_",
        "whsec_",
        "xoxa-",
        "xoxb-",
        "xoxe-",
        "xoxp-",
        "xoxr-",
        "xoxs-",
        "xapp-",
        "AIza",
        "GOCSPX-",
        "ya29.",
        "SG.",
        "npm_",
        "pypi-AgE",
        "hf_",
        "shpat_",
        "dop_v1_",
        "AGE-SECRET-KEY-1",
    ]
    .iter()
    .map(|prefix| format!("{prefix}{filler}"))
    .collect();
    all.push(format!("AKIA{}", "A2B3".repeat(4)));
    all.push(format!("ASIA{}", "A2B3".repeat(4)));
    all.push(format!("eyJ{filler}.eyJ{filler}.{filler}"));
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
        let mut event = event("title", &format!("{padding}{before}{secret}"));
        let left_out = event.clean(&capture);
        assert_eq!(event.body.len(), 256);
        assert!(left_out > 0);
        let rest = event.body.strip_prefix(&padding).unwrap();
        let (kept, mark) = rest.split_at(rest.find('[').unwrap());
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
    const SIZE: usize = 2 * 1024 * 1024;
    std::thread::scope(|scope| {
        for unit in [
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
        ] {
            scope.spawn(move || {
                let text = unit.repeat(SIZE / unit.len());
                let start = Instant::now();
                let clean = redact(&text);
                let spent = start.elapsed();
                assert!(clean.len() <= text.len() * 3);
                assert!(spent < Duration::from_secs(20), "{unit:?} took {spent:?}");
            });
        }
    });
}
