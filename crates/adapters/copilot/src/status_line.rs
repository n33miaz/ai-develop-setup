//! The `footer.showContextWindow` key of this tool's `settings.json`, edited as text: no file is
//! opened here.
//!
//! It is a boolean that shows the built-in context window item in the status line. The `footer`
//! row of the user settings table lists it:
//! <https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference>.
//! The same page allows comments in the file; the shared editor takes strict JSON only, so a
//! commented file is refused as unreadable.

use ads_core::settings_key::{KeyError, add_key, remove_key};
use serde::Deserialize;

const DEFAULTS: &str = include_str!("../../../../defaults/copilot-status-line.toml");
const KEY: &[&str] = &["footer", "showContextWindow"];
const VALUE: &str = "true";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub enabled: bool,
}

impl Default for StatusLine {
    fn default() -> Self {
        toml::from_str(DEFAULTS).expect("embedded status line defaults")
    }
}

/// Returns the document with the item turned on, or `None` when there is nothing to write.
///
/// A key holding anything else, `false` included, is never overwritten. `None` also means the
/// user already had it on, so call [`disable`] only after `Some`.
pub fn enable(document: &str, settings: &StatusLine) -> Result<Option<String>, KeyError> {
    if !settings.enabled {
        return Ok(None);
    }
    add_key(document, KEY, VALUE)
}

/// Returns the document without the key, or `None` when it is gone.
///
/// The key goes only while it still holds `true`; an emptied `footer` object stays.
pub fn disable(document: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, KEY, VALUE)
}
