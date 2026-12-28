//! Adds the machine fact sheet to the text a launched session receives.
//!
//! Pure: the caller reads the sheet and delivers the text. `tools/machine_facts.py compose` follows
//! the same rules; both are tested against `tests/golden/machine-facts.json`.

use std::fmt;

use serde::Deserialize;

use crate::gate::AbsPath;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/machine-facts.toml");

/// Closes a sheet that was cut.
pub const OMITTED: &str = "(lines omitted: size cap)";

/// The mark of a cut sheet and its line break: a smaller cap could not even hold them.
pub const SMALLEST_CAP: usize = OMITTED.len() + 1;

/// How much of the sheet a session gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    /// Writes shell commands: gets the sheet itself.
    Executor,
    /// Mostly delegates: gets one line that says where the sheet is.
    Coordination,
}

/// A sheet the caller has read.
#[derive(Clone, Copy, Debug)]
pub struct Sheet<'a> {
    /// Absolute, because the session may work in another folder.
    pub path: &'a AbsPath,
    pub text: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyError {
    Parse(String),
    /// `sheet.max_bytes` is under [`SMALLEST_CAP`].
    MaxBytes(usize),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "invalid machine facts settings: {message}"),
            Self::MaxBytes(value) => {
                write!(
                    f,
                    "sheet.max_bytes must be at least {SMALLEST_CAP}, got {value}"
                )
            }
        }
    }
}

impl std::error::Error for PolicyError {}

/// The keys of `machine-facts.toml` used here. The others belong to the tools that share the file.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct MachineFactsPolicy {
    sheet: SheetSettings,
    prompt: PromptSettings,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct SheetSettings {
    max_bytes: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct PromptSettings {
    inject: bool,
}

impl MachineFactsPolicy {
    /// Reads `input` over the shipped defaults: an absent key keeps its default.
    pub fn from_toml(input: &str) -> Result<Self, PolicyError> {
        let mut settings = parse(DEFAULT_POLICY)?;
        let given = parse(input)?;
        for name in ["sheet", "prompt"] {
            let Some(value) = given.get(name) else {
                continue;
            };
            let table = value
                .as_table()
                .ok_or_else(|| PolicyError::Parse(format!("[{name}] must be a table")))?;
            if let Some(defaults) = settings.get_mut(name).and_then(toml::Value::as_table_mut) {
                defaults.extend(table.clone());
            }
        }
        let policy: Self = settings
            .try_into()
            .map_err(|error: toml::de::Error| PolicyError::Parse(error.message().to_owned()))?;
        if policy.sheet.max_bytes < SMALLEST_CAP {
            return Err(PolicyError::MaxBytes(policy.sheet.max_bytes));
        }
        Ok(policy)
    }

    /// `prompt` followed by the sheet, or by the line that points to it. The prompt comes back
    /// unchanged when the setting is off or when there is no sheet or an empty one.
    pub fn compose(&self, prompt: &str, kind: SessionKind, sheet: Option<Sheet<'_>>) -> String {
        let Some(Sheet { path, text }) = sheet.filter(|_| self.prompt.inject) else {
            return prompt.to_owned();
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text.is_empty() {
            return prompt.to_owned();
        }
        let block = match kind {
            SessionKind::Executor => capped(text, self.sheet.max_bytes),
            SessionKind::Coordination => format!(
                "Machine facts: read {path} before writing shell commands for this machine.\n"
            ),
        };
        let head = prompt.trim_end_matches(['\r', '\n']);
        if head.is_empty() {
            block
        } else {
            format!("{head}\n\n{block}")
        }
    }
}

fn parse(input: &str) -> Result<toml::Table, PolicyError> {
    toml::from_str(input)
        .map_err(|error: toml::de::Error| PolicyError::Parse(error.message().to_owned()))
}

/// Whole lines of `text` within `max_bytes`, with [`OMITTED`] at the end when any was left out.
fn capped(text: &str, max_bytes: usize) -> String {
    let whole: String = text.lines().flat_map(|line| [line, "\n"]).collect();
    if whole.len() <= max_bytes {
        return whole;
    }
    let mut kept = String::new();
    for line in whole.split_inclusive('\n') {
        if kept.len() + line.len() + SMALLEST_CAP > max_bytes {
            break;
        }
        kept.push_str(line);
    }
    kept + OMITTED + "\n"
}
