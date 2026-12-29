//! The `statusLine` key of the Claude `settings.json`, edited as text: no file is opened here.

use ads_core::handoff_budget::{DEFAULT_POLICY, HandoffBudget};
use ads_core::settings_key::{KeyError, add_key, remove_key};
use serde::Deserialize;
use serde_json::json;

const DEFAULTS: &str = include_str!("../../../../defaults/claude-status-line.toml");
const KEY: &[&str] = &["statusLine"];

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
/// A `statusLine` holding anything else is never overwritten. A role the handoff budget does not
/// have is refused: the program would print nothing, and the name goes into a shell command.
pub fn enable(document: &str, settings: &StatusLine) -> Result<Option<String>, KeyError> {
    if !settings.enabled {
        return Ok(None);
    }
    let known_role = HandoffBudget::from_toml(DEFAULT_POLICY)
        .is_ok_and(|policy| policy.role(&settings.role).is_some());
    if settings.command.trim().is_empty() || !known_role {
        return Err(KeyError::InvalidRequest);
    }
    add_key(document, KEY, &settings.value())
}

/// Returns the document without the `written` status line, or `None` when the key is gone.
pub fn disable(document: &str, written: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, KEY, written)
}
