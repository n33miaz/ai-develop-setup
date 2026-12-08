use super::*;
use crate::{supervisor::tests::TestDir, verify::PackageLimits};
use std::{fs, io::Cursor};

const BUILD: &str = "dev-20300102-0123456";
const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

fn package_of(content: &[u8]) -> TestDir {
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("pkg/bin")).unwrap();
    fs::write(dir.0.join("pkg/bin/daemon"), content).unwrap();
    let manifest = crate::verify::tests::manifest_for(BUILD, &[("bin/daemon", content)]);
    fs::write(
        dir.0.join("pkg.update.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    crate::verify::tests::sign(&dir.0.join("pkg.update.json"));
    dir
}

fn env_of(data: &TestDir) -> UserEnv {
    UserEnv {
        local_app_data: Some(data.0.canonicalize().unwrap().into_os_string()),
        ..Default::default()
    }
}

fn request(package: &TestDir) -> PackageRequest {
    PackageRequest {
        root: package.0.join("pkg"),
        manifest: None,
        limits: LIMITS,
        trust: crate::verify::tests::test_trust(&package.0),
    }
}

fn run_with(
    answer: &str,
    data: &TestDir,
    package: &TestDir,
) -> (Result<Vec<String>, String>, String) {
    let mut prompt = Vec::new();
    let result = run(
        &mut Cursor::new(answer.as_bytes().to_vec()),
        &mut prompt,
        env_of(data),
        request(package),
        &[],
    );
    (result, String::from_utf8(prompt).unwrap())
}

fn is_empty(data: &TestDir) -> bool {
    fs::read_dir(&data.0).unwrap().next().is_none()
}

#[test]
fn without_an_explicit_yes_nothing_is_changed() {
    for answer in ["", "\n", "n\n", "no\n", "maybe\n"] {
        let data = TestDir::new();
        let package = package_of(b"daemon");
        let (result, _) = run_with(answer, &data, &package);
        assert_eq!(
            result.unwrap_err(),
            "consent not given, nothing was changed"
        );
        assert!(is_empty(&data), "{answer:?}");
    }
}

#[test]
fn consent_is_asked_once_and_the_phases_run_in_order() {
    let data = TestDir::new();
    let package = package_of(b"daemon");

    let (result, prompt) = run_with("Yes\n", &data, &package);

    let lines = result.unwrap();
    assert_eq!(prompt.matches("[y/N]").count(), 1);
    let at = |needle: &str| lines.iter().position(|l| l.contains(needle)).unwrap();
    assert!(at("install_package: done") < at("first_run: "));
    assert!(at("first_run: ") < at("summary: installation finished"));
    assert!(lines.last().unwrap().starts_with("summary: "));
    assert!(lines.iter().any(|l| l.ends_with(": present")));
    assert!(lines.iter().any(|l| l.contains("claude, codex")));
}

#[test]
fn a_blocked_package_stops_before_any_step_and_writes_nothing() {
    let data = TestDir::new();
    let package = package_of(b"daemon");
    fs::write(package.0.join("pkg/bin/daemon"), b"tampered").unwrap();

    let (result, _) = run_with("y\n", &data, &package);

    assert!(
        result
            .unwrap_err()
            .starts_with("package blocked, nothing was changed")
    );
    assert!(is_empty(&data));
}

#[test]
fn a_failure_stops_the_command_and_a_new_run_resumes_from_the_journal() {
    let data = TestDir::new();
    let package = package_of(b"daemon");
    let root = env_of(&data)
        .local_app_data
        .map(PathBuf::from)
        .unwrap()
        .join(InstallerConfig::defaults().unwrap().install_dir_relative);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    // A file where a configured folder goes fails that step and stops the run.
    let blocker = root.join(&InstallerConfig::defaults().unwrap().apply_folders[0]);
    fs::write(&blocker, b"x").unwrap();

    let (failed, _) = run_with("y\n", &data, &package);
    let reason = failed.unwrap_err();
    assert!(reason.contains("failed"), "{reason}");
    assert!(!reason.contains("summary:"));

    fs::remove_file(&blocker).unwrap();
    let (resumed, _) = run_with("y\n", &data, &package);
    let lines = resumed.unwrap();
    assert!(lines.contains(&"install_folder: already_done".to_owned()));
    assert!(lines.contains(&"install_package: done".to_owned()));
    assert!(lines.last().unwrap().starts_with("summary: "));
}
