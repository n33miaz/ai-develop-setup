//! Split a shell command into the simple commands that would run.
//!
//! Quoted text and heredoc bodies stay inside words or bodies and never become
//! commands; command substitutions run, so their bodies are split recursively.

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
}

/// Split `input`; substitutions nested deeper than `depth` are not split.
pub fn parse(input: &str, dialect: Dialect, depth: u32) -> Script {
    let src: Vec<char> = if dialect == Dialect::Powershell {
        input.chars().map(ascii_quote).collect()
    } else {
        input.chars().collect()
    };
    let mut lexer = Lexer::new(src, dialect, depth, 0);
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

struct Lexer {
    src: Vec<char>,
    pos: usize,
    dialect: Dialect,
    depth: u32,
    out: Script,
    words: Vec<String>,
    word: Option<String>,
    skip_word: bool,
    pending: Vec<Heredoc>,
    nest: u32,
    stop_at_close: bool,
    level: usize,
    closed: bool,
    case_open: usize,
}

impl Lexer {
    fn new(src: Vec<char>, dialect: Dialect, depth: u32, nest: u32) -> Self {
        Lexer {
            src,
            pos: 0,
            dialect,
            depth,
            out: Script::default(),
            words: Vec::new(),
            word: None,
            skip_word: false,
            pending: Vec::new(),
            nest,
            stop_at_close: false,
            level: 0,
            closed: false,
            case_open: 0,
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.pos + ahead).copied()
    }

    fn push(&mut self, c: char) {
        self.word.get_or_insert_with(String::new).push(c);
    }

    fn push_text(&mut self, text: &str) {
        self.word.get_or_insert_with(String::new).push_str(text);
    }

    fn touch(&mut self) {
        self.word.get_or_insert_with(String::new);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take() {
            if self.skip_word {
                self.skip_word = false;
            } else {
                self.words.push(word);
                if self.words.len() == 3 && self.words[0] == "case" && self.words[2] == "in" {
                    self.case_open += 1;
                }
            }
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.skip_word = false;
        if self.words.len() == 1 && self.words[0] == "esac" {
            self.case_open = self.case_open.saturating_sub(1);
        }
        if !self.words.is_empty() {
            self.out.commands.push(std::mem::take(&mut self.words));
        }
    }

    fn run(&mut self) {
        let posix = self.dialect == Dialect::Posix;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\r' => {
                    let stop_parsing = !posix && self.word.as_deref() == Some("--%");
                    self.end_word();
                    self.pos += 1;
                    if stop_parsing {
                        self.raw_to_line_end();
                    }
                }
                '\n' => {
                    self.end_command();
                    self.pos += 1;
                    self.read_heredocs();
                }
                '&' if posix && self.peek(1) == Some('>') => {
                    self.pos += 1;
                    self.redirection('>');
                }
                ')' if self.case_open > 0
                    && !(self.words.is_empty() && self.word.as_deref() == Some("esac")) =>
                {
                    self.word = None;
                    self.words.clear();
                    self.skip_word = false;
                    self.pos += 1;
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
                '#' if self.word.is_none() => self.skip_line(),
                '\'' => {
                    self.pos += 1;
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
                }
                '"' => self.double_quoted(),
                '\\' if posix => {
                    self.pos += 1;
                    match self.peek(0) {
                        Some('\n') => self.pos += 1,
                        Some(next) => {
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
                    match self.peek(0) {
                        Some('\r') if self.peek(1) == Some('\n') => self.pos += 2,
                        Some('\n') => self.pos += 1,
                        Some(next) => {
                            self.push(next);
                            self.pos += 1;
                        }
                        None => {}
                    }
                }
                '$' => self.dollar(),
                '<' if !posix && self.peek(1) == Some('#') => self.skip_block_comment(),
                '<' | '>' => self.redirection(c),
                '@' if !posix && self.here_string_opens() => self.here_string(),
                _ => {
                    self.push(c);
                    self.pos += 1;
                }
            }
        }
        self.end_command();
    }

    fn skip_line(&mut self) {
        while let Some(c) = self.peek(0) {
            if c == '\n' {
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

    /// Text of a `$'...'` word with its ANSI-C escapes decoded.
    fn ansi_c_text(&mut self) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '\'' => break,
                '\\' => self.ansi_c_escape(&mut text),
                _ => text.push(c),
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
                self.hex_digits(3, 8).and_then(char::from_u32)
            }
            'x' => self.hex_digits(2, 16).and_then(char::from_u32),
            'u' => self.hex_digits(4, 16).and_then(char::from_u32),
            'U' => self.hex_digits(8, 16).and_then(char::from_u32),
            'c' => self.peek(0).map(|k| {
                self.pos += 1;
                char::from_u32(u32::from(k) & 0x1f).unwrap_or('\0')
            }),
            _ => None,
        };
        match decoded {
            Some(ch) => text.push(ch),
            None => {
                text.push('\\');
                text.push(next);
            }
        }
    }

    fn double_quoted(&mut self) {
        self.pos += 1;
        self.touch();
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
                    let decoded = self.hex_digits(8, 16).and_then(char::from_u32);
                    if self.peek(0) == Some('}') {
                        self.pos += 1;
                    }
                    self.push(decoded.unwrap_or('\u{fffd}'));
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
                '$' if self.peek(0) == Some('(')
                    || (self.peek(0) == Some('{') && self.dialect == Dialect::Posix) =>
                {
                    self.pos -= 1;
                    self.dollar();
                }
                _ => self.push(c),
            }
        }
    }

    fn dollar(&mut self) {
        match (self.peek(1), self.peek(2)) {
            (Some('('), Some('(')) if self.dialect == Dialect::Posix => {
                self.pos += 1;
                let body = self.paren_body();
                if is_arithmetic(&body) {
                    self.scan_substitutions(&body);
                } else {
                    self.substitute(&body);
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
                self.balanced('{', '}');
                self.touch();
            }
            (Some('\''), _) if self.dialect == Dialect::Posix => {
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
    /// top-level text, so quotes, comments, heredocs and expansions inside it nest.
    fn paren_body(&mut self) -> String {
        self.pos += 1;
        let start = self.pos.min(self.src.len());
        if self.nest >= NEST_LIMIT {
            self.pos = self.src.len();
            return String::new();
        }
        let mut sub = Lexer::new(self.src[start..].to_vec(), self.dialect, 0, self.nest + 1);
        sub.stop_at_close = true;
        sub.run();
        let end = start + sub.pos;
        self.pos = (end + usize::from(sub.closed)).min(self.src.len());
        self.src[start..end].iter().collect()
    }

    /// Body between `open` at the cursor and its matching `close`, quotes respected.
    fn balanced(&mut self, open: char, close: char) -> String {
        if self.nest >= NEST_LIMIT {
            self.pos = self.src.len();
            return String::new();
        }
        self.nest += 1;
        let body = self.balanced_scan(open, close);
        self.nest -= 1;
        body
    }

    fn balanced_scan(&mut self, open: char, close: char) -> String {
        self.pos += 1;
        let start = self.pos;
        let mut level = 1usize;
        let posix = self.dialect == Dialect::Posix;
        while let Some(c) = self.peek(0) {
            match c {
                '\\' if posix => self.pos += 1,
                '\'' => {
                    self.pos += 1;
                    self.until_quote('\'');
                    continue;
                }
                '"' => {
                    self.pos += 1;
                    self.skip_double_quoted();
                    continue;
                }
                '#' if posix && open == '(' && self.at_word_start(start) => {
                    while self.peek(0).is_some_and(|d| d != '\n') {
                        self.pos += 1;
                    }
                    continue;
                }
                c if c == open => level += 1,
                c if c == close => {
                    level -= 1;
                    if level == 0 {
                        let body = self.src[start..self.pos].iter().collect();
                        self.pos += 1;
                        return body;
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        self.pos = self.pos.min(self.src.len());
        self.src[start.min(self.src.len())..].iter().collect()
    }

    fn at_word_start(&self, start: usize) -> bool {
        self.pos == start
            || self
                .src
                .get(self.pos - 1)
                .is_some_and(|p| p.is_whitespace() || matches!(p, ';' | '&' | '|' | '(' | ')'))
    }

    /// Skip to the closing `"`; substitutions inside open their own quote contexts.
    fn skip_double_quoted(&mut self) {
        while let Some(c) = self.peek(0) {
            match c {
                '"' => {
                    self.pos += 1;
                    return;
                }
                '\\' if self.dialect == Dialect::Posix => self.pos += 2,
                '`' if self.dialect != Dialect::Posix => self.pos += 2,
                '`' => {
                    self.pos += 1;
                    self.backtick_body(true);
                }
                '$' if self.peek(1) == Some('(') => {
                    self.pos += 1;
                    self.balanced('(', ')');
                }
                '$' if self.peek(1) == Some('{') => {
                    self.pos += 1;
                    self.balanced('{', '}');
                }
                _ => self.pos += 1,
            }
        }
        self.pos = self.pos.min(self.src.len());
    }

    fn substitute(&mut self, body: &str) {
        if self.depth == 0 {
            return;
        }
        let inner = parse(body, self.dialect, self.depth - 1);
        self.out.commands.extend(inner.commands);
        self.out.bodies.extend(inner.bodies);
    }

    fn redirection(&mut self, c: char) {
        let all_streams = self.dialect == Dialect::Powershell && self.word.as_deref() == Some("*");
        if all_streams
            || self
                .word
                .as_deref()
                .is_some_and(|w| !w.is_empty() && w.chars().all(|d| d.is_ascii_digit()))
        {
            self.word = None;
        }
        self.end_word();
        let posix = self.dialect == Dialect::Posix;
        if posix && self.peek(1) == Some('(') {
            self.pos += 1;
            let body = self.paren_body();
            self.substitute(&body);
            self.skip_word = false;
            return;
        }
        if posix && c == '<' && self.peek(1) == Some('<') {
            if self.peek(2) == Some('<') {
                self.pos += 3;
                self.skip_word = true;
            } else {
                self.pos += 2;
                self.heredoc_operator();
            }
            return;
        }
        self.pos += 1;
        while matches!(self.peek(0), Some('>' | '&' | '|')) {
            self.pos += 1;
        }
        self.skip_word = true;
    }

    fn heredoc_operator(&mut self) {
        let strip_tabs = self.peek(0) == Some('-');
        if strip_tabs {
            self.pos += 1;
        }
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
        let mut delimiter = String::new();
        let mut expands = true;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => break,
                '$' if self.peek(1) == Some('\'') => {
                    expands = false;
                    self.pos += 2;
                    delimiter.push_str(&self.ansi_c_text());
                }
                '$' if self.peek(1) == Some('"') => self.pos += 1,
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
                    expands = false;
                    self.pos += 1;
                    match self.peek(0) {
                        Some('\n') => self.pos += 1,
                        Some(next) => {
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
                let line = line.strip_suffix('\r').unwrap_or(&line);
                let bare = if doc.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line
                };
                if bare == doc.delimiter {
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
            return;
        }
        let mut inner = Lexer::new(
            text.chars().collect(),
            self.dialect,
            self.depth,
            self.nest + 1,
        );
        let backtick_runs = self.dialect == Dialect::Posix;
        while let Some(c) = inner.peek(0) {
            match c {
                '`' if !backtick_runs => inner.pos += 2,
                '\\' if backtick_runs => inner.pos += 2,
                '`' if backtick_runs => {
                    inner.pos += 1;
                    let body = inner.backtick_body(false);
                    inner.substitute(&body);
                }
                '$' if inner.peek(1) == Some('(') => inner.dollar(),
                _ => inner.pos += 1,
            }
        }
        self.out.commands.extend(inner.out.commands);
        self.out.bodies.extend(inner.out.bodies);
    }

    fn double_quoted_delimiter(&mut self, delimiter: &mut String) {
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '"' => break,
                '\\' => match self.peek(0) {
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

    /// After `--%` PowerShell passes the rest of the line (up to a pipe) as it is.
    fn raw_to_line_end(&mut self) {
        let mut raw = String::new();
        while let Some(c) = self.peek(0) {
            if matches!(c, '\n' | '|') {
                break;
            }
            self.pos += 1;
            if c.is_whitespace() {
                if !raw.is_empty() {
                    self.words.push(std::mem::take(&mut raw));
                }
            } else {
                raw.push(c);
            }
        }
        if !raw.is_empty() {
            self.words.push(raw);
        }
    }

    /// A here-string opens with `@'` or `@"` that ends its line.
    fn here_string_opens(&self) -> bool {
        if !matches!(self.peek(1), Some('\'' | '"')) {
            return false;
        }
        let mut ahead = 2;
        while matches!(self.peek(ahead), Some(' ' | '\t' | '\r')) {
            ahead += 1;
        }
        self.peek(ahead) == Some('\n')
    }

    fn here_string(&mut self) {
        let quote = self.peek(1).unwrap_or('\'');
        self.pos += 2;
        let start = self.pos;
        while self.pos < self.src.len() {
            if self.peek(0) == Some('\n')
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

/// `$((...))` is arithmetic only when the first `(` of the body closes at its end.
fn is_arithmetic(body: &str) -> bool {
    if !body.starts_with('(') || !body.ends_with(')') {
        return false;
    }
    let mut level = 0usize;
    let last = body.chars().count() - 1;
    for (i, c) in body.chars().enumerate() {
        match c {
            '(' => level += 1,
            ')' => {
                level = level.saturating_sub(1);
                if level == 0 && i < last {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}
