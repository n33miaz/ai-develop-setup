//! `ads-launcher --installer-plan` driven from the command line.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const CONTENT: &[u8] = b"daemon bytes";

/// A scratch folder with a package, its sibling manifest and a fake user profile.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("installer-plan-{name}-{}", std::process::id()));
        for folder in ["pkg/bin", "local", "roaming", "profile", "temp"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("pkg/bin/daemon"), CONTENT).unwrap();
        let digest: String = Sha256::digest(CONTENT)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let manifest = json!({
            "version": 1,
            "build": "dev-20300102-0123456",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "created_at": "2030-01-02T03:04:05Z",
            "files": [{ "path": "bin/daemon", "sha256": format!("sha256:{digest}") }],
        });
        fs::write(root.join("pkg.manifest.json"), manifest.to_string()).unwrap();
        Self(root)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ads-launcher"))
            .arg("--installer-plan")
            .args(args)
            .current_dir(&self.0)
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join("roaming"))
            .env("USERPROFILE", self.0.join("profile"))
            .env("TEMP", self.0.join("temp"))
            .env("TMP", self.0.join("temp"))
            .output()
            .unwrap()
    }

    /// Runs the command, asserts that nothing under the scratch folder changed and returns the steps.
    fn steps(&self, args: &[&str]) -> Vec<Value> {
        let before = snapshot(&self.0);
        let output = self.run(args);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(snapshot(&self.0), before);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        report["steps"].as_array().unwrap().clone()
    }
}

impl Drop for Scratch {
    // Removes only the entries the fixture is known to create; anything else stays behind.
    fn drop(&mut self) {
        for file in ["pkg/bin/daemon", "pkg.manifest.json", "other.json"] {
            let _ = fs::remove_file(self.0.join(file));
        }
        for folder in ["pkg/bin", "pkg", "local", "roaming", "profile", "temp", ""] {
            let _ = fs::remove_dir(self.0.join(folder));
        }
    }
}

/// Every path under `root` with its content (`None` for folders).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path.clone());
                out.insert(path, None);
            } else {
                let content = fs::read(&path).unwrap();
                out.insert(path, Some(content));
            }
        }
    }
    out
}

fn assert_blocked(step: &Value, reason: &str) {
    assert_eq!(step["id"], "verify_package");
    assert_eq!(step["action"], "blocked_package");
    let actual = step["reason"].as_str().unwrap();
    assert!(actual.starts_with(reason), "{actual}");
}

#[test]
fn an_intact_package_adds_one_verification_step() {
    let scratch = Scratch::new("intact");
    let without = scratch.steps(&[]);
    let with = scratch.steps(&["--package", "pkg"]);

    assert!(without.iter().all(|step| step["id"] != "verify_package"));
    assert!(without.iter().all(|step| step.get("reason").is_none()));
    assert_eq!(with[0]["action"], "verify_package");
    assert_eq!(
        with[0]["target"],
        scratch.0.join("pkg").display().to_string()
    );
    assert!(with[0].get("reason").is_none());
    assert_eq!(with[1..], without[..]);
}

#[test]
fn an_altered_file_blocks_the_package() {
    let scratch = Scratch::new("altered");
    fs::write(scratch.0.join("pkg/bin/daemon"), b"daemon bytez").unwrap();
    let steps = scratch.steps(&["--package", "pkg"]);
    assert_blocked(&steps[0], "digest does not match manifest: bin/daemon");
    assert!(steps.len() > 1, "the rest of the plan is still reported");
}

#[test]
fn a_missing_folder_blocks_the_package() {
    let scratch = Scratch::new("missing");
    let steps = scratch.steps(&["--package", "absent"]);
    assert_blocked(&steps[0], "package folder cannot be read");
    assert!(!scratch.0.join("absent").exists());
}

#[test]
fn the_manifest_can_be_named_and_a_bad_one_is_not_quoted() {
    let scratch = Scratch::new("manifest");
    let named = scratch.steps(&["--package", "pkg", "--manifest", "pkg.manifest.json"]);
    assert_eq!(named[0]["action"], "verify_package");

    let absent = scratch.steps(&["--package", "pkg", "--manifest", "other.json"]);
    assert_blocked(&absent[0], "manifest cannot be read");

    fs::write(scratch.0.join("other.json"), r#"{"private-marker": 1}"#).unwrap();
    let invalid = scratch.steps(&["--package", "pkg", "--manifest", "other.json"]);
    assert_blocked(&invalid[0], "manifest is not a valid update manifest");
    assert!(!invalid[0].to_string().contains("private-marker"));
}

#[test]
fn incomplete_arguments_print_the_usage_and_no_report() {
    let scratch = Scratch::new("usage");
    let cases: [&[&str]; 5] = [
        &["--package"],
        &["--package", ""],
        &["--package", "--manifest"],
        &["--package", "pkg", "--manifest"],
        &["--manifest", "pkg.manifest.json"],
    ];
    for args in cases {
        let output = scratch.run(args);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("usage: ads-launcher"), "{args:?}: {error}");
    }
}
