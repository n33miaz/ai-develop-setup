//! The forms of a path that the check of the backup folder compares. Pure: no disk access.

mod common;

use ads_core::memory_layers::{BACKUP_DIRECTORY_ERRORS, BackupError, DEFAULT_POLICY};
use ads_core::memory_layers::{CaptureDecision, MemoryLayersPolicy};
use common::policy;

const VOLUME: &str = "E:/volumes/store";

fn check(folder: &str, profile: &str, volume: &str) -> Result<(), BackupError> {
    let folder = format!("directory = '{folder}'");
    policy(&[("directory = \"\"", &folder)]).check_backup_location(profile, volume)
}

#[test]
fn the_long_form_of_a_path_is_the_same_folder() {
    let profiles = [
        r"C:\Users\someone",
        r"\\?\C:\Users\someone",
        "//?/c:/users/someone/",
    ];
    for profile in profiles {
        for (folder, expected) in [
            (r"C:\Users\someone\copies", Err(BackupError::InsideProfile)),
            (
                r"\\?\C:\Users\someone\copies",
                Err(BackupError::InsideProfile),
            ),
            ("//?/c:/users/someone", Err(BackupError::InsideProfile)),
            (r"\\?\C:\Users\someone2\copies", Ok(())),
            (r"\\?\D:\copies", Ok(())),
            (r"\\server\share\copies", Ok(())),
        ] {
            assert_eq!(
                check(folder, profile, VOLUME),
                expected,
                "{folder} {profile}"
            );
        }
    }
    for volume in [VOLUME, r"\\?\E:\volumes\store"] {
        for folder in [r"E:\volumes\store\copies", r"\\?\E:\volumes\store\copies"] {
            let expected = Err(BackupError::InsideStoreVolume);
            assert_eq!(
                check(folder, "C:/Users/someone", volume),
                expected,
                "{folder} {volume}"
            );
        }
    }
}

#[test]
fn a_device_path_is_not_a_backup_folder() {
    for folder in [
        r"\\.\C:\copies",
        "//./C:/copies",
        r"\??\C:\copies",
        r"\\?\UNC\server\share",
        r"\\?\Volume{0}\copies",
        r"\\?\1:\copies",
    ] {
        let text = DEFAULT_POLICY.replace("directory = \"\"", &format!("directory = '{folder}'"));
        let error = MemoryLayersPolicy::from_toml(&text).expect_err(folder);
        assert!(error.message().contains("device"), "{folder}: {error}");
        assert!(
            BACKUP_DIRECTORY_ERRORS.contains(&error.message()),
            "{error}"
        );
    }
}

#[test]
fn a_profile_that_cannot_be_compared_is_refused() {
    for profile in [
        "",
        "someone",
        "C:someone",
        "/..",
        r"C:\..\Users",
        r"\\?\C:\..",
        r"\\.\C:\Users\someone",
        r"\\?\UNC\server\someone",
    ] {
        let refused = check("D:/copies", profile, VOLUME);
        assert_eq!(refused, Err(BackupError::ProfileUnknown), "{profile}");
    }
}

/// As a relative folder, which the capture list does not prove outside either.
#[test]
fn a_device_path_is_not_proven_outside_the_capture_list() {
    let mode = "capture_mode = \"deny\"";
    let text = DEFAULT_POLICY
        .replace("capture_mode = \"allow\"", mode)
        .replace("enabled = false", "enabled = true")
        .replace("directory = \"\"", "directory = 'D:/copies'");
    assert!(text.contains(mode));
    let policy = MemoryLayersPolicy::from_toml(&text).unwrap();
    assert_eq!(
        policy.capture_decision("C:/dev", "text"),
        CaptureDecision::Keep
    );
    for folder in ["dev", r"\\.\Volume{0}\dev"] {
        let decision = policy.capture_decision(folder, "text");
        assert_ne!(decision, CaptureDecision::Keep, "{folder}");
    }
}
