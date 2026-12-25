//! A script cut into its words.

use super::Mistake;

/// One word, and the line it is on, counted from one as an editor counts.
#[derive(Clone, Debug)]
pub(super) struct Token {
    pub kind: Kind,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Name(String),
    Number {
        /// In metres or radians, when a unit is written after it.
        value: f64,
        /// As it is written, unit and all: handed on as it stands to the
        /// parameter, which knows the units it takes.
        raw: String,
    },
    Text(String),
    /// `f"…"`: its pieces in order.
    Format(Vec<Piece>),
    Op(&'static str),
    Newline,
    Indent,
    Dedent,
    End,
}

/// A part of an `f"…"`.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Piece {
    Text(String),
    /// `{source:spec}`, its source still to be read.
    Value {
        source: String,
        spec: String,
    },
}

/// The units a number may carry, and what makes metres or radians of each:
/// times the one and then by the other, both whole for a length, so that 70cm
/// is 0.7 and not 0.7000000000000001.
const UNITS: &[(&str, f64, f64)] = &[
    ("mm", 1.0, 1000.0),
    ("cm", 1.0, 100.0),
    ("m", 1.0, 1.0),
    ("km", 1000.0, 1.0),
    ("in", 254.0, 10_000.0),
    ("ft", 3048.0, 10_000.0),
    ("deg", std::f64::consts::PI / 180.0, 1.0),
    ("°", std::f64::consts::PI / 180.0, 1.0),
    ("rad", 1.0, 1.0),
];

/// Longest first, so that `**=` is not read as `**` and a stray `=`.
const OPS: &[&str] = &[
    "**=", "//=", "**", "//", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "->", "+", "-",
    "*", "/", "%", "(", ")", "[", "]", "{", "}", ",", ":", ".", "=", "<", ">", ";",
];

pub(super) fn lex(source: &str) -> Result<Vec<Token>, Mistake> {
    Lexer {
        source,
        at: 0,
        line: 1,
        open: Vec::new(),
        indents: Vec::new(),
        out: Vec::new(),
    }
    .run()
}

/// Whether `unit` is one a number can carry.
pub(super) fn is_unit(unit: &str) -> bool {
    UNITS.iter().any(|(u, ..)| *u == unit)
}

struct Lexer<'a> {
    source: &'a str,
    at: usize,
    line: usize,
    /// The brackets still open, and the lines they were opened on: a call goes
    /// on over as many lines as it takes to close them.
    open: Vec<(char, usize)>,
    indents: Vec<usize>,
    out: Vec<Token>,
}

impl<'a> Lexer<'a> {
    fn run(mut self) -> Result<Vec<Token>, Mistake> {
        self.eat("\u{feff}");
        self.indentation()?;
        while let Some(c) = self.peek() {
            match c {
                '\n' => {
                    self.at += 1;
                    if self.open.is_empty() {
                        self.newline();
                        self.line += 1;
                        self.indentation()?;
                    } else {
                        self.line += 1;
                    }
                }
                c if c.is_whitespace() => self.at += c.len_utf8(),
                '#' => self.skip_comment(),
                // A line that ends in a backslash goes on in the next.
                '\\' if self.rest()[1..]
                    .trim_start_matches(['\r', ' ', '\t'])
                    .starts_with('\n') =>
                {
                    self.at += self.rest().find('\n').map_or(1, |n| n + 1);
                    self.line += 1;
                }
                _ => self.word(c)?,
            }
        }
        if let Some((c, line)) = self.open.first() {
            return Err(self.wrong_at(*line, format!("the `{c}` opened here is never closed")));
        }
        self.newline();
        for _ in 1..self.indents.len() {
            self.push(Kind::Dedent);
        }
        self.push(Kind::End);
        Ok(self.out)
    }

    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn eat(&mut self, text: &str) -> bool {
        let here = self.rest().starts_with(text);
        if here {
            self.at += text.len();
        }
        here
    }

    fn push(&mut self, kind: Kind) {
        let line = self.line;
        self.out.push(Token { kind, line });
    }

    fn wrong(&self, why: impl Into<String>) -> Mistake {
        self.wrong_at(self.line, why)
    }

    fn wrong_at(&self, line: usize, why: impl Into<String>) -> Mistake {
        Mistake::at(self.source, line, why)
    }

    /// The end of a line that said something: a blank one ends nothing.
    fn newline(&mut self) {
        let said = self
            .out
            .last()
            .is_some_and(|t| !matches!(t.kind, Kind::Newline | Kind::Indent | Kind::Dedent));
        if said {
            self.push(Kind::Newline);
        }
    }

    fn skip_comment(&mut self) {
        self.at += self.rest().find('\n').unwrap_or(self.rest().len());
    }

    /// How far the next line that says anything is set in, and the blocks that
    /// begins or ends. A tab is four spaces.
    fn indentation(&mut self) -> Result<(), Mistake> {
        let depth = loop {
            let mut depth = 0;
            for c in self.rest().chars() {
                match c {
                    ' ' | '\u{a0}' => depth += 1,
                    '\t' => depth += 4,
                    '\r' => {}
                    _ => break,
                }
                self.at += c.len_utf8();
            }
            match self.peek() {
                Some('\n') => {
                    self.at += 1;
                    self.line += 1;
                }
                Some('#') => self.skip_comment(),
                Some(_) => break depth,
                None => return Ok(()),
            }
        };
        match self.indents.last() {
            // A script pasted with all of it set in begins where it does.
            None => self.indents.push(depth),
            Some(last) if depth > *last => {
                self.indents.push(depth);
                self.push(Kind::Indent);
            }
            Some(_) => {
                while self.indents.len() > 1 && self.indents.last().is_some_and(|d| *d > depth) {
                    self.indents.pop();
                    self.push(Kind::Dedent);
                }
                // Between two blocks, it may be meant for either.
                if self.indents.last().is_some_and(|d| *d < depth) {
                    return Err(self.wrong("this line is set in as far as no line above it is"));
                }
            }
        }
        Ok(())
    }

    fn word(&mut self, c: char) -> Result<(), Mistake> {
        let rest = self.rest();
        let digit = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
        if digit(rest) || (c == '.' && digit(&rest[1..])) {
            return self.number();
        }
        if let Some((prefix, quote)) = text_start(rest) {
            return self.text(prefix, quote);
        }
        // The runner's own name for what the last line made, quoted or not.
        if self.eat("$last") {
            self.push(Kind::Text("$last".into()));
            return Ok(());
        }
        if c.is_alphabetic() || c == '_' {
            let end = word_len(rest);
            self.at += end;
            self.push(Kind::Name(rest[..end].to_string()));
            return Ok(());
        }
        let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) else {
            return Err(self.wrong(format!("`{c}` means nothing here")));
        };
        match c {
            '(' | '[' | '{' => self.open.push((c, self.line)),
            ')' | ']' | '}' => {
                let opens = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                match self.open.pop() {
                    Some((was, _)) if was == opens => {}
                    Some((was, _)) => return Err(self.wrong(format!("`{c}` closes a `{was}`"))),
                    None => {
                        return Err(self.wrong(format!("nothing is open for `{c}` to close")));
                    }
                }
            }
            _ => {}
        }
        self.at += op.len();
        self.push(Kind::Op(op));
        Ok(())
    }

    fn number(&mut self) -> Result<(), Mistake> {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let digits = |mut i: usize| {
            while matches!(bytes.get(i), Some(b'0'..=b'9' | b'_')) {
                i += 1;
            }
            i
        };
        let mut end = digits(0);
        if bytes.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            if bytes.get(end + 1 + sign).is_some_and(u8::is_ascii_digit) {
                end = digits(end + 1 + sign);
            }
        }
        let text = rest[..end].replace('_', "");
        let value: f64 = text
            .parse()
            .map_err(|_| self.wrong(format!("`{text}` is not a number")))?;
        let after = &rest[end..];
        let mut unit = &after[..word_len(after)];
        // `20 mm`, with a space — but not `1 in xs`, which asks a question.
        if unit.is_empty() {
            let next = after.trim_start_matches(' ');
            let word = &next[..word_len(next)];
            if is_unit(word) && word != "in" {
                unit = word;
                end += after.len() - next.len();
            }
        }
        let (times, by) = match UNITS.iter().find(|(u, ..)| *u == unit) {
            _ if unit.is_empty() => (1.0, 1.0),
            Some((_, times, by)) => (*times, *by),
            None => {
                return Err(self.wrong(format!(
                    "`{text}{unit}`: no unit called {unit} (mm, cm, m, km, in, ft, deg, rad)"
                )));
            }
        };
        self.at += end + unit.len();
        self.push(Kind::Number {
            value: value * times / by,
            raw: format!("{text}{unit}"),
        });
        Ok(())
    }

    fn text(&mut self, prefix: &str, quote: &str) -> Result<(), Mistake> {
        let formatted = prefix.contains(['f', 'F']);
        let raw = prefix.contains(['r', 'R']);
        let started = self.line;
        let unclosed = "the text that starts here is never closed";
        self.at += prefix.len() + quote.len();
        let mut text = String::new();
        let mut pieces = Vec::new();
        while !self.eat(quote) {
            let Some(c) = self.peek() else {
                return Err(self.wrong_at(started, unclosed));
            };
            if c == '\n' {
                if quote.len() == 1 {
                    return Err(self.wrong_at(started, unclosed));
                }
                self.line += 1;
            }
            self.at += c.len_utf8();
            match c {
                '\\' if !raw => self.escape(&mut text),
                '\\' => {
                    text.push('\\');
                    // A quote after a backslash does not end a raw text.
                    if let Some(c) = self.peek().filter(|c| *c != '\n') {
                        text.push(c);
                        self.at += c.len_utf8();
                    }
                }
                '{' if formatted && self.eat("{") => text.push('{'),
                '}' if formatted && self.eat("}") => text.push('}'),
                '}' if formatted => return Err(self.wrong("a `}` alone: `}}` writes one")),
                '{' if formatted => {
                    let value = self.braces()?;
                    pieces.push(Piece::Text(std::mem::take(&mut text)));
                    pieces.push(value);
                }
                '\r' => {}
                c => text.push(c),
            }
        }
        // Two texts side by side are one, as in Python.
        let before = match self.out.last().map(|t| &t.kind) {
            Some(Kind::Text(_) | Kind::Format(_)) => self.out.pop().map(|t| t.kind),
            _ => None,
        };
        pieces.push(Piece::Text(text));
        let mut all = match before {
            Some(Kind::Text(before)) => vec![Piece::Text(before)],
            Some(Kind::Format(before)) => before,
            _ => Vec::new(),
        };
        all.append(&mut pieces);
        let mut joined: Vec<Piece> = Vec::new();
        for piece in all {
            match (joined.last_mut(), piece) {
                (Some(Piece::Text(before)), Piece::Text(more)) => before.push_str(&more),
                (_, piece) => joined.push(piece),
            }
        }
        match joined.as_mut_slice() {
            [Piece::Text(only)] => {
                let only = std::mem::take(only);
                self.push(Kind::Text(only));
            }
            _ => self.push(Kind::Format(joined)),
        }
        Ok(())
    }

    /// What a backslash and the letters after it stand for. One that stands
    /// for nothing is left as it is, as Python leaves it: a Windows path.
    fn escape(&mut self, out: &mut String) {
        let Some(c) = self.peek() else { return };
        self.at += c.len_utf8();
        match c {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '\\' | '"' | '\'' => out.push(c),
            '\n' => self.line += 1,
            'u' | 'x' => {
                // `\u00e9`, and `\u{e9}` as the history writes it.
                let rest = self.rest();
                let (hex, taken) = match rest.strip_prefix('{') {
                    Some(inner) => {
                        let end = inner.find('}').unwrap_or(0);
                        (&inner[..end], end + 2)
                    }
                    None => {
                        let n = if c == 'u' { 4 } else { 2 };
                        (rest.get(..n).unwrap_or(""), n)
                    }
                };
                match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                    Some(letter) => {
                        out.push(letter);
                        self.at += taken;
                    }
                    None => out.extend(['\\', c]),
                }
            }
            _ => out.extend(['\\', c]),
        }
    }

    /// The inside of a `{…}` in an `f"…"`, past its brace: what is to be
    /// worked out, and how it is to be written.
    fn braces(&mut self) -> Result<Piece, Mistake> {
        let from = self.at;
        let mut depth = 0;
        let mut spec_from = None;
        loop {
            let Some(c) = self.peek().filter(|c| *c != '\n') else {
                return Err(self.wrong("a `{` in a text is never closed: `{{` writes one"));
            };
            // A text inside the expression, with quotes of its own.
            if let Some(end) = text_end(self.rest()).filter(|_| spec_from.is_none()) {
                self.at += end;
                continue;
            }
            match c {
                '(' | '[' | '{' => depth += 1,
                '}' if depth == 0 => break,
                ')' | ']' | '}' => depth -= 1,
                ':' if depth == 0 && spec_from.is_none() => spec_from = Some(self.at),
                _ => {}
            }
            self.at += c.len_utf8();
        }
        let source = self.source[from..spec_from.unwrap_or(self.at)].trim();
        let spec = spec_from.map_or("", |s| &self.source[s + 1..self.at]);
        self.at += 1;
        let source = source
            .strip_suffix("!r")
            .or(source.strip_suffix("!s"))
            .unwrap_or(source);
        if source.is_empty() {
            return Err(self.wrong("`{}` in a text has nothing in it: `{{}}` writes the braces"));
        }
        Ok(Piece::Value {
            source: source.to_string(),
            spec: spec.to_string(),
        })
    }
}

/// How long the word `text` starts with is: letters, digits, `_` and `°`.
fn word_len(text: &str) -> usize {
    text.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '°')))
        .unwrap_or(text.len())
}

/// The letters before a text's quote and the quote itself, when `rest` starts
/// with a text: `f"`, `r'`, `"""`.
fn text_start(rest: &str) -> Option<(&str, &str)> {
    let letters = rest
        .find(|c: char| !matches!(c, 'f' | 'F' | 'r' | 'R' | 'b' | 'u'))
        .filter(|n| *n <= 2)?;
    let after = &rest[letters..];
    let quote = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| after.starts_with(q))?;
    Some((&rest[..letters], quote))
}

/// Where the text `rest` starts with ends; `None` when it starts with none, or
/// with one that is never closed.
fn text_end(rest: &str) -> Option<usize> {
    let (prefix, quote) = text_start(rest)?;
    let mut at = prefix.len() + quote.len();
    while !rest[at..].starts_with(quote) {
        let c = rest[at..].chars().next()?;
        at += c.len_utf8();
        if c == '\\' {
            at += rest[at..].chars().next()?.len_utf8();
        }
    }
    Some(at + quote.len())
}

/// `line` up to a `#` that is not inside a text.
pub(crate) fn without_comment(line: &str) -> &str {
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        if c == '#' {
            return line[..at].trim_end();
        }
        at += text_end(&line[at..]).unwrap_or(c.len_utf8());
    }
    line
}
