//! The script language: Python's way of writing names, loops, arithmetic and
//! defs round operator calls, run as a person's own clicks would be.
//!
//! An assistant laying out six holes wrote six lines that differed in one
//! number, and a bolt circle was trigonometry done by hand in the line. This
//! is what it can write instead:
//!
//! ```text
//! d = 6mm
//! def hole(x, y):
//!     name = kreate.ops.object.add_primitive(shape="cylinder", size=d, location=(x, y, 0))
//!     kreate.ops.object.rename(name=f"Hole_{x:.2f}")
//!
//! for i in range(6):
//!     hole(i * 20mm, size("Plate").y / 2)
//! ```
//!
//! - **It is Python, less what a scene does not need.** Names, `for`, `while`,
//!   `if`, `def`, comprehensions, lists, dicts, texts and f-strings mean what
//!   they mean there, because that is what whoever writes a script already
//!   knows. A line may go on over several while a bracket is open.
//! - **Units.** `20mm`, `1.5in`, `90deg` are numbers in metres and radians. A
//!   plain value (`20mm`, `"text"`, `True`) reaches the operator as it is
//!   written, so the parameter's own unit check still reads it.
//! - **Operators.** `kreate.ops.object.delete()`. One is worth the name of the
//!   object it made, or acted on, so it can be kept and used in later lines;
//!   the text `"$last"` is the last object made. An argument that is `None` is
//!   left out.
//! - **Questions.** `size("Name")` and the others of [`QUERIES`] are answered
//!   when they are reached: as the lines before them have left the scene.
//! - **Vectors.** What they answer with, and `vec(x, y, z)`, adds, scales and
//!   has `.x`, `.y` and `.z`.
//!
//! The history does not get the script, but the lines it came to: plain calls,
//! each its own undo step, as if they had been written out by hand. Before the
//! first of them runs the whole script is read and looked over, and with
//! anything wrong in it none of it runs ([`Program::check`]).
//!
//! Nothing here reaches the machine it runs on: no file, no program, no
//! network. A script can do what the operators can, through [`Host::line`],
//! and what it may take in time and memory has a bound.

mod builtins;
mod check;
mod lex;
mod parse;
mod run;
mod value;

pub(crate) use lex::without_comment;
pub(crate) use value::quote;
pub use value::{Shared, Value};

use crate::operator::OperatorRegistry;
use std::collections::HashSet;
use std::fmt;

/// Lines it will not run past: a loop that runs away is a mistake, and a
/// million undo steps would be a second one.
pub const MOST_LINES: usize = 5000;

/// What a script can ask of the scene, and what each answers.
pub const QUERIES: &[(&str, &str)] = &[
    (
        "bbox",
        "bbox(\"Table\"): its box in the world, bbox(\"Table\").max.z its top",
    ),
    (
        "size",
        "size(\"Table\"): that box's width, depth and height",
    ),
    ("center", "center(\"Table\"): its middle"),
    ("pos", "pos(\"Table\"): its location"),
    ("rot", "rot(\"Table\"): its rotation, in radians"),
    ("param", "param(\"width\"): a design parameter's value"),
    (
        "exists",
        "exists(\"Table\"): whether an object has that name",
    ),
    (
        "objects",
        "objects(\"Leg*\"): the names of all objects, or of those that fit",
    ),
    ("selected", "selected(): the names of the selected objects"),
    ("active", "active(): the active object's name, or None"),
    ("material", "material(\"Oak\"): the uid of a material"),
    ("image", "image(\"oak.jpg\"): the uid of an image"),
];

/// A call the host answers itself, beside the operators: its id, what it does,
/// and its parameters with theirs.
pub type Listed = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// What a script cannot be run for, and where in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mistake {
    /// One-based, as an editor counts.
    pub line: usize,
    /// What the line says.
    pub text: String,
    pub why: String,
}

impl Mistake {
    fn at(source: &str, line: usize, why: impl Into<String>) -> Self {
        Self {
            line,
            text: text_of(source, line),
            why: why.into(),
        }
    }
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, `{}`: {}", self.line, self.text, self.why)
    }
}

fn text_of(source: &str, line: usize) -> String {
    let text = source.lines().nth(line.saturating_sub(1)).unwrap_or("");
    without_comment(text).trim().to_string()
}

/// The host's word that a line failed, and that it has kept why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop;

/// Who runs a script's lines and knows the scene they change.
pub trait Host {
    /// Runs one operator line, written out as the history writes it, for the
    /// script's line `at`. What it is worth to the script: the name of the
    /// object it made or acted on, or the uid of an image or a material.
    fn line(&mut self, at: usize, line: &str) -> Result<Value, Stop>;

    /// Answers one of [`QUERIES`], or says why not.
    fn ask(&mut self, what: &str, args: &[Value]) -> Result<Value, String>;

    /// `print(...)`.
    fn say(&mut self, at: usize, text: &str);
}

/// Where a script stopped short of its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    /// Why; `None` when it was the host that stopped it.
    pub mistake: Option<Mistake>,
    /// The statements it did not come to, each with its line: a loop or an if
    /// is one, with all that is in it.
    pub left: Vec<(usize, String)>,
}

/// A script, read.
pub struct Program {
    source: String,
    body: Vec<parse::Stmt>,
    names: HashSet<String>,
}

impl Program {
    pub fn parse(source: &str) -> Result<Self, Mistake> {
        let parse::Read { body, names } = parse::parse(source)?;
        Ok(Self {
            source: source.to_string(),
            body,
            names,
        })
    }

    /// Everything in it that can be told to be wrong without running it: names
    /// and functions nobody made, operators and parameters there are not,
    /// values a parameter does not take. `also` is what the host answers
    /// beside the operators.
    pub fn check(&self, registry: &OperatorRegistry, also: &[Listed]) -> Vec<Mistake> {
        check::check(&self.source, &self.body, &self.names, registry, also)
    }

    pub fn run(&self, host: &mut dyn Host) -> Result<(), Stopped> {
        let mut machine = run::Machine::new(&self.source, &self.names, host);
        for (i, s) in self.body.iter().enumerate() {
            let Err(halt) = machine.statement(s) else {
                continue;
            };
            let left = self.body[i + 1..].iter().filter(|s| s.does_something());
            return Err(Stopped {
                mistake: match halt {
                    run::Halt::Stopped => None,
                    run::Halt::Told(mistake) => Some(mistake),
                    run::Halt::Wrong(why) => Some(Mistake::at(&self.source, s.line, why)),
                },
                left: left
                    .map(|s| (s.line, text_of(&self.source, s.line)))
                    .collect(),
            });
        }
        Ok(())
    }
}

/// The operator lines a script comes to where there is no scene to ask: one
/// call a line, as the history would have them.
pub fn unroll(source: &str) -> Result<Vec<String>, String> {
    struct Lines(Vec<String>);
    impl Host for Lines {
        fn line(&mut self, _: usize, line: &str) -> Result<Value, Stop> {
            self.0.push(line.to_string());
            Ok(Value::None)
        }
        fn ask(&mut self, what: &str, _: &[Value]) -> Result<Value, String> {
            Err(format!("there is no scene here for {what}(...) to ask"))
        }
        fn say(&mut self, _: usize, _: &str) {}
    }
    let mut lines = Lines(Vec::new());
    let program = Program::parse(source).map_err(|m| m.to_string())?;
    match program.run(&mut lines) {
        Ok(()) => Ok(lines.0),
        Err(stopped) => Err(stopped.mistake.map(|m| m.to_string()).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests;
