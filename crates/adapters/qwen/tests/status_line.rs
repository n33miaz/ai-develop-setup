use ads_adapter_qwen::status_line::{StatusLine, disable, enable};
use ads_core::settings_key::KeyError;
use serde_json::{Value, json};

const DOCUMENT: &str = "{\n  \"ui\": {\n    \"theme\": \"dark\"\n  }\n}\n";

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn default_settings_add_only_the_documented_key() {
    let edited = enable(DOCUMENT, &StatusLine::default()).unwrap().unwrap();

    assert_eq!(
        parsed(&edited),
        json!({"ui": {
            "theme": "dark",
            "statusLine": {"type": "command", "command": "ads-status-line --role interactive"}
        }})
    );
    assert!(edited.ends_with("\"theme\": \"dark\"\n  }\n}\n"));
}

#[test]
fn a_status_line_set_by_something_else_is_refused() {
    let settings = StatusLine::default();
    for foreign in [
        r#"{"ui": {"statusLine": {"type": "command", "command": "other"}}}"#,
        r#"{"ui": {"statusLine": {"type": "preset", "items": ["context-used"]}}}"#,
        r#"{"ui": {"statusLine": {"type": "command", "command": "ads-status-line", "refreshInterval": 5}}}"#,
        r#"{"ui": {"statusLine": null}}"#,
    ] {
        assert_eq!(enable(foreign, &settings), Err(KeyError::ForeignValue));
        assert_eq!(
            disable(foreign, &settings.value()),
            Err(KeyError::ForeignValue)
        );
    }
    assert_eq!(
        enable(r#"{"ui": true}"#, &settings),
        Err(KeyError::NotAnObject)
    );
}

#[test]
fn enabling_twice_writes_once_and_undo_restores_the_document() {
    let settings = StatusLine::default();
    let edited = enable(DOCUMENT, &settings).unwrap().unwrap();

    assert_eq!(enable(&edited, &settings), Ok(None));
    assert_eq!(
        disable(&edited, &settings.value()),
        Ok(Some(DOCUMENT.to_owned()))
    );
    assert_eq!(disable(DOCUMENT, &settings.value()), Ok(None));
}

#[test]
fn undo_keeps_the_parent_it_had_to_create() {
    let settings = StatusLine::default();
    let edited = enable("{}", &settings).unwrap().unwrap();

    let undone = disable(&edited, &settings.value()).unwrap().unwrap();

    assert_eq!(parsed(&undone), json!({"ui": {}}));
}

#[test]
fn each_setting_changes_what_is_written() {
    let mut settings = StatusLine {
        enabled: true,
        command: "other-name".to_owned(),
        role: "headless".to_owned(),
    };
    let edited = enable("{}", &settings).unwrap().unwrap();
    assert_eq!(
        parsed(&edited)["ui"]["statusLine"],
        json!({"type": "command", "command": "other-name --role headless"})
    );

    settings.command = " ".to_owned();
    assert_eq!(enable("{}", &settings), Err(KeyError::InvalidRequest));

    settings.enabled = false;
    assert_eq!(enable("{}", &settings), Ok(None));
}

#[test]
fn command_must_be_a_bare_cross_shell_name() {
    for command in [
        "ads-status-line; other",
        "ads-status-line && evil",
        "ads-status-line #",
        "ads-status-line\nid",
        "ads-status-line\tflag",
        "ads-status-line --flag",
        "  ads-status-line  ",
        "'ads-status-line'",
        "\"ads-status-line\"",
        "dir/ads-status-line",
        "dir\\ads-status-line",
        ".",
        "..",
        "-ads-status-line",
        "_ads-status-line",
    ] {
        let settings = StatusLine {
            enabled: true,
            command: command.to_owned(),
            ..StatusLine::default()
        };
        assert_eq!(
            enable("{}", &settings),
            Err(KeyError::InvalidRequest),
            "accepted invalid command {command:?}"
        );
    }
}

#[test]
fn a_role_outside_the_handoff_budget_is_refused() {
    for role in ["", "unknown", "interactive; other"] {
        let settings = StatusLine {
            role: role.to_owned(),
            ..StatusLine::default()
        };
        assert_eq!(enable("{}", &settings), Err(KeyError::InvalidRequest));
    }
}
