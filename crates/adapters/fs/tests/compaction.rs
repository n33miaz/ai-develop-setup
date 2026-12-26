//! The output compaction setting in an agent settings file, on real temporary folders.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ads_adapter_fs::compaction::{AgentSettings, Change, Error, Hook, Plan, Receipt};
use ads_adapter_fs::instructions::{Error as FileError, Settings, Step};
use ads_contracts::RecordUsageEventV1Role as Role;
use ads_core::gate::{AbsPath, Decision};
use ads_core::output_compaction::{
    DEFAULT_POLICY, OutputCompactionPolicy, Refusal, Request, SettingRequest,
};
use common::Sandbox;
use serde_json::{Value, json};

const DAY: &str = "2026-12-24";
/// Not the layout the product writes: undo has to bring these exact bytes back.
const MINE: &str = "{\"model\": \"x\",\r\n  \"env\": {\"KEEP\": \"1\"},\n\"hooks\": {\"PreToolUse\": [{\"matcher\": \"Edit|Write\", \"hooks\": []}]}}";

fn policy(from: &str, to: &str) -> OutputCompactionPolicy {
    let on = DEFAULT_POLICY.replace("enabled_roles = []", "enabled_roles = [\"executor\"]");
    assert!(on.contains(from), "{from} not in defaults");
    OutputCompactionPolicy::from_toml(&on.replace(from, to)).unwrap()
}

fn enabled() -> OutputCompactionPolicy {
    policy("", "")
}

/// Absolute in the style of the system the test runs on.
const PROGRAM: &str = if cfg!(windows) {
    "C:/opt/filter/compact"
} else {
    "/opt/filter/compact"
};

fn hook() -> Hook {
    Hook {
        program: PROGRAM.to_owned(),
        args: vec!["--hook".to_owned()],
        telemetry_off: BTreeMap::from([("COMPACT_TELEMETRY".to_owned(), "0".to_owned())]),
    }
}

fn adapter() -> AgentSettings {
    AgentSettings::new(Settings::defaults(), Vec::new()).unwrap()
}

fn plan_with(
    policy: &OutputCompactionPolicy,
    hook: &Hook,
    file: &Path,
    restricted: &[String],
) -> Result<Plan, Error> {
    let request = SettingRequest {
        role: Role::Executor,
        settings_file: file.to_str().unwrap(),
        work_folders: &["/srv/open"],
        restricted_folders: restricted,
    };
    adapter().plan_enable(policy, &request, hook)
}

fn plan(file: &Path) -> Result<Plan, Error> {
    plan_with(&enabled(), &hook(), file, &[])
}

fn settings(sandbox: &Sandbox, text: &str) -> PathBuf {
    let file = sandbox.dir("session").join("settings.json");
    fs::write(&file, text).unwrap();
    file
}

fn names(file: &Path) -> Vec<String> {
    let entries = fs::read_dir(file.parent().unwrap()).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn assert_untouched(file: &Path, text: &str) {
    assert_eq!(fs::read_to_string(file).unwrap(), text);
    assert_eq!(names(file), ["settings.json"], "no copy was made");
}

fn enable(file: &Path) -> Receipt {
    let applied = adapter().apply(&plan(file).unwrap(), DAY, |_| Decision::Allowed);
    applied.unwrap().unwrap()
}

#[test]
fn the_dry_run_shows_the_entries_and_writes_nothing() {
    let sandbox = Sandbox::new("compaction-plan");
    let file = settings(&sandbox, MINE);

    let plan = plan(&file).unwrap();

    assert_eq!(plan.change(), Change::Enable);
    assert!(plan.reformats());
    let handler = |rule: &str| {
        json!({
            "type": "command",
            "if": rule,
            "command": PROGRAM,
            "args": ["--hook"],
        })
    };
    let group = json!({
        "matcher": "Bash",
        "hooks": [
            handler("Bash(git *)"),
            handler("Bash(ls *)"),
        ],
    });
    assert_eq!(
        serde_json::from_str::<Value>(plan.added()).unwrap(),
        json!({ "env": { "COMPACT_TELEMETRY": "0" }, "hooks": { "PreToolUse": [group] } })
    );
    assert!(!format!("{plan:?}").contains("KEEP"));
    assert_untouched(&file, MINE);
}

#[test]
fn enabling_copies_the_file_first_and_keeps_the_other_settings() {
    let sandbox = Sandbox::new("compaction-enable");
    let file = settings(&sandbox, MINE);
    let plan = plan(&file).unwrap();
    let copy = file.with_file_name("settings.json.antes-2026-12-24");
    let mut steps = Vec::new();

    let receipt = adapter()
        .apply(&plan, DAY, |step| {
            assert_untouched(&file, MINE);
            steps.push(match step {
                Step::Write { into } => ("write", into.to_owned()),
                Step::Backup { into, .. } => ("backup", into.to_owned()),
            });
            Decision::Allowed
        })
        .unwrap()
        .unwrap();

    assert_eq!(steps, [("write", file.clone()), ("backup", copy.clone())]);
    assert_eq!(receipt.backup, copy);
    assert_eq!(fs::read_to_string(&copy).unwrap(), MINE);
    let now: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(now["model"], "x");
    assert_eq!(now["env"], json!({ "KEEP": "1", "COMPACT_TELEMETRY": "0" }));
    assert_eq!(now["hooks"]["PreToolUse"][0]["matcher"], "Edit|Write");
    assert_eq!(now["hooks"]["PreToolUse"][1]["matcher"], "Bash");
}

#[test]
fn without_confirmation_nothing_is_written() {
    let sandbox = Sandbox::new("compaction-denied");
    let file = settings(&sandbox, MINE);
    let plan = plan(&file).unwrap();
    for answer in [Decision::RequiresApproval, Decision::Denied] {
        for refused_step in [0, 1] {
            let mut step = 0;
            let result = adapter().apply(&plan, DAY, |_| {
                step += 1;
                if step > refused_step {
                    answer
                } else {
                    Decision::Allowed
                }
            });
            assert!(matches!(result, Err(Error::File(FileError::NotAuthorized))));
            assert_untouched(&file, MINE);
        }
    }
}

#[test]
fn undo_brings_the_previous_bytes_back_from_a_stored_receipt() {
    let sandbox = Sandbox::new("compaction-undo");
    let file = settings(&sandbox, MINE);
    let stored = serde_json::to_string(&enable(&file)).unwrap();
    let on = fs::read_to_string(&file).unwrap();

    let receipt: Receipt = serde_json::from_str(&stored).unwrap();
    let plan = adapter().plan_undo(&receipt).unwrap();
    assert_eq!(plan.change(), Change::Undo);
    assert_eq!(fs::read_to_string(&file).unwrap(), on, "still a dry run");
    let undone = adapter()
        .apply(&plan, DAY, |_| Decision::Allowed)
        .unwrap()
        .unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), MINE);
    assert_eq!(fs::read_to_string(undone.backup).unwrap(), on);
}

#[test]
fn undoing_an_undo_does_not_turn_the_setting_back_on() {
    let sandbox = Sandbox::new("compaction-redo");
    let file = settings(&sandbox, MINE);
    let undo = adapter().plan_undo(&enable(&file)).unwrap();
    let undone = adapter().apply(&undo, DAY, |_| Decision::Allowed);
    let stored = serde_json::to_string(&undone.unwrap().unwrap()).unwrap();

    let result = adapter().plan_undo(&serde_json::from_str(&stored).unwrap());

    assert!(matches!(result, Err(Error::UndoReceipt)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), MINE);
}

#[test]
fn undo_refuses_a_file_edited_since_and_a_copy_that_is_not_the_recorded_one() {
    let sandbox = Sandbox::new("compaction-undo-refused");
    let file = settings(&sandbox, MINE);
    let receipt = enable(&file);
    let on = fs::read_to_string(&file).unwrap();

    fs::write(&file, "{\"edited\": true}").unwrap();
    assert!(matches!(
        adapter().plan_undo(&receipt),
        Err(Error::File(FileError::Changed))
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "{\"edited\": true}");

    fs::write(&file, &on).unwrap();
    let mut elsewhere = receipt.clone();
    elsewhere.backup = sandbox.file("other/settings.json.antes-2026-12-24", MINE);
    assert!(matches!(
        adapter().plan_undo(&elsewhere),
        Err(Error::BadBackup)
    ));
    fs::write(&receipt.backup, "{}").unwrap();
    assert!(matches!(
        adapter().plan_undo(&receipt),
        Err(Error::BadBackup)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), on);
}

#[test]
fn an_entry_set_by_something_else_is_refused() {
    let sandbox = Sandbox::new("compaction-foreign");
    let group =
        |matcher: &str| format!("{{\"hooks\": {{\"PreToolUse\": [{{{matcher}\"hooks\": []}}]}}}}");
    let hooks = "hooks.PreToolUse";
    for (text, key) in [
        (group("\"matcher\": \"Bash\", "), hooks),
        (group("\"matcher\": \"Edit| Bash\", "), hooks),
        (group("\"matcher\": \"Ba.*\", "), hooks),
        (group("\"matcher\": \"*\", "), hooks),
        (group("\"matcher\": \"\", "), hooks),
        (group(""), hooks),
        (
            "{\"env\": {\"COMPACT_TELEMETRY\": \"1\"}}".to_owned(),
            "env.COMPACT_TELEMETRY",
        ),
    ] {
        let file = settings(&sandbox, &text);
        match plan(&file) {
            Err(Error::Foreign(found)) => assert_eq!(found, key, "{text}"),
            other => panic!("{text}: {other:?}"),
        }
        assert_untouched(&file, &text);
    }
}

#[test]
fn enabling_twice_changes_nothing() {
    let sandbox = Sandbox::new("compaction-twice");
    let file = settings(&sandbox, "{}");
    enable(&file);
    let on = fs::read_to_string(&file).unwrap();

    let again = plan(&file).unwrap();
    assert_eq!((again.change(), again.added()), (Change::Unchanged, ""));
    let applied = adapter().apply(&again, DAY, |_| panic!("nothing to confirm"));
    assert_eq!(applied.unwrap(), None);
    assert_eq!(fs::read_to_string(&file).unwrap(), on);
    assert_eq!(names(&file).len(), 2, "one copy");
}

#[test]
fn a_file_changed_after_the_dry_run_is_not_written() {
    let sandbox = Sandbox::new("compaction-changed");
    let file = settings(&sandbox, MINE);
    let plan = plan(&file).unwrap();
    fs::write(&file, "{}").unwrap();
    let result = adapter().apply(&plan, DAY, |_| panic!("not asked"));
    assert!(matches!(result, Err(Error::File(FileError::Changed))));
    assert_untouched(&file, "{}");
}

fn limited(bytes: usize) -> AgentSettings {
    let limits = Settings::from_toml_str(&format!("max_file_bytes = {bytes}")).unwrap();
    AgentSettings::new(limits, Vec::new()).unwrap()
}

#[test]
fn a_file_that_would_grow_over_the_limit_is_refused_in_the_dry_run() {
    let sandbox = Sandbox::new("compaction-grows");
    // Within the limit as read, over it once each item is on a line of its own.
    let text = format!("{{\"list\":[{}1]}}", "1,".repeat(300_000));
    assert!((text.len() as u64) < Settings::defaults().max_file_bytes);
    let file = settings(&sandbox, &text);

    let result = plan(&file);

    assert!(
        matches!(result, Err(Error::File(FileError::TooLarge))),
        "{result:?}"
    );
    assert_untouched(&file, &text);
}

#[test]
fn a_plan_larger_than_the_limit_of_apply_writes_nothing() {
    let sandbox = Sandbox::new("compaction-apply-limit");
    let file = settings(&sandbox, MINE);
    let plan = plan(&file).unwrap();

    let result = limited(MINE.len()).apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));

    assert!(
        matches!(result, Err(Error::File(FileError::TooLarge))),
        "{result:?}"
    );
    assert_untouched(&file, MINE);
}

#[test]
fn a_file_enabled_right_at_the_limit_can_be_undone() {
    let sandbox = Sandbox::new("compaction-at-limit");
    let file = settings(&sandbox, MINE);
    enable(&file);
    let written = fs::read(&file).unwrap().len();
    fs::write(&file, MINE).unwrap();
    let request = SettingRequest {
        role: Role::Executor,
        settings_file: file.to_str().unwrap(),
        work_folders: &["/srv/open"],
        restricted_folders: &[],
    };
    let plan_at = |bytes| limited(bytes).plan_enable(&enabled(), &request, &hook());

    assert!(matches!(
        plan_at(written - 1),
        Err(Error::File(FileError::TooLarge))
    ));
    let exact = limited(written);
    let plan = plan_at(written).unwrap();
    let receipt = exact.apply(&plan, DAY, |_| Decision::Allowed);
    let undo = exact.plan_undo(&receipt.unwrap().unwrap()).unwrap();
    exact.apply(&undo, DAY, |_| Decision::Allowed).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), MINE);
}

#[test]
fn it_is_off_by_default() {
    let sandbox = Sandbox::new("compaction-default");
    let file = settings(&sandbox, MINE);
    let shipped = OutputCompactionPolicy::from_toml(DEFAULT_POLICY).unwrap();
    assert!(matches!(
        plan_with(&shipped, &hook(), &file, &[]),
        Err(Error::Refused(Refusal::RoleDisabled))
    ));
    assert_untouched(&file, MINE);
}

#[test]
fn restricted_folders_are_refused() {
    let sandbox = Sandbox::new("compaction-restricted");
    let file = settings(&sandbox, MINE);
    let own = file.parent().unwrap().to_str().unwrap().to_owned();
    for restricted in ["/srv/open/secret".to_owned(), "/srv".to_owned(), own] {
        assert!(matches!(
            plan_with(&enabled(), &hook(), &file, &[restricted]),
            Err(Error::Refused(Refusal::RestrictedFolder))
        ));
    }
    assert_untouched(&file, MINE);
}

#[test]
fn the_folders_where_a_tool_keeps_its_login_are_refused() {
    let sandbox = Sandbox::new("compaction-tool-folder");
    for name in [".claude", ".Codex", ".gemini/sub"] {
        let file = sandbox.file(&format!("{name}/settings.json"), MINE);
        assert!(matches!(plan(&file), Err(Error::ToolFolder)), "{name}");
    }
    let file = settings(&sandbox, MINE);
    let account = AbsPath::parse(file.parent().unwrap().to_str().unwrap()).unwrap();
    let adapter = AgentSettings::new(Settings::defaults(), vec![account]).unwrap();
    let request = SettingRequest {
        role: Role::Executor,
        settings_file: file.to_str().unwrap(),
        work_folders: &["/srv/open"],
        restricted_folders: &[],
    };
    assert!(matches!(
        adapter.plan_enable(&enabled(), &request, &hook()),
        Err(Error::ToolFolder)
    ));
    assert_untouched(&file, MINE);
}

#[test]
fn an_account_folder_is_refused_in_any_letter_case() {
    let sandbox = Sandbox::new("compaction-account-case");
    let file = sandbox.file("cont\u{e9}/settings.json", MINE);
    let folder = file.parent().unwrap().to_str().unwrap();
    for name in ["cont\u{e9}", "CONT\u{e9}", "CONT\u{c9}"] {
        let account = AbsPath::parse(&folder.replace("cont\u{e9}", name)).unwrap();
        let adapter = AgentSettings::new(Settings::defaults(), vec![account]).unwrap();
        let request = SettingRequest {
            role: Role::Executor,
            settings_file: file.to_str().unwrap(),
            work_folders: &["/srv/open"],
            restricted_folders: &[],
        };
        let result = adapter.plan_enable(&enabled(), &request, &hook());
        assert!(
            matches!(result, Err(Error::ToolFolder)),
            "{name}: {result:?}"
        );
    }
    assert_untouched(&file, MINE);
}

#[test]
fn login_files_and_the_folders_of_other_tools_are_refused() {
    let sandbox = Sandbox::new("compaction-login-files");
    for name in [
        "p/.credentials.json",
        "p/auth.json",
        "p/OAuth_Creds.JSON",
        ".claude.json",
    ] {
        let file = sandbox.file(name, "{}");
        let result = plan(&file);
        assert!(
            matches!(result, Err(Error::LoginFile)),
            "{name}: {result:?}"
        );
    }
    for name in [
        ".copilot/config.json",
        ".qwen/settings.json",
        ".codex-work/settings.json",
    ] {
        let file = sandbox.file(name, "{}");
        let result = plan(&file);
        assert!(
            matches!(result, Err(Error::ToolFolder)),
            "{name}: {result:?}"
        );
    }
}

#[test]
fn the_telemetry_has_to_be_turned_off_unless_the_policy_allows_it() {
    let sandbox = Sandbox::new("compaction-telemetry");
    let file = settings(&sandbox, "{}");
    let mut silent = hook();
    silent.telemetry_off.clear();
    assert!(matches!(
        plan_with(&enabled(), &silent, &file, &[]),
        Err(Error::TelemetryNotOff)
    ));
    let allowed = policy("proxy_telemetry = false", "proxy_telemetry = true");
    let plan = plan_with(&allowed, &silent, &file, &[]).unwrap();
    assert!(!plan.added().contains("env"));
}

#[test]
fn files_and_programs_that_cannot_be_checked_are_refused() {
    let sandbox = Sandbox::new("compaction-shape");
    for text in [
        "",
        "[]",
        "{\"hooks\": []}",
        "{\"env\": 1}",
        "{\"hooks\": {\"PreToolUse\": {}}}",
        "{\"hooks\": {\"PreToolUse\": [1]}}",
        "{\"hooks\": {\"PreToolUse\": [{\"matcher\": 1}]}}",
    ] {
        let file = settings(&sandbox, text);
        assert!(matches!(plan(&file), Err(Error::NotSettings)), "{text}");
    }
    let file = settings(&sandbox, "{}");
    let mut relative = hook();
    relative.program = "compact".to_owned();
    assert!(matches!(
        plan_with(&enabled(), &relative, &file, &[]),
        Err(Error::BadProgram)
    ));
    assert!(matches!(
        plan(&file.with_file_name("absent.json")),
        Err(Error::File(_))
    ));
    assert_untouched(&file, "{}");
}

#[test]
fn an_unchanged_plan_is_refused_once_the_file_has_changed() {
    let sandbox = Sandbox::new("compaction-stale-unchanged");
    let file = settings(&sandbox, "{}");
    enable(&file);
    let again = plan(&file).unwrap();
    assert_eq!(again.change(), Change::Unchanged);
    fs::write(&file, "{}").unwrap();

    let result = adapter().apply(&again, DAY, |_| panic!("nothing to confirm"));

    assert!(
        matches!(result, Err(Error::File(FileError::Changed))),
        "{result:?}"
    );
}

#[test]
fn variable_names_follow_the_case_rule_of_the_system() {
    let sandbox = Sandbox::new("compaction-env-case");
    let file = settings(&sandbox, "{\"env\": {\"Compact_Telemetry\": \"1\"}}");
    let result = plan(&file);
    if cfg!(windows) {
        assert!(
            matches!(&result, Err(Error::Foreign(key)) if key == "env.COMPACT_TELEMETRY"),
            "{result:?}"
        );
    } else {
        assert_eq!(result.unwrap().change(), Change::Enable);
    }

    let file = settings(&sandbox, "{\"env\": {\"Compact_Telemetry\": \"0\"}}");
    let added = plan(&file).unwrap().added().to_owned();
    assert_eq!(
        added.contains("COMPACT_TELEMETRY"),
        !cfg!(windows),
        "{added}"
    );

    let file = settings(&sandbox, "{}");
    let mut twice = hook();
    twice
        .telemetry_off
        .insert("Compact_Telemetry".to_owned(), "1".to_owned());
    let result = plan_with(&enabled(), &twice, &file, &[]);
    if cfg!(windows) {
        assert!(matches!(result, Err(Error::Foreign(_))), "{result:?}");
    } else {
        assert_eq!(result.unwrap().change(), Change::Enable);
    }
}

#[test]
fn a_file_whose_copy_path_would_be_too_long_to_undo_is_refused() {
    let sandbox = Sandbox::new("compaction-long-path");
    let mut folder = sandbox.dir("session");
    // The file fits in the 4096 characters of a path, the path of its copy does not.
    let target = 4090 - "/settings.json".len();
    loop {
        let left = target - folder.to_str().unwrap().len();
        if left == 0 {
            break;
        }
        // One character goes to the separator; no name is left without one.
        let name = if left > 202 { 200 } else { left - 1 };
        folder.push("a".repeat(name));
    }
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.json");
    assert_eq!(file.to_str().unwrap().len(), 4090);
    fs::write(&file, "{}").unwrap();

    let result = plan(&file);

    assert!(
        matches!(result, Err(Error::File(FileError::BadPath))),
        "{result:?}"
    );
    assert_untouched(&file, "{}");
}

#[test]
fn a_program_in_the_path_style_of_another_system_is_refused() {
    let sandbox = Sandbox::new("compaction-program-style");
    let file = settings(&sandbox, "{}");
    let mut other = hook();
    other.program = if cfg!(windows) {
        "/opt/filter/compact".to_owned()
    } else {
        "C:/opt/filter/compact".to_owned()
    };

    let result = plan_with(&enabled(), &other, &file, &[]);

    assert!(matches!(result, Err(Error::BadProgram)), "{result:?}");
    assert_untouched(&file, "{}");
}

#[test]
fn a_file_that_turns_all_hooks_off_is_refused() {
    let sandbox = Sandbox::new("compaction-hooks-off");
    let off = "{\"disableAllHooks\": true}";
    let file = settings(&sandbox, off);
    let result = plan(&file);
    assert!(
        matches!(&result, Err(Error::Foreign(key)) if key == "disableAllHooks"),
        "{result:?}"
    );
    assert_untouched(&file, off);

    let file = settings(&sandbox, "{\"disableAllHooks\": \"yes\"}");
    assert!(matches!(plan(&file), Err(Error::NotSettings)));

    let file = settings(&sandbox, "{\"disableAllHooks\": false}");
    assert_eq!(plan(&file).unwrap().change(), Change::Enable);
}

#[test]
fn the_filter_lets_every_command_the_core_accepts_reach_the_hook() {
    let sandbox = Sandbox::new("compaction-filter");
    let file = settings(&sandbox, "{}");
    let added: Value = serde_json::from_str(plan(&file).unwrap().added()).unwrap();
    let handlers = added["hooks"]["PreToolUse"][0]["hooks"].as_array().unwrap();
    let prefixes: Vec<&str> = handlers
        .iter()
        .map(|handler| {
            let rule = handler["if"].as_str().unwrap();
            rule.strip_prefix("Bash(")
                .and_then(|rule| rule.strip_suffix(" *)"))
                .unwrap()
        })
        .collect();

    for command in [
        "git status",
        "git -C sub status",
        "git --no-pager log main..topic",
        "git -C sub --no-pager log",
        "ls -la",
    ] {
        let decided = enabled().decide(&Request {
            role: Role::Executor,
            command,
            cwd: "/srv/open",
            work_folders: &[],
            restricted_folders: &[],
        });
        assert_eq!(decided, Ok(()), "{command}");
        let seen = prefixes
            .iter()
            .any(|prefix| command.starts_with(&format!("{prefix} ")));
        assert!(seen, "{command} not in {prefixes:?}");
    }
}

#[test]
fn a_group_with_one_filter_per_command_is_replaced_and_can_be_restored() {
    let sandbox = Sandbox::new("compaction-earlier-group");
    let handlers: Vec<Value> = ["git status", "git log", "ls"]
        .iter()
        .map(|command| {
            json!({
                "type": "command",
                "if": format!("Bash({command} *)"),
                "command": PROGRAM,
                "args": ["--hook"],
            })
        })
        .collect();
    let earlier = json!({
        "env": {"COMPACT_TELEMETRY": "0"},
        "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": handlers}]},
    })
    .to_string();
    let file = settings(&sandbox, &earlier);

    let again = plan(&file).unwrap();
    assert_eq!(again.change(), Change::Enable);
    assert!(again.removed().contains("Bash(git status *)"));
    let receipt = adapter()
        .apply(&again, DAY, |_| Decision::Allowed)
        .unwrap()
        .unwrap();

    let written: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let groups = written["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{written}");
    assert_eq!(groups[0]["hooks"][0]["if"], "Bash(git *)");
    assert_eq!(plan(&file).unwrap().change(), Change::Unchanged);

    let undo = adapter().plan_undo(&receipt).unwrap();
    adapter().apply(&undo, DAY, |_| Decision::Allowed).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), earlier);

    let mut other = hook();
    other.args = vec!["--other".to_owned()];
    let result = plan_with(&enabled(), &other, &file, &[]);
    assert!(matches!(result, Err(Error::Foreign(_))), "{result:?}");
}

fn command_group(commands: &[&str]) -> Value {
    let handlers: Vec<Value> = commands
        .iter()
        .map(|command| {
            json!({
                "type": "command",
                "if": format!("Bash({command} *)"),
                "command": PROGRAM,
                "args": ["--hook"],
            })
        })
        .collect();
    json!({"matcher": "Bash", "hooks": handlers})
}

fn with_groups(groups: &[Value]) -> String {
    json!({"env": {"COMPACT_TELEMETRY": "0"}, "hooks": {"PreToolUse": groups}}).to_string()
}

#[test]
fn a_plan_that_only_removes_a_group_adds_nothing() {
    let sandbox = Sandbox::new("compaction-removal-only");
    let file = settings(&sandbox, &with_groups(&[]));
    let first = plan(&file).unwrap();
    adapter().apply(&first, DAY, |_| Decision::Allowed).unwrap();
    let written: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let current = written["hooks"]["PreToolUse"][0].clone();
    let earlier = command_group(&["git status", "git log", "ls"]);
    fs::write(&file, with_groups(&[earlier, current])).unwrap();

    let again = plan(&file).unwrap();

    assert_eq!(again.change(), Change::Enable);
    assert_eq!(again.added(), "");
    assert!(again.removed().contains("Bash(git status *)"));
}

#[test]
fn a_group_written_for_another_command_list_is_replaced() {
    let sandbox = Sandbox::new("compaction-other-list");
    let file = settings(&sandbox, &with_groups(&[command_group(&["cargo test"])]));

    let again = plan(&file).unwrap();

    assert_eq!(again.change(), Change::Enable);
    assert!(again.removed().contains("Bash(cargo test *)"));
}

#[test]
fn a_group_with_anything_the_product_does_not_write_is_refused() {
    let sandbox = Sandbox::new("compaction-edited-group");
    let mut timed = command_group(&["ls"]);
    timed["hooks"][0]["timeout"] = json!(5);
    let mut unfiltered = command_group(&["ls"]);
    unfiltered["hooks"][0].as_object_mut().unwrap().remove("if");
    for group in [timed, unfiltered, command_group(&[])] {
        let text = with_groups(&[group]);
        let file = settings(&sandbox, &text);
        let result = plan(&file);
        assert!(
            matches!(result, Err(Error::Foreign(_))),
            "{text}: {result:?}"
        );
    }
}
