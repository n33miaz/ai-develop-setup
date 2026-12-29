use ads_adapter_codex::status_line::{StatusLine, disable, enable};
use ads_core::settings_key::KeyError;

const DOCUMENT: &str = "model = \"example\"\n\n[tui]\nanimations = false # keep\n";

#[test]
fn default_settings_add_only_the_documented_key() {
    let edited = enable(DOCUMENT, &StatusLine::default()).unwrap().unwrap();

    assert_eq!(
        edited,
        "model = \"example\"\n\n[tui]\n\
         status_line = [\"model-with-reasoning\", \"context-used\", \"context-window-size\", \"current-dir\"]\n\
         animations = false # keep\n"
    );
}

#[test]
fn a_status_line_set_by_something_else_is_refused() {
    let settings = StatusLine::default();
    for foreign in [
        "[tui]\nstatus_line = [\"git-branch\"]\n",
        "[tui]\nstatus_line = []\n",
        "tui.status_line = [\"context-used\"]\n",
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
    for document in [
        DOCUMENT.to_owned(),
        DOCUMENT.replace('\n', "\r\n"),
        String::new(),
    ] {
        let edited = enable(&document, &settings).unwrap().unwrap();

        assert_eq!(enable(&edited, &settings), Ok(None));
        assert_eq!(
            disable(&edited, &settings.value()),
            Ok(Some(document.clone()))
        );
        assert_eq!(disable(&document, &settings.value()), Ok(None));
    }
}

#[test]
fn undo_accepts_the_written_value_reformatted_over_several_lines() {
    let written = StatusLine::default().value();
    let rewritten = "[tui]\nstatus_line = [\n  \"model-with-reasoning\",\n  \"context-used\",\n  \
                     \"context-window-size\",\n  \"current-dir\",\n]\n";

    assert_eq!(disable(rewritten, &written), Ok(Some("[tui]\n".to_owned())));
}

#[test]
fn each_setting_changes_what_is_written() {
    let mut settings = StatusLine {
        enabled: true,
        items: vec!["context-used".to_owned()],
    };
    assert_eq!(
        enable("", &settings),
        Ok(Some("tui.status_line = [\"context-used\"]\n".to_owned()))
    );

    for invalid in [vec![], vec![" ".to_owned()]] {
        settings.items = invalid;
        assert_eq!(enable("", &settings), Err(KeyError::InvalidRequest));
    }

    settings.enabled = false;
    assert_eq!(enable("", &settings), Ok(None));
}
