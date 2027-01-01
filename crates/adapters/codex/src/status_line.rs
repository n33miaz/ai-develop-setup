//! The `[tui] status_line` key of this tool's `config.toml`, edited as text: no file is opened here.
//!
//! The key is an ordered list of built-in footer item IDs (`tui.status_line`, `array<string>`):
//! <https://learn.chatgpt.com/docs/config-file/config-reference>. When unset the tool shows its
//! own list, and `[]` hides the footer: <https://learn.chatgpt.com/docs/config-file/config-sample>.
//! The context item IDs are the `StatusLineItem` variants:
//! <https://github.com/openai/codex/blob/966b4b198f0ab6743ef3b98460abec5cd198d910/codex-rs/tui/src/bottom_pane/status_line_setup.rs>.

use ads_core::settings_key::KeyError;
use ads_core::settings_key_toml::{add_key, remove_key};
use serde::Deserialize;

const DEFAULTS: &str = include_str!("../../../../defaults/codex-status-line.toml");
const KEY: &[&str] = &["tui", "status_line"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub enabled: bool,
    pub items: Vec<String>,
}

impl Default for StatusLine {
    fn default() -> Self {
        toml::from_str(DEFAULTS).expect("embedded status line defaults")
    }
}

impl StatusLine {
    /// The TOML the key holds; keep what was written, because [`disable`] asks for it back.
    pub fn value(&self) -> String {
        toml::Value::from(self.items.clone()).to_string()
    }
}

/// Returns the document with the status line added, or `None` when there is nothing to write.
///
/// A `status_line` holding anything else is never overwritten. An empty list is refused,
/// because it hides the footer.
pub fn enable(document: &str, settings: &StatusLine) -> Result<Option<String>, KeyError> {
    if !settings.enabled {
        return Ok(None);
    }
    if settings.items.is_empty() || settings.items.iter().any(|item| item.trim().is_empty()) {
        return Err(KeyError::InvalidRequest);
    }
    add_key(document, KEY, &settings.value())
}

/// Returns the document without the `written` status line, or `None` when the key is gone.
pub fn disable(document: &str, written: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, KEY, written)
}
