use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
};
pub use ads_core::tool_launch::{DiskProbe, LaunchError, Probe, process_env};

use crate::CopilotConfig;

/// The open parameters for a Copilot session, or why there are none. Configured arguments that
/// select a non-interactive mode are refused with [`LaunchError::Disabled`]. A configured role is
/// applied exactly as by [`open_with_role`](crate::open_with_role).
pub fn open_params<I, K, V>(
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
    crate::open_with_role(config, request, parent_env, probe)
}

/// The parameters before any role restriction.
pub(crate) fn unroled_params<I, K, V>(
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
    let params = ads_core::tool_launch::open_params(config, request, parent_env, probe)?;
    if params.args.iter().any(|arg| selects_headless(arg.as_str())) {
        return Err(LaunchError::Disabled);
    }
    Ok(params)
}

/// `-p` also covers a value attached to it; no other documented single-dash option starts so.
fn selects_headless(arg: &str) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    matches!(name, "--prompt" | "--acp" | "--server" | "--headless") || name.starts_with("-p")
}
