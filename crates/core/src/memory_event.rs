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

/// What follows a prefix, by the alphabet of its issuer. `Mixed` and `Letters`
/// belong to prefixes found in ordinary text, so they also ask for a word start.
#[derive(Clone, Copy, PartialEq)]
enum Tail {
    /// Letters, digits, `_`, `-` and `.`.
    Any,
    /// The same, with a digit or with both cases.
    Mixed,
    /// Letters and digits only; a digit is not certain.
    Letters,
    /// Capital letters and digits only.
    Upper,
    /// Also `+`, `/`, `~` and `=`.
    Base64,
}

/// Tokens known by their prefix, with the fewest bytes that follow it.
const PREFIXES: &[(&str, usize, Tail)] = &[
    ("AGE-SECRET-KEY-1", 20, Tail::Any),
    ("AIza", 30, Tail::Any),
    ("AKIA", 16, Tail::Upper),
    ("ASIA", 16, Tail::Upper),
    ("GOCSPX-", 20, Tail::Any),
    ("SG.", 20, Tail::Mixed),
    ("dop_v1_", 20, Tail::Any),
    ("eyJ", 17, Tail::Mixed),
    ("gho_", 20, Tail::Any),
    ("ghp_", 20, Tail::Any),
    ("ghr_", 20, Tail::Any),
    ("ghs_", 20, Tail::Any),
    ("ghu_", 20, Tail::Any),
    ("github_pat_", 20, Tail::Any),
    ("glpat-", 16, Tail::Any),
    ("hf_", 30, Tail::Letters),
    ("npm_", 30, Tail::Letters),
    ("pypi-AgE", 16, Tail::Any),
    ("rk_live_", 16, Tail::Any),
    ("rk_test_", 16, Tail::Any),
    ("shpat_", 20, Tail::Any),
    ("sk-", 20, Tail::Mixed),
    ("sk_live_", 16, Tail::Any),
    ("sk_test_", 16, Tail::Any),
    ("whsec_", 16, Tail::Base64),
    ("xapp-", 16, Tail::Any),
    ("xoxa-", 10, Tail::Any),
    ("xoxb-", 10, Tail::Any),
    ("xoxe-", 10, Tail::Any),
    ("xoxp-", 10, Tail::Any),
    ("xoxr-", 10, Tail::Any),
    ("xoxs-", 10, Tail::Any),
    ("ya29.", 20, Tail::Any),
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

/// Schemes of an `Authorization` header, and whether the credential is a list of
/// parameters, which takes the rest of the header.
const SCHEMES: &[(&str, bool)] = &[
    ("apikey", false),
    ("aws4-hmac-sha256", true),
    ("basic", false),
    ("bearer", false),
    ("digest", true),
    ("dpop", false),
    ("hawk", true),
    ("negotiate", false),
    ("ntlm", false),
    ("oauth", true),
    ("signature", true),
    ("token", false),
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
        let Some((mut start, mut end)) = secret_at(bytes, at) else {
            at += 1;
            continue;
        };
        // The text skipped before the value may be a token itself.
        if let Some(token) = (at..start).find(|at| prefixed(bytes, *at).is_some()) {
            start = token;
        }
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
        _ => prefixed(bytes, at).map(|end| (at, end)),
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
    if !PREFIX_STARTS[usize::from(bytes[at])] {
        return None;
    }
    let rest = &bytes[at..];
    let (prefix, min, tail) = PREFIXES
        .iter()
        .find(|(prefix, ..)| rest.starts_with(prefix.as_bytes()))?;
    let from = at + prefix.len();
    let head = bytes.get(from..from + *min)?;
    let known = match tail {
        Tail::Any => head.iter().all(token_byte),
        Tail::Mixed => {
            starts_word(bytes, at) && head.iter().all(token_byte) && is_mixed(window(bytes, from))
        }
        Tail::Letters => starts_word(bytes, at) && head.iter().all(u8::is_ascii_alphanumeric),
        Tail::Upper => head
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
        Tail::Base64 => head.iter().all(base64_byte),
    };
    if !known {
        return None;
    }
    let end = if *tail == Tail::Base64 {
        token_end(bytes, from, base64_byte)
    } else {
        token_end(bytes, from, token_byte)
    };
    (end - from >= *min).then_some(end)
}

/// `Bearer <token>` outside a header, with or without quotes.
fn bearer(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let word = bytes.get(at..at + 7)?;
    if !word.eq_ignore_ascii_case(b"bearer ") || !starts_word(bytes, at) {
        return None;
    }
    let start = skip_blanks(bytes, at + 7);
    let open = literal(bytes, start);
    // Before the end is searched for: it may be far, and many may be refused.
    let near = window(bytes, open.map_or(start, |open| open.inside));
    let digit = near.iter().position(u8::is_ascii_digit)?;
    let (start, end) = match open {
        Some(open) => quoted(bytes, start, open)?,
        None => (start, token_end(bytes, start, base64_byte)),
    };
    (end - start >= 16 && digit < end - start).then_some((start, end))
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
    let mut quoted_name = false;
    if let [rest @ .., quote] = name
        && is_quote(*quote)
    {
        name = &rest[..rest.len() - backslashes(rest)];
        quoted_name = true;
    }
    let ends_with = |end: &[u8]| {
        name.len() >= end.len() && name[name.len() - end.len()..].eq_ignore_ascii_case(end)
    };
    let cookie = (bytes[at] == b':' || quoted_name) && ends_with(b"cookie");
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
    let parameters = bytes[at] == b':'
        && ends_with(b"authorization")
        && scheme(&bytes[start..word_end(bytes, start).0]) == Some(true);
    if (cookie || parameters) && literal(bytes, start).is_none() {
        let around = if quoted_name {
            None
        } else {
            quote_before(name)
        };
        let end = header_end(bytes, start, around);
        return (end > start).then_some((start, end));
    }
    value(bytes, start, start > after)
}

/// Whether the rest of the header belongs to the scheme, if the word is one.
fn scheme(word: &[u8]) -> Option<bool> {
    let known = |(name, _): &&(&str, bool)| word.eq_ignore_ascii_case(name.as_bytes());
    SCHEMES.iter().find(known).map(|(_, rest)| *rest)
}

/// The value that starts at `start`. A loose one follows a blank, as words do in
/// prose and types do in code, so it needs eight bytes, a digit or quotes.
fn value(bytes: &[u8], start: usize, loose: bool) -> Option<(usize, usize)> {
    if let Some(open) = literal(bytes, start) {
        return quoted(bytes, start, open);
    }
    let (mut end, mut joined) = word_end(bytes, start);
    if scheme(&bytes[start..end]).is_some() {
        let credential = skip_blanks(bytes, end);
        if credential > end {
            if let Some(open) = literal(bytes, credential)
                && let Some(inside) = quoted(bytes, credential, open)
            {
                return Some(inside);
            }
            (end, joined) = word_end(bytes, credential);
        }
    }
    let found = &bytes[start..end];
    let enough = !loose || joined || found.len() >= 8 || found.iter().any(u8::is_ascii_digit);
    (!found.is_empty() && enough).then_some((start, end))
}

/// An opening quote: how it is escaped and what has to close it.
#[derive(Clone, Copy)]
struct Quote {
    byte: u8,
    slashes: usize,
    /// Number of `#` before the quote of a raw string.
    hashes: usize,
    triple: bool,
    /// Where the text inside starts.
    inside: usize,
}

/// The quote at `at`, after any `#` and backslashes.
fn quote_at(bytes: &[u8], at: usize) -> Option<Quote> {
    let hashes = until(&bytes[at..], |b| b != b'#').len();
    let slashes = until(&bytes[at + hashes..], |b| b != b'\\').len();
    let position = at + hashes + slashes;
    let byte = *bytes.get(position).filter(|b| is_quote(**b))?;
    let mut quote = Quote {
        byte,
        slashes,
        hashes,
        triple: false,
        inside: position + 1,
    };
    if hashes == 0 && repeats(bytes, quote.inside, &quote) {
        quote.triple = true;
        quote.inside += 2 * (slashes + 1);
    }
    Some(quote)
}

/// Whether the same quote, escaped the same way, comes twice more.
fn repeats(bytes: &[u8], from: usize, quote: &Quote) -> bool {
    let one = quote.slashes + 1;
    (0..2).all(|index| {
        let at = from + index * one;
        bytes.get(at + quote.slashes) == Some(&quote.byte)
            && bytes[at..at + quote.slashes].iter().all(|b| *b == b'\\')
    })
}

/// The quote that opens the string at `start`: alone, with the letters of a
/// literal (`b"`, `r#"`) or inside calls and references (`Secret::new(&b"`).
fn literal(bytes: &[u8], start: usize) -> Option<Quote> {
    const LETTERS: [&[u8]; 10] = [
        b"b", b"c", b"f", b"r", b"u", b"br", b"cr", b"fr", b"rb", b"rf",
    ];
    let near = window(bytes, start);
    let mut opens = true;
    for (index, b) in near.iter().enumerate() {
        if opens {
            let letters = until(&near[index..], |b| !b.is_ascii_alphabetic());
            let known = letters.is_empty()
                || LETTERS
                    .iter()
                    .any(|name| letters.eq_ignore_ascii_case(name));
            // `&'a str` is a lifetime.
            let lifetime = *b == b'\'' && near[..index].ends_with(b"&");
            if known
                && !lifetime
                && let Some(quote) = quote_at(bytes, start + index + letters.len())
            {
                return Some(quote);
            }
        }
        opens = match b {
            b'(' => true,
            b'&' | b'$' | b'@' if opens => true,
            _ if b.is_ascii_whitespace() && opens && index > 0 => true,
            b'_' | b':' | b'.' | b'!' | b'<' | b'>' => false,
            _ if b.is_ascii_alphabetic() => false,
            // A digit is more common in a secret than in the name of a call.
            _ => return None,
        };
    }
    None
}

/// The inside of the quote, up to the one that closes it. When more text is
/// joined to the closing quote, everything from `start` to the end of the word.
fn quoted(bytes: &[u8], start: usize, open: Quote) -> Option<(usize, usize)> {
    let (end, after) = closing(bytes, &open);
    if joins(bytes, after) {
        return Some((start, word_end(bytes, after).0));
    }
    (end > open.inside).then_some((open.inside, end))
}

/// Where the text inside the quote ends, and where the text after it starts.
/// Triple and raw strings may have many lines; the others end with theirs.
fn closing(bytes: &[u8], open: &Quote) -> (usize, usize) {
    let mut run = 0;
    let mut end = open.inside;
    while let Some(&b) = bytes.get(end) {
        if !open.triple && open.hashes == 0 && line_ends(bytes, end) {
            return (end, end);
        }
        if b == open.byte {
            let next = end + 1;
            if run < open.slashes {
                // The quote around the whole string.
                return (end - run, next);
            }
            if open.hashes > 0 {
                let hashes = bytes[next..].iter().take(open.hashes);
                if hashes.filter(|b| **b == b'#').count() == open.hashes {
                    return (end - open.slashes, next + open.hashes);
                }
            } else if closes(open, run) && !open.triple {
                return (end - open.slashes, next);
            } else if closes(open, run) && repeats(bytes, next, open) {
                return (end - open.slashes, next + 2 * (open.slashes + 1));
            }
        }
        run = if b == b'\\' { run + 1 } else { 0 };
        end += 1;
    }
    (end, end)
}

/// Whether a quote after `run` backslashes is not part of the text inside.
fn closes(open: &Quote, run: usize) -> bool {
    if open.slashes == 0 {
        run.is_multiple_of(2)
    } else {
        run <= open.slashes
    }
}

/// Whether the text after a quote continues the same word, as in `a"b"c`.
fn joins(bytes: &[u8], after: usize) -> bool {
    let near = window(bytes, after);
    let mut at = 0;
    loop {
        let slashes = until(&near[at..], |b| b != b'\\').len();
        match near.get(at + slashes) {
            Some(b) if is_quote(*b) => at += slashes + 1,
            None => return near.len() == WINDOW,
            Some(_) if slashes > 0 => return false,
            Some(b) => return !b.is_ascii_whitespace() && !b",;:.)]}<>&|".contains(b),
        }
    }
}

/// End of the unquoted word at `from`, and whether it has quoted parts.
fn word_end(bytes: &[u8], from: usize) -> (usize, bool) {
    let mut joined = false;
    let mut run = 0;
    let mut end = from;
    while let Some(&b) = bytes.get(end) {
        if b.is_ascii_whitespace() || b == b'&' {
            break;
        }
        if is_quote(b) && run == 1 && bytes.get(end + 1) == Some(&b) {
            // `'it'\''s'` in a shell: the escaped quote is text, the next one opens.
            (run, end) = (0, end + 1);
            continue;
        }
        if is_quote(b) {
            // `{"` starts an object, not a value.
            let object = bytes[from..end - run] == *b"{";
            let open = quote_at(bytes, end - run);
            let Some(open) = open.filter(|_| !object && joins(bytes, end + 1)) else {
                return (end - run, joined);
            };
            (joined, run) = (true, 0);
            end = closing(bytes, &open).1;
            continue;
        }
        run = if b == b'\\' { run + 1 } else { 0 };
        end += 1;
    }
    (end, joined)
}

/// The quote right before the header whose name ends the text.
fn quote_before(name: &[u8]) -> Option<Quote> {
    let near = &name[name.len().saturating_sub(WINDOW)..];
    let word = near
        .iter()
        .rev()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
        .count();
    let [rest @ .., byte] = name[..name.len() - word].trim_ascii_end() else {
        return None;
    };
    is_quote(*byte).then(|| Quote {
        byte: *byte,
        slashes: backslashes(rest),
        hashes: 0,
        triple: false,
        inside: name.len() - word,
    })
}

/// End of a header: its line, or the quote that closes the one around it.
fn header_end(bytes: &[u8], from: usize, around: Option<Quote>) -> usize {
    let mut run = 0;
    let mut end = from;
    while end < bytes.len() && !line_ends(bytes, end) {
        if let Some(around) = around.filter(|q| q.byte == bytes[end] && closes(q, run)) {
            let open = quote_at(bytes, end - run.min(around.slashes));
            let Some(open) = open.filter(|_| joins(bytes, end + 1)) else {
                return end - run.min(around.slashes);
            };
            (end, run) = (closing(bytes, &open).1, 0);
            continue;
        }
        run = if bytes[end] == b'\\' { run + 1 } else { 0 };
        end += 1;
    }
    end
}

fn line_ends(bytes: &[u8], at: usize) -> bool {
    matches!(bytes[at..], [b'\n', ..] | [b'\r'] | [b'\r', b'\n', ..])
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

fn base64_byte(b: &u8) -> bool {
    token_byte(b) || matches!(b, b'+' | b'/' | b'~' | b'=')
}

/// End of the token that starts at `from`, without the period of a sentence.
fn token_end(bytes: &[u8], from: usize, allowed: fn(&u8) -> bool) -> usize {
    let token = until(&bytes[from..], |b| !allowed(&b));
    let dots = token.iter().rev().take_while(|b| **b == b'.').count();
    from + token.len() - dots
}

/// Whether the token that starts the text has a digit or both cases.
fn is_mixed(text: &[u8]) -> bool {
    let token = until(text, |b| !token_byte(&b));
    let has = |kind: fn(&u8) -> bool| token.iter().any(kind);
    has(u8::is_ascii_digit) || (has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase))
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
