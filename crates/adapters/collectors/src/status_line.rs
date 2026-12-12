//! Context budget line built from the JSON a CLI feeds its status line command.
//!
//! Only the numbers in that JSON are used: no path in it is ever opened.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

const DEFAULTS: &str = include_str!("../../../../defaults/status-line.toml");
const MAX_MODEL_CHARS: usize = 40;

#[derive(Deserialize)]
struct Defaults {
    budget_tokens: u64,
    language: String,
    text: BTreeMap<String, Text>,
}

#[derive(Deserialize, Clone)]
struct Text {
    context: String,
    remaining: String,
    over: String,
}

/// Budget and language of the line.
pub struct Settings {
    budget_tokens: u64,
    text: Text,
}

impl Settings {
    /// Reads `--budget-tokens <n>` and `--language <tag>` over the shipped defaults.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut defaults: Defaults = toml::from_str(DEFAULTS).map_err(|e| e.to_string())?;
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--budget-tokens" => {
                    defaults.budget_tokens = value
                        .parse()
                        .map_err(|_| format!("invalid token budget: {value}"))?;
                }
                "--language" => defaults.language = value,
                _ => return Err(format!("unknown option: {flag}")),
            }
        }
        if defaults.budget_tokens < 1000 {
            return Err("the token budget must be at least 1000".to_owned());
        }
        let text = defaults
            .text
            .remove(&defaults.language)
            .ok_or_else(|| format!("unsupported language: {}", defaults.language))?;
        Ok(Self {
            budget_tokens: defaults.budget_tokens,
            text,
        })
    }
}

/// Returns the line, or `None` when the input shape is unknown.
pub fn render(input: &[u8], settings: &Settings) -> Option<String> {
    // PowerShell may prefix piped text with a byte order mark.
    let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    let status: Value = serde_json::from_slice(input).ok()?;
    let used = used_tokens(status.get("context_window")?)? / 1000;
    let budget = settings.budget_tokens / 1000;
    let text = &settings.text;
    let context = text
        .context
        .replace("{used}", &used.to_string())
        .replace("{budget}", &budget.to_string());
    let switch = if used < budget {
        text.remaining
            .replace("{left}", &(budget - used).to_string())
    } else {
        text.over.clone()
    };
    Some(match model_name(&status) {
        Some(model) => format!("{model} | {context} | {switch}"),
        None => format!("{context} | {switch}"),
    })
}

fn used_tokens(window: &Value) -> Option<u64> {
    let usage = window.get("current_usage");
    if let Some(tokens) = usage.and_then(Value::as_u64) {
        return Some(tokens);
    }
    // Output tokens stay out, matching how `used_percentage` is defined.
    if let Some(usage) = usage.filter(|u| u.get("input_tokens").is_some()) {
        let mut total = 0_u64;
        for key in [
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ] {
            if let Some(value) = usage.get(key) {
                total = total.checked_add(value.as_u64()?)?;
            }
        }
        return Some(total);
    }
    let percentage = window.get("used_percentage")?.as_f64()?;
    let size = window.get("context_window_size")?.as_u64()?;
    if !(0.0..=100.0).contains(&percentage) || size == 0 {
        return None;
    }
    Some((percentage / 100.0 * size as f64).round() as u64)
}

fn model_name(status: &Value) -> Option<String> {
    let name: String = status
        .get("model")?
        .get("display_name")?
        .as_str()?
        .chars()
        // The name reaches a terminal: no escape sequences or line breaks.
        .filter(|c| !c.is_control())
        .take(MAX_MODEL_CHARS)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}
