use ads_core::settings_key::KeyError;
use ads_core::settings_key_toml::{add_key, remove_key};

const PATH: &[&str] = &["tui", "status_line"];
const ITEMS: &str = r#"["context-used", "context-window-size"]"#;

fn added(document: &str) -> String {
    add_key(document, PATH, ITEMS)
        .expect("accepted")
        .expect("changed")
}

/// Adding only inserts one line, and undoing gives the original bytes back.
fn assert_round_trip(document: &str, expected: &str) {
    let with = added(document);
    assert_eq!(with, expected);
    assert_eq!(
        remove_key(&with, PATH, ITEMS),
        Ok(Some(document.to_owned()))
    );
}

#[test]
fn key_goes_under_an_existing_table_header() {
    assert_round_trip(
        "# mine\nmodel = \"m\"\n\n[tui] # ui\ntheme = \"dark\"\n\n[other]\na = 1\n",
        &format!(
            "# mine\nmodel = \"m\"\n\n[tui] # ui\nstatus_line = {ITEMS}\ntheme = \"dark\"\n\n[other]\na = 1\n"
        ),
    );
}

#[test]
fn missing_table_becomes_a_dotted_key_at_the_top() {
    for document in [
        "",
        "model = \"m\"\n[other]\na = 1\n",
        "[tui.sub]\na = 1\n",
        "tui.theme = \"dark\"\n",
    ] {
        assert_round_trip(document, &format!("tui.status_line = {ITEMS}\n{document}"));
    }
}

#[test]
fn byte_order_mark_and_line_endings_are_kept() {
    assert_round_trip(
        "\u{feff}[tui]\r\na = 1\r\n",
        &format!("\u{feff}[tui]\r\nstatus_line = {ITEMS}\r\na = 1\r\n"),
    );
    assert_eq!(added("[tui]"), format!("[tui]\nstatus_line = {ITEMS}\n"));
}

#[test]
fn text_that_looks_like_a_header_inside_a_string_is_left_alone() {
    let document = "note = \"\"\"\n[tui]\n\"\"\"\n[tui]\n";
    assert_round_trip(document, &format!("{document}status_line = {ITEMS}\n"));
}

#[test]
fn same_value_is_no_change_and_another_value_is_refused() {
    let same = "[tui]\nstatus_line = ['context-used', 'context-window-size']\n";
    assert_eq!(add_key(same, PATH, ITEMS), Ok(None));
    for foreign in [
        "[tui]\nstatus_line = [\"model\"]\n",
        "tui.status_line = false\n",
    ] {
        assert_eq!(add_key(foreign, PATH, ITEMS), Err(KeyError::ForeignValue));
        assert_eq!(
            remove_key(foreign, PATH, ITEMS),
            Err(KeyError::ForeignValue)
        );
    }
}

#[test]
fn undo_handles_a_value_the_tool_reformatted() {
    let document = "[tui]\nstatus_line = [\n  \"context-used\", # used\n  \"context-window-size\",\n]\na = 1\n";
    assert_eq!(
        remove_key(document, PATH, ITEMS),
        Ok(Some("[tui]\na = 1\n".to_owned()))
    );
}

#[test]
fn undo_keeps_comments_and_neighbors_that_mention_the_key() {
    let document = format!("[tui]\n# status_line\nstatus_line_x = 1\nstatus_line = {ITEMS}\n");
    assert_eq!(
        remove_key(&document, PATH, ITEMS),
        Ok(Some("[tui]\n# status_line\nstatus_line_x = 1\n".to_owned()))
    );
    assert_eq!(remove_key("[tui]\na = 1\n", PATH, ITEMS), Ok(None));
}

#[test]
fn documents_and_layouts_that_cannot_be_edited_are_refused() {
    let cases = [
        ("[tui\n", KeyError::Unreadable),
        ("[tui]\na = 1\na = 2\n", KeyError::Unreadable),
        ("tui = 1\n", KeyError::NotAnObject),
        ("[[tui]]\n", KeyError::NotAnObject),
        ("tui = { a = 1 }\n", KeyError::UnsupportedLayout),
    ];
    for (document, error) in cases {
        assert_eq!(add_key(document, PATH, ITEMS), Err(error), "{document}");
    }
    let inline = format!("tui = {{ a = 1, status_line = {ITEMS} }}\n");
    assert_eq!(
        remove_key(&inline, PATH, ITEMS),
        Err(KeyError::UnsupportedLayout)
    );
}

#[test]
fn requests_that_could_write_more_than_one_key_are_refused() {
    for (path, value) in [
        (PATH, "1\nother = 2"),
        (PATH, ""),
        (&[] as &[&str], "1"),
        (&["a.b"], "1"),
        (&[""], "1"),
    ] {
        assert_eq!(add_key("", path, value), Err(KeyError::InvalidRequest));
    }
}

#[test]
fn undo_keeps_a_table_header_whose_comment_mentions_the_key() {
    let kept = "[tui] # status_line\r\n# keep this note\r\n";
    let document = format!("{kept}status_line = {ITEMS}\r\n");
    assert_eq!(
        remove_key(&document, PATH, ITEMS),
        Ok(Some(kept.to_owned()))
    );
}

#[test]
fn undo_never_starts_on_the_end_of_an_earlier_value() {
    let kept =
        "[tui]\nnotifications = [\n  \"x\",\n] # shown above the status_line\n# keep this note\n";
    let document =
        format!("{kept}status_line = [\n  \"context-used\",\n  \"context-window-size\",\n]\n");
    assert_eq!(
        remove_key(&document, PATH, ITEMS),
        Ok(Some(kept.to_owned()))
    );
}
