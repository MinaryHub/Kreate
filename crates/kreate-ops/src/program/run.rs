//! A script run: its names, loops and arithmetic worked out as it goes, and
//! each operator line handed over when it is reached.
//!
//! As it goes, and not all of it beforehand: `size("Table")` after a line that
//! makes the table, or moves it, has to be the table as that line left it.

use super::parse::{Argument, Clause, Expr, Function, How, Op, Part, Stmt, Target, Test, What};
use super::value::{find, first, put, Room, Value};
use super::{builtins, check, Host, Mistake, MOST_LINES};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Steps it will not work past: loops in loops that make no lines would
/// otherwise never meet [`MOST_LINES`] and hold the application still.
const MOST_STEPS: usize = 2_000_000;

/// And how much it may put into lists and texts, for one that doubles a list a
/// hundred times.
const MOST_CELLS: usize = 5_000_000;

/// How many letters of a line, or of what is printed, take the memory of one
/// thing in a list.
const LETTERS: usize = 32;

/// A value this small is read as often as it likes: only copying long ones
/// again and again is worth counting.
const SMALL: usize = 64;

/// How deep statements, values and calls may stand inside one another while
/// they run: what a tree with branches on branches takes, and well within the
/// main thread's stack.
const DEEPEST: usize = 100;

/// Why it is no longer running.
pub(super) enum Halt {
    /// The host said so, and has told why.
    Stopped,
    /// A value could not be worked out; the statement it is in is still to be
    /// said.
    Wrong(String),
    Told(Mistake),
}

impl From<String> for Halt {
    fn from(why: String) -> Self {
        Halt::Wrong(why)
    }
}

impl From<&str> for Halt {
    fn from(why: &str) -> Self {
        Halt::Wrong(why.to_string())
    }
}

type Going<T> = Result<T, Halt>;

/// What a statement does to the ones after it.
enum Flow {
    On,
    Break,
    Continue,
    Return(Value),
}

/// A `def`'s own names while it runs.
#[derive(Default)]
struct Frame {
    names: HashMap<String, Value>,
    global: HashSet<String>,
}

/// A `def`, and what its parameters are when they are not given: worked out
/// once, where it stands, as Python works them out.
#[derive(Clone)]
struct Defined {
    function: Rc<Function>,
    defaults: Rc<Vec<Option<Value>>>,
}

pub(super) struct Machine<'a> {
    source: &'a str,
    /// Every name the script gives a value to, anywhere in it.
    names: &'a HashSet<String>,
    host: &'a mut dyn Host,
    globals: HashMap<String, Value>,
    frames: Vec<Frame>,
    defs: HashMap<String, Defined>,
    line: usize,
    steps: usize,
    cells: usize,
    lines: usize,
    depth: usize,
    chance: u64,
    started: Instant,
    /// How much of the time since then was the host's.
    waited: Duration,
}

impl<'a> Machine<'a> {
    pub fn new(source: &'a str, names: &'a HashSet<String>, host: &'a mut dyn Host) -> Self {
        Self {
            source,
            names,
            host,
            globals: HashMap::new(),
            frames: Vec::new(),
            defs: HashMap::new(),
            line: 0,
            steps: 0,
            cells: 0,
            lines: 0,
            depth: 0,
            chance: 0,
            started: Instant::now(),
            waited: Duration::ZERO,
        }
    }

    pub fn statement(&mut self, s: &Stmt) -> Going<()> {
        self.perform(s).map(|_| ())
    }

    // --- statements ---------------------------------------------------------

    fn block(&mut self, body: &[Stmt]) -> Going<Flow> {
        for s in body {
            match self.perform(s)? {
                Flow::On => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::On)
    }

    fn perform(&mut self, s: &Stmt) -> Going<Flow> {
        self.line = s.line;
        let done = self.deeper(|m| m.act(&s.what));
        done.map_err(|halt| match halt {
            Halt::Wrong(why) => Halt::Told(Mistake::at(self.source, s.line, why)),
            told => told,
        })
    }

    fn act(&mut self, what: &What) -> Going<Flow> {
        match what {
            What::Nothing => {}
            What::Break => return Ok(Flow::Break),
            What::Continue => return Ok(Flow::Continue),
            What::Do(value) => drop(self.value(value)?),
            What::Set(targets, value) => {
                let value = self.value(value)?;
                if let Some((last, others)) = targets.split_last() {
                    for target in others {
                        let copy = self.read(value.clone())?;
                        self.give(target, copy)?;
                    }
                    self.give(last, value)?;
                }
            }
            What::Change(target, op, by) => self.change(target, *op, by)?,
            What::Return(None) => return Ok(Flow::Return(Value::None)),
            What::Return(Some(value)) => return Ok(Flow::Return(self.value(value)?)),
            What::Global(names) => {
                if let Some(frame) = self.frames.last_mut() {
                    frame.global.extend(names.iter().cloned());
                }
            }
            What::Define(function) => self.define(function)?,
            What::If(branches, otherwise) => {
                for (test, body) in branches {
                    if self.value(test)?.truthy() {
                        return self.block(body);
                    }
                }
                return self.block(otherwise);
            }
            What::While(test, body) => {
                while self.value(test)?.truthy() {
                    match self.block(body)? {
                        Flow::Break => break,
                        back @ Flow::Return(_) => return Ok(back),
                        Flow::On | Flow::Continue => {}
                    }
                }
            }
            What::For(target, over, body) => {
                let items = self.items(over)?;
                // Told before it starts: found out at the end, five thousand
                // objects would be in the scene already.
                if items.len() > MOST_LINES && check::makes_lines(body, self.names) {
                    return Err(too_many_lines());
                }
                for item in items {
                    self.give(target, item)?;
                    match self.block(body)? {
                        Flow::Break => break,
                        back @ Flow::Return(_) => return Ok(back),
                        Flow::On | Flow::Continue => {}
                    }
                }
            }
        }
        Ok(Flow::On)
    }

    fn define(&mut self, function: &Rc<Function>) -> Going<()> {
        let mut defaults = Vec::new();
        for (_, default) in &function.params {
            defaults.push(default.as_ref().map(|d| self.value(d)).transpose()?);
        }
        let defined = Defined {
            function: function.clone(),
            defaults: Rc::new(defaults),
        };
        self.defs.insert(function.name.clone(), defined);
        Ok(())
    }

    fn items(&mut self, over: &Expr) -> Going<Vec<Value>> {
        let over = self.value(over)?;
        let count = over
            .count()
            .ok_or_else(|| format!("a for goes over range(...) or a list, not {}", over.kind()))?;
        // By how many there are, and where those are long by what a copy of
        // them takes.
        self.grow(count.max(over.apart() / 4))?;
        Ok(over.items().unwrap_or_default())
    }

    // --- names --------------------------------------------------------------

    fn look(&self, name: &str) -> Option<&Value> {
        self.frames
            .last()
            .and_then(|f| f.names.get(name))
            .or_else(|| self.globals.get(name))
    }

    /// The names of the def being run, or the script's own.
    fn here(&mut self) -> &mut HashMap<String, Value> {
        match self.frames.last_mut() {
            Some(frame) => &mut frame.names,
            None => &mut self.globals,
        }
    }

    fn set(&mut self, name: &str, value: Value) {
        let global = |f: &Frame| f.global.contains(name);
        let names = match self.frames.last().is_some_and(global) {
            true => &mut self.globals,
            false => self.here(),
        };
        names.insert(name.to_string(), value);
    }

    fn give(&mut self, target: &Target, value: Value) -> Going<()> {
        match target {
            Target::Name(name) => self.set(name, value),
            Target::Parts(targets) => {
                let wanted = targets.len();
                let count = value
                    .count()
                    .ok_or_else(|| format!("{} is one thing, for {wanted} names", value.kind()))?;
                if count != wanted {
                    return Err(format!("{count} values for {wanted} names").into());
                }
                let parts = value.items().unwrap_or_default();
                for (target, part) in targets.iter().zip(parts) {
                    self.give(target, part)?;
                }
            }
            Target::At(base, index) => {
                let (base, index) = (self.value(base)?, self.value(index)?);
                self.grow(1)?;
                place(&base, index, value)?;
            }
        }
        Ok(())
    }

    /// `target op= by`.
    fn change(&mut self, target: &Target, op: Op, by: &Expr) -> Going<()> {
        let by = self.value(by)?;
        match target {
            Target::Name(name) => {
                let ours = |f: &Frame| f.names.contains_key(name) || f.global.contains(name);
                if self.globals.contains_key(name) && !self.frames.last().is_none_or(ours) {
                    return Err(format!(
                        "`{name}` is from outside this def: `global {name}` first, to change it"
                    )
                    .into());
                }
                let old = self.named(name)?;
                if let Some(new) = self.changed(op, old, by)? {
                    self.set(name, new);
                }
            }
            Target::At(base, index) => {
                let (base, index) = (self.value(base)?, self.value(index)?);
                let old = element(&base, &index)?;
                if let Some(new) = self.changed(op, old, by)? {
                    place(&base, index, new)?;
                }
            }
            Target::Parts(_) => return Err("one name at a time can be changed".into()),
        }
        Ok(())
    }

    /// What `old` becomes. `None` for a list added to: it grows where it is,
    /// for every name it has.
    fn changed(&mut self, op: Op, old: Value, by: Value) -> Going<Option<Value>> {
        if let (Op::Add, Value::List(xs)) = (op, &old) {
            if by.count().is_some() {
                self.grow(by.apart())?;
                let more = by.items().unwrap_or_default();
                xs.change().extend(more);
                return Ok(None);
            }
        }
        self.combined(op, old, by).map(Some)
    }

    fn combined(&mut self, op: Op, a: Value, b: Value) -> Going<Value> {
        let made = combine(op, a, b, self.room())?;
        self.made(made)
    }

    // --- bounds -------------------------------------------------------------

    fn deeper<T>(&mut self, run: impl FnOnce(&mut Self) -> Going<T>) -> Going<T> {
        self.steps += 1;
        if self.steps > MOST_STEPS {
            return Err(
                format!("the loops run more than {MOST_STEPS} steps: make fewer at once").into(),
            );
        }
        self.room().has_time(self.steps)?;
        if self.depth >= DEEPEST {
            return Err("this calls itself too many times over: is there an end to it?".into());
        }
        self.depth += 1;
        let out = run(self);
        self.depth -= 1;
        out
    }

    /// What it may still do.
    fn room(&self) -> Room {
        let left = MOST_CELLS.saturating_sub(self.cells);
        Room::new(left, self.started + self.waited)
    }

    fn grow(&mut self, by: usize) -> Going<()> {
        self.room().holds(by)?;
        self.cells += by;
        Ok(())
    }

    /// `value`, just made, with what it took counted.
    fn made(&mut self, value: Value) -> Going<Value> {
        self.made_of(value, 0)
    }

    /// The same, of which `counted` was counted while it was made.
    fn made_of(&mut self, value: Value, counted: usize) -> Going<Value> {
        self.grow(value.made().saturating_sub(counted))?;
        Ok(value)
    }

    /// `value`, copied from where it stays: a short one as often as it likes,
    /// and a long one counted, for what is made of the copies adds up.
    fn read(&mut self, value: Value) -> Going<Value> {
        let cells = value.cells();
        if cells > SMALL {
            self.grow(cells)?;
        }
        Ok(value)
    }

    /// What the host answers, the time it takes for that left out.
    fn asked<T>(&mut self, ask: impl FnOnce(&mut dyn Host) -> T) -> T {
        let since = Instant::now();
        let answer = ask(&mut *self.host);
        self.waited += since.elapsed();
        answer
    }

    // --- values -------------------------------------------------------------

    /// What an expression comes to.
    fn value(&mut self, e: &Expr) -> Going<Value> {
        self.deeper(|m| m.work_out(e))
    }

    fn number(&mut self, e: &Expr) -> Going<f64> {
        let v = self.value(e)?;
        v.number()
            .ok_or_else(|| Halt::Wrong(format!("a number is wanted, not {}", v.kind())))
    }

    /// What is in a list or a tuple as it is written, and how much of that is
    /// counted.
    fn values(&mut self, xs: &[Expr]) -> Going<(Vec<Value>, usize)> {
        let (mut values, mut counted) = (Vec::new(), 0);
        for x in xs {
            match x {
                Expr::Spread(e) => {
                    let of = self.value(e)?;
                    self.grow(of.apart())?;
                    counted += of.apart();
                    values.extend(spread(&of)?);
                }
                x => values.push(self.value(x)?),
            }
        }
        Ok((values, counted))
    }

    /// The longer of its branches are functions of their own: all in one, every
    /// level of a nested value would hold room for all of them.
    fn work_out(&mut self, e: &Expr) -> Going<Value> {
        match e {
            Expr::None => Ok(Value::None),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Number(x, _) => Ok(Value::Number(*x)),
            Expr::Text(t) => self.read(Value::Text(t.clone())),
            Expr::Name(name) => self.named(name),
            Expr::Format(parts) => self.format(parts),
            Expr::Tuple(xs) => {
                let (xs, counted) = self.values(xs)?;
                self.made_of(Value::Tuple(xs), counted)
            }
            Expr::List(xs) => {
                let (xs, counted) = self.values(xs)?;
                self.made_of(Value::list(xs), counted)
            }
            Expr::Dict(pairs) => self.dict(pairs),
            Expr::Each(key, make, clauses) => self.each(key.as_deref(), make, clauses),
            Expr::Negate(e) => self.negate(e),
            Expr::Not(e) => Ok(Value::Bool(!self.value(e)?.truthy())),
            Expr::And(a, b) => {
                let a = self.value(a)?;
                match a.truthy() {
                    true => self.value(b),
                    false => Ok(a),
                }
            }
            Expr::Or(a, b) => {
                let a = self.value(a)?;
                match a.truthy() {
                    true => Ok(a),
                    false => self.value(b),
                }
            }
            Expr::Choose(test, yes, no) => {
                let taken = if self.value(test)?.truthy() { yes } else { no };
                self.value(taken)
            }
            Expr::Binary(op, a, b) => {
                let (a, b) = (self.value(a)?, self.value(b)?);
                self.combined(*op, a, b)
            }
            Expr::Compare(first, rest) => self.compare(first, rest),
            Expr::At(base, index) => {
                let (base, index) = (self.value(base)?, self.value(index)?);
                self.read(element(&base, &index)?)
            }
            Expr::Slice(base, bounds) => self.slice(base, bounds),
            Expr::Member(base, name) => self.member(base, name),
            Expr::Call(what, args) => self.call(what, args),
            Expr::Spread(_) => Err("a `*` stands in a list, a tuple or a call".into()),
        }
    }

    fn named(&mut self, name: &str) -> Going<Value> {
        if let Some(value) = self.look(name) {
            let value = value.clone();
            return self.read(value);
        }
        if let Some(x) = constant(name) {
            return Ok(Value::Number(x));
        }
        Err(Halt::Wrong(match self.names.contains(name) {
            true => format!("`{name}` has no value yet"),
            false => check::unknown_name(name, self.names),
        }))
    }

    fn format(&mut self, parts: &[Part]) -> Going<Value> {
        let mut text = String::new();
        for part in parts {
            match part {
                Part::Text(t) => text.push_str(t),
                Part::Value(e, spec) => {
                    text.push_str(&self.value(e)?.formatted(spec)?);
                    self.room().holds_text(text.len())?;
                }
            }
        }
        self.made(Value::Text(text))
    }

    fn dict(&mut self, pairs: &[(Expr, Expr)]) -> Going<Value> {
        let mut held = Vec::new();
        for (key, value) in pairs {
            let (key, value) = (self.value(key)?, self.value(value)?);
            put(&mut held, key, value)?;
        }
        self.made(Value::Dict(held.into()))
    }

    fn negate(&mut self, e: &Expr) -> Going<Value> {
        Ok(match self.value(e)? {
            Value::Vector(xs) => Value::Vector(xs.into_iter().map(|x| -x).collect()),
            v => {
                let x = v.number();
                Value::Number(-x.ok_or_else(|| format!("a minus before {}", v.kind()))?)
            }
        })
    }

    fn compare(&mut self, first: &Expr, rest: &[(Test, Expr)]) -> Going<Value> {
        let mut left = self.value(first)?;
        for (test, right) in rest {
            let right = self.value(right)?;
            if !passes(*test, &left, &right, self.room())? {
                return Ok(Value::Bool(false));
            }
            left = right;
        }
        Ok(Value::Bool(true))
    }

    fn slice(&mut self, base: &Expr, bounds: &[Option<Box<Expr>>; 3]) -> Going<Value> {
        let base = self.value(base)?;
        let mut numbers = [None; 3];
        for (number, bound) in numbers.iter_mut().zip(bounds) {
            if let Some(bound) = bound {
                *number = Some(self.number(bound)?);
            }
        }
        let made = slice(&base, numbers)?;
        self.made(made)
    }

    fn member(&mut self, base: &Expr, name: &str) -> Going<Value> {
        if self.is_module(base) {
            return match constant(name) {
                Some(x) => Ok(Value::Number(x)),
                None => Err(format!("math has pi, tau, e and inf, not {name}").into()),
            };
        }
        let base = self.value(base)?;
        let axis = ["x", "y", "z", "w"].iter().position(|a| *a == name);
        match (axis, base.numbers()) {
            (Some(i), Some(xs)) if i < xs.len() => Ok(Value::Number(xs[i])),
            (None, Some(xs)) if name == "length" => {
                Ok(Value::Number(xs.iter().map(|x| x * x).sum::<f64>().sqrt()))
            }
            // `bbox("Table").max.z`.
            (None, Some(xs)) if xs.len() == 6 && name == "min" => {
                Ok(Value::Vector(xs[..3].to_vec()))
            }
            (None, Some(xs)) if xs.len() == 6 && name == "max" => {
                Ok(Value::Vector(xs[3..].to_vec()))
            }
            _ => Err(format!("{} has no `.{name}`", base.kind()).into()),
        }
    }

    fn each(&mut self, key: Option<&Expr>, make: &Expr, clauses: &[Clause]) -> Going<Value> {
        // Its names are its own: what they held before, they hold after.
        let mut names = Vec::new();
        for c in clauses {
            names_in(&c.target, &mut names);
        }
        let before: Vec<Option<Value>> =
            names.iter().map(|n| self.here().get(*n).cloned()).collect();
        let mut held = Vec::new();
        let made = self.gather(key, make, clauses, &mut held);
        for (name, value) in names.into_iter().zip(before) {
            match value {
                Some(value) => self.here().insert(name.clone(), value),
                None => self.here().remove(name),
            };
        }
        made?;
        Ok(match key {
            Some(_) => Value::Dict(held.into()),
            None => Value::list(held),
        })
    }

    fn gather(
        &mut self,
        key: Option<&Expr>,
        make: &Expr,
        clauses: &[Clause],
        into: &mut Vec<Value>,
    ) -> Going<()> {
        let Some((clause, inner)) = clauses.split_first() else {
            let key = key.map(|k| self.value(k)).transpose()?;
            let value = self.value(make)?;
            self.grow(value.cells())?;
            match key {
                Some(key) => put(into, key, value)?,
                None => into.push(value),
            }
            return Ok(());
        };
        'item: for item in self.items(&clause.over)? {
            self.give(&clause.target, item)?;
            for test in &clause.tests {
                if !self.value(test)?.truthy() {
                    continue 'item;
                }
            }
            self.gather(key, make, inner, into)?;
        }
        Ok(())
    }

    // --- calls --------------------------------------------------------------

    fn is_module(&self, e: &Expr) -> bool {
        matches!(e, Expr::Name(n) if check::is_module(n) && !self.names.contains(n))
    }

    fn call(&mut self, what: &Expr, args: &[Argument]) -> Going<Value> {
        if let Some(id) = check::operator_id(what, self.names) {
            return self.operator(&id, args);
        }
        match what {
            Expr::Name(name) => match self.defs.get(name).cloned() {
                Some(own) => self.own(&own, args),
                None => self.builtin(name, args),
            },
            Expr::Member(base, name) if self.is_module(base) => self.builtin(name, args),
            Expr::Member(base, name) => {
                let base = self.value(base)?;
                let (places, named) = self.arguments(args)?;
                // What it is given it may keep: a list as it is, or all that is
                // in it.
                let kept = |v: &Value| match name.as_str() {
                    "extend" | "update" => v.apart(),
                    _ => v.cells(),
                };
                self.grow(places.iter().map(kept).fold(0, usize::saturating_add))?;
                let made = builtins::method(&base, name, places, &named, self.room())?;
                self.made(made)
            }
            _ => Err("only a def, a function or an operator can be called".into()),
        }
    }

    /// The arguments' values: those in places, and those by name.
    fn arguments(&mut self, args: &[Argument]) -> Going<Given> {
        let (mut places, mut named) = Given::default();
        for a in args {
            let value = self.value(&a.value)?;
            match &a.how {
                How::Place => places.push(value),
                How::Name(name) => named.push((name.clone(), value)),
                How::Places => {
                    self.grow(value.apart())?;
                    places.extend(spread(&value)?);
                }
                How::Names => {
                    self.grow(value.made())?;
                    named.extend(by_name(&value)?);
                }
            }
        }
        Ok((places, named))
    }

    /// One operator line, as it would have been written out by hand.
    fn operator(&mut self, id: &str, args: &[Argument]) -> Going<Value> {
        let (at, before) = (self.line, self.cells);
        let mut parts = Vec::new();
        for a in args {
            match &a.how {
                How::Name(name) => {
                    if let Some(text) = self.argument(&a.value)? {
                        parts.push(format!("{name}={text}"));
                    }
                }
                How::Names => {
                    let all = self.value(&a.value)?;
                    self.grow(all.made())?;
                    for (name, value) in by_name(&all)? {
                        if !matches!(value, Value::None) {
                            parts.push(format!("{name}={}", self.written(&value)?));
                        }
                    }
                }
                How::Place | How::Places => {
                    return Err(format!("{id} takes name=value, not a value alone").into());
                }
            }
        }
        self.lines += 1;
        if self.lines > MOST_LINES {
            return Err(too_many_lines());
        }
        let line = format!("kreate.ops.{id}({})", parts.join(", "));
        // The history keeps it, and the console. What its values took has been
        // counted.
        let counted = self.cells - before;
        self.grow((line.len() / LETTERS).saturating_sub(counted))?;
        self.asked(|host| host.line(at, &line))
            .map_err(|_| Halt::Stopped)
    }

    /// A value worked out, as a line has it.
    fn written(&mut self, value: &Value) -> Going<String> {
        let text = value.script()?;
        self.grow(text.len() / LETTERS)?;
        Ok(text)
    }

    /// A parameter's value as the line has it: a plain one as it was written,
    /// for the parameter's own check to read, and the rest worked out. `None`
    /// for one that is None: left out, as though it had not been given.
    fn argument(&mut self, e: &Expr) -> Going<Option<String>> {
        if let Some(plain) = check::plain(e) {
            return Ok(Some(plain));
        }
        let whole = |xs: &[Expr]| !xs.iter().any(|x| matches!(x, Expr::Spread(_)));
        let (open, xs, close) = match e {
            Expr::Tuple(xs) if whole(xs) => ("(", xs, ")"),
            Expr::List(xs) if whole(xs) => ("[", xs, "]"),
            _ => {
                return Ok(match self.value(e)? {
                    Value::None => None,
                    value => Some(self.written(&value)?),
                });
            }
        };
        let parts = self.deeper(|m| {
            let mut parts = Vec::new();
            for x in xs {
                parts.push(m.argument(x)?.ok_or("a None among its numbers")?);
            }
            Ok(parts)
        })?;
        Ok(Some(format!("{open}{}{close}", parts.join(", "))))
    }

    fn own(&mut self, own: &Defined, args: &[Argument]) -> Going<Value> {
        let f = &own.function;
        let (places, named) = self.arguments(args)?;
        if places.len() > f.params.len() {
            let (takes, given) = (f.params.len(), places.len());
            return Err(format!("{} takes {takes} values, not {given}", f.name).into());
        }
        let mut frame = Frame::default();
        for ((name, _), value) in f.params.iter().zip(places) {
            frame.names.insert(name.clone(), value);
        }
        for (name, value) in named {
            if !f.params.iter().any(|(p, _)| *p == name) {
                return Err(format!("{} has no `{name}`", f.name).into());
            }
            if frame.names.insert(name.clone(), value).is_some() {
                return Err(format!("{} is given `{name}` twice", f.name).into());
            }
        }
        for ((name, _), default) in f.params.iter().zip(own.defaults.iter()) {
            if !frame.names.contains_key(name) {
                let default = default.clone();
                let value = default.ok_or_else(|| format!("{} needs `{name}`", f.name))?;
                frame.names.insert(name.clone(), self.read(value)?);
            }
        }
        let line = self.line;
        self.frames.push(frame);
        let done = self.block(&f.body);
        self.frames.pop();
        self.line = line;
        Ok(match done? {
            Flow::Return(value) => value,
            _ => Value::None,
        })
    }

    fn builtin(&mut self, name: &str, args: &[Argument]) -> Going<Value> {
        if !check::is_function(name) && self.names.contains(name) {
            return Err(format!("`{name}` is a value, not a def to call").into());
        }
        let (places, named) = self.arguments(args)?;
        if super::QUERIES.iter().any(|(q, _)| *q == name) {
            if !named.is_empty() {
                return Err(format!("{name} takes a name alone: {name}(\"Cube\")").into());
            }
            let answer = self.asked(|host| host.ask(name, &places))?;
            return self.made(answer);
        }
        if name == "print" {
            let text = builtins::joined(&places, " ", self.room())?;
            // Kept as a line is, for whoever reads what the script did.
            self.grow(1 + text.len() / LETTERS)?;
            let at = self.line;
            self.asked(|host| host.say(at, &text));
            return Ok(Value::None);
        }
        let made = match self.random(name, &places)? {
            Some(value) => value,
            None => builtins::call(name, places, named, self.room())?,
        };
        self.made(made)
    }

    // --- chance -------------------------------------------------------------

    /// The next of a row of numbers that looks like chance and is the same row
    /// in every run: a script tried and then applied has to do the same thing
    /// twice.
    fn chance(&mut self) -> f64 {
        // SplitMix64.
        self.chance = self.chance.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.chance;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// One of `n`.
    fn pick(&mut self, n: usize) -> usize {
        ((self.chance() * n as f64) as usize).min(n.saturating_sub(1))
    }

    fn random(&mut self, name: &str, args: &[Value]) -> Going<Option<Value>> {
        let numbers: Option<Vec<f64>> = args.iter().map(Value::number).collect();
        Ok(Some(match (name, args, numbers.as_deref()) {
            ("random", [], _) => Value::Number(self.chance()),
            ("seed", _, seed) => {
                self.chance = seed.and_then(|s| s.first()).map_or(0, |s| s.to_bits());
                Value::None
            }
            ("uniform", _, Some([a, b])) => Value::Number(a + (b - a) * self.chance()),
            ("randint", _, Some([a, b])) if a <= b => {
                let count = (b.trunc() - a.trunc()) as usize;
                Value::Number(a.trunc() + self.pick(count.saturating_add(1)) as f64)
            }
            ("gauss" | "normalvariate", _, Some([middle, spread])) => {
                // Box and Muller's.
                let r = (-2.0 * (1.0 - self.chance()).ln()).sqrt();
                Value::Number(middle + spread * r * (std::f64::consts::TAU * self.chance()).cos())
            }
            ("choice", [from], _) => {
                let count = from.count().filter(|n| *n > 0);
                let count = count.ok_or("choice takes a list with something in it")?;
                let at = self.pick(count);
                match from {
                    // One of its keys.
                    Value::Dict(pairs) => pairs.get()[2 * at].clone(),
                    _ => element(from, &Value::Number(at as f64))?,
                }
            }
            ("sample", [from, _], _) => {
                self.room().holds(from.apart())?;
                let mut items = from.items().ok_or("sample takes a list and a number")?;
                let wanted = args[1].number().unwrap_or(0.0).max(0.0) as usize;
                let mut out = Vec::new();
                while out.len() < wanted && !items.is_empty() {
                    let at = self.pick(items.len());
                    out.push(items.swap_remove(at));
                }
                Value::list(out)
            }
            ("shuffle", [Value::List(xs)], _) => {
                let count = xs.get().len();
                for i in (1..count).rev() {
                    let j = self.pick(i + 1);
                    xs.change().swap(i, j);
                }
                Value::None
            }
            _ if builtins::RANDOM.contains(&name) => {
                return Err(format!("random.{name} is not called like that").into());
            }
            _ => return Ok(None),
        }))
    }
}

/// The values given in places, and those given by name.
type Given = (Vec<Value>, Vec<(String, Value)>);

fn too_many_lines() -> Halt {
    Halt::Wrong(format!(
        "the loops make more than {MOST_LINES} lines: make fewer at once"
    ))
}

/// `pi`, `tau`, `e` and `inf`, for a script that has no name of its own there.
pub(super) fn constant(name: &str) -> Option<f64> {
    Some(match name {
        "pi" => std::f64::consts::PI,
        "tau" => std::f64::consts::TAU,
        "e" => std::f64::consts::E,
        "inf" => f64::INFINITY,
        _ => return None,
    })
}

/// What `*value` stands for.
fn spread(value: &Value) -> Result<Vec<Value>, String> {
    let items = value.items();
    items.ok_or_else(|| format!("a `*` takes a list apart, not {}", value.kind()))
}

fn names_in<'t>(target: &'t Target, out: &mut Vec<&'t String>) {
    match target {
        Target::Name(n) => out.push(n),
        Target::Parts(parts) => parts.iter().for_each(|p| names_in(p, out)),
        Target::At(..) => {}
    }
}

/// `**dict` as the parameters it gives.
fn by_name(value: &Value) -> Result<Vec<(String, Value)>, String> {
    let Value::Dict(pairs) = value else {
        return Err(format!("`**` before {}: it takes a dict", value.kind()));
    };
    let pairs = pairs.get();
    let named = pairs.chunks(2).map(|pair| match pair[0].text() {
        Some(name) => Ok((name.to_string(), pair[1].clone())),
        None => Err(format!(
            "a parameter's name is a text, not {}",
            pair[0].kind()
        )),
    });
    named.collect()
}

/// Which place an index means: from the end, below zero.
pub(super) fn position(index: &Value, count: usize) -> Result<usize, String> {
    let Some(i) = index.number().filter(|i| *i == i.trunc()) else {
        return Err(format!("{} is not a place in a list", index.display()));
    };
    let at = if i < 0.0 { i + count as f64 } else { i };
    if at < 0.0 || at >= count as f64 {
        return Err(format!("no place {i}: there are {count}, from 0"));
    }
    Ok(at as usize)
}

fn element(from: &Value, index: &Value) -> Result<Value, String> {
    match from {
        Value::Vector(xs) => Ok(Value::Number(xs[position(index, xs.len())?])),
        Value::Tuple(xs) => Ok(xs[position(index, xs.len())?].clone()),
        Value::List(xs) => {
            let xs = xs.get();
            Ok(xs[position(index, xs.len())?].clone())
        }
        Value::Text(t) => {
            let at = position(index, t.chars().count())?;
            Ok(Value::Text(t.chars().skip(at).take(1).collect()))
        }
        Value::Dict(pairs) => {
            let pairs = pairs.get();
            find(&pairs, index)
                .map(|at| pairs[at].clone())
                .ok_or_else(|| format!("nothing is under {}", index.display()))
        }
        other => Err(format!("{} has no places in it", other.kind())),
    }
}

/// `into[index] = value`.
fn place(into: &Value, index: Value, value: Value) -> Result<(), String> {
    // What was there is let go of when the list is no longer borrowed: it may
    // be the last to hold it.
    let _old = match into {
        Value::List(xs) => {
            let mut xs = xs.change();
            let at = position(&index, xs.len())?;
            std::mem::replace(&mut xs[at], value)
        }
        Value::Dict(pairs) => {
            index.is_key()?;
            let at = find(&pairs.get(), &index);
            let mut pairs = pairs.change();
            match at {
                Some(at) => std::mem::replace(&mut pairs[at], value),
                None => {
                    pairs.extend([index, value]);
                    Value::None
                }
            }
        }
        other => {
            return Err(format!(
                "{} cannot be changed in place: make a new one",
                other.kind()
            ));
        }
    };
    Ok(())
}

fn slice(from: &Value, bounds: [Option<f64>; 3]) -> Result<Value, String> {
    let count = from
        .count()
        .ok_or_else(|| format!("{} has no places in it", from.kind()))?;
    let count = count as f64;
    let step = bounds[2].unwrap_or(1.0);
    if step == 0.0 || step != step.trunc() {
        return Err("a slice's step is a whole number, and not zero".into());
    }
    let backwards = step < 0.0;
    let (low, high) = match backwards {
        true => (-1.0, count - 1.0),
        false => (0.0, count),
    };
    let bound = |x: Option<f64>, other: f64| match x {
        Some(x) => (if x < 0.0 { x + count } else { x }).clamp(low, high),
        None => other,
    };
    // Backwards, from the last down to the first and with it.
    let (first, last) = if backwards { (high, low) } else { (low, high) };
    let (mut at, end) = (bound(bounds[0], first), bound(bounds[1], last));
    // Which of them, and only those copied: a long list is taken apart three
    // things at a time.
    let mut places: Vec<usize> = Vec::new();
    while (backwards && at > end) || (!backwards && at < end) {
        // A bound that is no whole number is as good as the one below it.
        places.push(at as usize);
        at += step;
    }
    let of = |xs: &[Value]| -> Vec<Value> { places.iter().map(|i| xs[*i].clone()).collect() };
    Ok(match from {
        Value::Text(t) => {
            let letters: Vec<char> = t.chars().collect();
            Value::Text(places.iter().map(|i| letters[*i]).collect())
        }
        Value::Vector(xs) => Value::Vector(places.iter().map(|i| xs[*i]).collect()),
        Value::Tuple(xs) => Value::Tuple(of(xs)),
        Value::List(xs) => Value::list(of(&xs.get())),
        _ => Value::list(of(&from.items().unwrap_or_default())),
    })
}

fn passes(test: Test, a: &Value, b: &Value, room: Room) -> Result<bool, String> {
    let inside = || -> Result<bool, String> {
        Ok(match b {
            Value::Text(all) => a.text().is_some_and(|part| all.contains(part)),
            Value::Vector(xs) => a.number().is_some_and(|x| xs.contains(&x)),
            Value::Tuple(xs) => first(xs, a, room)?.is_some(),
            Value::List(xs) => first(&xs.get(), a, room)?.is_some(),
            Value::Dict(pairs) => find(&pairs.get(), a).is_some(),
            _ => return Err(format!("nothing can be in {}", b.kind())),
        })
    };
    let ordered = |wanted: &[Ordering]| -> Result<bool, String> {
        a.order(b)
            .map(|o| wanted.contains(&o))
            .ok_or_else(|| format!("{} and {} cannot be compared", a.kind(), b.kind()))
    };
    match test {
        Test::Is => Ok(a.same(b)),
        Test::IsNot => Ok(!a.same(b)),
        Test::In => inside(),
        Test::NotIn => inside().map(|x| !x),
        Test::Less => ordered(&[Ordering::Less]),
        Test::LessEq => ordered(&[Ordering::Less, Ordering::Equal]),
        Test::Greater => ordered(&[Ordering::Greater]),
        Test::GreaterEq => ordered(&[Ordering::Greater, Ordering::Equal]),
    }
}

/// `a op b`, for numbers, vectors, texts and lists, where there is room for
/// what it comes to.
pub(super) fn combine(op: Op, a: Value, b: Value, room: Room) -> Result<Value, String> {
    if let (Some(x), Some(y)) = (a.number(), b.number()) {
        return arithmetic(op, x, y).map(Value::Number);
    }
    if matches!(a, Value::Vector(_)) || matches!(b, Value::Vector(_)) {
        if let Some(made) = vectors(op, &a, &b) {
            return made;
        }
    }
    let (kinds, times) = ((a.kind(), b.kind()), a.number().or(b.number()));
    match (op, a, b) {
        // `"Leg_%02d" % i`.
        (Op::Rem, Value::Text(t), with) => builtins::percent(&t, with, room).map(Value::Text),
        // Any one text makes all of it one: `"Bolt_" + i`.
        (Op::Add, Value::Text(a), b) => Ok(Value::Text(a + &b.display())),
        (Op::Add, a, Value::Text(b)) => Ok(Value::Text(a.display() + &b)),
        (Op::Add, Value::List(a), Value::List(b)) => {
            room.holds(a.copied().saturating_add(b.copied()))?;
            let more = b.taken();
            let mut all = a.taken();
            all.extend(more);
            Ok(Value::list(all))
        }
        (Op::Add, Value::Tuple(mut a), Value::Tuple(b)) => {
            a.extend(b);
            Ok(Value::Tuple(a))
        }
        (Op::Mul, Value::List(xs), _) | (Op::Mul, _, Value::List(xs)) if times.is_some() => {
            // By all that is in it, and not by how many things: each time is a
            // copy of each of them.
            let n = repeats(times);
            room.holds(n.saturating_mul(xs.made()))?;
            let xs = xs.get();
            Ok(Value::list(
                xs.iter().cycle().take(n * xs.len()).cloned().collect(),
            ))
        }
        (Op::Mul, Value::Text(t), _) | (Op::Mul, _, Value::Text(t)) if times.is_some() => {
            let n = repeats(times);
            room.holds_text(n.saturating_mul(t.len()))?;
            Ok(Value::Text(t.repeat(n)))
        }
        // What a tuple times a number is in Python, nobody laying out a scene
        // means.
        (_, t @ Value::Tuple(_), _) | (_, _, t @ Value::Tuple(_)) if times.is_some() => {
            Err(format!(
                "a tuple is not worked out with: vec{} is, number by number",
                t.display()
            ))
        }
        _ => Err(format!(
            "{} and {} cannot be worked out together",
            kinds.0, kinds.1
        )),
    }
}

/// How often a text or a list times a number is repeated.
fn repeats(times: Option<f64>) -> usize {
    times.unwrap_or(0.0).max(0.0) as usize
}

/// `a op b` with a vector in it: number by number with as many others, or each
/// with one. `None` for what is neither.
fn vectors(op: Op, a: &Value, b: &Value) -> Option<Result<Value, String>> {
    let pairs: Vec<(f64, f64)> = match (a.numbers(), b.numbers(), op) {
        (Some(x), Some(y), Op::Add | Op::Sub) => {
            if x.len() != y.len() {
                let (x, y) = (x.len(), y.len());
                return Some(Err(format!("{x} numbers and {y} do not go together")));
            }
            x.into_iter().zip(y).collect()
        }
        (Some(x), None, Op::Mul | Op::Div) => {
            let by = b.number()?;
            x.into_iter().map(|x| (x, by)).collect()
        }
        (None, Some(y), Op::Mul) => {
            let by = a.number()?;
            y.into_iter().map(|y| (by, y)).collect()
        }
        _ => return None,
    };
    let made = pairs.into_iter().map(|(a, b)| arithmetic(op, a, b));
    Some(made.collect::<Result<_, _>>().map(Value::Vector))
}

fn arithmetic(op: Op, a: f64, b: f64) -> Result<f64, String> {
    if b == 0.0 && matches!(op, Op::Div | Op::Whole | Op::Rem) {
        return Err("a division by zero".into());
    }
    let x = match op {
        Op::Add => a + b,
        Op::Sub => a - b,
        Op::Mul => a * b,
        Op::Div => a / b,
        Op::Whole => (a / b).floor(),
        // Python's: the sign of the divisor, so `-1 % 24` is 23.
        Op::Rem => a - b * (a / b).floor(),
        Op::Pow => a.powf(b),
    };
    // `inf` is there to be compared with, and stays what it is.
    if x.is_finite() || (x.is_infinite() && (a.is_infinite() || b.is_infinite())) {
        Ok(x)
    } else {
        Err("it comes to no number".into())
    }
}
