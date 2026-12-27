//! `ads-launcher --installer-apply --consent --package` driven from the command line, with every
//! user folder the launcher reads pointed into a scratch folder.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use sha2::{Digest, Sha256};

#[cfg(windows)]
#[path = "common/stub.rs"]
mod stub;

const BUILD: &str = "dev-20300102-0123456";
const CONTENT: &[u8] = b"daemon bytes";
const PREFIX: &str = "installer-apply-";
const CLEANUP_MAX_DEPTH: usize = 16;
const PACKAGE: [&str; 4] = ["--package", "pkg", "--public-key", "test.pub"];

/// A scratch folder with a package, its signed sibling manifest, the key that signed it
/// in `test.pub` and fake user folders.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{PREFIX}{name}-{}", std::process::id()));
        for folder in ["pkg/bin", "local", "roaming", "profile", "temp", "home"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("pkg/bin/daemon"), CONTENT).unwrap();
        let digest: String = Sha256::digest(CONTENT)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let manifest = json!({
            "version": 1,
            "build": BUILD,
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "created_at": "2030-01-02T03:04:05Z",
            "files": [{ "path": "bin/daemon", "sha256": format!("sha256:{digest}") }],
        });
        let manifest = manifest.to_string();
        fs::write(root.join("pkg.update.json"), &manifest).unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let signature = key.sign(manifest.as_bytes()).to_bytes();
        fs::write(root.join("pkg.update.json.sig"), STANDARD.encode(signature)).unwrap();
        let public = key.verifying_key().to_bytes();
        fs::write(root.join("test.pub"), STANDARD.encode(public)).unwrap();
        Self(root)
    }

    fn apply(&self, flags: &[&str]) -> Output {
        self.run(&[&["--installer-apply"], flags, &PACKAGE].concat())
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ads-launcher"))
            .args(args)
            .current_dir(&self.0)
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join("roaming"))
            .env("USERPROFILE", self.0.join("profile"))
            .env("HOME", self.0.join("home"))
            .env("XDG_DATA_HOME", self.0.join("local"))
            .env("TEMP", self.0.join("temp"))
            .env("TMP", self.0.join("temp"))
            .output()
            .unwrap()
    }

    fn local_entries(&self) -> usize {
        fs::read_dir(self.0.join("local")).unwrap().count()
    }
}

impl Scratch {
    fn run_with_input(&self, args: &[&str], input: &str) -> Output {
        use std::io::{ErrorKind, Write};
        use std::process::Stdio;
        let mut child = Command::new(env!("CARGO_BIN_EXE_ads-launcher"))
            .args(args)
            .current_dir(&self.0)
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join("roaming"))
            .env("USERPROFILE", self.0.join("profile"))
            .env("HOME", self.0.join("home"))
            .env("XDG_DATA_HOME", self.0.join("local"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Err(error) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
            assert_eq!(error.kind(), ErrorKind::BrokenPipe, "{error}");
        }
        child.wait_with_output().unwrap()
    }
}

#[test]
fn install_asks_once_then_applies_and_prints_the_summary() {
    let scratch = Scratch::new("install-yes");

    let output = scratch.run_with_input(
        &["--install", "--package", "pkg", "--public-key", "test.pub"],
        "y
",
    );

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.matches("[y/N]").count(), 1, "{stdout}");
    assert!(stdout.contains("install_package: done"), "{stdout}");
    assert!(
        stdout
            .trim_end()
            .lines()
            .last()
            .unwrap()
            .starts_with("summary: ")
    );
}

#[test]
fn install_without_consent_or_package_writes_nothing() {
    let scratch = Scratch::new("install-no");

    let declined = scratch.run_with_input(
        &["--install", "--package", "pkg"],
        "n
",
    );
    let no_package = scratch.run_with_input(
        &["--install"],
        "y
",
    );

    assert!(!declined.status.success(), "{declined:?}");
    assert!(!no_package.status.success(), "{no_package:?}");
    assert_eq!(scratch.local_entries(), 0);
}

#[test]
fn install_tolerates_stdin_closed_by_an_early_exit() {
    let scratch = Scratch::new("install-early-exit");

    let output = scratch.run_with_input(&["--install"], &"y".repeat(1 << 20));

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(scratch.local_entries(), 0);
}

impl Drop for Scratch {
    // Removes the scratch folder entry by entry; a link is removed itself, never followed.
    fn drop(&mut self) {
        let owned = self.0.parent() == Some(Path::new(env!("CARGO_TARGET_TMPDIR")))
            && self
                .0
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(PREFIX));
        if !owned
            || empty(&self.0, &self.0, 0)
                .and_then(|()| fs::remove_dir(&self.0))
                .is_err()
        {
            eprintln!("kept scratch folder {:?}", self.0);
        }
    }
}

fn empty(dir: &Path, top: &Path, depth: usize) -> std::io::Result<()> {
    if depth > CLEANUP_MAX_DEPTH {
        return Err(std::io::Error::other(
            "scratch deeper than the cleanup limit",
        ));
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !path.starts_with(top) || path == top {
            return Err(std::io::Error::other("entry outside the scratch folder"));
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() && !is_link(&meta) {
            empty(&path, top, depth + 1)?;
            fs::remove_dir(&path)?;
        } else if meta.is_dir() {
            fs::remove_dir(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// A symbolic link or, on Windows, any reparse point such as a junction.
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

#[test]
fn an_intact_package_is_installed_and_made_current() {
    let scratch = Scratch::new("intact");

    let output = scratch.apply(&["--consent"]);

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.lines().any(|line| line == "install_package: done"),
        "{stdout}"
    );
    let product = scratch.0.join("local/ai-develop-setup");
    assert_eq!(fs::read(product.join("current")).unwrap(), BUILD.as_bytes());
    assert_eq!(
        fs::read(product.join("versions").join(BUILD).join("bin/daemon")).unwrap(),
        CONTENT
    );
}

#[cfg(windows)]
#[test]
fn the_status_line_program_is_installed_and_removed_with_its_version() {
    let scratch = Scratch::new("status-line");
    let programs = ["ads-status-line.exe"];
    write_package_with(
        &scratch,
        "pkg",
        BUILD,
        "2030-01-02T03:04:05Z",
        CONTENT,
        &programs,
    );
    let output = scratch.apply(&["--consent"]);
    assert!(output.status.success(), "{output:?}");
    let version = scratch
        .0
        .join("local/ai-develop-setup/versions")
        .join(BUILD);
    let installed = version.join("ads-status-line.exe");
    assert_eq!(
        fs::read(&installed).unwrap(),
        fs::read(scratch.0.join("pkg/ads-status-line.exe")).unwrap()
    );

    let removed = scratch.run(&["--uninstall-apply", "--consent"]);

    assert!(removed.status.success(), "{removed:?}");
    assert!(!installed.exists(), "{removed:?}");
    assert!(!version.exists(), "{removed:?}");
}

#[test]
fn a_blocked_package_exits_with_an_error_and_writes_nothing() {
    let scratch = Scratch::new("blocked");
    fs::write(scratch.0.join("pkg/bin/daemon"), b"daemon bytez").unwrap();

    let output = scratch.apply(&["--consent"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("package blocked, nothing was changed"),
        "{stderr}"
    );
    assert_eq!(scratch.local_entries(), 0);
}

#[test]
fn a_package_signed_by_another_key_exits_with_an_error_and_writes_nothing() {
    let scratch = Scratch::new("other-key");
    let other = SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes();
    fs::write(scratch.0.join("test.pub"), STANDARD.encode(other)).unwrap();

    let output = scratch.apply(&["--consent"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("manifest signature does not match the public key"),
        "{stderr}"
    );
    assert_eq!(scratch.local_entries(), 0);
}

#[test]
fn without_a_public_key_option_the_embedded_release_key_is_used() {
    let scratch = Scratch::new("default-key");

    let output = scratch.run(&["--installer-apply", "--consent", "--package", "pkg"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("manifest signature does not match any embedded release public key"),
        "{stderr}"
    );
    assert_eq!(scratch.local_entries(), 0);
}

#[test]
fn a_package_without_consent_is_refused_and_writes_nothing() {
    let scratch = Scratch::new("consent");

    let output = scratch.apply(&[]);

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(scratch.local_entries(), 0);
}

#[test]
fn a_dry_run_lists_the_steps_and_writes_nothing() {
    let scratch = Scratch::new("dry-run");

    let output = scratch.apply(&["--dry-run"]);

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "install_folder: would_run",
        "tool_status:claude: would_run",
        "install_package: would_run",
    ] {
        assert!(stdout.lines().any(|line| line == expected), "{stdout}");
    }
    assert_eq!(scratch.local_entries(), 0);
}

#[test]
fn the_apply_journals_the_tool_status_steps() {
    let scratch = Scratch::new("tool-status");

    let output = scratch.run(&["--installer-apply", "--consent"]);

    assert!(output.status.success(), "{output:?}");
    let journal = fs::read_to_string(
        scratch
            .0
            .join("local/ai-develop-setup/installer-apply.jsonl"),
    )
    .unwrap();
    assert!(
        journal.contains("\"step\":\"tool_status:claude\""),
        "{journal}"
    );
}

const NEXT_BUILD: &str = "dev-20300103-0123457";
const NEXT_CONTENT: &[u8] = b"daemon v2 bytes";

/// Writes the package `pkg2` of `NEXT_BUILD` with its signed sibling manifest.
fn write_next_package(scratch: &Scratch) {
    write_package(
        scratch,
        "pkg2",
        NEXT_BUILD,
        "2030-01-03T03:04:05Z",
        NEXT_CONTENT,
    );
}

fn write_package(scratch: &Scratch, dir: &str, build: &str, created_at: &str, content: &[u8]) {
    // On Windows the update starts these before it keeps the new version.
    #[cfg(windows)]
    let programs = &stub::PROGRAMS[..];
    #[cfg(not(windows))]
    let programs = &[];
    write_package_with(scratch, dir, build, created_at, content, programs);
}

fn write_package_with(
    scratch: &Scratch,
    dir: &str,
    build: &str,
    created_at: &str,
    content: &[u8],
    programs: &[&str],
) {
    let package = scratch.0.join(dir);
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(package.join("bin/daemon"), content).unwrap();
    let entry = |path: &str, content: &[u8]| {
        let digest: String = Sha256::digest(content)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        json!({ "path": path, "sha256": format!("sha256:{digest}") })
    };
    let mut files = vec![entry("bin/daemon", content)];
    for name in programs {
        #[cfg(windows)]
        let program = stub::program(&scratch.0);
        #[cfg(not(windows))]
        let program = b"";
        fs::write(package.join(name), program).unwrap();
        files.push(entry(name, program));
    }
    let manifest = json!({
        "version": 1,
        "build": build,
        "commit": "abcdef0123456789abcdef0123456789abcdef01",
        "created_at": created_at,
        "files": files,
    })
    .to_string();
    fs::write(scratch.0.join(format!("{dir}.update.json")), &manifest).unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let sig = key.sign(manifest.as_bytes()).to_bytes();
    let signature = scratch.0.join(format!("{dir}.update.json.sig"));
    fs::write(signature, STANDARD.encode(sig)).unwrap();
}

#[test]
fn update_without_consent_changes_nothing() {
    let scratch = Scratch::new("update-no-consent");
    assert!(scratch.apply(&["--consent"]).status.success());
    write_next_package(&scratch);
    let product = scratch.0.join("local/ai-develop-setup");
    let journal = product.join("installer-apply.jsonl");
    let (current, entries) = (
        fs::read(product.join("current")).unwrap(),
        fs::read(&journal).unwrap(),
    );

    let output = scratch.run(&["--update", "--package", "pkg2", "--public-key", "test.pub"]);

    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("--update changes the current version and needs explicit consent"),
        "{output:?}"
    );
    assert_eq!(fs::read(product.join("current")).unwrap(), current);
    assert_eq!(fs::read(&journal).unwrap(), entries);
    assert!(!product.join("versions").join(NEXT_BUILD).exists());
}

#[cfg(windows)]
#[test]
fn a_daemon_check_that_cannot_run_says_why() {
    let scratch = Scratch::new("update-check-cause");
    assert!(scratch.apply(&["--consent"]).status.success());
    let created_at = "2030-01-03T03:04:05Z";
    write_package_with(&scratch, "pkg2", NEXT_BUILD, created_at, NEXT_CONTENT, &[]);

    let failed = scratch.run(&[
        "--update",
        "--consent",
        "--package",
        "pkg2",
        "--public-key",
        "test.pub",
    ]);

    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("check_rejected"), "{stderr}");
    assert!(stderr.contains("the version lacks a program"), "{stderr}");
}

#[test]
fn update_to_an_older_package_needs_the_allow_downgrade_flag() {
    let scratch = Scratch::new("update-downgrade");
    assert!(scratch.apply(&["--consent"]).status.success());
    write_next_package(&scratch);
    let older = "dev-20300101-0000000";
    write_package(&scratch, "pkg0", older, "2030-01-01T03:04:05Z", CONTENT);
    let run = |flags: &[&str], package: &str| {
        let tail = ["--package", package, "--public-key", "test.pub"];
        scratch.run(&[flags, &tail[..]].concat())
    };
    assert!(run(&["--update", "--consent"], "pkg2").status.success());
    let product = scratch.0.join("local/ai-develop-setup");
    let current = || fs::read_to_string(product.join("current")).unwrap();

    let refused = run(&["--update", "--consent"], "pkg0");
    assert!(!refused.status.success(), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("is older than the current"), "{stderr}");
    assert_eq!(current(), NEXT_BUILD);

    // The flag belongs to `--update` only.
    let misplaced = run(
        &["--installer-apply", "--consent", "--allow-downgrade"],
        "pkg0",
    );
    assert!(!misplaced.status.success(), "{misplaced:?}");
    let stderr = String::from_utf8_lossy(&misplaced.stderr);
    assert!(stderr.contains("[--allow-downgrade]"), "{stderr}");
    assert_eq!(current(), NEXT_BUILD);

    let allowed = run(&["--update", "--allow-downgrade", "--consent"], "pkg0");
    assert!(allowed.status.success(), "{allowed:?}");
    assert_eq!(current(), older);
}

#[test]
fn update_command_switches_to_a_new_package_and_allows_rollback() {
    let scratch = Scratch::new("update-cli");
    assert!(scratch.apply(&["--consent"]).status.success());
    write_next_package(&scratch);
    let (next_build, next_content) = (NEXT_BUILD, NEXT_CONTENT);

    for bad in [
        &["--update"][..],
        &["--update", "--consent"][..],
        &[
            "--update",
            "--consent",
            "--package",
            "pkg2",
            "--config",
            "c.toml",
        ][..],
    ] {
        let output = scratch.run(bad);
        assert!(!output.status.success(), "{bad:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("usage: ads-launcher"));
    }

    let product = scratch.0.join("local/ai-develop-setup");
    let output = scratch.run(&[
        "--update",
        "--dry-run",
        "--package",
        "pkg2",
        "--public-key",
        "test.pub",
    ]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("update: would_run ({BUILD} -> {next_build})")
    );
    assert_eq!(fs::read(product.join("current")).unwrap(), BUILD.as_bytes());
    assert!(!product.join("versions").join(next_build).exists());

    let output = scratch.run(&[
        "--update",
        "--consent",
        "--package",
        "pkg2",
        "--public-key",
        "test.pub",
    ]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout.trim(),
        format!("update: done ({BUILD} -> {next_build})")
    );
    assert_eq!(
        fs::read(product.join("current")).unwrap(),
        next_build.as_bytes()
    );
    assert_eq!(
        fs::read(product.join("versions").join(BUILD).join("bin/daemon")).unwrap(),
        CONTENT
    );
    assert_eq!(
        fs::read(product.join("versions").join(next_build).join("bin/daemon")).unwrap(),
        next_content
    );

    let output = scratch.run(&["--rollback-apply", "--consent"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("rollback: done ({next_build} -> {BUILD})")
    );
    assert_eq!(fs::read(product.join("current")).unwrap(), BUILD.as_bytes());
}

const USER_STATE: [(&str, &[u8]); 2] = [
    ("private/notes.txt", b"synthetic private note"),
    ("profiles/work/settings.json", b"{\"synthetic\":true}"),
];

/// Writes synthetic per-user files into the data folders the installer created.
fn seed_user_state(product: &Path) {
    for (relative, bytes) in USER_STATE {
        let path = product.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

fn assert_user_state_intact(product: &Path) {
    for (relative, bytes) in USER_STATE {
        assert_eq!(
            fs::read(product.join(relative)).unwrap(),
            bytes,
            "{relative}"
        );
    }
}

/// The builds `install_package` completed with, oldest first, a repeat of the previous one
/// dropped: the history `--rollback-apply` plans from.
fn effective_history(product: &Path) -> Vec<String> {
    let journal = fs::read_to_string(product.join("installer-apply.jsonl")).unwrap();
    let mut history: Vec<String> = Vec::new();
    for entry in journal
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["step"] == "install_package")
    {
        let Some(detail) = entry["detail"].as_str() else {
            continue;
        };
        let done = matches!(entry["outcome"].as_str(), Some("done" | "already_done"));
        if done && history.last().map(String::as_str) != Some(detail) {
            history.push(detail.to_string());
        } else if entry["outcome"] == "failed" && history.last().map(String::as_str) == Some(detail)
        {
            history.pop();
        }
    }
    history
}

fn assert_healthy(product: &Path, version: &str, content: &[u8]) {
    assert_eq!(
        fs::read(product.join("current")).unwrap(),
        version.as_bytes()
    );
    assert_eq!(
        fs::read(product.join("versions").join(version).join("bin/daemon")).unwrap(),
        content
    );
}

#[test]
fn a_failed_update_keeps_the_previous_healthy_version_and_user_state() {
    let scratch = Scratch::new("update-failed");
    assert!(scratch.apply(&["--consent"]).status.success());
    write_next_package(&scratch);
    let product = scratch.0.join("local/ai-develop-setup");
    seed_user_state(&product);
    let journal = fs::read(product.join("installer-apply.jsonl")).unwrap();
    assert_eq!(effective_history(&product), [BUILD]);
    fs::create_dir_all(product.join("versions").join(NEXT_BUILD)).unwrap();

    let output = scratch.run(&[
        "--update",
        "--consent",
        "--package",
        "pkg2",
        "--public-key",
        "test.pub",
    ]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("current version kept at {BUILD}")),
        "{stderr}"
    );
    assert_healthy(&product, BUILD, CONTENT);
    assert_user_state_intact(&product);
    assert!(
        !product
            .join("versions")
            .join(NEXT_BUILD)
            .join("bin")
            .exists()
    );
    let after = fs::read(product.join("installer-apply.jsonl")).unwrap();
    assert!(after.starts_with(&journal));
    assert_eq!(effective_history(&product), [BUILD]);
}

#[test]
fn a_rollback_after_an_update_restores_the_previous_version_and_keeps_user_state() {
    let scratch = Scratch::new("rollback-state");
    assert!(scratch.apply(&["--consent"]).status.success());
    write_next_package(&scratch);
    let product = scratch.0.join("local/ai-develop-setup");
    seed_user_state(&product);
    let update = [
        "--update",
        "--consent",
        "--package",
        "pkg2",
        "--public-key",
        "test.pub",
    ];
    assert_eq!(effective_history(&product), [BUILD]);
    assert!(scratch.run(&update).status.success());
    assert_healthy(&product, NEXT_BUILD, NEXT_CONTENT);
    assert_eq!(effective_history(&product), [BUILD, NEXT_BUILD]);

    let plan = scratch.run(&["--rollback-apply", "--dry-run"]);
    assert!(plan.status.success(), "{plan:?}");
    assert_eq!(
        String::from_utf8_lossy(&plan.stdout).trim(),
        format!("rollback: would_run ({NEXT_BUILD} -> {BUILD})")
    );
    assert_healthy(&product, NEXT_BUILD, NEXT_CONTENT);
    assert_eq!(effective_history(&product), [BUILD, NEXT_BUILD]);

    let output = scratch.run(&["--rollback-apply", "--consent"]);

    assert!(output.status.success(), "{output:?}");
    assert_healthy(&product, BUILD, CONTENT);
    assert_eq!(effective_history(&product), [BUILD, NEXT_BUILD, BUILD]);
    assert_eq!(
        fs::read(product.join("versions").join(NEXT_BUILD).join("bin/daemon")).unwrap(),
        NEXT_CONTENT
    );
    assert_user_state_intact(&product);
}
