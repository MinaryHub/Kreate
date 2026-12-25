//! A script's words read into what they say.
//!
//! The whole script is read before any of it runs, so a bracket left open in
//! its last line is a mistake told at once and not after the lines before it
//! have changed the document.

use super::lex::{Kind, Piece, Token};
use super::Mistake;
use std::collections::HashSet;
use std::rc::Rc;

/// One statement, and the line it starts on.
#[derive(Debug)]
pub(super) struct Stmt {
    pub line: usize,
    pub what: What,
}

impl Stmt {
    /// Whether leaving it out is worth telling: a def that is not come to
    /// changes nothing by itself.
    pub fn does_something(&self) -> bool {
        !matches!(self.what, What::Nothing | What::Define(_) | What::Global(_))
    }
}

#[derive(Debug)]
pub(super) enum What {
    Do(Expr),
    /// `a = b = value`: each target given the value.
    Set(Vec<Target>, Expr),
    /// `a += value`.
    Change(Target, Op, Expr),
    For(Target, Expr, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    /// The branches with their conditions, and the `else`.
    If(Vec<(Expr, Vec<Stmt>)>, Vec<Stmt>),
    Define(Rc<Function>),
    Return(Option<Expr>),
    Global(Vec<String>),
    Break,
    Continue,
    Nothing,
}

/// What a value is given to.
#[derive(Debug)]
pub(super) enum Target {
    Name(String),
    /// `a, b = …`: one for each part of the value.
    Parts(Vec<Target>),
    /// `list[index] = …`.
    At(Expr, Expr),
}

#[derive(Debug)]
pub(super) struct Function {
    pub name: String,
    pub params: Vec<(String, Option<Expr>)>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Add,
    Sub,
    Mul,
    Div,
    /// `//`: how many whole times.
    Whole,
    Rem,
    Pow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Test {
    Is,
    IsNot,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    In,
    NotIn,
}

#[derive(Debug)]
pub(super) enum Expr {
    None,
    Bool(bool),
    /// A number, and how it was written: `20mm` is handed to a parameter as it
    /// stands, for the parameter to say whether it takes a length.
    Number(f64, String),
    Text(String),
    Format(Vec<Part>),
    Name(String),
    Tuple(Vec<Expr>),
    List(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    /// `[make for … in … if …]`; with a key, a dict.
    Each(Option<Box<Expr>>, Box<Expr>, Vec<Clause>),
    Negate(Box<Expr>),
    Not(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    /// `a < b <= c`: every pair of neighbours has to pass.
    Compare(Box<Expr>, Vec<(Test, Expr)>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    /// `yes if test else no`, in the order test, yes, no.
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
    At(Box<Expr>, Box<Expr>),
    /// `list[from:to:step]`.
    Slice(Box<Expr>, [Option<Box<Expr>>; 3]),
    /// `*list` among a list's or a tuple's own things: each of its in turn.
    Spread(Box<Expr>),
    Member(Box<Expr>, String),
    Call(Box<Expr>, Vec<Argument>),
}

#[derive(Debug)]
pub(super) enum Part {
    Text(String),
    Value(Expr, String),
}

/// One `for … in … if …` of a comprehension.
#[derive(Debug)]
pub(super) struct Clause {
    pub target: Target,
    pub over: Expr,
    pub tests: Vec<Expr>,
}

#[derive(Debug)]
pub(super) struct Argument {
    pub how: How,
    pub value: Expr,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum How {
    Place,
    Name(String),
    /// `*list`: each of its things in a place of its own.
    Places,
    /// `**dict`: each of its values by its key.
    Names,
}

impl Expr {
    /// `a.b.c`, when it is names all the way.
    pub fn dotted(&self) -> Option<String> {
        match self {
            Expr::Name(n) => Some(n.clone()),
            Expr::Member(base, name) => Some(format!("{}.{name}", base.dotted()?)),
            _ => None,
        }
    }
}

/// How deep brackets, calls and blocks may nest: past what anyone writes, and
/// short of the end of the main thread's stack, which on Windows is a
/// megabyte.
const DEEPEST: usize = 40;

/// Python's words that a script cannot use as names, and among them those the
/// language does not have.
const WORDS: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// What was read, and every name it gives a value to.
pub(super) struct Read {
    pub body: Vec<Stmt>,
    pub names: HashSet<String>,
}

pub(super) fn parse(source: &str) -> Result<Read, Mistake> {
    let mut parser = Parser {
        source,
        tokens: super::lex::lex(source)?,
        at: 0,
        depth: 0,
        loops: 0,
        inside: false,
        names: HashSet::new(),
    };
    let mut body = Vec::new();
    while !parser.next_is_end() {
        parser.statement(&mut body)?;
    }
    Ok(Read {
        body,
        names: parser.names,
    })
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    /// The loops round the statement being read, for `break`.
    loops: usize,
    /// Inside a `def`, for `return`.
    inside: bool,
    names: HashSet<String>,
}

type Reading<T> = Result<T, Mistake>;

impl Parser<'_> {
    fn kind(&self) -> &Kind {
        &self.tokens[self.at].kind
    }

    fn line(&self) -> usize {
        self.tokens[self.at].line
    }

    fn wrong<T>(&self, why: impl Into<String>) -> Reading<T> {
        self.wrong_at(self.line(), why)
    }

    fn wrong_at<T>(&self, line: usize, why: impl Into<String>) -> Reading<T> {
        Err(Mistake::at(self.source, line, why))
    }

    fn next_is_end(&self) -> bool {
        *self.kind() == Kind::End
    }

    /// Steps past the word here. The last one, the end, stays.
    fn step(&mut self) -> Kind {
        let kind = self.tokens[self.at].kind.clone();
        if kind != Kind::End {
            self.at += 1;
        }
        kind
    }

    fn eat(&mut self, op: &str) -> bool {
        let here = matches!(self.kind(), Kind::Op(o) if *o == op);
        if here {
            self.at += 1;
        }
        here
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let here = self.is_word(word);
        if here {
            self.at += 1;
        }
        here
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(self.kind(), Kind::Name(n) if n == word)
    }

    fn eat_kind(&mut self, kind: &Kind) -> bool {
        let here = self.kind() == kind;
        if here {
            self.at += 1;
        }
        here
    }

    /// The word here, as a message quotes it.
    fn here(&self) -> String {
        match self.kind() {
            Kind::Name(n) => format!("`{n}`"),
            Kind::Number { raw, .. } => format!("`{raw}`"),
            Kind::Text(t) => format!("`{}`", super::value::quote(t)),
            Kind::Format(_) => "the text".into(),
            Kind::Op(op) => format!("`{op}`"),
            _ => "the end of the line".into(),
        }
    }

    fn want(&mut self, op: &str) -> Reading<()> {
        if self.eat(op) {
            return Ok(());
        }
        self.wrong(format!("`{op}` is wanted before {}", self.here()))
    }

    fn name(&mut self) -> Reading<String> {
        match self.kind().clone() {
            Kind::Name(n) if !WORDS.contains(&n.as_str()) => {
                self.at += 1;
                Ok(n)
            }
            _ => self.wrong(format!("a name is wanted, not {}", self.here())),
        }
    }

    /// Runs `read` one level further in, refusing to go past the deepest.
    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Reading<T>) -> Reading<T> {
        if self.depth >= DEEPEST {
            return self.wrong(format!("nested more than {DEEPEST} deep"));
        }
        self.depth += 1;
        let out = read(self);
        self.depth -= 1;
        out
    }

    // --- statements ---------------------------------------------------------

    fn statement(&mut self, into: &mut Vec<Stmt>) -> Reading<()> {
        // Lines set in with nothing above them to be inside of: read as the
        // rest are, as the one-line scripts always were.
        if self.eat_kind(&Kind::Indent) {
            return self.deeper(|p| {
                while !p.next_is_end() && !p.eat_kind(&Kind::Dedent) {
                    p.statement(into)?;
                }
                Ok(())
            });
        }
        let line = self.line();
        let word = match self.kind() {
            Kind::Name(n) => n.clone(),
            _ => String::new(),
        };
        let what = match word.as_str() {
            "for" => {
                self.at += 1;
                let target = self.loop_target()?;
                if !self.eat_word("in") {
                    return self.wrong_at(line, "a for line is `for name in range(...):`");
                }
                let over = self.expressions()?;
                self.loops += 1;
                let body = self.block(line, "a for line");
                self.loops -= 1;
                What::For(target, over, body?)
            }
            "while" => {
                self.at += 1;
                let test = self.expression()?;
                self.loops += 1;
                let body = self.block(line, "a while line");
                self.loops -= 1;
                What::While(test, body?)
            }
            "if" => {
                self.at += 1;
                let test = self.expression()?;
                let mut branches = vec![(test, self.block(line, "an if line")?)];
                let mut otherwise = Vec::new();
                loop {
                    let line = self.line();
                    if self.eat_word("elif") {
                        let test = self.expression()?;
                        branches.push((test, self.block(line, "an elif line")?));
                    } else if self.eat_word("else") {
                        otherwise = self.block(line, "an else line")?;
                        break;
                    } else {
                        break;
                    }
                }
                What::If(branches, otherwise)
            }
            "def" => {
                self.at += 1;
                What::Define(Rc::new(self.function(line)?))
            }
            _ => {
                let what = self.simple(line, &word)?;
                into.push(Stmt { line, what });
                while self.eat(";") {
                    if matches!(self.kind(), Kind::Newline | Kind::End) {
                        break;
                    }
                    let word = match self.kind() {
                        Kind::Name(n) => n.clone(),
                        _ => String::new(),
                    };
                    let what = self.simple(line, &word)?;
                    into.push(Stmt { line, what });
                }
                if !self.eat_kind(&Kind::Newline) && !self.next_is_end() {
                    return self.wrong(self.stray());
                }
                return Ok(());
            }
        };
        into.push(Stmt { line, what });
        Ok(())
    }

    /// Why a line should have ended where it goes on.
    fn stray(&self) -> String {
        match self.kind() {
            Kind::Op("=") => "only a name, or a list's place, can be given a value".into(),
            Kind::Op(":") => "a `:` ends a for, while, if, elif, else or def line only".into(),
            _ => format!("{} is not wanted here: one statement a line", self.here()),
        }
    }

    /// The statements under a line that ends in a colon — or on it, after it.
    fn block(&mut self, line: usize, what: &str) -> Reading<Vec<Stmt>> {
        if !self.eat(":") {
            return self.wrong_at(line, format!("{what} ends with a colon"));
        }
        self.deeper(|p| {
            let mut body = Vec::new();
            if !p.eat_kind(&Kind::Newline) {
                if p.next_is_end() {
                    return p.wrong_at(line, "the block has no indented lines under it");
                }
                p.statement(&mut body)?;
                return Ok(body);
            }
            if !p.eat_kind(&Kind::Indent) {
                return p.wrong_at(line, "the block has no indented lines under it");
            }
            while !p.eat_kind(&Kind::Dedent) {
                if p.next_is_end() {
                    break;
                }
                p.statement(&mut body)?;
            }
            Ok(body)
        })
    }

    fn function(&mut self, line: usize) -> Reading<Function> {
        let name = self.name()?;
        self.names.insert(name.clone());
        self.want("(")?;
        let mut params: Vec<(String, Option<Expr>)> = Vec::new();
        while !self.eat(")") {
            if matches!(self.kind(), Kind::Op("*" | "**")) {
                return self.wrong("a def takes names, with or without `=value`: no `*`");
            }
            let param = self.name()?;
            self.names.insert(param.clone());
            if self.eat(":") {
                self.expression()?;
            }
            let default = self.eat("=").then(|| self.expression()).transpose()?;
            if default.is_none() && params.iter().any(|(_, d)| d.is_some()) {
                return self.wrong(format!("`{param}` needs a value after one that has it"));
            }
            params.push((param, default));
            if !self.eat(",") {
                self.want(")")?;
                break;
            }
        }
        if self.eat("->") {
            self.expression()?;
        }
        let loops = std::mem::take(&mut self.loops);
        let inside = std::mem::replace(&mut self.inside, true);
        let body = self.block(line, "a def line");
        (self.loops, self.inside) = (loops, inside);
        Ok(Function {
            name,
            params,
            body: body?,
        })
    }

    fn simple(&mut self, line: usize, word: &str) -> Reading<What> {
        match word {
            "pass" => {
                self.at += 1;
                return Ok(What::Nothing);
            }
            "break" | "continue" => {
                if self.loops == 0 {
                    return self.wrong(format!("`{word}` outside a loop"));
                }
                self.at += 1;
                return Ok(if word == "break" {
                    What::Break
                } else {
                    What::Continue
                });
            }
            "return" => {
                if !self.inside {
                    return self.wrong("`return` outside a def");
                }
                self.at += 1;
                let empty = matches!(self.kind(), Kind::Newline | Kind::End | Kind::Op(";"));
                return Ok(What::Return(if empty {
                    None
                } else {
                    Some(self.expressions()?)
                }));
            }
            "global" => {
                self.at += 1;
                let mut names = vec![self.name()?];
                while self.eat(",") {
                    names.push(self.name()?);
                }
                return Ok(What::Global(names));
            }
            "import" | "from" => return self.import(line),
            "elif" | "else" => return self.wrong(format!("`{word}` without an if above it")),
            word if WORDS.contains(&word) && word != "not" => {
                return self.wrong(format!(
                    "`{word}` is not in the script language: it has names, loops, if, def, \
                     lists, dicts, texts and arithmetic"
                ));
            }
            _ => {}
        }
        let first = self.expressions()?;
        // `x: float = 1`: what it is said to be says nothing here.
        if matches!(first, Expr::Name(_)) && matches!(self.kind(), Kind::Op(":")) {
            self.at += 1;
            self.expression()?;
        }
        for (sign, op) in [
            ("+=", Op::Add),
            ("-=", Op::Sub),
            ("*=", Op::Mul),
            ("/=", Op::Div),
            ("//=", Op::Whole),
            ("%=", Op::Rem),
            ("**=", Op::Pow),
        ] {
            if self.eat(sign) {
                let target = self.target(first)?;
                return Ok(What::Change(target, op, self.expressions()?));
            }
        }
        let mut targets = Vec::new();
        let mut value = first;
        while self.eat("=") {
            targets.push(self.target(value)?);
            value = self.expressions()?;
        }
        Ok(if targets.is_empty() {
            What::Do(value)
        } else {
            What::Set(targets, value)
        })
    }

    /// `import math` and its like: said, and already there.
    fn import(&mut self, line: usize) -> Reading<What> {
        const HERE: [&str; 4] = ["math", "random", "kreate", "typing"];
        let from = self.step() == Kind::Name("from".into());
        loop {
            let module = self.name()?;
            if !HERE.contains(&module.as_str()) {
                return self.wrong_at(
                    line,
                    if module == "bpy" || module == "mathutils" {
                        "this is Kreate, not Blender: its operators are kreate.ops.…, and \
                         list_operators finds one by what it does"
                            .into()
                    } else {
                        format!("no module called {module}: math and random are here already")
                    },
                );
            }
            while self.eat(".") {
                self.name()?;
            }
            if from || !self.eat(",") {
                break;
            }
        }
        // What is taken from it, and by what name, is there by its own.
        while !matches!(self.kind(), Kind::Newline | Kind::End | Kind::Op(";")) {
            if self.is_word("as") {
                return self.wrong_at(line, "import it by its own name, without `as`");
            }
            self.at += 1;
        }
        Ok(What::Nothing)
    }

    fn target(&mut self, from: Expr) -> Reading<Target> {
        Ok(match from {
            Expr::Name(n) => {
                self.names.insert(n.clone());
                Target::Name(n)
            }
            Expr::Tuple(parts) | Expr::List(parts) => Target::Parts(
                parts
                    .into_iter()
                    .map(|p| self.target(p))
                    .collect::<Result<_, _>>()?,
            ),
            Expr::At(base, index) => Target::At(*base, *index),
            _ => return self.wrong("only a name, or a list's place, can be given a value"),
        })
    }

    /// The names a for line gives: up to its `in`, which would read as a
    /// question inside an expression.
    fn loop_target(&mut self) -> Reading<Target> {
        let first = self.postfix()?;
        if !matches!(self.kind(), Kind::Op(",")) {
            return self.target(first);
        }
        let mut parts = vec![first];
        while self.eat(",") {
            if self.is_word("in") {
                break;
            }
            parts.push(self.postfix()?);
        }
        self.target(Expr::Tuple(parts))
    }

    // --- expressions --------------------------------------------------------

    /// One value, or several with commas between: a tuple without brackets.
    fn expressions(&mut self) -> Reading<Expr> {
        let first = self.one_of()?;
        if !matches!(self.kind(), Kind::Op(",")) {
            return Ok(first);
        }
        let mut parts = vec![first];
        while self.eat(",") {
            if matches!(
                self.kind(),
                Kind::Newline | Kind::End | Kind::Op("=" | ":" | ";")
            ) {
                break;
            }
            parts.push(self.one_of()?);
        }
        Ok(Expr::Tuple(parts))
    }

    /// One of several values: an expression, or `*` and one to take apart.
    fn one_of(&mut self) -> Reading<Expr> {
        match self.eat("*") {
            true => Ok(Expr::Spread(self.expression()?.into())),
            false => self.expression(),
        }
    }

    fn expression(&mut self) -> Reading<Expr> {
        self.deeper(|p| {
            if p.is_word("lambda") {
                return p.wrong("`lambda` is not in the script language: use a def");
            }
            let yes = p.or()?;
            if !p.eat_word("if") {
                return Ok(yes);
            }
            let test = p.or()?;
            if !p.eat_word("else") {
                return p.wrong("`a if test else b` wants its else");
            }
            let no = p.expression()?;
            Ok(Expr::Choose(test.into(), yes.into(), no.into()))
        })
    }

    fn or(&mut self) -> Reading<Expr> {
        let mut left = self.and()?;
        while self.eat_word("or") {
            left = Expr::Or(left.into(), self.and()?.into());
        }
        Ok(left)
    }

    fn and(&mut self) -> Reading<Expr> {
        let mut left = self.not()?;
        while self.eat_word("and") {
            left = Expr::And(left.into(), self.not()?.into());
        }
        Ok(left)
    }

    fn not(&mut self) -> Reading<Expr> {
        if self.eat_word("not") {
            return self.deeper(|p| Ok(Expr::Not(p.not()?.into())));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Reading<Expr> {
        let first = self.sum()?;
        let mut rest = Vec::new();
        loop {
            let test = match self.kind() {
                Kind::Op("==") => Test::Is,
                Kind::Op("!=") => Test::IsNot,
                Kind::Op("<") => Test::Less,
                Kind::Op("<=") => Test::LessEq,
                Kind::Op(">") => Test::Greater,
                Kind::Op(">=") => Test::GreaterEq,
                Kind::Name(n) if n == "in" => Test::In,
                Kind::Name(n) if n == "is" => Test::Is,
                Kind::Name(n) if n == "not" => Test::NotIn,
                _ => break,
            };
            self.at += 1;
            let test = match test {
                Test::NotIn if !self.eat_word("in") => {
                    return self.wrong(format!("`in` is wanted before {}", self.here()));
                }
                Test::Is if self.eat_word("not") => Test::IsNot,
                test => test,
            };
            rest.push((test, self.sum()?));
        }
        Ok(if rest.is_empty() {
            first
        } else {
            Expr::Compare(first.into(), rest)
        })
    }

    fn sum(&mut self) -> Reading<Expr> {
        let mut left = self.product()?;
        loop {
            let op = match self.kind() {
                Kind::Op("+") => Op::Add,
                Kind::Op("-") => Op::Sub,
                _ => return Ok(left),
            };
            self.at += 1;
            left = Expr::Binary(op, left.into(), self.product()?.into());
        }
    }

    fn product(&mut self) -> Reading<Expr> {
        let mut left = self.signed()?;
        loop {
            let op = match self.kind() {
                Kind::Op("*") => Op::Mul,
                Kind::Op("/") => Op::Div,
                Kind::Op("//") => Op::Whole,
                Kind::Op("%") => Op::Rem,
                _ => return Ok(left),
            };
            self.at += 1;
            left = Expr::Binary(op, left.into(), self.signed()?.into());
        }
    }

    fn signed(&mut self) -> Reading<Expr> {
        if self.eat("-") {
            return self.deeper(|p| Ok(Expr::Negate(p.signed()?.into())));
        }
        if self.eat("+") {
            return self.deeper(|p| p.signed());
        }
        let base = self.postfix()?;
        if self.eat("**") {
            // To the right, and past a sign: `2 ** -1`.
            let power = self.deeper(|p| p.signed())?;
            return Ok(Expr::Binary(Op::Pow, base.into(), power.into()));
        }
        Ok(base)
    }

    fn postfix(&mut self) -> Reading<Expr> {
        let mut base = self.atom()?;
        loop {
            if self.eat("(") {
                let args = self.arguments()?;
                base = Expr::Call(base.into(), args);
            } else if self.eat("[") {
                base = self.index(base)?;
            } else if self.eat(".") {
                base = Expr::Member(base.into(), self.member()?);
            } else {
                return Ok(base);
            }
        }
    }

    /// The name after a dot, where Python's own words are names too:
    /// `object.import`.
    fn member(&mut self) -> Reading<String> {
        match self.kind().clone() {
            Kind::Name(n) => {
                self.at += 1;
                Ok(n)
            }
            _ => self.wrong(format!(
                "a name is wanted after the dot, not {}",
                self.here()
            )),
        }
    }

    fn index(&mut self, base: Expr) -> Reading<Expr> {
        let mut parts = [None, None, None];
        let mut colons = 0;
        while !self.eat("]") {
            if self.eat(":") {
                colons += 1;
                if colons > 2 {
                    return self.wrong("a slice is `[from:to]` or `[from:to:step]`");
                }
                continue;
            }
            if parts[colons].is_some() {
                return self.wrong(format!("`]` is wanted before {}", self.here()));
            }
            parts[colons] = Some(Box::new(self.expression()?));
        }
        Ok(match (colons, parts) {
            (0, [Some(index), ..]) => Expr::At(base.into(), index),
            (0, _) => return self.wrong("`[]` names no place"),
            (_, parts) => Expr::Slice(base.into(), parts),
        })
    }

    fn arguments(&mut self) -> Reading<Vec<Argument>> {
        let mut args = Vec::new();
        while !self.eat(")") {
            let how = if self.eat("**") {
                How::Names
            } else if self.eat("*") {
                How::Places
            } else {
                match (
                    self.kind().clone(),
                    self.tokens.get(self.at + 1).map(|t| &t.kind),
                ) {
                    // Python's own words are parameters here: `from=…`.
                    (Kind::Name(n), Some(Kind::Op("="))) => {
                        self.at += 2;
                        How::Name(n)
                    }
                    _ => How::Place,
                }
            };
            let mut value = self.expression()?;
            if self.is_word("for") {
                value = Expr::Each(None, value.into(), self.clauses()?);
            }
            args.push(Argument { how, value });
            if !self.eat(",") {
                self.want(")")?;
                break;
            }
        }
        Ok(args)
    }

    fn clauses(&mut self) -> Reading<Vec<Clause>> {
        let mut out = Vec::new();
        while self.eat_word("for") {
            let target = self.loop_target()?;
            if !self.eat_word("in") {
                return self.wrong(format!("`in` is wanted before {}", self.here()));
            }
            let over = self.or()?;
            let mut tests = Vec::new();
            while self.eat_word("if") {
                tests.push(self.or()?);
            }
            out.push(Clause {
                target,
                over,
                tests,
            });
        }
        Ok(out)
    }

    fn atom(&mut self) -> Reading<Expr> {
        let line = self.line();
        match self.kind().clone() {
            Kind::Number { value, raw } => {
                self.at += 1;
                Ok(Expr::Number(value, raw))
            }
            Kind::Text(t) => {
                self.at += 1;
                Ok(Expr::Text(t))
            }
            Kind::Format(pieces) => {
                self.at += 1;
                let parts = pieces.into_iter().map(|p| self.part(p, line));
                Ok(Expr::Format(parts.collect::<Result<_, _>>()?))
            }
            Kind::Name(n) => match n.as_str() {
                "None" => {
                    self.at += 1;
                    Ok(Expr::None)
                }
                "True" | "true" | "False" | "false" => {
                    self.at += 1;
                    Ok(Expr::Bool(n.eq_ignore_ascii_case("true")))
                }
                _ => Ok(Expr::Name(self.name()?)),
            },
            Kind::Op("(") => {
                self.at += 1;
                self.group(")", Expr::Tuple)
            }
            Kind::Op("[") => {
                self.at += 1;
                match self.group("]", Expr::List)? {
                    // `[x]` is a list of one, where `(x)` is only x.
                    list @ (Expr::List(_) | Expr::Each(..)) => Ok(list),
                    one => Ok(Expr::List(vec![one])),
                }
            }
            Kind::Op("{") => {
                self.at += 1;
                self.braces()
            }
            _ => self.wrong(format!("a value is wanted, not {}", self.here())),
        }
    }

    /// The inside of a bracket up to `close`: one value, several, none, or a
    /// comprehension.
    fn group(&mut self, close: &str, several: fn(Vec<Expr>) -> Expr) -> Reading<Expr> {
        let mut parts = Vec::new();
        let mut comma = false;
        while !self.eat(close) {
            let value = self.one_of()?;
            if self.is_word("for") && parts.is_empty() {
                let clauses = self.clauses()?;
                self.want(close)?;
                return Ok(Expr::Each(None, value.into(), clauses));
            }
            parts.push(value);
            if !self.eat(",") {
                self.want(close)?;
                break;
            }
            comma = true;
        }
        Ok(match (parts.len(), comma) {
            // A list in a list keeps its own brackets.
            (1, false) if close == ")" => parts.remove(0),
            _ => several(parts),
        })
    }

    fn braces(&mut self) -> Reading<Expr> {
        let mut pairs = Vec::new();
        let mut set = Vec::new();
        while !self.eat("}") {
            let key = self.expression()?;
            if self.eat(":") {
                let value = self.expression()?;
                if self.is_word("for") && pairs.is_empty() {
                    let clauses = self.clauses()?;
                    self.want("}")?;
                    return Ok(Expr::Each(Some(key.into()), value.into(), clauses));
                }
                pairs.push((key, value));
            } else {
                set.push(key);
            }
            if !self.eat(",") {
                self.want("}")?;
                break;
            }
        }
        match (pairs.is_empty(), set.is_empty()) {
            (_, true) => Ok(Expr::Dict(pairs)),
            // A set, to ask what is in it: a list answers as well.
            (true, false) => Ok(Expr::List(set)),
            _ => self.wrong("a dict is `{key: value, ...}` all through"),
        }
    }

    /// The `{…}` of a text, read as the expression it is.
    fn part(&mut self, piece: Piece, line: usize) -> Reading<Part> {
        let (source, spec) = match piece {
            Piece::Text(t) => return Ok(Part::Text(t)),
            Piece::Value { source, spec } => (source, spec),
        };
        let mut inner = Parser {
            source: &source,
            tokens: match super::lex::lex(&source) {
                Ok(tokens) => tokens,
                Err(e) => return self.wrong_at(line, format!("`{{{source}}}`: {}", e.why)),
            },
            at: 0,
            depth: self.depth + 1,
            loops: 0,
            inside: false,
            names: HashSet::new(),
        };
        let read = inner.expressions().and_then(|e| {
            inner.eat_kind(&Kind::Newline);
            match inner.next_is_end() {
                true => Ok(e),
                false => inner.wrong(format!("{} is not wanted", inner.here())),
            }
        });
        let names = std::mem::take(&mut inner.names);
        match read {
            Ok(value) => {
                self.names.extend(names);
                Ok(Part::Value(value, spec))
            }
            Err(e) => self.wrong_at(line, format!("`{{{source}}}`: {}", e.why)),
        }
    }
}
