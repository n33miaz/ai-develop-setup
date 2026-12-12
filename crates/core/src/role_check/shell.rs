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
    let mut lexer = Lexer {
        src: input.chars().collect(),
        pos: 0,
        dialect,
        depth,
        out: Script::default(),
        words: Vec::new(),
        word: None,
        skip_word: false,
        pending: Vec::new(),
    };
    lexer.run();
    lexer.out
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
}

impl Lexer {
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
            }
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.skip_word = false;
        if !self.words.is_empty() {
            self.out.commands.push(std::mem::take(&mut self.words));
        }
    }

    fn run(&mut self) {
        let posix = self.dialect == Dialect::Posix;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\r' => {
                    self.end_word();
                    self.pos += 1;
                }
                '\n' => {
                    self.end_command();
                    self.pos += 1;
                    self.read_heredocs();
                }
                ';' | '&' | '|' | '(' | ')' => {
                    self.end_command();
                    self.pos += 1;
                }
                '#' if self.word.is_none() => self.skip_line(),
                '\'' => {
                    self.pos += 1;
                    let text = self.until_quote('\'');
                    self.push_text(&text);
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
                    let body = self.until_unescaped('`');
                    self.substitute(&body);
                    self.touch();
                }
                '`' => {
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
                '$' => self.dollar(),
                '<' if !posix && self.peek(1) == Some('#') => self.skip_block_comment(),
                '<' | '>' => self.redirection(c),
                '@' if !posix
                    && matches!(self.peek(1), Some('\'' | '"'))
                    && self.word.is_none() =>
                {
                    self.here_string()
                }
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

    fn until_unescaped(&mut self, end: char) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if c == '\\' {
                if let Some(next) = self.peek(0) {
                    text.push(next);
                    self.pos += 1;
                }
                continue;
            }
            if c == end {
                break;
            }
            text.push(c);
        }
        text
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
                '"' => return,
                c if c == escape => {
                    if let Some(next) = self.peek(0) {
                        self.push(next);
                        self.pos += 1;
                    }
                }
                '`' => {
                    let body = self.until_unescaped('`');
                    self.substitute(&body);
                }
                '$' if self.peek(0) == Some('(') => {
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
                self.balanced('(', ')');
                self.touch();
            }
            (Some('('), _) => {
                self.pos += 1;
                let body = self.balanced('(', ')');
                self.substitute(&body);
                self.touch();
            }
            (Some('{'), _) => {
                self.pos += 1;
                self.balanced('{', '}');
                self.touch();
            }
            (Some('\''), _) if self.dialect == Dialect::Posix => {
                self.pos += 2;
                let text = self.until_unescaped('\'');
                self.push_text(&text);
            }
            _ => {
                self.push('$');
                self.pos += 1;
            }
        }
    }

    /// Body between `open` at the cursor and its matching `close`, quotes respected.
    fn balanced(&mut self, open: char, close: char) -> String {
        self.pos += 1;
        let start = self.pos;
        let mut level = 1usize;
        while let Some(c) = self.peek(0) {
            match c {
                '\\' if self.dialect == Dialect::Posix => self.pos += 1,
                '\'' => {
                    self.pos += 1;
                    self.until_quote('\'');
                    continue;
                }
                '"' => {
                    self.pos += 1;
                    self.until_unescaped('"');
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

    fn substitute(&mut self, body: &str) {
        if self.depth == 0 {
            return;
        }
        let inner = parse(body, self.dialect, self.depth - 1);
        self.out.commands.extend(inner.commands);
        self.out.bodies.extend(inner.bodies);
    }

    fn redirection(&mut self, c: char) {
        if self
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
            let body = self.balanced('(', ')');
            self.substitute(&body);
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
                '\'' | '"' => {
                    expands = false;
                    self.pos += 1;
                    delimiter.push_str(&self.until_quote(c));
                }
                '\\' => {
                    expands = false;
                    self.pos += 1;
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
        let mut inner = Lexer {
            src: text.chars().collect(),
            pos: 0,
            dialect: self.dialect,
            depth: self.depth,
            out: Script::default(),
            words: Vec::new(),
            word: None,
            skip_word: false,
            pending: Vec::new(),
        };
        let backtick_runs = self.dialect == Dialect::Posix;
        while let Some(c) = inner.peek(0) {
            match c {
                '\\' if backtick_runs => inner.pos += 2,
                '`' if backtick_runs => {
                    inner.pos += 1;
                    let body = inner.until_unescaped('`');
                    inner.substitute(&body);
                }
                '$' if inner.peek(1) == Some('(') => inner.dollar(),
                _ => inner.pos += 1,
            }
        }
        self.out.commands.extend(inner.out.commands);
        self.out.bodies.extend(inner.out.bodies);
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
