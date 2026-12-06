use super::*;
use crate::supervisor::tests::TestDir;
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
    let aliases_listed_file = variant.try_exists().unwrap();
    fs::write(variant, b"tampered bytes").unwrap();

    let result = verify_package(&manifest, &dir.0, LIMITS);
    if aliases_listed_file {
        assert!(matches!(result, Err(VerifyError::DigestMismatch(path)) if path == "bin/daemon"));
    } else {
        assert!(matches!(result, Err(VerifyError::Unlisted(path))
            if path == "bin/daemon" || path == "bin/DAEMON"));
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
