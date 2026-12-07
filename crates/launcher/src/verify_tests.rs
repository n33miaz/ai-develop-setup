use super::*;
use crate::{
    installer_config::{InstallerConfig, ReleaseKeys},
    supervisor::tests::TestDir,
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;

const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

fn digest_of(bytes: &[u8]) -> String {
    let mut text = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn manifest(files: &[(&str, &[u8])]) -> RecordUpdateManifestV1 {
    manifest_for("dev-20300102-0123456", files)
}

/// A manifest of `build` listing `files` with their digests.
pub(crate) fn manifest_for(build: &str, files: &[(&str, &[u8])]) -> RecordUpdateManifestV1 {
    let files: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({ "path": path, "sha256": digest_of(bytes) }))
        .collect();
    serde_json::from_value(json!({
        "version": 1,
        "build": build,
        "commit": "0123456789abcdef0123456789abcdef01234567",
        "created_at": "2030-01-02T03:04:05Z",
        "files": files,
    }))
    .unwrap()
}

/// A package folder holding `bin/daemon` and `bin/shell`, plus its manifest.
fn package() -> (TestDir, RecordUpdateManifestV1) {
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("bin")).unwrap();
    fs::write(dir.0.join("bin/daemon"), b"daemon bytes").unwrap();
    fs::write(dir.0.join("bin/shell"), b"shell bytes").unwrap();
    let manifest = manifest(&[
        ("bin/daemon", b"daemon bytes"),
        ("bin/shell", b"shell bytes"),
    ]);
    (dir, manifest)
}

#[test]
fn accepts_a_package_that_matches_its_manifest() {
    let (dir, manifest) = package();
    verify_package(&manifest, &dir.0, LIMITS).unwrap();
}

#[test]
fn refuses_a_file_changed_after_the_manifest_was_made() {
    let (dir, manifest) = package();
    fs::write(dir.0.join("bin/daemon"), b"daemon bytez").unwrap();
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::DigestMismatch(path)) if path == "bin/daemon"
    ));
}

#[test]
fn refuses_a_listed_file_that_is_missing() {
    let (dir, manifest) = package();
    fs::remove_file(dir.0.join("bin/shell")).unwrap();
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::Missing(path)) if path == "bin/shell"
    ));
}

#[test]
fn refuses_a_file_the_manifest_does_not_list() {
    let (dir, manifest) = package();
    fs::write(dir.0.join("bin/extra"), b"planted").unwrap();
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::Unlisted(path)) if path == "bin/extra"
    ));
}

#[test]
fn refuses_an_unlisted_file_in_a_new_folder() {
    let (dir, manifest) = package();
    fs::create_dir(dir.0.join("hooks")).unwrap();
    fs::write(dir.0.join("hooks/run"), b"planted").unwrap();
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::Unlisted(path)) if path == "hooks/run"
    ));
}

#[test]
fn refuses_a_folder_where_a_file_is_listed() {
    let (dir, manifest) = package();
    fs::remove_file(dir.0.join("bin/shell")).unwrap();
    fs::create_dir(dir.0.join("bin/shell")).unwrap();
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::NotRegularFile(_))
    ));
}

#[test]
fn refuses_a_file_over_the_per_file_limit() {
    let (dir, _) = package();
    let big = vec![7u8; 1025];
    fs::write(dir.0.join("bin/shell"), &big).unwrap();
    let manifest = manifest(&[("bin/daemon", b"daemon bytes"), ("bin/shell", &big)]);
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::TooLarge(path)) if path == "bin/shell"
    ));
}

#[test]
fn accepts_a_file_exactly_at_the_per_file_limit() {
    let (dir, _) = package();
    let exact = vec![7u8; 1024];
    fs::write(dir.0.join("bin/shell"), &exact).unwrap();
    let manifest = manifest(&[("bin/daemon", b"daemon bytes"), ("bin/shell", &exact)]);
    verify_package(&manifest, &dir.0, LIMITS).unwrap();
}

#[test]
fn refuses_a_package_over_the_total_limit() {
    let (dir, manifest) = package();
    let limits = PackageLimits {
        max_file_bytes: 1024,
        max_total_bytes: 20,
    };
    assert!(matches!(
        verify_package(&manifest, &dir.0, limits),
        Err(VerifyError::TooLarge(_))
    ));
}

#[test]
fn refuses_unsafe_manifest_paths() {
    // The contract type already blocks `..` and a drive letter; the launcher repeats
    // the check and also covers names Windows would alias.
    let (dir, _) = package();
    for path in [
        "bin//daemon",
        "bin/./daemon",
        "bin/daemon.",
        "bin/con",
        "bin/nul.txt",
        "bin/aux.exe",
    ] {
        let manifest = manifest(&[(path, b"x")]);
        assert!(
            matches!(
                verify_package(&manifest, &dir.0, LIMITS),
                Err(VerifyError::UnsafePath(_))
            ),
            "{path}"
        );
    }
    assert!(!safe_relative_path(""));
    assert!(!safe_relative_path("../escape"));
    assert!(!safe_relative_path("a/../b"));
    assert!(!safe_relative_path("/absolute"));
    assert!(!safe_relative_path("C:/windows"));
    assert!(!safe_relative_path("bin\\daemon"));
    assert!(safe_relative_path("bin/ads-daemon.exe"));
}

#[test]
fn refuses_a_path_listed_twice_even_with_different_case() {
    let (dir, _) = package();
    let manifest = manifest(&[
        ("bin/daemon", b"daemon bytes"),
        ("bin/DAEMON", b"daemon bytes"),
    ]);
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::DuplicatePath(_))
    ));
}

#[test]
fn refuses_a_missing_package_folder() {
    let (dir, manifest) = package();
    assert!(matches!(
        verify_package(&manifest, &dir.0.join("absent"), LIMITS),
        Err(VerifyError::Io(_))
    ));
}

#[cfg(unix)]
#[test]
fn refuses_a_link_in_place_of_a_listed_file() {
    let (dir, manifest) = package();
    fs::remove_file(dir.0.join("bin/shell")).unwrap();
    std::os::unix::fs::symlink(dir.0.join("bin/daemon"), dir.0.join("bin/shell")).unwrap();
    assert!(matches!(
        verify_package(&manifest, &dir.0, LIMITS),
        Err(VerifyError::NotRegularFile(_))
    ));
}

#[test]
fn refuses_case_variant_extra_file_alongside_listed_file() {
    let (dir, manifest) = package();
    let variant = dir.0.join("bin/DAEMON");
    let case_sensitive = !variant.try_exists().unwrap();
    fs::write(&variant, b"tampered bytes").unwrap();

    let listed_still_intact = fs::read(dir.0.join("bin/daemon")).unwrap() == b"daemon bytes";
    assert_eq!(
        listed_still_intact, case_sensitive,
        "two distinct files must coexist only on a case-sensitive filesystem"
    );

    let result = verify_package(&manifest, &dir.0, LIMITS);
    if case_sensitive {
        assert!(matches!(result, Err(VerifyError::Unlisted(path))
            if path == "bin/daemon" || path == "bin/DAEMON"));
    } else {
        assert!(matches!(result, Err(VerifyError::DigestMismatch(path)) if path == "bin/daemon"));
    }
}

#[test]
fn refuses_file_exceeding_remaining_total_budget() {
    let (dir, manifest) = package();
    let total_bytes = (b"daemon bytes".len() + b"shell bytes".len()) as u64;
    let limits = PackageLimits {
        max_total_bytes: total_bytes,
        ..LIMITS
    };
    verify_package(&manifest, &dir.0, limits).unwrap();

    let limits = PackageLimits {
        max_total_bytes: total_bytes - 1,
        ..limits
    };
    assert!(matches!(
        verify_package(&manifest, &dir.0, limits),
        Err(VerifyError::TooLarge(path)) if path == "bin/shell"
    ));
}

#[test]
fn accepts_empty_file_after_exhausting_total_budget() {
    let (dir, _) = package();
    fs::write(dir.0.join("bin/shell"), b"").unwrap();
    let contents = b"daemon bytes";
    let manifest = manifest(&[("bin/daemon", contents), ("bin/shell", b"")]);
    let limits = PackageLimits {
        max_total_bytes: contents.len() as u64,
        ..LIMITS
    };
    verify_package(&manifest, &dir.0, limits).unwrap();
}

const TEST_SEED: [u8; 32] = [7; 32];

/// Writes the public key of `seed` to `dir/test.pub` and returns the trust that reads it.
pub(crate) fn trust_with(dir: &Path, seed: [u8; 32]) -> Trust {
    let key = SigningKey::from_bytes(&seed).verifying_key();
    let path = dir.join("test.pub");
    fs::write(
        &path,
        format!(
            "{}
",
            STANDARD.encode(key.to_bytes())
        ),
    )
    .unwrap();
    Trust {
        keys: TrustedKeys::File(path),
        revoked: Vec::new(),
        signature_suffix: ".sig".into(),
    }
}

/// The trust for manifests signed by `sign`, with its key written into `dir`.
pub(crate) fn test_trust(dir: &Path) -> Trust {
    trust_with(dir, TEST_SEED)
}

/// Signs the manifest file at `manifest` with the test key, beside it as `<manifest>.sig`.
pub(crate) fn sign(manifest: &Path) {
    let signature = SigningKey::from_bytes(&TEST_SEED).sign(&fs::read(manifest).unwrap());
    let mut path = manifest.as_os_str().to_owned();
    path.push(".sig");
    fs::write(path, STANDARD.encode(signature.to_bytes())).unwrap();
}

/// A folder holding `pkg/bin/daemon`, the signed sibling manifest and the test key.
fn signed_package() -> (TestDir, Trust) {
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("pkg/bin")).unwrap();
    fs::write(dir.0.join("pkg/bin/daemon"), b"daemon bytes").unwrap();
    let manifest = manifest(&[("bin/daemon", b"daemon bytes")]);
    let path = dir.0.join("pkg.update.json");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    sign(&path);
    let trust = test_trust(&dir.0);
    (dir, trust)
}

fn check(dir: &TestDir, trust: &Trust) -> Result<(), String> {
    check_folder(&dir.0.join("pkg"), None, LIMITS, trust)
}

#[test]
fn accepts_a_manifest_signed_by_the_trusted_key() {
    let (dir, trust) = signed_package();
    check(&dir, &trust).unwrap();
}

#[test]
fn refuses_a_manifest_changed_after_it_was_signed() {
    let (dir, trust) = signed_package();
    let path = dir.0.join("pkg.update.json");
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b' ');
    fs::write(&path, bytes).unwrap();
    let error = check(&dir, &trust).unwrap_err();
    assert_eq!(error, "manifest signature does not match the public key");
}

#[test]
fn refuses_a_manifest_signed_by_another_key() {
    let (dir, _) = signed_package();
    let other = trust_with(&dir.0, [8; 32]);
    let error = check(&dir, &other).unwrap_err();
    assert_eq!(error, "manifest signature does not match the public key");
}

#[test]
fn refuses_a_manifest_without_a_signature() {
    let (dir, trust) = signed_package();
    fs::remove_file(dir.0.join("pkg.update.json.sig")).unwrap();
    let error = check(&dir, &trust).unwrap_err();
    assert!(
        error.starts_with("manifest signature cannot be read"),
        "{error}"
    );
}

#[test]
fn refuses_a_signature_that_is_not_one() {
    let (dir, trust) = signed_package();
    for content in [&b"not base64!"[..], STANDARD.encode([0; 63]).as_bytes()] {
        fs::write(dir.0.join("pkg.update.json.sig"), content).unwrap();
        let error = check(&dir, &trust).unwrap_err();
        assert_eq!(
            error,
            "manifest signature is not a base64 Ed25519 signature"
        );
    }
}

#[test]
fn refuses_a_missing_or_malformed_public_key() {
    let (dir, trust) = signed_package();
    let key_file = dir.0.join("test.pub");
    let content = fs::read(&key_file).unwrap();
    fs::remove_file(&key_file).unwrap();
    let error = check(&dir, &trust).unwrap_err();
    assert!(error.starts_with("public key cannot be read"), "{error}");

    for bad in [&content[..20], &b"not a key"[..]] {
        fs::write(&key_file, bad).unwrap();
        let error = check(&dir, &trust).unwrap_err();
        assert_eq!(error, "public key is not a base64 Ed25519 public key");
    }
    fs::write(&key_file, vec![b'A'; 2048]).unwrap();
    let error = check(&dir, &trust).unwrap_err();
    assert_eq!(error, "public key is larger than the file size limit");
}

#[test]
fn checks_the_signature_before_the_package_files() {
    let (dir, trust) = signed_package();
    fs::write(dir.0.join("pkg/bin/daemon"), b"tampered").unwrap();
    fs::remove_file(dir.0.join("pkg.update.json.sig")).unwrap();
    let error = check(&dir, &trust).unwrap_err();
    assert!(
        error.starts_with("manifest signature cannot be read"),
        "{error}"
    );
}

fn public_key_text(seed: [u8; 32]) -> String {
    STANDARD.encode(SigningKey::from_bytes(&seed).verifying_key().to_bytes())
}

/// Release keys parsed the same way as the shipped `defaults/release-keys.toml`.
fn release_keys(source: &str, trusted: &[[u8; 32]], revoked: &[[u8; 32]]) -> ReleaseKeys {
    let list = |seeds: &[[u8; 32]]| {
        let quoted: Vec<String> = seeds
            .iter()
            .map(|seed| format!("\"{}\"", public_key_text(*seed)))
            .collect();
        format!("[{}]", quoted.join(", "))
    };
    ReleaseKeys::parse(&format!(
        "source = \"{source}\"\ntrusted = {}\nrevoked = {}\n",
        list(trusted),
        list(revoked)
    ))
    .unwrap()
}

/// The trust the launcher builds from `keys` with no `--public-key`, its folder being `dir`.
fn launcher_trust(dir: &TestDir, keys: ReleaseKeys, public_key: Option<PathBuf>) -> Trust {
    InstallerConfig::defaults()
        .unwrap()
        .trust(&dir.0, public_key, keys)
}

#[test]
fn accepts_a_manifest_signed_by_an_embedded_release_key() {
    let (dir, _) = signed_package();
    let trust = launcher_trust(&dir, release_keys("embedded", &[TEST_SEED], &[]), None);
    assert!(matches!(trust.keys, TrustedKeys::Embedded(_)));
    check(&dir, &trust).unwrap();
}

#[test]
fn accepts_any_listed_release_key_so_a_new_key_can_be_rolled_out() {
    let (dir, _) = signed_package();
    let keys = release_keys("embedded", &[[9; 32], TEST_SEED], &[]);
    check(&dir, &launcher_trust(&dir, keys, None)).unwrap();
}

#[test]
fn refuses_a_manifest_signed_by_a_key_that_is_not_embedded() {
    let (dir, _) = signed_package();
    let trust = launcher_trust(&dir, release_keys("embedded", &[[8; 32]], &[]), None);
    let error = check(&dir, &trust).unwrap_err();
    assert_eq!(
        error,
        "manifest signature does not match any embedded release public key"
    );
}

#[test]
fn embedded_keys_ignore_a_key_file_beside_the_launcher() {
    let (dir, _) = signed_package();
    fs::copy(dir.0.join("test.pub"), dir.0.join("update-signing.pub")).unwrap();
    let trust = launcher_trust(&dir, release_keys("embedded", &[], &[]), None);
    let error = check(&dir, &trust).unwrap_err();
    assert_eq!(
        error,
        "no release public key is embedded in the launcher; pass --public-key"
    );
}

#[test]
fn the_file_source_reads_the_configured_key_beside_the_launcher() {
    let (dir, _) = signed_package();
    let trust = launcher_trust(&dir, release_keys("file", &[[8; 32]], &[]), None);
    let error = check(&dir, &trust).unwrap_err();
    assert!(error.starts_with("public key cannot be read"), "{error}");
    fs::copy(dir.0.join("test.pub"), dir.0.join("update-signing.pub")).unwrap();
    check(&dir, &trust).unwrap();
}

#[test]
fn a_public_key_option_replaces_the_embedded_keys() {
    let (dir, _) = signed_package();
    let keys = release_keys("embedded", &[[8; 32]], &[]);
    let trust = launcher_trust(&dir, keys, Some(dir.0.join("test.pub")));
    check(&dir, &trust).unwrap();
}

#[test]
fn refuses_a_revoked_key_from_any_source() {
    let (dir, _) = signed_package();
    fs::copy(dir.0.join("test.pub"), dir.0.join("update-signing.pub")).unwrap();
    for (source, option) in [("embedded", Some(dir.0.join("test.pub"))), ("file", None)] {
        let keys = release_keys(source, &[[8; 32]], &[TEST_SEED]);
        let error = check(&dir, &launcher_trust(&dir, keys, option)).unwrap_err();
        assert_eq!(error, "public key is revoked", "{source}");
    }
}

/// Writes the manifest signature as the release workflow does: Ed25519 over the exact manifest
/// bytes, standard base64 on one line with a trailing newline.
fn sign_like_the_release_workflow(dir: &TestDir) {
    let manifest = fs::read(dir.0.join("pkg.update.json")).unwrap();
    let signature = SigningKey::from_bytes(&TEST_SEED).sign(&manifest);
    let line = format!("{}\n", STANDARD.encode(signature.to_bytes()));
    fs::write(dir.0.join("pkg.update.json.sig"), line).unwrap();
}

#[test]
fn accepts_a_release_workflow_signature_with_the_embedded_key() {
    let (dir, _) = signed_package();
    sign_like_the_release_workflow(&dir);
    fs::remove_file(dir.0.join("test.pub")).unwrap();
    let keys = ReleaseKeys::parse(&format!(
        "source = \"embedded\"\ntrusted = [\"{}\"]\nrevoked = []\n",
        public_key_text(TEST_SEED)
    ))
    .unwrap();
    let trust = launcher_trust(&dir, keys, None);
    assert!(matches!(&trust.keys, TrustedKeys::Embedded(keys) if keys.len() == 1));
    check(&dir, &trust).unwrap();
}

#[test]
fn the_shipped_release_key_refuses_a_manifest_signed_by_another_key() {
    let (dir, _) = signed_package();
    sign_like_the_release_workflow(&dir);
    let trust = launcher_trust(&dir, ReleaseKeys::defaults().unwrap(), None);
    assert!(matches!(&trust.keys, TrustedKeys::Embedded(keys) if keys.len() == 1));
    assert_eq!(
        check(&dir, &trust).unwrap_err(),
        "manifest signature does not match any embedded release public key"
    );
}
