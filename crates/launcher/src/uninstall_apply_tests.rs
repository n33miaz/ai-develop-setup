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

/// An installation without versions whose launcher and control files were created by a start.
fn started(dir: &TestDir) -> PathBuf {
    let root = create_root(dir);
    write_step(dir, "install_folder");
    let folder = ads_private_dir::ControlDir::open_user_owned(&root, false).unwrap();
    folder.publish(LAUNCHER_FILE, b"launcher").unwrap();
    let digest = install::digest_of(folder.open_private_file(LAUNCHER_FILE).unwrap()).unwrap();
    journal::append(
        &folder,
        &config().apply_journal_file,
        LAUNCHER_STEP,
        journal::Outcome::Done,
        Some(&digest),
    )
    .unwrap();
    let control = root.join("launcher-control");
    let control = ads_private_dir::ControlDir::open_user_owned(&control, true).unwrap();
    for name in ["supervisor.lock", "daemon.lock", "state.json"] {
        control.publish(name, b"").unwrap();
    }
    root
}

#[test]
fn removes_the_root_launcher_and_the_control_files() {
    let dir = TestDir::new();
    let root = started(&dir);
    let planned = uninstall::run_command(env(&dir).local_app_data).unwrap();
    assert!(
        planned
            .items
            .iter()
            .all(|item| matches!(item.action, Action::RemoveFile | Action::RemoveFolder)),
        "{planned:?}"
    );
    assert_eq!(planned.items.len(), 3);

    let report = apply_to(&dir, true).unwrap();

    for id in [LAUNCHER_STEP, CONTROL_ITEM, "install_folder"] {
        assert_eq!(status_of(&report, id).status, Status::Removed, "{report:?}");
    }
    assert!(!root.exists());
}

#[test]
fn files_the_launcher_does_not_create_stay_in_the_control_folder() {
    let dir = TestDir::new();
    let root = started(&dir);
    let own = root.join("launcher-control/installer.toml");
    fs::write(&own, b"dry_run = true").unwrap();

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, CONTROL_ITEM).status, Status::Preserved);
    assert_eq!(fs::read(&own).unwrap(), b"dry_run = true");
    assert!(!root.join("launcher-control/state.json").exists());
    assert!(!root.join(LAUNCHER_FILE).exists());
    assert!(!report.has_blocked());
}

#[test]
fn a_folder_under_a_control_file_name_is_planned_and_applied_as_preserved() {
    let dir = TestDir::new();
    let root = started(&dir);
    let odd = root.join("launcher-control/stop");
    fs::create_dir(&odd).unwrap();

    let planned = uninstall::run_command(env(&dir).local_app_data).unwrap();
    let report = apply_to(&dir, true).unwrap();

    let item = planned.items.iter().find(|item| item.id == CONTROL_ITEM);
    assert_eq!(item.unwrap().action, Action::PreserveFolder);
    assert_eq!(status_of(&report, CONTROL_ITEM).status, Status::Preserved);
    assert!(odd.is_dir());
}

#[test]
fn a_changed_launcher_is_left_in_place() {
    let dir = TestDir::new();
    let root = started(&dir);
    fs::write(root.join(LAUNCHER_FILE), b"someone else wrote this").unwrap();

    let planned = uninstall::run_command(env(&dir).local_app_data).unwrap();
    for id in [LAUNCHER_STEP, "install_folder"] {
        let item = planned.items.iter().find(|item| item.id == id).unwrap();
        assert_eq!(item.action, Action::NotRemovable, "{planned:?}");
    }

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, LAUNCHER_STEP).status, Status::Blocked);
    assert_eq!(status_of(&report, "install_folder").status, Status::Blocked);
    assert_eq!(
        fs::read(root.join(LAUNCHER_FILE)).unwrap(),
        b"someone else wrote this"
    );
}

#[test]
fn a_running_program_blocks_the_uninstall_and_keeps_its_launcher() {
    let dir = TestDir::new();
    let root = started(&dir);
    let control =
        ads_private_dir::ControlDir::open_user_owned(&root.join("launcher-control"), false)
            .unwrap();
    let lock = control.lock_file("supervisor.lock").unwrap();
    lock.try_lock().unwrap();

    let report = apply_to(&dir, true).unwrap();

    let item = status_of(&report, CONTROL_ITEM);
    assert_eq!(item.status, Status::Blocked);
    assert!(item.reason.as_deref().unwrap().contains("is running"));
    assert_eq!(status_of(&report, LAUNCHER_STEP).status, Status::Blocked);
    assert!(root.join(LAUNCHER_FILE).exists());
    assert!(root.join("launcher-control/state.json").exists());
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

#[test]
fn a_start_during_the_cleanup_is_refused_or_keeps_its_own_files() {
    let dir = TestDir::new();
    let root = started(&dir);
    let folder = root.join("launcher-control");
    let mut running = None;
    let mut taken_after = None;

    let item = remove_control_with(&root, &ControlFiles::defaults().unwrap(), |name| {
        // What a start does first.
        let control = ads_private_dir::ControlDir::open_user_owned(&folder, false).unwrap();
        if running.is_none()
            && let Ok(lock) = control.lock_file("supervisor.lock")
            && lock.try_lock().is_ok()
        {
            control.lock_file("daemon.lock").unwrap();
            running = Some(lock);
            taken_after = Some(name.to_owned());
        }
    });

    // Only the removal of the last file lets a start in, and nothing it creates is removed.
    assert_eq!(taken_after.as_deref(), Some("supervisor.lock"));
    let item = item.unwrap();
    assert_eq!(item.status, Status::Blocked, "{item:?}");
    assert!(item.reason.unwrap().contains("is running"));
    for name in ["supervisor.lock", "daemon.lock"] {
        assert!(folder.join(name).is_file(), "{name}");
    }
}

/// Runs `remove` and puts another file under `name` between the check and the removal.
fn replaced_before_the_removal(dir: &TestDir, name: &str, remove: impl FnOnce(&Path) -> Item) {
    let root = root(dir);
    let (path, moved) = (root.join(name), dir.0.join("moved"));
    let replaced = path.clone();
    let swap = move || {
        fs::rename(&replaced, moved).unwrap();
        fs::write(&replaced, "other").unwrap();
    };
    ads_private_dir::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
    let item = remove(&root);
    assert_eq!(item.status, Status::Blocked, "{item:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), "other");
}

#[test]
fn a_file_that_replaces_a_control_file_is_kept() {
    let dir = TestDir::new();
    started(&dir);
    replaced_before_the_removal(&dir, "launcher-control/state.json", |root| {
        remove_control(root, &ControlFiles::defaults().unwrap()).unwrap()
    });
}

#[test]
fn a_file_that_replaces_the_launcher_is_kept() {
    let dir = TestDir::new();
    let root = started(&dir);
    let recorded = uninstall::launcher_digest(&root).unwrap().unwrap();
    replaced_before_the_removal(&dir, LAUNCHER_FILE, |root| {
        remove_launcher(root, &[recorded], false)
    });
}

/// The launcher with the recorded digest has the name only while the digest is taken.
#[test]
fn the_launcher_removed_is_the_one_whose_digest_was_read() {
    let dir = TestDir::new();
    let root = started(&dir);
    let recorded = uninstall::launcher_digest(&root).unwrap().unwrap();
    let path = root.join(LAUNCHER_FILE);
    let [own, other] = ["own", "other"].map(|name| dir.0.join(name));
    fs::rename(&path, &own).unwrap();
    let folder = journal::open(&root).unwrap();
    folder.publish(LAUNCHER_FILE, b"other").unwrap();
    let swap = |from: &Path, aside: &Path| {
        let (from, aside, path) = (from.to_owned(), aside.to_owned(), path.clone());
        Box::new(move || {
            fs::rename(&path, aside).unwrap();
            fs::rename(from, &path).unwrap();
        })
    };
    ads_private_dir::BEFORE_READ
        .with(|hook| *hook.borrow_mut() = Some((path.clone(), swap(&own, &other))));
    ads_private_dir::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(swap(&other, &own)));

    let item = remove_launcher(&root, &[recorded], false);

    assert_eq!(item.status, Status::Blocked, "{item:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "other");
}

#[test]
fn a_launcher_that_is_gone_before_the_removal_is_already_absent() {
    let dir = TestDir::new();
    let root = started(&dir);
    let recorded = uninstall::launcher_digest(&root).unwrap().unwrap();
    let (path, moved) = (root.join(LAUNCHER_FILE), dir.0.join("moved"));
    let take = move || fs::rename(path, moved).unwrap();
    ads_private_dir::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(take)));

    let item = remove_launcher(&root, &[recorded], false);

    assert_eq!(item.status, Status::AlreadyAbsent, "{item:?}");
}

/// The file that has the name of a lock may be the lock of another process.
#[test]
fn a_lock_that_is_not_the_one_held_is_kept() {
    for name in ["daemon.lock", "supervisor.lock"] {
        let dir = TestDir::new();
        let root = started(&dir);
        let path = root.join("launcher-control").join(name);
        let item = remove_control_with(&root, &ControlFiles::defaults().unwrap(), |removed| {
            if removed == "state.json" {
                fs::rename(&path, dir.0.join("moved")).unwrap();
                fs::write(&path, "other").unwrap();
            }
        });
        assert_eq!(item.unwrap().status, Status::Blocked, "{name}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "other", "{name}");
    }
}

/// The first file removed is one of the control folder, after the journal was read.
#[test]
fn a_journal_that_was_not_read_is_kept() {
    let dir = TestDir::new();
    let root = started(&dir);
    let (path, moved) = (root.join(config().apply_journal_file), dir.0.join("moved"));
    let replaced = path.clone();
    let swap = move || {
        fs::rename(&replaced, moved).unwrap();
        fs::write(&replaced, "other").unwrap();
    };
    ads_private_dir::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));

    let report = apply_to(&dir, true).unwrap();

    assert_eq!(status_of(&report, LAUNCHER_STEP).status, Status::Removed);
    assert_eq!(status_of(&report, "install_folder").status, Status::Blocked);
    assert_eq!(fs::read_to_string(path).unwrap(), "other");
}

#[test]
fn a_file_that_replaces_the_journal_is_kept() {
    let dir = TestDir::new();
    create_root(&dir);
    write_step(&dir, "install_folder");
    replaced_before_the_removal(&dir, &config().apply_journal_file, |root| {
        let journal = journal::open(root).unwrap();
        let journal = journal.open_shared_file(&config().apply_journal_file);
        remove_root(&config(), root, journal.unwrap(), false, false)
    });
}
