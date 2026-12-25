use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use super::*;
use crate::{
    install,
    plan::UserEnv,
    rollback,
    supervisor::tests::{TestDir, as_administrator},
    verify::PackageLimits,
};

const V1: &str = "dev-20300102-0123456";
const V2: &str = "dev-20300103-0123457";
const V3: &str = "dev-20300104-0123458";
const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

fn config() -> InstallerConfig {
    InstallerConfig::defaults().unwrap()
}

/// Normalized path of `data`, free of `.` and `..` components as required by `Layout::root_in`.
fn data_of(data: &TestDir) -> PathBuf {
    let mut out = PathBuf::new();
    for part in data.0.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn data_local(data: &TestDir) -> Option<OsString> {
    Some(data_of(data).into_os_string())
}

fn data_env(data: &TestDir) -> UserEnv {
    UserEnv {
        local_app_data: data_local(data),
        ..Default::default()
    }
}

/// A signed package folder `pkg` of `build` holding `bin/daemon`.
fn package_of(build: &str, content: &[u8]) -> TestDir {
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("pkg/bin")).unwrap();
    fs::write(dir.0.join("pkg/bin/daemon"), content).unwrap();
    let manifest = crate::verify::tests::manifest_for(build, &[("bin/daemon", content)]);
    let manifest_path = dir.0.join("pkg.update.json");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    crate::verify::tests::sign(&manifest_path);
    dir
}

fn request_for(package: &TestDir) -> PackageRequest {
    PackageRequest {
        root: package.0.join("pkg"),
        manifest: None,
        limits: LIMITS,
        trust: crate::verify::tests::test_trust(&package.0),
    }
}

fn seed_install(data: &TestDir, build: &str, content: &[u8]) {
    let package = package_of(build, content);
    installer_apply::run_install(
        true,
        false,
        data_env(data),
        Some(request_for(&package)),
        &[],
    )
    .unwrap();
}

/// `--update` without `--allow-downgrade`, the default.
fn run_command(
    consent: bool,
    dry_run: bool,
    local_app_data: Option<OsString>,
    request: PackageRequest,
    protected: &[PathBuf],
) -> Result<String, String> {
    let mode = Mode {
        consent,
        dry_run,
        allow_downgrade: false,
    };
    super::run_command(mode, local_app_data, request, protected)
}

fn update_allowing_downgrade(
    data: &TestDir,
    package: &TestDir,
    dry_run: bool,
) -> Result<String, String> {
    let mode = Mode {
        consent: !dry_run,
        dry_run,
        allow_downgrade: true,
    };
    run_with_check(
        mode,
        data_local(data),
        request_for(package),
        &[],
        Checks {
            files: observe_activation,
            daemon: |_: &ProductRoot, _: &str, _| Observation::Intact,
        },
        &mut SystemClock::start(),
    )
}

fn update(data: &TestDir, package: &TestDir) -> Result<String, String> {
    update_on(data, package, observe_activation, &mut SystemClock::start())
}

fn product(data: &TestDir) -> ProductRoot {
    let cfg = config();
    install::Layout::from_settings(
        &cfg.product_dir_name,
        &cfg.versions_dir_name,
        &cfg.current_file_name,
        cfg.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data_of(data), &[]))
    .unwrap()
}

fn installed_file(data: &TestDir, version: &str) -> Vec<u8> {
    let cfg = config();
    fs::read(
        data_of(data)
            .join(&cfg.product_dir_name)
            .join(&cfg.versions_dir_name)
            .join(version)
            .join("bin/daemon"),
    )
    .unwrap()
}

/// Every path under `root` with its file bytes (`None` for directories).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    if !root.exists() {
        return out;
    }
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path.clone());
                out.insert(path, None);
            } else {
                out.insert(path.clone(), Some(fs::read(&path).unwrap()));
            }
        }
    }
    out
}

fn journal_entries(data: &TestDir) -> Vec<serde_json::Value> {
    let cfg = config();
    let path = data_of(data)
        .join(&cfg.install_dir_relative)
        .join(&cfg.apply_journal_file);
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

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
    let error = super::run_command(mode, data_local(&data), request_for(&older), &[]).unwrap_err();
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
    content.push_str("{\"schema_version\":1,");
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
    content.push_str("{\"schema_version\":1,");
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

struct JumpClock(std::time::Duration);

impl Clock for JumpClock {
    fn elapsed(&self) -> std::time::Duration {
        self.0
    }
    fn sleep(&mut self, duration: std::time::Duration) {
        self.0 += duration;
    }
}

fn update_with(
    data: &TestDir,
    package: &TestDir,
    observe: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
) -> Result<String, String> {
    update_at(data, package, observe, std::time::Duration::ZERO)
}

fn update_at(
    data: &TestDir,
    package: &TestDir,
    observe: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
    start: std::time::Duration,
) -> Result<String, String> {
    update_on(data, package, observe, &mut JumpClock(start))
}

fn update_on(
    data: &TestDir,
    package: &TestDir,
    observe: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
    clock: &mut impl Clock,
) -> Result<String, String> {
    run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(data),
        request_for(package),
        &[],
        Checks {
            files: observe,
            daemon: |_: &ProductRoot, _: &str, _| Observation::Intact,
        },
        clock,
    )
}

/// An update whose files are intact and whose daemon gives `answer`.
fn update_with_daemon(
    data: &TestDir,
    package: &TestDir,
    answer: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
) -> Result<String, String> {
    run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(data),
        request_for(package),
        &[],
        Checks {
            files: |_: &ProductRoot, _: &str, _| Observation::Intact,
            daemon: answer,
        },
        &mut JumpClock(std::time::Duration::ZERO),
    )
}

#[test]
fn update_is_done_only_after_the_new_daemon_answers() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let asked = std::cell::Cell::new(false);

    let line = update_with_daemon(
        &data,
        &package_of(V2, b"daemon two"),
        |product, target, remaining| {
            assert_eq!(target, V2);
            assert_eq!(product.current_version().unwrap().as_deref(), Some(V2));
            let timeout = ReadinessSettings::defaults().timeout_ms;
            assert_eq!(remaining, std::time::Duration::from_millis(timeout));
            asked.set(true);
            Observation::Intact
        },
    )
    .unwrap();

    assert!(asked.get());
    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

/// A clock the observation itself can move forward.
impl Clock for std::rc::Rc<std::cell::Cell<std::time::Duration>> {
    fn elapsed(&self) -> std::time::Duration {
        self.get()
    }
    fn sleep(&mut self, duration: std::time::Duration) {
        self.set(self.get() + duration);
    }
}

#[test]
fn update_keeps_a_daemon_that_answered_in_time_when_cleanup_passes_the_deadline() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let clock = std::rc::Rc::new(std::cell::Cell::new(std::time::Duration::ZERO));

    let line = run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(&data),
        request_for(&package_of(V2, b"daemon two")),
        &[],
        Checks {
            files: |_: &ProductRoot, _: &str, _| Observation::Intact,
            // Answered during the last wait; ending the processes took one more second.
            daemon: |_: &ProductRoot, _: &str, remaining| {
                clock.set(clock.get() + remaining + std::time::Duration::from_secs(1));
                Observation::IntactInTime
            },
        },
        &mut clock.clone(),
    )
    .unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V2)
    );
}

#[test]
fn update_rolls_back_when_the_new_daemon_is_not_ready() {
    for (answer, reason) in [
        (Observation::Pending, "check_timeout"),
        (Observation::Rejected, "check_rejected"),
    ] {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");

        let error = update_with_daemon(&data, &package_of(V2, b"daemon two"), |_, _, _| answer)
            .unwrap_err();

        assert_eq!(
            error,
            format!(
                "update failed: the new version failed the daemon readiness check ({reason}); \
                 rolled back to {V1}"
            )
        );
        assert_eq!(
            product(&data).current_version().unwrap().as_deref(),
            Some(V1)
        );
        assert_eq!(activation_history(&data).last().unwrap(), V1);
    }
}

#[test]
fn an_elevated_session_is_refused_before_the_version_changes() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = journal_entries(&data).len();

    let error = as_administrator(|| {
        update_with_daemon(&data, &package_of(V2, b"daemon two"), |_, _, _| {
            Observation::Intact
        })
    })
    .unwrap_err();

    assert!(
        error.contains(ads_private_dir::ELEVATED_SESSION) && error.contains("nothing was changed"),
        "{error}"
    );
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
    assert!(!product(&data).version_dir(V2).exists());
    assert_eq!(journal_entries(&data).len(), before);
}

#[test]
fn the_daemon_of_a_version_with_altered_files_is_never_started() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(&data),
        request_for(&package_of(V2, b"daemon two")),
        &[],
        Checks {
            files: |_: &ProductRoot, _: &str, _| Observation::Rejected,
            daemon: |_: &ProductRoot, _: &str, _| panic!("started an altered version"),
        },
        &mut JumpClock(std::time::Duration::ZERO),
    )
    .unwrap_err();

    assert!(error.contains("installed files check"), "{error}");
}

#[test]
fn update_rolls_back_when_the_new_version_is_never_confirmed() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = journal_entries(&data).len();

    let error = update_with(&data, &package_of(V2, b"daemon two"), |_, _, _| {
        Observation::Pending
    })
    .unwrap_err();

    assert_eq!(
        error,
        format!(
            "update failed: the new version failed the installed files check (check_timeout); \
             rolled back to {V1}"
        )
    );
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
    // The cancelled activation leaves the previous version as the latest one.
    let cfg = config();
    let dir = journal::open(&data_of(&data).join(&cfg.install_dir_relative)).unwrap();
    let history = journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history.last().map(String::as_str), Some(V1));
    assert!(journal_entries(&data).len() <= before + 3);
}

#[test]
fn update_cancels_the_journaled_activation_when_current_returns_to_previous() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = update_with(&data, &package_of(V2, b"daemon two"), |product, _, _| {
        product.switch_current(V1).unwrap();
        Observation::Rejected
    })
    .unwrap_err();

    assert!(error.contains("current version kept at"), "{error}");
    let cfg = config();
    let dir = journal::open(&data_of(&data).join(&cfg.install_dir_relative)).unwrap();
    let history = journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history.last().map(String::as_str), Some(V1));
}

#[test]
fn update_rolls_back_on_a_rejected_observation() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = update_with(&data, &package_of(V2, b"daemon two"), |_, _, _| {
        Observation::Rejected
    })
    .unwrap_err();

    assert!(error.contains("(check_rejected)"), "{error}");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
}

#[test]
fn update_accepts_intact_files() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let line = update_with(&data, &package_of(V2, b"daemon two"), observe_activation).unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

#[test]
fn install_time_before_activation_does_not_use_up_the_check_deadline() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let line = update_at(
        &data,
        &package_of(V2, b"daemon two"),
        |_, _, _| Observation::Intact,
        std::time::Duration::from_secs(16),
    )
    .unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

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

#[test]
fn expired_deadline_stops_the_installed_version_check() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let observation = observe_activation(&product(&data), V1, std::time::Duration::ZERO);

    assert_eq!(observation, Observation::Pending);
    let error = product(&data)
        .check_installed_until(V1, Some(std::time::Instant::now()))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

fn versions_of(data: &TestDir) -> PathBuf {
    let cfg = config();
    data_of(data)
        .join(&cfg.product_dir_name)
        .join(&cfg.versions_dir_name)
}

#[test]
fn tampered_or_unreceipted_activation_is_rejected_at_once() {
    let long = std::time::Duration::from_secs(15);
    let tampered = TestDir::new();
    seed_install(&tampered, V1, b"daemon one");
    fs::write(versions_of(&tampered).join(V1).join("bin/daemon"), b"evil").unwrap();
    assert_eq!(
        observe_activation(&product(&tampered), V1, long),
        Observation::Rejected
    );

    let planted = TestDir::new();
    seed_install(&planted, V1, b"daemon one");
    fs::write(versions_of(&planted).join(V1).join("bin/extra"), b"x").unwrap();
    assert_eq!(
        observe_activation(&product(&planted), V1, long),
        Observation::Rejected
    );

    let unreceipted = TestDir::new();
    seed_install(&unreceipted, V1, b"daemon one");
    fs::remove_file(versions_of(&unreceipted).join(format!(".{V1}.receipt"))).unwrap();
    assert_eq!(
        observe_activation(&product(&unreceipted), V1, long),
        Observation::Rejected
    );
}

#[test]
fn update_rolls_back_a_tampered_activation() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = update_with(
        &data,
        &package_of(V2, b"daemon two"),
        |product, target, remaining| {
            let daemon = versions_of(&data).join(target).join("bin/daemon");
            fs::write(daemon, b"tampered").unwrap();
            observe_activation(product, target, remaining)
        },
    )
    .unwrap_err();

    assert!(error.contains("(check_rejected)"), "{error}");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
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
fn expired_deadline_stops_the_check_of_a_version_without_files() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let versions = versions_of(&data);
    ads_private_dir::create_dir(
        &versions.join(V3),
        &ads_private_dir::Identity::current().unwrap(),
    )
    .unwrap();
    let receipt = serde_json::json!({ "version": V3, "files": {}, "directories": [] });
    fs::write(
        versions.join(format!(".{V3}.receipt")),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    product(&data).check_installed(V3).unwrap();

    let error = product(&data)
        .check_installed_until(V3, Some(std::time::Instant::now()))
        .unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

#[test]
fn only_transient_errors_keep_the_activation_pending() {
    use std::io::{Error, ErrorKind};

    assert!(is_transient(&Error::from(ErrorKind::TimedOut)));
    assert!(is_transient(&Error::from(ErrorKind::Interrupted)));
    assert!(!is_transient(&Error::other(
        "version differs from its install receipt"
    )));
    assert!(!is_transient(&Error::from(ErrorKind::PermissionDenied)));
    assert!(!is_transient(&Error::from(ErrorKind::NotFound)));
    assert_eq!(is_transient(&Error::from_raw_os_error(32)), cfg!(windows));
}

fn activation_history(data: &TestDir) -> Vec<String> {
    let cfg = config();
    let dir = journal::open(&data_of(data).join(&cfg.install_dir_relative)).unwrap();
    journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap()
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

#[test]
fn a_rejected_activation_is_reported_as_a_file_check_not_as_daemon_health() {
    for answer in [Observation::Pending, Observation::Rejected] {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");

        let error =
            update_with(&data, &package_of(V2, b"daemon two"), |_, _, _| answer).unwrap_err();

        assert!(error.contains("installed files check"), "{error}");
        assert!(!error.contains("health"), "{error}");
    }
}

#[test]
fn only_transient_errors_are_retried_and_only_until_the_timeout() {
    use std::{
        io::{Error, ErrorKind},
        time::Duration,
    };

    let settings = CheckSettings {
        timeout_ms: 1200,
        poll_interval_ms: 500,
    };
    let run = |kind: ErrorKind, failures: u32| {
        // The time spent before the call does not count.
        let mut clock = JumpClock(Duration::from_secs(60));
        let mut attempts = 0;
        let result = retry_transient(&mut clock, settings, || {
            attempts += 1;
            if attempts > failures {
                Ok(())
            } else {
                Err(Error::from(kind))
            }
        });
        let waited = clock.0 - Duration::from_secs(60);
        (result.map_err(|error| error.kind()), attempts, waited)
    };

    assert_eq!(
        run(ErrorKind::Interrupted, 2),
        (Ok(()), 3, Duration::from_millis(1000))
    );
    assert_eq!(
        run(ErrorKind::Interrupted, u32::MAX),
        (Err(ErrorKind::Interrupted), 4, Duration::from_millis(1200))
    );
    assert_eq!(
        run(ErrorKind::PermissionDenied, 1),
        (Err(ErrorKind::PermissionDenied), 1, Duration::ZERO)
    );
}

#[cfg(windows)]
mod held_files {
    use std::{cell::RefCell, os::windows::fs::OpenOptionsExt, time::Duration};

    use super::*;
    use crate::supervisor::tests::hold_folder;

    const SHARE_NONE: u32 = 0;
    const SHARE_READ: u32 = 1;

    /// Another process holding a file; `HolderClock` releases it after some launcher pauses.
    struct Holder {
        file: RefCell<Option<fs::File>>,
    }

    impl Holder {
        fn new() -> Self {
            Self {
                file: RefCell::new(None),
            }
        }
        fn hold(&self, path: &Path, share: u32) {
            let file = fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(path)
                .unwrap();
            self.file.replace(Some(file));
        }
    }

    struct HolderClock<'a> {
        now: Duration,
        waits: u32,
        release_after: u32,
        holder: &'a Holder,
    }

    impl<'a> HolderClock<'a> {
        fn new(holder: &'a Holder, release_after: u32) -> Self {
            Self {
                now: Duration::ZERO,
                waits: 0,
                release_after,
                holder,
            }
        }
    }

    impl Clock for HolderClock<'_> {
        fn elapsed(&self) -> Duration {
            self.now
        }
        fn sleep(&mut self, duration: Duration) {
            self.now += duration;
            self.waits += 1;
            if self.waits == self.release_after {
                self.holder.file.take();
            }
        }
    }

    fn pointer_of(data: &TestDir) -> PathBuf {
        let cfg = config();
        data_of(data)
            .join(&cfg.product_dir_name)
            .join(&cfg.current_file_name)
    }

    #[test]
    fn rollback_waits_for_a_briefly_held_file() {
        for (held, share) in [
            ("previous version", SHARE_NONE),
            ("pointer", SHARE_NONE),
            ("pointer", SHARE_READ),
        ] {
            let data = TestDir::new();
            seed_install(&data, V1, b"daemon one");
            let path = match held {
                "pointer" => pointer_of(&data),
                _ => versions_of(&data).join(V1).join("bin/daemon"),
            };
            let holder = Holder::new();
            let mut clock = HolderClock::new(&holder, 2);

            let error = update_on(
                &data,
                &package_of(V2, b"daemon two"),
                |_, _, _| {
                    holder.hold(&path, share);
                    Observation::Rejected
                },
                &mut clock,
            )
            .unwrap_err();

            assert!(
                error.ends_with(&format!("(check_rejected); rolled back to {V1}")),
                "{held} shared as {share}: {error}"
            );
            assert_eq!(clock.waits, 2);
            assert!(product(&data).is_installed_current(V1).unwrap());
            assert_eq!(activation_history(&data), [V1]);
        }
    }

    #[test]
    fn a_briefly_held_versions_folder_does_not_roll_back_the_new_version() {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");
        let holder = Holder::new();
        let mut clock = HolderClock::new(&holder, 1);
        let checks = std::cell::Cell::new(0);

        let line = update_on(
            &data,
            &package_of(V2, b"daemon two"),
            |product, target, remaining| {
                if checks.replace(checks.get() + 1) == 0 {
                    holder.file.replace(Some(hold_folder(&versions_of(&data))));
                }
                observe_activation(product, target, remaining)
            },
            &mut clock,
        )
        .unwrap();

        assert_eq!(line, format!("update: done ({V1} -> {V2})"));
        assert_eq!((checks.get(), clock.waits), (2, 1));
        assert!(product(&data).is_installed_current(V2).unwrap());
        assert_eq!(activation_history(&data), [V1, V2]);
    }

    #[test]
    fn rollback_gives_up_at_the_deadline_when_the_file_stays_held() {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");
        let holder = Holder::new();
        let mut clock = HolderClock::new(&holder, u32::MAX);

        let error = update_on(
            &data,
            &package_of(V2, b"daemon two"),
            |_, _, _| {
                holder.hold(&versions_of(&data).join(V1).join("bin/daemon"), SHARE_NONE);
                Observation::Rejected
            },
            &mut clock,
        )
        .unwrap_err();

        assert!(
            error.contains(&format!("rollback to {V1} failed")),
            "{error}"
        );
        assert_eq!(
            clock.now,
            Duration::from_millis(config().activation_check_timeout_ms)
        );
        holder.file.take();
        assert!(product(&data).is_installed_current(V2).unwrap());
        let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
        assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
    }
}
