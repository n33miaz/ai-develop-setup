//! Apply the launch-time role fallback available to this tool.

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsArgsItem as ArgItem,
};
use ads_core::role_check::policy::Role;

use crate::launch::unroled_params;
use crate::{CopilotConfig, LaunchError, Probe};

// Flags, pattern syntax and precedence: docs/tools.md, "Copilot CLI".
const WORKER_DENY: &str = "--deny-tool=shell(git push), shell(gh:*)";
const AUDIT_DENY: &str = "--deny-tool=shell, write";
const NO_BUILTIN_MCPS: &str = "--disable-builtin-mcps";
// The built-in switch above leaves this server on.
const NO_COMPUTER_USE: &str = "--disable-mcp-server=computer-use";
/// Configured options that could replace the deny list or bring back a publishing server.
const BYPASSES: [&str; 8] = [
    "--deny-tool",
    "--additional-mcp-config",
    "--plugin-dir",
    "--enable-mcp-server",
    "--enable-all-github-mcp-tools",
    "--add-github-mcp-tool",
    "--add-github-mcp-toolset",
    "--config-dir",
];

/// Opens a session with the launch-time restrictions the tool documents. Worker sessions lose
/// `git push`, `gh` and the built-in servers; audit sessions lose every command and write.
/// Every other role is refused with [`LaunchError::RoleHookMissing`]. Publish elevation is
/// unsupported. The publish token is withheld by the environment policy.
pub fn open_with_role<I, K, V>(
    config: &CopilotConfig,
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
        return Ok(params);
    };
    if session.can_publish {
        return Err(LaunchError::RolePublishUnsupported);
    }
    let deny = match session.role {
        Role::Worker => WORKER_DENY,
        Role::Audit => AUDIT_DENY,
        Role::Coordinator | Role::OneOff => return Err(LaunchError::RoleHookMissing),
    };
    if is_batch(params.program.as_str()) || params.args.iter().any(|arg| bypasses(arg.as_str())) {
        return Err(LaunchError::RoleHookBypassed);
    }
    let deny = ArgItem::new(deny).map_err(|_| LaunchError::RoleHookBypassed)?;
    let no_mcps = ArgItem::new(NO_BUILTIN_MCPS).map_err(|_| LaunchError::RoleHookBypassed)?;
    let no_computer = ArgItem::new(NO_COMPUTER_USE).map_err(|_| LaunchError::RoleHookBypassed)?;
    params.args.splice(0..0, [deny, no_mcps, no_computer]);
    Ok(params)
}

fn is_batch(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    program.ends_with(".cmd") || program.ends_with(".bat")
}

fn bypasses(arg: &str) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    BYPASSES.contains(&name)
}
