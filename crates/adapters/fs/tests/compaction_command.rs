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
        #[cfg(unix)]
        for program in ["hook.exe", "compactor.exe"] {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(case.path(program), mode).unwrap();
        }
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
        self.with(role, work, confirm, &[])
    }

    /// The command with some of its options given other values.
    fn with(
        &self,
        role: &str,
        work: String,
        confirm: Option<&str>,
        others: &[(&str, String)],
    ) -> Result<String, String> {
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
            let other = others.iter().find(|(name, _)| *name == option);
            let value = other.map_or(value, |(_, other)| other.clone());
            args.extend([option.to_owned(), value]);
        }
        if let Some(code) = confirm {
            args.extend(["--confirm".to_owned(), code.to_owned()]);
        }
        run(&args)
    }

    fn other(&self, option: &str, value: String) -> Result<String, String> {
        self.with("executor", self.work(), None, &[(option, value)])
    }

    fn undo(&self, confirm: Option<&str>) -> Result<String, String> {
        self.undo_from("receipt.json", confirm)
    }

    fn undo_from(&self, receipt: &str, confirm: Option<&str>) -> Result<String, String> {
        let mut args = vec![
            "undo".to_owned(),
            "--receipt".to_owned(),
            self.text(receipt),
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
    // The hook is given the hash that passed the scan, to run no other binary.
    let scanned = Sha256::digest(b"compactor");
    let scanned: String = scanned.iter().map(|byte| format!("{byte:02x}")).collect();
    assert!(enabled.contains("--compactor-sha256"), "{enabled}");
    assert!(enabled.contains(&scanned), "{enabled}");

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

/// A link to a folder, which needs no privilege on either system.
fn folder_link(link: &std::path::Path, target: &std::path::Path) {
    #[cfg(windows)]
    common::junction(link, target);
    #[cfg(not(windows))]
    assert!(common::symlink(link, target));
}

#[test]
fn a_restricted_folder_not_yet_made_behind_a_link_is_refused() {
    let case = Case::new("command-future");
    let alias = case.sandbox.path("alias");
    folder_link(&alias, &case.sandbox.dir("open"));
    case.restrict(alias.join("future").to_str().unwrap());
    let error = case.enable("executor", None).unwrap_err();
    assert!(error.contains("RestrictedFolder"), "{error}");
    case.assert_untouched();
}

#[test]
fn a_code_shown_for_other_settings_is_not_accepted() {
    let case = Case::new("command-state");
    let code = code_of(&case.enable("executor", None).unwrap());
    let edited = MINE.replace('x', "y");
    case.write("settings.json", &edited);
    let error = case.enable("executor", Some(&code)).unwrap_err();
    assert!(error.contains("--confirm"), "{error}");
    let found = fs::read_to_string(case.path("settings.json")).unwrap();
    assert_eq!(found, edited);
}

#[test]
fn a_code_of_an_undo_does_not_undo_another_file() {
    let case = Case::new("command-target");
    let code = code_of(&case.enable("executor", None).unwrap());
    case.enable("executor", Some(&code)).unwrap();
    // A second file with the same bytes before and after.
    let enabled = fs::read_to_string(case.path("settings.json")).unwrap();
    case.write("other.json", &enabled);
    case.write("other.json.antes-copy", MINE);
    let text = fs::read_to_string(case.path("receipt.json")).unwrap();
    let mut receipt: serde_json::Value = serde_json::from_str(&text).unwrap();
    receipt["file"] = case.text("other.json").into();
    receipt["backup"] = case.text("other.json.antes-copy").into();
    case.write("other-receipt.json", &receipt.to_string());

    let code = code_of(&case.undo(None).unwrap());
    let error = case
        .undo_from("other-receipt.json", Some(&code))
        .unwrap_err();
    assert!(error.contains("--confirm"), "{error}");
    let found = fs::read_to_string(case.path("other.json")).unwrap();
    assert_eq!(found, enabled);
}

#[test]
fn a_program_that_cannot_run_is_refused() {
    let case = Case::new("command-program");
    case.write("hook.data", "hook");
    case.write("compactor.data", "compactor");
    for (option, file) in [("--hook", "hook.data"), ("--compactor", "compactor.data")] {
        let error = case.other(option, case.text(file)).unwrap_err();
        assert!(error.contains(option), "{error}");
    }
}

#[test]
fn a_failed_write_keeps_the_reserved_receipt() {
    let case = Case::new("command-reserved");
    let code = code_of(&case.enable("executor", None).unwrap());
    let settings = case.path("settings.json");
    let writable = fs::metadata(&settings).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&settings, read_only).unwrap();
    if fs::File::options().write(true).open(&settings).is_ok() {
        eprintln!("SKIPPED: this user writes read-only files");
        fs::set_permissions(&settings, writable).unwrap();
        return;
    }
    let result = case.enable("executor", Some(&code));
    fs::set_permissions(&settings, writable).unwrap();
    let error = result.unwrap_err();
    assert!(case.path("receipt.json").exists(), "{error}");
    assert!(error.contains(&case.text("receipt.json")), "{error}");
}

#[test]
fn a_receipt_is_not_made_through_a_linked_folder() {
    let case = Case::new("command-receipt-link");
    let tool = case.sandbox.dir(".codex");
    let link = case.sandbox.path("receipts");
    folder_link(&link, &tool);
    let receipt = link.join("receipt.json").to_str().unwrap().to_owned();
    let others = [("--receipt", receipt)];
    let code = code_of(&case.with("executor", case.work(), None, &others).unwrap());
    let result = case.with("executor", case.work(), Some(&code), &others);
    assert!(result.is_err(), "{result:?}");
    assert!(!tool.join("receipt.json").exists());
    case.assert_untouched();
}

#[test]
fn a_login_file_is_not_read_as_an_input() {
    let case = Case::new("command-login");
    let code = code_of(&case.enable("executor", None).unwrap());
    case.enable("executor", Some(&code)).unwrap();
    for (option, content) in [
        ("--policy", "policy.toml"),
        ("--instructions", "instructions.toml"),
        ("--scan", "scan.toml"),
        ("--compactor", "compactor.exe"),
    ] {
        fs::copy(case.path(content), case.path("auth.json")).unwrap();
        let error = case.other(option, case.text("auth.json")).unwrap_err();
        assert!(error.contains("LoginFile"), "{option}: {error}");
    }
    fs::copy(case.path("receipt.json"), case.path("auth.json")).unwrap();
    let error = case.undo_from("auth.json", None).unwrap_err();
    assert!(error.contains("LoginFile"), "{error}");
}

/// The arguments of `record-sizes`, with the sizes file `log` of the case folder.
fn record(case: &Case, role: &str, log: &str, confirm: Option<&str>) -> Result<String, String> {
    record_at(case, role, case.work(), case.text(log), confirm)
}

fn record_at(
    case: &Case,
    role: &str,
    work: String,
    log: String,
    confirm: Option<&str>,
) -> Result<String, String> {
    let mut args = vec!["record-sizes".to_owned()];
    for (option, value) in [
        ("--role", role.to_owned()),
        ("--policy", case.text("policy.toml")),
        ("--instructions", case.text("instructions.toml")),
        ("--settings", case.text("settings.json")),
        ("--receipt", case.text("receipt.json")),
        ("--recorder", case.text("hook.exe")),
        ("--size-log", log),
        ("--work-folder", work),
    ] {
        args.extend([option.to_owned(), value]);
    }
    if let Some(code) = confirm {
        args.extend(["--confirm".to_owned(), code.to_owned()]);
    }
    run(&args)
}

fn settings_of(case: &Case) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(case.path("settings.json")).unwrap()).unwrap()
}

#[test]
fn sizes_are_recorded_without_compaction_and_undone() {
    let case = Case::new("command-record");
    let shown = record(&case, "executor", "before.sizes", None).unwrap();
    assert!(shown.contains("PostToolUseFailure"), "{shown}");
    case.assert_untouched();

    record(&case, "executor", "before.sizes", Some(&code_of(&shown))).unwrap();
    let written = settings_of(&case);
    assert_eq!(written["model"], "x");
    assert!(written.get("env").is_none() && written["hooks"].get("PreToolUse").is_none());
    for event in ["PostToolUse", "PostToolUseFailure"] {
        let handler = &written["hooks"][event][0]["hooks"][0];
        assert_eq!(written["hooks"][event][0]["matcher"], "Bash");
        assert_eq!(handler["command"], case.text("hook.exe"));
        let log = case.text("before.sizes");
        let args = serde_json::json!(["record", "--log", log, "--tool", "Bash"]);
        assert_eq!(handler["args"], args);
    }

    let code = code_of(&case.undo(None).unwrap());
    case.undo(Some(&code)).unwrap();
    let restored = fs::read_to_string(case.path("settings.json")).unwrap();
    assert_eq!(restored, MINE);
}

#[test]
fn another_sizes_file_replaces_the_registration_and_compaction_keeps_it() {
    let case = Case::new("command-record-again");
    let other = serde_json::json!({"matcher": "Bash", "hooks": []});
    let mine = serde_json::json!({"hooks": {"PostToolUse": [other.clone()]}});
    case.write("settings.json", &mine.to_string());
    let code = code_of(&record(&case, "executor", "before.sizes", None).unwrap());
    record(&case, "executor", "before.sizes", Some(&code)).unwrap();
    let again = record(&case, "executor", "before.sizes", None).unwrap();
    assert!(again.contains("nothing to change"), "{again}");

    fs::rename(case.path("receipt.json"), case.path("first.json")).unwrap();
    let shown = record(&case, "executor", "after.sizes", None).unwrap();
    assert!(shown.contains("removes:"), "{shown}");
    record(&case, "executor", "after.sizes", Some(&code_of(&shown))).unwrap();
    let groups = settings_of(&case)["hooks"]["PostToolUse"].clone();
    assert_eq!(groups.as_array().unwrap().len(), 2, "{groups}");
    assert_eq!(groups[0], other);
    assert_eq!(groups[1]["hooks"][0]["args"][2], case.text("after.sizes"));

    fs::rename(case.path("receipt.json"), case.path("second.json")).unwrap();
    let code = code_of(&case.enable("executor", None).unwrap());
    case.enable("executor", Some(&code)).unwrap();
    assert_eq!(settings_of(&case)["hooks"]["PostToolUse"], groups);
}

#[test]
fn compaction_alone_records_nothing() {
    let case = Case::new("command-record-off");
    let shown = case.enable("executor", None).unwrap();
    assert!(!shown.contains("PostToolUse"), "{shown}");
}

#[test]
fn recording_follows_the_role_and_restricted_folder_rules() {
    let case = Case::new("command-record-refused");
    let error = record(&case, "reviewer", "a.sizes", None).unwrap_err();
    assert!(error.contains("RoleDisabled"), "{error}");
    let error = record(&case, "executor", "a.txt", None).unwrap_err();
    assert!(error.contains("BadSizeLog"), "{error}");

    let private = case.sandbox.dir("private");
    case.restrict(private.to_str().unwrap());
    let restricted = |work: String, log: String| {
        let error = record_at(&case, "executor", work, log, None).unwrap_err();
        assert!(error.contains("RestrictedFolder"), "{error}");
    };
    let text = |path: PathBuf| path.to_str().unwrap().to_owned();
    restricted(text(private.clone()), case.text("a.sizes"));
    restricted(case.work(), text(private.join("a.sizes")));
    let link = case.sandbox.path("linked-logs");
    folder_link(&link, &private);
    restricted(case.work(), text(link.join("a.sizes")));
    case.assert_untouched();
}

#[test]
fn a_sizes_file_in_a_tool_folder_is_refused() {
    let case = Case::new("command-record-tool");
    let tool = case.sandbox.dir(".codex");
    let link = case.sandbox.path("logs");
    folder_link(&link, &tool);
    for folder in [tool, link] {
        let log = folder.join("a.sizes").to_str().unwrap().to_owned();
        let error = record_at(&case, "executor", case.work(), log, None).unwrap_err();
        assert!(error.contains("ToolFolder"), "{error}");
    }
    case.assert_untouched();
}

#[test]
fn a_sizes_file_that_is_the_receipt_or_the_settings_is_refused() {
    let case = Case::new("command-record-overlap");
    for (option, log) in [("receipt", "out.sizes"), ("settings", "SET.sizes")] {
        case.write("set.sizes", MINE);
        let other = [("--receipt", "out.sizes"), ("--settings", "set.sizes")];
        let mut args = vec!["record-sizes".to_owned()];
        for (name, value) in [
            ("--role", "executor".to_owned()),
            ("--policy", case.text("policy.toml")),
            ("--instructions", case.text("instructions.toml")),
            ("--recorder", case.text("hook.exe")),
            ("--work-folder", case.work()),
            ("--size-log", case.text(log)),
        ] {
            args.extend([name.to_owned(), value]);
        }
        for (name, value) in other {
            args.extend([name.to_owned(), case.text(value)]);
        }
        let error = run(&args).unwrap_err();
        assert!(error.contains(&format!("the --{option} file")), "{error}");
    }
}

#[test]
fn a_sizes_target_the_recorder_cannot_use_is_refused() {
    let case = Case::new("command-record-kind");
    case.sandbox.dir("in/folder.sizes");
    let error = record(&case, "executor", "folder.sizes", None).unwrap_err();
    assert!(error.contains("regular file"), "{error}");

    #[cfg(unix)]
    {
        case.write("real.sizes", "");
        assert!(common::symlink(
            &case.path("linked.sizes"),
            &case.path("real.sizes")
        ));
        let error = record(&case, "executor", "linked.sizes", None).unwrap_err();
        assert!(error.contains("regular file"), "{error}");
    }
}

#[test]
fn the_registered_sizes_file_has_its_folder_links_resolved() {
    let case = Case::new("command-record-alias");
    let logs = case.sandbox.dir("logs-real");
    let alias = case.sandbox.path("logs-alias");
    folder_link(&alias, &logs);
    let log = alias.join("a.sizes").to_str().unwrap().to_owned();
    let shown = record_at(&case, "executor", case.work(), log.clone(), None).unwrap();
    let code = code_of(&shown);
    record_at(&case, "executor", case.work(), log, Some(&code)).unwrap();

    let written = settings_of(&case);
    let registered = written["hooks"]["PostToolUse"][0]["hooks"][0]["args"][2]
        .as_str()
        .unwrap();
    assert!(!registered.contains("logs-alias"), "{registered}");
    assert!(registered.contains("logs-real"), "{registered}");
}

#[test]
fn recording_needs_no_compaction_command() {
    let case = Case::new("command-record-no-commands");
    let listed = r#"commands = ["git status", "git log", "ls"]"#;
    let policy = fs::read_to_string(case.path("policy.toml")).unwrap();
    assert!(policy.contains(listed));
    case.write("policy.toml", &policy.replace(listed, "commands = []"));
    record(&case, "executor", "before.sizes", None).unwrap();
    let error = case.enable("executor", None).unwrap_err();
    assert!(error.contains("NotListed"), "{error}");
}

#[test]
fn another_sizes_file_replaces_the_recorder_in_a_shared_group() {
    let case = Case::new("command-record-shared");
    let code = code_of(&record(&case, "executor", "before.sizes", None).unwrap());
    record(&case, "executor", "before.sizes", Some(&code)).unwrap();
    let mine = serde_json::json!({"type": "command", "command": "mine"});
    let mut settings = settings_of(&case);
    let handlers = settings["hooks"]["PostToolUse"][0]["hooks"].as_array_mut();
    handlers.unwrap().push(mine.clone());
    case.write("settings.json", &settings.to_string());

    fs::rename(case.path("receipt.json"), case.path("first.json")).unwrap();
    let shown = record(&case, "executor", "after.sizes", None).unwrap();
    record(&case, "executor", "after.sizes", Some(&code_of(&shown))).unwrap();
    let groups = settings_of(&case)["hooks"]["PostToolUse"].clone();
    let text = groups.to_string();
    assert!(!text.contains("before.sizes"), "{text}");
    assert_eq!(text.matches("after.sizes").count(), 1, "{text}");
    assert_eq!(groups[0]["hooks"], serde_json::json!([mine]));
}
