//! Apply the launch-time role fallback available to this tool.

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsArgsItem as ArgItem,
};
use ads_core::role_check::policy::Role;

use crate::arguments::has_bare_prompt;
use crate::launch::unroled_params;
use crate::{LaunchError, Probe, QwenConfig};

/// Core tools an audit session keeps (`docs/tools.md`). The tool registers no other core tool, except
/// those its own `tools.core` setting adds.
const AUDIT_TOOLS: [&str; 8] = [
    "read_file",
    "zoom_image",
    "grep_search",
    "glob",
    "list_directory",
    "web_fetch",
    "web_search",
    "search_memory",
];

/// Tools denied by name: the limit above skips the ones that are not core tools, and a denial also
/// wins over `tools.core`. Covers every tool of version 0.35.1 that changes something.
const AUDIT_DENIED: [&str; 55] = [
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

/// Discards the event output. An empty path would fail to open, and a bare `NUL` can become a file.
const NULL_DEVICE: &str = if cfg!(windows) {
    r"\\.\nul"
} else {
    "/dev/null"
};

/// Options an audit session accepts from the configuration, and whether each takes a value. Any
/// other is refused, so an option added by a later version cannot lift the restrictions.
const AUDIT_OPTIONS: [(&str, bool); 21] = [
    ("--prompt-interactive", true),
    ("-i", true),
    ("--model", true),
    ("-m", true),
    ("--fallback-model", true),
    ("--auth-type", true),
    ("--append-system-prompt", true),
    ("--output-style", true),
    ("--include-directories", true),
    ("--add-dir", true),
    ("--resume", true),
    ("-r", true),
    ("--session-id", true),
    ("--max-session-turns", true),
    ("--max-tool-calls", true),
    ("--continue", false),
    ("-c", false),
    ("--fork-session", false),
    ("--debug", false),
    ("-d", false),
    ("--screen-reader", false),
];

/// Opens a session with the launch-time restrictions Qwen Code documents. Audit sessions start in
/// plan mode with only reading tools, no MCP server and no output file. Every other role is refused
/// with [`LaunchError::RoleHookMissing`], since nothing here can apply its rules; publish elevation
/// is unsupported.
pub fn open_with_role<I, K, V>(
    config: &QwenConfig,
    request: &CommandSessionOpenV1Params,
    parent_env: I,
    probe: &impl Probe,
) -> Result<OpenParams, LaunchError>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let mut params = unroled_params(config, request, parent_env, probe)?;
    let Some(session) = config.session() else {
        if has_bare_prompt(params.args.iter().map(|arg| arg.as_str())) {
            return Err(LaunchError::Disabled);
        }
        return Ok(params);
    };
    if session.can_publish {
        return Err(LaunchError::RolePublishUnsupported);
    }
    if session.role != Role::Audit {
        return Err(LaunchError::RoleHookMissing);
    }
    if is_batch(params.program.as_str()) || !allowed(params.args.iter().map(|arg| arg.as_str())) {
        return Err(LaunchError::RoleHookBypassed);
    }
    let restrictions = audit_args()
        .into_iter()
        .map(ArgItem::new)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| LaunchError::RoleHookBypassed)?;
    params.args.splice(0..0, restrictions);
    Ok(params)
}

fn is_batch(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    program.ends_with(".cmd") || program.ends_with(".bat")
}

/// The `false` and empty values override settings that write a file or take commands from one.
fn audit_args() -> [String; 8] {
    [
        format!("--core-tools={}", AUDIT_TOOLS.join(",")),
        format!("--exclude-tools={}", AUDIT_DENIED.join(",")),
        "--allowed-mcp-server-names=".to_owned(),
        "--telemetry=false".to_owned(),
        "--openai-logging=false".to_owned(),
        "--input-file=".to_owned(),
        format!("--json-file={NULL_DEVICE}"),
        "--approval-mode=plan".to_owned(),
    ]
}

/// Whether every argument is a known option or its value. A bare word elsewhere is a subcommand or
/// a prompt, which ends the interactive session. The interactive prompt is free text, unless it
/// starts with a slash, which the tool runs as a command.
fn allowed<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut pending: Option<&str> = None;
    for arg in args {
        if !arg.starts_with('-') {
            match pending.take() {
                Some(option) if !is_command(option, arg) => continue,
                _ => return false,
            }
        }
        let (name, value) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg, None),
        };
        let Some((_, takes_value)) = AUDIT_OPTIONS.iter().find(|(option, _)| *option == name)
        else {
            return false;
        };
        if value.is_some_and(|value| is_command(name, value)) {
            return false;
        }
        pending = (*takes_value && value.is_none()).then_some(name);
    }
    true
}

fn is_command(option: &str, value: &str) -> bool {
    matches!(option, "-i" | "--prompt-interactive") && value.trim_start().starts_with('/')
}
