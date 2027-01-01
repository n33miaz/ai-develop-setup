use ads_adapter_copilot::status_line::{StatusLine, disable, enable};
use ads_core::settings_key::KeyError;

const DOCUMENT: &str =
    "{\n  \"theme\": \"auto\",\n  \"footer\": {\n    \"showBranch\": false\n  }\n}\n";

#[test]
fn default_settings_add_only_the_documented_key() {
    let edited = enable(DOCUMENT, &StatusLine::default()).unwrap().unwrap();

    assert_eq!(
        edited,
        DOCUMENT.replace(
            "\"footer\": {",
            "\"footer\": {\n    \"showContextWindow\": true,"
        )
    );
}

#[test]
fn a_value_set_by_something_else_is_refused() {
    for foreign in ["false", "\"true\"", "null"] {
        let document = format!("{{\"footer\": {{\"showContextWindow\": {foreign}}}}}");
        assert_eq!(
            enable(&document, &StatusLine::default()),
            Err(KeyError::ForeignValue)
        );
        assert_eq!(disable(&document), Err(KeyError::ForeignValue));
    }
}

#[test]
fn enabling_twice_writes_once_and_undo_restores_the_document() {
    let settings = StatusLine::default();
    for document in [DOCUMENT.to_owned(), DOCUMENT.replace('\n', "\r\n")] {
        let edited = enable(&document, &settings).unwrap().unwrap();

        assert_eq!(enable(&edited, &settings), Ok(None));
        assert_eq!(disable(&edited), Ok(Some(document.clone())));
        assert_eq!(disable(&document), Ok(None));
    }
}

#[test]
fn undo_leaves_the_footer_object_it_had_to_create() {
    let edited = enable("{}", &StatusLine::default()).unwrap().unwrap();

    assert_eq!(edited, "{\"footer\": {\"showContextWindow\": true}}");
    assert_eq!(disable(&edited), Ok(Some("{\"footer\": {}}".to_owned())));
}

#[test]
fn a_document_the_editor_cannot_keep_intact_is_refused() {
    let settings = StatusLine::default();
    for (document, error) in [
        ("// mine\n{}", KeyError::Unreadable),
        ("{\"footer\": true}", KeyError::NotAnObject),
    ] {
        assert_eq!(enable(document, &settings), Err(error));
        assert_eq!(disable(document), Err(error));
    }
}

#[test]
fn the_disabled_setting_writes_nothing() {
    let settings = StatusLine { enabled: false };

    assert_eq!(enable(DOCUMENT, &settings), Ok(None));
}
