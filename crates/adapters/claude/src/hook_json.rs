//! Parses JSON whose texts may have been cut in the middle of a character.
//! The adapter of the other command-line tool compiles this same file.

use serde_json::Value;

/// Parses `json`. Only when that fails, half of a surrogate pair written as an escape
/// becomes the replacement character, and the text is parsed once more.
pub(crate) fn from_slice(json: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice(json).or_else(|_| serde_json::from_slice(&replace_halves(json)))
}

#[derive(PartialEq)]
enum Half {
    High,
    Low,
}

fn replace_halves(json: &[u8]) -> Vec<u8> {
    let mut fixed = json.to_vec();
    let mut at = 0;
    while at < json.len() {
        at += match half(json, at) {
            Some(Half::High) if half(json, at + 6) == Some(Half::Low) => 12,
            Some(_) => {
                fixed[at..at + 6].copy_from_slice(br"\ufffd");
                6
            }
            // Any other escape: the second byte may be a backslash that starts none.
            None if json[at] == b'\\' => 2,
            None => 1,
        };
    }
    fixed
}

/// Which half of a pair the escape at `at` is, if it is one.
fn half(json: &[u8], at: usize) -> Option<Half> {
    match json.get(at..at + 6)? {
        [b'\\', b'u', b'd' | b'D', third, rest @ ..] if rest.iter().all(u8::is_ascii_hexdigit) => {
            match third {
                b'8' | b'9' | b'a' | b'b' | b'A' | b'B' => Some(Half::High),
                b'c'..=b'f' | b'C'..=b'F' => Some(Half::Low),
                _ => None,
            }
        }
        _ => None,
    }
}
