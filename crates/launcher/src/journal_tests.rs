use super::*;
use crate::supervisor::tests::{TestDir, open_to_everyone};
use std::fs;

const FILE: &str = "journal.jsonl";

fn private(dir: &TestDir) -> ControlDir {
    open(&dir.0).unwrap()
}

fn done(folder: &ControlDir, step: &str) {
    append(folder, FILE, step, Outcome::Done, None).unwrap();
}

fn line(step: &str) -> String {
    format!("{{\"schema_version\":1,\"step\":\"{step}\",\"outcome\":\"done\",\"detail\":null}}\n")
}

/// Writes `content` as a private journal and expects both reading and appending to refuse it
/// without changing it.
fn assert_refused(content: &[u8], reason: &str) {
    let dir = TestDir::new();
    let folder = private(&dir);
    folder.publish(FILE, content).unwrap();

    for error in [
        completed(&folder, FILE).unwrap_err(),
        append(&folder, FILE, "next", Outcome::Done, None).unwrap_err(),
    ] {
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
    }
    assert_eq!(fs::read(dir.0.join(FILE)).unwrap(), content);
}

#[test]
fn never_creates_a_missing_journal_folder() {
    let dir = TestDir::new();
    let folder = dir.0.join("state");

    let error = open(&folder).map(drop).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    assert!(!folder.exists());
}

#[test]
fn appends_one_line_per_step_and_reads_them_back() {
    let dir = TestDir::new();
    let folder = private(&dir);
    assert!(completed(&folder, FILE).unwrap().is_empty());
    assert!(!dir.0.join(FILE).exists());

    done(&folder, "layout");
    done(&folder, "shortcuts");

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
    done(&private(&dir), "layout");
    done(&private(&dir), "verify");

    let folder = private(&dir);
    let left = remaining(&plan, &completed(&folder, FILE).unwrap());
    assert_eq!(left, ["shortcuts", "first-run"]);
    for step in left {
        done(&folder, step);
    }

    assert!(remaining(&plan, &completed(&folder, FILE).unwrap()).is_empty());
}

#[test]
fn recording_a_step_again_adds_a_line_and_lists_it_once() {
    let dir = TestDir::new();
    let folder = private(&dir);
    done(&folder, "layout");

    append(&folder, FILE, "layout", Outcome::AlreadyDone, None).unwrap();

    let text = fs::read_to_string(dir.0.join(FILE)).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.ends_with(
        "{\"schema_version\":1,\"step\":\"layout\",\"outcome\":\"already_done\",\"detail\":null}\n"
    ));
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout"]);
    let error = append(&folder, FILE, "", Outcome::Done, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn failed_and_skipped_steps_are_not_completed() {
    let dir = TestDir::new();
    let folder = private(&dir);
    append(&folder, FILE, "layout", Outcome::Failed, Some("disk full")).unwrap();
    append(&folder, FILE, "organize", Outcome::SkippedNeedsBackup, None).unwrap();

    assert!(completed(&folder, FILE).unwrap().is_empty());
    let text = fs::read_to_string(dir.0.join(FILE)).unwrap();
    assert!(text.starts_with(
        "{\"schema_version\":1,\"step\":\"layout\",\"outcome\":\"failed\",\"detail\":\"disk full\"}\n"
    ));
}

#[test]
fn the_latest_result_of_a_step_decides_whether_it_is_completed() {
    let dir = TestDir::new();
    let folder = private(&dir);
    done(&folder, "layout");
    done(&folder, "verify");
    append(&folder, FILE, "layout", Outcome::Failed, Some("gone")).unwrap();

    assert_eq!(completed(&folder, FILE).unwrap(), ["verify"]);

    done(&folder, "layout");
    assert_eq!(completed(&folder, FILE).unwrap(), ["verify", "layout"]);
}

#[test]
fn locked_journal_reports_the_latest_completed_detail() {
    let dir = TestDir::new();
    let folder = private(&dir);
    append(&folder, FILE, "shortcut", Outcome::Done, Some("receipt-1")).unwrap();
    append(&folder, FILE, "plain", Outcome::Done, None).unwrap();
    {
        let locked = Locked::open(&folder, FILE).unwrap();
        assert_eq!(locked.completed_detail("missing"), None);
        assert_eq!(locked.completed_detail("plain"), Some(None));
        assert_eq!(locked.completed_detail("shortcut"), Some(Some("receipt-1")));
        locked
            .append("shortcut", Outcome::Failed, Some("changed"))
            .unwrap();
    }
    let locked = Locked::open(&folder, FILE).unwrap();
    assert_eq!(locked.completed_detail("shortcut"), None);
    locked
        .append("shortcut", Outcome::Done, Some("receipt-2"))
        .unwrap();
    let locked = Locked::open(&folder, FILE).unwrap();
    assert_eq!(locked.completed_detail("shortcut"), Some(Some("receipt-2")));
}

#[test]
fn an_empty_file_records_no_step() {
    let dir = TestDir::new();
    let folder = private(&dir);
    folder.publish(FILE, b"").unwrap();

    assert!(completed(&folder, FILE).unwrap().is_empty());
    done(&folder, "layout");
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout"]);
}

#[test]
fn a_damaged_journal_is_an_error() {
    let good = line("layout");
    for (tail, reason) in [
        ("not json\n", "line 2 is corrupt"),
        ("\n", "line 2 is corrupt"),
        ("{\"schema_version\":1}\n", "line 2 is corrupt"),
        (
            "{\"step\":\"a\",\"outcome\":\"done\"}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\"}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"\",\"outcome\":\"done\"}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\",\"outcome\":\"finished\"}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\",\"outcome\":\"done\",\"detail\":0}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\",\"outcome\":\"done\",\"extra\":0}\n",
            "line 2 is corrupt",
        ),
        (
            "{\"schema_version\":1,\"step\":\"a\",\"step\":\"b\",\"outcome\":\"done\"}\n",
            "line 2 is corrupt",
        ),
        ("{\"schema_version\":1,\"st", "line 2 is incomplete"),
        (good.trim_end(), "line 2 is incomplete"),
    ] {
        assert_refused(format!("{good}{tail}").as_bytes(), reason);
    }
    assert_refused(b"\xff\xfe\n", "line 1 is corrupt");
}

#[test]
fn an_unknown_schema_version_is_an_error() {
    for version in [0, 2] {
        let content = format!(
            "{}{{\"schema_version\":{version},\"step\":\"a\",\"outcome\":\"done\",\"added\":true}}\n",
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
        append(&folder, FILE, "shortcuts", Outcome::Done, None).unwrap_err(),
    ] {
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), line("layout"));
}

#[test]
fn a_journal_held_by_another_writer_is_refused_as_busy_and_left_unchanged() {
    let dir = TestDir::new();
    let folder = private(&dir);
    done(&folder, "layout");
    let holder = folder.lock_file(FILE).unwrap();
    holder.try_lock().unwrap();

    let error = append(&folder, FILE, "shortcuts", Outcome::Done, None).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    drop(holder);
    assert_eq!(
        fs::read_to_string(dir.0.join(FILE)).unwrap(),
        line("layout")
    );
    done(&folder, "shortcuts");
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout", "shortcuts"]);
}

// A child process started while the journal is open holds a copy of its handle until it
// starts the new program; the copy shares the lock, so closing the original must not be enough.
#[test]
fn a_recorded_step_releases_the_lock_while_a_copy_of_the_handle_lives() {
    let dir = TestDir::new();
    let folder = private(&dir);
    let locked = Locked::open(&folder, FILE).unwrap();
    let copy = locked.file.try_clone().unwrap();

    locked.append("layout", Outcome::Done, None).unwrap();
    let next = append(&folder, FILE, "shortcuts", Outcome::Done, None);

    drop(copy);
    next.unwrap();
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout", "shortcuts"]);
}

#[test]
fn a_journal_dropped_without_a_step_releases_the_lock_while_a_copy_of_the_handle_lives() {
    let dir = TestDir::new();
    let folder = private(&dir);
    let locked = Locked::open(&folder, FILE).unwrap();
    let copy = locked.file.try_clone().unwrap();

    drop(locked);
    let next = append(&folder, FILE, "layout", Outcome::Done, None);

    drop(copy);
    next.unwrap();
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout"]);
}

fn fail_next_directory_sync() {
    ads_private_dir::SYNC_DIRECTORY_FAILURE
        .with(|failure| *failure.borrow_mut() = Some(io::Error::other("directory flush failed")));
}

#[test]
fn an_append_after_a_failed_directory_sync_syncs_the_directory_again() {
    let dir = TestDir::new();
    let folder = private(&dir);

    fail_next_directory_sync();
    let error = append(&folder, FILE, "layout", Outcome::Done, None).unwrap_err();
    assert!(
        error.to_string().contains("directory flush failed"),
        "{error}"
    );
    // The line was written before the flush failed and stays recorded.
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout"]);

    fail_next_directory_sync();
    let error = append(&folder, FILE, "shortcuts", Outcome::Done, None).unwrap_err();
    assert!(
        error.to_string().contains("directory flush failed"),
        "{error}"
    );

    done(&folder, "first-run");
    assert_eq!(
        completed(&folder, FILE).unwrap(),
        ["layout", "shortcuts", "first-run"]
    );
}

#[test]
fn a_partially_written_line_is_removed_and_the_journal_stays_usable() {
    let dir = TestDir::new();
    let folder = private(&dir);
    done(&folder, "layout");
    let mut locked = Locked::open(&folder, FILE).unwrap();
    PARTIAL_WRITE_FAILURE.set(Some(io::Error::from(io::ErrorKind::StorageFull)));

    let error = locked
        .append_entry("shortcuts", Outcome::Done, None)
        .unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
    // The same lock keeps working: the next line starts where the removed one did.
    locked
        .append_entry("first-run", Outcome::Done, None)
        .unwrap();
    drop(locked);
    assert_eq!(completed(&folder, FILE).unwrap(), ["layout", "first-run"]);
    assert_eq!(
        fs::read_to_string(dir.0.join(FILE)).unwrap(),
        line("layout") + &line("first-run")
    );
}
