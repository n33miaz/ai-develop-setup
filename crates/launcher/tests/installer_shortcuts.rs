//! What a user opens after an install: the shortcut, the launcher it points to and its start.

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const FIRST: &str = "dev-20300102-0123456";
const SECOND: &str = "dev-20300103-0123457";

#[cfg(windows)]
const SHELL_LINK_HEADER: [u8; 20] = [
    0x4C, 0x00, 0x00, 0x00, // HeaderSize = 76
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00,
    0x00, // CLSID 00021401-0000-0000-C000-000000000046
    0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

struct Profile(PathBuf);

impl Profile {
    /// Skips the names that are taken.
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join(".test-tmp");
        fs::create_dir_all(&base).unwrap();
        let root = loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = base.join(format!("shortcut-{name}-{}-{next}", std::process::id()));
            match fs::create_dir(&root) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                made => break made.map(|()| root).unwrap(),
            }
        };
        for dir in ["local", "roaming", "profile", "temp"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        Self(root)
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(&self.0)
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join("roaming"))
            .env("USERPROFILE", self.0.join("profile"))
            .env("HOME", self.0.join("profile"))
            .env("XDG_DATA_HOME", self.0.join("local"))
            .env("TEMP", self.0.join("temp"))
            .env("TMP", self.0.join("temp"));
        command
    }

    /// Runs the launcher with a signed package of `build` that holds only `launcher`.
    fn with_package(&self, flags: &[&str], build: &str, launcher: &[u8]) -> Output {
        let package = self.0.join(build);
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("ads-launcher.exe"), launcher).unwrap();
        let digest: String = Sha256::digest(launcher)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let manifest = json!({
            "version": 1,
            "build": build,
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "created_at": "2030-01-02T03:04:05Z",
            "files": [{ "path": "ads-launcher.exe", "sha256": format!("sha256:{digest}") }],
        })
        .to_string();
        let key = SigningKey::from_bytes(&[7; 32]);
        let write = |name: &str, bytes: &[u8]| fs::write(self.0.join(name), bytes).unwrap();
        write(&format!("{build}.update.json"), manifest.as_bytes());
        let signature = STANDARD.encode(key.sign(manifest.as_bytes()).to_bytes());
        write(&format!("{build}.update.json.sig"), signature.as_bytes());
        let public = STANDARD.encode(key.verifying_key().to_bytes());
        write("test.pub", public.as_bytes());
        self.command(Path::new(env!("CARGO_BIN_EXE_ads-launcher")))
            .args(flags)
            .args(["--package", build, "--public-key", "test.pub"])
            .output()
            .unwrap()
    }

    fn install(&self, build: &str, launcher: &[u8]) {
        let output = self.with_package(&["--installer-apply", "--consent"], build, launcher);
        assert!(output.status.success(), "{output:?}");
    }

    fn root(&self) -> PathBuf {
        self.0.join("local/ai-develop-setup")
    }

    /// Starts `program` with no arguments, as a shortcut does, and stops it through its control
    /// folder, wherever that is. Returns the control folder.
    fn start_and_stop(&self, program: &Path) -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let candidates = [self.root(), program.parent().unwrap().to_owned()]
            .map(|folder| folder.join("launcher-control"));
        let mut child = self
            .command(program)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let limit = Instant::now() + Duration::from_secs(30);
        let mut control = None;
        let mut exited = false;
        while !exited && Instant::now() < limit {
            control = control.or_else(|| {
                let found = candidates.iter().find(|c| c.join("state.json").is_file())?;
                fs::write(found.join("stop"), "").unwrap();
                Some(found.clone())
            });
            exited = child.try_wait().unwrap().is_some();
            thread::sleep(Duration::from_millis(20));
        }
        // Stopped before asserting, so a failure leaves no process behind.
        if !exited {
            child.kill().unwrap();
        }
        child.wait().unwrap();
        assert!(exited, "the launcher did not stop");
        control.expect("the launcher published its state")
    }

    #[cfg(windows)]
    fn apply(&self, consent: bool) -> Output {
        self.apply_in(consent, "roaming")
    }

    #[cfg(windows)]
    fn apply_in(&self, consent: bool, app_data: &str) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ads-launcher"));
        command.arg("--installer-apply");
        if consent {
            command.arg("--consent");
        }
        command
            .current_dir(&self.0)
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join(app_data))
            .env("USERPROFILE", self.0.join("profile"))
            .env("TEMP", self.0.join("temp"))
            .env("TMP", self.0.join("temp"))
            .output()
            .unwrap()
    }

    #[cfg(windows)]
    fn link(&self) -> PathBuf {
        self.link_in("roaming")
    }

    #[cfg(windows)]
    fn link_in(&self, app_data: &str) -> PathBuf {
        self.0
            .join(app_data)
            .join("Microsoft/Windows/Start Menu/Programs/ai-develop-setup.lnk")
    }

    #[cfg(windows)]
    fn journal(&self) -> String {
        fs::read_to_string(self.0.join("local/ai-develop-setup/installer-apply.jsonl")).unwrap()
    }
}

#[cfg(windows)]
fn contains_utf16le(haystack: &[u8], needle: &str) -> bool {
    let encoded: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
    haystack
        .windows(encoded.len())
        .any(|window| window == encoded.as_slice())
}

#[test]
fn profiles_with_the_same_name_get_different_folders() {
    assert_ne!(Profile::new("same").0, Profile::new("same").0);
}

#[cfg(windows)]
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
    // The new shortcut is announced and then recorded.
    assert_eq!(
        profile.journal().lines().count(),
        journal.lines().count() + 2
    );
}

#[cfg(windows)]
#[test]
fn an_unrecorded_file_and_a_replacement_with_identical_bytes_are_preserved() {
    let profile = Profile::new("collision");
    let path = profile.link();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"existing").unwrap();

    let refused = profile.apply(true);
    assert!(!refused.status.success());
    assert_eq!(fs::read(&path).unwrap(), b"existing");
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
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

#[cfg(windows)]
#[test]
fn each_destination_keeps_its_own_receipt_when_app_data_changes_and_returns() {
    let profile = Profile::new("destinations");
    fs::create_dir_all(profile.0.join("other")).unwrap();

    let first = profile.apply_in(true, "roaming");
    assert!(first.status.success(), "{first:?}");
    let original = fs::read(profile.link()).unwrap();

    let moved = profile.apply_in(true, "other");
    assert!(moved.status.success(), "{moved:?}");
    let other = fs::read(profile.link_in("other")).unwrap();

    for app_data in ["roaming", "other", "roaming"] {
        let back = profile.apply_in(true, app_data);
        assert!(back.status.success(), "{app_data}: {back:?}");
        assert!(
            String::from_utf8(back.stdout)
                .unwrap()
                .ends_with("shortcut:start_menu:ai-develop-setup.lnk: already_done\n")
        );
    }
    assert_eq!(fs::read(profile.link()).unwrap(), original);
    assert_eq!(fs::read(profile.link_in("other")).unwrap(), other);
}

#[test]
fn a_start_from_the_version_folder_keeps_it_updatable() {
    let profile = Profile::new("start");
    let launcher = fs::read(env!("CARGO_BIN_EXE_ads-launcher")).unwrap();
    profile.install(FIRST, &launcher);
    let version = profile.root().join("versions").join(FIRST);

    let control = profile.start_and_stop(&version.join("ads-launcher.exe"));

    let update = profile.with_package(&["--update", "--dry-run"], SECOND, b"launcher two");
    assert!(update.status.success(), "{update:?}");
    assert_eq!(control, profile.root().join("launcher-control"));
}

#[test]
fn the_installed_launcher_starts_from_the_product_root() {
    let profile = Profile::new("root");
    let launcher = fs::read(env!("CARGO_BIN_EXE_ads-launcher")).unwrap();
    profile.install(FIRST, &launcher);

    let control = profile.start_and_stop(&profile.root().join("ads-launcher.exe"));

    assert_eq!(control, profile.root().join("launcher-control"));
    let state: Value =
        serde_json::from_slice(&fs::read(control.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["stopped"], true);
    let update = profile.with_package(&["--update", "--dry-run"], SECOND, b"launcher two");
    assert!(update.status.success(), "{update:?}");
}

#[cfg(windows)]
fn shortcut_report(profile: &Profile) -> Value {
    let output = profile
        .command(Path::new(env!("CARGO_BIN_EXE_ads-launcher")))
        .arg("--doctor")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    report["shortcuts"][0].clone()
}

#[cfg(windows)]
#[test]
fn the_shortcut_of_a_package_install_points_to_an_existing_file() {
    let profile = Profile::new("target");

    profile.install(FIRST, b"launcher one");

    assert!(profile.link().is_file());
    let shortcut = shortcut_report(&profile);
    let target = PathBuf::from(shortcut["target"].as_str().unwrap());
    assert_eq!(target.file_name().unwrap(), "ads-launcher.exe");
    assert_eq!(fs::read(target).unwrap(), b"launcher one");
    assert_eq!(shortcut["target_present"], true);
}

/// Replaces the recorded shortcut with one as older versions made it: through `current`.
#[cfg(windows)]
fn make_old(profile: &Profile) {
    let script = "$l = (New-Object -ComObject WScript.Shell).CreateShortcut($env:OLD_LINK); \
                  $l.TargetPath = $env:OLD_TARGET; $l.Save(); \
                  Add-Type -Namespace T -Name F -MemberDefinition '[DllImport(\"kernel32.dll\", \
                  SetLastError=true)] public static extern bool GetFileInformationByHandleEx(\
                  Microsoft.Win32.SafeHandles.SafeFileHandle h, int c, byte[] b, int s);'; \
                  $f = [IO.File]::OpenRead($env:OLD_LINK); $b = New-Object byte[] 24; \
                  if (-not [T.F]::GetFileInformationByHandleEx($f.SafeFileHandle, 18, $b, 24)) \
                  { exit 1 }; $f.Close(); \
                  '{0:x}:{1:x}:{2:x}' -f [BitConverter]::ToUInt64($b, 0), \
                  [BitConverter]::ToUInt64($b, 8), [BitConverter]::ToUInt64($b, 16)";
    let target = profile.root().join("current").join("ads-launcher.exe");
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("OLD_LINK", profile.link().components().collect::<PathBuf>())
        .env("OLD_TARGET", target.components().collect::<PathBuf>())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let identity = String::from_utf8(output.stdout).unwrap();
    let bytes = fs::read(profile.link()).unwrap();
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // A receipt as older versions wrote it, without the destination.
    let line = json!({
        "schema_version": 1,
        "step": "shortcut:start_menu:ai-develop-setup.lnk",
        "outcome": "done",
        "detail": format!("{}:{}:{digest}", identity.trim(), bytes.len()),
    });
    let old: String = profile
        .journal()
        .lines()
        .filter(|line| !line.contains("root_launcher") && !line.contains("\"shortcut:"))
        .map(|line| format!("{line}\n"))
        .collect();
    let journal = profile.root().join("installer-apply.jsonl");
    fs::write(journal, format!("{old}{line}\n")).unwrap();
    fs::remove_file(profile.root().join("ads-launcher.exe")).unwrap();
}

#[cfg(windows)]
#[test]
fn the_next_install_repairs_a_shortcut_without_a_target_and_keeps_user_data() {
    let profile = Profile::new("repair");
    profile.install(FIRST, b"launcher one");
    make_old(&profile);
    let kept = profile.root().join("private/notes.txt");
    fs::write(&kept, b"user data").unwrap();
    assert_eq!(shortcut_report(&profile)["target_present"], false);

    profile.install(SECOND, b"launcher two");

    let shortcut = shortcut_report(&profile);
    assert_eq!(shortcut["target_present"], true, "{shortcut}");
    let target = shortcut["target"].as_str().unwrap();
    assert_eq!(fs::read(target).unwrap(), b"launcher two");
    assert_eq!(fs::read(&kept).unwrap(), b"user data");
    let journal = profile.journal();
    profile.install(SECOND, b"launcher two");
    assert_eq!(profile.journal(), journal);
}

#[cfg(windows)]
#[test]
fn a_running_root_launcher_says_that_it_cannot_remove_itself() {
    let profile = Profile::new("self-removal");
    let launcher = fs::read(env!("CARGO_BIN_EXE_ads-launcher")).unwrap();
    profile.install(FIRST, &launcher);
    let installed = profile.root().join("ads-launcher.exe");

    let output = profile
        .command(&installed)
        .args(["--uninstall-apply", "--consent"])
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let items = report["items"].as_array().unwrap();
    let item = |id: &str| items.iter().find(|item| item["id"] == id).unwrap();
    assert_eq!(item("install_package")["status"], "removed", "{report}");
    assert_eq!(item("root_launcher")["status"], "blocked", "{report}");
    let reason = item("root_launcher")["reason"].as_str().unwrap();
    assert!(reason.contains("cannot remove itself"), "{reason}");
    assert!(reason.contains("ads-launcher.exe"), "{reason}");
    assert!(installed.is_file());
}

#[test]
fn an_update_dry_run_repairs_nothing() {
    let profile = Profile::new("dry-run");
    profile.install(FIRST, b"launcher one");
    let placed = profile.root().join("ads-launcher.exe");
    fs::remove_file(&placed).unwrap();
    let journal = profile.root().join("installer-apply.jsonl");
    let before = fs::read(&journal).unwrap();

    let output = profile.with_package(&["--update", "--dry-run"], SECOND, b"launcher two");

    assert!(output.status.success(), "{output:?}");
    assert!(!placed.exists());
    assert_eq!(fs::read(&journal).unwrap(), before);
}
