//! The `statusLine` key of the Claude `settings.json`, edited as text: no file is opened here.

use ads_core::handoff_budget::{DEFAULT_POLICY, HandoffBudget};
use ads_core::settings_key::{KeyError, add_key, remove_key};
use serde::Deserialize;
use serde_json::json;

const DEFAULTS: &str = include_str!("../../../../defaults/claude-status-line.toml");
const KEY: &[&str] = &["statusLine"];

fn is_bare_command_name(command: &str) -> bool {
    let mut bytes = command.bytes();
    matches!(bytes.next(), Some(byte) if byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub enabled: bool,
    pub command: String,
    pub role: String,
}

impl Default for StatusLine {
    fn default() -> Self {
        toml::from_str(DEFAULTS).expect("embedded status line defaults")
    }
}

impl StatusLine {
    /// The JSON the key holds; keep what was written, because [`disable`] asks for it back.
    pub fn value(&self) -> String {
        json!({
            "type": "command",
            "command": format!("{} --role {}", self.command, self.role),
        })
        .to_string()
    }
}

/// Returns the document with the status line added, or `None` when there is nothing to write.
///
/// A `statusLine` holding anything else is never overwritten. Both parts go into a shell command:
/// the program must be a bare name, and the role one the handoff budget has.
pub fn enable(document: &str, settings: &StatusLine) -> Result<Option<String>, KeyError> {
    if !settings.enabled {
        return Ok(None);
    }
    let known_role = HandoffBudget::from_toml(DEFAULT_POLICY)
        .is_ok_and(|policy| policy.role(&settings.role).is_some());
    if !is_bare_command_name(&settings.command) || !known_role {
        return Err(KeyError::InvalidRequest);
    }
    add_key(document, KEY, &settings.value())
}

/// Returns the document without the `written` status line, or `None` when the key is gone.
pub fn disable(document: &str, written: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, KEY, written)
}
