use ads_adapter_codex::{
    CodexConfig, ConfigError, LaunchError, Probe, open_params, open_with_role,
};
use ads_contracts::CommandSessionOpenV1Params;
use ads_core::tool_launch::HostRules;
use serde_json::json;

const PROGRAM: &str = r"C:\Tools\codex\codex.exe";

struct Files;

impl Probe for Files {
    fn is_file(&self, path: &str) -> bool {
        path == PROGRAM
    }

    fn is_dir(&self, _: &str) -> bool {
        true
    }
}

fn build_config(keys: &str) -> Result<CodexConfig, ConfigError> {
    CodexConfig::from_toml_str(
        &format!(
            "[workdirs]\nscratch = 'C:\\work'\n[tools.codex]\nprogram = '{PROGRAM}'\n{keys}\n"
        ),
        HostRules::WINDOWS,
    )
}

fn request() -> CommandSessionOpenV1Params {
    serde_json::from_value(json!({
        "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
        "session_id": "s1", "harness": "codex", "workdir_alias": "scratch",
        "cols": 80, "rows": 24,
    }))
    .unwrap()
}

fn args(config: &CodexConfig) -> Result<Vec<String>, LaunchError> {
    open_with_role(config, &request(), Vec::<(String, String)>::new(), &Files)
        .map(|params| params.args.into_iter().map(String::from).collect())
}

#[test]
fn unroled_launch_is_unchanged() {
    let config = build_config("args = ['--verbose']").unwrap();
    let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files).unwrap();
    let role_aware = args(&config).unwrap();
    assert_eq!(role_aware, ["--verbose"]);
    assert_eq!(
        role_aware,
        plain.args.into_iter().map(String::from).collect::<Vec<_>>()
    );
}

#[test]
fn audit_launch_is_read_only_and_refuses_bypass_flags() {
    let config = build_config("role = 'audit'\nargs = ['--verbose']").unwrap();
    assert_eq!(
        args(&config).unwrap(),
        ["--sandbox", "read-only", "--verbose"]
    );

    for arg in [
        "--sandbox=workspace-write",
        "--sandbox",
        "-sworkspace-write",
        "--yolo",
        "--full-auto",
        "--ask-for-approval=never",
    ] {
        let config = build_config(&format!("role = 'audit'\nargs = ['{arg}']")).unwrap();
        assert_eq!(args(&config), Err(LaunchError::RoleHookBypassed), "{arg}");
    }
}

#[test]
fn roles_without_an_enforceable_limit_are_refused() {
    for role in ["worker", "coordinator", "one_off"] {
        let config = build_config(&format!("role = '{role}'\nargs = ['--verbose']")).unwrap();
        assert_eq!(args(&config), Err(LaunchError::RoleHookMissing), "{role}");
        let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files);
        assert_eq!(plain, Err(LaunchError::RoleHookMissing), "{role}");
    }
}

#[test]
fn the_plain_launch_keeps_the_audit_limit() {
    let config = build_config("role = 'audit'").unwrap();
    let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files).unwrap();
    let plain: Vec<_> = plain.args.into_iter().map(String::from).collect();
    assert_eq!(plain, ["--sandbox", "read-only"]);
}

#[test]
fn publish_elevation_fails_closed() {
    let config = build_config("role = 'worker'\ncan_publish = true").unwrap();
    assert_eq!(args(&config), Err(LaunchError::RolePublishUnsupported));

    assert_eq!(
        build_config("can_publish = true").err(),
        Some(ConfigError::PublishWithoutRole)
    );
}

#[test]
fn open_params_cannot_skip_the_role() {
    let plain = |keys: &str| {
        let config = build_config(keys).unwrap();
        open_params(&config, &request(), Vec::<(String, String)>::new(), &Files)
    };
    let audit: Vec<String> = plain("role = 'audit'")
        .unwrap()
        .args
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(audit, ["--sandbox", "read-only"]);
    assert_eq!(
        plain("role = 'worker'\ncan_publish = true"),
        Err(LaunchError::RolePublishUnsupported)
    );
}
