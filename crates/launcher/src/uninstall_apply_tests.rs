use super::*;
use crate::supervisor::tests::TestDir;
use std::path::PathBuf;

fn config() -> InstallerConfig {
    InstallerConfig::defaults().unwrap()
}

fn root(dir: &TestDir) -> PathBuf {
    dir.0.join(config().install_dir_relative)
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

fn create_root(dir: &TestDir) -> PathBuf {
    let root = root(dir);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    root
}

fn env(dir: &TestDir) -> UserEnv {
    UserEnv {
        local_app_data: Some(dir.0.clone().into_os_string()),
        app_data: Some(dir.0.join("roaming").into_os_string()),
        user_profile: Some(dir.0.join("profile").into_os_string()),
    }
}

fn apply_to(dir: &TestDir, consent: bool) -> Result<Report, String> {
    run_command(consent, env(dir), &[])
}

fn status_of<'a>(report: &'a Report, id: &str) -> &'a Item {
    report.items.iter().find(|item| item.id == id).unwrap()
}

#[test]
fn refuses_without_consent_and_removes_nothing() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");

    let error = apply_to(&dir, false).unwrap_err();

    assert!(error.contains("--consent"), "{error}");
    assert!(root.join(config().apply_journal_file).exists());
}

#[test]
fn removes_the_journal_and_the_install_folder_when_only_they_remain() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, "install_folder").status, Status::Removed);
    assert!(!report.has_blocked());
    assert!(!root.exists());
}

#[test]
fn a_recorded_powershell_check_does_not_block_removing_the_install_folder() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    for step in ["install_folder", installer_apply::POWERSHELL_STEP] {
        write_step(&dir, step);
    }

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, "install_folder").status, Status::Removed);
    assert!(
        report
            .items
            .iter()
            .all(|item| item.id != installer_apply::POWERSHELL_STEP),
        "{report:?}"
    );
    assert!(!report.has_blocked());
    assert!(!root.exists());
}

#[test]
fn a_second_run_reports_already_absent() {
    let dir = TestDir::new();
    create_root(&dir);
    write_step(&dir, "install_folder");
    apply_to(&dir, true).unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].status, Status::AlreadyAbsent);
    assert!(!report.has_blocked());
}

#[test]
fn preserved_folders_and_unrecorded_files_are_left_alone() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    for step in ["install_folder", "folder:private", "folder:profiles"] {
        write_step(&dir, step);
    }
    fs::create_dir(root.join("private")).unwrap();
    fs::write(root.join("private").join("data.txt"), b"keep").unwrap();
    fs::write(root.join("stranger.txt"), b"keep").unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(
        status_of(&report, "folder:private").status,
        Status::Preserved
    );
    assert_eq!(
        status_of(&report, "folder:profiles").status,
        Status::Preserved
    );
    assert_eq!(
        status_of(&report, "install_folder").status,
        Status::Preserved
    );
    assert!(!report.has_blocked());
    assert_eq!(
        fs::read(root.join("private").join("data.txt")).unwrap(),
        b"keep"
    );
    assert_eq!(fs::read(root.join("stranger.txt")).unwrap(), b"keep");
    assert!(root.join(config().apply_journal_file).exists());
}

#[test]
fn unrecorded_entries_block_the_install_folder() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");
    fs::write(root.join("stranger.txt"), b"keep").unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, "install_folder").status, Status::Blocked);
    assert!(report.has_blocked());
    assert!(root.join("stranger.txt").exists());
    assert!(root.join(config().apply_journal_file).exists());
}

#[test]
fn an_unrecognized_step_blocks_the_install_folder() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");
    write_step(&dir, "shortcut:start_menu");

    let report = apply_to(&dir, true).unwrap();

    assert!(report.has_blocked());
    assert!(root.exists());
}

#[test]
fn a_damaged_journal_is_refused_before_removing_anything() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    ads_private_dir::ControlDir::open_user_owned(&root, false)
        .unwrap()
        .publish(&config().apply_journal_file, b"{broken\n")
        .unwrap();

    let error = apply_to(&dir, true).unwrap_err();

    assert!(error.contains("cannot be trusted"), "{error}");
    assert!(root.join(config().apply_journal_file).exists());
}

#[cfg(windows)]
#[test]
fn removes_recorded_versions_and_the_pointer() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    for step in ["install_folder", PACKAGE_STEP] {
        write_step(&dir, step);
    }
    let layout = install::Layout::load().unwrap();
    let product = layout.root_in(&dir.0, &[]).unwrap();
    product
        .install_version("1", |staging| fs::write(staging.join("bin"), "x"))
        .unwrap();
    assert!(root.join("versions").exists());

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(
        status_of(&report, PACKAGE_STEP).status,
        Status::Removed,
        "{report:?}"
    );
    assert_eq!(status_of(&report, "install_folder").status, Status::Removed);
    assert!(!root.exists());
}

#[cfg(windows)]
#[test]
fn versions_are_removed_but_preserved_folders_stay() {
    let dir = TestDir::new();
    let root = create_root(&dir);
    for step in ["install_folder", "folder:private", PACKAGE_STEP] {
        write_step(&dir, step);
    }
    fs::create_dir(root.join("private")).unwrap();
    fs::write(root.join("private").join("data.txt"), b"keep").unwrap();
    let layout = install::Layout::load().unwrap();
    layout
        .root_in(&dir.0, &[])
        .unwrap()
        .install_version("1", |staging| fs::write(staging.join("bin"), "x"))
        .unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(
        status_of(&report, PACKAGE_STEP).status,
        Status::Removed,
        "{report:?}"
    );
    assert_eq!(
        status_of(&report, "install_folder").status,
        Status::Preserved
    );
    assert!(!root.join("versions").exists());
    assert_eq!(
        fs::read(root.join("private").join("data.txt")).unwrap(),
        b"keep"
    );
}

#[cfg(unix)]
#[test]
fn a_linked_install_folder_is_blocked_without_following_it() {
    use std::os::unix::fs::symlink;

    let dir = TestDir::new();
    let target = dir.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), b"keep").unwrap();
    symlink(&target, root(&dir)).unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert!(report.has_blocked());
    assert!(target.join("keep.txt").exists());
}

#[cfg(windows)]
#[test]
fn a_junction_install_folder_is_blocked_without_following_it() {
    let dir = TestDir::new();
    let target = dir.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), b"keep").unwrap();
    let link = root(&dir);
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .unwrap();
    assert!(status.status.success());

    let report = apply_to(&dir, true).unwrap();

    assert!(report.has_blocked());
    assert!(target.join("keep.txt").exists());
    assert!(link.exists());
}

#[cfg(unix)]
#[test]
fn a_linked_recorded_folder_is_blocked_and_its_target_survives() {
    use std::os::unix::fs::symlink;

    let dir = TestDir::new();
    let root = create_root(&dir);
    write_step(&dir, "install_folder");
    write_step(&dir, "folder:private");
    let target = dir.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), b"keep").unwrap();
    symlink(&target, root.join("private")).unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, "folder:private").status, Status::Blocked);
    assert!(report.has_blocked());
    assert!(target.join("keep.txt").exists());
}

#[cfg(windows)]
mod shortcuts {
    use super::*;

    const STEP: &str = "shortcut:start_menu:ai-develop-setup.lnk";

    fn install_shortcut(dir: &TestDir) -> PathBuf {
        let roaming = dir.0.join("roaming");
        fs::create_dir_all(&roaming).unwrap();
        fs::create_dir_all(dir.0.join("profile")).unwrap();
        installer_apply::run_command(true, env(dir)).unwrap();
        roaming
            .join("Microsoft/Windows/Start Menu/Programs")
            .join("ai-develop-setup.lnk")
    }

    // Leaves only the shortcut and the install folder in the journal, as if no data folder existed.
    fn forget_data_folders(dir: &TestDir) {
        let settings = config();
        for slot in &settings.profile_accounts {
            fs::remove_dir(root(dir).join(&settings.profile_root).join(slot)).unwrap();
        }
        for folder in &settings.apply_folders {
            fs::remove_dir(root(dir).join(folder)).unwrap();
        }
        let journal_path = root(dir).join(config().apply_journal_file);
        let text = fs::read_to_string(&journal_path).unwrap();
        let kept: Vec<&str> = text
            .lines()
            .filter(|line| !line.contains("\"folder:") && !line.contains("\"profile:"))
            .collect();
        fs::write(
            &journal_path,
            format!(
                "{}
",
                kept.join(
                    "
"
                )
            ),
        )
        .unwrap();
    }

    #[test]
    fn removes_the_recorded_shortcut_and_then_the_install_folder() {
        let dir = TestDir::new();
        let link = install_shortcut(&dir);
        assert!(link.is_file());
        forget_data_folders(&dir);

        let report = apply_to(&dir, true).unwrap();

        assert_eq!(status_of(&report, STEP).status, Status::Removed);
        assert_eq!(status_of(&report, "install_folder").status, Status::Removed);
        assert!(!link.exists());
        assert!(!root(&dir).exists());
        assert!(!report.has_blocked());
    }

    #[test]
    fn a_shortcut_that_changed_since_install_is_left_in_place() {
        let dir = TestDir::new();
        let link = install_shortcut(&dir);
        forget_data_folders(&dir);
        fs::write(&link, b"someone else wrote this").unwrap();

        let report = apply_to(&dir, true).unwrap();

        assert_eq!(status_of(&report, STEP).status, Status::Blocked);
        assert_eq!(status_of(&report, "install_folder").status, Status::Blocked);
        assert_eq!(fs::read(&link).unwrap(), b"someone else wrote this");
        assert!(root(&dir).exists());
    }

    #[test]
    fn a_shortcut_already_deleted_is_reported_absent() {
        let dir = TestDir::new();
        let link = install_shortcut(&dir);
        forget_data_folders(&dir);
        fs::remove_file(&link).unwrap();

        let report = apply_to(&dir, true).unwrap();

        assert_eq!(status_of(&report, STEP).status, Status::AlreadyAbsent);
        assert_eq!(status_of(&report, "install_folder").status, Status::Removed);
    }

    #[test]
    fn preserved_folders_keep_the_install_folder_but_the_shortcut_goes() {
        let dir = TestDir::new();
        let link = install_shortcut(&dir);

        let report = apply_to(&dir, true).unwrap();

        assert_eq!(status_of(&report, STEP).status, Status::Removed);
        assert_eq!(
            status_of(&report, "install_folder").status,
            Status::Preserved
        );
        assert!(!link.exists());
        assert!(root(&dir).exists());
    }

    #[test]
    fn missing_user_folders_block_shortcut_removal() {
        let dir = TestDir::new();
        let link = install_shortcut(&dir);
        let bare = UserEnv {
            local_app_data: Some(dir.0.clone().into_os_string()),
            ..Default::default()
        };

        let report = run_command(true, bare, &[]).unwrap();

        assert_eq!(status_of(&report, STEP).status, Status::Blocked);
        assert!(link.exists());
    }
}
