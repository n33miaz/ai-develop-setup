//! Context budget line built from the JSON a CLI feeds its status line command.
//!
//! Only the numbers in that JSON are used: no path in it is ever opened.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::sync::mpsc;
use std::time::Duration;

use ads_core::handoff_budget::{DEFAULT_POLICY, HandoffBudget};
use serde::Deserialize;
use serde_json::Value;

const DEFAULTS: &str = include_str!("../../../../defaults/status-line.toml");
const MAX_MODEL_CHARS: usize = 40;
const MIN_BUDGET_TOKENS: u64 = 1000;
const MIN_READ_DEADLINE_MS: u64 = 1;

#[derive(Deserialize)]
struct Defaults {
    role: String,
    language: String,
    max_input_bytes: u64,
    read_deadline_ms: u64,
    text: BTreeMap<String, Text>,
}

#[derive(Deserialize, Clone)]
struct Text {
    context: String,
    remaining: String,
    over: String,
}

#[derive(Clone, Copy)]
enum Limit {
    Switch(u64),
    /// The role only has a warning threshold, so the line never mentions a switch.
    Warn(u64),
}

/// Budget and language of the line, and the bounds of its input.
pub struct Settings {
    /// `None` when the handoff budget policy gives no usable limit: nothing is printed.
    limit: Option<Limit>,
    text: Text,
    max_input_bytes: u64,
    read_deadline: Duration,
}

impl Settings {
    /// Reads `--role <name>`, `--budget-tokens <n>`, `--language <tag>` and
    /// `--read-deadline-ms <n>` over the shipped defaults and handoff budget policy.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        Self::with_policy(DEFAULT_POLICY, args)
    }

    /// Same as [`Settings::from_args`], with the handoff budget policy given as TOML.
    pub fn with_policy(
        policy: &str,
        args: impl IntoIterator<Item = String>,
    ) -> Result<Self, String> {
        let mut defaults: Defaults = toml::from_str(DEFAULTS).map_err(|e| e.to_string())?;
        let mut role = None;
        let mut budget_tokens = None;
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--role" => role = Some(value),
                "--budget-tokens" => {
                    let tokens: u64 = value
                        .parse()
                        .map_err(|_| format!("invalid token budget: {value}"))?;
                    budget_tokens = Some(tokens);
                }
                "--language" => defaults.language = value,
                "--read-deadline-ms" => {
                    defaults.read_deadline_ms = value
                        .parse()
                        .map_err(|_| format!("invalid read deadline: {value}"))?;
                }
                _ => return Err(format!("unknown option: {flag}")),
            }
        }
        if budget_tokens.is_some_and(|tokens| tokens < MIN_BUDGET_TOKENS) {
            return Err(format!(
                "the token budget must be at least {MIN_BUDGET_TOKENS}"
            ));
        }
        if defaults.read_deadline_ms < MIN_READ_DEADLINE_MS {
            return Err(format!(
                "the read deadline must be at least {MIN_READ_DEADLINE_MS} ms"
            ));
        }
        let policy_limit = policy_limit(policy, role.as_deref(), &defaults.role)?;
        let text = defaults
            .text
            .remove(&defaults.language)
            .ok_or_else(|| format!("unsupported language: {}", defaults.language))?;
        Ok(Self {
            limit: budget_tokens.map(Limit::Switch).or(policy_limit),
            text,
            max_input_bytes: defaults.max_input_bytes,
            read_deadline: Duration::from_millis(defaults.read_deadline_ms),
        })
    }

    /// Reads the input within the shipped size limit and the deadline.
    pub fn read(&self, input: impl Read + Send + 'static) -> Option<Vec<u8>> {
        read_within(input, self.max_input_bytes, self.read_deadline)
    }
}

/// Returns the whole input, or `None` when it is above `max_bytes`, fails or does not end in time.
///
/// What passes `max_bytes` is read and discarded, so that the tool can finish writing it.
/// A read that never ends keeps its thread, so this is only for a process about to exit.
pub fn read_within(
    mut input: impl Read + Send + 'static,
    max_bytes: u64,
    deadline: Duration,
) -> Option<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            // One byte past the limit tells a cut input from one that fits.
            let read = input
                .by_ref()
                .take(max_bytes.saturating_add(1))
                .read_to_end(&mut bytes);
            let fits = read.is_ok() && bytes.len() as u64 <= max_bytes;
            if !fits {
                let _ = io::copy(&mut input, &mut io::sink());
            }
            let _ = sender.send(fits.then_some(bytes));
        })
        .ok()?;
    receiver.recv_timeout(deadline).ok()?
}

/// An unknown requested role is an option error; a policy that cannot be used is not.
fn policy_limit(
    policy: &str,
    requested: Option<&str>,
    default_role: &str,
) -> Result<Option<Limit>, String> {
    let Ok(policy) = HandoffBudget::from_toml(policy) else {
        return Ok(None);
    };
    let Some(budget) = policy.role(requested.unwrap_or(default_role)) else {
        return requested.map_or(Ok(None), |role| Err(format!("unknown role: {role}")));
    };
    let (tokens, limit) = match budget.switch_tokens() {
        Some(tokens) => (tokens, Limit::Switch(tokens)),
        None => (budget.warn_tokens(), Limit::Warn(budget.warn_tokens())),
    };
    Ok((tokens >= MIN_BUDGET_TOKENS).then_some(limit))
}

/// Returns the line, or `None` when the input shape or the limit is unknown.
pub fn render(input: &[u8], settings: &Settings) -> Option<String> {
    let limit = settings.limit?;
    // PowerShell may prefix piped text with a byte order mark.
    let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    let status: Value = serde_json::from_slice(input).ok()?;
    let used = used_tokens(status.get("context_window")?)?;
    let (Limit::Switch(budget) | Limit::Warn(budget)) = limit;
    let text = &settings.text;
    let context = text
        .context
        .replace("{used}", &(used / 1000).to_string())
        .replace("{budget}", &(budget / 1000).to_string());
    let switch = match limit {
        Limit::Warn(_) => None,
        // Rounded up, so it never reads 0k while tokens are left.
        Limit::Switch(_) if used < budget => Some(
            text.remaining
                .replace("{left}", &(budget - used).div_ceil(1000).to_string()),
        ),
        Limit::Switch(_) => Some(text.over.clone()),
    };
    let parts: Vec<String> = [model_name(&status), Some(context), switch]
        .into_iter()
        .flatten()
        .collect();
    Some(parts.join(" | "))
}

fn used_tokens(window: &Value) -> Option<u64> {
    let usage = window.get("current_usage");
    if let Some(tokens) = usage.and_then(Value::as_u64) {
        return Some(tokens);
    }
    // Output tokens stay out, matching how `used_percentage` is defined.
    if let Some(usage) = usage.filter(|u| reported(u, "input_tokens").is_some()) {
        let mut total = 0_u64;
        for key in [
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ] {
            if let Some(value) = reported(usage, key) {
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

/// A `null` field means the CLI has no value for it, the same as leaving it out.
fn reported<'a>(usage: &'a Value, key: &str) -> Option<&'a Value> {
    usage.get(key).filter(|value| !value.is_null())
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
