use ads_adapter_copilot::{
    ConfigError, CopilotConfig, HARNESS_ID, LaunchError, Probe, open_params, open_with_role,
};
use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
};
use ads_core::tool_launch::HostRules;

const PROGRAM: &str = "/opt/copilot";
const NO_MCP: &str = "--disable-builtin-mcps";
const NO_COMPUTER_USE: &str = "--disable-mcp-server=computer-use";
const WORKER_DENY: &str = "--deny-tool=shell(git push), shell(gh:*)";
const AUDIT_DENY: &str = "--deny-tool=shell, write";

struct Files;

impl Probe for Files {
    fn is_file(&self, path: &str) -> bool {
        path.starts_with(PROGRAM)
    }

    fn is_dir(&self, _: &str) -> bool {
        true
    }
}

fn config_for(program: &str, keys: &str) -> Result<CopilotConfig, ConfigError> {
    CopilotConfig::from_toml_str(
        &format!("[workdirs]\nscratch = '/work'\n[tools.copilot]\nprogram = '{program}'\n{keys}\n"),
        HostRules::POSIX,
    )
}

fn build_config(keys: &str) -> CopilotConfig {
    config_for(PROGRAM, keys).unwrap()
}

fn request() -> CommandSessionOpenV1Params {
    serde_json::from_value(serde_json::json!({
        "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
        "session_id": "s1", "harness": HARNESS_ID, "workdir_alias": "scratch",
        "cols": 80, "rows": 24,
    }))
    .unwrap()
}

fn open(config: &CopilotConfig) -> Result<OpenParams, LaunchError> {
    open_with_role(config, &request(), Vec::<(String, String)>::new(), &Files)
}

fn args(config: &CopilotConfig) -> Result<Vec<String>, LaunchError> {
    open(config).map(|params| params.args.into_iter().map(String::from).collect())
}

#[test]
fn unroled_launch_is_unchanged() {
    let config = build_config("args = ['--no-color']");
    let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files).unwrap();
    assert_eq!(open(&config).unwrap(), plain);
}

#[test]
fn worker_cannot_push_or_use_the_built_in_servers() {
    let config = build_config("role = 'worker'\nargs = ['--allow-all']");
    assert_eq!(
        args(&config).unwrap(),
        [WORKER_DENY, NO_MCP, NO_COMPUTER_USE, "--allow-all"]
    );
}

#[test]
fn audit_cannot_run_commands_or_write() {
    let config = build_config("role = 'audit'\nargs = ['--no-color']");
    assert_eq!(
        args(&config).unwrap(),
        [AUDIT_DENY, NO_MCP, NO_COMPUTER_USE, "--no-color"]
    );
}

#[test]
fn roles_without_an_enforceable_limit_are_refused() {
    for role in ["coordinator", "one_off"] {
        let config = build_config(&format!("role = '{role}'\nargs = ['--no-color']"));
        assert_eq!(open(&config), Err(LaunchError::RoleHookMissing), "{role}");
        let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files);
        assert_eq!(plain, Err(LaunchError::RoleHookMissing), "{role}");
    }
}

#[test]
fn publish_elevation_fails_closed() {
    for role in ["coordinator", "worker", "audit", "one_off"] {
        let config = build_config(&format!("role = '{role}'\ncan_publish = true"));
        assert_eq!(
            open(&config),
            Err(LaunchError::RolePublishUnsupported),
            "{role}"
        );
    }
}

#[test]
fn restricted_roles_refuse_arguments_that_could_undo_the_restriction() {
    for role in ["worker", "audit"] {
        for arg in [
            "--deny-tool=write",
            "--deny-tool",
            "--additional-mcp-config=@servers.json",
            "--plugin-dir=/plugins",
            "--enable-mcp-server=github-mcp-server",
            "--enable-all-github-mcp-tools",
            "--add-github-mcp-tool=create_pull_request",
            "--add-github-mcp-toolset",
            "--config-dir=/alt",
        ] {
            let config = build_config(&format!("role = '{role}'\nargs = ['{arg}']"));
            assert_eq!(
                open(&config),
                Err(LaunchError::RoleHookBypassed),
                "{role} {arg}"
            );
        }
    }
}

#[test]
fn restricted_roles_refuse_batch_programs() {
    for suffix in [".cmd", ".BAT"] {
        let config = config_for(&format!("{PROGRAM}{suffix}"), "role = 'worker'").unwrap();
        assert_eq!(
            open(&config),
            Err(LaunchError::RoleHookBypassed),
            "{suffix}"
        );
    }
}

#[test]
fn publish_tokens_and_permission_variables_do_not_reach_the_tool() {
    let withheld = [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "COPILOT_GITHUB_TOKEN",
        "COPILOT_ALLOW_ALL",
    ];
    let parent = withheld
        .iter()
        .map(|name| (*name, "fixture"))
        .chain([("PATH", "/bin")]);
    let params =
        open_with_role(&build_config("role = 'worker'"), &request(), parent, &Files).unwrap();
    let env = serde_json::to_value(&params.env).unwrap();
    assert_eq!(env["PATH"], "/bin");
    for name in withheld {
        assert!(env.get(name).is_none(), "{name}");
    }
}

#[test]
fn non_interactive_arguments_are_refused() {
    for arg in [
        "-p",
        "-pfix",
        "--prompt=fix",
        "--acp",
        "--server",
        "--headless",
    ] {
        let config = build_config(&format!("args = ['{arg}']"));
        assert_eq!(open(&config), Err(LaunchError::Disabled), "{arg}");
    }
    let config = build_config("args = ['--plan', '--plain-diff']");
    assert!(open(&config).is_ok());
}

#[test]
fn open_params_cannot_skip_the_role() {
    let plain = |config: &CopilotConfig| {
        open_params(config, &request(), Vec::<(String, String)>::new(), &Files)
    };
    let audit = build_config("role = 'audit'");
    assert_eq!(plain(&audit), open(&audit));
    assert_eq!(plain(&audit).unwrap().args.len(), 3);
    let publisher = build_config("role = 'worker'\ncan_publish = true");
    assert_eq!(plain(&publisher), Err(LaunchError::RolePublishUnsupported));
}
