//! Neutral event of the optional session recorder, with its redaction and cut.

use std::{borrow::Cow, fmt};

use ads_contracts::CommonTimestampV1;

use crate::memory_layers::{Capture, CaptureEvent};

/// What replaces a secret.
pub const MARK: &str = "[redacted]";

/// What a tool adapter reports, before any decision to record it.
pub struct MemoryEvent {
    pub tool: String,
    pub session_id: String,
    pub kind: CaptureEvent,
    pub time: CommonTimestampV1,
    pub folder: String,
    pub title: String,
    pub body: String,
}

// Only the kind: the other fields may hold content or come from outside.
impl fmt::Debug for MemoryEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryEvent")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl MemoryEvent {
    /// Applies `capture.redact` to the title and the body, then
    /// `capture.max_body_bytes` to the body. Returns the bytes left out.
    pub fn clean(&mut self, capture: &Capture) -> usize {
        // Redaction first: half of a secret split by the cut has no known shape.
        if capture.redact {
            for text in [&mut self.title, &mut self.body] {
                if let Cow::Owned(clean) = redact(text) {
                    *text = clean;
                }
            }
        }
        let Cut { text, left_out } = cut(&self.body, capture.max_body_bytes as usize);
        let kept = text.len();
        self.body.truncate(kept);
        left_out
    }
}

/// The start of a text and how many bytes were left out; zero means it is whole.
pub struct Cut<'a> {
    pub text: &'a str,
    pub left_out: usize,
}

/// Keeps at most `max` bytes, never splitting a character.
pub fn cut(text: &str, max: usize) -> Cut<'_> {
    let kept = text.floor_char_boundary(max);
    Cut {
        text: &text[..kept],
        left_out: text.len() - kept,
    }
}

/// Tokens known by their prefix, with the fewest bytes that follow it. The last
/// field asks for a word start and a digit, for prefixes found in ordinary text.
const PREFIXES: &[(&str, usize, bool)] = &[
    ("AGE-SECRET-KEY-1", 20, false),
    ("AIza", 30, false),
    ("AKIA", 16, false),
    ("ASIA", 16, false),
    ("GOCSPX-", 20, false),
    ("SG.", 20, true),
    ("dop_v1_", 20, false),
    ("eyJ", 17, true),
    ("gho_", 20, false),
    ("ghp_", 20, false),
    ("ghr_", 20, false),
    ("ghs_", 20, false),
    ("ghu_", 20, false),
    ("github_pat_", 20, false),
    ("glpat-", 16, false),
    ("hf_", 30, true),
    ("npm_", 30, true),
    ("pypi-AgE", 16, false),
    ("rk_live_", 16, false),
    ("rk_test_", 16, false),
    ("shpat_", 20, false),
    ("sk-", 20, true),
    ("sk_live_", 16, false),
    ("sk_test_", 16, false),
    ("whsec_", 16, false),
    ("xapp-", 16, false),
    ("xoxa-", 10, false),
    ("xoxb-", 10, false),
    ("xoxe-", 10, false),
    ("xoxp-", 10, false),
    ("xoxr-", 10, false),
    ("xoxs-", 10, false),
    ("ya29.", 20, false),
];

/// Whether a prefix starts with each byte; most positions of a text stop here.
const PREFIX_STARTS: [bool; 256] = {
    let mut starts = [false; 256];
    let mut index = 0;
    while index < PREFIXES.len() {
        starts[PREFIXES[index].0.as_bytes()[0] as usize] = true;
        index += 1;
    }
    starts
};

/// Endings of the names whose value is a secret, without case, `_`, `-` or space.
const NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "senha",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "accountkey",
    "privatekey",
    "secretkey",
    "credential",
    "credentials",
    "authorization",
];

/// Bytes inspected around a candidate, so that a failed match has a fixed cost.
const WINDOW: usize = 64;

/// Replaces secrets of a known shape by [`MARK`], in one pass over the text. When
/// in doubt about where a secret ends, it takes more text rather than less.
pub fn redact(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut clean = String::new();
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        let Some((start, mut end)) = secret_at(bytes, at) else {
            at += 1;
            continue;
        };
        // A value may hold the first line of a private key; the key ends later.
        let begin = bytes[start..end]
            .windows(10)
            .rposition(|part| part == b"-----BEGIN");
        if let Some(key_end) = begin.and_then(|begin| private_key(bytes, start + begin)) {
            end = end.max(key_end);
        }
        clean.push_str(&text[copied..start]);
        clean.push_str(MARK);
        (copied, at) = (end, end);
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    clean.push_str(&text[copied..]);
    Cow::Owned(clean)
}

/// The secret that `at` starts or announces. Every match ends after `at`, and
/// both ends touch an ASCII byte or the end of the text.
fn secret_at(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    match bytes[at] {
        b'-' => private_key(bytes, at)
            .map(|end| (at, end))
            .or_else(|| flag_value(bytes, at)),
        b':' | b'=' => url_password(bytes, at).or_else(|| assigned_value(bytes, at)),
        b'b' | b'B' => bearer(bytes, at),
        first if PREFIX_STARTS[usize::from(first)] => prefixed(bytes, at).map(|end| (at, end)),
        _ => None,
    }
}

/// `-----BEGIN ... PRIVATE KEY-----` up to its end line, or up to the end of the text.
fn private_key(bytes: &[u8], at: usize) -> Option<usize> {
    let label = at + 11;
    if !bytes[at..].starts_with(b"-----BEGIN ") {
        return None;
    }
    let dashes = find(window(bytes, label), b"-----")?;
    find(&bytes[label..label + dashes], b"PRIVATE KEY")?;
    let body = label + dashes + 5;
    let Some(closing) = find(&bytes[body..], b"-----END ") else {
        return Some(bytes.len());
    };
    let closing = body + closing + 9;
    Some(find(window(bytes, closing), b"-----").map_or(bytes.len(), |dashes| closing + dashes + 5))
}

fn prefixed(bytes: &[u8], at: usize) -> Option<usize> {
    let rest = &bytes[at..];
    let (prefix, min, strict) = PREFIXES
        .iter()
        .find(|(prefix, ..)| rest.starts_with(prefix.as_bytes()))?;
    let tail = &rest[prefix.len()..];
    let head = tail.get(..*min)?;
    let upper = |b: &u8| b.is_ascii_uppercase() || b.is_ascii_digit();
    if !head.iter().all(token_byte)
        || (matches!(*prefix, "AKIA" | "ASIA") && !head.iter().all(upper))
        || (*strict && !(starts_word(bytes, at) && has_digit(tail)))
    {
        return None;
    }
    Some(token_end(bytes, at + prefix.len()))
}

/// `Bearer <token>` outside a header.
fn bearer(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let word = bytes.get(at..at + 7)?;
    if !word.eq_ignore_ascii_case(b"bearer ") || !starts_word(bytes, at) {
        return None;
    }
    let start = at + 7;
    let end = token_end(bytes, start);
    (end - start >= 16 && has_digit(&bytes[start..end])).then_some((start, end))
}

/// The password of `scheme://user:password@host`.
fn url_password(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let rest = bytes[at..].strip_prefix(b"://")?;
    let authority = until(rest, |b| {
        b == b'/' || b.is_ascii_whitespace() || is_quote(b)
    });
    let host = authority.iter().rposition(|b| *b == b'@')?;
    let colon = authority[..host].iter().position(|b| *b == b':')?;
    (colon + 1 < host).then_some((at + 3 + colon + 1, at + 3 + host))
}

/// `--password value`; the form with `=` is an assignment.
fn flag_value(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    if !bytes[at..].starts_with(b"--") {
        return None;
    }
    let name = until(window(bytes, at + 2), |b| {
        !b.is_ascii_alphanumeric() && b != b'-' && b != b'_'
    });
    let after = at + 2 + name.len();
    let start = skip_blanks(bytes, after);
    if start == after || bytes.get(start) == Some(&b'-') || !names_secret(name) {
        return None;
    }
    value(bytes, start, false)
}

/// `name=value` and `name: value`, with or without quotes, also inside escaped JSON.
fn assigned_value(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    if bytes[at] == b':' && (bytes.get(at + 1) == Some(&b':') || bytes[..at].ends_with(b":")) {
        return None;
    }
    let mut name = bytes[..at].trim_ascii_end();
    if let [rest @ .., b']'] = name {
        name = rest;
    }
    if let [rest @ .., quote] = name
        && is_quote(*quote)
    {
        name = &rest[..rest.len() - backslashes(rest)];
    }
    let ends_with = |end: &[u8]| {
        name.len() >= end.len() && name[name.len() - end.len()..].eq_ignore_ascii_case(end)
    };
    let cookie = bytes[at] == b':' && ends_with(b"cookie");
    // A bare PWD is the current folder.
    if !cookie && !names_secret(name) && !ends_with(b"_pwd") && !ends_with(b";pwd") {
        return None;
    }
    // `:=`, `==` and `=>` are one separator.
    let mut after = at + 1;
    while after < at + 3 && matches!(bytes.get(after), Some(b'=' | b'>')) {
        after += 1;
    }
    let start = skip_blanks(bytes, after);
    if cookie && bytes.get(start).is_some_and(|b| !is_quote(*b)) {
        let line = until(&bytes[start..], |b| b == b'\n' || is_quote(b));
        return (!line.is_empty()).then_some((start, start + line.len()));
    }
    value(bytes, start, start > after)
}

/// The value that starts at `start`. A loose one follows a blank, as words do in
/// prose and types do in code, so it needs eight bytes or a digit.
fn value(bytes: &[u8], start: usize, loose: bool) -> Option<(usize, usize)> {
    let slashes = until(&bytes[start..], |b| b != b'\\').len();
    if bytes.get(start + slashes).is_some_and(|b| is_quote(*b)) {
        return quoted(bytes, start, slashes);
    }
    let word_end = |from: usize| {
        let ends = |b: u8| b.is_ascii_whitespace() || is_quote(b) || b == b'&';
        from + until(&bytes[from..], ends).len()
    };
    let mut end = word_end(start);
    let scheme = &bytes[start..end];
    if [&b"bearer"[..], b"basic", b"token", b"apikey"]
        .iter()
        .any(|name| scheme.eq_ignore_ascii_case(name))
    {
        end = word_end(skip_blanks(bytes, end));
    }
    if bytes.get(end).is_some_and(|b| is_quote(*b)) {
        let slashes = backslashes(&bytes[start..end]);
        end -= slashes;
        // `b"..."` and `String::from("...")`: the secret is inside the quotes.
        let literal = matches!(&bytes[start..end], [.., b'('] | [b'b' | b'f' | b'r' | b'u']);
        if literal && let Some(inside) = quoted(bytes, end, slashes) {
            return Some(inside);
        }
    }
    let found = &bytes[start..end];
    let long_enough = !loose || found.len() >= 8 || found.iter().any(u8::is_ascii_digit);
    (!found.is_empty() && long_enough).then_some((start, end))
}

/// The inside of quotes opened after `slashes` backslashes at `at`, up to the
/// quote that closes them or the end of the line.
fn quoted(bytes: &[u8], at: usize, slashes: usize) -> Option<(usize, usize)> {
    let quote = bytes[at + slashes];
    let mut start = at + slashes + 1;
    if bytes[start..].starts_with(&[quote, quote]) {
        start += 2;
    }
    let mut run = 0;
    let mut end = start;
    while let Some(&b) = bytes.get(end).filter(|b| **b != b'\n') {
        if b == quote && slashes == 0 && run % 2 == 0 {
            break;
        }
        if b == quote && slashes > 0 && run <= slashes {
            end -= run;
            break;
        }
        run = if b == b'\\' { run + 1 } else { 0 };
        end += 1;
    }
    (end > start).then_some((start, end))
}

/// Whether the text ends with one of [`NAMES`].
fn names_secret(text: &[u8]) -> bool {
    let near = &text[text.len().saturating_sub(WINDOW)..];
    let mut letters = near
        .iter()
        .rev()
        .filter(|b| !matches!(b, b'_' | b'-' | b' '))
        .map(u8::to_ascii_lowercase);
    let mut end = [0; 13];
    for slot in end.iter_mut().rev() {
        *slot = letters.next().unwrap_or(0);
    }
    NAMES.iter().any(|name| end.ends_with(name.as_bytes()))
}

/// Whether a word starts at `at`, also right after an escaped line break or tab.
fn starts_word(bytes: &[u8], at: usize) -> bool {
    match &bytes[..at] {
        [.., b'\\', b'n' | b'r' | b't'] => true,
        [.., before] => !before.is_ascii_alphanumeric(),
        [] => true,
    }
}

fn token_byte(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// End of the token that starts at `from`, without the period of a sentence.
fn token_end(bytes: &[u8], from: usize) -> usize {
    let token = until(&bytes[from..], |b| !token_byte(&b));
    let dots = token.iter().rev().take_while(|b| **b == b'.').count();
    from + token.len() - dots
}

fn has_digit(text: &[u8]) -> bool {
    until(window(text, 0), |b| !token_byte(&b))
        .iter()
        .any(u8::is_ascii_digit)
}

fn is_quote(b: u8) -> bool {
    matches!(b, b'"' | b'\'' | b'`')
}

/// Number of backslashes at the end of the text.
fn backslashes(text: &[u8]) -> usize {
    text.iter().rev().take_while(|b| **b == b'\\').count()
}

fn skip_blanks(bytes: &[u8], from: usize) -> usize {
    from + until(&bytes[from..], |b| b != b' ' && b != b'\t').len()
}

fn until(bytes: &[u8], stop: impl Fn(u8) -> bool) -> &[u8] {
    let end = bytes.iter().position(|b| stop(*b));
    &bytes[..end.unwrap_or(bytes.len())]
}

fn window(bytes: &[u8], from: usize) -> &[u8] {
    &bytes[from..bytes.len().min(from + WINDOW)]
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|part| part == what)
}
