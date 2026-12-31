//! A session opened with a configured role carries the role hook, or is not opened.

use ads_adapter_claude::{
    ClaudeConfig, ConfigError, LaunchError, Probe, open_params, open_with_role,
};
use ads_contracts::CommandSessionOpenV1Params;
use ads_core::tool_launch::HostRules;
use serde_json::{Value, json};

const PROGRAM: &str = r"C:\Tools\claude\claude.exe";
const HOOK: &str = r"C:\Program Files\ads\ads-role-hook.exe";

/// Finds every folder and only the files listed.
struct Files(&'static [&'static str]);

impl Probe for Files {
    fn is_file(&self, path: &str) -> bool {
        self.0.contains(&path)
    }
    fn is_dir(&self, _: &str) -> bool {
        true
    }
}

fn config(program: &str, keys: &str) -> Result<ClaudeConfig, ConfigError> {
    let text = format!(
        "[workdirs]\nscratch = 'C:\\work'\n[tools.claude]\nprogram = '{program}'\n{keys}\n"
    );
    ClaudeConfig::from_toml_str(&text, HostRules::WINDOWS)
}

fn request() -> CommandSessionOpenV1Params {
    serde_json::from_value(json!({
        "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
        "session_id": "s1", "harness": "claude", "workdir_alias": "scratch",
        "cols": 80, "rows": 24,
    }))
    .unwrap()
}

fn open(
    config: &ClaudeConfig,
    files: &'static [&'static str],
    hook: Option<&str>,
) -> Result<Vec<String>, LaunchError> {
    let env = Vec::<(String, String)>::new();
    open_with_role(config, &request(), env, &Files(files), hook)
        .map(|params| params.args.into_iter().map(String::from).collect())
}

fn handler(args: &[String]) -> Value {
    assert_eq!(args[0], "--settings");
    let settings: Value = serde_json::from_str(&args[1]).unwrap();
    // A lower settings level that turns hooks off must not win.
    assert_eq!(settings["disableAllHooks"], false);
    let entries = &settings["hooks"]["PreToolUse"];
    assert_eq!(
        entries[0]["matcher"],
        "Bash|PowerShell|Monitor|Edit|Write|NotebookEdit"
    );
    entries[0]["hooks"][0].clone()
}

#[test]
fn a_role_registers_the_hook_before_the_configured_arguments() {
    for (keys, role, can_publish) in [
        ("role = 'coordinator'", "coordinator", "false"),
        ("role = 'worker'", "worker", "false"),
        ("role = 'worker'\ncan_publish = true", "worker", "true"),
        ("role = 'audit'", "audit", "false"),
        ("role = 'one_off'", "one_off", "false"),
    ] {
        let config = config(PROGRAM, &format!("args = ['--verbose']\n{keys}")).unwrap();
        let args = open(&config, &[PROGRAM, HOOK], Some(HOOK)).unwrap();
        assert_eq!(args[2..], ["--verbose"]);
        assert_eq!(
            handler(&args),
            json!({
                "type": "command",
                "command": HOOK,
                "args": ["--role", role, "--can-publish", can_publish],
                "onFailure": "block",
            })
        );
    }
}

#[test]
fn a_role_without_its_hook_opens_no_session() {
    let config = config(PROGRAM, "role = 'audit'").unwrap();
    let missing = Err(LaunchError::RoleHookMissing);
    assert_eq!(open(&config, &[PROGRAM, HOOK], None), missing);
    assert_eq!(open(&config, &[PROGRAM], Some(HOOK)), missing);
    let env = Vec::<(String, String)>::new();
    let plain = open_params(&config, &request(), env, &Files(&[PROGRAM, HOOK]));
    assert_eq!(plain.err(), Some(LaunchError::RoleHookMissing));
}

#[test]
fn a_launch_that_could_drop_the_hook_opens_no_session() {
    for arg in ["--settings", "--settings={}", "--bare", "--safe-mode"] {
        let with_role = config(PROGRAM, &format!("args = ['{arg}']\nrole = 'worker'")).unwrap();
        assert_eq!(
            open(&with_role, &[PROGRAM, HOOK], Some(HOOK)),
            Err(LaunchError::RoleHookBypassed),
            "{arg}"
        );
        let without = config(PROGRAM, &format!("args = ['{arg}']")).unwrap();
        assert_eq!(open(&without, &[PROGRAM, HOOK], Some(HOOK)).unwrap(), [arg]);
    }
    // A batch file would have its arguments read again by the command interpreter.
    const SHIM: &str = r"C:\Tools\claude\claude.CMD";
    let shim = config(SHIM, "role = 'worker'").unwrap();
    assert_eq!(
        open(&shim, &[SHIM, HOOK], Some(HOOK)),
        Err(LaunchError::RoleHookBypassed)
    );
}

#[test]
fn an_invalid_role_refuses_the_configuration() {
    for keys in [
        "role = 'boss'",
        "role = ''",
        "role = 'worker'\ncan_publish = 'yes'",
    ] {
        assert!(
            matches!(config(PROGRAM, keys), Err(ConfigError::Toml { .. })),
            "{keys}"
        );
    }
    assert_eq!(
        config(PROGRAM, "can_publish = true").err(),
        Some(ConfigError::PublishWithoutRole)
    );
}
