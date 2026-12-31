use super::*;

#[test]
fn updates_to_a_verified_package_preserves_the_previous_version_and_journals_the_switch() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let line = update(&data, &package_of(V2, b"daemon two")).unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V2)
    );
    assert!(product(&data).is_installed_current(V2).unwrap());
    assert_eq!(installed_file(&data, V2), b"daemon two");
    // The previous version folder and its finalized receipt stay in place for rollback.
    assert_eq!(installed_file(&data, V1), b"daemon one");
    let versions_dir = data_of(&data)
        .join(config().product_dir_name)
        .join(config().versions_dir_name);
    assert!(versions_dir.join(format!(".{V1}.receipt")).is_file());
    assert!(versions_dir.join(format!(".{V2}.receipt")).is_file());

    let package_details: Vec<_> = journal_entries(&data)
        .into_iter()
        .filter(|entry| entry["step"] == PACKAGE_STEP)
        .filter_map(|entry| entry["detail"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(package_details, [V1, V2]);

    // A second update sees `V2` already recorded as the latest detail and appends only `V3`.
    let before_count = journal_entries(&data).len();
    let second = update(&data, &package_of(V3, b"daemon three")).unwrap();
    assert_eq!(second, format!("update: done ({V2} -> {V3})"));
    assert_eq!(journal_entries(&data).len(), before_count + 1);
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V3)
    );
    assert_eq!(installed_file(&data, V1), b"daemon one");
    assert_eq!(installed_file(&data, V2), b"daemon two");
    assert_eq!(installed_file(&data, V3), b"daemon three");
}

#[test]
fn accepts_an_explicit_manifest_path() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let package = package_of(V2, b"daemon two");
    let custom = package.0.join("custom.json");
    fs::rename(package.0.join("pkg.update.json"), &custom).unwrap();
    fs::rename(
        package.0.join("pkg.update.json.sig"),
        package.0.join("custom.json.sig"),
    )
    .unwrap();
    let mut request = request_for(&package);
    request.manifest = Some(custom);

    let line = run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(&data),
        request,
        &[],
        Checks {
            files: observe_activation,
            daemon: |_: &ProductRoot, _: &str, _| Observation::Intact,
        },
        &mut SystemClock::start(),
    )
    .unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V2)
    );
}

#[test]
fn records_the_previous_version_when_an_older_journal_lacks_the_detail() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let cfg = config();
    let root = data_of(&data).join(&cfg.install_dir_relative);
    let journal_path = root.join(&cfg.apply_journal_file);
    let mut entries = journal_entries(&data);
    let activation = entries.last_mut().unwrap();
    assert_eq!(activation["step"], PACKAGE_STEP);
    activation["detail"] = serde_json::Value::Null;
    let content = entries
        .iter()
        .map(|entry| format!("{entry}\n"))
        .collect::<String>();
    fs::write(journal_path, content).unwrap();

    update(&data, &package_of(V2, b"daemon two")).unwrap();

    let dir = journal::open(&root).unwrap();
    let history = journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history, [V1, V2]);
    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
}

#[test]
fn rolls_back_the_pointer_when_recording_the_activation_fails() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    update(&data, &package_of(V2, b"daemon two")).unwrap();
    let candidate = package_of(V3, b"daemon three");
    let state = [
        ("private/notes.txt", &b"synthetic private note"[..]),
        ("profiles/work/settings.json", &b"{\"synthetic\":true}"[..]),
    ];
    let cfg = config();
    let product_dir = data_of(&data).join(&cfg.product_dir_name);
    for (relative, bytes) in state {
        let path = product_dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let root = data_of(&data).join(&cfg.install_dir_relative);
    let history = || {
        let dir = journal::open(&root).unwrap();
        journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap()
    };
    assert_eq!(history(), [V1, V2]);
    journal::SYNC_FILE_FAILURE.set(Some(std::io::Error::other("injected I/O error")));

    let error = update(&data, &candidate).unwrap_err();

    assert!(error.contains("injected I/O error"), "{error}");
    assert!(error.contains(&format!("rolled back to {V2}")), "{error}");
    assert!(product(&data).is_installed_current(V2).unwrap());
    assert_eq!(installed_file(&data, V2), b"daemon two");
    assert_eq!(installed_file(&data, V3), b"daemon three");
    for (relative, bytes) in state {
        assert_eq!(fs::read(product_dir.join(relative)).unwrap(), bytes);
    }
    assert_eq!(history(), [V1, V2]);

    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
    assert!(product(&data).is_installed_current(V1).unwrap());
    for (relative, bytes) in state {
        assert_eq!(fs::read(product_dir.join(relative)).unwrap(), bytes);
    }
}

#[test]
fn a_partially_written_activation_leaves_update_and_rollback_available() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = journal_entries(&data);
    journal::PARTIAL_WRITE_FAILURE.set(Some(std::io::Error::other("injected write error")));

    let error = update(&data, &package_of(V2, b"daemon two")).unwrap_err();

    assert_eq!(
        error,
        format!(
            "update failed: progress journal not written: injected write error; rolled back to {V1}"
        )
    );
    assert!(product(&data).is_installed_current(V1).unwrap());
    assert_eq!(journal_entries(&data), before);

    let line = update(&data, &package_of(V3, b"daemon three")).unwrap();
    assert_eq!(line, format!("update: done ({V1} -> {V3})"));
    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V3} -> {V1})")]);
}

#[test]
fn updated_installation_remains_compatible_with_installer_resume() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    update(&data, &package_of(V2, b"daemon two")).unwrap();

    let resumed = installer_apply::run_install(true, false, data_env(&data), None, &[]).unwrap();

    assert!(
        resumed.iter().all(|line| line.ends_with("already_done")),
        "{resumed:?}"
    );
}

#[test]
fn an_update_resumes_a_journal_with_a_cut_record() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let cfg = config();
    let path = data_of(&data)
        .join(&cfg.install_dir_relative)
        .join(&cfg.apply_journal_file);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, &text[..text.len() - 10]).unwrap();

    let line = update(&data, &package_of(V2, b"daemon two")).unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert_eq!(activation_history(&data), [V1, V2]);
}
