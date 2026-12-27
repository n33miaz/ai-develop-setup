use super::*;

#[test]
fn interrupted_check_leaves_a_journal_that_rollback_can_recover() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let package = package_of(V2, b"daemon two");

    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = update_with(&data, &package, |_, _, _| panic!("interrupted"));
    }));

    assert!(interrupted.is_err());
    assert!(product(&data).is_installed_current(V2).unwrap());
    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
}

/// Installs `package` and makes it current without its journal line, as a run that stopped there.
fn switch_without_journal(data: &TestDir, package: &TestDir) {
    installer_apply::check_package(&config(), &data_of(data), request_for(package), &[])
        .unwrap()
        .install()
        .unwrap();
}

#[test]
fn an_update_stopped_before_its_journal_line_can_be_rolled_back() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    switch_without_journal(&data, &package_of(V2, b"daemon two"));
    assert!(product(&data).is_installed_current(V2).unwrap());
    assert_eq!(activation_history(&data), [V1]);
    let before = snapshot(&data_of(&data));

    let preview = rollback::run_command(false, true, data_local(&data), &[]);

    assert_eq!(
        preview,
        Ok(vec![format!("rollback: would_run ({V2} -> {V1})")])
    );
    assert_eq!(snapshot(&data_of(&data)), before);
    let lines = rollback::run_command(true, false, data_local(&data), &[]);
    assert_eq!(lines, Ok(vec![format!("rollback: done ({V2} -> {V1})")]));
    assert!(product(&data).is_installed_current(V1).unwrap());
    assert_eq!(activation_history(&data), [V1, V2, V1]);
    let lines = rollback::run_command(true, false, data_local(&data), &[]);
    assert_eq!(lines, Ok(vec![format!("rollback: done ({V1} -> {V2})")]));
}

#[test]
fn an_update_stopped_before_its_receipt_is_final_can_be_rolled_back() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let package = package_of(V2, b"daemon two");
    switch_without_journal(&data, &package);
    let versions = versions_of(&data);
    fs::rename(
        versions.join(format!(".{V2}.receipt")),
        versions.join(format!(".{V2}.pending")),
    )
    .unwrap();

    let lines = rollback::run_command(true, false, data_local(&data), &[]);

    assert_eq!(lines, Ok(vec![format!("rollback: done ({V2} -> {V1})")]));
    assert!(product(&data).is_installed_current(V1).unwrap());
    // Only Windows can finish a version whose receipt is still pending.
    if cfg!(windows) {
        let line = update(&data, &package).unwrap();
        assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    }
}

#[test]
fn a_current_version_with_neither_journal_line_nor_receipt_is_not_rolled_back() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    switch_without_journal(&data, &package_of(V2, b"daemon two"));
    fs::remove_file(versions_of(&data).join(format!(".{V2}.receipt"))).unwrap();
    let before = snapshot(&data_of(&data));

    let error = rollback::run_command(true, false, data_local(&data), &[]).unwrap_err();

    assert_eq!(
        error,
        format!("current version {V2} is not in the installation journal; nothing was changed")
    );
    assert_eq!(snapshot(&data_of(&data)), before);
}

type Damage = (&'static str, fn(&Path));

/// Ways the version being left can be damaged after the switch.
const DAMAGES: [Damage; 4] = [
    ("installed file missing", |versions| {
        fs::remove_file(versions.join(V2).join("bin/daemon")).unwrap();
    }),
    ("receipt missing", |versions| {
        fs::remove_file(versions.join(format!(".{V2}.receipt"))).unwrap();
    }),
    ("receipt truncated", |versions| {
        fs::write(versions.join(format!(".{V2}.receipt")), b"{").unwrap();
    }),
    ("folder moved", |versions| {
        fs::rename(
            versions.join(V2),
            versions.parent().unwrap().join("moved-version"),
        )
        .unwrap();
    }),
];

#[test]
fn update_rolls_back_from_a_version_damaged_after_the_switch() {
    for (name, damage) in DAMAGES {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");

        let error = update_with(
            &data,
            &package_of(V2, b"daemon two"),
            |product, target, remaining| {
                damage(&versions_of(&data));
                observe_activation(product, target, remaining)
            },
        )
        .unwrap_err();

        assert!(
            error.ends_with(&format!("(check_rejected); rolled back to {V1}")),
            "{name}: {error}"
        );
        assert!(product(&data).is_installed_current(V1).unwrap(), "{name}");
        assert_eq!(activation_history(&data), [V1], "{name}");
    }
}

#[test]
fn rollback_command_leaves_a_damaged_version() {
    for (name, damage) in DAMAGES {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");
        update(&data, &package_of(V2, b"daemon two")).unwrap();
        damage(&versions_of(&data));

        let run = |consent, dry_run| {
            rollback::run_command(consent, dry_run, data_local(&data), &[])
                .unwrap_or_else(|error| panic!("{name}: {error}"))
        };

        assert_eq!(
            run(false, true),
            [format!("rollback: would_run ({V2} -> {V1})")]
        );
        assert_eq!(run(true, false), [format!("rollback: done ({V2} -> {V1})")]);
        assert!(product(&data).is_installed_current(V1).unwrap(), "{name}");
        assert_eq!(activation_history(&data).last().unwrap(), V1, "{name}");
    }
}

#[test]
fn rollback_from_a_damaged_version_still_verifies_the_destination() {
    for (name, damage) in DAMAGES {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");

        let error = update_with(
            &data,
            &package_of(V2, b"daemon two"),
            |product, target, remaining| {
                damage(&versions_of(&data));
                fs::write(versions_of(&data).join(V1).join("bin/daemon"), b"evil").unwrap();
                observe_activation(product, target, remaining)
            },
        )
        .unwrap_err();
        assert!(
            error.contains(&format!("rollback to {V1} failed")),
            "{name}: {error}"
        );

        let error = rollback::run_command(true, false, data_local(&data), &[]).unwrap_err();
        assert!(error.contains("cannot be used"), "{name}: {error}");
        assert_eq!(
            product(&data).pointer_target().unwrap(),
            install::PointerTarget::Named(V2.into()),
            "{name}"
        );
    }
}

#[test]
fn rollback_leaves_a_missing_version_whose_reactivation_was_not_journaled() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    update(&data, &package_of(V2, b"daemon two")).unwrap();
    rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    product(&data).switch_current(V2).unwrap();
    DAMAGES[3].1(&versions_of(&data));

    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();

    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
    assert!(product(&data).is_installed_current(V1).unwrap());
}

#[test]
fn a_version_rolled_back_by_a_timeout_is_activated_by_the_next_update() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let package = package_of(V2, b"daemon two");
    let error = update_with(&data, &package, |_, _, _| Observation::Pending).unwrap_err();
    assert!(error.contains(&format!("rolled back to {V1}")), "{error}");
    let versions = snapshot(&versions_of(&data));

    let line = update(&data, &package).unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert!(product(&data).is_installed_current(V2).unwrap());
    assert_eq!(snapshot(&versions_of(&data)), versions);
    assert_eq!(activation_history(&data), [V1, V2]);
    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
}

#[cfg(windows)]
#[test]
fn a_file_held_past_the_deadline_does_not_block_the_version_after_its_release() {
    use std::os::windows::fs::OpenOptionsExt;

    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let package = package_of(V2, b"daemon two");
    let error = update_with(&data, &package, |product, target, remaining| {
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(versions_of(&data).join(target).join("bin/daemon"))
            .unwrap();
        observe_activation(product, target, remaining)
    })
    .unwrap_err();
    assert!(error.contains("timeout"), "{error}");

    let line = update(&data, &package).unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

#[test]
fn a_finalized_version_is_not_reactivated_by_a_different_package_or_with_altered_files() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let package = package_of(V2, b"daemon two");
    update_with(&data, &package, |_, _, _| Observation::Pending).unwrap_err();
    let versions = snapshot(&versions_of(&data));

    let error = update(&data, &package_of(V2, b"daemon other")).unwrap_err();

    assert!(
        error.contains("package differs from the installed version"),
        "{error}"
    );
    assert!(error.contains(&format!("kept at {V1}")), "{error}");
    assert_eq!(snapshot(&versions_of(&data)), versions);

    fs::write(versions_of(&data).join(V2).join("bin/daemon"), b"altered").unwrap();
    let error = update(&data, &package).unwrap_err();

    assert!(
        error.contains("version differs from its install receipt"),
        "{error}"
    );
    assert!(product(&data).is_installed_current(V1).unwrap());
    assert_eq!(activation_history(&data), [V1]);
}
