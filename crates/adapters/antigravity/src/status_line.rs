//! The `statusLine` key of this tool's `settings.json`, edited as text: no file is opened here.

use ads_core::settings_key::{KeyError, add_key, remove_key};
use serde::Deserialize;
use serde_json::json;

const DEFAULTS: &str = include_str!("../../../../defaults/antigravity-status-line.toml");
const KEY: &[&str] = &["statusLine"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub enabled: bool,
    pub command: String,
    pub stack_with_default: bool,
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
            "command": self.command,
            "stack_with_default": self.stack_with_default,
        })
        .to_string()
    }
}

/// Returns the document with the status line added, or `None` when there is nothing to write.
///
/// A `statusLine` holding anything else is never overwritten.
pub fn enable(document: &str, settings: &StatusLine) -> Result<Option<String>, KeyError> {
    if !settings.enabled {
        return Ok(None);
    }
    if !is_bare_command_name(&settings.command) {
        return Err(KeyError::InvalidRequest);
    }
    add_key(document, KEY, &settings.value())
}

fn is_bare_command_name(command: &str) -> bool {
    let Some(first) = command.as_bytes().first() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() || command == "." || command == ".." {
        return false;
    }
    command
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Returns the document without the `written` status line, or `None` when the key is gone.
pub fn disable(document: &str, written: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, KEY, written)
}
