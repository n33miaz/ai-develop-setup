use super::*;
use crate::{supervisor::tests::TestDir, verify::PackageLimits};

const V1: &str = "dev-20300102-0123456";
const V2: &str = "dev-20300103-0123457";
const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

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

fn install(data: &TestDir, build: &str, content: &[u8]) {
    let package = TestDir::new();
    fs::create_dir_all(package.0.join("pkg/bin")).unwrap();
    fs::write(package.0.join("pkg/bin/daemon"), content).unwrap();
    let manifest = crate::verify::tests::manifest_for(build, &[("bin/daemon", content)]);
    fs::write(
        package.0.join("pkg.update.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    crate::verify::tests::sign(&package.0.join("pkg.update.json"));
    installer_apply::run_install(
        true,
        false,
        plan::UserEnv {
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

fn ready() -> powershell_check::Report {
    powershell_check::check(&powershell_check::Probe {
        path_var: None,
        program_files: vec![PathBuf::from("/pf")],
        is_file: &|path| path.ends_with("pwsh.exe"),
    })
}

fn missing() -> powershell_check::Report {
    powershell_check::check(&powershell_check::Probe {
        path_var: None,
        program_files: vec![],
        is_file: &|_| false,
    })
}

fn doctor(data: &TestDir, profile: &TestDir, powershell: powershell_check::Report) -> Report {
    collect(
        plan::UserEnv {
            local_app_data: Some(data_of(data).into_os_string()),
            app_data: Some(data_of(profile).join("roaming").into_os_string()),
            user_profile: Some(data_of(profile).join("home").into_os_string()),
        },
        &[],
        powershell,
    )
    .unwrap()
}

fn tree(path: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.push((path.clone(), None));
            tree(&path, out);
        } else {
            out.push((path.clone(), Some(fs::read(&path).unwrap())));
        }
    }
}

fn snapshot(path: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut out = Vec::new();
    tree(path, &mut out);
    out.sort();
    out
}

#[test]
fn an_empty_machine_reports_everything_missing_and_writes_nothing() {
    let data = TestDir::new();
    let profile = TestDir::new();
    let report = doctor(&data, &profile, missing());
    assert!(!report.healthy);
    assert_eq!(report.install.current_version, None);
    assert_eq!(report.install.pointer, Some(Pointer::Missing));
    assert_eq!(report.install.previous_version, None);
    assert!(report.install.error.is_none());
    assert!(!report.folders.is_empty());
    assert!(report.folders.iter().all(|f| f.state == State::Missing));
    assert!(report.shortcuts.iter().all(|s| !s.registered && !s.present));
    assert_eq!(report.vault.status, "not_probed");
    assert!(snapshot(&data.0).is_empty());
    assert!(!data_of(&data).join("ai-develop-setup").exists());
}

#[test]
fn a_partial_install_lists_what_is_missing() {
    let data = TestDir::new();
    let profile = TestDir::new();
    let root = data_of(&data).join("ai-develop-setup");
    first_run::ensure_folder(&root).unwrap();
    let before = snapshot(&data.0);
    let report = doctor(&data, &profile, ready());
    assert!(!report.healthy);
    assert_eq!(report.install.current_version, None);
    let state = |id: &str| report.folders.iter().find(|f| f.id == id).unwrap().state;
    assert_eq!(state("install_folder"), State::Present);
    assert_eq!(state("folder:private"), State::Missing);
    assert_eq!(snapshot(&data.0), before);
    assert!(!root.join("private").exists());
}

#[test]
fn a_healthy_install_reports_versions_and_registered_shortcuts() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    install(&data, V2, b"two");
    let probe = doctor(&data, &profile, ready());
    let link = probe.shortcuts.first().expect("a planned shortcut");
    assert!(!link.registered);
    let link_path = PathBuf::from(&link.path);
    let root = data_of(&data).join("ai-develop-setup");
    let config = InstallerConfig::defaults().unwrap();
    let dir = journal::open(&root).unwrap();
    let step = format!("shortcut:start_menu:{}.lnk", config.shortcut_name);
    journal::append(
        &dir,
        &config.apply_journal_file,
        &step,
        journal::Outcome::Done,
        None,
    )
    .unwrap();
    fs::create_dir_all(link_path.parent().unwrap()).unwrap();
    fs::write(&link_path, b"link").unwrap();
    let before = (snapshot(&data.0), snapshot(&profile.0));
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V2));
    assert_eq!(report.install.previous_version.as_deref(), Some(V1));
    assert_eq!(report.install.versions_folder, Some(State::Present));
    assert!(report.folders.iter().all(|f| f.state == State::Present));
    assert!(report.shortcuts[0].registered && report.shortcuts[0].present);
    assert!(report.healthy);
    assert_eq!((snapshot(&data.0), snapshot(&profile.0)), before);
    fs::remove_file(&link_path).unwrap();
    let broken = doctor(&data, &profile, ready());
    assert!(broken.shortcuts[0].registered && !broken.shortcuts[0].present);
    assert!(!broken.healthy);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["vault"]["status"], "not_probed");
    assert_eq!(json["powershell"]["status"], "ready");
}

#[test]
fn a_missing_powershell_makes_the_install_unhealthy() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    let report = doctor(&data, &profile, missing());
    assert_eq!(report.install.current_version.as_deref(), Some(V1));
    assert!(!report.healthy);
}

#[test]
fn a_previous_version_without_a_receipt_is_not_offered_for_rollback() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    install(&data, V2, b"two");
    let versions = data_of(&data).join("ai-develop-setup").join("versions");
    fs::remove_file(versions.join(format!(".{V1}.receipt"))).unwrap();
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V2));
    assert_eq!(report.install.previous_version, None);
    let error = report.install.previous_version_error.expect("a reason");
    assert!(error.contains(V1), "{error}");
}

#[test]
fn a_single_version_has_no_previous_version() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V1));
    assert_eq!(report.install.pointer, Some(Pointer::Valid));
    assert_eq!(report.install.previous_version, None);
    assert_eq!(report.install.previous_version_error, None);
}

#[test]
fn a_pointer_to_a_version_that_is_not_installed_is_reported_as_dangling() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    let pointer = data_of(&data).join("ai-develop-setup").join("current");
    fs::write(&pointer, V2).unwrap();
    let before = snapshot(&data.0);
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version, None);
    assert_eq!(report.install.pointer, Some(Pointer::Dangling));
    assert_eq!(report.install.pointer_target.as_deref(), Some(V2));
    assert_eq!(report.install.previous_version, None);
    assert!(!report.healthy);
    assert_eq!(snapshot(&data.0), before);
    fs::write(&pointer, "not a version\n").unwrap();
    let invalid = doctor(&data, &profile, ready());
    assert_eq!(invalid.install.pointer, Some(Pointer::Invalid));
    assert_eq!(invalid.install.pointer_target, None);
}

#[cfg(windows)]
#[test]
fn a_held_versions_folder_is_reported_as_an_error_and_not_as_a_dangling_pointer() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    let versions = data_of(&data).join("ai-develop-setup").join("versions");
    let held = crate::supervisor::tests::hold_folder(&versions);

    let report = doctor(&data, &profile, ready());

    assert_eq!(report.install.pointer, None);
    assert_eq!(report.install.pointer_target, None);
    let error = report.install.error.expect("a reason");
    assert!(
        error.starts_with("current version cannot be read"),
        "{error}"
    );
    assert!(!report.healthy);
    drop(held);
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.pointer, Some(Pointer::Valid));
}

#[test]
fn a_missing_current_version_still_shows_the_version_a_rollback_would_restore() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    install(&data, V2, b"two");
    let product = data_of(&data).join("ai-develop-setup");
    fs::rename(product.join("versions").join(V2), product.join("moved")).unwrap();
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.pointer, Some(Pointer::Dangling));
    assert_eq!(report.install.previous_version.as_deref(), Some(V1));
    assert!(!report.healthy);
}

fn journal_path(data: &TestDir) -> PathBuf {
    let config = InstallerConfig::defaults().unwrap();
    data_of(data)
        .join("ai-develop-setup")
        .join(config.apply_journal_file)
}

#[test]
fn a_missing_journal_keeps_the_current_version_and_offers_no_previous_one() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    install(&data, V2, b"two");
    let journal = journal_path(&data);
    fs::remove_file(&journal).unwrap();
    let before = snapshot(&data.0);
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V2));
    assert_eq!(report.install.pointer, Some(Pointer::Valid));
    assert_eq!(report.install.previous_version, None);
    assert_eq!(report.install.previous_version_error, None);
    assert!(report.install.error.is_none());
    assert_eq!(snapshot(&data.0), before);
    assert!(!journal.exists());
}

#[test]
fn an_unreadable_journal_is_reported_without_its_content() {
    const MARKER: &str = "journal-content-marker";
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    install(&data, V2, b"two");
    let journal = journal_path(&data);
    fs::write(&journal, format!("{{\"{MARKER}\": \n")).unwrap();
    let before = snapshot(&data.0);
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V2));
    assert_eq!(report.install.previous_version, None);
    let error = report.install.error.as_deref().expect("a journal error");
    assert!(error.contains("cannot be trusted"), "{error}");
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains(MARKER), "{json}");
    assert!(!report.healthy);
    assert_eq!(snapshot(&data.0), before);

    fs::remove_file(&journal).unwrap();
    fs::create_dir(&journal).unwrap();
    let before = snapshot(&data.0);
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V2));
    assert_eq!(report.install.previous_version, None);
    assert!(report.install.error.is_some());
    assert!(!report.healthy);
    assert_eq!(snapshot(&data.0), before);
}

#[test]
fn a_current_version_missing_from_the_journal_needs_a_receipt_to_offer_the_previous_one() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    install(&data, V2, b"two");
    let config = InstallerConfig::defaults().unwrap();
    let product = install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data_of(&data), &[]))
    .unwrap();
    const V3: &str = "dev-20300104-0123458";
    product
        .install_version(V3, |dir| fs::write(dir.join("daemon"), b"three"))
        .unwrap();
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V3));
    assert_eq!(report.install.previous_version.as_deref(), Some(V2));
    assert_eq!(report.install.previous_version_error, None);
    let local = Some(data_of(&data).into_os_string());
    assert_eq!(
        rollback::run_command(false, true, local, &[]),
        Ok(vec![format!("rollback: would_run ({V3} -> {V2})")])
    );

    fs::remove_file(
        data_of(&data)
            .join(&config.product_dir_name)
            .join(&config.versions_dir_name)
            .join(format!(".{V3}.receipt")),
    )
    .unwrap();
    let report = doctor(&data, &profile, ready());
    assert_eq!(report.install.current_version.as_deref(), Some(V3));
    assert_eq!(report.install.previous_version, None);
    let error = report.install.previous_version_error.expect("a reason");
    assert!(error.contains(V3), "{error}");
    let local = Some(data_of(&data).into_os_string());
    assert!(rollback::run_command(false, true, local, &[]).is_err());
}

#[test]
fn a_shortcut_whose_target_does_not_exist_is_reported_and_unhealthy() {
    let data = TestDir::new();
    let profile = TestDir::new();
    install(&data, V1, b"one");
    let config = InstallerConfig::defaults().unwrap();
    let root = data_of(&data).join("ai-develop-setup");
    let step = format!("shortcut:start_menu:{}.lnk", config.shortcut_name);
    journal::append(
        &journal::open(&root).unwrap(),
        &config.apply_journal_file,
        &step,
        journal::Outcome::Done,
        None,
    )
    .unwrap();
    let link = PathBuf::from(&doctor(&data, &profile, ready()).shortcuts[0].path);
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    fs::write(&link, b"link").unwrap();
    let report = |target: PathBuf| {
        let env = plan::UserEnv {
            local_app_data: Some(data_of(&data).into_os_string()),
            app_data: Some(data_of(&profile).join("roaming").into_os_string()),
            user_profile: Some(data_of(&profile).join("home").into_os_string()),
        };
        collect_with(env, &[], ready(), move |_| Some(target.clone())).unwrap()
    };

    // `current` is a file, so nothing can exist below it.
    let broken = report(root.join("current").join("ads-launcher.exe"));

    assert!(broken.shortcuts[0].present);
    assert_eq!(broken.shortcuts[0].target_present, Some(false));
    assert!(!broken.healthy);
    let sound = report(root.join("current"));
    assert_eq!(sound.shortcuts[0].target_present, Some(true));
    assert!(sound.healthy);
}

#[test]
fn a_target_that_cannot_be_judged_locally_is_not_reported_as_missing() {
    let missing = std::env::temp_dir().join("ads-missing-target");
    assert_eq!(target_present(&missing), Some(false));
    for unknown in ["%LOCALAPPDATA%/app/ads-launcher.exe", "relative.exe"] {
        assert_eq!(target_present(Path::new(unknown)), None, "{unknown}");
    }
    #[cfg(windows)]
    assert_eq!(target_present(Path::new(r"\\server\share\a.exe")), None);
}
