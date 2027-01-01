//! The text a remote device signs to command this machine (ADR 0023).
//!
//! Only the text: checking the signature, nonce, counter and expiry is up to the caller.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

/// First line of the text. Keeps a signature over a command from counting for anything else.
const HEADER: &str = "ads.remote-command/1\n";

/// Largest integer every JSON reader keeps exact, the browser included.
const MAX_INTEGER: u64 = (1 << 53) - 1;

/// Why a command has no text to sign. Carries nothing of the command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SigningTextError {
    /// Not a command envelope of remote origin with its `remote` block.
    NotRemote,
    /// A fraction or an integer beyond 2^53 - 1, which the two sides could write differently.
    UnsupportedNumber,
    /// The value does not serialize to JSON.
    NotJson,
}

impl fmt::Display for SigningTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotRemote => "the command is not of remote origin",
            Self::UnsupportedNumber => "the command has a number that cannot be signed",
            Self::NotJson => "the command is not JSON",
        })
    }
}

impl std::error::Error for SigningTextError {}

/// The canonical serialization of `command` (`contracts/README.md`): everything but the
/// signature. Pass the same value that will be executed, never a separate reading of the message.
pub fn signing_text<T: Serialize>(command: &T) -> Result<String, SigningTextError> {
    let mut command = serde_json::to_value(command).map_err(|_| SigningTextError::NotJson)?;
    let meta = command
        .pointer_mut("/params/_meta")
        .filter(|meta| meta["origin"] == "remote")
        .ok_or(SigningTextError::NotRemote)?;
    meta.get_mut("remote")
        .and_then(Value::as_object_mut)
        .ok_or(SigningTextError::NotRemote)?
        .remove("signature");

    let mut text = HEADER.to_owned();
    write_canonical(&command, &mut text)?;
    Ok(text)
}

/// Sorts the keys itself: a `Value` keeps insertion order once any crate in the build turns on
/// `serde_json/preserve_order`.
fn write_canonical(value: &Value, out: &mut String) -> Result<(), SigningTextError> {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_unstable_by_key(|(key, _)| *key);
            out.push('{');
            for (at, (key, item)) in entries.into_iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                write_text(key, out);
                out.push(':');
                write_canonical(item, out)?;
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                write_canonical(item, out)?;
            }
            out.push(']');
        }
        Value::String(text) => write_text(text, out),
        Value::Number(number) => {
            let exact = number
                .as_i64()
                .map(i64::unsigned_abs)
                .or_else(|| number.as_u64())
                .is_some_and(|size| size <= MAX_INTEGER);
            if !exact {
                return Err(SigningTextError::UnsupportedNumber);
            }
            out.push_str(&number.to_string());
        }
        Value::Bool(_) | Value::Null => out.push_str(&value.to_string()),
    }
    Ok(())
}

fn write_text(text: &str, out: &mut String) {
    out.push_str(&serde_json::to_string(text).expect("text is always JSON"));
}
