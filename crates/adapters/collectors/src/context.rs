//! Context measurement read from the JSON a CLI feeds its status line command.
//!
//! Only the numbers in that JSON are used: no path in it is ever opened.

use std::num::NonZeroU64;

use ads_core::handoff::ContextUsage;
use serde_json::Value;

/// Used and total tokens of the context window, or `None` when the status lacks either of them.
pub fn context_usage(input: &[u8]) -> Option<ContextUsage> {
    let status = status(input)?;
    let window = status.get("context_window")?;
    Some(ContextUsage {
        used: used_tokens(window)?,
        capacity: NonZeroU64::new(window.get("context_window_size")?.as_u64()?)?,
    })
}

pub(crate) fn status(input: &[u8]) -> Option<Value> {
    // PowerShell may prefix piped text with a byte order mark.
    let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    serde_json::from_slice(input).ok()
}

pub(crate) fn used_tokens(window: &Value) -> Option<u64> {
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
        // A request always has input, so zeros mean the CLI has no measurement yet.
        return (total > 0).then_some(total);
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
