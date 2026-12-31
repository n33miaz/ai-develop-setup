//! Apply the launch-time role fallback available to this tool.

use ads_contracts::CommandSessionOpenV1Params;
use ads_contracts::ContractPtyHostRequestV1SessionOpenParams as OpenParams;
use ads_core::role_check::policy::Role;

use crate::launch::unroled_params;
use crate::{AntigravityConfig, LaunchError, Probe};

/// Opens a session after enforcing the role restrictions supported by Antigravity.
///
/// Antigravity has no documented launch-time read-only or sandbox flag, so audit sessions fail
/// closed. Publish elevation is also unsupported.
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
    let params = unroled_params(config, request, parent_env, probe)?;
    let Some(session) = config.session() else {
        return Ok(params);
    };
    if session.can_publish {
        return Err(LaunchError::RolePublishUnsupported);
    }
    if session.role == Role::Audit {
        return Err(LaunchError::RoleHookMissing);
    }
    Ok(params)
}
