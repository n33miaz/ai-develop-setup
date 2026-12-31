//! The `ui.statusLine` key of this tool's `settings.json`, edited as text: no file is opened here.

use ads_core::settings_key::{KeyError, add_key, remove_key};
use ads_core::status_line::{command_line, is_safe_command, shared_role};
use serde::Deserialize;
use serde_json::json;

const DEFAULTS: &str = include_str!("../../../../defaults/qwen-status-line.toml");
const KEY: &[&str] = &["ui", "statusLine"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub enabled: bool,
    pub command: String,
    #[serde(default = "shared_role")]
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
        let command = command_line(&self.command, &self.role);
        json!({"type": "command", "command": command}).to_string()
    }
}

/// Returns the document with the status line added, or `None` when there is nothing to write.
///
/// A `ui.statusLine` holding anything else is never overwritten.
pub fn enable(document: &str, settings: &StatusLine) -> Result<Option<String>, KeyError> {
    if !settings.enabled {
        return Ok(None);
    }
    if !is_safe_command(&settings.command, &settings.role) {
        return Err(KeyError::InvalidRequest);
    }
    add_key(document, KEY, &settings.value())
}

/// Returns the document without the `written` status line, or `None` when the key is gone.
///
/// The `ui` object stays, even when this left it empty.
pub fn disable(document: &str, written: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, KEY, written)
}
