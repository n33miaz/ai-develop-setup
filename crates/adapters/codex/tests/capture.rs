use ads_adapter_codex::{CaptureError, NATIVE_EVENTS, native_events, parse};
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
    assert_eq!(event.tool, "codex");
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
    check(
        "Stop",
        json!({"last_assistant_message": null}),
        Stop,
        "",
        "",
    );
    check("SessionEnd", json!({"reason": "other"}), End, "other", "");
}

#[test]
fn tool_events_keep_the_command_only() {
    let cases = [
        (
            "Bash",
            json!({"command": "npm test"}),
            json!(SENTINEL),
            "[13 bytes left out]\nnpm test",
        ),
        (
            "Bash",
            json!({"command": "npm test"}),
            json!(""),
            "npm test",
        ),
        // The fields of a tool without a documented command are not kept.
        (
            "mcp__notes__add",
            json!({"command": SENTINEL, "file_path": SENTINEL}),
            json!({"a": 1}),
            "[27 bytes left out]",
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
fn a_patch_keeps_its_file_headers_but_not_its_lines() {
    let patch = "*** Begin Patch\n\
        *** Add File: src/new.rs\n\
        +sentinel-9f3a\n\
        +*** Add File: sentinel-9f3a\n\
        *** Update File: src/old.rs\r\n\
        *** Move to: src/moved.rs\n\
        @@ sentinel-9f3a\n\
        \u{20}*** Delete File: sentinel-9f3a\n\
        -sentinel-9f3a\n\
        *** Delete File: src/gone.rs\n\
        *** End Patch\n";
    let kept = "Add File: src/new.rs\n\
        Update File: src/old.rs\n\
        Move to: src/moved.rs\n\
        Delete File: src/gone.rs";
    // The three line breaks that join the kept headers are not patch bytes.
    let left_out = patch.len() - (kept.len() - 3) + "ok".len();
    let fields = json!({
        "tool_name": "apply_patch",
        "tool_input": {"command": patch},
        "tool_response": "ok",
    });
    let body = format!("[{left_out} bytes left out]\n{kept}");
    check(
        "PostToolUse",
        fields,
        CaptureEvent::Tool,
        "apply_patch",
        &body,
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
fn every_captured_kind_but_the_failure_has_a_native_event() {
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    assert_eq!(policy.capture.events.len(), 6);
    for kind in policy.capture.events {
        // The README says that this tool has no failure event.
        let expected = usize::from(kind != CaptureEvent::Failure);
        assert_eq!(native_events(kind).count(), expected, "{kind:?}");
    }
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
