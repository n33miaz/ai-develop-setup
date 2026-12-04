use super::*;
use crate::supervisor::tests::{TestDir, open_to_everyone};
use std::fs;

const FILE: &str = "journal.jsonl";

fn private(dir: &TestDir) -> ControlDir {
    open(&dir.0).unwrap()
}

fn line(step: &str) -> String {
    format!("{{\"schema_version\":1,\"step\":\"{step}\"}}\n")
}

/// Writes `content` as a private journal and expects both reading and appending to refuse it
/// without changing it.
fn assert_refused(content: &[u8], reason: &str) {
    let dir = TestDir::new();
    let folder = private(&dir);
    folder.publish(FILE, content).unwrap();

    for error in [
        completed(&folder, FILE).unwrap_err(),
        append(&folder, FILE, "next").unwrap_err(),
    ] {
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
    }
    assert_eq!(fs::read(dir.0.join(FILE)).unwrap(), content);
}

#[test]
fn creates_a_missing_journal_folder_private() {
    let dir = TestDir::new();
    let folder = dir.0.join("state");

    append(&open(&folder).unwrap(), FILE, "layout").unwrap();

    assert_eq!(
        completed(&open(&folder).unwrap(), FILE).unwrap(),
        ["layout"]
    );
}

#[test]
fn appends_one_line_per_step_and_reads_them_back() {
    let dir = TestDir::new();
    let folder = private(&dir);
    assert!(completed(&folder, FILE).unwrap().is_empty());
    assert!(!dir.0.join(FILE).exists());

    append(&folder, FILE, "layout").unwrap();
    append(&folder, FILE, "shortcuts").unwrap();

    assert_eq!(completed(&folder, FILE).unwrap(), ["layout", "shortcuts"]);
    assert_eq!(
        fs::read_to_string(dir.0.join(FILE)).unwrap(),
        line("layout") + &line("shortcuts")
    );
    folder.open_private_file(FILE).unwrap();
}

#[test]
fn a_rerun_skips_completed_steps_and_keeps_plan_order() {
    let dir = TestDir::new();
    let plan = ["verify", "layout", "shortcuts", "first-run"];
    append(&private(&dir), FILE, "layout").unwrap();
    append(&private(&dir), FILE, "verify").unwrap();

    let folder = private(&dir);
    let left = remaining(&plan, &completed(&folder, FILE).unwrap());
    assert_eq!(left, ["shortcuts", "first-run"]);
    for step in left {
        append(&folder, FILE, step).unwrap();
    }

    assert!(remaining(&plan, &completed(&folder, FILE).unwrap()).is_empty());
}

#[test]
fn recording_a_step_again_changes_nothing() {
    let dir = TestDir::new();
    let folder = private(&dir);
    append(&folder, FILE, "layout").unwrap();

    append(&folder, FILE, "layout").unwrap();

    assert_eq!(
        fs::read_to_string(dir.0.join(FILE)).unwrap(),
        line("layout")
    );
    let error = append(&folder, FILE, "").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn recording_a_duplicate_propagates_sync_errors() {
    let error = io::Error::new(io::ErrorKind::Other, "duplicate sync failed");
    let result = super::sync_duplicate(|| Err(error));

    assert_eq!(result.unwrap_err().to_string(), "duplicate sync failed");
}

#[test]
fn an_empty_file_records_no_step() {
    let dir = TestDir::new();
    let folder = private(&dir);
    folder.publish(FILE, b"").unwrap();

    assert!(completed(&folder, FILE).unwrap().is_empty());
    append(&folder, FILE, "layout").unwrap();
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout"]);
}

#[test]
fn a_damaged_journal_is_an_error() {
    let good = line("layout");
    for (tail, reason) in [
        ("not json\n", "line 2 is corrupt"),
        ("\n", "line 2 is corrupt"),
        ("{\"schema_version\":1}\n", "line 2 is corrupt"),
        ("{\"step\":\"a\"}\n", "line 2 is corrupt"),
        (
            "{\"schema_version\":1,\"step\":\"\"}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\",\"extra\":0}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\",\"step\":\"b\"}\n",
            "line 2 is corrupt",
        ),
        (good.as_str(), "line 2 is corrupt"),
        ("{\"schema_version\":1,\"st", "line 2 is incomplete"),
        (
            "{\"schema_version\":1,\"step\":\"a\"}",
            "line 2 is incomplete",
        ),
    ] {
        assert_refused(format!("{good}{tail}").as_bytes(), reason);
    }
    assert_refused(b"\xff\xfe\n", "line 1 is corrupt");
}

#[test]
fn an_unknown_schema_version_is_an_error() {
    for version in [0, 2] {
        let content = format!(
            "{}{{\"schema_version\":{version},\"step\":\"a\",\"added\":true}}\n",
            line("layout")
        );
        assert_refused(content.as_bytes(), "line 2 has an unknown schema version");
    }
}

#[test]
fn a_folder_other_accounts_can_use_is_refused() {
    let dir = TestDir::new();
    open_to_everyone(&dir.0);

    let error = open(&dir.0).map(drop).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn a_journal_other_accounts_can_use_is_refused_and_left_unchanged() {
    let dir = TestDir::new();
    let path = dir.0.join(FILE);
    fs::write(&path, line("layout")).unwrap();
    open_to_everyone(&path);
    let folder = private(&dir);

    for error in [
        completed(&folder, FILE).unwrap_err(),
        append(&folder, FILE, "shortcuts").unwrap_err(),
    ] {
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), line("layout"));
}
