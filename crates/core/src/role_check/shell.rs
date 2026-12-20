//! Split a shell command into the simple commands that would run.
//!
//! Quoted text and heredoc bodies stay inside words or bodies and never become
//! commands; command substitutions run, so their bodies are split recursively.

use std::rc::Rc;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Dialect {
    Posix,
    Powershell,
}

/// Simple commands and heredoc bodies of one script, substitutions included.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Script {
    pub commands: Vec<Vec<String>>,
    pub bodies: Vec<String>,
    /// Part of the input was not split (nesting limit reached): callers must fail closed.
    pub incomplete: bool,
}

/// Split `input`; substitutions nested deeper than `depth` are not split.
pub fn parse(input: &str, dialect: Dialect, depth: u32) -> Script {
    let src: Rc<[char]> = if dialect == Dialect::Powershell {
        input.chars().map(ascii_quote).collect()
    } else {
        input.chars().collect()
    };
    let mut lexer = Lexer::new(src, 0, dialect, depth, 0);
    lexer.run();
    lexer.out
}

/// Deepest nesting of substitutions, quotes and expansions that is still scanned.
const NEST_LIMIT: u32 = 32;

/// PowerShell treats typographic quotes as the ASCII ones.
fn ascii_quote(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
        _ => c,
    }
}

struct Heredoc {
    delimiter: String,
    strip_tabs: bool,
    expands: bool,
}

struct CaseArm {
    pattern: bool,
    paren: usize,
    /// The pattern opened with `(`, so even `esac` is a pattern word.
    lead: bool,
}

/// Words that may precede `case` in the same simple command.
const CASE_PREFIX: &[&str] = &[
    "if", "then", "elif", "else", "do", "while", "until", "!", "time", "{", "coproc",
];

struct Lexer {
    src: Rc<[char]>,
    pos: usize,
    dialect: Dialect,
    depth: u32,
    out: Script,
    words: Vec<String>,
    plain: Vec<bool>,
    word: Option<String>,
    quoted: bool,
    skip_word: bool,
    pending: Vec<Heredoc>,
    nest: u32,
    stop_at_close: bool,
    level: usize,
    closed: bool,
    cases: Vec<CaseArm>,
    case_wait: bool,
    /// Only finds where the text ends; substitutions are left to the caller.
    scan: bool,
    after_quote: bool,
}

impl Lexer {
    fn new(src: Rc<[char]>, pos: usize, dialect: Dialect, depth: u32, nest: u32) -> Self {
        Lexer {
            src,
            pos,
            dialect,
            depth,
            out: Script::default(),
            words: Vec::new(),
            plain: Vec::new(),
            word: None,
            quoted: false,
            skip_word: false,
            pending: Vec::new(),
            nest,
            stop_at_close: false,
            level: 0,
            closed: false,
            cases: Vec::new(),
            case_wait: false,
            scan: false,
            after_quote: false,
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.pos + ahead).copied()
    }

    fn push(&mut self, c: char) {
        self.after_quote = false;
        self.word.get_or_insert_with(String::new).push(c);
    }

    fn push_text(&mut self, text: &str) {
        self.after_quote = false;
        self.word.get_or_insert_with(String::new).push_str(text);
    }

    /// Offset of the `n`-th char after the cursor once `\<newline>` pairs are removed.
    fn nth(&self, n: usize) -> usize {
        let mut ahead = 0;
        for _ in 0..n {
            ahead = self.skip_cont(ahead + 1);
        }
        ahead
    }

    fn is_newline(&self, c: char) -> bool {
        c == '\n' || (c == '\r' && self.dialect == Dialect::Powershell)
    }

    /// PowerShell starts a new token here, so `#`, `<#` and `@'` are special.
    fn token_start(&self) -> bool {
        let Some(word) = self.word.as_deref() else {
            return true;
        };
        if self.after_quote || word.ends_with(',') {
            return true;
        }
        let first = self.words.first().map_or(word, String::as_str);
        if !first.starts_with(|c: char| c == '$' || c.is_ascii_digit()) {
            return false;
        }
        let tail = word
            .rsplit(['=', '+', '-', '*', '/', '%', ','])
            .next()
            .unwrap_or("");
        tail.is_empty() || tail.starts_with('$') || tail.chars().all(|c| c.is_ascii_digit())
    }

    /// PowerShell ends a token that starts with a quote at its closing quote.
    fn end_quoted_token(&mut self, starts: bool) {
        if starts && self.dialect == Dialect::Powershell {
            self.end_word();
        }
    }

    /// A PowerShell `#` or `<#` inside a token may or may not open a comment;
    /// if reading it as text could open a quote or an expansion, fail closed.
    fn ambiguous_comment(&mut self, opener: usize) {
        let rest = &self.src[(self.pos + opener).min(self.src.len())..];
        let end = if opener == 2 {
            rest.windows(2)
                .position(|w| w == ['#', '>'])
                .unwrap_or(rest.len())
        } else {
            rest.iter()
                .position(|&c| self.is_newline(c))
                .unwrap_or(rest.len())
        };
        if rest[..end].iter().any(|c| "'\"`$@".contains(*c)) {
            self.out.incomplete = true;
        }
    }

    fn touch(&mut self) {
        self.word.get_or_insert_with(String::new);
    }

    fn end_word(&mut self) {
        let quoted = std::mem::take(&mut self.quoted);
        let Some(word) = self.word.take() else {
            return;
        };
        if self.skip_word {
            self.skip_word = false;
            return;
        }
        let opens = word == "in" && !quoted && self.opens_case();
        self.words.push(word);
        self.plain.push(!quoted);
        if opens {
            self.cases.push(CaseArm {
                pattern: true,
                paren: 0,
                lead: false,
            });
            self.case_wait = false;
            self.flush_words();
        }
    }

    fn flush_words(&mut self) {
        self.plain.clear();
        if !self.words.is_empty() {
            self.out.commands.push(std::mem::take(&mut self.words));
        }
    }

    /// Index of an unquoted `case` that starts the current command, after any
    /// keyword that may precede it.
    fn case_head(&self) -> Option<usize> {
        let mut i = 0;
        while i < self.words.len() && self.plain[i] {
            let w = self.words[i].as_str();
            let next = self.words.get(i + 1).map(String::as_str);
            if w == "function" && next.is_some() {
                i += 2;
            } else if w == "time" && next.is_some_and(|p| p.starts_with('-')) {
                i += 1;
                while self.words.get(i).is_some_and(|p| p.starts_with('-')) {
                    i += 1;
                }
            } else if w == "coproc"
                && next.is_some_and(|n| n != "case" && !CASE_PREFIX.contains(&n))
                && self
                    .words
                    .get(i + 2)
                    .is_some_and(|c| c == "case" || CASE_PREFIX.contains(&c.as_str()))
            {
                i += 2;
            } else if CASE_PREFIX.contains(&w) {
                i += 1;
            } else {
                break;
            }
        }
        (i < self.words.len() && self.plain[i] && self.words[i] == "case").then_some(i)
    }

    /// The `in` about to be pushed completes `case WORD in`, on one line or after a newline.
    fn opens_case(&self) -> bool {
        if self.dialect != Dialect::Posix {
            return false;
        }
        if self.words.is_empty() {
            return self.case_wait;
        }
        matches!(self.case_head(), Some(i) if self.words.len() == i + 2)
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

    fn end_command(&mut self) {
        self.end_word();
        self.skip_word = false;
        if self.words.len() == 1 && self.words[0] == "esac" && self.plain[0] {
            self.cases.pop();
        }
        if !self.words.is_empty() {
            self.case_wait = matches!(self.case_head(), Some(i) if self.words.len() == i + 2);
        }
        self.flush_words();
    }

    fn blank(&mut self) {
        let stop_parsing = self.dialect == Dialect::Powershell
            && !self.quoted
            && self.word.as_deref() == Some("--%");
        self.end_word();
        self.pos += 1;
        if stop_parsing {
            self.raw_to_line_end();
        }
    }

    fn run(&mut self) {
        let posix = self.dialect == Dialect::Posix;
        while let Some(c) = self.peek(0) {
            match c {
                '\r' if !posix => {
                    self.end_command();
                    self.pos += 1;
                }
                // bash keeps `\r` in the word and Git Bash drops it, so neither splits there.
                '\r' => {
                    let next = self.src[self.pos..].iter().find(|&&n| n != '\r');
                    if self.word.is_none() && next == Some(&'#') {
                        self.out.incomplete = true;
                    }
                    self.pos += 1;
                }
                ' ' | '\t' => self.blank(),
                c if !posix && c != '\n' && c.is_whitespace() => self.blank(),
                '\n' => {
                    self.end_command();
                    self.pos += 1;
                    self.read_heredocs();
                }
                '&' if posix && self.peek(self.nth(1)) == Some('>') => {
                    self.pos += self.nth(1);
                    self.redirection('>');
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
                    if let Some(arm) = self.cases.last_mut() {
                        if arm.paren > 0 {
                            arm.paren -= 1;
                            self.touch();
                        } else {
                            arm.pattern = false;
                            arm.lead = false;
                            self.word = None;
                            self.quoted = false;
                            self.words.clear();
                            self.plain.clear();
                            self.skip_word = false;
                        }
                    }
                    self.pos += 1;
                }
                '|' if self.in_pattern() => {
                    self.end_word();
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
                    self.end_command();
                    self.closed = true;
                    return;
                }
                '(' | ')' => {
                    if c == '(' {
                        self.level += 1;
                    } else {
                        self.level = self.level.saturating_sub(1);
                    }
                    self.end_command();
                    self.pos += 1;
                }
                '{' | '}' if !posix => {
                    self.end_command();
                    self.pos += 1;
                }
                ';' | '&' | '|' => {
                    self.end_command();
                    self.pos += 1;
                }
                '#' if self.word.is_none() || (!posix && self.token_start()) => {
                    self.end_word();
                    self.skip_line();
                }
                '#' if !posix => {
                    self.ambiguous_comment(1);
                    self.push('#');
                    self.pos += 1;
                }
                '\'' => {
                    let starts = self.word.is_none();
                    self.pos += 1;
                    self.quoted = true;
                    loop {
                        let text = self.until_quote('\'');
                        self.push_text(&text);
                        if !posix && self.peek(0) == Some('\'') {
                            self.push('\'');
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    self.after_quote = true;
                    self.end_quoted_token(starts);
                }
                '"' => {
                    let starts = self.word.is_none();
                    self.double_quoted();
                    self.after_quote = true;
                    self.end_quoted_token(starts);
                }
                '\\' if posix => {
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
                '`' if posix => {
                    self.pos += 1;
                    let body = self.backtick_body(false);
                    self.substitute(&body);
                    self.touch();
                }
                '`' => {
                    self.pos += 1;
                    self.quoted = true;
                    match self.peek(0) {
                        Some('\r') if self.word.is_none() && self.peek(1) == Some('\n') => {
                            self.pos += 2;
                        }
                        Some('\r' | '\n') if self.word.is_none() => self.pos += 1,
                        Some('u') if self.peek(1) == Some('{') => {
                            self.pos += 2;
                            let ch = self.unicode_escape();
                            self.push(ch);
                        }
                        Some(next) => {
                            self.push(next);
                            self.pos += 1;
                        }
                        None => {}
                    }
                }
                '$' => self.dollar(),
                '<' if !posix && self.peek(1) == Some('#') && self.token_start() => {
                    self.end_word();
                    self.skip_block_comment();
                }
                '<' if !posix && self.peek(1) == Some('#') => {
                    self.ambiguous_comment(2);
                    self.push('<');
                    self.pos += 1;
                }
                '<' | '>'
                    if !posix && self.word.as_deref().is_some_and(|w| !self.is_fd_prefix(w)) =>
                {
                    self.push(c);
                    self.pos += 1;
                }
                '<' | '>' => self.redirection(c),
                '@' if !posix && self.here_string_opens() => {
                    if self.token_start() {
                        self.here_string();
                    } else {
                        self.out.incomplete = true;
                        self.push(c);
                        self.pos += 1;
                    }
                }
                _ => {
                    self.push(c);
                    self.pos += 1;
                }
            }
        }
        self.end_command();
    }

    /// PowerShell `` `u{hex} ``, with the cursor after `u{`.
    fn unicode_escape(&mut self) -> char {
        let decoded = self.hex_digits(8, 16).and_then(char::from_u32);
        if self.peek(0) == Some('}') {
            self.pos += 1;
        }
        decoded.unwrap_or('\u{fffd}')
    }

    fn skip_line(&mut self) {
        while let Some(c) = self.peek(0) {
            if self.is_newline(c) {
                break;
            }
            self.pos += 1;
        }
    }

    fn skip_block_comment(&mut self) {
        self.pos += 2;
        while self.pos < self.src.len() && !(self.peek(0) == Some('#') && self.peek(1) == Some('>'))
        {
            self.pos += 1;
        }
        self.pos = (self.pos + 2).min(self.src.len());
    }

    fn until_quote(&mut self, quote: char) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if c == quote {
                break;
            }
            text.push(c);
        }
        text
    }

    /// Body of a POSIX backquote substitution: a backslash is dropped only
    /// before `$`, a backquote or another backslash (and `"` inside double quotes).
    fn backtick_body(&mut self, in_double_quotes: bool) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '`' => break,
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
        let mut decoder = Lexer::new(raw, 0, Dialect::Posix, 0, self.nest);
        let mut text = String::new();
        while let Some(c) = decoder.peek(0) {
            decoder.pos += 1;
            if c == '\\' {
                decoder.ansi_c_escape(&mut text);
            } else {
                text.push(c);
            }
        }
        if let Some(nul) = text.find('\0') {
            text.truncate(nul);
        }
        text
    }

    fn hex_digits(&mut self, max: usize, radix: u32) -> Option<u32> {
        let mut value = 0u32;
        let mut count = 0;
        while count < max {
            match self.peek(0).and_then(|d| d.to_digit(radix)) {
                Some(d) => {
                    value = value.saturating_mul(radix).saturating_add(d);
                    self.pos += 1;
                    count += 1;
                }
                None => break,
            }
        }
        (count > 0).then_some(value)
    }

    fn ansi_c_escape(&mut self, text: &mut String) {
        let Some(next) = self.peek(0) else {
            text.push('\\');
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
            '0'..='7' => {
                self.pos -= 1;
                self.hex_digits(3, 8).and_then(|v| char::from_u32(v & 0xff))
            }
            'x' => self.hex_digits(2, 16).and_then(char::from_u32),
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
            Some(ch) => text.push(ch),
            None => {
                text.push('\\');
                text.extend(&self.src[from..self.pos]);
            }
        }
    }

    fn double_quoted(&mut self) {
        self.pos += 1;
        self.touch();
        self.quoted = true;
        let escape = if self.dialect == Dialect::Posix {
            '\\'
        } else {
            '`'
        };
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '"' if self.dialect != Dialect::Posix && self.peek(0) == Some('"') => {
                    self.push('"');
                    self.pos += 1;
                }
                '"' => return,
                '`' if self.dialect != Dialect::Posix
                    && self.peek(0) == Some('u')
                    && self.peek(1) == Some('{') =>
                {
                    self.pos += 2;
                    let decoded = self.unicode_escape();
                    self.push(decoded);
                }
                c if c == escape && self.dialect == Dialect::Posix => match self.peek(0) {
                    Some('\n') => self.pos += 1,
                    Some(next @ ('$' | '`' | '"' | '\\')) => {
                        self.push(next);
                        self.pos += 1;
                    }
                    _ => self.push('\\'),
                },
                c if c == escape => {
                    if let Some(next) = self.peek(0) {
                        self.push(next);
                        self.pos += 1;
                    }
                }
                '`' => {
                    let body = self.backtick_body(true);
                    self.substitute(&body);
                }
                '$' if matches!(self.peek(self.skip_cont(0)), Some('(' | '{')) => {
                    self.pos -= 1;
                    self.dollar_in(true);
                }
                _ => self.push(c),
            }
        }
    }

    /// Offset past the `\<newline>` pairs a POSIX shell removes before the char at `ahead`.
    fn skip_cont(&self, mut ahead: usize) -> usize {
        if self.dialect == Dialect::Posix {
            while self.peek(ahead) == Some('\\') && self.peek(ahead + 1) == Some('\n') {
                ahead += 2;
            }
        }
        ahead
    }

    fn dollar(&mut self) {
        self.dollar_in(false);
    }

    fn dollar_in(&mut self, in_double_quotes: bool) {
        self.pos += self.skip_cont(1) - 1;
        match (self.peek(1), self.peek(self.skip_cont(2))) {
            (Some('('), Some('(')) if self.dialect == Dialect::Posix => {
                self.pos += 1;
                let body = self.paren_body();
                if !self.scan {
                    if self.is_arithmetic(&body) {
                        self.scan_substitutions(&body);
                    } else {
                        self.substitute(&body);
                    }
                }
                self.touch();
            }
            (Some('('), _) => {
                self.pos += 1;
                let body = self.paren_body();
                self.substitute(&body);
                self.touch();
            }
            (Some('"'), _) if self.dialect == Dialect::Posix => {
                self.pos += 1;
                self.double_quoted();
            }
            (Some('{'), _) => {
                self.pos += 1;
                self.braced(in_double_quotes);
                self.touch();
            }
            (Some('\''), _) if self.dialect == Dialect::Posix => {
                self.quoted = true;
                self.pos += 2;
                let text = self.ansi_c_text();
                self.push_text(&text);
            }
            _ => {
                self.push('$');
                self.pos += 1;
            }
        }
    }

    /// Body of the `(...)` at the cursor, found by lexing it with the same rules as
    /// top-level text, so quotes, comments, heredocs and expansions nest.
    fn paren_body(&mut self) -> String {
        self.pos += 1;
        let start = self.pos.min(self.src.len());
        if self.nest >= NEST_LIMIT {
            self.out.incomplete = true;
            self.pos = self.src.len();
            return String::new();
        }
        let mut sub = Lexer::new(Rc::clone(&self.src), start, self.dialect, 0, self.nest + 1);
        sub.stop_at_close = true;
        sub.scan = true;
        sub.run();
        self.out.incomplete |= sub.out.incomplete;
        let end = sub.pos.min(self.src.len());
        self.pos = (end + usize::from(sub.closed)).min(self.src.len());
        self.src[start..end].iter().collect()
    }

    /// Text after the `{` of a `${...}` at the cursor.
    fn braced(&mut self, in_double_quotes: bool) {
        if self.nest >= NEST_LIMIT {
            self.out.incomplete = true;
            self.pos = self.src.len();
            return;
        }
        self.nest += 1;
        if self.dialect == Dialect::Posix {
            self.braced_posix(in_double_quotes);
        } else {
            self.braced_powershell();
        }
        self.nest -= 1;
    }

    /// PowerShell takes everything up to `}` as the variable name; a backtick escapes.
    fn braced_powershell(&mut self) {
        self.pos += 1;
        while let Some(c) = self.peek(0) {
            self.pos += if c == '`' { 2 } else { 1 };
            if c == '}' {
                break;
            }
        }
        self.pos = self.pos.min(self.src.len());
    }

    /// POSIX parameter expansion: only `${` nests, quotes and substitutions inside are respected.
    fn braced_posix(&mut self, in_double_quotes: bool) {
        self.pos += 1;
        let mut level = 1usize;
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.pos += 2,
                '\'' if in_double_quotes => self.ambiguous_quote(),
                '\'' => {
                    self.pos += 1;
                    self.until_quote('\'');
                }
                '$' if !in_double_quotes && self.peek(self.skip_cont(1)) == Some('\'') => {
                    self.pos += self.skip_cont(1) + 1;
                    self.ansi_c_text();
                }
                '`' => {
                    self.pos += 1;
                    let body = self.backtick_body(in_double_quotes);
                    self.substitute(&body);
                }
                '"' => {
                    self.pos += 1;
                    self.skip_double_quoted();
                }
                '$' if self.peek(self.skip_cont(1)) == Some('(') => {
                    self.pos += self.skip_cont(1);
                    self.paren_body();
                }
                '$' if self.peek(self.skip_cont(1)) == Some('{') => {
                    level += 1;
                    self.pos += self.skip_cont(1) + 1;
                }
                '}' => {
                    level -= 1;
                    self.pos += 1;
                    if level == 0 {
                        return;
                    }
                }
                _ => self.pos += 1,
            }
        }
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

    /// Skip to the closing `"`; substitutions inside open their own quote contexts.
    fn skip_double_quoted(&mut self) {
        while let Some(c) = self.peek(0) {
            match c {
                '"' => {
                    self.pos += 1;
                    return;
                }
                '\\' => self.pos += 2,
                '`' => {
                    self.pos += 1;
                    self.backtick_body(true);
                }
                '$' if self.peek(self.skip_cont(1)) == Some('(') => {
                    self.pos += self.skip_cont(1);
                    self.paren_body();
                }
                '$' if self.peek(self.skip_cont(1)) == Some('{') => {
                    self.pos += self.skip_cont(1);
                    self.braced(true);
                }
                _ => self.pos += 1,
            }
        }
        self.pos = self.pos.min(self.src.len());
    }

    fn substitute(&mut self, body: &str) {
        if self.scan {
            return;
        }
        if self.depth == 0 {
            self.out.incomplete |= !body.trim().is_empty();
            return;
        }
        let inner = parse(body, self.dialect, self.depth - 1);
        self.out.commands.extend(inner.commands);
        self.out.bodies.extend(inner.bodies);
        self.out.incomplete |= inner.incomplete;
    }

    fn redirection(&mut self, c: char) {
        if !self.quoted && self.word.as_deref().is_some_and(|w| self.is_fd_prefix(w)) {
            self.word = None;
        }
        self.end_word();
        let posix = self.dialect == Dialect::Posix;
        if posix && self.peek(self.nth(1)) == Some('(') {
            self.pos += self.nth(1);
            let body = self.paren_body();
            self.substitute(&body);
            self.skip_word = false;
            return;
        }
        if posix && c == '<' && self.peek(self.nth(1)) == Some('<') {
            if self.peek(self.nth(2)) == Some('<') {
                self.pos += self.nth(2) + 1;
                self.skip_word = true;
            } else {
                self.pos += self.nth(1) + 1;
                self.heredoc_operator();
            }
            return;
        }
        self.pos += 1;
        while matches!(self.peek(self.skip_cont(0)), Some('>' | '&' | '|')) {
            self.pos += self.skip_cont(0) + 1;
        }
        self.skip_word = true;
    }

    /// A descriptor before a redirection operator: `2>`, `*>` (PowerShell), `{fd}>` (bash).
    fn is_fd_prefix(&self, word: &str) -> bool {
        if word.is_empty() {
            return false;
        }
        match self.dialect {
            Dialect::Powershell => word == "*" || word.chars().all(|d| d.is_ascii_digit()),
            Dialect::Posix => {
                word.chars().all(|d| d.is_ascii_digit())
                    || word
                        .strip_prefix('{')
                        .and_then(|w| w.strip_suffix('}'))
                        .is_some_and(|name| {
                            !name.is_empty()
                                && !name.starts_with(|d: char| d.is_ascii_digit())
                                && name.chars().all(|d| d.is_ascii_alphanumeric() || d == '_')
                        })
            }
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
        self.pending.push(Heredoc {
            delimiter,
            strip_tabs,
            expands,
        });
    }

    fn read_heredocs(&mut self) {
        for doc in std::mem::take(&mut self.pending) {
            let mut body = String::new();
            while self.pos < self.src.len() {
                let start = self.pos;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.pos += 1;
                }
                let line: String = self.src[start..self.pos].iter().collect();
                self.pos = (self.pos + 1).min(self.src.len());
                let bare = if doc.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    &line
                };
                // bash compares `\r` too, Git Bash drops it: when they disagree, fail closed.
                let kept = bare == doc.delimiter;
                let dropped = bare.replace('\r', "") == doc.delimiter.replace('\r', "");
                if kept != dropped {
                    self.out.incomplete = true;
                }
                if kept || dropped {
                    break;
                }
                body.push_str(bare);
                body.push('\n');
            }
            if doc.expands {
                self.scan_substitutions(&body);
            }
            self.out.bodies.push(body);
        }
    }

    /// Substitutions inside text that otherwise stays data (unquoted heredocs, here-strings).
    fn scan_substitutions(&mut self, text: &str) {
        if self.nest >= NEST_LIMIT {
            self.out.incomplete = true;
            return;
        }
        let mut inner = Lexer::new(
            text.chars().collect(),
            0,
            self.dialect,
            self.depth,
            self.nest + 1,
        );
        inner.scan = self.scan;
        let backtick_runs = self.dialect == Dialect::Posix;
        while let Some(c) = inner.peek(0) {
            match c {
                '`' if !backtick_runs => inner.pos += 2,
                '\\' if backtick_runs => inner.pos += 2,
                '`' if backtick_runs => {
                    // bash keeps `\"` here and dash drops the backslash: split both readings.
                    inner.pos += 1;
                    let start = inner.pos;
                    let body = inner.backtick_body(false);
                    let end = inner.pos;
                    inner.pos = start;
                    let dash = inner.backtick_body(true);
                    inner.pos = end;
                    inner.substitute(&body);
                    if dash != body {
                        inner.substitute(&dash);
                    }
                }
                '$' if inner.peek(inner.skip_cont(1)) == Some('(') => inner.dollar(),
                _ => inner.pos += 1,
            }
        }
        self.out.commands.extend(inner.out.commands);
        self.out.bodies.extend(inner.out.bodies);
        self.out.incomplete |= inner.out.incomplete;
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

    /// `$((...))` is arithmetic only when the first `(` of the body closes at its
    /// end; quotes and comments are read as in a subshell.
    fn is_arithmetic(&self, body: &str) -> bool {
        let chars: Rc<[char]> = body.chars().collect();
        let mut sub = Lexer::new(chars, 0, self.dialect, 0, self.nest + 1);
        let open = sub.skip_cont(0);
        if sub.peek(open) != Some('(') {
            return false;
        }
        sub.pos = open + 1;
        sub.stop_at_close = true;
        sub.scan = true;
        sub.run();
        sub.closed && sub.pos + 1 == sub.src.len()
    }

    /// After `--%` PowerShell passes the rest of the line (up to a pipe) as it is.
    fn raw_to_line_end(&mut self) {
        let mut raw = String::new();
        while let Some(c) = self.peek(0) {
            if matches!(c, '\n' | '\r' | '|') || (c == '&' && self.peek(1) == Some('&')) {
                break;
            }
            self.pos += 1;
            if c.is_whitespace() {
                if !raw.is_empty() {
                    self.words.push(std::mem::take(&mut raw));
                    self.plain.push(false);
                }
            } else {
                raw.push(c);
            }
        }
        if !raw.is_empty() {
            self.words.push(raw);
            self.plain.push(false);
        }
    }

    /// A here-string opens with `@'` or `@"` that ends its line.
    fn here_string_opens(&self) -> bool {
        if !matches!(self.peek(1), Some('\'' | '"')) {
            return false;
        }
        let mut ahead = 2;
        while self
            .peek(ahead)
            .is_some_and(|c| c.is_whitespace() && !self.is_newline(c))
        {
            ahead += 1;
        }
        self.peek(ahead).is_some_and(|c| self.is_newline(c))
    }

    fn here_string(&mut self) {
        let quote = self.peek(1).unwrap_or('\'');
        self.pos += 2;
        let start = self.pos;
        while self.pos < self.src.len() {
            if self.peek(0).is_some_and(|c| self.is_newline(c))
                && self.peek(1) == Some(quote)
                && self.peek(2) == Some('@')
            {
                break;
            }
            self.pos += 1;
        }
        let body: String = self.src[start..self.pos].iter().collect();
        self.pos = (self.pos + 3).min(self.src.len());
        if quote == '"' {
            self.scan_substitutions(&body);
        }
        self.touch();
    }
}
