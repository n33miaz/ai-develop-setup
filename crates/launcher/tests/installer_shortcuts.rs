#![cfg(windows)]

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

const SHELL_LINK_HEADER: [u8; 20] = [
    0x4C, 0x00, 0x00, 0x00, // HeaderSize = 76
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00,
    0x00, // CLSID 00021401-0000-0000-C000-000000000046
    0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

struct Profile(PathBuf);

impl Profile {
    fn new(name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join(".test-tmp")
            .join(format!("shortcut-{name}-{}-{stamp}", std::process::id()));
        for dir in ["local", "roaming", "profile", "temp"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        Self(root)
    }

    fn apply(&self, consent: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ads-launcher"));
        command.arg("--installer-apply");
        if consent {
            command.arg("--consent");
        }
        command
            .current_dir(&self.0)
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join("roaming"))
            .env("USERPROFILE", self.0.join("profile"))
            .env("TEMP", self.0.join("temp"))
            .env("TMP", self.0.join("temp"))
            .output()
            .unwrap()
    }

    fn link(&self) -> PathBuf {
        self.0
            .join("roaming/Microsoft/Windows/Start Menu/Programs/ai-develop-setup.lnk")
    }

    fn journal(&self) -> String {
        fs::read_to_string(self.0.join("local/ai-develop-setup/installer-apply.jsonl")).unwrap()
    }
}

fn contains_utf16le(haystack: &[u8], needle: &str) -> bool {
    let encoded: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
    haystack
        .windows(encoded.len())
        .any(|window| window == encoded.as_slice())
}

#[test]
fn consent_creates_a_shell_link_and_resume_preserves_the_journal() {
    let profile = Profile::new("resume");
    assert!(!profile.apply(false).status.success());
    assert!(!profile.link().exists());

    let first = profile.apply(true);
    assert!(first.status.success(), "{first:?}");
    let bytes = fs::read(profile.link()).unwrap();
    assert!(bytes.starts_with(&SHELL_LINK_HEADER));
    assert!(contains_utf16le(&bytes, "ads-launcher.exe"));
    assert!(
        !profile
            .0
            .join("profile/Desktop/ai-develop-setup.lnk")
            .exists()
    );

    let journal = profile.journal();
    let last: Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(last["step"], "shortcut:start_menu:ai-develop-setup.lnk");
    assert_eq!(last["outcome"], "done");
    assert!(last["detail"].as_str().is_some_and(|d| !d.is_empty()));

    let resumed = profile.apply(true);
    assert!(resumed.status.success(), "{resumed:?}");
    assert!(
        String::from_utf8(resumed.stdout)
            .unwrap()
            .ends_with("shortcut:start_menu:ai-develop-setup.lnk: already_done\n")
    );
    assert_eq!(profile.journal(), journal);

    fs::rename(profile.link(), profile.0.join("previous.lnk")).unwrap();
    assert!(profile.apply(true).status.success());
    assert_eq!(
        profile.journal().lines().count(),
        journal.lines().count() + 1
    );
}

#[test]
fn an_unrecorded_file_and_a_replacement_with_identical_bytes_are_preserved() {
    let profile = Profile::new("collision");
    let path = profile.link();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"existing").unwrap();

    let refused = profile.apply(true);
    assert!(!refused.status.success());
    assert_eq!(fs::read(&path).unwrap(), b"existing");
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("step shortcut:start_menu:ai-develop-setup.lnk failed")
    );

    fs::rename(&path, profile.0.join("existing")).unwrap();
    assert!(profile.apply(true).status.success());

    let original = profile.0.join("original.lnk");
    fs::rename(&path, &original).unwrap();
    fs::copy(&original, &path).unwrap();
    assert!(!profile.apply(true).status.success());
    assert_eq!(fs::read(&path).unwrap(), fs::read(original).unwrap());
    let journal = profile.journal();
    let last: Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(last["outcome"], "failed");
}
