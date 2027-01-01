//! Writes one key of an agent settings file, such as a status line, and takes it back: `plan_key`
//! shows the change and writes nothing; [`AgentSettings::apply`] writes it after a copy, with an
//! `Allowed` decision of the caller's gate.
//!
//! The edit itself is text to text, from `ads_core::settings_key` or the adapter of a tool. The
//! refusals of [`AgentSettings`] hold: never a login file nor a file in the folder of a tool.

use std::path::Path;

use ads_core::settings_key::KeyError;

use crate::compaction::{AgentSettings, Change, Error, Plan};
use crate::instructions;

impl AgentSettings {
    /// The plan for what `edit` makes of `file`; `None` from it means nothing to change.
    ///
    /// An edit that adds text is an [`Change::Enable`], one that takes text out an
    /// [`Change::Undo`]; any other is refused, so the rest of the file stays byte for byte.
    /// Undoing by the key keeps what was edited elsewhere since, unlike `plan_undo`.
    pub fn plan_key(
        &self,
        file: &Path,
        edit: impl FnOnce(&str) -> Result<Option<String>, KeyError>,
    ) -> Result<Plan, Error> {
        let (text, read) = self.load(file)?;
        let after = edit(&text)
            .map_err(Error::Key)?
            .unwrap_or_else(|| text.clone());
        let (change, added, removed) = if after == text {
            (Change::Unchanged, String::new(), String::new())
        } else if let Some(added) = inserted(&text, &after) {
            (Change::Enable, added, String::new())
        } else if let Some(removed) = inserted(&after, &text) {
            (Change::Undo, String::new(), removed)
        } else {
            return Err(Error::NotOneStretch);
        };
        self.files.check_size(after.as_bytes())?;
        if change != Change::Unchanged {
            self.check_copy_paths(file)?;
        }
        Ok(Plan {
            file: file.to_owned(),
            change,
            added,
            removed,
            reformats: false,
            read,
            before: instructions::sha(text.as_bytes()),
            after: after.into_bytes(),
        })
    }
}

/// The one stretch of text that turns `short` into `long`, without the white space around it.
fn inserted(short: &str, long: &str) -> Option<String> {
    let size = long.len().checked_sub(short.len())?;
    let mut start: usize = short
        .chars()
        .zip(long.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    if short[start..] != *long.get(start + size..)? {
        return None;
    }
    // `{"a"` may have gained `new": 1, "` or `"new": 1, `: go back to where a member or line starts.
    while let Some(last) = long[..start].chars().next_back() {
        let lead = long[..start].trim_end_matches([' ', '\t']);
        let stretch = &long[start..start + size];
        if stretch.starts_with(',') || lead.ends_with(['{', ',', '\n']) || !stretch.ends_with(last)
        {
            break;
        }
        start -= last.len_utf8();
    }
    Some(long[start..start + size].trim().to_owned())
}
