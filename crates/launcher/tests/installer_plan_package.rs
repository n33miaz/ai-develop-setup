//! `ads-launcher --installer-plan` driven from the command line.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const CONTENT: &[u8] = b"daemon bytes";
const TEST_SEED: [u8; 32] = [7; 32];

/// Writes the test key's signature of `file` beside it as `<file>.sig`.
fn sign(file: &Path) {
    let signature = SigningKey::from_bytes(&TEST_SEED).sign(&fs::read(file).unwrap());
    let mut path = file.as_os_str().to_owned();
    path.push(".sig");
    fs::write(path, STANDARD.encode(signature.to_bytes())).unwrap();
}

/// A scratch folder with a package, its signed sibling manifest, the key that signed it in
/// `test.pub` and a fake user profile.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        Self::with_files(name, &[("bin/daemon", CONTENT)])
    }

    fn with_files(name: &str, files: &[(&str, &[u8])]) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("installer-plan-{name}-{}", std::process::id()));
        for folder in ["pkg/bin", "local", "roaming", "profile", "temp"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let entries: Vec<_> = files
            .iter()
            .map(|(path, content)| {
                fs::write(root.join("pkg").join(path), content).unwrap();
                let digest: String = Sha256::digest(content)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                json!({ "path": path, "sha256": format!("sha256:{digest}") })
            })
            .collect();
        let manifest = json!({
            "version": 1,
            "build": "dev-20300102-0123456",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "created_at": "2030-01-02T03:04:05Z",
            "files": entries,
        });
        fs::write(root.join("pkg.update.json"), manifest.to_string()).unwrap();
        sign(&root.join("pkg.update.json"));
        let public = SigningKey::from_bytes(&TEST_SEED)
            .verifying_key()
            .to_bytes();
        fs::write(root.join("test.pub"), STANDARD.encode(public)).unwrap();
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

    /// Runs the command, trusting `test.pub` for a package, asserts that nothing under the
    /// scratch folder changed and returns the steps.
    fn steps(&self, args: &[&str]) -> Vec<Value> {
        let before = snapshot(&self.0);
        let key: &[&str] = if args.contains(&"--package") {
            &["--public-key", "test.pub"]
        } else {
            &[]
        };
        let output = self.run(&[args, key].concat());
        assert!(output.status.success(), "{output:?}");
        assert_eq!(snapshot(&self.0), before);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        report["steps"].as_array().unwrap().clone()
    }
}

impl Drop for Scratch {
    // Removes only the entries the fixture is known to create; anything else stays behind.
    fn drop(&mut self) {
        for file in [
            "pkg/bin/daemon",
            "pkg/bin/host",
            "pkg.update.json",
            "pkg.update.json.sig",
            "test.pub",
            "other.json",
            "other.json.sig",
            "launcher.toml",
        ] {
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
fn a_manifest_signed_by_another_key_blocks_the_package() {
    let scratch = Scratch::new("other-key");
    let other = SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes();
    fs::write(scratch.0.join("test.pub"), STANDARD.encode(other)).unwrap();
    let steps = scratch.steps(&["--package", "pkg"]);
    assert_blocked(
        &steps[0],
        "manifest signature does not match the public key",
    );
}

/// The files in `tests/fixtures/signed-manifest` were signed by `tools/package/build_package.py`.
fn install_builder_signed_fixture(scratch: &Scratch, manifest: &[u8]) {
    let fixture = |name: &str| {
        fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/signed-manifest")
                .join(name),
        )
        .unwrap()
    };
    fs::write(scratch.0.join("pkg.update.json"), manifest).unwrap();
    fs::write(
        scratch.0.join("pkg.update.json.sig"),
        fixture("pkg.update.json.sig"),
    )
    .unwrap();
    fs::write(scratch.0.join("test.pub"), fixture("test.pub")).unwrap();
}

#[test]
fn a_manifest_signed_by_the_package_builder_is_accepted() {
    let scratch = Scratch::new("builder-signed");
    let manifest = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/signed-manifest/pkg.update.json"),
    )
    .unwrap();
    install_builder_signed_fixture(&scratch, &manifest);
    let steps = scratch.steps(&["--package", "pkg"]);
    assert_eq!(steps[0]["action"], "verify_package");
}

#[test]
fn a_manifest_signed_by_the_package_builder_and_then_altered_is_refused() {
    let scratch = Scratch::new("builder-tampered");
    let mut manifest = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/signed-manifest/pkg.update.json"),
    )
    .unwrap();
    manifest.extend_from_slice(
        b"
",
    );
    install_builder_signed_fixture(&scratch, &manifest);
    let steps = scratch.steps(&["--package", "pkg"]);
    assert_blocked(
        &steps[0],
        "manifest signature does not match the public key",
    );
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
    let named = scratch.steps(&["--package", "pkg", "--manifest", "pkg.update.json"]);
    assert_eq!(named[0]["action"], "verify_package");

    let absent = scratch.steps(&["--package", "pkg", "--manifest", "other.json"]);
    assert_blocked(&absent[0], "manifest cannot be read");

    fs::write(scratch.0.join("other.json"), r#"{"private-marker": 1}"#).unwrap();
    sign(&scratch.0.join("other.json"));
    let invalid = scratch.steps(&["--package", "pkg", "--manifest", "other.json"]);
    assert_blocked(&invalid[0], "manifest is not a valid update manifest");
    assert!(!invalid[0].to_string().contains("private-marker"));
}

#[test]
fn a_launcher_config_overrides_the_package_size_limits() {
    let payload = &[b'a'; 1024];
    let scratch = Scratch::with_files("limits", &[("bin/daemon", payload), ("bin/host", payload)]);
    let config = scratch.0.join("launcher.toml");
    fs::write(
        &config,
        "package_max_file_bytes = 1024\npackage_max_total_bytes = 2047\ncontrol_dir = 'other-control'\n",
    )
    .unwrap();
    let blocked = scratch.steps(&["--package", "pkg", "--config", "launcher.toml"]);
    assert_blocked(&blocked[0], "package size limit exceeded at: bin/host");

    fs::write(
        &config,
        "package_max_file_bytes = 1024\npackage_max_total_bytes = 2048\ncontrol_dir = 'other-control'\n",
    )
    .unwrap();
    let accepted = scratch.steps(&[
        "--package",
        "pkg",
        "--config",
        "launcher.toml",
        "--manifest",
        "pkg.update.json",
    ]);
    let defaults = scratch.steps(&["--package", "pkg"]);
    assert_eq!(accepted, defaults);
    assert_eq!(accepted[0]["action"], "verify_package");
    assert_eq!(blocked[1..], defaults[1..]);

    fs::write(&config, "package_max_file_bytes = 1023\n").unwrap();
    let blocked = scratch.steps(&[
        "--package",
        "pkg",
        "--manifest",
        "pkg.update.json",
        "--config",
        "launcher.toml",
    ]);
    assert_blocked(&blocked[0], "package size limit exceeded at: bin/daemon");
}

#[test]
fn an_invalid_launcher_config_fails_without_a_report() {
    let scratch = Scratch::new("invalid-config");
    let config = scratch.0.join("launcher.toml");
    for (input, expected) in [
        (
            "package_max_file_bytes = [\n# private-marker",
            "invalid launcher configuration TOML",
        ),
        ("package_max_file_bytes = 0\n", "invalid package size limit"),
    ] {
        fs::write(&config, input).unwrap();
        let before = snapshot(&scratch.0);
        let output = scratch.run(&["--package", "pkg", "--config", "launcher.toml"]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("private-marker"), "{error}");
        assert_eq!(snapshot(&scratch.0), before);
    }

    let output = scratch.run(&["--package", "pkg", "--config", "missing.toml"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn incomplete_arguments_print_the_usage_and_no_report() {
    let scratch = Scratch::new("usage");
    let cases: &[&[&str]] = &[
        &["--package"],
        &["--package", ""],
        &["--package", "--manifest"],
        &["--package", "pkg", "--manifest"],
        &["--package", "pkg", "--public-key"],
        &[
            "--package",
            "pkg",
            "--public-key",
            "a.pub",
            "--public-key",
            "b.pub",
        ],
        &["--manifest", "pkg.update.json"],
        &["--config", "launcher.toml"],
        &["--package", "pkg", "--config"],
        &["--package", "pkg", "--config", ""],
        &["--package", "pkg", "--config", "--manifest"],
        &[
            "--package",
            "pkg",
            "--config",
            "launcher.toml",
            "--config",
            "other.toml",
        ],
    ];
    for args in cases {
        let output = scratch.run(args);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("usage: ads-launcher"), "{args:?}: {error}");
    }
}
