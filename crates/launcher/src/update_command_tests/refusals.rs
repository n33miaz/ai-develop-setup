use super::*;

#[test]
fn refuses_an_invalid_manifest_signature_before_touching_the_installation() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));

    // Signed by another key.
    let wrong_key = package_of(V2, b"daemon two");
    let mut wrong_key_req = request_for(&wrong_key);
    wrong_key_req.trust = crate::verify::tests::trust_with(&wrong_key.0, [8; 32]);
    let error = run_command(true, false, data_local(&data), wrong_key_req, &[]).unwrap_err();
    assert_eq!(
        error,
        "package blocked, nothing was changed: manifest signature does not match the public key"
    );
    assert_eq!(snapshot(&data_of(&data)), before);

    // Manifest altered after signing.
    let altered_manifest = package_of(V2, b"daemon two");
    let manifest_path = altered_manifest.0.join("pkg.update.json");
    let mut bytes = fs::read(&manifest_path).unwrap();
    bytes.push(b' ');
    fs::write(&manifest_path, bytes).unwrap();
    let error = update(&data, &altered_manifest).unwrap_err();
    assert_eq!(
        error,
        "package blocked, nothing was changed: manifest signature does not match the public key"
    );
    assert_eq!(snapshot(&data_of(&data)), before);

    // Missing signature file, even when no installation exists yet.
    let empty_data = TestDir::new();
    let unsigned = package_of(V2, b"daemon two");
    fs::remove_file(unsigned.0.join("pkg.update.json.sig")).unwrap();
    let error = update(&empty_data, &unsigned).unwrap_err();
    assert!(
        error
            .starts_with("package blocked, nothing was changed: manifest signature cannot be read"),
        "{error}"
    );
    assert_eq!(fs::read_dir(data_of(&empty_data)).unwrap().count(), 0);
}

#[test]
fn refuses_a_digest_mismatch_or_unlisted_file_before_touching_the_installation() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));

    let tampered = package_of(V2, b"daemon two");
    fs::write(tampered.0.join("pkg/bin/daemon"), b"daemon tampered").unwrap();
    let error = update(&data, &tampered).unwrap_err();
    assert_eq!(
        error,
        "package blocked, nothing was changed: digest does not match manifest: bin/daemon"
    );
    assert_eq!(snapshot(&data_of(&data)), before);

    let extra = package_of(V2, b"daemon two");
    fs::write(extra.0.join("pkg/bin/extra"), b"planted").unwrap();
    let error = update(&data, &extra).unwrap_err();
    assert!(
        error.starts_with("package blocked, nothing was changed: file not listed in manifest"),
        "{error}"
    );
    assert_eq!(snapshot(&data_of(&data)), before);
}

#[test]
fn refuses_when_no_current_version_is_installed() {
    let package = package_of(V2, b"daemon two");

    // No install directory at all.
    let empty = TestDir::new();
    let error = update(&empty, &package).unwrap_err();
    assert_eq!(
        error,
        "no current version is installed; nothing was changed"
    );
    assert_eq!(fs::read_dir(data_of(&empty)).unwrap().count(), 0);

    // Install folder and journal exist without any installed version.
    let folders_only = TestDir::new();
    installer_apply::run_install(true, false, data_env(&folders_only), None, &[]).unwrap();
    let before = snapshot(&data_of(&folders_only));
    let error = update(&folders_only, &package).unwrap_err();
    assert_eq!(
        error,
        "no current version is installed; nothing was changed"
    );
    assert_eq!(snapshot(&data_of(&folders_only)), before);
}

#[test]
fn refuses_when_the_package_version_equals_the_current_version() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));

    let error = update(&data, &package_of(V1, b"daemon one")).unwrap_err();

    assert_eq!(
        error,
        format!("version {V1} is already current; nothing was changed")
    );
    assert_eq!(snapshot(&data_of(&data)), before);
}

#[test]
fn refuses_an_older_build_and_changes_nothing() {
    let data = TestDir::new();
    seed_install(&data, V2, b"daemon two");
    let before = snapshot(&data_of(&data));
    let older = package_of(V1, b"daemon one");

    for (consent, dry_run) in [(true, false), (false, true)] {
        let result = run_command(
            consent,
            dry_run,
            data_local(&data),
            request_for(&older),
            &[],
        );
        let error = result.expect_err("an older build must be refused");
        assert!(
            error.starts_with(&format!("version {V1} is older than the current {V2}")),
            "{error}"
        );
        assert!(error.contains("nothing was changed"), "{error}");
        assert!(error.contains("--allow-downgrade"), "{error}");
        assert_eq!(snapshot(&data_of(&data)), before);
    }
}

#[test]
fn installs_an_older_build_only_with_the_opt_in() {
    let data = TestDir::new();
    seed_install(&data, V2, b"daemon two");
    let before = snapshot(&data_of(&data));
    let older = package_of(V1, b"daemon one");

    let line = update_allowing_downgrade(&data, &older, true).unwrap();
    assert_eq!(
        line,
        format!(
            "update: would_run ({V2} -> {V1}); not known to be newer, allowed by --allow-downgrade"
        )
    );
    assert_eq!(snapshot(&data_of(&data)), before);

    let line = update_allowing_downgrade(&data, &older, false).unwrap();
    assert_eq!(line, format!("update: done ({V2} -> {V1})"));
    assert!(product(&data).is_installed_current(V1).unwrap());
    assert_eq!(installed_file(&data, V2), b"daemon two");

    // The opt-in neither replaces the consent nor accepts the version already in use.
    let mode = Mode {
        allow_downgrade: true,
        ..Mode::default()
    };
    let error =
        super::super::run_command(mode, data_local(&data), request_for(&older), &[]).unwrap_err();
    assert!(error.contains("needs explicit consent"), "{error}");
    let error = update_allowing_downgrade(&data, &older, false).unwrap_err();
    assert!(error.contains("already current"), "{error}");
}

#[test]
fn refuses_a_build_that_cannot_be_ordered_unless_allowed() {
    let same_day = "dev-20300102-fffffff";
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));
    let package = package_of(same_day, b"daemon other");

    let error = update(&data, &package).unwrap_err();
    assert!(
        error.starts_with(&format!(
            "version {same_day} cannot be ordered against the current {V1}; nothing was changed"
        )),
        "{error}"
    );
    assert_eq!(snapshot(&data_of(&data)), before);

    let line = update_allowing_downgrade(&data, &package, false).unwrap();
    assert_eq!(line, format!("update: done ({V1} -> {same_day})"));
}

#[test]
fn refuses_when_the_journal_cannot_be_trusted_and_keeps_the_current_version() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let cfg = config();
    let journal_path = data_of(&data)
        .join(&cfg.install_dir_relative)
        .join(&cfg.apply_journal_file);
    let mut content = fs::read_to_string(&journal_path).unwrap();
    content.push_str("{\"schema_version\":1,\n");
    fs::write(&journal_path, content).unwrap();
    let before = snapshot(&data_of(&data));

    let error = update(&data, &package_of(V2, b"daemon two")).unwrap_err();

    assert!(
        error.starts_with("installation journal cannot be trusted, nothing was changed:"),
        "{error}"
    );
    assert_eq!(snapshot(&data_of(&data)), before);
}

#[test]
fn refuses_without_consent_before_reading_anything() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));

    let error = run_command(
        false,
        false,
        data_local(&data),
        request_for(&package_of(V2, b"daemon two")),
        &[],
    )
    .unwrap_err();

    assert_eq!(
        error,
        "--update changes the current version and needs explicit consent: pass --consent \
         (or --dry-run to check the update only)"
    );
    assert_eq!(snapshot(&data_of(&data)), before);
    // The refusal comes before the environment or the package is read.
    let blocked = TestDir::new();
    let error = run_command(false, false, None, request_for(&blocked), &[]).unwrap_err();
    assert!(error.contains("needs explicit consent"), "{error}");
}

#[test]
fn dry_run_checks_the_update_without_writing() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));
    let package = package_of(V2, b"daemon two");

    let line = run_command(false, true, data_local(&data), request_for(&package), &[]).unwrap();

    assert_eq!(line, format!("update: would_run ({V1} -> {V2})"));
    assert_eq!(snapshot(&data_of(&data)), before);
    // With both flags the run stays a dry run.
    let line = run_command(true, true, data_local(&data), request_for(&package), &[]).unwrap();
    assert_eq!(line, format!("update: would_run ({V1} -> {V2})"));
    assert_eq!(snapshot(&data_of(&data)), before);
}

#[test]
fn dry_run_refuses_what_the_update_would_refuse() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = snapshot(&data_of(&data));
    let dry_run = |package: &TestDir| {
        run_command(false, true, data_local(&data), request_for(package), &[]).unwrap_err()
    };

    assert_eq!(
        dry_run(&package_of(V1, b"daemon one")),
        format!("version {V1} is already current; nothing was changed")
    );
    let tampered = package_of(V2, b"daemon two");
    fs::write(tampered.0.join("pkg/bin/daemon"), b"daemon tampered").unwrap();
    assert_eq!(
        dry_run(&tampered),
        "package blocked, nothing was changed: digest does not match manifest: bin/daemon"
    );
    let cfg = config();
    let journal_path = data_of(&data)
        .join(&cfg.install_dir_relative)
        .join(&cfg.apply_journal_file);
    let mut content = fs::read_to_string(&journal_path).unwrap();
    content.push_str("{\"schema_version\":1,\n");
    fs::write(&journal_path, content).unwrap();
    let damaged = snapshot(&data_of(&data));
    assert!(
        dry_run(&package_of(V2, b"daemon two"))
            .starts_with("installation journal cannot be trusted, nothing was changed:")
    );
    assert_eq!(snapshot(&data_of(&data)), damaged);
    assert_ne!(damaged, before);

    let empty = TestDir::new();
    assert_eq!(
        run_command(
            false,
            true,
            data_local(&empty),
            request_for(&package_of(V2, b"two")),
            &[]
        )
        .unwrap_err(),
        "no current version is installed; nothing was changed"
    );
    assert_eq!(fs::read_dir(data_of(&empty)).unwrap().count(), 0);
}
