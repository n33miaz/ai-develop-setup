use super::*;
use crate::{installer_config::InstallerConfig, journal, supervisor::tests::TestDir};
use std::ffi::OsString;
use std::{fs, io::Cursor, path::PathBuf};

fn config() -> InstallerConfig {
    InstallerConfig::defaults().unwrap()
}

fn root(dir: &TestDir) -> PathBuf {
    dir.0.join(config().install_dir_relative)
}

fn create_root(dir: &TestDir) -> PathBuf {
    let root = root(dir);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    root
}

fn write_step(dir: &TestDir, step: &str) {
    let folder = journal::open(&root(dir)).unwrap();
    journal::append(
        &folder,
        &config().apply_journal_file,
        step,
        journal::Outcome::Done,
        None,
    )
    .unwrap();
}

fn run_with(answer: &str, dir: &TestDir) -> (Result<Outcome, String>, String) {
    let mut prompt = Vec::new();
    let result = run(
        &mut Cursor::new(answer.as_bytes().to_vec()),
        &mut prompt,
        UserEnv {
            local_app_data: Some(dir.0.clone().into_os_string()),
            ..UserEnv::default()
        },
        &[],
    );
    (result, String::from_utf8(prompt).unwrap())
}

#[test]
fn without_an_explicit_yes_nothing_is_removed() {
    for answer in ["", "\n", "n\n", "no\n", "maybe\n", "yess\n"] {
        let dir = TestDir::new();
        let root = create_root(&dir);
        write_step(&dir, "install_folder");

        let (result, prompt) = run_with(answer, &dir);

        assert_eq!(prompt.matches("[y/N]").count(), 1, "{answer:?}");
        assert_eq!(
            result.unwrap_err(),
            "consent not given, nothing was removed",
            "{answer:?}"
        );
        assert!(root.join(config().apply_journal_file).exists());
    }
}

#[test]
fn missing_or_relative_local_app_data_fails_before_prompting() {
    for invalid in [None, Some(OsString::from("")), Some(OsString::from("rel"))] {
        let mut prompt = Vec::new();
        let result = run(
            &mut Cursor::new(b"y\n".to_vec()),
            &mut prompt,
            UserEnv {
                local_app_data: invalid,
                ..UserEnv::default()
            },
            &[],
        );
        assert!(result.unwrap_err().contains("LOCALAPPDATA"));
        assert!(prompt.is_empty());
    }
}

#[test]
fn consent_is_asked_once_and_clean_uninstall_prints_summary() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");

    let (result, prompt) = run_with("Yes\n", &dir);

    let outcome = result.unwrap();
    assert_eq!(prompt.matches("[y/N]").count(), 1);
    assert!(!outcome.has_blocked);
    assert!(
        outcome
            .lines
            .iter()
            .any(|line| line.starts_with("removed: install_folder: ")),
        "{outcome:?}"
    );
    assert_eq!(
        outcome.lines.last().unwrap(),
        "summary: uninstall finished; 1 removed, 0 preserved, 0 blocked"
    );
    assert!(!root.exists());
}

#[cfg(windows)]
#[test]
fn removes_recorded_package_and_summarizes_removed_and_preserved_paths() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    for step in [
        "install_folder",
        "folder:private",
        crate::installer_apply::PACKAGE_STEP,
    ] {
        write_step(&dir, step);
    }
    fs::create_dir(root.join("private")).unwrap();
    fs::write(root.join("private").join("notes.txt"), b"keep").unwrap();
    crate::install::Layout::load()
        .unwrap()
        .root_in(&dir.0, &[])
        .unwrap()
        .install_version("1", |staging| fs::write(staging.join("bin"), "x"))
        .unwrap();

    let (result, prompt) = run_with("y\r\n", &dir);

    let outcome = result.unwrap();
    assert_eq!(prompt.matches("[y/N]").count(), 1);
    assert!(!outcome.has_blocked, "{outcome:?}");
    assert!(
        outcome
            .lines
            .iter()
            .any(|line| line.starts_with("removed: install_package: ")),
        "{outcome:?}"
    );
    assert!(
        outcome
            .lines
            .iter()
            .any(|line| line.starts_with("preserved: folder:private: ")),
        "{outcome:?}"
    );
    assert_eq!(
        outcome.lines.last().unwrap(),
        "summary: uninstall finished; 1 removed, 2 preserved, 0 blocked"
    );
    assert!(!root.join("versions").exists());
    assert_eq!(
        fs::read(root.join("private").join("notes.txt")).unwrap(),
        b"keep"
    );
}

#[test]
fn preserved_folders_and_files_outside_journal_are_never_removed() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    for step in ["install_folder", "folder:private", "folder:profiles"] {
        write_step(&dir, step);
    }
    fs::create_dir(root.join("private")).unwrap();
    fs::write(root.join("private").join("data.txt"), b"keep").unwrap();
    fs::write(root.join("untracked.txt"), b"keep").unwrap();
    let outside = dir.0.join("other-app");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();

    let (result, _) = run_with("y\n", &dir);

    let outcome = result.unwrap();
    assert!(!outcome.has_blocked);
    assert_eq!(
        outcome.lines.last().unwrap(),
        "summary: uninstall finished; 0 removed, 3 preserved, 0 blocked"
    );
    assert_eq!(
        fs::read(root.join("private").join("data.txt")).unwrap(),
        b"keep"
    );
    assert_eq!(fs::read(root.join("untracked.txt")).unwrap(), b"keep");
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn blocked_items_are_reported_in_summary_and_nothing_unrecorded_is_deleted() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");
    fs::write(root.join("stranger.txt"), b"keep").unwrap();

    let (result, _) = run_with("y\n", &dir);

    let outcome = result.unwrap();
    assert!(outcome.has_blocked);
    assert!(
        outcome.lines.iter().any(|line| {
            line.starts_with("blocked: install_folder: ")
                && line.contains("the install folder contains unrecorded entries")
        }),
        "{outcome:?}"
    );
    assert_eq!(
        outcome.lines.last().unwrap(),
        "summary: uninstall incomplete; 0 removed, 0 preserved, 1 blocked"
    );
    assert_eq!(fs::read(root.join("stranger.txt")).unwrap(), b"keep");
    assert!(root.join(config().apply_journal_file).exists());
}

#[test]
fn already_absent_installation_succeeds_and_summarizes_absence() {
    let dir = TestDir::new();

    let (result, _) = run_with("y\n", &dir);

    let outcome = result.unwrap();
    assert!(!outcome.has_blocked);
    assert!(
        outcome
            .lines
            .iter()
            .any(|line| line.starts_with("already_absent: install_folder: ")),
        "{outcome:?}"
    );
    assert_eq!(
        outcome.lines.last().unwrap(),
        "summary: uninstall finished; 0 removed, 0 preserved, 0 blocked, 1 already absent"
    );
}
