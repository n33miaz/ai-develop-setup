use ads_adapter_claude::{CaptureError, NATIVE_EVENTS, native_events, parse};
use ads_contracts::CommonTimestampV1;
use ads_core::{
    memory_event::MemoryEvent,
    memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy},
};
use serde_json::{Value, json};

const SENTINEL: &str = "sentinel-9f3a";

fn time() -> CommonTimestampV1 {
    CommonTimestampV1::new("2026-01-02T03:04:05Z").unwrap()
}

fn run(payload: &Value) -> Result<Option<MemoryEvent>, CaptureError> {
    parse(payload.to_string().as_bytes(), time())
}

/// The payload of `name` with the common fields and those of `fields`.
fn payload(name: &str, fields: Value) -> Value {
    let mut payload = json!({
        "session_id": "session-1",
        "transcript_path": "/dev/app/transcript.jsonl",
        "cwd": "/dev/app",
        "hook_event_name": name,
    });
    let object = payload.as_object_mut().unwrap();
    object.extend(fields.as_object().unwrap().clone());
    payload
}

#[track_caller]
fn check(name: &str, fields: Value, kind: CaptureEvent, title: &str, body: &str) {
    let event = run(&payload(name, fields)).unwrap().unwrap();
    assert_eq!(event.tool, "claude");
    assert_eq!(event.session_id, "session-1");
    assert_eq!(event.time, time());
    assert_eq!(event.folder, "/dev/app");
    assert_eq!(event.kind, kind);
    assert_eq!(event.title, title);
    assert_eq!(event.body, body);
}

#[test]
fn each_session_event_is_mapped() {
    use CaptureEvent::{End, Prompt, Start, Stop};
    check(
        "SessionStart",
        json!({"source": "resume"}),
        Start,
        "resume",
        "",
    );
    check(
        "UserPromptSubmit",
        json!({"prompt": "add a test"}),
        Prompt,
        "",
        "add a test",
    );
    check(
        "Stop",
        json!({"stop_hook_active": false, "last_assistant_message": "Done."}),
        Stop,
        "",
        "Done.",
    );
    check("SessionEnd", json!({"reason": "logout"}), End, "logout", "");
}

#[test]
fn tool_events_keep_the_command_or_the_path_only() {
    let cases = [
        (
            "Bash",
            json!({"command": "npm test", "description": SENTINEL}),
            json!({"stdout": SENTINEL}),
            "[26 bytes left out]\nnpm test",
        ),
        (
            "PowerShell",
            json!({"command": "Get-Date"}),
            json!(null),
            "Get-Date",
        ),
        (
            "Write",
            json!({"file_path": "/dev/app/a.txt", "content": SENTINEL}),
            json!(""),
            "[13 bytes left out]\n/dev/app/a.txt",
        ),
        (
            "Edit",
            json!({"file_path": "/dev/app/a.txt", "old_string": SENTINEL, "new_string": "é"}),
            json!(""),
            "[15 bytes left out]\n/dev/app/a.txt",
        ),
        (
            "Read",
            json!({"file_path": "/dev/app/a.txt", "limit": 50}),
            json!(SENTINEL),
            "[15 bytes left out]\n/dev/app/a.txt",
        ),
        // The fields of a tool without a documented command or file path are not kept.
        (
            "mcp__notes__add",
            json!({"command": SENTINEL, "file_path": SENTINEL}),
            json!(null),
            "[26 bytes left out]",
        ),
        ("Bash", json!(SENTINEL), json!(null), "[13 bytes left out]"),
        (
            "Bash",
            json!({"command": 7}),
            json!(null),
            "[1 bytes left out]",
        ),
    ];
    for (tool, input, response, body) in cases {
        let fields = json!({"tool_name": tool, "tool_input": input, "tool_response": response});
        check("PostToolUse", fields, CaptureEvent::Tool, tool, body);
    }
}

#[test]
fn a_failed_tool_keeps_the_exit_code_but_not_the_output() {
    let cases = [
        (
            "Exit code 1\nsentinel-9f3a",
            "[14 bytes left out]\nnpm test\nExit code 1",
        ),
        ("Exit code 127", "npm test\nExit code 127"),
        ("Exit code sentinel-9f3a", "[23 bytes left out]\nnpm test"),
        (SENTINEL, "[13 bytes left out]\nnpm test"),
    ];
    for (error, body) in cases {
        let fields =
            json!({"tool_name": "Bash", "tool_input": {"command": "npm test"}, "error": error});
        check(
            "PostToolUseFailure",
            fields,
            CaptureEvent::Failure,
            "Bash",
            body,
        );
    }
}

#[test]
fn a_failed_turn_does_not_pass_its_error_as_assistant_text() {
    let fields = json!({
        "error": "rate_limit",
        "error_details": "429",
        "last_assistant_message": SENTINEL,
    });
    let body = "[16 bytes left out]";
    check(
        "StopFailure",
        fields,
        CaptureEvent::Failure,
        "rate_limit",
        body,
    );
}

#[test]
fn assistant_text_comes_only_from_the_stop_event() {
    for (name, _) in NATIVE_EVENTS.iter().filter(|(name, _)| *name != "Stop") {
        let fields = json!({"last_assistant_message": SENTINEL});
        let event = run(&payload(name, fields)).unwrap().unwrap();
        assert!(!event.body.contains(SENTINEL), "{name}");
    }
}

#[test]
fn every_captured_kind_has_a_native_event() {
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    assert_eq!(policy.capture.events.len(), 6);
    for kind in policy.capture.events {
        assert!(native_events(kind).next().is_some(), "{kind:?}");
    }
    let failure: Vec<_> = native_events(CaptureEvent::Failure).collect();
    assert_eq!(
        failure,
        ["PostToolUse", "PostToolUseFailure", "StopFailure"]
    );
    let tool: Vec<_> = native_events(CaptureEvent::Tool).collect();
    assert_eq!(tool, ["PostToolUse"]);
}

#[test]
fn extra_fields_are_ignored() {
    let fields = json!({"prompt": "add a test", "new_field": {"deep": [1, null, SENTINEL]}});
    check(
        "UserPromptSubmit",
        fields,
        CaptureEvent::Prompt,
        "",
        "add a test",
    );
}

#[test]
fn an_event_that_is_not_captured_gives_none() {
    for name in ["PreToolUse", "SubagentStop", "stop", "Unheard", ""] {
        assert!(run(&payload(name, json!({}))).unwrap().is_none(), "{name}");
    }
    let unnamed = json!({"session_id": "session-1", "cwd": "/dev/app"});
    assert!(run(&unnamed).unwrap().is_none());
}

#[test]
fn a_missing_folder_stays_empty() {
    for cwd in [json!(null), json!(7)] {
        let event = run(&payload("Stop", json!({"cwd": cwd}))).unwrap().unwrap();
        assert_eq!(event.folder, "");
        assert_eq!(event.body, "");
    }
    let mut absent = payload("Stop", json!({"workspace_roots": ["/dev/other"]}));
    absent.as_object_mut().unwrap().remove("cwd");
    assert_eq!(run(&absent).unwrap().unwrap().folder, "");
}

#[test]
fn a_payload_without_a_session_is_an_error() {
    for id in [json!(null), json!(""), json!("  "), json!(7)] {
        let fields = json!({"session_id": id, "last_assistant_message": SENTINEL});
        let error = run(&payload("Stop", fields)).unwrap_err();
        assert_eq!(error, CaptureError::MissingSession);
    }
    for text in ["{}", "[]", "null", "7"] {
        let error = parse(text.as_bytes(), time()).unwrap_err();
        assert_eq!(error, CaptureError::MissingSession, "{text}");
    }
}

#[test]
fn invalid_json_is_an_error() {
    let truncated = format!("{{\"session_id\": \"{SENTINEL}");
    let nested = "[".repeat(2 * 1024 * 1024);
    let inputs: [&[u8]; 5] = [
        b"",
        b" ",
        b"{\"session_id\": \"\xff\"}",
        truncated.as_bytes(),
        nested.as_bytes(),
    ];
    for input in inputs {
        assert_eq!(parse(input, time()).unwrap_err(), CaptureError::InvalidJson);
    }
}

#[test]
fn errors_do_not_show_the_payload() {
    let inputs = [
        format!("{{\"session_id\": \"{SENTINEL}\", {SENTINEL}}}"),
        format!("\"{SENTINEL}\""),
        json!({"hook_event_name": SENTINEL, "cwd": SENTINEL}).to_string(),
    ];
    for input in inputs {
        let error = parse(input.as_bytes(), time()).unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(SENTINEL), "{shown}");
        assert!(std::error::Error::source(&error).is_none());
    }
}

#[test]
fn a_payload_of_two_mebibytes_is_parsed() {
    let text = "a".repeat(2 * 1024 * 1024);
    let prompt = run(&payload("UserPromptSubmit", json!({"prompt": text})));
    assert_eq!(prompt.unwrap().unwrap().body.len(), text.len());

    let fields =
        json!({"tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_response": text});
    let tool = run(&payload("PostToolUse", fields)).unwrap().unwrap();
    assert_eq!(tool.body, "[2097152 bytes left out]\nls");
}

#[test]
fn the_left_out_note_survives_the_cut() {
    let capture = MemoryLayersPolicy::from_toml(DEFAULT_POLICY)
        .unwrap()
        .capture;
    let command = "a".repeat(capture.max_body_bytes as usize);
    let fields =
        json!({"tool_name": "Bash", "tool_input": {"command": command}, "tool_response": "ok"});
    let mut event = run(&payload("PostToolUse", fields)).unwrap().unwrap();
    assert!(event.clean(&capture) > 0);
    assert!(event.body.starts_with("[2 bytes left out]\naaa"));
}

/// The body of a prompt event whose `prompt` is this JSON text, between the quotes.
fn prompt_body(json_text: &str) -> Result<String, CaptureError> {
    let raw = format!(
        r#"{{"session_id":"session-1","hook_event_name":"UserPromptSubmit","prompt":"{json_text}"}}"#
    );
    parse(raw.as_bytes(), time()).map(|event| event.unwrap().body)
}

#[test]
fn half_of_a_surrogate_pair_does_not_lose_the_event() {
    let cases = [
        (r"cut \ud83d", "cut \u{fffd}"),
        (r"\ude00 cut", "\u{fffd} cut"),
        (r"\uD83D\uD83D\uDE00", "\u{fffd}\u{1f600}"),
        (r"\ude00\ud83d", "\u{fffd}\u{fffd}"),
        (r"\ud83d\u0041", "\u{fffd}A"),
        // The full pair and the escaped backslash stay next to a half that is replaced.
        (r"\ud83d\ude00 \ud83d", "\u{1f600} \u{fffd}"),
        (r"\\ud83d \ud83d", "\\ud83d \u{fffd}"),
        (r"\\\ud83d", "\\\u{fffd}"),
    ];
    for (json_text, body) in cases {
        assert_eq!(prompt_body(json_text).as_deref(), Ok(body), "{json_text}");
    }
}

#[test]
fn full_pairs_and_escaped_backslashes_are_kept() {
    assert_eq!(prompt_body(r"\ud83d\ude00").unwrap(), "\u{1f600}");
    assert_eq!(prompt_body(r"\\ud83d").unwrap(), "\\ud83d");
}

#[test]
fn half_of_a_surrogate_pair_in_an_ignored_field_or_key_is_accepted() {
    let raw = br#"{"session_id":"session-1","hook_event_name":"PostToolUse","tool_name":"Bash",
        "tool_input":{"command":"ls"},"tool_response":{"\ud83d":"x\ud83d"}}"#;
    let event = parse(raw, time()).unwrap().unwrap();
    assert_eq!(event.body, "[4 bytes left out]\nls");
}

#[test]
fn text_invalid_for_another_reason_stays_invalid() {
    for json_text in [
        r"\ud83d \x",
        r"\ud83",
        r"\ud83g",
        r"\ud83d\",
        "\\ud83d\n",
        r#"\ud83d" x"#,
    ] {
        let error = prompt_body(json_text).unwrap_err();
        assert_eq!(error, CaptureError::InvalidJson, "{json_text}");
    }
}

#[test]
fn a_failed_call_reported_as_a_tool_event_is_a_failure() {
    use CaptureEvent::{Failure, Tool};
    let cases = [
        (
            json!("Exit code 1\nboom"),
            Failure,
            "[5 bytes left out]\nnpm test\nExit code 1",
        ),
        (json!("Exit code 127"), Failure, "npm test\nExit code 127"),
        (
            json!("Exit code 0\nok"),
            Tool,
            "[14 bytes left out]\nnpm test",
        ),
        (
            json!("Exit code 00\nok"),
            Tool,
            "[15 bytes left out]\nnpm test",
        ),
        (json!("Exit code +0"), Tool, "[12 bytes left out]\nnpm test"),
        (json!("Exit code -1"), Failure, "npm test\nExit code -1"),
        (
            json!("boom\nExit code 1"),
            Tool,
            "[16 bytes left out]\nnpm test",
        ),
        (
            json!("Exit code one"),
            Tool,
            "[13 bytes left out]\nnpm test",
        ),
        (
            json!({"stdout": "Exit code 1"}),
            Tool,
            "[11 bytes left out]\nnpm test",
        ),
    ];
    for (response, kind, body) in cases {
        let fields = json!({
            "tool_name": "Bash",
            "tool_input": {"command": "npm test"},
            "tool_response": response,
        });
        check("PostToolUse", fields, kind, "Bash", body);
    }
}
