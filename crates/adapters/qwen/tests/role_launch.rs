use ads_adapter_qwen::{
    ConfigError, HARNESS_ID, LaunchError, Probe, QwenConfig, open_params, open_with_role,
};
use ads_contracts::CommandSessionOpenV1Params;
use ads_contracts::ContractPtyHostRequestV1SessionOpenParams as OpenParams;
use ads_core::tool_launch::HostRules;

const PROGRAM: &str = "/opt/qwen";
/// Every built-in tool name of version 0.35.1 (`packages/core/src/tools/tool-names.ts`) that only
/// reads, asks the operator or reaches another tool through the same permission check.
const HARMLESS: [&str; 28] = [
    "read_file",
    "zoom_image",
    "grep_search",
    "glob",
    "list_directory",
    "web_fetch",
    "web_search",
    "search_memory",
    "exit_plan_mode",
    "enter_plan_mode",
    "ask_user_question",
    "ask_user_question_async",
    "wait_for_user_input",
    "cron_list",
    "list_sub_sessions",
    "wait_sub_sessions",
    "list_agents",
    "get_context_remaining",
    "task_list",
    "structured_output",
    "tool_call",
    "tool_search",
    "advisor",
    "report_findings",
    "get_goal",
    "display_image",
    "prune_tool_result",
    "omni_recall_media_memory",
];
/// The rest of that catalogue, which writes, runs, schedules, publishes, delegates or changes saved
/// state, and three names from outside it.
const CHANGING: [&str; 55] = [
    "exec",
    "edit",
    "write_file",
    "notebook_edit",
    "run_shell_command",
    "monitor",
    "todo_write",
    "save_memory",
    "manage_memory",
    "agent",
    "skill",
    "workflow",
    "image_gen",
    "video_gen",
    "lsp",
    "cron_create",
    "cron_delete",
    "loop_wakeup",
    "autofix_pr",
    "create_sub_session",
    "task_stop",
    "task_create",
    "task_update",
    "team_create",
    "team_delete",
    "team_plan_approval",
    "request_shutdown",
    "send_message",
    "read_mcp_resource",
    "mcp_events",
    "subscribe_mcp_event",
    "enter_worktree",
    "exit_worktree",
    "artifact",
    "record_artifact",
    "record_source",
    "update_goal",
    "propose_goal",
    "create_project",
    "omni_downsample_image",
    "omni_downscale_video",
    "omni_downsample_audio",
    "omni_extract_keyframes",
    "omni_extract_audio",
    "omni_clip_video",
    "omni_convert_image",
    "omni_transcribe_audio",
    "omni_clip_image",
    "omni_clip_audio",
    "omni_caption_image",
    "omni_caption_audio",
    "omni_ocr_image",
    "omni_understand_video_segments",
    "Delete",
    "mcp__*",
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

fn audit_args() -> Vec<String> {
    args(open(&config("role = 'audit'")).unwrap())
}

/// The value of `option` in an audit launch, which must carry it exactly once.
fn audit_value(option: &str) -> String {
    let prefix = format!("{option}=");
    let args = audit_args();
    let values: Vec<_> = args
        .iter()
        .filter_map(|arg| arg.strip_prefix(prefix.as_str()))
        .collect();
    assert_eq!(values.len(), 1, "{option}: {args:?}");
    values[0].to_owned()
}

#[test]
fn unroled_launch_is_unchanged() {
    let config = config("args = ['--yolo']");
    let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files).unwrap();
    assert_eq!(open(&config).unwrap(), plain);
}

#[test]
fn roles_without_an_enforceable_limit_are_refused() {
    for role in ["coordinator", "worker", "one_off"] {
        let config = config(&format!("role = '{role}'"));
        assert_eq!(open(&config), Err(LaunchError::RoleHookMissing), "{role}");
    }
}

#[test]
fn open_params_cannot_skip_the_role() {
    let plain = |config: &QwenConfig| {
        open_params(config, &request(), Vec::<(String, String)>::new(), &Files)
    };
    let audit = config("role = 'audit'");
    assert_eq!(plain(&audit).unwrap().args, open(&audit).unwrap().args);
    let worker = config("role = 'worker'");
    assert_eq!(plain(&worker), Err(LaunchError::RoleHookMissing));
}

#[test]
fn publish_elevation_fails_closed() {
    let config = config("role = 'worker'\ncan_publish = true");
    assert_eq!(open(&config), Err(LaunchError::RolePublishUnsupported));
}

#[test]
fn audit_starts_in_plan_mode_before_the_configured_arguments() {
    let params = open(&config("role = 'audit'\nargs = ['--model', 'name', '-d']")).unwrap();
    assert!(!params.env.contains_key("GH_TOKEN"));
    let args = args(params);
    assert_eq!(audit_value("--approval-mode"), "plan");
    assert_eq!(args[args.len() - 3..], ["--model", "name", "-d"]);
    assert_eq!(args[..args.len() - 3], audit_args());
}

/// `--core-tools` limits only some built-ins and is merged with the `tools.core` setting, so each
/// tool that changes something is also denied by name.
#[test]
fn audit_denies_every_tool_that_changes_something() {
    let denied = audit_value("--exclude-tools");
    let denied: Vec<_> = denied.split(',').collect();
    for tool in CHANGING {
        assert!(denied.contains(&tool), "{tool}");
    }
    for tool in HARMLESS {
        assert!(!denied.contains(&tool), "{tool}");
    }
}

#[test]
fn audit_allows_only_reading_core_tools() {
    let allowed = audit_value("--core-tools");
    assert!(allowed.split(',').any(|tool| tool == "read_file"));
    for tool in allowed.split(',') {
        assert!(HARMLESS.contains(&tool), "{tool}");
    }
}

#[test]
fn audit_starts_no_mcp_server() {
    assert_eq!(audit_value("--allowed-mcp-server-names"), "");
}

/// Each of these settings writes a file or takes commands from one unless an option overrides it.
#[test]
fn audit_overrides_the_persisted_outputs_and_input() {
    assert_eq!(audit_value("--openai-logging"), "false");
    assert_eq!(audit_value("--telemetry"), "false");
    assert_eq!(audit_value("--input-file"), "");
}

/// The tool opens whatever `--json-file` names, even an empty path, so the value must open.
#[test]
fn audit_event_output_goes_to_a_device_that_opens() {
    use std::io::Write;
    let path = audit_value("--json-file");
    let mut device = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    device.write_all(b"{}\n").unwrap();
    assert!(!std::fs::metadata(&path).is_ok_and(|data| data.is_file()));
}

#[test]
fn audit_accepts_the_documented_harmless_arguments() {
    for list in [
        "'--model=name'",
        "'-m', 'name'",
        "'--resume'",
        "'--resume', 'id'",
        "'-c', '--debug'",
        "'--add-dir', '/work', '--max-tool-calls=5'",
    ] {
        let config = config(&format!("role = 'audit'\nargs = [{list}]"));
        assert!(open(&config).is_ok(), "{list}");
    }
}

#[test]
fn audit_refuses_a_positional_prompt() {
    for list in [
        "'text'",
        "'--model', 'name', 'text'",
        "'--model=name', 'text'",
        "'--debug', 'text'",
    ] {
        let config = config(&format!("role = 'audit'\nargs = [{list}]"));
        assert_eq!(open(&config), Err(LaunchError::RoleHookBypassed), "{list}");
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
        "--openai-logging",
        "--openai-logging=true",
        "--openaiLogging",
        "--openai-logging-dir=/work/logs",
        "--telemetry",
        "--core-tools=edit",
        "--allowed-tools=edit",
        "--mcp-config=/work/mcp.json",
        "--allowed-mcp-server-names=name",
        "--bare",
        "--safe-mode",
        "--an-option-added-later",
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

#[test]
fn headless_short_groups_and_camel_case_are_refused() {
    for arg in ["-dp", "-yp=text", "-dpm", "--experimentalAcp"] {
        let config = config(&format!("args = ['{arg}']"));
        assert_eq!(open(&config), Err(LaunchError::Disabled), "{arg}");
    }
}

#[test]
fn a_positional_prompt_without_the_interactive_option_is_refused() {
    for list in [
        "'text'",
        "'-'",
        "'--', 'text'",
        "'--debug', 'text'",
        "'--debug', 'true', 'text'",
        "'-c', 'text'",
        "'--chatRecording', 'text'",
        "'--no-chat-recording', 'text'",
        "'--no-prompt-interactive', 'text'",
        "'--model', 'name', 'text'",
        "'--model=name', 'text'",
        "'-dm', 'name', 'text'",
        "'-m/opt/name', 'text'",
        "'--max-tool-calls', '-1', 'text'",
        "'--add-dir', '/a', '/b', '-d', 'text'",
        "'mcp', 'list'",
    ] {
        let config = config(&format!("args = [{list}]"));
        assert_eq!(open(&config), Err(LaunchError::Disabled), "{list}");
    }
}

#[test]
fn option_values_and_interactive_prompts_still_open() {
    for list in [
        "'-m', 'name', '-d'",
        "'-m/opt/name'",
        "'--model=/opt/name'",
        "'--debug', 'false'",
        "'--max-tool-calls', '-1'",
        "'--add-dir', '/a', '/b'",
        "'--add-dir=/a', '/b'",
        "'-e', 'one', 'two'",
        "'-i', 'text'",
        "'-di', 'text'",
        "'--prompt-interactive=text'",
        "'--promptInteractive', 'text'",
        "'-i', 'text', 'more'",
        "'text', '-i'",
        "'-i', '--debug', 'text'",
        "'-i', '--', 'text'",
    ] {
        let config = config(&format!("args = [{list}]"));
        assert!(open(&config).is_ok(), "{list}");
    }
}

#[test]
fn audit_takes_an_interactive_prompt_that_spells_a_subcommand() {
    for list in [
        "'-i', 'review'",
        "'--prompt-interactive', 'serve'",
        "'-i=mcp'",
        "'-d', '-i', 'review the code', '-m', 'name'",
    ] {
        let config = config(&format!("role = 'audit'\nargs = [{list}]"));
        assert!(open(&config).is_ok(), "{list}");
    }
}

/// The tool runs an initial prompt that starts with a slash as a command, such as a mode change.
#[test]
fn audit_refuses_a_command_or_a_bare_word_beside_the_interactive_prompt() {
    for list in [
        "'-i', '/approval-mode yolo'",
        "'-i=/approval-mode yolo'",
        "'--prompt-interactive', ' /plan exit'",
        "'-i', 'text', 'serve'",
        "'-i', '--debug', 'serve'",
        "'-i', '--yolo'",
    ] {
        let config = config(&format!("role = 'audit'\nargs = [{list}]"));
        assert_eq!(open(&config), Err(LaunchError::RoleHookBypassed), "{list}");
    }
}
