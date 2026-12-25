use super::*;
use crate::supervisor::tests::folder_link;
use std::io::Write;

#[path = "install/test_workspace.rs"]
mod test_workspace;
use test_workspace::{TestRoot, base, root_in};

#[cfg(windows)]
#[test]
fn retry_after_a_locked_pointer_refuses_to_overwrite_a_leftover_temp_file() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let root = root_in(&base());
    root.install_version("1", |_| Ok(())).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(root.pointer())
        .unwrap();
    assert!(
        root.install_version("2", |dir| fs::write(dir.join("bin"), "new"))
            .is_err()
    );
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    assert!(root.versions_dir().join("2/bin").is_file());
    drop(held);
    write(&root.pointer_temp(), "keep");
    root.install_version("2", |dir| fs::write(dir.join("bin"), "new"))
        .unwrap();
    assert_eq!(fs::read_to_string(root.pointer_temp()).unwrap(), "keep");
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "2");
}

#[test]
fn a_directory_without_a_receipt_is_neither_activated_nor_uninstalled() {
    let root = root_in(&base());
    root.install_version("1", |_| Ok(())).unwrap();
    let file = root.versions_dir().join("2/bin");
    write(&file, "same bytes");
    assert!(
        root.install_version("2", |dir| fs::write(dir.join("bin"), "same bytes"))
            .is_err()
    );
    assert!(root.plan_uninstall().is_err());
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    assert_eq!(fs::read_to_string(file).unwrap(), "same bytes");
}

#[test]
fn an_unowned_empty_root_is_not_a_removal_candidate() {
    let root = root_in(&base());
    create_dir(root.path(), &Identity::current().unwrap()).unwrap();
    let plan = root.plan_uninstall().unwrap();
    assert_eq!(plan.entries().count(), 0);
    root.uninstall(&plan).unwrap();
    assert!(root.path().is_dir());
}

#[test]
fn confirmed_plan_refuses_a_later_version_or_changed_payload() {
    for another_version in [true, false] {
        let root = root_in(&base());
        root.install_version("1", |dir| fs::write(dir.join("bin"), "original"))
            .unwrap();
        let plan = root.inventory().unwrap();
        assert!(plan.entries().any(|entry| entry == root.path()));
        let file = root.versions_dir().join("1/bin");
        let (pointer, content) = if another_version {
            root.install_version("2", |_| Ok(())).unwrap();
            ("2", "original")
        } else {
            write(&file, "modified");
            ("1", "modified")
        };
        assert!(root.uninstall(&plan).is_err());
        assert_eq!(fs::read_to_string(root.pointer()).unwrap(), pointer);
        assert_eq!(fs::read_to_string(file).unwrap(), content);
    }
}

#[test]
fn uninstall_refuses_a_version_with_foreign_or_modified_content() {
    for (name, contents) in [("notes.txt", "notes"), ("bin", "user replacement")] {
        let root = root_in(&base());
        root.install_version("1", |dir| {
            fs::write(dir.join("bin"), "installed")?;
            fs::write(dir.join("data"), "untouched")
        })
        .unwrap();
        let version = root.versions_dir().join("1");
        let foreign = version.join(name);
        write(&foreign, contents);
        assert!(root.inventory().is_err());
        assert!(root.plan_uninstall().is_err());
        assert_eq!(fs::read_to_string(foreign).unwrap(), contents);
        assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
        assert_eq!(
            fs::read_to_string(version.join("data")).unwrap(),
            "untouched"
        );
    }
}

#[test]
fn new_directory_members_invalidate_the_entire_confirmed_plan() {
    for kind in ["file", "directory", "link"] {
        let base = base();
        let root = root_in(&base);
        root.install_version("1", |dir| fs::write(dir.join("bin"), "installed"))
            .unwrap();
        let plan = root.inventory().unwrap();
        let version = root.versions_dir().join("1");
        let extra = version.join("new");
        let neighbor = base.join("neighbor");
        write(&neighbor.join("notes"), "keep");
        match kind {
            "file" => write(&extra, "notes"),
            "directory" => fs::create_dir(&extra).unwrap(),
            _ => folder_link(&extra, &neighbor),
        }
        assert!(root.uninstall(&plan).is_err());
        assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
        assert_eq!(
            fs::read_to_string(version.join("bin")).unwrap(),
            "installed"
        );
        assert!(extra.exists());
        assert_eq!(fs::read_to_string(neighbor.join("notes")).unwrap(), "keep");
    }
}

fn interrupted_activation() -> TestRoot {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "previous"))
        .unwrap();
    fs::create_dir(root.pointer_temp()).unwrap();
    assert!(
        root.install_version("2", |dir| fs::write(dir.join("bin"), "next"))
            .is_err()
    );
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    assert!(root.versions_dir().join("2/bin").is_file());
    fs::remove_dir(root.pointer_temp()).unwrap();
    root
}

#[cfg(windows)]
#[test]
fn retry_after_failed_activation_verifies_the_package_and_switches_current() {
    let root = interrupted_activation();
    let reopened = layout().root(root.path(), &[]).unwrap();
    let partial = root.versions_dir().join(".2.partial/notes");
    write(&partial, "interrupted retry");
    for _ in 0..2 {
        assert!(
            reopened
                .install_version("2", |dir| fs::write(dir.join("bin"), "wrong"))
                .is_err()
        );
        assert!(!root.versions_dir().join(".2.verify").exists());
    }
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    reopened
        .install_version("2", |dir| fs::write(dir.join("bin"), "next"))
        .unwrap();
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "2");
    assert!(!root.versions_dir().join(".2.verify").exists());
    assert_eq!(fs::read_to_string(partial).unwrap(), "interrupted retry");
    assert_eq!(
        fs::read_to_string(root.versions_dir().join("1/bin")).unwrap(),
        "previous"
    );
}

#[test]
fn retry_after_failed_activation_preserves_a_modified_published_version() {
    let root = interrupted_activation();
    let file = root.versions_dir().join("2/bin");
    write(&file, "mine");
    for _ in 0..2 {
        assert!(
            root.install_version("2", |dir| fs::write(dir.join("bin"), "next"))
                .is_err()
        );
        assert!(!root.versions_dir().join(".2.verify").exists());
    }
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    assert_eq!(fs::read_to_string(file).unwrap(), "mine");
}

fn versions_listing(root: &ProductRoot) -> BTreeSet<OsString> {
    fs::read_dir(root.versions_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect()
}

#[test]
fn retry_without_removal_support_refuses_before_staging_every_time() {
    let root = interrupted_activation();
    let before = versions_listing(&root);
    for _ in 0..3 {
        let error = root
            .install_with(
                "2",
                |dir| fs::write(dir.join("bin"), "next"),
                Unlink::Unsupported,
                fs::File::sync_all,
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
    assert_eq!(versions_listing(&root), before);
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    // No leftover blocks the uninstall plan either.
    assert!(root.inventory().is_ok());
    #[cfg(windows)]
    {
        root.install_version("2", |dir| fs::write(dir.join("bin"), "next"))
            .unwrap();
        assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "2");
    }
}

#[test]
fn a_leftover_verification_folder_is_kept_until_moved_by_the_owner() {
    let root = interrupted_activation();
    let leftover = root.versions_dir().join(".2.verify");
    write(&leftover.join("notes"), "mine");
    let error = root
        .install_version("2", |dir| fs::write(dir.join("bin"), "next"))
        .unwrap_err();
    #[cfg(windows)]
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    #[cfg(not(windows))]
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(root.plan_uninstall().is_err());
    assert_eq!(fs::read_to_string(leftover.join("notes")).unwrap(), "mine");
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    let saved = root.path().parent().unwrap().join("saved");
    fs::rename(&leftover, &saved).unwrap();
    #[cfg(windows)]
    {
        root.install_version("2", |dir| fs::write(dir.join("bin"), "next"))
            .unwrap();
        assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "2");
    }
    assert_eq!(fs::read_to_string(saved.join("notes")).unwrap(), "mine");
}

#[test]
fn moving_out_an_unactivated_version_lets_a_fresh_install_finish() {
    let root = interrupted_activation();
    let quarantine = root.path().parent().unwrap().join("quarantine");
    fs::create_dir(&quarantine).unwrap();
    for name in ["2", ".2.pending"] {
        fs::rename(root.versions_dir().join(name), quarantine.join(name)).unwrap();
    }
    root.install_with(
        "2",
        |dir| fs::write(dir.join("bin"), "next"),
        Unlink::Unsupported,
        fs::File::sync_all,
    )
    .unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("2"));
    assert_eq!(
        fs::read_to_string(quarantine.join("2/bin")).unwrap(),
        "next"
    );
}

#[test]
fn a_failed_pointer_sync_keeps_the_previous_version_current() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "previous"))
        .unwrap();
    let error = root
        .install_with(
            "2",
            |dir| fs::write(dir.join("bin"), "next"),
            Unlink::PLATFORM,
            |_| Err(io::Error::other("sync failed")),
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "sync failed");
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1"));
    assert!(root.versions_dir().join(".2.pending").is_file());
    #[cfg(not(windows))]
    assert_eq!(fs::read_to_string(root.pointer_temp()).unwrap(), "2");
    #[cfg(windows)]
    {
        assert!(!root.pointer_temp().exists());
        root.install_version("2", |dir| fs::write(dir.join("bin"), "next"))
            .unwrap();
        let plan = root.plan_uninstall().unwrap();
        root.uninstall(&plan).unwrap();
        assert!(!root.path().exists());
    }
}

#[cfg(not(windows))]
#[test]
fn a_pointer_temp_replaced_after_a_failed_sync_is_kept() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "previous"))
        .unwrap();
    let temp = root.pointer_temp();
    root.install_with(
        "2",
        |dir| fs::write(dir.join("bin"), "next"),
        Unlink::PLATFORM,
        |_| {
            fs::remove_file(&temp)?;
            fs::write(&temp, "someone else's file")?;
            Err(io::Error::other("sync failed"))
        },
    )
    .unwrap_err();
    assert_eq!(fs::read_to_string(&temp).unwrap(), "someone else's file");
}

#[test]
fn a_same_content_replacement_of_a_failed_pointer_temp_is_never_removed() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "previous"))
        .unwrap();
    let temp = root.pointer_temp();
    let mut replaced = false;
    let error = root
        .install_with(
            "2",
            |dir| fs::write(dir.join("bin"), "next"),
            Unlink::PLATFORM,
            |_| {
                if fs::remove_file(&temp).is_ok() {
                    fs::write(&temp, "2")?;
                    replaced = true;
                }
                Err(io::Error::other("sync failed"))
            },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "sync failed");
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    if replaced {
        assert_eq!(fs::read_to_string(&temp).unwrap(), "2");
    } else {
        assert!(!temp.exists());
    }
}

#[test]
fn a_failed_receipt_rename_is_finished_by_installing_again_without_staging() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "previous"))
        .unwrap();
    let blocker = root.versions_dir().join(".2.receipt");
    let error = root
        .install_with(
            "2",
            |dir| fs::write(dir.join("bin"), "next"),
            Unlink::PLATFORM,
            |_| fs::create_dir(&blocker),
        )
        .unwrap_err();
    assert!(error.to_string().contains("again to finish"), "{error}");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("2"));
    assert!(root.versions_dir().join(".2.pending").is_file());
    fs::remove_dir(&blocker).unwrap();
    root.install_with(
        "2",
        |_| panic!("the package must not be staged again"),
        Unlink::Unsupported,
        |_| panic!("the pointer already names the version"),
    )
    .unwrap();
    assert!(blocker.is_file());
    assert!(!root.versions_dir().join(".2.pending").exists());
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "2");
    assert!(root.inventory().is_ok());
}

#[test]
fn finishing_a_pending_receipt_refuses_a_modified_version() {
    let root = root_in(&base());
    let blocker = root.versions_dir().join(".2.receipt");
    root.install_with(
        "2",
        |dir| fs::write(dir.join("bin"), "next"),
        Unlink::PLATFORM,
        |_| fs::create_dir(&blocker),
    )
    .unwrap_err();
    fs::remove_dir(&blocker).unwrap();
    write(&root.versions_dir().join("2/bin"), "mine");
    let error = root
        .install_with("2", |_| Ok(()), Unlink::Unsupported, |_| Ok(()))
        .unwrap_err();
    assert_ne!(error.kind(), io::ErrorKind::Unsupported);
    assert!(root.versions_dir().join(".2.pending").is_file());
    assert_eq!(
        fs::read_to_string(root.versions_dir().join("2/bin")).unwrap(),
        "mine"
    );
}

#[test]
fn a_version_folder_created_during_staging_is_preserved() {
    let root = root_in(&base());
    let target = root.versions_dir().join("2");
    let error = root
        .install_version("2", |dir| {
            fs::create_dir(&target)?;
            fs::write(dir.join("bin"), "next")
        })
        .unwrap_err();
    assert!(error.kind() != io::ErrorKind::Unsupported, "{error}");
    assert!(target.is_dir());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert_eq!(
        fs::read_to_string(root.versions_dir().join(".2.partial/bin")).unwrap(),
        "next"
    );
    assert_eq!(root.current_version().unwrap(), None);
}

#[test]
fn a_pointer_with_a_trailing_newline_is_current_for_no_reader() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "installed"))
        .unwrap();
    write(
        &root.pointer(),
        "1
",
    );
    assert_eq!(root.current_version().unwrap(), None);
    assert!(root.inventory().is_err());
    assert!(root.recorded_pointer().is_err());
}

#[cfg(windows)]
#[test]
fn a_held_versions_folder_is_an_error_and_not_a_missing_version() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "installed"))
        .unwrap();
    let held = crate::supervisor::tests::hold_folder(&root.versions_dir());

    let error = root.current_version().unwrap_err();

    assert_eq!(error.raw_os_error(), Some(32), "{error}");
    drop(held);
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1"));
}

#[test]
fn only_a_missing_folder_or_another_entry_type_leaves_no_current_version() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "installed"))
        .unwrap();
    let version = root.versions_dir().join("1");
    let moved = root.path().join("moved");
    fs::rename(&version, &moved).unwrap();
    assert_eq!(root.current_version().unwrap(), None);

    write(&version, "a file");
    assert_eq!(root.current_version().unwrap(), None);

    fs::remove_file(&version).unwrap();
    fs::rename(&moved, &version).unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1"));
}

#[test]
fn only_the_recovery_switch_leaves_a_version_without_a_receipt() {
    let root = root_in(&base());
    for version in ["1", "2", "3"] {
        root.install_version(version, |dir| fs::write(dir.join("bin"), version))
            .unwrap();
    }
    fs::remove_file(root.versions_dir().join(".3.receipt")).unwrap();

    assert!(root.switch_current("1").is_err());
    assert!(root.switch_back("2", "1").is_err());
    assert_eq!(root.read_pointer().unwrap(), "3");

    root.switch_back("3", "1").unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1"));
}

fn grant_access_to_others(path: &Path) {
    #[cfg(windows)]
    assert!(
        std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", "*S-1-1-0:(OI)(CI)RX"])
            .output()
            .unwrap()
            .status
            .success()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_root_open_to_other_accounts_is_refused_before_anything_is_written() {
    let root = root_in(&base());
    create_dir(root.path(), &Identity::current().unwrap()).unwrap();
    grant_access_to_others(root.path());
    let error = root
        .install_version("1", |dir| fs::write(dir.join("bin"), "x"))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!root.versions_dir().exists());
    assert!(!root.pointer().exists());
    for refused in [
        root.plan_uninstall().map(drop),
        root.current_version().map(drop),
    ] {
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
    assert!(root.path().is_dir());
}

#[test]
fn a_versions_folder_open_to_other_accounts_blocks_install_and_uninstall() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), "installed"))
        .unwrap();
    grant_access_to_others(&root.versions_dir());
    let error = root
        .install_version("2", |dir| fs::write(dir.join("bin"), "next"))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!root.versions_dir().join("2").exists());
    assert!(!root.versions_dir().join(".2.partial").exists());
    assert_eq!(
        root.plan_uninstall().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1");
    assert_eq!(
        fs::read_to_string(root.versions_dir().join("1/bin")).unwrap(),
        "installed"
    );
}

fn layout() -> Layout {
    Layout::load().unwrap()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn defaults_are_valid() {
    layout();
}

#[test]
fn reserved_device_names_are_refused_in_layout_and_version_components() {
    // Basic reserved names (case-insensitive)
    for name in [
        "NUL", "nul", "Con", "PRN", "Aux", "COM1", "com9", "LPT1", "lpt9",
    ] {
        let mut layout = layout();
        layout.versions_dir_name = name.into();
        assert!(
            layout.validate().is_err(),
            "{name} should be rejected in layout"
        );
        assert!(
            !safe_name(name, MAX_VERSION_LEN),
            "{name} should be rejected as version"
        );
    }
    // Reserved names with extensions
    for name in [
        "NUL.txt", "con.log", "COM1.exe", "LPT9.sys", "Prn.dat", "AUX.bin",
    ] {
        let mut layout = layout();
        layout.versions_dir_name = name.into();
        assert!(
            layout.validate().is_err(),
            "{name} should be rejected in layout"
        );
        assert!(
            !safe_name(name, MAX_VERSION_LEN),
            "{name} should be rejected as version"
        );
    }
    // Reserved names with trailing spaces (Windows also reserves these)
    for name in ["NUL ", "CON ", "PRN ", "AUX ", "COM1 ", "LPT9 "] {
        let mut layout = layout();
        layout.versions_dir_name = name.into();
        assert!(
            layout.validate().is_err(),
            "{name:?} should be rejected in layout"
        );
        assert!(
            !safe_name(name, MAX_VERSION_LEN),
            "{name:?} should be rejected as version"
        );
    }
    // Reserved names with extensions and trailing spaces
    for name in ["NUL.txt ", "con.log ", "COM1.exe ", "LPT9.sys "] {
        let mut layout = layout();
        layout.versions_dir_name = name.into();
        assert!(
            layout.validate().is_err(),
            "{name:?} should be rejected in layout"
        );
        assert!(
            !safe_name(name, MAX_VERSION_LEN),
            "{name:?} should be rejected as version"
        );
    }
    // Names that should be allowed (not reserved)
    for name in [
        "COM10", "LPT10", "normal", "version1", "my-app", "NULX", "CONN",
    ] {
        let mut layout = layout();
        layout.versions_dir_name = name.into();
        assert!(
            layout.validate().is_ok(),
            "{name} should be allowed in layout"
        );
        assert!(
            safe_name(name, MAX_VERSION_LEN),
            "{name} should be allowed as version"
        );
    }
}

#[test]
fn interrupted_receipt_write_leaves_no_pending_record_and_allows_retry() {
    let base = base();
    let root = root_in(&base);
    root.install_version("1", |_| Ok(())).unwrap();
    let staging = root.versions_dir().join(".2.partial");
    fs::create_dir(&staging).unwrap();
    let pending = root.versions_dir().join(".2.pending");
    let failed = receipt::publish_pending(&staging, &pending, |writer| {
        writer.write_all(b"{")?;
        Err(io::Error::other("interrupted write"))
    });
    assert!(failed.is_err());
    assert!(!pending.exists());
    assert_eq!(fs::read(root.pointer()).unwrap(), b"1");
    fs::rename(&staging, base.join("saved")).unwrap();
    root.install_version("2", |dir| fs::write(dir.join(".receipt.0.tmp"), b"payload"))
        .unwrap();
    assert_eq!(fs::read(root.pointer()).unwrap(), b"2");
    assert_eq!(
        fs::read(root.versions_dir().join("2/.receipt.0.tmp")).unwrap(),
        b"payload"
    );
    assert_eq!(fs::read(base.join("saved/.receipt.0.tmp")).unwrap(), b"{");
}

#[test]
fn receipt_publication_preserves_an_existing_pending_record() {
    let base = base();
    let staging = base.join("staging");
    fs::create_dir(&staging).unwrap();
    let pending = base.join(".1.pending");
    write(&pending, "previous");
    assert!(receipt::publish_pending(&staging, &pending, |file| file.write_all(b"new")).is_err());
    assert_eq!(fs::read(pending).unwrap(), b"previous");
}

#[cfg(windows)]
#[test]
fn unrecorded_streams_on_files_and_directories_preserve_the_installation() {
    for relative in ["current", "versions/1/bin", "versions/1", ""] {
        let root = root_in(&base());
        root.install_version("1", |dir| fs::write(dir.join("bin"), b"installed"))
            .unwrap();
        let plan = root.plan_uninstall().unwrap();
        let mut stream = root.path().to_owned();
        if !relative.is_empty() {
            stream.push(relative);
        }
        let mut stream = stream.into_os_string();
        stream.push(":notes");
        fs::write(&stream, b"keep").unwrap();
        assert!(root.plan_uninstall().is_err());
        assert!(root.uninstall(&plan).is_err());
        assert_eq!(fs::read(stream).unwrap(), b"keep");
        assert_eq!(fs::read(root.pointer()).unwrap(), b"1");
        assert!(plan.entries().all(Path::exists));
    }
}

#[cfg(windows)]
#[test]
fn verified_handles_exclude_writes_and_replacement_until_removal() {
    let base = base();
    let root = root_in(&base);
    root.install_version("1", |dir| fs::write(dir.join("bin"), b"installed"))
        .unwrap();
    let plan = root.plan_uninstall().unwrap();
    let prepared = removal::Removal::prepare(&plan).unwrap();
    let file = root.versions_dir().join("1/bin");
    let replacement = base.join("replacement");
    write(&replacement, "keep");
    for path in [&file, root.path()] {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":notes");
        assert!(fs::File::create_new(stream).is_err());
    }
    assert!(fs::OpenOptions::new().write(true).open(&file).is_err());
    assert!(fs::rename(&replacement, &file).is_err());
    assert!(fs::rename(root.path(), base.join("moved")).is_err());
    prepared.execute().unwrap();
    assert_eq!(fs::read(replacement).unwrap(), b"keep");
    assert!(!root.path().exists());
}

#[cfg(windows)]
#[test]
fn same_bytes_and_empty_directory_replacements_invalidate_the_plan() {
    for name in ["bin", "empty"] {
        let base = base();
        let root = root_in(&base);
        root.install_version("1", |dir| {
            fs::create_dir(dir.join("empty"))?;
            fs::write(dir.join("bin"), b"same")
        })
        .unwrap();
        let plan = root.plan_uninstall().unwrap();
        let leaf = root.versions_dir().join("1").join(name);
        fs::rename(&leaf, base.join("original")).unwrap();
        if name == "bin" {
            write(&leaf, "same");
        } else {
            fs::create_dir(&leaf).unwrap();
        }
        assert!(removal::Removal::prepare(&plan).is_err());
        assert!(root.uninstall(&plan).is_err());
        assert!(leaf.exists());
        assert_eq!(fs::read(root.pointer()).unwrap(), b"1");
        assert_eq!(
            fs::read(root.versions_dir().join("1/bin")).unwrap(),
            b"same"
        );
    }
}

#[cfg(windows)]
#[test]
fn planned_root_that_gains_a_file_survives_execution() {
    let root = root_in(&base());
    root.install_version("1", |_| Ok(())).unwrap();
    let plan = root.plan_uninstall().unwrap();
    assert!(plan.entries().any(|p| p == root.path()));
    let prepared = removal::Removal::prepare(&plan).unwrap();
    write(&root.path().join("keep"), "mine");
    assert!(prepared.execute().is_err());
    assert_eq!(fs::read(root.path().join("keep")).unwrap(), b"mine");
    assert!(plan.entries().all(Path::exists));
}

#[test]
fn unsupported_unlink_preserves_every_entry_and_offers_no_removal() {
    let root = root_in(&base());
    root.install_version("1", |dir| fs::write(dir.join("bin"), b"original"))
        .unwrap();
    assert_eq!(
        root.plan_uninstall_with(Unlink::Unsupported)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    let inventory = root.inventory().unwrap();
    assert!(inventory.entries().any(|p| p == root.path()));
    // The plan still matches, so only the missing unlink can refuse the removal.
    assert!(root.inventory().unwrap() == inventory);
    assert_eq!(
        root.uninstall_with(&inventory, Unlink::Unsupported)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert!(inventory.entries().all(Path::exists));
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1"));
    assert_eq!(
        fs::read(root.versions_dir().join("1/bin")).unwrap(),
        b"original"
    );
}

#[cfg(windows)]
#[test]
fn install_then_uninstall_leaves_nothing_and_keeps_neighbors() {
    let base = base();
    let neighbor = base.join("neighbor.txt");
    let neighbor_in_dir = base.join("other-app").join("data.txt");
    write(&neighbor, "keep");
    write(&neighbor_in_dir, "keep");
    let root = root_in(&base);

    root.install_version("0.1.0-dev.1", |dir| {
        write(&dir.join("ads-launcher.exe"), "bin");
        write(&dir.join("assets").join("deep").join("a.txt"), "a");
        write(&dir.join("empty.txt"), "");
        Ok(())
    })
    .unwrap();
    assert_eq!(
        root.current_version().unwrap().as_deref(),
        Some("0.1.0-dev.1")
    );

    let plan = root.plan_uninstall().unwrap();
    assert!(plan.entries().all(|p| p.starts_with(root.path())));
    assert!(root.path().exists(), "the dry run must remove nothing");
    root.uninstall(&plan).unwrap();

    assert!(!root.path().exists());
    assert_eq!(fs::read_to_string(&neighbor).unwrap(), "keep");
    assert_eq!(fs::read_to_string(&neighbor_in_dir).unwrap(), "keep");
}

#[test]
fn current_pointer_switches_between_versions_and_keeps_the_old_folder() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    root.install_version("1.1.0", |dir| fs::write(dir.join("f"), "2"))
        .unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.1.0"));
    assert!(root.path().join("versions/1.0.0/f").is_file());
    assert!(root.install_version("1.1.0", |_| Ok(())).is_err());
}

#[test]
fn failed_install_preserves_unreceipted_staging_and_the_previous_pointer() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let result = root.install_version("2.0.0", |dir| {
        fs::write(dir.join("half"), "x")?;
        Err(io::Error::other("interrupted"))
    });
    assert!(result.is_err());
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    assert!(!root.path().join("versions/2.0.0").exists());
    assert_eq!(
        fs::read(root.versions_dir().join(".2.0.0.partial/half")).unwrap(),
        b"x"
    );
}

#[test]
fn failed_staging_cleanup_preserves_the_pointer_and_population_error() {
    let mut layout = layout();
    layout.uninstall_max_depth = 1;
    let base = base();
    let root = layout.root_in(&base, &[]).unwrap();
    root.install_version("1.0.0", |_| Ok(())).unwrap();
    let error = root
        .install_version("2.0.0", |dir| {
            fs::create_dir_all(dir.join("one/two"))?;
            Err(io::Error::other("population failed"))
        })
        .unwrap_err();

    assert_eq!(error.to_string(), "population failed");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    let leftover = root.path().join("versions/.2.0.0.partial/one/two");
    assert!(leftover.is_dir());
    assert!(root.install_version("2.0.0", |_| Ok(())).is_err());
    fs::rename(
        root.versions_dir().join(".2.0.0.partial"),
        root.path().join("saved"),
    )
    .unwrap();
    root.install_version("2.0.0", |_| Ok(())).unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("2.0.0"));
    assert!(!root.path().join("versions/2.0.0/one").exists());
}

#[test]
fn a_version_named_like_staging_survives_installing_its_base_name() {
    let root = root_in(&base());
    root.install_version("1.0.0.partial", |dir| fs::write(dir.join("f"), "kept"))
        .unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "new"))
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("versions/1.0.0.partial/f")).unwrap(),
        "kept"
    );
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));

    root.install_version("2.0.0.partial", |dir| fs::write(dir.join("f"), "kept"))
        .unwrap();
    let failed = root.install_version("2.0.0", |_| Err(io::Error::other("interrupted")));
    assert!(failed.is_err());
    assert_eq!(
        fs::read_to_string(root.path().join("versions/2.0.0.partial/f")).unwrap(),
        "kept"
    );
}

#[test]
fn rejects_unsafe_version_names() {
    let root = root_in(&base());
    for bad in [
        "", "..", "../x", "a/b", "a\\b", ".hidden", "x.", "a b", "NuL.bin", "CON",
    ] {
        assert!(root.install_version(bad, |_| Ok(())).is_err(), "{bad:?}");
    }
}

#[cfg(windows)]
#[test]
fn uninstall_leaves_a_root_that_holds_a_foreign_file() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    write(&root.path().join("notes.txt"), "user file");
    let plan = root.plan_uninstall().unwrap();
    assert!(!plan.entries().any(|entry| entry == root.path()));
    root.uninstall(&plan).unwrap();
    assert!(root.path().join("notes.txt").is_file());
    assert!(!root.path().join("versions").exists());
}

#[test]
fn uninstall_with_an_invalid_root_is_refused() {
    let base = base();
    let layout = layout();
    let name = layout.product_dir_name.clone();
    let profile = base.join("profile");
    let protected = [profile.clone()];
    let drive_root = base.ancestors().last().unwrap().to_path_buf();

    let cases: Vec<(&str, PathBuf)> = vec![
        ("empty", PathBuf::new()),
        ("relative", PathBuf::from(&name)),
        ("drive root", drive_root.clone()),
        ("drive root plus name", drive_root.join(&name)),
        ("user profile", profile.clone()),
        ("wrong name", base.join("Documents")),
        ("parent traversal", base.join("x").join("..").join(&name)),
    ];
    for (label, path) in cases {
        assert!(layout.root(&path, &protected).is_err(), "{label}");
    }
    // A product root that contains a protected folder is refused even with the right name.
    let outer = base.join(&name);
    assert!(layout.root(&outer, &[outer.join("home")]).is_err());
    assert!(layout.root(&outer, std::slice::from_ref(&outer)).is_err());
    // A product folder inside the profile is still a valid product root.
    assert!(layout.root(&profile.join(&name), &protected).is_ok());
}

#[test]
fn refused_root_removes_nothing() {
    let base = base();
    let victim = base.join("Documents");
    write(&victim.join("report.txt"), "mine");
    assert!(layout().root(&victim, &[]).is_err());
    assert!(victim.join("report.txt").is_file());
}

#[test]
fn plan_from_another_root_is_refused() {
    let base = base();
    let a = layout()
        .root(&base.join("a").join("ai-develop-setup"), &[])
        .unwrap();
    let b = layout()
        .root(&base.join("b").join("ai-develop-setup"), &[])
        .unwrap();
    a.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    b.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = a.inventory().unwrap();
    assert!(b.uninstall(&plan).is_err());
    assert!(b.path().join("versions/1.0.0/f").is_file());
}

#[test]
fn too_deep_tree_is_refused_before_anything_is_removed() {
    let mut layout = layout();
    layout.uninstall_max_depth = 2;
    let base = base();
    let root = layout.root_in(&base, &[]).unwrap();
    root.install_version("1.0.0", |_| Ok(())).unwrap();
    write(&root.versions_dir().join("1.0.0/a/b/c/d/f"), "x");
    assert!(root.plan_uninstall().is_err());
    assert!(root.path().join("versions/1.0.0/a/b/c/d/f").is_file());
}

#[test]
fn a_name_equal_to_the_pointer_temp_file_is_refused() {
    let mut clashes = vec!["current.tmp"];
    if cfg!(windows) {
        clashes.push("CURRENT.TMP");
    }
    for clash in clashes {
        let mut layout = layout();
        layout.versions_dir_name = clash.to_owned();
        assert!(layout.validate().is_err(), "{clash}");
    }
}

#[test]
fn a_linked_product_root_is_refused_and_its_target_kept() {
    let base = base();
    let root = layout()
        .root(&base.join("a").join("ai-develop-setup"), &[])
        .unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = root.inventory().unwrap();
    let real = base.join("real");
    #[cfg(windows)]
    {
        assert!(fs::rename(root.path(), &real).is_err());
        drop(plan);
    }
    fs::rename(root.path(), &real).unwrap();
    folder_link(root.path(), &real);
    let trailing = layout().root(&root.path().join(""), &[]).unwrap();
    assert_eq!(trailing.path().as_os_str(), root.path().as_os_str());
    assert!(trailing.plan_uninstall().is_err());

    assert!(root.plan_uninstall().is_err());
    #[cfg(unix)]
    assert!(root.uninstall(&plan).is_err());
    assert!(real.join("versions/1.0.0/f").is_file());
    assert!(real.join("current").is_file());
}

#[test]
fn an_empty_or_relative_xdg_data_home_falls_back_to_home() {
    let home = base();
    let fallback = Some(home.join(".local/share"));
    for bad in ["", "relative/data"] {
        let got = xdg_data_dir(Some(bad.into()), Some(home.as_os_str().to_owned()));
        assert_eq!(got, fallback, "{bad:?}");
    }
    let xdg = home.join("xdg");
    let got = xdg_data_dir(Some(xdg.clone().into()), Some(home.as_os_str().to_owned()));
    assert_eq!(got, Some(xdg));
    assert_eq!(
        xdg_data_dir(None, Some(home.as_os_str().to_owned())),
        fallback
    );
}

#[test]
fn a_stale_pointer_temp_linked_elsewhere_leaves_its_target_intact() {
    let base = base();
    let outside = base.join("outside.txt");
    write(&outside, "mine");
    let root = root_in(&base);
    create_dir(root.path(), &Identity::current().unwrap()).unwrap();
    fs::hard_link(&outside, root.path().join("current.tmp")).unwrap();

    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    assert_eq!(fs::read_to_string(root.pointer_temp()).unwrap(), "mine");
}

#[test]
fn staging_without_a_receipt_is_preserved_until_moved_by_the_owner() {
    let base = base();
    let root = root_in(&base);
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let staging = root.versions_dir().join(".2.0.0.partial");
    write(&staging.join("notes"), "mine");
    assert!(root.plan_uninstall().is_err());
    assert!(root.install_version("2.0.0", |_| Ok(())).is_err());
    assert_eq!(fs::read_to_string(staging.join("notes")).unwrap(), "mine");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    fs::rename(staging, base.join("saved")).unwrap();
    root.install_version("2.0.0", |_| Ok(())).unwrap();
    #[cfg(windows)]
    root.uninstall(&root.plan_uninstall().unwrap()).unwrap();
    assert_eq!(
        fs::read_to_string(base.join("saved/notes")).unwrap(),
        "mine"
    );
}

#[test]
fn rejected_plan_leaves_pointer_and_all_installed_files_intact() {
    let base = base();
    let outside = base.join("outside");
    write(&outside.join("keep.txt"), "keep");
    let root = root_in(&base);
    root.install_version("1.0.0", |dir| {
        write(&dir.join("f"), "1");
        write(&dir.join("g"), "2");
        Ok(())
    })
    .unwrap();
    let plan = root.inventory().unwrap();

    let f = root.path().join("versions/1.0.0/f");
    fs::remove_file(&f).unwrap();
    folder_link(&f, &outside);

    assert!(root.uninstall(&plan).is_err());
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    assert!(root.path().join("current").is_file());
    assert_eq!(
        fs::read_to_string(root.path().join("versions/1.0.0/g")).unwrap(),
        "2"
    );
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn a_version_dir_swapped_for_a_link_after_planning_keeps_outside_files() {
    let base = base();
    let outside = base.join("outside");
    write(&outside.join("f"), "outside");
    let root = layout().root_in(&base, &[]).unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = root.inventory().unwrap();

    let version_dir = root.path().join("versions/1.0.0");
    #[cfg(windows)]
    {
        assert!(fs::rename(&version_dir, base.join("backup")).is_err());
        drop(plan);
    }
    fs::rename(&version_dir, base.join("backup")).unwrap();
    folder_link(&version_dir, &outside);

    // Each file must be refused even before the separate check of the planned directories.
    assert!(root.check_planned_file(&version_dir.join("f")).is_err());
    assert!(root.plan_uninstall().is_err());
    #[cfg(unix)]
    assert!(root.uninstall(&plan).is_err());
    assert_eq!(fs::read_to_string(outside.join("f")).unwrap(), "outside");
    assert_eq!(fs::read_to_string(root.pointer()).unwrap(), "1.0.0");
    assert_eq!(root.current_version().unwrap(), None);
}

#[test]
fn a_linked_ancestor_above_the_product_root_is_still_allowed() {
    let base = base();
    let real_parent = base.join("real");
    fs::create_dir_all(&real_parent).unwrap();
    let link_parent = base.join("linked");
    folder_link(&link_parent, &real_parent);

    let root = layout().root_in(&link_parent, &[]).unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    #[cfg(windows)]
    {
        let plan = root.plan_uninstall().unwrap();
        root.uninstall(&plan).unwrap();
        assert!(!root.path().exists());
    }
    #[cfg(unix)]
    assert_eq!(
        root.plan_uninstall().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
}

/// Yields `chunks` reads of zeros, each taking `pause`.
struct SlowReader {
    chunks: u32,
    pause: std::time::Duration,
}

impl io::Read for SlowReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.chunks == 0 {
            return Ok(0);
        }
        self.chunks -= 1;
        std::thread::sleep(self.pause);
        buffer.fill(0);
        Ok(buffer.len())
    }
}

#[test]
fn file_digest_gives_up_between_reads_once_the_deadline_passes() {
    let pause = std::time::Duration::from_millis(20);
    let reader = SlowReader { chunks: 50, pause };
    let deadline = Instant::now() + pause * 3;

    let error = receipt::digest_until(reader, Some(deadline)).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(Instant::now() < deadline + pause * 10);
}

fn with_launcher(dir: &Path) -> io::Result<()> {
    fs::write(dir.join(LAUNCHER_FILE), "launcher")
}

/// Creates the control folder where a launcher in `launcher_dir` puts it.
fn start_from(launcher_dir: &Path) -> InstalledStart {
    let mut config = crate::Config::load(None).unwrap();
    let programs = crate::resolve_start(&mut config, launcher_dir).unwrap();
    let control = ControlDir::open(&config.control_dir, &Identity::current().unwrap()).unwrap();
    control.publish("state.json", b"{}").unwrap();
    InstalledStart {
        root: config.control_dir.parent().unwrap().to_owned(),
        programs,
    }
}

#[test]
fn a_start_leaves_the_installed_version_verifiable_and_uninstallable() {
    for from_root in [true, false] {
        let root = root_in(&base());
        root.install_version("1", with_launcher).unwrap();
        root.install_version("2", with_launcher).unwrap();
        let version = root.version_dir("2");

        let start = start_from(if from_root { root.path() } else { &version });

        assert_eq!(start.programs, version);
        assert_eq!(start.root, root.path());
        root.check_installed("2").unwrap();
        root.inventory().unwrap();
        #[cfg(windows)]
        root.plan_uninstall().unwrap();
        assert!(!version.join("launcher-control").exists());
    }
}

#[test]
fn a_loose_launcher_keeps_its_programs_and_control_folder_beside_it() {
    let base = base();
    let loose = base.join("ai-develop-setup");
    fs::create_dir(&loose).unwrap();

    let start = start_from(&loose);

    assert_eq!((start.programs, start.root), (loose.clone(), loose));
}

#[test]
fn a_start_without_the_current_version_is_refused_and_creates_nothing() {
    let root = root_in(&base());
    root.install_version("1", with_launcher).unwrap();
    fs::write(root.pointer(), "2").unwrap();

    let error = installed_start(root.path(), &[]).unwrap_err();

    assert!(error.to_string().contains("--doctor"), "{error}");
    assert!(!root.path().join("launcher-control").exists());
}

#[test]
fn a_start_from_an_installation_without_its_pointer_is_refused() {
    let root = root_in(&base());
    root.install_version("1", with_launcher).unwrap();
    fs::remove_file(root.pointer()).unwrap();

    let error = installed_start(root.path(), &[]).unwrap_err();

    assert!(error.to_string().contains("--doctor"), "{error}");
}
