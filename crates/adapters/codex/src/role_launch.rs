//! Apply the launch-time role fallback available to this tool.

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsArgsItem as ArgItem,
};
use ads_core::role_check::policy::Role;

use crate::{CodexConfig, LaunchError, Probe};

const BYPASSES: [&str; 8] = [
    "--sandbox",
    "-s",
    "--ask-for-approval",
    "-a",
    "--full-auto",
    "--yolo",
    "--dangerously-bypass-approvals-and-sandbox",
    "--no-sandbox",
];

/// Opens a session with the strongest launch-time restriction this adapter can enforce.
/// Audit sessions use the read-only sandbox. Every other role is refused with
/// [`LaunchError::RoleHookMissing`], since nothing here can apply its rules; publish elevation
/// is unsupported.
pub fn open_with_role<I, K, V>(
    config: &CodexConfig,
    request: &CommandSessionOpenV1Params,
    parent_env: I,
    probe: &impl Probe,
) -> Result<OpenParams, LaunchError>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let mut params = ads_core::tool_launch::open_params(config, request, parent_env, probe)?;
    let Some(session) = config.session() else {
        return Ok(params);
    };
    if session.can_publish {
        return Err(LaunchError::RolePublishUnsupported);
    }
    if session.role != Role::Audit {
        return Err(LaunchError::RoleHookMissing);
    }
    if is_batch(params.program.as_str()) || params.args.iter().any(|arg| bypasses(arg.as_str())) {
        return Err(LaunchError::RoleHookBypassed);
    }
    let sandbox = ArgItem::new("--sandbox").map_err(|_| LaunchError::RoleHookBypassed)?;
    let mode = ArgItem::new("read-only").map_err(|_| LaunchError::RoleHookBypassed)?;
    params.args.splice(0..0, [sandbox, mode]);
    Ok(params)
}

fn is_batch(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    program.ends_with(".cmd") || program.ends_with(".bat")
}

fn bypasses(arg: &str) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    BYPASSES.contains(&name)
        || arg.starts_with("-s") && arg.len() > 2
        || arg.starts_with("-a") && arg.len() > 2
}
