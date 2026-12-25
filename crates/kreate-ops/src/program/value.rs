//! What a script's names hold, and how each is written: into an operator
//! line, and into a text.

use std::cell::{Ref, RefCell, RefMut};
use std::cmp::Ordering;
use std::fmt;
use std::rc::Rc;

/// What a name holds, an expression comes to and a question about the scene
/// is answered with.
#[derive(Clone)]
pub enum Value {
    None,
    Bool(bool),
    Number(f64),
    /// The uid of a material, an image or an object. A number too, but a whole
    /// one that a shared document makes longer than a float can hold.
    Uid(u64),
    Text(String),
    /// Numbers that add and scale together: what the scene answers with, and
    /// `vec(x, y, z)`. A tuple is not one — in Python `(1, 2) + (3, 4)` has
    /// four numbers in it, and a script written by someone who knows that
    /// must not mean another thing here.
    Vector(Vec<f64>),
    Tuple(Vec<Value>),
    List(Shared),
    /// Its keys and their values by turns.
    Dict(Shared),
}

/// What a list or a dict holds. Every name for one is a name for the same
/// one, as in Python: a def that adds to the list it is given adds to its
/// caller's.
#[derive(Clone, Default)]
pub struct Shared(Rc<RefCell<Vec<Value>>>);

impl Shared {
    pub fn get(&self) -> Ref<'_, Vec<Value>> {
        self.0.borrow()
    }

    /// To change what it holds. Not while something it holds is being worked
    /// out: that might ask for it again.
    pub(super) fn change(&self) -> RefMut<'_, Vec<Value>> {
        self.0.borrow_mut()
    }
}

impl From<Vec<Value>> for Shared {
    fn from(things: Vec<Value>) -> Self {
        Self(Rc::new(RefCell::new(things)))
    }
}

impl Drop for Shared {
    /// One thing after another, and not each inside the one that held it: a
    /// list in a list in a list, a hundred thousand deep, would run past the
    /// end of the stack.
    fn drop(&mut self) {
        let mut left = match Rc::get_mut(&mut self.0) {
            Some(held) => std::mem::take(held.get_mut()),
            None => return,
        };
        while let Some(value) = left.pop() {
            match value {
                Value::Tuple(xs) => left.extend(xs),
                Value::List(mut xs) | Value::Dict(mut xs) => {
                    if let Some(held) = Rc::get_mut(&mut xs.0) {
                        left.append(held.get_mut());
                    }
                }
                _ => {}
            }
        }
    }
}

/// How deep in one another things may be to be written out or compared, and
/// how many of them: lists hold lists, and can hold themselves.
const DEEPEST: usize = 24;
const MOST: usize = 1_000_000;

impl From<f64> for Value {
    fn from(x: f64) -> Self {
        Value::Number(x)
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Value::Text(text.to_string())
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind(), self.display())
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.same(other)
    }
}

impl Value {
    pub fn list(things: Vec<Value>) -> Self {
        Value::List(things.into())
    }

    /// What it is, for a message.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::None => "None",
            Value::Bool(_) => "True or False",
            Value::Number(_) => "a number",
            Value::Uid(_) => "a uid",
            Value::Text(_) => "a text",
            Value::Vector(_) => "a vector",
            Value::Tuple(_) => "a tuple",
            Value::List(_) => "a list",
            Value::Dict(_) => "a dict",
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(x) => Some(*x),
            Value::Bool(b) => Some(f64::from(u8::from(*b))),
            Value::Uid(u) => Some(*u as f64),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    /// Its numbers, when it is nothing but numbers.
    pub fn numbers(&self) -> Option<Vec<f64>> {
        match self {
            Value::Vector(xs) => Some(xs.clone()),
            Value::Tuple(xs) => xs.iter().map(Value::number).collect(),
            Value::List(xs) => xs.get().iter().map(Value::number).collect(),
            _ => None,
        }
    }

    /// What a `for` over it goes through. `None` when it holds nothing to go
    /// through.
    pub fn items(&self) -> Option<Vec<Value>> {
        match self {
            Value::Vector(xs) => Some(xs.iter().map(|x| Value::Number(*x)).collect()),
            Value::Tuple(xs) => Some(xs.clone()),
            Value::List(xs) => Some(xs.get().clone()),
            Value::Dict(xs) => Some(xs.get().iter().step_by(2).cloned().collect()),
            Value::Text(t) => Some(t.chars().map(|c| Value::Text(c.to_string())).collect()),
            _ => None,
        }
    }

    /// How many things are in it; `None` for one thing.
    pub fn count(&self) -> Option<usize> {
        match self {
            Value::Vector(xs) => Some(xs.len()),
            Value::Tuple(xs) => Some(xs.len()),
            Value::List(xs) => Some(xs.get().len()),
            Value::Dict(xs) => Some(xs.get().len() / 2),
            Value::Text(t) => Some(t.chars().count()),
            _ => None,
        }
    }

    pub fn truthy(&self) -> bool {
        match (self, self.number()) {
            (Value::None, _) => false,
            (_, Some(x)) => x != 0.0,
            _ => self.count() != Some(0),
        }
    }

    /// Whether going all through it comes to an end soon enough.
    fn ends(&self) -> bool {
        fn walk(v: &Value, level: usize, left: &mut usize) -> bool {
            *left = left.saturating_sub(1);
            if level > DEEPEST || *left == 0 {
                return false;
            }
            match v {
                Value::Tuple(xs) => xs.iter().all(|x| walk(x, level + 1, left)),
                Value::List(xs) | Value::Dict(xs) => {
                    xs.get().iter().all(|x| walk(x, level + 1, left))
                }
                _ => true,
            }
        }
        walk(self, 0, &mut { MOST })
    }

    /// Whether two are equal, as Python has it: `1 == True`, and a uid is the
    /// number it is.
    pub fn same(&self, other: &Value) -> bool {
        self.ends() && other.ends() && self.equal(other)
    }

    fn equal(&self, other: &Value) -> bool {
        let all = |a: &[Value], b: &[Value]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.equal(b))
        };
        match (self, other) {
            (Value::None, Value::None) => true,
            (Value::Uid(a), Value::Uid(b)) => a == b,
            (Value::Text(a), Value::Text(b)) => a == b,
            (Value::Vector(_), _) | (_, Value::Vector(_)) => {
                self.numbers().is_some() && self.numbers() == other.numbers()
            }
            (Value::Tuple(a), Value::Tuple(b)) => all(a, b),
            (Value::List(a), Value::List(b)) => all(&a.get(), &b.get()),
            (Value::Dict(a), Value::Dict(b)) => {
                let (a, b) = (a.get(), b.get());
                a.len() == b.len()
                    && a.chunks(2)
                        .all(|p| b.chunks(2).any(|q| p[0].equal(&q[0]) && p[1].equal(&q[1])))
            }
            _ => match (self.number(), other.number()) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            },
        }
    }

    /// Which of two comes first: numbers by size, texts by letter, lists by
    /// their first difference. `None` for two that have no order.
    pub(super) fn order(&self, other: &Value) -> Option<Ordering> {
        let mut unlike = !(self.ends() && other.ends());
        if unlike {
            return None;
        }
        let order = self.before(other, &mut unlike);
        (!unlike).then_some(order)
    }

    /// `things` in order. It never asks a sort to work with an order that
    /// contradicts itself, which would end the application: what has none is
    /// ordered all the same, and told afterwards.
    pub(super) fn sorted(mut things: Vec<Value>, backwards: bool) -> Result<Vec<Value>, String> {
        let mut unlike = !things.iter().all(Value::ends);
        if !unlike {
            things.sort_by(|a, b| match backwards {
                false => a.before(b, &mut unlike),
                true => b.before(a, &mut unlike),
            });
        }
        match unlike {
            true => Err("things that have no order between them cannot be sorted".into()),
            false => Ok(things),
        }
    }

    /// The order of two, and `unlike` when it is one nobody would call so.
    fn before(&self, other: &Value, unlike: &mut bool) -> Ordering {
        let rank = |v: &Value| match v {
            Value::Bool(_) | Value::Number(_) | Value::Uid(_) => 0,
            Value::Text(_) => 1,
            Value::Vector(_) | Value::Tuple(_) | Value::List(_) => 2,
            Value::None | Value::Dict(_) => 3,
        };
        if rank(self) != rank(other) || rank(self) == 3 {
            *unlike = true;
            return rank(self).cmp(&rank(other));
        }
        if let (Some(a), Some(b)) = (self.number(), other.number()) {
            return a.partial_cmp(&b).unwrap_or_else(|| {
                *unlike = true;
                a.total_cmp(&b)
            });
        }
        if let (Some(a), Some(b)) = (self.text(), other.text()) {
            return a.cmp(b);
        }
        let (a, b) = (
            self.items().unwrap_or_default(),
            other.items().unwrap_or_default(),
        );
        a.iter()
            .zip(&b)
            .map(|(a, b)| a.before(b, unlike))
            .find(|o| o.is_ne())
            .unwrap_or(a.len().cmp(&b.len()))
    }

    /// As an operator line takes it. `Err` for what no operator takes.
    pub(super) fn script(&self) -> Result<String, String> {
        if !self.ends() {
            return Err("no parameter takes lists so deep in one another".into());
        }
        self.written()
    }

    fn written(&self) -> Result<String, String> {
        let list = |xs: &[Value]| -> Result<String, String> {
            let xs: Vec<String> = xs.iter().map(Value::written).collect::<Result<_, _>>()?;
            Ok(xs.join(", "))
        };
        Ok(match self {
            Value::None | Value::Dict(_) => {
                return Err(format!("no parameter takes {}", self.kind()));
            }
            Value::Bool(b) => truth(*b),
            Value::Number(x) if !x.is_finite() => {
                return Err("no parameter takes a number without end".into());
            }
            Value::Number(x) => number(*x),
            Value::Uid(u) => u.to_string(),
            Value::Text(t) => quote(t),
            Value::Vector(xs) => {
                let xs: Vec<String> = xs.iter().map(|x| number(*x)).collect();
                format!("({})", xs.join(", "))
            }
            Value::Tuple(xs) => format!("({})", list(xs)?),
            Value::List(xs) => format!("[{}]", list(&xs.get())?),
        })
    }

    /// As `str(...)`, `print(...)` and `{...}` in a text write it.
    pub fn display(&self) -> String {
        match self.ends() {
            true => self.shown(),
            false => "[...]".into(),
        }
    }

    fn shown(&self) -> String {
        // Inside a list a text wears its quotes, or `["a, b"]` would read as
        // two things.
        let inner = |x: &Value| match x {
            Value::Text(t) => quote(t),
            other => other.shown(),
        };
        let list = |xs: &[Value]| xs.iter().map(inner).collect::<Vec<_>>().join(", ");
        match self {
            Value::None => "None".into(),
            Value::Bool(b) => truth(*b),
            Value::Number(x) if *x == x.trunc() && x.abs() < 1e15 => format!("{}", *x as i64),
            Value::Number(x) => format!("{x}"),
            Value::Uid(u) => u.to_string(),
            Value::Text(t) => t.clone(),
            Value::Vector(xs) => {
                let xs: Vec<_> = xs.iter().map(|x| Value::Number(*x).shown()).collect();
                format!("({})", xs.join(", "))
            }
            Value::Tuple(xs) => format!("({})", list(xs)),
            Value::List(xs) => format!("[{}]", list(&xs.get())),
            Value::Dict(xs) => {
                let xs = xs.get();
                let pairs: Vec<_> = xs
                    .chunks(2)
                    .map(|p| format!("{}: {}", inner(&p[0]), inner(&p[1])))
                    .collect();
                format!("{{{}}}", pairs.join(", "))
            }
        }
    }

    /// `{value:spec}`, as Python's format strings have it: fill and side, a
    /// sign, a width with leading zeros, thousands, decimals, and `d`, `f`,
    /// `e`, `g`, `%` or `s`.
    pub(super) fn formatted(&self, spec: &str) -> Result<String, String> {
        if spec.is_empty() {
            return Ok(self.display());
        }
        let Some(spec) = Spec::read(spec) else {
            return Err(format!("`:{spec}` is not a way to write a value"));
        };
        let wrong = || format!("{} cannot be written that way", self.kind());
        let (sign, body) = match (spec.how, self.number()) {
            (Some('s'), _) | (None, None) => {
                let text = self.display();
                let text = match spec.decimals {
                    Some(n) => text.chars().take(n).collect(),
                    None => text,
                };
                ("", text)
            }
            (_, None) => return Err(wrong()),
            (Some('d'), Some(x)) if x != x.trunc() => return Err(wrong()),
            (how, Some(x)) => {
                let sign = match x < 0.0 {
                    true => "-",
                    false if spec.plus => "+",
                    false => "",
                };
                (sign, spec.digits(how, x.abs()))
            }
        };
        let pad = spec.width.saturating_sub(body.chars().count() + sign.len());
        // Numbers stand to the right unless told otherwise, texts to the left.
        let side = spec.side.unwrap_or(match self.number() {
            Some(_) => '>',
            None => '<',
        });
        let fill = |n: usize| -> String { std::iter::repeat_n(spec.fill, n).collect() };
        Ok(match side {
            '=' => format!("{sign}{}{body}", fill(pad)),
            '>' => format!("{}{sign}{body}", fill(pad)),
            '^' => format!("{}{sign}{body}{}", fill(pad / 2), fill(pad - pad / 2)),
            _ => format!("{sign}{body}{}", fill(pad)),
        })
    }

    /// Roughly what a copy of it takes, for the bound on what a script may
    /// make; a list in it is not copied. More than any bound for tuples in one
    /// another past the deepest: those are copied and dropped each inside the
    /// last.
    pub(super) fn cells(&self) -> usize {
        fn walk(v: &Value, level: usize) -> usize {
            match v {
                Value::Text(t) => 1 + t.len() / 8,
                Value::Vector(xs) => 1 + xs.len(),
                Value::Tuple(_) if level >= DEEPEST => usize::MAX,
                Value::Tuple(xs) => xs
                    .iter()
                    .fold(1, |n, x| walk(x, level + 1).saturating_add(n)),
                _ => 1,
            }
        }
        walk(self, 0)
    }

    /// What it took to make it: a copy, and all that a list of its own holds.
    pub(super) fn made(&self) -> usize {
        match self {
            Value::List(xs) | Value::Dict(xs) => {
                xs.get().iter().fold(1, |n, x| x.cells().saturating_add(n))
            }
            other => other.cells(),
        }
    }
}

/// Where in a dict's keys and values the value of `key` is.
pub(super) fn find(pairs: &[Value], key: &Value) -> Option<usize> {
    pairs
        .chunks(2)
        .position(|p| p[0].same(key))
        .map(|i| 2 * i + 1)
}

/// Gives `key` a value in a dict's keys and values.
pub(super) fn put(pairs: &mut Vec<Value>, key: Value, value: Value) {
    match find(pairs, &key) {
        Some(at) => pairs[at] = value,
        None => pairs.extend([key, value]),
    }
}

/// What comes after the colon in `{value:spec}`.
struct Spec {
    fill: char,
    side: Option<char>,
    plus: bool,
    width: usize,
    thousands: bool,
    decimals: Option<usize>,
    how: Option<char>,
}

impl Spec {
    fn read(text: &str) -> Option<Self> {
        const SIDES: &str = "<>^=";
        let chars: Vec<char> = text.chars().collect();
        let at = |i: usize| chars.get(i).copied();
        let mut i = 0;
        let (mut fill, mut side) = (' ', None);
        if at(1).is_some_and(|c| SIDES.contains(c)) {
            (fill, side) = (chars[0], at(1));
            i = 2;
        } else if at(0).is_some_and(|c| SIDES.contains(c)) {
            side = at(0);
            i = 1;
        }
        let plus = at(i) == Some('+');
        if matches!(at(i), Some('+' | '-' | ' ')) {
            i += 1;
        }
        if at(i) == Some('0') {
            (fill, side) = ('0', side.or(Some('=')));
            i += 1;
        }
        let number = |i: &mut usize| -> Option<usize> {
            let from = *i;
            while at(*i).is_some_and(|c| c.is_ascii_digit()) {
                *i += 1;
            }
            chars[from..*i].iter().collect::<String>().parse().ok()
        };
        // Bounded: a width of a thousand million is a mistake and a gigabyte.
        let width = number(&mut i).unwrap_or(0).min(1000);
        let thousands = at(i) == Some(',');
        i += usize::from(thousands);
        let mut decimals = None;
        if at(i) == Some('.') {
            i += 1;
            decimals = Some(number(&mut i)?.min(30));
        }
        let how = at(i).map(|c| match c {
            'F' => 'f',
            'i' => 'd',
            c => c,
        });
        let whole = i + usize::from(how.is_some()) == chars.len();
        let known = matches!(how, None | Some('d' | 'f' | 'e' | 'g' | '%' | 's'));
        (whole && known).then_some(Self {
            fill,
            side,
            plus,
            width,
            thousands,
            decimals,
            how,
        })
    }

    /// `x`, which is not below zero, in the digits asked for.
    fn digits(&self, how: Option<char>, x: f64) -> String {
        let mut text = match (how, self.decimals) {
            (Some('d'), _) => format!("{x:.0}"),
            (Some('f'), n) => format!("{x:.*}", n.unwrap_or(6)),
            (Some('%'), n) => format!("{:.*}%", n.unwrap_or(6), x * 100.0),
            (Some('e'), n) => format!("{x:.*e}", n.unwrap_or(6)),
            (_, Some(n)) => significant(x, n.max(1)),
            _ => Value::Number(x).display(),
        };
        if self.thousands {
            let mut at = text.find(['.', '%', 'e']).unwrap_or(text.len());
            while at > 3 {
                at -= 3;
                text.insert(at, ',');
            }
        }
        text
    }
}

/// `x` to `n` significant digits, without the zeros that say nothing.
fn significant(x: f64, n: usize) -> String {
    if x == 0.0 || !x.is_finite() {
        return Value::Number(x).display();
    }
    let power = x.abs().log10().floor() as i32;
    if power < -5 || power >= n as i32 {
        return format!("{x:.*e}", n - 1);
    }
    let text = format!("{x:.*}", (n as i32 - 1 - power).max(0) as usize);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

fn truth(b: bool) -> String {
    if b { "True" } else { "False" }.to_string()
}

/// A number as a script reads it back exactly.
pub(super) fn number(x: f64) -> String {
    if x == x.trunc() && x.abs() < 1e15 {
        format!("{x:.1}")
    } else {
        format!("{x:?}")
    }
}

/// A text as [`crate::script`] reads it back: in double quotes, with what
/// would end it or break the line written as an escape and every other letter
/// as it is.
pub(crate) fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
