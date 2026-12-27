//! The enable and undo command of output compaction, on real temporary folders.

mod common;

use std::fs;
use std::path::PathBuf;

use ads_adapter_fs::compaction_command::run;
use common::Sandbox;
use sha2::{Digest, Sha256};

const MINE: &str = "{\"model\": \"x\"}\r\n";
const INSTRUCTIONS: &str = include_str!("../../../../defaults/instructions.toml");
const POLICY: &str = include_str!("../../../../defaults/output-compaction.toml");

struct Case {
    sandbox: Sandbox,
}

impl Case {
    fn new(name: &str) -> Self {
        let case = Self {
            sandbox: Sandbox::new(name),
        };
        case.sandbox.dir("in");
        case.write("settings.json", MINE);
        let on = POLICY.replace("enabled_roles = []", "enabled_roles = [\"executor\"]");
        case.write("policy.toml", &on);
        case.write("instructions.toml", INSTRUCTIONS);
        case.write("hook.exe", "hook");
        case.write("compactor.exe", "compactor");
        case.scan(0, &[], "compactor");
        case
    }

    fn path(&self, name: &str) -> PathBuf {
        self.sandbox.dir("in").join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.path(name), content).unwrap();
    }

    fn scan(&self, reported: usize, accepted: &[&str], binary: &str) {
        let digest = Sha256::digest(binary.as_bytes());
        let sha: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut record = format!(
            "binary_sha256 = \"{sha}\"\nsource_commit = \"{}\"\n\
             binary_origin = \"built_from_source\"\nreported = {reported}\n\
             reads_session_stores = false\n",
            "a".repeat(40)
        );
        for item in accepted {
            record += &format!("[[accepted]]\nitem = \"{item}\"\nreason = \"test code\"\n");
        }
        self.write("scan.toml", &record);
    }

    fn restrict(&self, folder: &str) {
        let line = format!("restricted_paths = ['{folder}']");
        assert!(INSTRUCTIONS.contains("restricted_paths = []"));
        self.write(
            "instructions.toml",
            &INSTRUCTIONS.replace("restricted_paths = []", &line),
        );
    }

    fn work(&self) -> String {
        self.sandbox.dir("open").to_str().unwrap().to_owned()
    }

    fn enable(&self, role: &str, confirm: Option<&str>) -> Result<String, String> {
        self.command(role, self.work(), confirm)
    }

    fn enable_in(&self, work: &str) -> Result<String, String> {
        self.command("executor", work.to_owned(), None)
    }

    fn command(&self, role: &str, work: String, confirm: Option<&str>) -> Result<String, String> {
        let mut args = vec!["enable".to_owned(), "--role".to_owned(), role.to_owned()];
        for (option, value) in [
            ("--policy", self.text("policy.toml")),
            ("--instructions", self.text("instructions.toml")),
            ("--settings", self.text("settings.json")),
            ("--receipt", self.text("receipt.json")),
            ("--scan", self.text("scan.toml")),
            ("--hook", self.text("hook.exe")),
            ("--compactor", self.text("compactor.exe")),
            ("--work-folder", work),
            ("--telemetry-off", "COMPACT_TELEMETRY=0".to_owned()),
        ] {
            args.extend([option.to_owned(), value]);
        }
        if let Some(code) = confirm {
            args.extend(["--confirm".to_owned(), code.to_owned()]);
        }
        run(&args)
    }

    fn undo(&self, confirm: Option<&str>) -> Result<String, String> {
        let mut args = vec![
            "undo".to_owned(),
            "--receipt".to_owned(),
            self.text("receipt.json"),
        ];
        if let Some(code) = confirm {
            args.extend(["--confirm".to_owned(), code.to_owned()]);
        }
        run(&args)
    }

    fn names(&self) -> usize {
        fs::read_dir(self.sandbox.dir("in")).unwrap().count()
    }

    fn assert_untouched(&self) {
        assert_eq!(
            fs::read_to_string(self.path("settings.json")).unwrap(),
            MINE
        );
        assert!(!self.path("receipt.json").exists());
        // The six inputs and the settings file: no copy was made.
        assert_eq!(self.names(), 6);
    }
}

fn code_of(output: &str) -> String {
    let (_, code) = output.rsplit_once("--confirm ").unwrap();
    code.trim().to_owned()
}

#[test]
fn a_dry_run_writes_nothing() {
    let case = Case::new("command-dry");
    let shown = case.enable("executor", None).unwrap();
    assert!(shown.contains("PreToolUse"), "{shown}");
    case.assert_untouched();
}

#[test]
fn a_failed_missing_or_unrelated_scan_is_refused() {
    let case = Case::new("command-scan");
    let refused = |expected: &str| {
        let error = case.enable("executor", None).unwrap_err();
        assert!(error.contains(expected), "{error}");
        case.assert_untouched();
    };
    case.scan(2, &["one"], "compactor");
    refused("UnacceptedItems");
    case.scan(2, &["one", "one"], "compactor");
    refused("UnacceptedItems");
    case.scan(0, &[], "another binary");
    refused("AnotherBinary");
    case.write("scan.toml", "reported = 0\n");
    refused("scan record");
    fs::remove_file(case.path("scan.toml")).unwrap();
    let error = case.enable("executor", None).unwrap_err();
    assert!(error.contains("--scan cannot be read"), "{error}");
}

#[test]
fn every_reported_item_accepted_passes() {
    let case = Case::new("command-accepted");
    case.scan(2, &["one", "two"], "compactor");
    assert!(case.enable("executor", None).is_ok());
}

#[test]
fn a_restricted_folder_is_refused() {
    let case = Case::new("command-restricted");
    case.restrict(&case.work());
    let error = case.enable("executor", None).unwrap_err();
    assert!(error.contains("RestrictedFolder"), "{error}");
    case.assert_untouched();
}

#[test]
fn a_role_that_did_not_opt_in_is_refused() {
    let case = Case::new("command-role");
    let error = case.enable("reviewer", None).unwrap_err();
    assert!(error.contains("RoleDisabled"), "{error}");
    case.assert_untouched();
}

#[test]
fn another_confirmation_code_writes_nothing() {
    let case = Case::new("command-code");
    assert!(case.enable("executor", Some("000000000000")).is_err());
    case.assert_untouched();
}

#[test]
fn undo_restores_the_previous_file() {
    let case = Case::new("command-undo");
    let code = code_of(&case.enable("executor", None).unwrap());
    case.enable("executor", Some(&code)).unwrap();
    let enabled = fs::read_to_string(case.path("settings.json")).unwrap();
    assert!(enabled.contains("--role"), "{enabled}");

    let code = code_of(&case.undo(None).unwrap());
    let shown = fs::read_to_string(case.path("settings.json")).unwrap();
    assert_eq!(shown, enabled, "the dry run of the undo writes nothing");
    case.undo(Some(&code)).unwrap();
    assert_eq!(
        fs::read_to_string(case.path("settings.json")).unwrap(),
        MINE
    );
}

#[test]
fn a_work_folder_that_links_into_a_restricted_one_is_refused() {
    let case = Case::new("command-link");
    let private = case.sandbox.dir("private");
    let link = case.sandbox.path("linked-work");
    #[cfg(windows)]
    common::junction(&link, &private);
    #[cfg(not(windows))]
    assert!(common::symlink(&link, &private));
    case.restrict(private.to_str().unwrap());
    let error = case.enable_in(link.to_str().unwrap()).unwrap_err();
    assert!(error.contains("RestrictedFolder"), "{error}");
    case.assert_untouched();
}
