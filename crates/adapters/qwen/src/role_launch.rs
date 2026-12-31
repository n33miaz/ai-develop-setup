//! Apply the launch-time role fallback available to this tool.

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsArgsItem as ArgItem,
};
use ads_core::role_check::policy::Role;

use crate::{LaunchError, Probe, QwenConfig, open_params};

/// Deny rules of an audit session (`docs/tools.md`): `edit` also covers `write_file` and
/// `notebook_edit`, and `run_shell_command` also covers `monitor`. Other built-ins that write,
/// publish or schedule are denied by name. The array option ends at the next flag, so configured
/// arguments are never read as names. The empty file options override the `dualOutput` settings,
/// which would let another process answer for the operator or overwrite a file at launch.
const AUDIT_ARGS: [&str; 21] = [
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

/// Long options that replace the approval mode, let a client drive it, write to the repository at
/// launch or send session events to a file, without hyphens.
const BYPASS_OPTIONS: [&str; 10] = [
    "approvalmode",
    "yolo",
    "acp",
    "experimentalacp",
    "inputformat",
    "inputfile",
    "jsonfile",
    "jsonfd",
    "telemetryoutfile",
    "worktree",
];

/// Subcommands, which do not run the session the restrictions above apply to.
const SUBCOMMANDS: [&str; 20] = [
    "agents",
    "attach",
    "auth",
    "autofix-pr",
    "backup",
    "batch",
    "board",
    "channel",
    "daemon",
    "extensions",
    "hook",
    "hooks",
    "mcp",
    "memory",
    "review",
    "sandbox",
    "serve",
    "sessions",
    "update",
    "worker",
];

/// Opens a session with the launch-time restrictions Qwen Code documents. Audit sessions start in
/// plan mode with the editing and command tools denied; publish elevation is unsupported.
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
    let mut params = open_params(config, request, parent_env, probe)?;
    let Some(session) = config.session() else {
        return Ok(params);
    };
    if session.can_publish {
        return Err(LaunchError::RolePublishUnsupported);
    }
    if session.role != Role::Audit {
        return Ok(params);
    }
    if is_batch(params.program.as_str()) || params.args.iter().any(|arg| bypasses(arg.as_str())) {
        return Err(LaunchError::RoleHookBypassed);
    }
    let restrictions = AUDIT_ARGS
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

/// Fails closed: a short group may hide `-y`, and the parser also accepts camel-case spellings.
fn bypasses(arg: &str) -> bool {
    if let Some(long) = arg.strip_prefix("--") {
        let name = long.split_once('=').map_or(long, |(name, _)| name);
        let name = name.strip_prefix("no-").unwrap_or(name);
        let name = name.replace('-', "").to_ascii_lowercase();
        // A bare `--` turns every later argument into prompt text.
        return long.is_empty() || BYPASS_OPTIONS.contains(&name.as_str());
    }
    if let Some(short) = arg.strip_prefix('-') {
        return short.starts_with('y') || short.len() > 1;
    }
    SUBCOMMANDS.contains(&arg)
}
