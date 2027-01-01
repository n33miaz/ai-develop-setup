//! PowerShell side of the lexer.

use super::{Lexer, is_literal};

/// PowerShell takes typographic quotes as delimiters too, and any of them closes any other.
fn is_single_quote(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}')
}

fn is_double_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}')
}

fn is_quote(c: char) -> bool {
    is_single_quote(c) || is_double_quote(c)
}

/// The ASCII quote that `c` stands for; any other character is itself.
fn as_quote(c: char) -> char {
    match c {
        _ if is_single_quote(c) => '\'',
        _ if is_double_quote(c) => '"',
        _ => c,
    }
}

/// Whether PowerShell keeps the word written as `source` as it is.
fn is_literal_powershell(source: &[char]) -> bool {
    let text: String = source.iter().map(|&c| as_quote(c)).collect();
    if let Some((open, body)) = text.split_once('\n')
        && matches!(open.trim_end(), "@'" | "@\"")
    {
        return open.starts_with("@'") || !body.contains(['$', '`']);
    }
    is_literal(&text, "-_./:=+\\", false)
}

/// Whether every PowerShell gives a program the word `value`, written as `source`, as it is. This
/// says what the word has to be: a `"`, an empty word, a blank before a last backslash and a word
/// like `--%` are changed on the way, and a control character may end the word.
fn arrives(source: &[char], value: &str) -> bool {
    let passes = |c: char| c != '"' && (!c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    // Older .NET versions take U+180E for a blank.
    let blank = |c: char| c.is_whitespace() || c == '\u{180e}';
    // A bare `-a.b` arrives as two words, and `-a:` may lose the value that follows it.
    let mut bare = source.iter().take_while(|&&c| !is_quote(c));
    let splits =
        matches!(source, ['-', next, ..] if *next != '-') && bare.any(|c| matches!(c, '.' | ':'));
    let escapes = value.ends_with('\\') && value.contains(blank);
    !(value.is_empty() || value.starts_with("--%") || escapes || splits)
        && value.chars().all(passes)
}

/// Whether `src` has a `\r` that no `\n` follows. It may be a line end or text, so it is not read.
pub(super) fn has_lone_return(src: &[char]) -> bool {
    (src.iter().enumerate()).any(|(at, &c)| c == '\r' && src.get(at + 1) != Some(&'\n'))
}

/// PowerShell assignment operators; a command may follow one.
const ASSIGN: &[&str] = &["=", "+=", "-=", "*=", "/=", "%=", "??="];

/// PowerShell keywords that take an expression or a command on the same line.
const TAKES_VALUE: &[&str] = &["return", "throw", "exit", "break", "continue"];

/// Characters that start or end something in PowerShell code, besides quotes.
const POWERSHELL_SYNTAX: &str = "`$@(){};&<#";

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

/// PowerShell has six streams; before any other number `>` is text.
fn is_stream(word: &str) -> bool {
    matches!(word, "*" | "1" | "2" | "3" | "4" | "5" | "6")
}

impl Lexer {
    /// Whether the word that ends at the cursor, with the value `word`, is literal.
    pub(super) fn ends_literal_powershell(&self, word: &str) -> bool {
        let source = &self.src[self.start..self.pos.min(self.src.len())];
        // What touches a closing quote is read as an expression.
        let touches = (self.start.checked_sub(1))
            .is_some_and(|at| is_quote(self.src[at]) || self.src[at] == '@');
        // These are part of PowerShell, not a program, so their text arrives as it is.
        let evaluates = |w: &String| {
            w.eq_ignore_ascii_case("iex") || w.eq_ignore_ascii_case("invoke-expression")
        };
        !touches
            && is_literal_powershell(source)
            && (self.words.first().is_some_and(evaluates) || arrives(source, word))
    }

    pub(super) fn add_powershell_word(&mut self, word: String, quoted: bool, mut literal: bool) {
        if !quoted
            && !self.invoked
            && ASSIGN.contains(&word.as_str())
            && let [target] = &self.words[..]
            && self.plain[0]
            && target.strip_prefix('$').is_some_and(is_variable)
        {
            (self.literal[0], literal) = (true, true);
        }
        // Nothing can be assigned to a string, so this is not the text it looks like.
        self.skipped(!self.text || quoted || !ASSIGN.contains(&word.as_str()));
        self.add_word(word, quoted, literal);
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

    /// Takes the string at the cursor with `read`. PowerShell ends a token that starts with a
    /// quote at its closing quote.
    fn string_token(&mut self, read: fn(&mut Self)) {
        let starts = self.word.is_none();
        let first = starts && self.words.is_empty();
        self.text |= first && !(self.cmd || self.called || self.after_group || self.skip_word);
        read(self);
        if starts {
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
        let stop = rest.iter().position(|&c| {
            self.is_newline(c) || is_quote(c) || "`$@()<".contains(c) || (comment && c == '#')
        });
        match stop {
            Some(i) if !self.is_newline(rest[i]) => self.out.incomplete = true,
            _ => self.plain_until[known] = from + stop.unwrap_or(rest.len()),
        }
    }

    /// The lone `.` at the cursor is a PowerShell token of its own.
    fn dot_token(&self) -> bool {
        let quote = self.peek(1).is_some_and(is_quote);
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

    /// The word is an unquoted PowerShell `--%` and `next` ends it. After a member or an
    /// index the token may also start in the middle of the word.
    fn stops_parsing(&mut self, next: char) -> bool {
        if !(next.is_whitespace() || ";(){},&|".contains(next)) {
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

    pub(super) fn run_powershell(&mut self) {
        while let Some(c) = self.peek(0) {
            if self.word.is_none() {
                self.start = self.pos;
            }
            match c {
                c if self.stops_parsing(c) => self.raw_to_line_end(),
                '\r' | '\n' => {
                    self.end_command();
                    self.pos += 1;
                }
                c if c.is_whitespace() => self.blank(),
                ')' if self.stop_at_close && self.level == 0 => {
                    self.end_command();
                    self.skipped(self.blocks.is_empty());
                    self.closed = true;
                    return;
                }
                '(' => {
                    let called = self.called && self.words.is_empty() && self.word.is_none();
                    self.end_word();
                    // The group may be an argument or part of one.
                    self.literal.fill(false);
                    self.end_command();
                    self.called = called;
                    self.level += 1;
                    self.pos += 1;
                }
                ')' => {
                    self.end_command();
                    self.after_group = true;
                    self.skipped(self.level > 0 && self.blocks.last() != Some(&self.level));
                    self.level = self.level.saturating_sub(1);
                    self.pos += 1;
                }
                '{' => {
                    self.end_word();
                    self.literal.fill(false);
                    self.end_command();
                    self.blocks.push(self.level);
                    self.pos += 1;
                }
                '}' => {
                    self.end_command();
                    self.after_group = true;
                    let opened = self.blocks.pop();
                    self.skipped(opened == Some(self.level));
                    self.pos += 1;
                }
                ';' | '&' | '|' => {
                    self.end_command();
                    self.invoked = c == '&';
                    // After `&&` and `||` only cmd runs a string, and it is read here too.
                    self.called = c != ';';
                    self.pos += 1;
                }
                '#' if !self.cmd && self.token_start() => {
                    self.end_word();
                    self.skip_line();
                }
                '#' => {
                    self.ambiguous_line(self.pos + 1, false);
                    self.push('#');
                    self.pos += 1;
                }
                c if is_single_quote(c) => self.string_token(Self::single_quoted),
                c if is_double_quote(c) => self.string_token(Self::double_quoted_powershell),
                '`' => self.backtick_escape(),
                '$' => self.dollar_powershell(),
                '<' if self.peek(1) == Some('#') => {
                    if self.token_start() {
                        self.end_word();
                        self.skip_block_comment();
                    } else {
                        self.out.incomplete = true;
                        self.push('<');
                        self.pos += 1;
                    }
                }
                '<' | '>' if self.redirects() => self.redirection_powershell(c),
                '@' if self.here_string_opens() => {
                    if self.token_start() {
                        self.string_token(Self::here_string);
                    } else {
                        self.out.incomplete = true;
                        self.push(c);
                        self.pos += 1;
                    }
                }
                '.' if self.dot_token() => {
                    if self.command_position() {
                        self.end_command();
                        self.invoked = true;
                        self.called = true;
                    } else {
                        self.push('.');
                        self.end_word();
                    }
                    self.pos += 1;
                }
                _ => {
                    self.push(c);
                    self.pos += 1;
                }
            }
        }
        self.end_command();
        self.skipped(self.level == 0 && self.blocks.is_empty());
    }

    /// The `'...'` at the cursor, where `''` is a quote.
    fn single_quoted(&mut self) {
        self.pos += 1;
        self.expanded();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if !is_single_quote(c) {
                self.push(c);
            } else if !self.doubled(is_single_quote) {
                return;
            }
        }
        self.skipped(false);
    }

    /// After a quote, takes the one at the cursor as text when it doubles the first.
    fn doubled(&mut self, is_quote: fn(char) -> bool) -> bool {
        let second = self.peek(0).filter(|&c| is_quote(c));
        if let Some(c) = second {
            self.push(c);
            self.pos += 1;
        }
        second.is_some()
    }

    /// The backtick at the cursor and what it escapes, outside quotes.
    fn backtick_escape(&mut self) {
        self.pos += 1;
        match self.peek(0) {
            Some('\r') if self.word.is_none() && self.peek(1) == Some('\n') => {
                self.pos += 2;
            }
            // Between tokens an escaped blank is still a blank.
            Some(next) if self.word.is_none() && next.is_whitespace() => self.pos += 1,
            _ => {
                if let Some(c) = self.escaped() {
                    self.quoted = true;
                    self.push(c);
                }
            }
        }
    }

    /// What a backtick before the cursor stands for with the text at the cursor, which is taken.
    fn escaped(&mut self) -> Option<char> {
        let next = self.peek(0)?;
        self.pos += 1;
        Some(match next {
            '0' => '\0',
            'a' => '\u{7}',
            'b' => '\u{8}',
            'e' => {
                // Windows PowerShell reads the letter; only a terminal sequence is surely no name.
                self.skipped(matches!(self.peek(0), Some('[' | ']')));
                '\u{1b}'
            }
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{b}',
            'u' if self.peek(0) == Some('{') => {
                self.pos += 1;
                self.unicode_escape()
            }
            _ => next,
        })
    }

    /// PowerShell `` `u{hex} ``, with the cursor after `u{`.
    fn unicode_escape(&mut self) -> char {
        let decoded = self.hex_digits(8, 16).and_then(char::from_u32);
        if self.peek(0) == Some('}') {
            self.pos += 1;
        }
        decoded.unwrap_or('\u{fffd}')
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

    fn double_quoted_powershell(&mut self) {
        self.pos += 1;
        self.expanded();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                c if is_double_quote(c) => {
                    if !self.doubled(is_double_quote) {
                        return;
                    }
                }
                '`' => {
                    if let Some(c) = self.escaped() {
                        self.push(c);
                    }
                }
                '$' if matches!(self.peek(0), Some('(' | '{')) => {
                    self.pos -= 1;
                    self.dollar_powershell();
                }
                _ => self.push(c),
            }
        }
        self.skipped(false);
    }

    fn dollar_powershell(&mut self) {
        match self.peek(1) {
            Some('(') => {
                self.pos += 1;
                let (body, _) = self.paren_body();
                self.substitute(&body);
                self.expanded();
            }
            Some('{') => {
                self.pos += 1;
                self.braced(false);
                self.expanded();
            }
            _ => {
                self.push('$');
                self.pos += 1;
            }
        }
    }

    /// PowerShell takes everything up to `}` as the variable name; a backtick escapes.
    pub(super) fn braced_powershell(&mut self) {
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

    /// The `<` or `>` at the cursor is an operator: between tokens, or after a stream number.
    fn redirects(&self) -> bool {
        self.word
            .as_deref()
            .is_none_or(|w| !self.quoted && is_stream(w))
    }

    fn redirection_powershell(&mut self, c: char) {
        // Only the number of a stream can be here.
        self.word = None;
        self.end_word();
        self.invoked = true;
        if c == '<' {
            self.input = Some(false);
        }
        self.called = true;
        self.pos += 1;
        // PowerShell only joins `&` to a stream number; any other one invokes what follows.
        let stream = self.peek(1).is_some_and(|c| c.is_ascii_digit());
        let joins = |c| c == '>' || c == '|' || (c == '&' && stream);
        while self.peek(0).is_some_and(joins) {
            self.pos += 1;
        }
        self.skip_word = true;
        let rest = self.src[self.pos..].iter();
        let blanks = rest.take_while(|c| matches!(c, ' ' | '\t')).count();
        self.file_target(c, blanks, "$null");
    }

    /// Splits the substitutions of text that otherwise stays data.
    pub(super) fn scan_powershell(&mut self) {
        while let Some(c) = self.peek(0) {
            match c {
                '`' => self.pos += 2,
                '$' if self.peek(1) == Some('(') => self.dollar_powershell(),
                _ => self.pos += 1,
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
            quoted ^= is_double_quote(c);
            self.pos += 1;
            raw.push(c);
        }
        for word in raw.split_whitespace() {
            self.words.push(word.to_owned());
            self.plain.push(false);
            self.literal.push(false);
        }
        let code = |c: &char| is_quote(*c) || POWERSHELL_SYNTAX.contains(*c);
        self.out.incomplete |= !command && self.src[start..self.pos].iter().any(code);
    }

    /// A here-string opens with `@'` or `@"` that ends its line.
    fn here_string_opens(&self) -> bool {
        if !self.peek(1).is_some_and(is_quote) {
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

    /// The here-string at the cursor. The newlines after its opening and before its closing
    /// belong to them, and an empty one has a single newline for both.
    fn here_string(&mut self) {
        let expands = self.peek(1).is_some_and(is_double_quote);
        let closes = if expands {
            is_double_quote
        } else {
            is_single_quote
        };
        self.pos += 2;
        self.skip_line();
        if self.peek(0) == Some('\r') && self.peek(1) == Some('\n') {
            self.pos += 1;
        }
        let start = self.pos + 1;
        while self.pos < self.src.len() {
            if self.peek(0).is_some_and(|c| self.is_newline(c))
                && self.peek(1).is_some_and(closes)
                && self.peek(2) == Some('@')
            {
                break;
            }
            self.pos += 1;
        }
        self.skipped(self.pos < self.src.len());
        let text = self.src.get(start..self.pos).unwrap_or_default();
        let text = match text {
            [text @ .., '\r'] if self.peek(0) == Some('\n') => text,
            _ => text,
        };
        let body: String = text.iter().collect();
        self.pos = (self.pos + 3).min(self.src.len());
        if expands {
            self.scan_substitutions(&body);
        }
        self.push_text(&body);
        self.quoted = true;
    }
}
