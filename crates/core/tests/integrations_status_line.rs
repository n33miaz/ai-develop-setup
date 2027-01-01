use ads_core::integrations::{
    Blocker, DEFAULT_REGISTRY, EnableRequest, HandReview, NO_REMOTE_DATA, Registry, ScanOutcome,
    StatusLineEnable, disable_status_line, enable_status_line,
};
use ads_core::settings_key::KeyError;

const VALUE: &str = r#"{"type": "command", "command": "example-status-line"}"#;
const DOCUMENT: &str = "{\r\n  \"model\": \"m\",\r\n  \"env\": {\"A\": \"1\"}\r\n}\r\n";

fn registry() -> Registry {
    let pinned = DEFAULT_REGISTRY.replace("pinned_version = \"\"", "pinned_version = \"1.0.0\"");
    Registry::parse(&pinned).unwrap()
}

fn request(id: &str) -> EnableRequest<'_> {
    EnableRequest {
        id,
        wants_enabled: true,
        tool_is_claude: true,
        work_folders: &["C:/work/repo"],
        restricted_folders: &[],
        scan: ScanOutcome::Safe {
            integration: id.into(),
            version: "1.0.0".into(),
        },
        hand_review: Some(HandReview {
            integration: id.into(),
            version: "1.0.0".into(),
        }),
        existing_status_line: false,
        enabled: &[],
        acknowledged: accepted(id),
    }
}

/// The catalog statement of `id`, as a user who accepted it would send it back.
fn accepted(id: &str) -> &'static [String] {
    let registry = registry();
    let item = registry.get(id).unwrap();
    [&item.remote_data, &item.telemetry, &item.maintenance_notice]
        .into_iter()
        .filter(|text| !text.is_empty() && *text != NO_REMOTE_DATA)
        .cloned()
        .collect::<Vec<_>>()
        .leak()
}

fn enable(request: &EnableRequest<'_>, document: &str) -> Result<StatusLineEnable, KeyError> {
    enable_status_line(&registry(), request, document, VALUE)
}

#[test]
fn enabling_then_disabling_restores_every_byte() {
    for id in ["ccstatusline", "claude-hud"] {
        for document in ["{}", DOCUMENT, "\u{feff}{\n  \"a\": true\n}\n"] {
            let Ok(StatusLineEnable::Enable {
                document: Some(changed),
                ..
            }) = enable(&request(id), document)
            else {
                panic!("{id} should change {document:?}");
            };
            assert_ne!(changed, document);
            assert_eq!(
                disable_status_line(&changed, VALUE),
                Ok(Some(document.to_owned()))
            );
        }
    }
}

#[test]
fn a_blocked_or_unrequested_integration_returns_no_document() {
    let mut unscanned = request("ccstatusline");
    unscanned.scan = ScanOutcome::NotRun;
    assert_eq!(
        enable(&unscanned, DOCUMENT),
        Ok(StatusLineEnable::Blocked(vec![Blocker::ScanNotRun]))
    );
    let mut off = request("ccstatusline");
    off.wants_enabled = false;
    // Not even read: a fresh setup cannot fail on the user's file.
    assert_eq!(enable(&off, "not json"), Ok(StatusLineEnable::Off));
}

#[test]
fn a_status_line_found_in_the_document_blocks() {
    let document = r#"{"statusLine": {"type": "command", "command": "mine"}}"#;
    assert_eq!(
        enable(&request("claude-hud"), document),
        Ok(StatusLineEnable::Blocked(vec![Blocker::ExistingStatusLine]))
    );
    assert_eq!(
        disable_status_line(document, VALUE),
        Err(KeyError::ForeignValue)
    );
}

#[test]
fn a_value_already_there_is_not_claimed() {
    let document = format!(r#"{{"statusLine": {VALUE}}}"#);
    assert!(matches!(
        enable(&request("claude-hud"), &document),
        Ok(StatusLineEnable::Enable { document: None, .. })
    ));
}

#[test]
fn other_integrations_never_write_the_status_line() {
    assert_eq!(
        enable(&request("context7"), DOCUMENT),
        Ok(StatusLineEnable::Blocked(vec![Blocker::NotStatusLine]))
    );
}

#[test]
fn an_unreadable_document_is_refused() {
    assert_eq!(
        enable(&request("claude-hud"), "// comment\n{}"),
        Err(KeyError::Unreadable)
    );
}
