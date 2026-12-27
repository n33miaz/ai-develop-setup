use ads_core::settings_key::{KeyError, add_key, remove_key};
use proptest::prelude::*;

const PATH: &[&str] = &["statusLine"];
const VALUE: &str = r#"{"type": "command", "command": "ads-status-line"}"#;

fn added(document: &str, path: &[&str]) -> String {
    add_key(document, path, VALUE).unwrap().unwrap()
}

#[test]
fn adding_then_removing_restores_every_byte() {
    for document in [
        "{}",
        "{ }\n",
        "{\n}\n",
        r#"{"a":1}"#,
        "{\n  \"env\": {\"X\": \"},\\\"{\"},\n  \"list\": [1, {\"b\": 2}]\n}\n",
        "{\r\n\t\"model\": \"m\"\r\n}\r\n",
        "\u{feff}{\n  \"a\": true\n}",
    ] {
        let changed = added(document, PATH);
        serde_json::from_str::<serde_json::Value>(changed.trim_start_matches('\u{feff}')).unwrap();
        assert_eq!(
            remove_key(&changed, PATH, VALUE),
            Ok(Some(document.to_owned())),
            "{document:?}"
        );
    }
}

#[test]
fn new_key_copies_the_indentation() {
    assert_eq!(
        add_key("{\n  \"a\": 1\n}", PATH, "true"),
        Ok(Some("{\n  \"statusLine\": true,\n  \"a\": 1\n}".to_owned()))
    );
}

#[test]
fn nested_key_uses_or_creates_its_parent() {
    let path = ["ui", "statusLine"];
    assert_eq!(
        add_key("{}", &path, "1"),
        Ok(Some(r#"{"ui": {"statusLine": 1}}"#.to_owned()))
    );
    let document = "{\n  \"ui\": {\n    \"theme\": \"dark\"\n  }\n}";
    let changed = added(document, &path);
    assert_eq!(
        remove_key(&changed, &path, VALUE),
        Ok(Some(document.to_owned()))
    );
    // A parent the product created stays behind, empty.
    assert_eq!(
        remove_key(&added("{}", &path), &path, VALUE),
        Ok(Some(r#"{"ui": {}}"#.to_owned()))
    );
}

#[test]
fn key_is_removed_from_any_position_after_a_tool_rewrites_the_file() {
    let value = r#"{ "command": "ads-status-line", "type": "command" }"#;
    for (document, expected) in [
        (
            format!(r#"{{"a": 1, "statusLine": {value}, "b": 2}}"#),
            r#"{"a": 1, "b": 2}"#,
        ),
        (
            format!(r#"{{"a\\": "x,{{", "statusLine" : {value}}}"#),
            r#"{"a\\": "x,{"}"#,
        ),
    ] {
        assert_eq!(
            remove_key(&document, PATH, VALUE),
            Ok(Some(expected.to_owned()))
        );
    }
}

#[test]
fn a_value_set_by_someone_else_is_never_touched() {
    let document = r#"{"statusLine": {"type": "command", "command": "other"}}"#;
    assert_eq!(add_key(document, PATH, VALUE), Err(KeyError::ForeignValue));
    assert_eq!(
        remove_key(document, PATH, VALUE),
        Err(KeyError::ForeignValue)
    );
    assert_eq!(
        add_key(r#"{"statusLine": null}"#, PATH, VALUE),
        Err(KeyError::ForeignValue)
    );
}

#[test]
fn repeating_an_operation_changes_nothing() {
    assert_eq!(add_key(&added("{}", PATH), PATH, VALUE), Ok(None));
    assert_eq!(remove_key("{}", PATH, VALUE), Ok(None));
    assert_eq!(remove_key(r#"{"ui": {}}"#, &["ui", "x"], VALUE), Ok(None));
}

#[test]
fn unexpected_documents_are_refused() {
    let nested: &[&str] = &["ui", "statusLine"];
    for (document, path, error) in [
        ("", PATH, KeyError::Unreadable),
        ("[]", PATH, KeyError::Unreadable),
        ("{\"a\": 1,}", PATH, KeyError::Unreadable),
        ("// note\n{}", PATH, KeyError::Unreadable),
        ("{} {}", PATH, KeyError::Unreadable),
        (
            r#"{"statusLine": 1, "status\u004cine": 2}"#,
            PATH,
            KeyError::DuplicateKey,
        ),
        (r#"{"ui": {}, "ui": {}}"#, nested, KeyError::DuplicateKey),
        (r#"{"ui": 3}"#, nested, KeyError::NotAnObject),
        ("{}", &[], KeyError::InvalidRequest),
    ] {
        assert_eq!(add_key(document, path, VALUE), Err(error), "{document}");
        assert_eq!(remove_key(document, path, VALUE), Err(error), "{document}");
    }
    assert_eq!(
        add_key("{}", PATH, "not json"),
        Err(KeyError::InvalidRequest)
    );
}

fn json() -> impl Strategy<Value = serde_json::Value> {
    let leaf = prop_oneof![
        any::<bool>().prop_map(serde_json::Value::from),
        any::<i64>().prop_map(serde_json::Value::from),
        any::<String>().prop_map(serde_json::Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(serde_json::Value::from),
            prop::collection::btree_map(any::<String>(), inner, 0..4)
                .prop_map(|map| serde_json::Value::Object(map.into_iter().collect())),
        ]
    })
}

proptest! {
    #[test]
    fn any_object_comes_back_unchanged(
        members in prop::collection::btree_map(any::<String>(), json(), 0..5),
        pretty in any::<bool>(),
    ) {
        prop_assume!(!members.contains_key("statusLine"));
        let document = if pretty {
            serde_json::to_string_pretty(&members).unwrap()
        } else {
            serde_json::to_string(&members).unwrap()
        };
        let changed = added(&document, PATH);
        prop_assert_eq!(remove_key(&changed, PATH, VALUE), Ok(Some(document)));
    }
}
