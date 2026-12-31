use ads_adapter_qwen::{
    ConfigError, HARNESS_ID, LaunchError, Probe, QwenConfig, open_params, open_with_role,
};
use ads_contracts::CommandSessionOpenV1Params;
use ads_contracts::ContractPtyHostRequestV1SessionOpenParams as OpenParams;
use ads_core::tool_launch::HostRules;

const PROGRAM: &str = "/opt/qwen";
const RESTRICTIONS: [&str; 21] = [
    "--exclude-tools",
    "edit",
    "run_shell_command",
    "Delete",
    "exec",
    "autofix_pr",
    "enter_worktree",
    "exit_worktree",
    "save_memory",
    "manage_memory",
    "cron_create",
    "cron_delete",
    "loop_wakeup",
    "image_gen",
    "video_gen",
    "artifact",
    "create_sub_session",
    "--input-file=",
    "--json-file=",
    "--approval-mode",
    "plan",
];

struct Files;

impl Probe for Files {
    fn is_file(&self, path: &str) -> bool {
        path.starts_with(PROGRAM)
    }

    fn is_dir(&self, _: &str) -> bool {
        true
    }
}

fn build(program: &str, keys: &str) -> Result<QwenConfig, ConfigError> {
    QwenConfig::from_toml_str(
        &format!("[workdirs]\nscratch = '/work'\n[tools.qwen]\nprogram = '{program}'\n{keys}\n"),
        HostRules::POSIX,
    )
}

fn config(keys: &str) -> QwenConfig {
    build(PROGRAM, keys).unwrap()
}

fn request() -> CommandSessionOpenV1Params {
    serde_json::from_value(serde_json::json!({
        "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
        "session_id": "s1", "harness": HARNESS_ID, "workdir_alias": "scratch",
        "cols": 80, "rows": 24,
    }))
    .unwrap()
}

fn open(config: &QwenConfig) -> Result<OpenParams, LaunchError> {
    let parent = [("GH_TOKEN", "sentinel"), ("GITHUB_TOKEN", "sentinel")];
    open_with_role(config, &request(), parent, &Files)
}

fn args(params: OpenParams) -> Vec<String> {
    params.args.into_iter().map(String::from).collect()
}

#[test]
fn unroled_launch_is_unchanged() {
    let config = config("args = ['--yolo']");
    let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files).unwrap();
    assert_eq!(open(&config).unwrap(), plain);
}

#[test]
fn roles_that_edit_keep_their_arguments_and_get_no_publish_token() {
    for role in ["coordinator", "worker", "one_off"] {
        let params = open(&config(&format!("role = '{role}'\nargs = ['--yolo']"))).unwrap();
        assert!(
            !params.env.keys().any(|name| name.starts_with("GH")),
            "{role}"
        );
        assert!(
            !params.env.keys().any(|name| name.starts_with("GITHUB")),
            "{role}"
        );
        assert_eq!(args(params), ["--yolo"], "{role}");
    }
}

#[test]
fn publish_elevation_fails_closed() {
    let config = config("role = 'worker'\ncan_publish = true");
    assert_eq!(open(&config), Err(LaunchError::RolePublishUnsupported));
}

#[test]
fn audit_starts_in_plan_mode_with_writing_tools_denied() {
    let params = open(&config("role = 'audit'\nargs = ['--model', 'name', '-d']")).unwrap();
    assert!(!params.env.contains_key("GH_TOKEN"));
    let mut expected = RESTRICTIONS.to_vec();
    expected.extend(["--model", "name", "-d"]);
    assert_eq!(args(params), expected);
}

#[test]
fn audit_denies_scheduling_generation_and_publishing_tools() {
    let args = args(open(&config("role = 'audit'")).unwrap());
    let denied: Vec<_> = args
        .iter()
        .skip_while(|arg| *arg != "--exclude-tools")
        .skip(1)
        .take_while(|arg| !arg.starts_with("--"))
        .map(String::as_str)
        .collect();
    for tool in [
        "loop_wakeup",
        "image_gen",
        "video_gen",
        "artifact",
        "create_sub_session",
    ] {
        assert!(denied.contains(&tool), "{tool}");
    }
}

/// The tool reads `dualOutput.inputFile` and `dualOutput.jsonFile` from its settings only when the
/// option is absent, so an empty value turns each one off.
#[test]
fn audit_overrides_the_persisted_event_files() {
    let audit = args(open(&config("role = 'audit'")).unwrap());
    let worker = args(open(&config("role = 'worker'")).unwrap());
    for option in ["--input-file=", "--json-file="] {
        let count = |args: &[String]| args.iter().filter(|arg| *arg == option).count();
        assert_eq!((count(&audit), count(&worker)), (1, 0), "{option}");
    }
}

#[test]
fn audit_refuses_arguments_that_could_lift_the_restrictions() {
    for arg in [
        "--yolo",
        "--yolo=true",
        "-y",
        "-dy",
        "--approval-mode",
        "--approval-mode=yolo",
        "--approvalMode=yolo",
        "--no-approval-mode",
        "--input-format=stream-json",
        "--inputFormat",
        "--",
        "--input-file=/work/in.jsonl",
        "--inputFile",
        "--json-file",
        "--json-file=/work/log.jsonl",
        "--jsonFile=/work/log.jsonl",
        "--json-fd=3",
        "--jsonFd",
        "--telemetry-outfile=/work/log.jsonl",
        "--telemetryOutfile",
        "--worktree",
        "--worktree=name",
        "autofix-pr",
        "serve",
        "daemon",
        "hook",
    ] {
        let config = config(&format!("role = 'audit'\nargs = ['{arg}']"));
        assert_eq!(open(&config), Err(LaunchError::RoleHookBypassed), "{arg}");
    }
}

#[test]
fn audit_refuses_a_batch_wrapper() {
    for suffix in [".cmd", ".BAT"] {
        let config = build(&format!("{PROGRAM}{suffix}"), "role = 'audit'").unwrap();
        assert_eq!(
            open(&config),
            Err(LaunchError::RoleHookBypassed),
            "{suffix}"
        );
    }
}

#[test]
fn headless_arguments_are_refused_with_or_without_a_role() {
    for arg in [
        "-p",
        "-ptext",
        "--prompt=text",
        "--acp",
        "--experimental-acp",
    ] {
        for role in ["", "role = 'worker'\n"] {
            let config = config(&format!("{role}args = ['{arg}']"));
            assert_eq!(open(&config), Err(LaunchError::Disabled), "{arg}");
        }
    }
}
