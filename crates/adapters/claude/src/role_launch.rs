//! Registers the role hook on the command line of a session whose configuration has a role. When
//! the hook could be left out, the session is not opened.

use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
    ContractPtyHostRequestV1SessionOpenParamsArgsItem as ArgItem,
};
use ads_core::role_check::policy::Session;
use serde_json::json;

use crate::{ClaudeConfig, LaunchError, Probe};

/// File name, without the executable suffix, of the hook program.
pub const ROLE_HOOK_PROGRAM: &str = "ads-role-hook";
/// The tools [`crate::role_hook::answer`] judges.
const MATCHER: &str = "Bash|PowerShell|Monitor|Edit|Write|NotebookEdit";
/// Arguments that turn hooks off or could replace the settings given here.
const BYPASSES: [&str; 3] = ["--bare", "--safe-mode", "--settings"];

/// Like [`open_params`](crate::open_params), with `hook`, the absolute path of the hook program,
/// registered for the configured role. Without a role, `hook` is not used.
pub fn open_with_role<I, K, V>(
    config: &ClaudeConfig,
    request: &CommandSessionOpenV1Params,
    parent_env: I,
    probe: &impl Probe,
    hook: Option<&str>,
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
    if is_batch(params.program.as_str()) || params.args.iter().any(|arg| bypasses(arg.as_str())) {
        return Err(LaunchError::RoleHookBypassed);
    }
    let hook = hook
        .and_then(|path| probe.resolve_file(path))
        .ok_or(LaunchError::RoleHookMissing)?;
    let settings = ArgItem::new(settings(&hook, session)).or(Err(LaunchError::RoleHookMissing))?;
    let option = ArgItem::new("--settings").or(Err(LaunchError::RoleHookMissing))?;
    // First, so that no configured argument can end the options before it.
    params.args.splice(0..0, [option, settings]);
    Ok(params)
}

/// The command interpreter would read the quotes and bars of the settings again.
fn is_batch(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    program.ends_with(".cmd") || program.ends_with(".bat")
}

fn bypasses(arg: &str) -> bool {
    BYPASSES.contains(&arg.split_once('=').map_or(arg, |(name, _)| name))
}

fn settings(hook: &str, session: Session) -> String {
    json!({
        // Wins over a `true` in the settings of the user or of the project.
        "disableAllHooks": false,
        "hooks": { "PreToolUse": [{
            "matcher": MATCHER,
            "hooks": [{
                "type": "command",
                "command": hook,
                // With `args` the program runs without a shell.
                "args": [
                    "--role", session.role.name(),
                    "--can-publish", session.can_publish.to_string(),
                ],
                // A hook that does not start or does not answer blocks the call.
                "onFailure": "block",
            }],
        }]},
    })
    .to_string()
}
