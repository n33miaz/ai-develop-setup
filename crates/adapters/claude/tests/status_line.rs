use ads_adapter_claude::status_line::{StatusLine, disable, enable};
use ads_core::handoff_budget::{DEFAULT_POLICY, HandoffBudget};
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
            "statusLine": {"type": "command", "command": "ads-status-line --role interactive"}
        })
    );
    assert!(edited.ends_with("\"theme\": \"dark\"\n}\n"));
}

#[test]
fn the_default_role_has_a_switch_threshold() {
    let policy = HandoffBudget::from_toml(DEFAULT_POLICY).unwrap();
    let role = policy.role(&StatusLine::default().role).unwrap();

    assert!(role.switch_tokens().is_some());
}

#[test]
fn a_status_line_set_by_something_else_is_refused() {
    let settings = StatusLine::default();
    for foreign in [
        r#"{"statusLine": {"type": "command", "command": "other"}}"#,
        r#"{"statusLine": {"type": "command", "command": "ads-status-line"}}"#,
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
        role: "headless".to_owned(),
    };
    let edited = enable("{}", &settings).unwrap().unwrap();
    assert_eq!(
        parsed(&edited)["statusLine"],
        json!({"type": "command", "command": "other-name --role headless"})
    );

    settings.command = " ".to_owned();
    assert_eq!(enable("{}", &settings), Err(KeyError::InvalidRequest));

    settings.enabled = false;
    assert_eq!(enable("{}", &settings), Ok(None));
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

#[test]
fn a_command_that_is_not_a_bare_name_is_refused() {
    let accepted: Vec<&str> = [
        "",
        " ",
        "  ads-status-line  ",
        "ads-status-line ",
        "ads-status-line --role headless",
        "ads-status-line; other",
        "ads-status-line #",
        "ads-status-line#",
        "ads-status-line&&other",
        "ads-status-line|other",
        "ads-status-line>other",
        "$(other)",
        "`other`",
        "%other%",
        "ads-status-line\nid",
        "ads-status-line\r",
        "ads-status-line\tid",
        "ads-status-line\0",
        "\"ads-status-line\"",
        "'ads-status-line'",
        "/usr/bin/ads-status-line",
        "./ads-status-line",
        "bin\\ads-status-line",
        "C:ads-status-line",
        ".",
        "..",
        ".ads-status-line",
        "-ads-status-line",
        "--role",
        "ads-státus-line",
    ]
    .into_iter()
    .filter(|command| {
        let settings = StatusLine {
            command: (*command).to_owned(),
            ..StatusLine::default()
        };
        enable("{}", &settings) != Err(KeyError::InvalidRequest)
    })
    .collect();

    assert!(accepted.is_empty(), "accepted: {accepted:?}");
}

#[test]
fn a_bare_command_name_is_written_as_given() {
    for command in ["ads-status-line", "ads_status_line", "ads-status-line.exe"] {
        let settings = StatusLine {
            command: command.to_owned(),
            ..StatusLine::default()
        };
        let edited = enable("{}", &settings).unwrap().unwrap();
        assert_eq!(
            parsed(&edited)["statusLine"]["command"],
            json!(format!("{command} --role interactive"))
        );
    }
}
