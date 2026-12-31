//! Apply the launch-time role fallback available to this tool.

use ads_contracts::CommandSessionOpenV1Params;
use ads_contracts::ContractPtyHostRequestV1SessionOpenParams as OpenParams;

use crate::launch::selects_headless;
use crate::{AntigravityConfig, LaunchError, Probe};

/// Opens a session without a role. A configured role is refused with
/// [`LaunchError::RoleHookMissing`]: Antigravity has no documented launch-time read-only or
/// sandbox flag, and nothing here can apply the role rules. Publish elevation is unsupported.
pub fn open_with_role<I, K, V>(
    config: &AntigravityConfig,
    request: &CommandSessionOpenV1Params,
    parent_env: I,
    probe: &impl Probe,
) -> Result<OpenParams, LaunchError>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let params = ads_core::tool_launch::open_params(config, request, parent_env, probe)?;
    if params.args.iter().any(|arg| selects_headless(arg.as_str())) {
        return Err(LaunchError::Disabled);
    }
    match config.session() {
        None => Ok(params),
        Some(session) if session.can_publish => Err(LaunchError::RolePublishUnsupported),
        Some(_) => Err(LaunchError::RoleHookMissing),
    }
}
