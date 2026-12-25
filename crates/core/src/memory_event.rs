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

#[derive(PartialEq)]
enum Half {
    High,
    Low,
}

/// The JSON text with each lone half of a surrogate pair, written as an escape, turned
/// into the escape of the replacement character. For a payload that did not parse: a
/// tool may cut a text in the middle of a character. Nothing else changes.
pub fn replace_halves(json: &[u8]) -> Vec<u8> {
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

/// Prefixes of tokens, with the fewest bytes that follow them.
const PREFIXES: &[(&[&str], usize, Tail)] = &[
    (&["xoxa-", "xoxb-", "xoxe-"], 10, Tail::Any),
    (&["xoxp-", "xoxr-", "xoxs-"], 10, Tail::Any),
    (&["rk_live_", "rk_test_"], 16, Tail::Any),
    (&["sk_live_", "sk_test_"], 16, Tail::Any),
    (&["glpat-", "pypi-AgE", "xapp-"], 16, Tail::Any),
    (&["gho_", "ghp_", "ghr_"], 20, Tail::Any),
    (&["ghs_", "ghu_", "github_pat_"], 20, Tail::Any),
    (&["AGE-SECRET-KEY-1", "GOCSPX-"], 20, Tail::Any),
    (&["dop_v1_", "shpat_", "ya29."], 20, Tail::Any),
    (&["AIza"], 30, Tail::Any),
    (&["eyJ"], 17, Tail::Mixed),
    (&["SG.", "sk-"], 20, Tail::Mixed),
    (&["hf_", "npm_"], 30, Tail::Letters),
    (&["AKIA", "ASIA"], 16, Tail::Upper),
    (&["whsec_"], 16, Tail::Base64),
];

/// Whether a prefix starts with each byte; most positions of a text stop here.
const PREFIX_STARTS: [bool; 256] = {
    let mut starts = [false; 256];
    let (mut row, mut index) = (0, 0);
    while row < PREFIXES.len() {
        if index < PREFIXES[row].0.len() {
            starts[PREFIXES[row].0[index].as_bytes()[0] as usize] = true;
            index += 1;
        } else {
            (row, index) = (row + 1, 0);
        }
    }
    starts
};

/// Endings of the names whose value is a secret, without case, `_`, `-` or space.
const NAMES: &[&[&str]] = &[
    &["password", "passwd", "passphrase", "senha"],
    &["secret", "token", "credential", "credentials"],
    &["apikey", "accesskey", "accountkey"],
    &["privatekey", "secretkey"],
    &["authorization", "cookie"],
];

/// Schemes of an `Authorization` header, and whether the credential is a list of
/// parameters, which takes the rest of the header.
const SCHEMES: &[(&[&str], bool)] = &[
    (&["apikey", "basic", "bearer", "dpop"], false),
    (&["negotiate", "ntlm", "token"], false),
    (&["aws4-hmac-sha256", "digest"], true),
    (&["hawk", "oauth", "signature"], true),
];

/// Bytes inspected around a candidate. A look ahead that may end in no match
/// stays inside it; a longer scan always ends in a match, which is then skipped.
const WINDOW: usize = 64;

/// Replaces secrets of a known shape by [`MARK`], in one pass over the text. When
/// in doubt about where a secret ends, it takes the rest of the line.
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
        let mut inside = start;
        while inside < end {
            inside = private_key(bytes, inside).unwrap_or(inside + 1);
            end = end.max(inside);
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
    let end = find(&bytes[body..], b"-----END ").and_then(|closing| {
        let label = body + closing + 9;
        Some(label + find(window(bytes, label), b"-----")? + 5)
    });
    Some(end.unwrap_or(bytes.len()))
}

fn prefixed(bytes: &[u8], at: usize) -> Option<usize> {
    if !PREFIX_STARTS[usize::from(bytes[at])] {
        return None;
    }
    let (from, min, tail) = PREFIXES.iter().find_map(|(prefixes, min, tail)| {
        let prefix = prefixes
            .iter()
            .find(|prefix| bytes[at..].starts_with(prefix.as_bytes()))?;
        Some((at + prefix.len(), *min, *tail))
    })?;
    let head = bytes.get(from..from + min)?;
    let all = |allowed: fn(&u8) -> bool| head.iter().all(allowed);
    let word = || starts_word(bytes, at);
    let known = match tail {
        Tail::Any => all(token_byte),
        Tail::Mixed => all(token_byte) && word() && is_mixed(window(bytes, from)),
        Tail::Letters => all(u8::is_ascii_alphanumeric) && word(),
        Tail::Upper => all(|b| matches!(b, b'A'..=b'Z' | b'0'..=b'9')),
        Tail::Base64 => all(base64_byte),
    };
    // Dots alone are not a token.
    if !known || all(|b| *b == b'.') {
        return None;
    }
    let base64 = tail == Tail::Base64;
    let allowed = if base64 { base64_byte } else { token_byte };
    Some(token_end(bytes, from, allowed))
}

/// `Bearer <token>` outside a header, with or without quotes.
fn bearer(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let word = bytes.get(at..at + 7)?;
    if !word.eq_ignore_ascii_case(b"bearer ") || !starts_word(bytes, at) {
        return None;
    }
    let start = skip_blanks(bytes, at + 7);
    let open = quote_at(bytes, start);
    let near = window(bytes, open.map_or(start, |open| open.inside));
    let digit = near.iter().position(u8::is_ascii_digit)?;
    if let Some(open) = open {
        // With a digit in the window, what is refused here ends in it too.
        return quoted(bytes, start, open)
            .filter(|(start, end)| end - start >= 16 && digit < end - start);
    }
    let token = until(near, |b| !base64_byte(&b)).len();
    (token >= 16 && digit < token).then(|| (start, token_end(bytes, start, base64_byte)))
}

/// The password of `scheme://user:password@host`. What does not end in the window
/// is too long for a host, so it is taken even without its `@`.
fn url_password(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let rest = bytes[at..].strip_prefix(b"://")?;
    let stop = |b: u8| b == b'/' || b.is_ascii_whitespace() || is_quote(b);
    let long = until(window(rest, 0), stop).len() == WINDOW;
    let authority = until(rest, stop);
    let host = authority.iter().rposition(|b| *b == b'@');
    let whole = long.then_some(authority.len());
    let host = host.filter(|host| *host > 0).or(whole)?;
    let colon = authority[..host - 1].iter().position(|b| *b == b':');
    let from = colon.map(|colon| colon + 1).or(long.then_some(0))?;
    Some((at + 3 + from, at + 3 + host))
}

/// `--password value`; the form with `=` is an assignment.
fn flag_value(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    if !bytes[at..].starts_with(b"--") {
        return None;
    }
    let name = until(window(bytes, at + 2), |b| !name_byte(&b));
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
    let from = at.saturating_sub(WINDOW);
    let mut name = bytes[from..at].trim_ascii_end();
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
    let lower = name.to_ascii_lowercase();
    // A bare PWD is the current folder.
    if !names_secret(name) && !lower.ends_with(b"_pwd") && !lower.ends_with(b";pwd") {
        return None;
    }
    // `:=`, `==` and `=>` are one separator.
    let separator = until(window(bytes, at + 1), |b| b != b'=' && b != b'>');
    let after = at + 1 + separator.len().min(2);
    let start = skip_blanks(bytes, after);
    let open = quote_at(bytes, start);
    let first = open.map_or(start, |open| open.inside);
    let header = lower.ends_with(b"cookie") || scheme(bytes, first).is_some_and(|(_, rest)| rest);
    if header && !(quoted_name && open.is_some()) {
        // Up to the end of the quote right before the name, if there is one.
        let before = name.iter().rposition(|b| !name_byte(b)).unwrap_or(0);
        let open = from + before - backslashes(&name[..before]);
        if !quoted_name && let Some(mut around) = quote_at(bytes, open) {
            (around.triple, around.inside) = (false, start);
            return quoted(bytes, start, around);
        }
        let end = rest_of_line(bytes, start);
        return (end > start).then_some((start, end));
    }
    value(bytes, start, start > after)
}

/// The length of the scheme at `at`, if there is one, and whether the rest of the
/// header belongs to it.
fn scheme(bytes: &[u8], at: usize) -> Option<(usize, bool)> {
    let word = until(window(bytes, at), |b| !name_byte(&b));
    let same = |name: &&str| word.eq_ignore_ascii_case(name.as_bytes());
    let (_, rest) = SCHEMES.iter().find(|(names, _)| names.iter().any(same))?;
    Some((word.len(), *rest))
}

/// The value that starts at `start`. A loose one follows a blank, as words do in
/// prose and types do in code, so it needs eight bytes, a digit or quotes.
fn value(bytes: &[u8], start: usize, loose: bool) -> Option<(usize, usize)> {
    let mut from = start;
    if let Some((length, _)) = scheme(bytes, start) {
        let credential = skip_blanks(bytes, start + length);
        if credential > start + length {
            from = credential;
        }
    }
    if let Some(open) = quote_at(bytes, from) {
        return quoted(bytes, from, open);
    }
    if loose {
        from += until(window(bytes, from), |b| b != b'&').len();
        // `&'a str` is a lifetime, and `{"` starts an object.
        if let [b'\'', ..] | [b'{', b'"' | b'\'', ..] | [b'{', b'\\', b'"', ..] = bytes[from..] {
            return None;
        }
    }
    let (end, doubt) = word_end(bytes, from);
    // `read(` with its text in the next line. A digit is more common in a secret
    // than in the name of a call.
    let call = bytes[from..end].trim_ascii_end();
    if doubt && call.ends_with(b"(") && !call.iter().any(u8::is_ascii_digit) {
        let next = end + until(window(bytes, end), |b| !b.is_ascii_whitespace()).len();
        let inside = quote_at(bytes, next).and_then(|open| quoted(bytes, next, open));
        if inside.is_some() {
            return inside;
        }
    }
    let found = &bytes[start..end];
    let enough = !loose || doubt || found.len() >= 8 || found.iter().any(u8::is_ascii_digit);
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

/// The quote that opens the string at `at`, after `&`, the letters of a literal,
/// the `#` of a raw one and backslashes.
fn quote_at(bytes: &[u8], at: usize) -> Option<Quote> {
    const RAW: [&[u8]; 5] = [b"r", b"br", b"cr", b"fr", b"rf"];
    const OTHER: [&[u8]; 6] = [b"", b"b", b"c", b"f", b"u", b"rb"];
    let near = window(bytes, at);
    let run = |from: usize, byte: u8| until(&near[from..], |b| b != byte).len();
    let references = run(0, b'&');
    let letters = until(&near[references..], |b| !b.is_ascii_alphabetic());
    let one_of = |all: &[&[u8]]| all.iter().any(|name| letters.eq_ignore_ascii_case(name));
    let mut position = references + letters.len();
    let hashes = if one_of(&RAW) { run(position, b'#') } else { 0 };
    position += hashes;
    let slashes = run(position, b'\\');
    position += slashes;
    let byte = *near.get(position).filter(|b| is_quote(**b))?;
    let lifetime = references > 0 && slashes == 0 && byte == b'\'';
    if lifetime || !(one_of(&RAW) || one_of(&OTHER)) {
        return None;
    }
    let mut quote = Quote {
        byte,
        slashes,
        hashes,
        triple: false,
        inside: at + position + 1,
    };
    if hashes == 0 && repeats(bytes, quote.inside, &quote) {
        quote.triple = true;
        quote.inside += 2 * (slashes + 1);
    }
    Some(quote)
}

/// Whether the quote that ends at `quote.inside` comes twice more at `from`.
fn repeats(bytes: &[u8], from: usize, quote: &Quote) -> bool {
    let same = &bytes[quote.inside - quote.slashes - 1..quote.inside];
    let rest = bytes[from..].strip_prefix(same);
    rest.is_some_and(|rest| rest.starts_with(same))
}

/// The inside of the quote. When something else follows the closing quote,
/// everything from `start` to the end of the line.
fn quoted(bytes: &[u8], start: usize, open: Quote) -> Option<(usize, usize)> {
    let (end, after) = closing(bytes, &open);
    if !ends_value(bytes, after) {
        return Some((start, rest_of_line(bytes, after)));
    }
    (end > open.inside).then_some((open.inside, end))
}

/// Where the text inside the quote ends, and where the text after it starts.
/// Triple and raw strings may have many lines; the others end with theirs.
fn closing(bytes: &[u8], open: &Quote) -> (usize, usize) {
    let one = open.slashes + 1;
    let mut run = 0;
    let mut end = open.inside;
    while let Some(&b) = bytes.get(end) {
        if !open.triple && open.hashes == 0 && line_ends(bytes, end) {
            return (end, end);
        }
        if b == open.byte {
            let next = end + 1;
            if run % one != open.slashes {
                // The quote around the whole string.
                return (end - run, next);
            }
            // Each escaped backslash inside takes as many bytes as this quote.
            let escaped = open.hashes == 0 && run / one % 2 == 1;
            let whole = bytes[next..].starts_with(&[b'#'; WINDOW][..open.hashes]);
            if !escaped && whole && (!open.triple || repeats(bytes, next, open)) {
                let more = if open.triple { 2 * one } else { open.hashes };
                return (end - open.slashes, next + more);
            }
        }
        run = if b == b'\\' { run + 1 } else { 0 };
        end += 1;
    }
    (end, end)
}

/// Whether a value may end right before `at`: a blank, a delimiter or the end.
fn ends_value(bytes: &[u8], at: usize) -> bool {
    let next = bytes.get(at);
    next.is_none_or(|b| b.is_ascii_whitespace() || b",;:.)]}<>&|".contains(b))
}

/// End of the unquoted word at `from`, and whether it is the rest of the line: a
/// call, a quote that continues the word, or more blanks than the window.
fn word_end(bytes: &[u8], from: usize) -> (usize, bool) {
    let mut call = matches!(bytes.get(from), Some(b' ' | b'\t'));
    let mut run = 0;
    let mut end = from;
    while let Some(&b) = bytes.get(end) {
        if is_quote(b) {
            // After punctuation only, as in `$"`, the quote opens the value.
            let word = bytes[from..end - run].iter().any(u8::is_ascii_alphanumeric);
            if word && !call && run < WINDOW && ends_value(bytes, end + 1) {
                return (end - run, false);
            }
            return (rest_of_line(bytes, end - run), true);
        }
        if b.is_ascii_whitespace() || (b == b'&' && !call) {
            break;
        }
        if b == b'(' {
            call = true;
            let argument = skip_blanks(bytes, end + 1);
            if quote_at(bytes, argument).is_some() {
                return (rest_of_line(bytes, argument), true);
            }
        }
        run = if b == b'\\' { run + 1 } else { 0 };
        end += 1;
    }
    if call {
        end = rest_of_line(bytes, end);
    }
    (end, call)
}

/// End of the line, or of the one where the string that opens at `at` ends.
fn rest_of_line(bytes: &[u8], at: usize) -> usize {
    let from = quote_at(bytes, at).map_or(at, |open| closing(bytes, &open).1);
    let end = (from..bytes.len()).find(|end| line_ends(bytes, *end));
    end.unwrap_or(bytes.len())
}

fn line_ends(bytes: &[u8], at: usize) -> bool {
    matches!(bytes[at..], [b'\n', ..] | [b'\r'] | [b'\r', b'\n', ..])
}

/// Whether the text ends with one of [`NAMES`].
fn names_secret(text: &[u8]) -> bool {
    let letters = text.iter().rev().filter(|b| !b"_- ".contains(b));
    let letters = letters.map(u8::to_ascii_lowercase);
    let ends_with = |name: &&str| letters.clone().take(name.len()).eq(name.bytes().rev());
    NAMES.iter().copied().flatten().any(ends_with)
}

/// Whether a word starts at `at`, also right after an escaped line break or tab.
fn starts_word(bytes: &[u8], at: usize) -> bool {
    match &bytes[..at] {
        [.., b'\\', b'n' | b'r' | b't'] => true,
        [.., before] => !before.is_ascii_alphanumeric(),
        [] => true,
    }
}

fn name_byte(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn token_byte(b: &u8) -> bool {
    name_byte(b) || *b == b'.'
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
    from + until(window(bytes, from), |b| b != b' ' && b != b'\t').len()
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
