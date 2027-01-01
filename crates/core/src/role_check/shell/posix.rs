//! POSIX side of the lexer: `sh`, `bash`, `dash` and Git Bash.

use std::rc::Rc;

use super::{Dialect, Lexer, is_literal};

pub(super) struct Heredoc {
    /// The command that reads it, once that ended.
    pub(super) command: Option<usize>,
    delimiter: String,
    strip_tabs: bool,
    expands: bool,
}

pub(super) struct CaseArm {
    pattern: bool,
    paren: usize,
    /// The pattern opened with `(`, so even `esac` is a pattern word.
    lead: bool,
    /// `|` read in the pattern, which has one word around each.
    bars: usize,
}

/// Reserved words that may precede a command or a `case` on its line, in every shell.
pub(in crate::role_check) const PREFIX: &[&str] = &[
    "if", "then", "elif", "else", "do", "while", "until", "!", "{", "}", "fi", "done", "esac",
];

/// Words that make a later `case` reserved only in some shells or in some of their forms.
const CASE_DOUBT: &[&str] = &["time", "coproc", "function", "for", "select"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `((...))`.
    Arithmetic,
    /// `$((...))`, which every POSIX shell reads as arithmetic when it ends in `))`.
    Expansion,
    /// `[[ ... ]]`, where a parenthesis may hold a pattern or a regular expression.
    Test,
    /// `@(...)` and the like, which is one word when bash has `extglob` on.
    Pattern,
}

/// Text where `<<`, `#` and `case` mean nothing to the shell.
pub(super) struct Region {
    /// Parenthesis level of the text; below it the region is over.
    level: usize,
    kind: Kind,
    /// Something here reads differently as commands.
    pub(super) differs: bool,
    /// Quotes hold an expansion that only arithmetic would run.
    quoted: bool,
    /// The `case` arms around it, out of reach until it ends.
    cases: Vec<CaseArm>,
}

impl Region {
    fn new(level: usize, kind: Kind, cases: Vec<CaseArm>) -> Self {
        Region {
            level,
            kind,
            differs: false,
            quoted: false,
            cases,
        }
    }
}

/// Part of a POSIX `${...}` after the parameter; subscripts and offsets are arithmetic.
#[derive(Clone, Copy)]
enum Part {
    Operator,
    /// Open `[` of the subscript.
    Subscript(usize),
    Offset,
    Word,
}

impl Part {
    /// The part that `c`, followed by `next`, belongs to.
    fn at(self, c: char, next: Option<char>) -> Part {
        match (self, c) {
            (Part::Operator, '[') => Part::Subscript(1),
            (Part::Operator, ':') if !matches!(next, Some('-' | '=' | '?' | '+')) => Part::Offset,
            (Part::Operator, '\\') if next == Some('\n') => Part::Operator,
            (Part::Operator, _) => Part::Word,
            (Part::Subscript(open), '[') => Part::Subscript(open + 1),
            (Part::Subscript(1), ']') => Part::Operator,
            (Part::Subscript(open), ']') => Part::Subscript(open - 1),
            _ => self,
        }
    }
}

fn push_utf8(text: &mut Vec<u8>, c: char) {
    text.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
}

fn is_name(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with(|c: char| c.is_ascii_digit())
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether every POSIX shell keeps the word `text` as it is.
fn is_literal_posix(text: &str) -> bool {
    if is_quoted_cat(text) || PREFIX.contains(&text) {
        return true;
    }
    // An escaped character is itself, and none of these can open or close a single quote.
    let mut text = text.to_owned();
    for escaped in ["\\\\", "\\\"", "\\$", "\\`"] {
        text = text.replace(escaped, "");
    }
    // zsh replaces a word that starts with `=`.
    !text.starts_with('=') && is_literal(&text, "-_./:=+,@%", true)
}

/// Whether a word is `"$(cat <<'EOF' ... EOF)"` and nothing else, so the body is its value. A body
/// that starts with a dash could be an option, which is not looked for there.
fn is_quoted_cat(word: &str) -> bool {
    let body = (word.strip_prefix("\"$(cat <<")).and_then(|w| w.strip_suffix(")\""));
    let Some((head, text)) = body.and_then(|b| b.split_once('\n')) else {
        return false;
    };
    let head = head.strip_prefix('-').unwrap_or(head).trim();
    let quoted = |q: &char| head.strip_prefix(*q)?.strip_suffix(*q);
    let name = ['\'', '"'].iter().find_map(quoted);
    let mut end = (text.lines()).skip_while(|l| Some(l.trim_start_matches('\t')) != name);
    name.is_some_and(is_name)
        && !text.trim_start().starts_with('-')
        && end.next().is_some()
        && end.all(|l| l.trim().is_empty())
}

/// Subscript of a `{name[subscript]}` descriptor.
fn descriptor_subscript(word: &str) -> Option<&str> {
    let (name, subscript) = word
        .strip_prefix('{')?
        .strip_suffix("]}")?
        .split_once('[')?;
    is_name(name).then_some(subscript)
}

fn brackets_balance(text: &str) -> bool {
    let mut open = 0usize;
    for c in text.chars() {
        match c {
            '[' => open += 1,
            ']' if open == 0 => return false,
            ']' => open -= 1,
            _ => {}
        }
    }
    open == 0
}

/// A descriptor before a redirection operator: `2>`, `{fd}>` or `{fds[0]}>`.
fn is_fd_prefix(word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    if word.chars().all(|d| d.is_ascii_digit()) {
        return true;
    }
    match descriptor_subscript(word) {
        Some(subscript) => !subscript.is_empty() && brackets_balance(subscript),
        None => word
            .strip_prefix('{')
            .and_then(|w| w.strip_suffix('}'))
            .is_some_and(is_name),
    }
}

impl Lexer {
    /// The text is the `(...)` of a `$((...))`.
    pub(super) fn open_expansion(&mut self) {
        if self.peek(self.skip_cont(0)) == Some('(') {
            self.region = Some(Region::new(1, Kind::Expansion, Vec::new()));
        }
    }

    /// Whether the word that ends at the cursor is literal. The body of a quoted `cat` is given to
    /// the command being read.
    pub(super) fn ends_literal_posix(&mut self) -> bool {
        let end = self.pos.min(self.src.len());
        let source: String = self.src[self.start..end].iter().collect();
        if is_quoted_cat(&source) {
            // Its `cat` is the last command that was read.
            let of_cat = self.out.bodies.last_mut().and_then(Vec::pop);
            self.bodies.extend(of_cat);
        }
        is_literal_posix(&source)
    }

    pub(super) fn add_posix_word(&mut self, word: String, quoted: bool, literal: bool) {
        let mut opens = word == "in" && !quoted && self.opens_case();
        if opens && self.in_region() {
            self.region_differs();
            opens = false;
        }
        let ends_case = word == "esac"
            && !quoted
            && self.words.is_empty()
            && !self.cases.is_empty()
            && !self.lead_paren();
        self.skipped(!ends_case || self.reserves());
        let opens_test = word == "[[" && !quoted && !self.in_region() && !self.in_pattern();
        let ends_test = word == "]]" && !quoted && self.in_test();
        self.add_word(word, quoted, literal);
        if opens_test {
            let cases = std::mem::take(&mut self.cases);
            self.region = Some(Region::new(self.level, Kind::Test, cases));
        }
        if ends_test {
            self.end_test();
        }
        if ends_case {
            // `then`, `fi` or `}` may follow without a separator.
            self.cases.pop();
            self.flush_words();
        }
        if opens {
            self.cases.push(CaseArm {
                pattern: true,
                paren: 0,
                lead: false,
                bars: 0,
            });
            self.case_wait = false;
            self.flush_words();
        }
    }

    /// The words of the command are known and about to be flushed.
    pub(super) fn end_posix_command(&mut self) {
        if self.words.first().is_some_and(|w| w == "esac") && self.plain[0] {
            self.cases.pop();
        }
        if !self.words.is_empty() {
            self.case_wait = self.case_head();
        }
        self.unreserved = false;
    }

    /// Offset of the `n`-th char after the cursor once `\<newline>` pairs are removed.
    fn nth(&self, n: usize) -> usize {
        let mut ahead = 0;
        for _ in 0..n {
            ahead = self.skip_cont(ahead + 1);
        }
        ahead
    }

    /// Offset of the next char that is not one of `chars` nor part of a `\<newline>`.
    fn past(&self, chars: &[char]) -> usize {
        let mut ahead = self.skip_cont(0);
        while self.peek(ahead).is_some_and(|c| chars.contains(&c)) {
            ahead = self.skip_cont(ahead + 1);
        }
        ahead
    }

    fn in_region(&self) -> bool {
        self.subscript > 0
            || self.region.as_ref().is_some_and(|r| self.level >= r.level)
            || self.cases.last().is_some_and(|c| c.pattern && c.paren > 0)
    }

    /// Inside `[[ ... ]]` and outside its parentheses.
    fn in_test(&self) -> bool {
        self.region
            .as_ref()
            .is_some_and(|r| r.kind == Kind::Test && self.level == r.level)
    }

    /// Text of a region that reads differently as commands. Only `$((...))` is arithmetic
    /// in every shell, and that is known at its end; anything else fails closed.
    fn region_differs(&mut self) {
        match &mut self.region {
            Some(r) if r.kind == Kind::Expansion => r.differs = true,
            _ => self.out.incomplete = true,
        }
    }

    /// Arithmetic runs the expansions that single quotes would keep as text; only those
    /// of a `$((...))` are split later, and never the ones `$'...'` had to decode.
    fn quoted_in_arithmetic(&mut self, text: &str, decoded: bool) {
        if !text.contains(['$', '`']) {
            return;
        }
        let region = self.region.as_mut().filter(|r| self.level >= r.level);
        match region {
            Some(r) if r.kind == Kind::Expansion => r.quoted |= decoded,
            region => {
                if let Some(r) = region {
                    r.quoted |= r.kind == Kind::Arithmetic;
                }
                self.out.incomplete |= self.evaluated || self.subscript > 0;
            }
        }
    }

    /// The `)` at the cursor may close the region.
    fn close_region(&mut self) {
        let Some(r) = self.region.take_if(|r| r.level == self.level) else {
            return;
        };
        self.cases = r.cases;
        self.skipped(r.kind != Kind::Test);
        let closes = self.peek(self.nth(1)) == Some(')');
        self.out.incomplete |= if closes { r.quoted } else { r.differs };
        self.closed_arithmetic = r.kind == Kind::Expansion && closes;
        if r.kind == Kind::Expansion && !closes {
            // A substitution after all, but bash still finds its end by counting parentheses.
            self.region = Some(Region::new(0, Kind::Arithmetic, Vec::new()));
        }
    }

    /// The word just read is the `]]` of the test. After `=~` bash takes it as text.
    fn end_test(&mut self) {
        let operator = self.words.iter().rev().nth(1);
        self.skipped(operator.is_none_or(|w| w != "=~"));
        if let Some(r) = self.region.take() {
            self.cases = r.cases;
        }
        // `then` or `}` may follow without a separator, but dash has no `[[`.
        self.case_wait = false;
        self.unreserved = true;
        self.flush_words();
    }

    /// After the `)` of a pattern or an array bash goes on with the same word.
    fn rejoin(&mut self, pattern: bool) {
        self.unreserved = true;
        let next = self.peek(self.past(&['\r']));
        let Some(c) = next.filter(|c| !" \t\n;&|()<>".contains(*c)) else {
            return;
        };
        // Without `extglob`, `!(a)` is a subshell: a comment or a reserved word may follow.
        self.skipped(!pattern || !(c.is_ascii_alphabetic() || "#}".contains(c)));
        self.touch();
        self.quoted = true;
    }

    /// In a regular expression, a `]]` that touches the `|` or `)` before the cursor is text.
    fn touching_end(&mut self) {
        let next = self.peek(self.past(&['\r']));
        self.skipped(!self.in_test() || next != Some(']'));
    }

    /// `[` opens a subscript after a name, or at the start of an array element.
    fn opens_subscript(&self) -> bool {
        self.subscript > 0
            || (self.region.is_none()
                && !self.quoted
                && match self.word.as_deref() {
                    Some(word) => is_name(word),
                    None => self.array.is_some(),
                })
    }

    /// `case` and `esac` are surely reserved where a command starts.
    fn reserves(&self) -> bool {
        !self.unreserved && self.array.is_none()
    }

    /// The last two words are an unquoted `case` that starts the command, after any keyword,
    /// and its subject. Where it may be an ordinary word instead, fail closed.
    fn case_head(&mut self) -> bool {
        let Some(case) = self.words.len().checked_sub(2) else {
            return false;
        };
        if !self.plain[case] || self.words[case] != "case" {
            return false;
        }
        let known = |i: &usize| self.plain[*i] && PREFIX.contains(&self.words[*i].as_str());
        let first = (0..case).find(|i| !known(i)).unwrap_or(case);
        let doubt = self.plain[first] && CASE_DOUBT.contains(&self.words[first].as_str());
        if first < case && !doubt {
            return false;
        }
        self.skipped(!doubt && self.reserves());
        true
    }

    /// The `in` about to be pushed completes `case WORD in`, on one line or after a newline.
    fn opens_case(&mut self) -> bool {
        if self.words.is_empty() {
            return self.case_wait;
        }
        self.case_head()
    }

    fn in_pattern(&self) -> bool {
        self.cases.last().is_some_and(|c| c.pattern)
    }

    fn lead_paren(&self) -> bool {
        self.cases.last().is_some_and(|c| c.lead)
    }

    fn in_case_body(&self) -> bool {
        self.cases.last().is_some_and(|c| !c.pattern)
    }

    /// The command being read starts with an unquoted `esac`.
    fn esac_first(&self) -> bool {
        match self.words.first() {
            Some(w) => w == "esac" && self.plain[0],
            None => self.word.as_deref() == Some("esac") && !self.quoted,
        }
    }

    pub(super) fn run_posix(&mut self) {
        while let Some(c) = self.peek(0) {
            if self.word.is_none() {
                self.start = self.pos;
            }
            match c {
                // bash keeps `\r` in the word and Git Bash drops it, so neither splits there.
                '\r' => {
                    while self.peek(0) == Some('\r') {
                        self.pos += 1;
                    }
                    if self.word.is_none() && self.peek(0) == Some('#') {
                        self.out.incomplete = true;
                    }
                }
                ' ' | '\t' => self.blank(),
                '\n' => {
                    self.end_command();
                    // bash reads the heredocs only after the region.
                    self.skipped(self.pending.is_empty() || !self.in_region());
                    self.pos += 1;
                    self.read_heredocs();
                }
                '&' if self.peek(self.nth(1)) == Some('>') => {
                    self.end_word();
                    self.split_at.get_or_insert(self.words.len());
                    self.pos += self.nth(1);
                    self.redirection_posix('>');
                }
                ';' if self.esac_first() && self.cases.len() > 1 => self.end_command(),
                '(' if self.in_pattern() => {
                    let leading = self.words.is_empty() && self.word.is_none();
                    if let Some(arm) = self.cases.last_mut() {
                        if leading {
                            arm.lead = true;
                        } else {
                            arm.paren += 1;
                            self.touch();
                        }
                    }
                    self.pos += 1;
                }
                ')' if self.in_pattern() && (self.lead_paren() || !self.esac_first()) => {
                    let parts = self.words.len() + usize::from(self.word.is_some());
                    // Any other text here is not a pattern but commands.
                    let known = |c: &CaseArm| c.paren > 0 || parts == c.bars + 1;
                    self.skipped(self.cases.last().is_some_and(known));
                    if let Some(arm) = self.cases.last_mut() {
                        if arm.paren > 0 {
                            arm.paren -= 1;
                            self.touch();
                        } else {
                            arm.pattern = false;
                            arm.lead = false;
                            arm.bars = 0;
                            self.word = None;
                            self.quoted = false;
                            self.words.clear();
                            self.plain.clear();
                            self.literal.clear();
                            self.skip_word = false;
                        }
                    }
                    self.pos += 1;
                }
                '|' if self.in_pattern() && (self.lead_paren() || !self.esac_first()) => {
                    self.end_word();
                    if let Some(arm) = self.cases.last_mut() {
                        arm.bars += 1;
                    }
                    self.pos += 1;
                }
                ';' if self.in_case_body() && matches!(self.peek(self.nth(1)), Some(';' | '&')) => {
                    self.end_command();
                    let and = self.peek(self.nth(1)) == Some('&');
                    self.pos += self.nth(1) + 1;
                    if !and && self.peek(self.skip_cont(0)) == Some('&') {
                        self.pos += self.skip_cont(0) + 1;
                    }
                    if let Some(arm) = self.cases.last_mut() {
                        arm.pattern = true;
                    }
                }
                ')' if self.stop_at_close && self.level == 0 => {
                    self.out.incomplete |= self.subscript > 0;
                    self.skipped(self.pending.is_empty());
                    self.end_command();
                    self.skipped(!self.in_test());
                    self.closed = true;
                    return;
                }
                '(' | ')' => {
                    self.out.incomplete |= self.subscript > 0;
                    if c == '(' {
                        self.open_paren();
                        self.pos += 1;
                    } else {
                        self.end_command();
                        self.after_group = true;
                        let pattern = self
                            .region
                            .as_ref()
                            .is_some_and(|r| r.kind == Kind::Pattern && r.level == self.level);
                        self.close_region();
                        let array = self.array.take_if(|level| *level == self.level);
                        self.skipped(self.level > 0);
                        self.level = self.level.saturating_sub(1);
                        self.pos += 1;
                        if pattern || array.is_some() {
                            self.rejoin(pattern);
                        }
                        self.touching_end();
                    }
                }
                ';' | '&' | '|' => {
                    // No pattern holds one of these.
                    self.skipped(!self.in_pattern() || self.esac_first());
                    self.end_command();
                    self.pos += 1;
                    self.touching_end();
                }
                '#' if self.word.is_none() && self.in_region() => {
                    self.region_differs();
                    self.push('#');
                    self.pos += 1;
                }
                '#' if self.word.is_none() => {
                    self.end_word();
                    self.skip_line();
                }
                '\'' => {
                    self.pos += 1;
                    self.quoted = true;
                    let text = self.until_quote('\'');
                    self.quoted_in_arithmetic(&text, false);
                    self.push_text(&text);
                }
                '"' => self.double_quoted_posix(),
                '\\' => {
                    self.pos += 1;
                    match self.peek(0) {
                        Some('\n') => self.pos += 1,
                        Some(next) => {
                            self.quoted = true;
                            self.push(next);
                            self.pos += 1;
                        }
                        None => {}
                    }
                }
                '`' => {
                    self.pos += 1;
                    let body = self.backtick_body(false);
                    self.substitute(&body);
                    self.expanded();
                }
                '$' => self.dollar_posix(false),
                '<' | '>' => self.redirection_posix(c),
                '[' if self.opens_subscript() => {
                    self.subscript += 1;
                    self.push(c);
                    self.pos += 1;
                }
                ']' if self.subscript > 0 => {
                    self.subscript -= 1;
                    self.push(c);
                    self.pos += 1;
                }
                _ => {
                    self.brace_expansion(c);
                    self.push(c);
                    self.pos += 1;
                }
            }
        }
        self.skipped(self.pending.is_empty());
        self.end_command();
        self.skipped(self.level == 0 && self.region.is_none());
    }

    /// bash makes several words of `{a,b}` and `{a..b}`, dash makes one; numbers are data.
    fn brace_expansion(&mut self, c: char) {
        match c {
            '{' => self.braces += 1,
            '}' => self.braces = self.braces.saturating_sub(1),
            ',' if self.braces > 0 => self.skipped(false),
            '.' if self.braces > 0 => {
                let from = self.word.as_deref().and_then(|w| w.strip_suffix('.'));
                self.skipped(from.is_none_or(|w| w.ends_with(|c: char| c.is_ascii_digit())));
            }
            _ => {}
        }
    }

    /// Enter the `(` at the cursor, or both of a POSIX `((`.
    fn open_paren(&mut self) {
        let word = self.word.as_deref().unwrap_or_default();
        let array = !self.quoted && word.ends_with('=');
        let pattern = word.ends_with(['?', '*', '+', '@', '!']);
        self.end_word();
        // The group may be an argument or part of one.
        self.literal.fill(false);
        self.end_command();
        self.level += 1;
        // The subject of a `case` goes on after the group.
        self.skipped(!self.case_wait);
        if array && self.array.is_none() {
            self.array = Some(self.level);
        }
        let arithmetic = !pattern && self.peek(self.nth(1)) == Some('(');
        if self.region.is_some() || !(pattern || arithmetic) {
            return;
        }
        let mut kind = Kind::Pattern;
        if arithmetic {
            kind = Kind::Arithmetic;
            self.pos += self.nth(1);
            self.level += 1;
        }
        let cases = std::mem::take(&mut self.cases);
        self.region = Some(Region::new(self.level, kind, cases));
    }

    fn until_quote(&mut self, quote: char) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if c == quote {
                return text;
            }
            text.push(c);
        }
        self.skipped(false);
        text
    }

    /// Body of a POSIX backquote substitution: a backslash is dropped only
    /// before `$`, a backquote or another backslash (and `"` inside double quotes).
    fn backtick_body(&mut self, in_double_quotes: bool) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '`' => return text,
                '\\' => match self.peek(0) {
                    Some('\n') => self.pos += 1,
                    Some(next @ ('$' | '`' | '\\')) => {
                        text.push(next);
                        self.pos += 1;
                    }
                    Some('"') if in_double_quotes => {
                        text.push('"');
                        self.pos += 1;
                    }
                    _ => text.push('\\'),
                },
                _ => text.push(c),
            }
        }
        self.skipped(false);
        text
    }

    /// Text of a `$'...'` word with its ANSI-C escapes decoded. Like bash, the
    /// closing quote is found first (a backslash pairs with the next char).
    fn ansi_c_text(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek(0) {
            if c == '\'' {
                break;
            }
            self.pos += if c == '\\' { 2 } else { 1 };
        }
        let end = self.pos.min(self.src.len());
        self.pos = (end + 1).min(self.src.len());
        let raw: Rc<[char]> = self.src[start..end].into();
        // dash has no `$'...'`, so an escaped quote ends the text there.
        self.skipped(end < self.src.len() && !raw.contains(&'\''));
        let mut decoder = Lexer::new(raw, 0, Dialect::Posix, 0, self.nest);
        // Octal and hexadecimal escapes are bytes, and several may make one character.
        let mut text = Vec::new();
        while let Some(c) = decoder.peek(0) {
            decoder.pos += 1;
            if c == '\\' {
                decoder.ansi_c_escape(&mut text);
            } else {
                push_utf8(&mut text, c);
            }
        }
        if let Some(nul) = text.iter().position(|&b| b == 0) {
            text.truncate(nul);
        }
        String::from_utf8_lossy(&text).into_owned()
    }

    fn ansi_c_escape(&mut self, text: &mut Vec<u8>) {
        let Some(next) = self.peek(0) else {
            text.push(b'\\');
            return;
        };
        let from = self.pos;
        self.pos += 1;
        let decoded = match next {
            'a' => Some('\u{7}'),
            'b' => Some('\u{8}'),
            'e' | 'E' => Some('\u{1b}'),
            'f' => Some('\u{c}'),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'v' => Some('\u{b}'),
            '\\' | '\'' | '"' | '?' => Some(next),
            '0'..='7' | 'x' => {
                let byte = if next == 'x' {
                    self.hex_digits(2, 16)
                } else {
                    self.pos -= 1;
                    self.hex_digits(3, 8)
                };
                if let Some(value) = byte {
                    text.push((value & 0xff) as u8);
                    return;
                }
                None
            }
            'u' => self.hex_digits(4, 16).and_then(char::from_u32),
            'U' => self.hex_digits(8, 16).and_then(char::from_u32),
            'c' => self.peek(0).map(|k| {
                self.pos += if k == '\\' && self.peek(1) == Some('\\') {
                    2
                } else {
                    1
                };
                char::from_u32(u32::from(k) & 0x1f).unwrap_or('\0')
            }),
            _ => None,
        };
        match decoded {
            Some(c) => push_utf8(text, c),
            None => {
                text.push(b'\\');
                for &c in &self.src[from..self.pos] {
                    push_utf8(text, c);
                }
            }
        }
    }

    fn double_quoted_posix(&mut self) {
        self.pos += 1;
        self.expanded();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '"' => return,
                '\\' => match self.peek(0) {
                    Some('\n') => self.pos += 1,
                    Some(next @ ('$' | '`' | '"' | '\\')) => {
                        // bash expands the subscripts of a `name=(...)` once more.
                        self.skipped(self.subscript == 0 || matches!(next, '"' | '\\'));
                        self.push(next);
                        self.pos += 1;
                    }
                    _ => self.push('\\'),
                },
                '`' => {
                    let body = self.backtick_body(true);
                    self.substitute(&body);
                }
                '$' if matches!(self.peek(self.skip_cont(0)), Some('(' | '{' | '[' | '$')) => {
                    self.pos -= 1;
                    self.dollar_posix(true);
                }
                _ => self.push(c),
            }
        }
        self.skipped(false);
    }

    /// Offset past the `\<newline>` pairs a POSIX shell removes before the char at `ahead`.
    fn skip_cont(&self, mut ahead: usize) -> usize {
        while self.peek(ahead) == Some('\\') && self.peek(ahead + 1) == Some('\n') {
            ahead += 2;
        }
        ahead
    }

    fn dollar_posix(&mut self, in_double_quotes: bool) {
        self.pos += self.skip_cont(1) - 1;
        match self.peek(1) {
            Some('(') => {
                self.pos += 1;
                let (body, arithmetic) = self.paren_body();
                if !arithmetic {
                    self.substitute(&body);
                } else if !self.scan {
                    self.scan_substitutions(&body);
                }
                self.expanded();
            }
            Some('"') => {
                self.pos += 1;
                self.double_quoted_posix();
            }
            Some('{') => {
                self.pos += 1;
                self.braced(in_double_quotes);
                self.expanded();
            }
            Some('\'') => {
                self.quoted = true;
                self.pos += 2;
                let text = self.ansi_c_text();
                self.quoted_in_arithmetic(&text, true);
                self.push_text(&text);
            }
            // bash still reads the old `$[...]` as arithmetic.
            Some('[') => {
                self.out.incomplete = true;
                self.push('$');
                self.pos += 1;
            }
            // The process id; the next char starts nothing with it.
            Some('$') => {
                self.push_text("$$");
                self.pos += 2;
            }
            _ => {
                self.push('$');
                self.pos += 1;
            }
        }
    }

    /// A parameter follows the `${` whose brace is at `ahead`; bash runs `${ command; }`.
    fn opens_parameter(&self, ahead: usize) -> bool {
        self.peek(self.skip_cont(ahead + 1))
            .is_some_and(|c| c.is_alphanumeric() || "_#!?@*$-".contains(c))
    }

    /// Offset of what follows the parameter of the `${` whose brace is at the cursor.
    fn parameter_end(&self) -> usize {
        let name = |ahead| {
            self.peek(ahead)
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        };
        let mut ahead = self.nth(1);
        if matches!(self.peek(ahead), Some('#' | '!')) {
            ahead = self.skip_cont(ahead + 1);
        }
        let after = self.skip_cont(ahead + 1);
        let special = self.peek(ahead).is_some_and(|c| "#!?@*$-".contains(c));
        if special && self.peek(after) == Some(':') {
            return after;
        }
        while name(ahead) {
            ahead = self.skip_cont(ahead + 1);
        }
        ahead
    }

    /// POSIX parameter expansion. Substitutions inside are split; the rest is data unless the
    /// shell could make several words or a command of it.
    pub(super) fn braced_posix(&mut self, in_double_quotes: bool) {
        self.skipped(self.opens_parameter(0));
        self.pos += self.parameter_end();
        let around = self.evaluated;
        let mut part = Part::Operator;
        while let Some(c) = self.peek(0) {
            part = part.at(c, self.peek(self.nth(1)));
            self.evaluated = around || matches!(part, Part::Subscript(_) | Part::Offset);
            match c {
                '\\' => self.pos += 2,
                '\'' if in_double_quotes => self.ambiguous_quote(),
                '\'' => {
                    self.pos += 1;
                    let text = self.until_quote('\'');
                    self.quoted_in_arithmetic(&text, false);
                }
                '`' => {
                    self.pos += 1;
                    let body = self.backtick_body(in_double_quotes);
                    self.substitute(&body);
                }
                '"' => self.double_quoted_posix(),
                '$' if in_double_quotes && self.peek(self.skip_cont(1)) == Some('\'') => {
                    self.pos += 1;
                }
                '$' => self.dollar_posix(in_double_quotes),
                '}' => {
                    self.pos += 1;
                    return;
                }
                _ => {
                    let splits = c.is_whitespace() || ";&|<>()".contains(c);
                    self.skipped(in_double_quotes || !splits);
                    self.pos += 1;
                }
            }
        }
        self.skipped(false);
        self.pos = self.pos.min(self.src.len());
    }

    /// Inside `"${...}"` bash reads `'...'` as quotes and POSIX `sh` as literal
    /// text; if the two readings could end the expansion differently, fail closed.
    fn ambiguous_quote(&mut self) {
        self.pos += 1;
        let rest = &self.src[self.pos.min(self.src.len())..];
        match rest.iter().position(|&c| c == '\'') {
            Some(i) if !rest[..i].iter().any(|c| "}\"$`\\".contains(*c)) => self.pos += i + 1,
            _ => self.out.incomplete = true,
        }
    }

    fn redirection_posix(&mut self, c: char) {
        let next = self.peek(self.nth(1));
        if self.in_region() {
            if c == '<' && next == Some('<') && self.peek(self.nth(2)) != Some('<') {
                self.region_differs();
                self.push_text("<<");
                self.pos += self.nth(1) + 1;
                return;
            }
            if next == Some('(') && !self.in_test() {
                self.region_differs();
                self.end_word();
                self.pos += self.nth(1);
                return;
            }
        }
        if next == Some('(') {
            // Like `$(...)`, it is part of the word around it.
            self.pos += self.nth(1);
            let (body, _) = self.paren_body();
            self.substitute(&body);
            self.expanded();
            return;
        }
        let mut stream = None;
        if !self.quoted && self.word.as_deref().is_some_and(is_fd_prefix) {
            stream = self.word.take();
        } else {
            // Quotes and expansions are gone from the word, so the name cannot be checked.
            let subscript = self.word.as_deref().and_then(descriptor_subscript);
            self.out.incomplete |= subscript.is_some_and(|s| self.quoted || s.is_empty());
        }
        self.end_word();
        self.unreserved = true;
        let one = self.input.is_none() && stream.is_none();
        if c == '<' || stream.as_deref() == Some("0") {
            self.input = Some(false);
        }
        if c == '<' && next == Some('<') {
            if self.peek(self.nth(2)) == Some('<') {
                self.pos += self.nth(2) + 1;
                self.skip_word = true;
                self.here_word = true;
            } else {
                self.pos += self.nth(1) + 1;
                self.heredoc_operator();
            }
            self.input = Some(one);
            return;
        }
        self.pos += 1;
        self.posix_target(c);
        self.file_target(c, self.past(&[' ', '\t']), "/dev/null");
    }

    /// The rest of the operator that starts with `c`, before the cursor, and what its target is.
    fn posix_target(&mut self, c: char) {
        self.skip_word = true;
        let ahead = self.skip_cont(0);
        let joined = match (c, self.peek(ahead)) {
            ('>', Some(joined @ ('>' | '|' | '&'))) | ('<', Some(joined @ ('>' | '&'))) => joined,
            _ => return,
        };
        self.pos += ahead + 1;
        // bash closes the descriptor with `&-`, even with blanks between, and reads a new word
        // after it.
        let dash = self.past(&[' ', '\t', '\r']);
        if joined == '&' && self.peek(dash) == Some('-') {
            // Only Git Bash drops the `\r`.
            let dropped = self.src[self.pos..self.pos + dash].contains(&'\r');
            self.skipped(!dropped);
            self.pos += dash + 1;
            self.skip_word = false;
            // dash takes `-#` as the target and expands the rest of the command.
            self.skipped(self.peek(self.past(&['\r'])) != Some('#'));
        }
    }

    fn heredoc_operator(&mut self) {
        let strip_tabs = self.peek(self.skip_cont(0)) == Some('-');
        if strip_tabs {
            self.pos += self.skip_cont(0) + 1;
        }
        while matches!(self.peek(self.skip_cont(0)), Some(' ' | '\t')) {
            self.pos += self.skip_cont(0) + 1;
        }
        let mut delimiter = String::new();
        let mut expands = true;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => break,
                '$' if self.peek(self.skip_cont(1)) == Some('\'') => {
                    expands = false;
                    self.pos += self.skip_cont(1) + 1;
                    delimiter.push_str(&self.ansi_c_text());
                }
                '$' if self.peek(self.skip_cont(1)) == Some('"') => self.pos += self.skip_cont(1),
                '"' => {
                    expands = false;
                    self.pos += 1;
                    self.double_quoted_delimiter(&mut delimiter);
                }
                '\'' => {
                    expands = false;
                    self.pos += 1;
                    delimiter.push_str(&self.until_quote(c));
                }
                '\\' => {
                    self.pos += 1;
                    match self.peek(0) {
                        Some('\n') => self.pos += 1,
                        Some(next) => {
                            expands = false;
                            delimiter.push(next);
                            self.pos += 1;
                        }
                        None => {}
                    }
                }
                _ => {
                    delimiter.push(c);
                    self.pos += 1;
                }
            }
        }
        // bash keeps a whole expansion as the delimiter, dash refuses it.
        let expansion = ["`", "$(", "${", "$["]
            .iter()
            .any(|e| delimiter.contains(e));
        let paren = self.peek(0) == Some('(')
            || (matches!(self.peek(0), Some('<' | '>')) && self.peek(self.nth(1)) == Some('('));
        self.skipped(!expansion && !paren);
        self.pending.push(Heredoc {
            command: None,
            delimiter,
            strip_tabs,
            expands,
        });
    }

    fn read_heredocs(&mut self) {
        for doc in std::mem::take(&mut self.pending) {
            let mut body = String::new();
            let mut unjoined = String::new();
            let mut ended = false;
            while self.pos < self.src.len() {
                let start = self.pos;
                let line = self.heredoc_line(doc.expands);
                let raw: String = self.src[start..self.pos].iter().collect();
                self.pos = (self.pos + 1).min(self.src.len());
                let (mut bare, mut raw) = (line.as_str(), raw.as_str());
                if doc.strip_tabs {
                    bare = bare.trim_start_matches('\t');
                    raw = raw.trim_start_matches('\t');
                }
                // bash compares `\r` too, Git Bash drops it: when they disagree, fail closed.
                let kept = bare == doc.delimiter;
                let dropped = bare.replace('\r', "") == doc.delimiter.replace('\r', "");
                if kept != dropped {
                    self.out.incomplete = true;
                }
                if kept || dropped {
                    // dash does not join lines to find the delimiter.
                    self.out.incomplete |= raw != bare;
                    ended = true;
                    break;
                }
                // bash also ends the body of a substitution where its `)` follows the delimiter.
                let closes = |rest: &str| self.stop_at_close && rest.starts_with(')');
                let known = !bare.strip_prefix(&doc.delimiter).is_some_and(closes);
                self.skipped(known);
                for (text, line) in [(&mut body, bare), (&mut unjoined, raw)] {
                    text.push_str(line);
                    text.push('\n');
                }
            }
            let at = (doc.command).filter(|&at| at < self.out.commands.len());
            self.skipped(ended && at.is_some());
            if doc.expands {
                if let Some(at) = at.filter(|_| unjoined.contains(['$', '`', '\\'])) {
                    self.out.input[at] = Some(false);
                }
                self.scan_heredoc(&body, &unjoined);
            }
            if let Some(at) = at {
                self.out.bodies[at].push(body);
            }
        }
    }

    /// The heredoc line at the cursor, up to its newline. With `joins`, `\<newline>` pairs
    /// are removed, as bash does before it looks for the delimiter.
    fn heredoc_line(&mut self, joins: bool) -> String {
        let mut line = String::new();
        while let Some(c) = self.peek(0).filter(|&c| c != '\n') {
            self.pos += 1;
            if !joins || c != '\\' {
                line.push(c);
                continue;
            }
            match self.peek(0) {
                Some('\n') => self.pos += 1,
                Some(next) => {
                    // Git Bash drops the `\r` and joins the lines, bash does not.
                    let rest = &self.src[self.pos..];
                    let end = rest.iter().find(|&&c| c != '\r');
                    self.out.incomplete |= next == '\r' && end == Some(&'\n');
                    line.extend([c, next]);
                    self.pos += 1;
                }
                None => line.push(c),
            }
        }
        line
    }

    /// bash joins the lines of a heredoc before it reads the substitutions and dash does
    /// not: if that changes what runs, fail closed.
    fn scan_heredoc(&mut self, joined: &str, unjoined: &str) {
        if joined == unjoined {
            self.scan_substitutions(joined);
            return;
        }
        let before = std::mem::take(&mut self.out);
        self.scan_substitutions(unjoined);
        let dash = std::mem::replace(&mut self.out, before);
        let commands = self.out.commands.len();
        self.scan_substitutions(joined);
        self.out.incomplete |= dash.incomplete
            || self.out.commands[commands..] != dash.commands[..]
            || self.out.bodies[commands..] != dash.bodies[..];
    }

    /// Splits the substitutions of text that otherwise stays data.
    pub(super) fn scan_posix(&mut self) {
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.pos += 2,
                '`' => {
                    // bash keeps `\"` here and dash drops the backslash: split both readings.
                    self.pos += 1;
                    let start = self.pos;
                    let body = self.backtick_body(false);
                    let end = self.pos;
                    self.pos = start;
                    let dash = self.backtick_body(true);
                    self.pos = end;
                    self.substitute(&body);
                    if dash != body {
                        self.substitute(&dash);
                    }
                }
                '$' if self.peek(self.skip_cont(1)) == Some('(') => self.dollar_posix(false),
                '$' if self.peek(self.skip_cont(1)) == Some('{') => {
                    self.skipped(self.opens_parameter(self.skip_cont(1)));
                    self.pos += 1;
                }
                _ => self.pos += 1,
            }
        }
    }

    fn double_quoted_delimiter(&mut self, delimiter: &mut String) {
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '"' => break,
                '\\' => match self.peek(0) {
                    Some('\n') => self.pos += 1,
                    Some(next @ ('\\' | '"' | '$' | '`')) => {
                        delimiter.push(next);
                        self.pos += 1;
                    }
                    _ => delimiter.push('\\'),
                },
                _ => delimiter.push(c),
            }
        }
    }
}
