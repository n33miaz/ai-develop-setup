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

/// Simple commands of one script, substitutions included, each with the texts that it receives.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Script {
    /// A command without words holds the input of a group or of nothing.
    pub commands: Vec<Vec<String>>,
    /// For each command, its heredocs, its here-strings and the text of each `"$(cat <<'EOF' ...)"`.
    pub bodies: Vec<Vec<String>>,
    /// For each word of each command, whether it is literal text that reaches the command as it is;
    /// see `is_literal` and `arrives`.
    pub literal: Vec<Vec<bool>>,
    /// For each command with its input redirected, whether that is one literal heredoc or string.
    pub input: Vec<Option<bool>>,
    /// Whether a redirection writes into a file.
    pub writes: bool,
    /// Part of the input was not split, or shells read it differently: callers must fail closed.
    pub incomplete: bool,
}

impl Script {
    fn absorb(&mut self, inner: Script) {
        self.commands.extend(inner.commands);
        self.bodies.extend(inner.bodies);
        self.literal.extend(inner.literal);
        self.input.extend(inner.input);
        self.writes |= inner.writes;
        self.incomplete |= inner.incomplete;
    }
}

/// Split `input`; substitutions nested deeper than `depth` are not split.
pub fn parse(input: &str, dialect: Dialect, depth: u32) -> Script {
    let mut lexer = Lexer::new(input.chars().collect(), 0, dialect, depth, 0);
    // A lone `\r` may be a line end or text, so it is not read; `\r\n` is one line end.
    lexer.out.incomplete = dialect == Dialect::Powershell
        && input
            .split('\r')
            .skip(1)
            .any(|after| !after.starts_with('\n'));
    lexer.run();
    lexer.out
}

/// Whether each piece of the word written as `source` is on this list, so the shell keeps it as it
/// is. The two errors are not equal: text that is not in the command must never be read as if it
/// were; a literal text in an unusual form may be refused, as the refusal says how to write it.
fn is_literal(source: &[char], dialect: Dialect) -> bool {
    let posix = dialect == Dialect::Posix;
    let plain = if posix { "-_./:=+,@%" } else { "-_./:=+\\" };
    let mut text: String = source.iter().map(|&c| as_quote(c, dialect)).collect();
    if posix {
        if is_quoted_cat(&text) || PREFIX.contains(&text.as_str()) {
            return true;
        }
        // An escaped character is itself, and none of these can open or close a single quote.
        for escaped in ["\\\\", "\\\"", "\\$", "\\`"] {
            text = text.replace(escaped, "");
        }
    } else if let Some((open, body)) = text.split_once('\n')
        && matches!(open.trim_end(), "@'" | "@\"")
    {
        return open.starts_with("@'") || !body.contains(['$', '`']);
    }
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if matches!(c, '\'' | '"') {
            let Some((quoted, after)) = rest.split_once(c) else {
                return false;
            };
            if c == '"' && quoted.contains(['$', '`']) {
                return false;
            }
            rest = after;
        } else if posix && c == '\\' && rest.starts_with('\'') {
            rest = &rest[1..];
        } else if !(c.is_alphanumeric() || plain.contains(c)) {
            return false;
        }
    }
    // zsh replaces a word that starts with `=`.
    !(posix && text.starts_with('='))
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

/// Deepest nesting of substitutions, quotes and expansions that is still scanned.
const NEST_LIMIT: u32 = 32;

/// The ASCII quote that `c` stands for where a string opens, closes or doubles a quote. PowerShell
/// takes the typographic ones too, but the value keeps the character that was written.
fn as_quote(c: char, dialect: Dialect) -> char {
    match c {
        _ if dialect == Dialect::Posix => c,
        '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
        _ => c,
    }
}

/// Whether every PowerShell gives a program the word `value`, written as `source`, as it is. This
/// says what the word has to be: a `"`, an empty word, a blank before a last backslash and a word
/// like `--%` are changed on the way, and a control character may end the word.
fn arrives(source: &[char], value: &str) -> bool {
    let passes = |c: char| c != '"' && (!c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    // Older .NET versions take U+180E for a blank.
    let blank = |c: char| c.is_whitespace() || c == '\u{180e}';
    // A bare `-a.b` arrives as two words, and `-a:` may lose the value that follows it.
    let mut bare =
        (source.iter()).take_while(|&&c| !"'\"".contains(as_quote(c, Dialect::Powershell)));
    let splits =
        matches!(source, ['-', next, ..] if *next != '-') && bare.any(|c| matches!(c, '.' | ':'));
    let escapes = value.ends_with('\\') && value.contains(blank);
    !(value.is_empty() || value.starts_with("--%") || escapes || splits)
        && value.chars().all(passes)
}

struct Heredoc {
    /// The command that reads it, once that ended.
    command: Option<usize>,
    delimiter: String,
    strip_tabs: bool,
    expands: bool,
}

struct CaseArm {
    pattern: bool,
    paren: usize,
    /// The pattern opened with `(`, so even `esac` is a pattern word.
    lead: bool,
    /// `|` read in the pattern, which has one word around each.
    bars: usize,
}

/// Reserved words that may precede a command or a `case` on its line, in every shell.
pub(super) const PREFIX: &[&str] = &[
    "if", "then", "elif", "else", "do", "while", "until", "!", "{", "}", "fi", "done", "esac",
];

/// Words that make a later `case` reserved only in some shells or in some of their forms.
const CASE_DOUBT: &[&str] = &["time", "coproc", "function", "for", "select"];

/// PowerShell assignment operators; a command may follow one.
const ASSIGN: &[&str] = &["=", "+=", "-=", "*=", "/=", "%=", "??="];

/// PowerShell keywords that take an expression or a command on the same line.
const TAKES_VALUE: &[&str] = &["return", "throw", "exit", "break", "continue"];

/// Characters that start or end something in PowerShell code.
const POWERSHELL_SYNTAX: &str = "'\"`$@(){};&<#";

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
struct Region {
    /// Parenthesis level of the text; below it the region is over.
    level: usize,
    kind: Kind,
    /// Something here reads differently as commands.
    differs: bool,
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

fn is_name(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with(|c: char| c.is_ascii_digit())
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Text after the `$` of a PowerShell variable, with its members and indexes.
fn is_variable(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphanumeric() || c == '_')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "_:.[]".contains(c))
}

/// Every `=` of a PowerShell expression follows what it assigns. After another operator, or
/// before `*`, `/` or `%`, the text is a command name.
fn is_assignment_chain(word: &str) -> bool {
    let assigned = |target: &str| {
        target
            .strip_suffix(['+', '-', '*', '/', '%'])
            .unwrap_or(target)
            .ends_with(|c| !"+-*/%,".contains(c))
    };
    word.split('=')
        .all(|part| !part.starts_with(['*', '/', '%']))
        && word.rsplit('=').skip(1).all(assigned)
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

struct Lexer {
    src: Rc<[char]>,
    pos: usize,
    dialect: Dialect,
    depth: u32,
    out: Script,
    words: Vec<String>,
    literal: Vec<bool>,
    /// Start of the word being read.
    start: usize,
    /// Entry of `Script::input` for the command being read.
    input: Option<bool>,
    /// The same for `Script::bodies`; a heredoc is added when its lines are read.
    bodies: Vec<String>,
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
            depth,
            out: Script::default(),
            words: Vec::new(),
            literal: Vec::new(),
            start: pos,
            input: None,
            bodies: Vec::new(),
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

    /// The same, with `as_quote`.
    fn peek_quote(&self, ahead: usize) -> Option<char> {
        self.peek(ahead).map(|c| as_quote(c, self.dialect))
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

    fn is_newline(&self, c: char) -> bool {
        c == '\n' || (c == '\r' && self.dialect == Dialect::Powershell)
    }

    /// PowerShell surely starts a new token here, so `#`, `<#` and `@'` are special:
    /// between tokens, after a comma, or after a variable or number of an expression.
    fn token_start(&self) -> bool {
        let Some(word) = self.word.as_deref() else {
            return true;
        };
        // Redirection targets and invoked names are read like arguments, where `#` is text.
        if self.quoted || self.after_group || self.skip_word || self.invoked {
            return false;
        }
        if word.ends_with(',') {
            return true;
        }
        let first = match self.words.as_slice() {
            [] => word,
            [target, op]
                if self.plain[0]
                    && self.plain[1]
                    && target.strip_prefix('$').is_some_and(is_variable)
                    && ASSIGN.contains(&op.as_str()) =>
            {
                target
            }
            _ => return false,
        };
        first.starts_with(|c: char| c == '$' || c.is_ascii_digit())
            && word
                .rsplit(['=', '+', '-', '*', '/', '%', ','])
                .all(|part| match part.strip_prefix('$') {
                    Some(name) => is_variable(name),
                    None => part.chars().all(|c| c.is_ascii_digit()),
                })
            && is_assignment_chain(word)
    }

    /// PowerShell ends a token that starts with a quote at its closing quote.
    fn end_quoted_token(&mut self, starts: bool) {
        if starts && self.dialect == Dialect::Powershell {
            // Before a parameter, a quoted `--%` also makes the rest of the line raw.
            if self.word.as_deref() == Some("--%") {
                self.ambiguous_line(self.pos, true);
            }
            self.end_word();
        }
    }

    /// A PowerShell `#` or `--%` inside a token may or may not start its own. The line is
    /// read as code from `from` on; if that could hide the next command, fail closed.
    /// A comment there is a risk only after `--%`, which stops at a pipe.
    fn ambiguous_line(&mut self, from: usize, comment: bool) {
        let known = usize::from(comment);
        if self.out.incomplete || self.pos < self.plain_until[known] {
            return;
        }
        let rest = &self.src[from..];
        let stop = rest
            .iter()
            .map(|&c| as_quote(c, self.dialect))
            .position(|c| self.is_newline(c) || "'\"`$@()<".contains(c) || (comment && c == '#'));
        match stop {
            Some(i) if !self.is_newline(rest[i]) => self.out.incomplete = true,
            _ => self.plain_until[known] = from + stop.unwrap_or(rest.len()),
        }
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

    /// The lone `.` at the cursor is a PowerShell token of its own.
    fn dot_token(&self) -> bool {
        let quote = matches!(self.peek_quote(1), Some('\'' | '"'));
        let ends = quote
            || self
                .peek(1)
                .is_some_and(|c| c.is_whitespace() || "$({".contains(c));
        match self.word.as_deref() {
            None => quote || (ends && self.command_position()),
            Some(word) => {
                (ends && self.command_position())
                    || (quote && word.starts_with('-') && word.ends_with(':'))
            }
        }
    }

    /// A PowerShell command can start here: first in a statement, or as an assigned,
    /// returned or enumerated value.
    fn command_position(&self) -> bool {
        let first = self.words.first().map(String::as_str);
        if let Some(word) = self.word.as_deref() {
            return word.ends_with('=')
                && (self.quoted || !word.starts_with('='))
                && first.is_none_or(|w| w.starts_with('['));
        }
        let Some(last) = self.words.last() else {
            return true;
        };
        let value = |w: &str| TAKES_VALUE.iter().any(|k| w.eq_ignore_ascii_case(k));
        ASSIGN.contains(&last.as_str())
            || (self.words.len() == 1 && value(last))
            || (self.words.len() == 2
                && last.eq_ignore_ascii_case("in")
                && first.is_some_and(|w| w.starts_with('$')))
    }

    /// The words so far are surely a command and its arguments, not an expression.
    fn surely_command(&self) -> bool {
        let Some(first) = self.words.first() else {
            return false;
        };
        let continues = |w: &String| w.ends_with(['.', ':']);
        self.plain[0]
            && first.starts_with(|c: char| c.is_ascii_alphabetic())
            && first
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-\\/:".contains(c))
            && !TAKES_VALUE.iter().any(|k| first.eq_ignore_ascii_case(k))
            && !self.words.iter().any(|w| ASSIGN.contains(&w.as_str()))
            && !self
                .out
                .commands
                .last()
                .and_then(|c| c.last())
                .is_some_and(continues)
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
        let source = &self.src[self.start..self.pos.min(self.src.len())];
        // PowerShell reads what touches a closing quote as an expression.
        let touches = (self.start.checked_sub(1))
            .is_some_and(|at| "'\"@".contains(as_quote(self.src[at], self.dialect)));
        let posix = self.dialect == Dialect::Posix;
        // These are part of PowerShell, not a program, so their text arrives as it is.
        let evaluates = |w: &String| {
            w.eq_ignore_ascii_case("iex") || w.eq_ignore_ascii_case("invoke-expression")
        };
        let mut literal = !touches
            && is_literal(source, self.dialect)
            && (posix || self.words.first().is_some_and(evaluates) || arrives(source, &word));
        if posix && is_quoted_cat(&source.iter().collect::<String>()) {
            // Its `cat` is the last command that was read.
            let of_cat = self.out.bodies.last_mut().and_then(Vec::pop);
            self.bodies.extend(of_cat);
        }
        if self.skip_word {
            self.skip_word = false;
            if std::mem::take(&mut self.here_word) {
                self.input = self.input.map(|one| one && literal);
                self.bodies.push(word);
            }
            return;
        }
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
        let opens_test =
            word == "[[" && !quoted && posix && !self.in_region() && !self.in_pattern();
        let ends_test = word == "]]" && !quoted && self.in_test();
        let assigns = !posix && !quoted && !self.invoked && ASSIGN.contains(&word.as_str());
        if assigns
            && let [target] = &self.words[..]
            && self.plain[0]
            && target.strip_prefix('$').is_some_and(is_variable)
        {
            (self.literal[0], literal) = (true, true);
        }
        self.words.push(word);
        self.plain.push(!quoted);
        self.literal.push(literal);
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

    fn flush_words(&mut self) {
        self.plain.clear();
        let split_at = self.split_at.take();
        self.skipped(split_at.is_none_or(|n| self.words.len() <= n));
        let literal = std::mem::take(&mut self.literal);
        let input = self.input.take();
        // Those without a command are the last ones.
        for doc in (self.pending.iter_mut().rev()).take_while(|doc| doc.command.is_none()) {
            doc.command = Some(self.out.commands.len());
        }
        let bodies = std::mem::take(&mut self.bodies);
        if !self.words.is_empty() || input.is_some() {
            self.out.literal.push(literal);
            self.out.input.push(input);
            self.out.bodies.push(bodies);
            self.out.commands.push(std::mem::take(&mut self.words));
        }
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
        if self.dialect != Dialect::Posix {
            return false;
        }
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

    fn end_command(&mut self) {
        self.after_group = false;
        self.invoked = false;
        self.end_word();
        self.skip_word = false;
        self.here_word = false;
        if self.words.first().is_some_and(|w| w == "esac") && self.plain[0] {
            self.cases.pop();
        }
        if !self.words.is_empty() {
            self.case_wait = self.dialect == Dialect::Posix && self.case_head();
        }
        self.unreserved = false;
        self.flush_words();
    }

    fn blank(&mut self) {
        self.end_word();
        self.pos += 1;
    }

    /// The word is an unquoted PowerShell `--%` and `next` ends it. After a member or an
    /// index the token may also start in the middle of the word.
    fn stops_parsing(&mut self, next: char) -> bool {
        if self.dialect != Dialect::Powershell
            || !(next.is_whitespace() || ";(){},&|".contains(next))
        {
            return false;
        }
        match self.word.as_deref().and_then(|w| w.strip_suffix("--%")) {
            Some("") if !self.quoted => true,
            Some(_) => {
                self.ambiguous_line(self.pos, true);
                false
            }
            None => false,
        }
    }

    fn run(&mut self) {
        let posix = self.dialect == Dialect::Posix;
        while let Some(c) = self.peek_quote(0) {
            if self.word.is_none() {
                self.start = self.pos;
            }
            match c {
                c if self.stops_parsing(c) => self.raw_to_line_end(),
                '\r' if !posix => {
                    self.end_command();
                    self.pos += 1;
                }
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
                c if !posix && c != '\n' && c.is_whitespace() => self.blank(),
                '\n' => {
                    self.end_command();
                    // bash reads the heredocs only after the region.
                    self.skipped(self.pending.is_empty() || !self.in_region());
                    self.pos += 1;
                    self.read_heredocs();
                }
                '&' if posix && self.peek(self.nth(1)) == Some('>') => {
                    self.end_word();
                    self.split_at.get_or_insert(self.words.len());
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
                '{' | '}' if !posix => {
                    self.end_word();
                    if c == '{' {
                        self.literal.fill(false);
                    }
                    self.end_command();
                    self.after_group = c == '}';
                    self.pos += 1;
                }
                ';' | '&' | '|' => {
                    // No pattern holds one of these.
                    self.skipped(!self.in_pattern() || self.esac_first());
                    self.end_command();
                    self.invoked = !posix && c == '&';
                    self.pos += 1;
                    self.touching_end();
                }
                '#' if self.word.is_none() && self.in_region() => {
                    self.region_differs();
                    self.push('#');
                    self.pos += 1;
                }
                '#' if self.word.is_none() || (!posix && self.token_start()) => {
                    self.end_word();
                    self.skip_line();
                }
                '#' if !posix => {
                    self.ambiguous_line(self.pos + 1, false);
                    self.push('#');
                    self.pos += 1;
                }
                '\'' => {
                    let starts = self.word.is_none();
                    self.pos += 1;
                    self.quoted = true;
                    loop {
                        let text = self.until_quote('\'');
                        self.quoted_in_arithmetic(&text, false);
                        self.push_text(&text);
                        if !posix && self.peek_quote(0) == Some('\'') {
                            self.push(self.src[self.pos]);
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    self.end_quoted_token(starts);
                }
                '"' => {
                    let starts = self.word.is_none();
                    self.double_quoted();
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
                    self.quoted = true;
                }
                '`' => {
                    self.pos += 1;
                    match self.peek(0) {
                        Some('\r') if self.word.is_none() && self.peek(1) == Some('\n') => {
                            self.pos += 2;
                        }
                        // Between tokens an escaped blank is still a blank.
                        Some(next) if self.word.is_none() && next.is_whitespace() => self.pos += 1,
                        Some('u') if self.peek(1) == Some('{') => {
                            self.pos += 2;
                            let ch = self.unicode_escape();
                            self.quoted = true;
                            self.push(ch);
                        }
                        Some(next) => {
                            self.quoted = true;
                            self.push(if next == 'n' { '\n' } else { next });
                            self.pos += 1;
                        }
                        None => {}
                    }
                }
                '$' => self.dollar(false),
                '<' if !posix && self.peek(1) == Some('#') && self.token_start() => {
                    self.end_word();
                    self.skip_block_comment();
                }
                '<' if !posix && self.peek(1) == Some('#') => {
                    self.out.incomplete = true;
                    self.push('<');
                    self.pos += 1;
                }
                '<' | '>'
                    if !posix
                        && self
                            .word
                            .as_deref()
                            .is_some_and(|w| self.quoted || !self.is_fd_prefix(w)) =>
                {
                    self.push(c);
                    self.pos += 1;
                }
                '<' | '>' => self.redirection(c),
                '@' if !posix && self.here_string_opens() => {
                    if self.token_start() {
                        let starts = self.word.is_none();
                        self.here_string();
                        self.end_quoted_token(starts);
                    } else {
                        self.out.incomplete = true;
                        self.push(c);
                        self.pos += 1;
                    }
                }
                '.' if !posix && self.dot_token() => {
                    if self.command_position() {
                        self.end_command();
                        self.invoked = true;
                    } else {
                        self.push('.');
                        self.end_word();
                    }
                    self.pos += 1;
                }
                '[' if posix && self.opens_subscript() => {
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
        if self.dialect != Dialect::Posix {
            return;
        }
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
        self.skipped(self.pos < self.src.len());
        self.pos = (self.pos + 2).min(self.src.len());
    }

    fn until_quote(&mut self, quote: char) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if as_quote(c, self.dialect) == quote {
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
        while let Some(written) = self.peek(0) {
            self.pos += 1;
            match as_quote(written, self.dialect) {
                '"' if self.dialect != Dialect::Posix && self.peek_quote(0) == Some('"') => {
                    self.push(self.src[self.pos]);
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
                        // bash expands the subscripts of a `name=(...)` once more.
                        self.skipped(self.subscript == 0 || matches!(next, '"' | '\\'));
                        self.push(next);
                        self.pos += 1;
                    }
                    _ => self.push('\\'),
                },
                c if c == escape => {
                    if let Some(next) = self.peek(0) {
                        self.push(if next == 'n' { '\n' } else { next });
                        self.pos += 1;
                    }
                }
                '`' => {
                    let body = self.backtick_body(true);
                    self.substitute(&body);
                }
                '$' if matches!(self.peek(self.skip_cont(0)), Some('(' | '{' | '[' | '$')) => {
                    self.pos -= 1;
                    self.dollar(true);
                }
                _ => self.push(written),
            }
        }
        self.skipped(false);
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

    fn dollar(&mut self, in_double_quotes: bool) {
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
                self.touch();
                self.quoted = true;
            }
            Some('"') if self.dialect == Dialect::Posix => {
                self.pos += 1;
                self.double_quoted();
            }
            Some('{') => {
                self.pos += 1;
                self.braced(in_double_quotes);
                self.touch();
                self.quoted = true;
            }
            Some('\'') if self.dialect == Dialect::Posix => {
                self.quoted = true;
                self.pos += 2;
                let text = self.ansi_c_text();
                self.quoted_in_arithmetic(&text, true);
                self.push_text(&text);
            }
            // The process id; the next char starts nothing with it.
            Some('$') if self.dialect == Dialect::Posix => {
                self.push_text("$$");
                self.pos += 2;
            }
            next => {
                // bash still reads the old `$[...]` as arithmetic.
                self.skipped(next != Some('[') || self.dialect != Dialect::Posix);
                self.push('$');
                self.pos += 1;
            }
        }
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
        sub.stop_at_close = true;
        sub.scan = true;
        if self.dialect == Dialect::Posix && sub.peek(sub.skip_cont(0)) == Some('(') {
            sub.region = Some(Region::new(1, Kind::Expansion, Vec::new()));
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

    /// PowerShell takes everything up to `}` as the variable name; a backtick escapes.
    fn braced_powershell(&mut self) {
        self.pos += 1;
        while let Some(c) = self.peek(0) {
            self.pos += if c == '`' { 2 } else { 1 };
            if c == '}' {
                return;
            }
        }
        self.skipped(false);
        self.pos = self.pos.min(self.src.len());
    }

    /// POSIX parameter expansion. Substitutions inside are split; the rest is data unless the
    /// shell could make several words or a command of it.
    fn braced_posix(&mut self, in_double_quotes: bool) {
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
                '"' => self.double_quoted(),
                '$' if in_double_quotes && self.peek(self.skip_cont(1)) == Some('\'') => {
                    self.pos += 1;
                }
                '$' => self.dollar(in_double_quotes),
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

    fn substitute(&mut self, body: &str) {
        if self.scan {
            return;
        }
        if self.depth == 0 {
            self.skipped(body.trim().is_empty());
            return;
        }
        let inner = parse(body, self.dialect, self.depth - 1);
        self.out.absorb(inner);
    }

    fn redirection(&mut self, c: char) {
        let posix = self.dialect == Dialect::Posix;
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
        if posix && next == Some('(') {
            // Like `$(...)`, it is part of the word around it.
            self.pos += self.nth(1);
            let (body, _) = self.paren_body();
            self.substitute(&body);
            self.touch();
            self.quoted = true;
            return;
        }
        let mut stream = None;
        if !self.quoted && self.word.as_deref().is_some_and(|w| self.is_fd_prefix(w)) {
            stream = self.word.take();
        } else if posix {
            // Quotes and expansions are gone from the word, so the name cannot be checked.
            let subscript = self.word.as_deref().and_then(descriptor_subscript);
            self.out.incomplete |= subscript.is_some_and(|s| self.quoted || s.is_empty());
        }
        self.end_word();
        self.unreserved = true;
        self.invoked |= !posix;
        let one = self.input.is_none() && stream.is_none();
        if c == '<' || stream.as_deref() == Some("0") {
            self.input = Some(false);
        }
        if posix && c == '<' && next == Some('<') {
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
        if posix {
            self.posix_target(c);
            self.file_target(c);
            return;
        }
        // PowerShell only joins `&` to a stream number; any other one invokes what follows.
        let stream = self.peek(1).is_some_and(|c| c.is_ascii_digit());
        let joins = |c| c == '>' || c == '|' || (c == '&' && stream);
        while self.peek(0).is_some_and(joins) {
            self.pos += 1;
        }
        self.skip_word = true;
        self.file_target(c);
    }

    /// Note whether the operator before the cursor, which starts with `c`, writes into a file and
    /// not into a stream or nowhere.
    fn file_target(&mut self, c: char) {
        let rest = &self.src[self.pos + self.past(&[' ', '\t'])..];
        let ends = |c: &&char| !c.is_whitespace() && !";&|()<>".contains(**c);
        let target: String = rest.iter().take_while(ends).collect();
        let last = self.src[self.pos - 1];
        let stream = last == '&' && target.chars().all(|c| c.is_ascii_digit());
        let null = match self.dialect {
            Dialect::Posix => "/dev/null",
            Dialect::Powershell => "$null",
        };
        let writes = c == '>' || last == '>';
        self.out.writes |= self.skip_word && writes && !stream && target != null;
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

    /// A descriptor before a redirection operator: `2>`, `*>` (PowerShell), `{fd}>` or
    /// `{fds[0]}>` (bash).
    fn is_fd_prefix(&self, word: &str) -> bool {
        if word.is_empty() {
            return false;
        }
        match self.dialect {
            // PowerShell has six streams; before any other number `>` is text.
            Dialect::Powershell => matches!(word, "*" | "1" | "2" | "3" | "4" | "5" | "6"),
            Dialect::Posix if word.chars().all(|d| d.is_ascii_digit()) => true,
            Dialect::Posix => match descriptor_subscript(word) {
                Some(subscript) => !subscript.is_empty() && brackets_balance(subscript),
                None => word
                    .strip_prefix('{')
                    .and_then(|w| w.strip_suffix('}'))
                    .is_some_and(is_name),
            },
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
                '$' if inner.peek(inner.skip_cont(1)) == Some('(') => inner.dollar(false),
                '$' if backtick_runs && inner.peek(inner.skip_cont(1)) == Some('{') => {
                    inner.skipped(inner.opens_parameter(inner.skip_cont(1)));
                    inner.pos += 1;
                }
                _ => inner.pos += 1,
            }
        }
        self.out.absorb(inner.out);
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

    /// After `--%` PowerShell passes the rest of the line (up to an unquoted pipe) as it is, but
    /// in an expression it is `--` and then `%`; if the line could hold more code, fail closed.
    fn raw_to_line_end(&mut self) {
        let command = self.surely_command();
        self.end_word();
        let start = self.pos;
        let mut raw = String::new();
        let mut quoted = false;
        while let Some(c) = self.peek(0) {
            let operator = c == '|' || (c == '&' && self.peek(1) == Some('&'));
            if self.is_newline(c) || (operator && !quoted) {
                break;
            }
            quoted ^= as_quote(c, self.dialect) == '"';
            self.pos += 1;
            raw.push(c);
        }
        for word in raw.split_whitespace() {
            self.words.push(word.to_owned());
            self.plain.push(false);
            self.literal.push(false);
        }
        let code = |c: &char| POWERSHELL_SYNTAX.contains(as_quote(*c, self.dialect));
        self.out.incomplete |= !command && self.src[start..self.pos].iter().any(code);
    }

    /// A here-string opens with `@'` or `@"` that ends its line.
    fn here_string_opens(&self) -> bool {
        if !matches!(self.peek_quote(1), Some('\'' | '"')) {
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
        let quote = self.peek_quote(1).unwrap_or('\'');
        self.pos += 2;
        let start = self.pos;
        while self.pos < self.src.len() {
            if self.peek(0).is_some_and(|c| self.is_newline(c))
                && self.peek_quote(1) == Some(quote)
                && self.peek(2) == Some('@')
            {
                break;
            }
            self.pos += 1;
        }
        self.skipped(self.pos < self.src.len());
        let body: String = self.src[start..self.pos].iter().collect();
        self.pos = (self.pos + 3).min(self.src.len());
        if quote == '"' {
            self.scan_substitutions(&body);
        }
        // The value starts after the line of the opening and ends before the last line end.
        let value = body.split_once('\n').map_or("", |(_, value)| value);
        self.push_text(value.strip_suffix('\r').unwrap_or(value));
        self.quoted = true;
    }
}
