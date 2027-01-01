use ads_adapter_antigravity::status_line::{StatusLine, disable, enable};
use ads_core::settings_key::KeyError;
use serde_json::{Value, json};

const DOCUMENT: &str = "{\n  \"theme\": \"dark\"\n}\n";

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn default_settings_add_only_the_documented_key() {
    let edited = enable(DOCUMENT, &StatusLine::default()).unwrap().unwrap();

    assert_eq!(
        parsed(&edited),
        json!({
            "theme": "dark",
            "statusLine": {
                "type": "command",
                "command": "ads-status-line --role interactive",
                "stack_with_default": true
            }
        })
    );
    assert!(edited.ends_with("\"theme\": \"dark\"\n}\n"));
}

#[test]
fn a_status_line_set_by_something_else_is_refused() {
    let settings = StatusLine::default();
    for foreign in [
        r#"{"statusLine": {"type": "command", "command": "other"}}"#,
        r#"{"statusLine": {"command": "ads-status-line", "enabled": false}}"#,
        r#"{"statusLine": null}"#,
    ] {
        assert_eq!(enable(foreign, &settings), Err(KeyError::ForeignValue));
        assert_eq!(
            disable(foreign, &settings.value()),
            Err(KeyError::ForeignValue)
        );
    }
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
fn each_setting_changes_what_is_written() {
    let mut settings = StatusLine {
        enabled: true,
        command: "other-name".to_owned(),
        stack_with_default: false,
        role: "headless".to_owned(),
    };
    let edited = enable("{}", &settings).unwrap().unwrap();
    assert_eq!(
        parsed(&edited)["statusLine"],
        json!({
            "type": "command",
            "command": "other-name --role headless",
            "stack_with_default": false
        })
    );

    settings.command = " ".to_owned();
    assert_eq!(enable("{}", &settings), Err(KeyError::InvalidRequest));

    settings.enabled = false;
    assert_eq!(enable("{}", &settings), Ok(None));
}

#[test]
fn rejects_commands_that_are_not_bare_names() {
    let mut settings = StatusLine::default();
    for command in [
        "ads-status-line; other",
        "ads-status-line && evil",
        "ads-status-line #",
        "ads-status-line\nid",
        "ads-status-line --flag",
        "  ads-status-line  ",
        "ads-status-line'",
        "\"ads-status-line\"",
        "dir/ads-status-line",
        "dir\\ads-status-line",
        ".",
        "..",
        "-ads-status-line",
    ] {
        settings.command = command.to_owned();
        assert_eq!(
            enable("{}", &settings),
            Err(KeyError::InvalidRequest),
            "accepted command {command:?}"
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
