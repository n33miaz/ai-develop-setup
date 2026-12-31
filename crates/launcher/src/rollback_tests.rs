use super::*;
use crate::{plan::UserEnv, supervisor::tests::TestDir, verify::PackageLimits};
use std::{fs, path::Path};

const V1: &str = "dev-20300102-0123456";
const V2: &str = "dev-20300103-0123457";
const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

fn config() -> InstallerConfig {
    InstallerConfig::defaults().unwrap()
}

/// The test folder without `..`, as a product root must be normalized.
fn data_of(data: &TestDir) -> PathBuf {
    let mut out = PathBuf::new();
    for part in data.0.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn package_of(build: &str, content: &[u8]) -> TestDir {
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("pkg/bin")).unwrap();
    fs::write(dir.0.join("pkg/bin/daemon"), content).unwrap();
    let manifest = crate::verify::tests::manifest_for(build, &[("bin/daemon", content)]);
    fs::write(
        dir.0.join("pkg.update.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    crate::verify::tests::sign(&dir.0.join("pkg.update.json"));
    dir
}

fn install(data: &TestDir, build: &str, content: &[u8]) {
    let package = package_of(build, content);
    installer_apply::run_install(
        true,
        false,
        UserEnv {
            local_app_data: Some(data_of(data).into_os_string()),
            ..Default::default()
        },
        Some(installer_apply::PackageRequest {
            root: package.0.join("pkg"),
            manifest: None,
            limits: LIMITS,
            trust: crate::verify::tests::test_trust(&package.0),
        }),
        &[],
    )
    .unwrap();
}

fn rollback(data: &TestDir, consent: bool, dry_run: bool) -> Result<Vec<String>, String> {
    run_command(consent, dry_run, Some(data_of(data).into_os_string()), &[])
}

fn product(data: &TestDir) -> ProductRoot {
    let config = config();
    install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data_of(data), &[]))
    .unwrap()
}

fn current(data: &TestDir) -> Option<String> {
    product(data).current_version().unwrap()
}

fn journal_text(data: &TestDir) -> String {
    let config = config();
    fs::read_to_string(
        data_of(data)
            .join(&config.install_dir_relative)
            .join(&config.apply_journal_file),
    )
    .unwrap()
}

fn daemon_file(data: &TestDir, version: &str) -> PathBuf {
    let config = config();
    data_of(data)
        .join(&config.product_dir_name)
        .join(&config.versions_dir_name)
        .join(version)
        .join("bin/daemon")
}

fn two_versions() -> TestDir {
    let data = TestDir::new();
    install(&data, V1, b"daemon one");
    install(&data, V2, b"daemon two");
    data
}

#[test]
fn rollback_points_current_back_and_keeps_every_version_folder() {
    let data = two_versions();
    assert_eq!(current(&data).as_deref(), Some(V2));

    let lines = rollback(&data, true, false).unwrap();

    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
    assert_eq!(current(&data).as_deref(), Some(V1));
    assert_eq!(fs::read(daemon_file(&data, V1)).unwrap(), b"daemon one");
    assert_eq!(fs::read(daemon_file(&data, V2)).unwrap(), b"daemon two");
    assert!(journal_text(&data).ends_with(&format!(
        "\"step\":\"install_package\",\"outcome\":\"done\",\"detail\":\"{V1}\"}}\n"
    )));
}

#[test]
fn a_second_rollback_returns_to_the_version_the_first_one_left() {
    let data = two_versions();
    rollback(&data, true, false).unwrap();

    let lines = rollback(&data, true, false).unwrap();

    assert_eq!(lines, [format!("rollback: done ({V1} -> {V2})")]);
    assert_eq!(current(&data).as_deref(), Some(V2));
}

#[test]
fn without_a_previous_version_the_rollback_is_refused_and_changes_nothing() {
    let data = TestDir::new();
    install(&data, V1, b"daemon one");
    let journal = journal_text(&data);

    for (consent, dry_run) in [(true, false), (false, true)] {
        let error = rollback(&data, consent, dry_run).unwrap_err();
        assert!(error.contains("no previous version"), "{error}");
    }

    assert_eq!(current(&data).as_deref(), Some(V1));
    assert_eq!(journal_text(&data), journal);
}

#[test]
fn without_an_installation_the_rollback_is_refused_and_creates_nothing() {
    let data = TestDir::new();

    let error = rollback(&data, true, false).unwrap_err();

    assert!(error.contains("nothing to roll back"), "{error}");
    assert_eq!(fs::read_dir(&data.0).unwrap().count(), 0);
}

#[test]
fn without_consent_nothing_is_read_or_changed() {
    let data = two_versions();
    let journal = journal_text(&data);

    let error = rollback(&data, false, false).unwrap_err();

    assert!(error.contains("--consent"), "{error}");
    assert_eq!(current(&data).as_deref(), Some(V2));
    assert_eq!(journal_text(&data), journal);
}

#[test]
fn the_dry_run_lists_the_switch_and_writes_nothing() {
    let data = two_versions();
    let journal = journal_text(&data);

    let lines = rollback(&data, false, true).unwrap();

    assert_eq!(lines, [format!("rollback: would_run ({V2} -> {V1})")]);
    assert_eq!(current(&data).as_deref(), Some(V2));
    assert_eq!(journal_text(&data), journal);
}

#[test]
fn a_switch_that_stopped_before_its_journal_line_is_recorded_not_repeated() {
    let data = two_versions();
    product(&data).switch_current(V1).unwrap();

    let lines = rollback(&data, true, false).unwrap();

    assert_eq!(lines, [format!("rollback: already_done ({V1})")]);
    assert_eq!(current(&data).as_deref(), Some(V1));
    let lines = rollback(&data, true, false).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V1} -> {V2})")]);
}

#[cfg(windows)]
#[test]
fn a_switch_waiting_for_its_journal_line_is_not_undone_while_the_versions_folder_is_held() {
    let data = two_versions();
    product(&data).switch_current(V1).unwrap();
    let journal = journal_text(&data);
    let daemon = daemon_file(&data, V1);
    let versions = daemon.ancestors().nth(3).unwrap();
    let held = crate::supervisor::tests::hold_folder(versions);

    let error = rollback(&data, true, false).unwrap_err();

    assert!(
        error.starts_with("current version cannot be read"),
        "{error}"
    );
    assert_eq!(journal_text(&data), journal);
    drop(held);
    assert_eq!(current(&data).as_deref(), Some(V1));
    let lines = rollback(&data, true, false).unwrap();
    assert_eq!(lines, [format!("rollback: already_done ({V1})")]);
}

fn receipt_file(data: &TestDir, version: &str) -> PathBuf {
    let daemon = daemon_file(data, version);
    daemon
        .ancestors()
        .nth(3)
        .unwrap()
        .join(format!(".{version}.receipt"))
}

/// A switch back to V1 stopped before its journal line, then `damage` changed V1 on disk.
fn assert_damaged_version_is_left(damage: impl FnOnce(&TestDir)) {
    let data = two_versions();
    product(&data).switch_current(V1).unwrap();
    damage(&data);
    let journal = journal_text(&data);

    let lines = rollback(&data, false, true).unwrap();
    assert_eq!(lines, [format!("rollback: would_run ({V1} -> {V2})")]);
    assert_eq!(journal_text(&data), journal);

    let lines = rollback(&data, true, false).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V1} -> {V2})")]);
    assert_eq!(current(&data).as_deref(), Some(V2));
    product(&data).check_installed(V2).unwrap();
    assert!(journal_text(&data).ends_with(&format!(
        "\"step\":\"install_package\",\"outcome\":\"done\",\"detail\":\"{V2}\"}}\n"
    )));
}

#[test]
fn an_unrecorded_current_version_with_a_changed_file_is_left() {
    assert_damaged_version_is_left(|data| {
        fs::write(daemon_file(data, V1), b"tampered!!").unwrap();
    });
}

#[test]
fn an_unrecorded_current_version_with_a_missing_file_is_left() {
    assert_damaged_version_is_left(|data| fs::remove_file(daemon_file(data, V1)).unwrap());
}

#[test]
fn an_unrecorded_current_version_with_an_extra_file_is_left() {
    assert_damaged_version_is_left(|data| {
        fs::write(daemon_file(data, V1).with_file_name("extra"), b"extra").unwrap();
    });
}

#[test]
fn an_unrecorded_current_version_without_a_receipt_is_left() {
    assert_damaged_version_is_left(|data| fs::remove_file(receipt_file(data, V1)).unwrap());
}

#[test]
fn an_unrecorded_current_version_with_a_corrupt_receipt_is_left() {
    assert_damaged_version_is_left(|data| fs::write(receipt_file(data, V1), b"{").unwrap());
}

#[test]
fn an_unrecorded_current_version_with_the_receipt_of_another_is_left() {
    assert_damaged_version_is_left(|data| {
        let other = fs::read(receipt_file(data, V2)).unwrap();
        fs::write(receipt_file(data, V1), other).unwrap();
    });
}

/// Rolls back while `fail` breaks the journal write that follows the switch.
fn rollback_with_a_failed_journal_write(data: &TestDir, fail: impl FnOnce()) -> String {
    fail();
    rollback(data, true, false).unwrap_err()
}

fn assert_no_repeat_is_asked(error: &str, version: &str) {
    assert!(!error.contains("run the command again"), "{error}");
    assert!(
        error.contains(&format!("already names {version} as current")),
        "{error}"
    );
}

#[test]
fn a_failed_write_asks_for_no_repeat_when_the_journal_already_ends_at_the_version() {
    let data = two_versions();
    product(&data).switch_current(V1).unwrap();
    fs::write(daemon_file(&data, V1), b"tampered!!").unwrap();
    let journal = journal_text(&data);

    let error = rollback_with_a_failed_journal_write(&data, || {
        journal::PARTIAL_WRITE_FAILURE.set(Some(io::Error::other("injected write error")));
    });

    assert_eq!(current(&data).as_deref(), Some(V2));
    assert_eq!(journal_text(&data), journal);
    assert_no_repeat_is_asked(&error, V2);
}

#[test]
fn a_failed_flush_asks_for_no_repeat_when_the_line_is_in_the_journal() {
    let data = two_versions();

    let error = rollback_with_a_failed_journal_write(&data, || {
        journal::SYNC_FILE_FAILURE.set(Some(io::Error::other("injected I/O error")));
    });

    assert_eq!(current(&data).as_deref(), Some(V1));
    assert_no_repeat_is_asked(&error, V1);
}

#[test]
fn a_failed_write_that_left_no_line_is_recorded_by_running_again() {
    let data = two_versions();

    let error = rollback_with_a_failed_journal_write(&data, || {
        journal::PARTIAL_WRITE_FAILURE.set(Some(io::Error::other("injected write error")));
    });

    assert!(error.contains("run the command again"), "{error}");
    assert_eq!(current(&data).as_deref(), Some(V1));
    let lines = rollback(&data, true, false).unwrap();
    assert_eq!(lines, [format!("rollback: already_done ({V1})")]);
    assert_eq!(current(&data).as_deref(), Some(V1));
}

#[test]
fn a_damaged_current_version_stays_unrecorded_when_the_previous_one_is_damaged_too() {
    let data = two_versions();
    product(&data).switch_current(V1).unwrap();
    for version in [V1, V2] {
        fs::write(daemon_file(&data, version), b"tampered!!").unwrap();
    }
    let journal = journal_text(&data);

    let error = rollback(&data, true, false).unwrap_err();

    assert!(error.contains("nothing was changed"), "{error}");
    assert_eq!(current(&data).as_deref(), Some(V1));
    assert_eq!(journal_text(&data), journal);
}

#[cfg(windows)]
#[test]
fn an_unrecorded_current_version_is_not_judged_while_one_of_its_files_is_held() {
    use std::os::windows::fs::OpenOptionsExt;
    let data = two_versions();
    product(&data).switch_current(V1).unwrap();
    let journal = journal_text(&data);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(daemon_file(&data, V1))
        .unwrap();

    let error = rollback(&data, true, false).unwrap_err();

    assert!(
        error.starts_with("current version cannot be read"),
        "{error}"
    );
    assert_eq!(journal_text(&data), journal);
    drop(held);
    assert_eq!(current(&data).as_deref(), Some(V1));
    let lines = rollback(&data, true, false).unwrap();
    assert_eq!(lines, [format!("rollback: already_done ({V1})")]);
}

#[test]
fn a_previous_version_changed_on_disk_is_refused_and_current_stays() {
    let data = two_versions();
    fs::write(daemon_file(&data, V1), b"tampered!!").unwrap();

    let error = rollback(&data, true, false).unwrap_err();

    assert!(error.contains("nothing was changed"), "{error}");
    assert_eq!(current(&data).as_deref(), Some(V2));
}

#[test]
fn a_previous_version_folder_that_is_gone_is_refused() {
    let data = two_versions();
    let folder = daemon_file(&data, V1);
    let folder: &Path = folder.parent().unwrap().parent().unwrap();
    fs::remove_file(folder.join("bin/daemon")).unwrap();
    fs::remove_dir(folder.join("bin")).unwrap();
    fs::remove_dir(folder).unwrap();

    let error = rollback(&data, true, false).unwrap_err();

    assert!(error.contains("cannot be used"), "{error}");
    assert_eq!(current(&data).as_deref(), Some(V2));
}

#[test]
fn a_journal_without_version_records_gives_no_previous_version() {
    let data = two_versions();
    let config = config();
    let file = data_of(&data)
        .join(&config.install_dir_relative)
        .join(&config.apply_journal_file);
    let kept: String = journal_text(&data)
        .lines()
        .filter(|line| !line.contains("install_package"))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(&file, kept).unwrap();

    let error = rollback(&data, true, false).unwrap_err();

    assert!(error.contains("no previous version"), "{error}");
    assert_eq!(current(&data).as_deref(), Some(V2));
}

#[test]
fn a_rollback_resumes_a_journal_with_a_cut_record() {
    let data = two_versions();
    rollback(&data, true, false).unwrap();
    let config = config();
    let path = data_of(&data)
        .join(&config.install_dir_relative)
        .join(&config.apply_journal_file);
    let text = journal_text(&data);
    let cut = &text[..text.len() - 10];
    fs::write(&path, cut).unwrap();
    let preview = rollback(&data, false, true).unwrap();
    assert_eq!(preview, [format!("rollback: would_run ({V1})")]);
    assert_eq!(journal_text(&data), cut);

    let lines = rollback(&data, true, false).unwrap();

    assert_eq!(lines, [format!("rollback: already_done ({V1})")]);
    assert_eq!(current(&data).as_deref(), Some(V1));
}
