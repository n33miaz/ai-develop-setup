//! Apply the launch-time role fallback available to this tool.

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsArgsItem as ArgItem,
};
use ads_core::role_check::policy::Role;

use crate::{CopilotConfig, LaunchError, Probe, open_params};

// Flags, pattern syntax and precedence: docs/tools.md, "Copilot CLI".
const WORKER_DENY: &str = "--deny-tool=shell(git push), shell(gh:*)";
const AUDIT_DENY: &str = "--deny-tool=shell, write";
const NO_BUILTIN_MCPS: &str = "--disable-builtin-mcps";
/// Configured options that could replace the deny list or bring another publishing server.
const BYPASSES: [&str; 3] = ["--deny-tool", "--additional-mcp-config", "--plugin-dir"];

/// Opens a session with the launch-time restrictions the tool documents. Worker sessions lose
/// `git push`, `gh` and the built-in servers; audit sessions lose every command and write.
/// Publish elevation is unsupported. The publish token is withheld by the environment policy.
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
    let mut params = open_params(config, request, parent_env, probe)?;
    let Some(session) = config.session() else {
        return Ok(params);
    };
    if session.can_publish {
        return Err(LaunchError::RolePublishUnsupported);
    }
    let deny = match session.role {
        Role::Worker => WORKER_DENY,
        Role::Audit => AUDIT_DENY,
        Role::Coordinator | Role::OneOff => return Ok(params),
    };
    if is_batch(params.program.as_str()) || params.args.iter().any(|arg| bypasses(arg.as_str())) {
        return Err(LaunchError::RoleHookBypassed);
    }
    let deny = ArgItem::new(deny).map_err(|_| LaunchError::RoleHookBypassed)?;
    let no_mcps = ArgItem::new(NO_BUILTIN_MCPS).map_err(|_| LaunchError::RoleHookBypassed)?;
    params.args.splice(0..0, [deny, no_mcps]);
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
