//! Which names give away the login of an AI CLI, in one list so that the modules that refuse
//! them cannot drift apart. Not a parameter: the product never opens, copies or moves a login.

use crate::gate::same_name_loosely;

const CONFIG_DIRS: [&str; 5] = [".claude", ".codex", ".copilot", ".gemini", ".qwen"];
// A profile folder may have any name: these files give it away.
const CREDENTIAL_FILES: [&str; 4] = [
    ".claude.json",
    ".credentials.json",
    "auth.json",
    "oauth_creds.json",
];

/// Whether a folder of this name holds the login of an AI CLI. By prefix: a second profile is
/// often named after the first, as in `.codex-work`.
pub fn is_config_dir(name: &str) -> bool {
    let (lower, upper) = (name.to_lowercase(), name.to_uppercase());
    CONFIG_DIRS
        .iter()
        .any(|dir| lower.starts_with(dir) || upper.starts_with(&dir.to_uppercase()))
}

pub fn is_credential_file(name: &str) -> bool {
    CREDENTIAL_FILES
        .iter()
        .any(|file| same_name_loosely(name, file))
}
