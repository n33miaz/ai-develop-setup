//! `ads-launcher --uninstall-apply` driven from the command line, with the user data folder
//! pointed into a scratch folder.

use std::{fs, path::Path, process::Command};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("uninstall-apply-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn launcher(local: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ads-launcher"))
        .args(args)
        .env("LOCALAPPDATA", local)
        .output()
        .unwrap()
}

#[test]
fn refuses_without_consent_with_a_nonzero_exit() {
    let local = scratch("noconsent");
    let kept = local.join("ai-develop-setup");
    fs::create_dir_all(&kept).unwrap();

    let output = launcher(&local, &["--uninstall-apply"]);

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--consent"));
    assert!(kept.exists());
    fs::remove_dir(&kept).unwrap();
    fs::remove_dir(&local).unwrap();
}

#[test]
fn reports_already_absent_when_nothing_is_installed() {
    let local = scratch("absent");

    let output = launcher(&local, &["--uninstall-apply", "--consent"]);

    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["items"][0]["status"], "already_absent");
    fs::remove_dir(&local).unwrap();
}

#[test]
fn rejects_unknown_arguments() {
    let local = scratch("args");

    let output = launcher(&local, &["--uninstall-apply", "--consent", "--force"]);

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage"));
    fs::remove_dir(&local).unwrap();
}
