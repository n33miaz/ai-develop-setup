//! Split a shell command into the simple commands that would run.
//!
//! Quoted text and heredoc bodies stay inside words or bodies and never become
//! commands; command substitutions run, so their bodies are split recursively.
//!
//! This file holds what both dialects read alike. `posix` and `powershell` each have their own
//! main loop, so a rule of one dialect cannot reach the other.

use std::ops::Range;
use std::rc::Rc;

use serde::Deserialize;

mod posix;
mod powershell;
#[cfg(test)]
mod tests;

use posix::{CaseArm, Heredoc, Region};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Dialect {
    Posix,
    Powershell,
}

/// Simple commands and bodies of one script, substitutions included. A body is text that runs
/// nothing by itself: a heredoc, a here-string or a PowerShell expression that starts with a string.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Script {
    pub commands: Vec<Vec<String>>,
    pub bodies: Vec<String>,
    /// For each command, the ones substituted into it.
    pub fed: Vec<Range<usize>>,
    /// For each command, whether its words may hold a value set elsewhere, as `$m` does.
    pub expands: Vec<bool>,
    /// Commands substituted by bodies, which belong to no single command.
    pub loose: Vec<usize>,
    /// Part of the input was not split, or shells read it differently: callers must fail closed.
    pub incomplete: bool,
}

impl Script {
    fn absorb(&mut self, inner: Script) {
        let by = self.commands.len();
        self.commands.extend(inner.commands);
        self.bodies.extend(inner.bodies);
        let moved = |r: Range<usize>| r.start + by..r.end + by;
        self.fed.extend(inner.fed.into_iter().map(moved));
        self.expands.extend(inner.expands);
        self.loose.extend(inner.loose.into_iter().map(|i| i + by));
        self.incomplete |= inner.incomplete;
    }
}

/// Split `input`; substitutions nested deeper than `depth` are not split.
pub fn parse(input: &str, dialect: Dialect, depth: u32) -> Script {
    Lexer::new(input.chars().collect(), 0, dialect, depth, 0).read()
}

/// Split text that `cmd` runs, with the PowerShell rules except that a string never stands alone
/// and `#` starts no comment.
pub fn parse_cmd(input: &str, depth: u32) -> Script {
    let mut lexer = Lexer::new(input.chars().collect(), 0, Dialect::Powershell, depth, 0);
    lexer.cmd = true;
    lexer.read()
}

/// Deepest nesting of substitutions, quotes and expansions that is still scanned.
const NEST_LIMIT: u32 = 32;

struct Lexer {
    src: Rc<[char]>,
    pos: usize,
    dialect: Dialect,
    /// The PowerShell reader is reading text that `cmd` runs.
    cmd: bool,
    depth: u32,
    out: Script,
    words: Vec<String>,
    /// Commands from here on were substituted into the command being read.
    fed_from: usize,
    /// The command being read has a `${...}`, which leaves nothing in its word.
    has_braced: bool,
    plain: Vec<bool>,
    word: Option<String>,
    /// Quotes, escapes or expansions made part of the word.
    quoted: bool,
    /// The command goes on after a `)` or `}`, so its first words are not known.
    after_group: bool,
    skip_word: bool,
    /// A redirection, an array, a pattern group or a `]]` came before in the command, so
    /// `case` and `esac` may be ordinary words.
    unreserved: bool,
    /// The skipped word is a here-string, so it is a body.
    here_word: bool,
    /// Words before a `&>`, where dash ends the command and bash does not.
    split_at: Option<usize>,
    /// Open `{` of the word, where bash expands a list or a range.
    braces: usize,
    /// The command follows a PowerShell `&`, `.` or redirection, so its first word is a name.
    invoked: bool,
    /// The command follows a PowerShell `&`, `.`, `|` or redirection, even with a `(` between,
    /// so a string in front of it names what runs.
    called: bool,
    /// The command starts with a string that nothing calls, so it is a PowerShell expression.
    text: bool,
    /// Parenthesis level around each open `{` of PowerShell.
    blocks: Vec<usize>,
    pending: Vec<Heredoc>,
    nest: u32,
    stop_at_close: bool,
    level: usize,
    closed: bool,
    cases: Vec<CaseArm>,
    case_wait: bool,
    /// Only finds where the text ends; substitutions are left to the caller.
    scan: bool,
    region: Option<Region>,
    /// The `$((` being read closed with `))`.
    closed_arithmetic: bool,
    /// Open `[` of array subscripts, which bash reads as arithmetic too.
    subscript: usize,
    /// The text is a subscript or an offset of a `${...}`, which is arithmetic too.
    evaluated: bool,
    /// Parenthesis level of a `name=(...)` array.
    array: Option<usize>,
    /// The line has nothing risky for `ambiguous_line` before this offset.
    plain_until: [usize; 2],
}

impl Lexer {
    fn new(src: Rc<[char]>, pos: usize, dialect: Dialect, depth: u32, nest: u32) -> Self {
        Lexer {
            src,
            pos,
            dialect,
            cmd: false,
            depth,
            out: Script::default(),
            words: Vec::new(),
            fed_from: 0,
            has_braced: false,
            plain: Vec::new(),
            word: None,
            quoted: false,
            after_group: false,
            skip_word: false,
            unreserved: false,
            here_word: false,
            split_at: None,
            braces: 0,
            invoked: false,
            called: false,
            text: false,
            blocks: Vec::new(),
            pending: Vec::new(),
            nest,
            stop_at_close: false,
            level: 0,
            closed: false,
            cases: Vec::new(),
            case_wait: false,
            scan: false,
            region: None,
            closed_arithmetic: false,
            subscript: 0,
            evaluated: false,
            array: None,
            plain_until: [0; 2],
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.pos + ahead).copied()
    }

    /// The one gate for text that reaches no word, command or body, and for a missing closer:
    /// it is reported unless `known` to be data, as a comment or the target of a redirection is.
    fn skipped(&mut self, known: bool) {
        self.out.incomplete |= !known;
    }

    fn push(&mut self, c: char) {
        self.word.get_or_insert_with(String::new).push(c);
    }

    fn push_text(&mut self, text: &str) {
        self.word.get_or_insert_with(String::new).push_str(text);
    }

    fn is_newline(&self, c: char) -> bool {
        c == '\n' || (c == '\r' && self.dialect == Dialect::Powershell)
    }

    fn touch(&mut self) {
        self.word.get_or_insert_with(String::new);
    }

    fn end_word(&mut self) {
        let quoted = std::mem::take(&mut self.quoted);
        self.braces = 0;
        let Some(word) = self.word.take() else {
            return;
        };
        if self.skip_word {
            self.skip_word = false;
            if std::mem::take(&mut self.here_word) {
                self.out.bodies.push(word);
            }
            return;
        }
        match self.dialect {
            Dialect::Posix => self.add_posix_word(word, quoted),
            Dialect::Powershell => self.add_word(word, quoted),
        }
    }

    fn add_word(&mut self, word: String, quoted: bool) {
        self.words.push(word);
        self.plain.push(!quoted);
    }

    fn flush_words(&mut self) {
        self.plain.clear();
        let split_at = self.split_at.take();
        self.skipped(split_at.is_none_or(|n| self.words.len() <= n));
        if std::mem::take(&mut self.text) {
            self.has_braced = false;
            let words = self.words.drain(..).filter(|w| !w.is_empty());
            self.out.bodies.extend(words);
            let end = self.out.commands.len();
            self.out.loose.extend(self.fed_from..end);
            self.fed_from = end;
        }
        if !self.words.is_empty() {
            let splats = self.dialect == Dialect::Powershell;
            let expands = std::mem::take(&mut self.has_braced)
                || (self.words.iter()).any(|w| w.contains('$') || (splats && w.starts_with('@')));
            self.out.expands.push(expands);
            self.out.fed.push(self.fed_from..self.out.commands.len());
            self.out.commands.push(std::mem::take(&mut self.words));
            self.fed_from = self.out.commands.len();
        }
    }

    fn end_command(&mut self) {
        self.after_group = false;
        self.invoked = false;
        self.called = false;
        self.end_word();
        self.skip_word = false;
        self.here_word = false;
        if self.dialect == Dialect::Posix {
            self.end_posix_command();
        }
        self.flush_words();
    }

    fn blank(&mut self) {
        self.end_word();
        self.pos += 1;
    }

    fn skip_line(&mut self) {
        while let Some(c) = self.peek(0) {
            if self.is_newline(c) {
                break;
            }
            self.pos += 1;
        }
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

    fn read(mut self) -> Script {
        self.run();
        self.out
    }

    fn run(&mut self) {
        match self.dialect {
            Dialect::Posix => self.run_posix(),
            Dialect::Powershell => self.run_powershell(),
        }
    }

    /// An expansion was read: the word goes on, and what it holds is not literal.
    fn expanded(&mut self) {
        self.touch();
        self.quoted = true;
    }

    /// Body of the `(...)` at the cursor, found by lexing it with the same rules as
    /// top-level text, so quotes, comments, heredocs and expansions nest. Also tells
    /// whether it is the `(...)` of a POSIX `$((...))`.
    fn paren_body(&mut self) -> (String, bool) {
        self.pos += 1;
        let start = self.pos.min(self.src.len());
        if self.nest >= NEST_LIMIT {
            self.skipped(false);
            self.pos = self.src.len();
            return (String::new(), false);
        }
        let mut sub = Lexer::new(Rc::clone(&self.src), start, self.dialect, 0, self.nest + 1);
        sub.cmd = self.cmd;
        sub.stop_at_close = true;
        sub.scan = true;
        if self.dialect == Dialect::Posix {
            sub.open_expansion();
        }
        sub.run();
        self.skipped(sub.closed);
        self.out.incomplete |= sub.out.incomplete || sub.region.is_some_and(|r| r.differs);
        let end = sub.pos.min(self.src.len());
        self.pos = (end + usize::from(sub.closed)).min(self.src.len());
        let body = self.src[start..end].iter().collect();
        (body, sub.closed_arithmetic)
    }

    /// Text after the `{` of a `${...}` at the cursor.
    fn braced(&mut self, in_double_quotes: bool) {
        self.has_braced = true;
        if self.nest >= NEST_LIMIT {
            self.skipped(false);
            self.pos = self.src.len();
            return;
        }
        self.nest += 1;
        let word = self.word.take();
        let evaluated = self.evaluated;
        if self.dialect == Dialect::Posix {
            self.braced_posix(in_double_quotes);
        } else {
            self.braced_powershell();
        }
        self.evaluated = evaluated;
        self.word = word;
        self.nest -= 1;
    }

    fn substitute(&mut self, body: &str) {
        if self.scan {
            return;
        }
        if self.depth == 0 {
            self.skipped(body.trim().is_empty());
            return;
        }
        let src = body.chars().collect();
        let mut inner = Lexer::new(src, 0, self.dialect, self.depth - 1, 0);
        inner.cmd = self.cmd;
        inner.called = self.called && self.words.is_empty();
        self.out.absorb(inner.read());
    }

    /// Substitutions inside text that otherwise stays data (unquoted heredocs, here-strings).
    fn scan_substitutions(&mut self, text: &str) {
        if self.nest >= NEST_LIMIT {
            self.skipped(false);
            return;
        }
        let mut inner = Lexer::new(
            text.chars().collect(),
            0,
            self.dialect,
            self.depth,
            self.nest + 1,
        );
        inner.cmd = self.cmd;
        inner.scan = self.scan;
        match self.dialect {
            Dialect::Posix => inner.scan_posix(),
            Dialect::Powershell => inner.scan_powershell(),
        }
        self.out.absorb(inner.out);
    }
}
