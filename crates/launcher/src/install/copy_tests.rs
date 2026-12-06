use super::*;
use crate::supervisor::tests::{TestDir, folder_link};
use crate::verify::tests::manifest_for;

const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};
const BUILD: &str = "dev-20300102-0123456";

/// A package folder with `bin/daemon` and `readme`, and an empty staging folder.
fn fixture() -> (TestDir, TestDir, RecordUpdateManifestV1) {
    let source = TestDir::new();
    fs::create_dir(source.0.join("bin")).unwrap();
    fs::write(source.0.join("bin/daemon"), b"daemon bytes").unwrap();
    fs::write(source.0.join("readme"), b"readme bytes").unwrap();
    let manifest = manifest_for(
        BUILD,
        &[("bin/daemon", b"daemon bytes"), ("readme", b"readme bytes")],
    );
    (source, TestDir::new(), manifest)
}

#[test]
fn copies_every_listed_file_into_staging() {
    let (source, staging, manifest) = fixture();

    copy_package(&manifest, &source.0, &staging.0, LIMITS).unwrap();

    assert_eq!(
        fs::read(staging.0.join("bin/daemon")).unwrap(),
        b"daemon bytes"
    );
    assert_eq!(fs::read(staging.0.join("readme")).unwrap(), b"readme bytes");
}

#[test]
fn a_file_changed_after_the_check_is_refused_by_the_copy_check() {
    let (source, staging, manifest) = fixture();
    fs::write(source.0.join("bin/daemon"), b"swapped bytes").unwrap();

    let error = copy_package(&manifest, &source.0, &staging.0, LIMITS).unwrap_err();

    assert!(
        error
            .to_string()
            .starts_with("copied package does not match"),
        "{error}"
    );
}

#[test]
fn a_folder_swapped_for_a_link_is_not_followed() {
    let (source, staging, manifest) = fixture();
    let outside = TestDir::new();
    fs::write(outside.0.join("daemon"), b"daemon bytes").unwrap();
    fs::remove_file(source.0.join("bin/daemon")).unwrap();
    fs::remove_dir(source.0.join("bin")).unwrap();
    folder_link(&source.0.join("bin"), &outside.0);

    assert!(copy_package(&manifest, &source.0, &staging.0, LIMITS).is_err());

    assert!(!staging.0.join("bin/daemon").exists());
    assert_eq!(fs::read(outside.0.join("daemon")).unwrap(), b"daemon bytes");
}

#[test]
fn a_package_folder_that_is_a_link_is_refused() {
    let (source, staging, manifest) = fixture();
    let holder = TestDir::new();
    let link = holder.0.join("pkg");
    folder_link(&link, &source.0);

    assert!(copy_package(&manifest, &link, &staging.0, LIMITS).is_err());

    assert_eq!(fs::read_dir(&staging.0).unwrap().count(), 0);
}

#[test]
fn a_file_grown_past_the_limit_after_the_check_stops_the_copy() {
    let (source, staging, manifest) = fixture();
    fs::write(source.0.join("bin/daemon"), vec![b'x'; 2048]).unwrap();

    let error = copy_package(&manifest, &source.0, &staging.0, LIMITS).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("size limit exceeded at: bin/daemon"),
        "{error}"
    );
}

#[test]
fn a_file_missing_from_the_package_stops_the_copy() {
    let (source, staging, manifest) = fixture();
    fs::remove_file(source.0.join("readme")).unwrap();

    assert!(copy_package(&manifest, &source.0, &staging.0, LIMITS).is_err());
}
