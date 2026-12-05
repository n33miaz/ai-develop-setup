use super::*;
use crate::{
    journal,
    supervisor::tests::{TestDir, open_to_everyone},
};
use std::{fs, path::PathBuf};

fn root(dir: &TestDir) -> PathBuf {
    dir.0
        .join(InstallerConfig::defaults().unwrap().install_dir_relative)
}

fn write_step(dir: &TestDir, step: &str) {
    let root = root(dir);
    let folder = journal::open(&root).unwrap();
    journal::append(
        &folder,
        &InstallerConfig::defaults().unwrap().apply_journal_file,
        step,
        journal::Outcome::Done,
        None,
    )
    .unwrap();
}

#[test]
fn empty_journal_lists_nothing_and_changes_nothing() {
    let dir = TestDir::new();
    let root = root(&dir);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();

    let before = fs::read_dir(&root).unwrap().count();
    let report = run_command(Some(dir.0.clone().into_os_string())).unwrap();

    assert!(report.items.is_empty());
    assert_eq!(fs::read_dir(&root).unwrap().count(), before);
}

#[test]
fn complete_journal_preserves_user_folders_and_keeps_the_root_from_removal() {
    let dir = TestDir::new();
    let root = root(&dir);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    for step in ["install_folder", "folder:private", "folder:profiles"] {
        write_step(&dir, step);
    }

    let report = run_command(Some(dir.0.clone().into_os_string())).unwrap();

    assert_eq!(report.items.len(), 3);
    assert!(
        report.items.iter().any(|item| {
            item.action == Action::PreserveFolder && item.target.ends_with("private")
        })
    );
    assert!(report.items.iter().any(|item| {
        item.action == Action::PreserveFolder && item.target.ends_with("profiles")
    }));
    assert!(report.items.iter().any(|item| {
        item.action == Action::NotRemovable && item.target == root.display().to_string()
    }));
}

#[test]
fn a_missing_recorded_folder_is_preserved_without_a_removal() {
    let dir = TestDir::new();
    let root = root(&dir);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    write_step(&dir, "folder:private");

    let report = run_command(Some(dir.0.clone().into_os_string())).unwrap();

    assert!(
        report
            .items
            .iter()
            .all(|item| item.action != Action::RemoveFolder)
    );
}

#[test]
fn damaged_or_untrusted_journal_is_refused() {
    let dir = TestDir::new();
    let root = root(&dir);
    let folder = ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    folder
        .publish("installer-apply.jsonl", b"{broken\n")
        .unwrap();

    let error = run_command(Some(dir.0.clone().into_os_string())).unwrap_err();

    assert!(error.contains("cannot be trusted"), "{error}");
    assert_eq!(
        fs::read(root.join("installer-apply.jsonl")).unwrap(),
        b"{broken\n"
    );

    open_to_everyone(&root);
    let error = run_command(Some(dir.0.clone().into_os_string())).unwrap_err();
    assert!(error.contains("cannot be trusted"), "{error}");
}

#[test]
fn an_unrecognized_step_is_marked_not_removable() {
    let dir = TestDir::new();
    let root = root(&dir);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    write_step(&dir, "unknown_future_step");

    let report = run_command(Some(dir.0.clone().into_os_string())).unwrap();

    assert!(report.items.iter().any(|item| {
        item.action == Action::NotRemovable
            && item
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("unrecognized"))
    }));
}

#[cfg(unix)]
#[test]
fn a_linked_install_folder_is_marked_not_removable() {
    use std::os::unix::fs::symlink;

    let dir = TestDir::new();
    let target = dir.0.join("target");
    fs::create_dir(&target).unwrap();
    let root = root(&dir);
    symlink(&target, &root).unwrap();

    let report = run_command(Some(dir.0.clone().into_os_string())).unwrap();

    assert!(
        report
            .items
            .iter()
            .any(|item| item.action == Action::NotRemovable)
    );
    assert!(target.exists());
}
