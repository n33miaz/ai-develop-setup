//! Adds one key to a JSON settings document and takes it back, keeping every other byte.
//!
//! Text in, text out: nothing here reads or writes a file.

use std::ops::Range;

use serde_json::Value;

const BOM: char = '\u{feff}';

/// Why a document was left alone. No variant carries any of its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// The document is not strict JSON with an object at the top, or not valid TOML.
    Unreadable,
    /// A key on the path appears twice.
    DuplicateKey,
    /// A parent of the key holds something other than an object (a table, in TOML).
    NotAnObject,
    /// The key holds a value other than the expected one.
    ForeignValue,
    /// The path or the value cannot be used in this format.
    InvalidRequest,
    /// Adding or removing whole lines cannot make the change (TOML inline tables).
    UnsupportedLayout,
}

/// Returns the document with `path` set to `value`, or `None` when it already holds that value.
///
/// Missing parents are created. A key that holds anything else is never overwritten.
pub fn add_key(document: &str, path: &[&str], value: &str) -> Result<Option<String>, KeyError> {
    let wanted = parse(value).ok_or(KeyError::InvalidRequest)?;
    match find(document, path)? {
        Found::Value(span) if parse(&document[span.clone()]) == Some(wanted) => Ok(None),
        Found::Value(_) => Err(KeyError::ForeignValue),
        Found::Missing { open, depth } => {
            let mut member = value.trim().to_owned();
            for (level, key) in path.iter().enumerate().skip(depth).rev() {
                member = format!("{}: {member}", Value::from(*key));
                if level > depth {
                    member = format!("{{{member}}}");
                }
            }
            let rest = &document[open + 1..];
            let indent = &rest[..rest.len() - rest.trim_start().len()];
            if !rest.trim_start().starts_with('}') {
                member = format!("{indent}{member},");
            }
            Ok(Some(format!("{}{member}{rest}", &document[..=open])))
        }
    }
}

/// Returns the document without `path`, or `None` when the key is not there.
///
/// The key goes only while it still holds `written`. Parents stay, even when left empty.
pub fn remove_key(
    document: &str,
    path: &[&str],
    written: &str,
) -> Result<Option<String>, KeyError> {
    let expected = parse(written).ok_or(KeyError::InvalidRequest)?;
    let span = match find(document, path)? {
        Found::Missing { .. } => return Ok(None),
        Found::Value(span) if parse(&document[span.clone()]) == Some(expected) => span,
        Found::Value(_) => return Err(KeyError::ForeignValue),
    };
    let bytes = document.as_bytes();
    let after = skip_space(bytes, span.end);
    // The value starts after `"key" :`, so the delimiter is found from the members before it.
    let delimiter = delimiter_before(bytes, span.start);
    let cut = if bytes[after] == b',' {
        delimiter + 1..after + 1
    } else if bytes[delimiter] == b',' {
        delimiter..span.end
    } else {
        delimiter + 1..span.end
    };
    Ok(Some(format!(
        "{}{}",
        &document[..cut.start],
        &document[cut.end..]
    )))
}

enum Found {
    Value(Range<usize>),
    /// The object opened at `open` has no `path[depth]`.
    Missing {
        open: usize,
        depth: usize,
    },
}

fn parse(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// Walks `path` through a document already known to be valid JSON.
fn find(document: &str, path: &[&str]) -> Result<Found, KeyError> {
    let body = document.strip_prefix(BOM).unwrap_or(document);
    if !parse(body).is_some_and(|value| value.is_object()) || path.is_empty() {
        return Err(if path.is_empty() {
            KeyError::InvalidRequest
        } else {
            KeyError::Unreadable
        });
    }
    let bytes = document.as_bytes();
    let mut open = skip_space(bytes, document.len() - body.len());
    for (depth, wanted) in path.iter().enumerate() {
        let mut found = None;
        let mut at = skip_space(bytes, open + 1);
        while bytes[at] != b'}' {
            let key_end = skip_string(bytes, at);
            let key: String =
                serde_json::from_str(&document[at..key_end]).map_err(|_| KeyError::Unreadable)?;
            let start = skip_space(bytes, skip_space(bytes, key_end) + 1);
            let end = skip_value(bytes, start);
            if key == *wanted && found.replace(start..end).is_some() {
                return Err(KeyError::DuplicateKey);
            }
            at = skip_space(bytes, end);
            if bytes[at] == b',' {
                at = skip_space(bytes, at + 1);
            }
        }
        let Some(span) = found else {
            return Ok(Found::Missing { open, depth });
        };
        if depth + 1 == path.len() {
            return Ok(Found::Value(span));
        }
        if bytes[span.start] != b'{' {
            return Err(KeyError::NotAnObject);
        }
        open = span.start;
    }
    Err(KeyError::InvalidRequest)
}

/// Position of the `{` or `,` before the member whose value starts at `value`.
fn delimiter_before(bytes: &[u8], value: usize) -> usize {
    let colon = back_over_space(bytes, value);
    let mut quote = back_over_space(bytes, colon);
    // An opening quote is the first one back that no odd run of backslashes escapes.
    while quote > 0 {
        quote -= 1;
        let escapes = bytes[..quote]
            .iter()
            .rev()
            .take_while(|byte| **byte == b'\\')
            .count();
        if bytes[quote] == b'"' && escapes % 2 == 0 {
            break;
        }
    }
    back_over_space(bytes, quote)
}

/// Position of the last byte before `end` that is not JSON white space.
fn back_over_space(bytes: &[u8], end: usize) -> usize {
    let mut at = end - 1;
    while at > 0 && is_space(bytes[at]) {
        at -= 1;
    }
    at
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && is_space(bytes[at]) {
        at += 1;
    }
    at
}

fn skip_string(bytes: &[u8], mut at: usize) -> usize {
    at += 1;
    while bytes[at] != b'"' {
        at += if bytes[at] == b'\\' { 2 } else { 1 };
    }
    at + 1
}

fn skip_value(bytes: &[u8], mut at: usize) -> usize {
    let mut open = 0_usize;
    loop {
        match bytes[at] {
            b'"' => at = skip_string(bytes, at),
            b'{' | b'[' => {
                open += 1;
                at += 1;
            }
            b'}' | b']' if open > 0 => {
                open -= 1;
                at += 1;
            }
            b',' | b'}' | b']' if open == 0 => return at,
            byte if open == 0 && is_space(byte) => return at,
            _ => at += 1,
        }
        if open == 0 && matches!(bytes[at - 1], b'"' | b'}' | b']') {
            return at;
        }
    }
}
