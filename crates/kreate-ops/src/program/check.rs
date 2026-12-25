//! A script looked over before any of it runs: every name, function, operator
//! and parameter in it that there is not, told at once.
//!
//! Found one at a time as they were run into, five slips were five round
//! trips, and each of the first four left the lines before it in the document.

use super::builtins::{FUNCTIONS, METHODS, RANDOM};
use super::parse::{Argument, Clause, Expr, How, Part, Stmt, Target, What};
use super::run::constant;
use super::value::quote;
use super::{Listed, Mistake, QUERIES};
use crate::operator::OperatorRegistry;
use crate::script::{check_call, did_you_mean, ScriptError};
use std::collections::HashSet;

/// As many as are told: whoever has more has misread something, and the first
/// of them say what.
const MOST_TOLD: usize = 20;

pub(super) fn is_module(name: &str) -> bool {
    matches!(name, "math" | "random")
}

fn is_query(name: &str) -> bool {
    QUERIES.iter().any(|(q, _)| *q == name)
}

/// Whether `name(...)` is something without a def of the script's own.
pub(super) fn is_function(name: &str) -> bool {
    FUNCTIONS.contains(&name) || RANDOM.contains(&name) || is_query(name)
}

/// The operator `what` names: `object.delete`, with or without the
/// `kreate.ops.` a line is written out with. `None` for a value of the
/// script's own with a dot after it, which is no operator.
pub(super) fn operator_id(what: &Expr, names: &HashSet<String>) -> Option<String> {
    let dotted = what.dotted()?;
    let (root, _) = dotted.split_once('.')?;
    if is_module(root) || names.contains(root) {
        return None;
    }
    let id = dotted.strip_prefix("kreate.").unwrap_or(&dotted);
    Some(id.strip_prefix("ops.").unwrap_or(id).to_string())
}

/// `e` as it is written, when it is a value by itself with nothing to work
/// out: for its parameter to read as it would in a line typed by hand, its
/// unit and all.
pub(super) fn plain(e: &Expr) -> Option<String> {
    Some(match e {
        Expr::Number(_, raw) => raw.clone(),
        Expr::Text(t) => quote(t),
        Expr::Bool(true) => "True".into(),
        Expr::Bool(false) => "False".into(),
        Expr::Negate(e) => match &**e {
            Expr::Number(_, raw) => format!("-{raw}"),
            _ => return None,
        },
        _ => return None,
    })
}

/// [`plain`], for a bracket of plain ones too.
fn plain_all(e: &Expr) -> Option<String> {
    let all = |xs: &[Expr]| -> Option<String> {
        let xs: Vec<String> = xs.iter().map(plain_all).collect::<Option<_>>()?;
        Some(xs.join(", "))
    };
    match e {
        Expr::Tuple(xs) => Some(format!("({})", all(xs)?)),
        Expr::List(xs) => Some(format!("[{}]", all(xs)?)),
        e => plain(e),
    }
}

/// Whether each time through a loop with this body makes an operator line.
pub(super) fn makes_lines(body: &[Stmt], names: &HashSet<String>) -> bool {
    fn leaves(body: &[Stmt]) -> bool {
        body.iter().any(|s| match &s.what {
            What::Break | What::Continue | What::Return(_) => true,
            What::If(branches, otherwise) => {
                branches.iter().any(|(_, b)| leaves(b)) || leaves(otherwise)
            }
            _ => false,
        })
    }
    !leaves(body)
        && body.iter().any(|s| match &s.what {
            What::Do(Expr::Call(what, _)) | What::Set(_, Expr::Call(what, _)) => {
                operator_id(what, names).is_some()
            }
            _ => false,
        })
}

/// What to say of a name that has no value.
pub(super) fn unknown_name(name: &str, names: &HashSet<String>) -> String {
    let near = did_you_mean(name, names.iter().map(String::as_str));
    match near.is_empty() {
        true => format!("`{name}` has no value: a text is written in quotes, \"{name}\""),
        false => format!("`{name}` has no value{near}"),
    }
}

/// The mistakes in `body`, in the order of their lines.
pub(super) fn check(
    source: &str,
    body: &[Stmt],
    names: &HashSet<String>,
    registry: &OperatorRegistry,
    also: &[Listed],
) -> Vec<Mistake> {
    let mut checker = Checker {
        source,
        names,
        defs: HashSet::new(),
        registry,
        also,
        line: 0,
        told: Vec::new(),
    };
    checker.defs(body);
    checker.block(body);
    let mut told = checker.told;
    told.sort_by_key(|m| m.line);
    told.truncate(MOST_TOLD);
    told
}

struct Checker<'a> {
    source: &'a str,
    names: &'a HashSet<String>,
    defs: HashSet<&'a str>,
    registry: &'a OperatorRegistry,
    also: &'a [Listed],
    line: usize,
    told: Vec<Mistake>,
}

impl<'a> Checker<'a> {
    fn tell(&mut self, why: impl Into<String>) {
        let mistake = Mistake::at(self.source, self.line, why);
        // The same slip in two arguments of one line is one to tell.
        if self.told.len() < 10 * MOST_TOLD && !self.told.contains(&mistake) {
            self.told.push(mistake);
        }
    }

    /// Every def, wherever it stands: one may call another further down.
    fn defs(&mut self, body: &'a [Stmt]) {
        for s in body {
            match &s.what {
                What::Define(f) => {
                    self.defs.insert(&f.name);
                    self.defs(&f.body);
                }
                What::For(_, _, body) | What::While(_, body) => self.defs(body),
                What::If(branches, otherwise) => {
                    branches.iter().for_each(|(_, body)| self.defs(body));
                    self.defs(otherwise);
                }
                _ => {}
            }
        }
    }

    fn block(&mut self, body: &[Stmt]) {
        for s in body {
            self.line = s.line;
            match &s.what {
                What::Do(e) => self.value(e),
                What::Set(targets, e) => {
                    self.value(e);
                    targets.iter().for_each(|t| self.target(t));
                }
                What::Change(target, _, e) => {
                    self.value(e);
                    self.target(target);
                }
                What::For(target, over, body) => {
                    self.value(over);
                    self.target(target);
                    self.block(body);
                }
                What::While(test, body) => {
                    self.value(test);
                    self.block(body);
                }
                What::If(branches, otherwise) => {
                    for (test, body) in branches {
                        self.value(test);
                        self.block(body);
                    }
                    self.block(otherwise);
                }
                What::Define(f) => {
                    for (_, default) in &f.params {
                        self.values(default);
                    }
                    self.block(&f.body);
                }
                What::Return(e) => self.values(e),
                What::Global(_) | What::Break | What::Continue | What::Nothing => {}
            }
        }
    }

    fn target(&mut self, target: &Target) {
        match target {
            Target::Name(_) => {}
            Target::Parts(parts) => parts.iter().for_each(|p| self.target(p)),
            Target::At(base, index) => {
                self.value(base);
                self.value(index);
            }
        }
    }

    fn values<'e>(&mut self, es: impl IntoIterator<Item = &'e Expr>) {
        es.into_iter().for_each(|e| self.value(e));
    }

    fn value(&mut self, e: &Expr) {
        match e {
            Expr::None | Expr::Bool(_) | Expr::Number(..) | Expr::Text(_) => {}
            Expr::Name(name) => {
                if self.names.contains(name) || constant(name).is_some() {
                    return;
                }
                let why = match is_function(name) {
                    true => format!("`{name}` is called with brackets: {name}(...)"),
                    false => unknown_name(name, self.names),
                };
                self.tell(why);
            }
            Expr::Format(parts) => {
                for part in parts {
                    if let Part::Value(e, _) = part {
                        self.value(e);
                    }
                }
            }
            Expr::Tuple(xs) | Expr::List(xs) => self.values(xs),
            Expr::Dict(pairs) => {
                for (key, value) in pairs {
                    self.value(key);
                    self.value(value);
                }
            }
            Expr::Each(key, make, clauses) => {
                for Clause {
                    target,
                    over,
                    tests,
                } in clauses
                {
                    self.value(over);
                    self.target(target);
                    self.values(tests);
                }
                self.values(key.as_deref());
                self.value(make);
            }
            Expr::Negate(e) | Expr::Not(e) | Expr::Spread(e) => self.value(e),
            Expr::Binary(_, a, b) | Expr::And(a, b) | Expr::Or(a, b) | Expr::At(a, b) => {
                self.value(a);
                self.value(b);
            }
            Expr::Compare(first, rest) => {
                self.value(first);
                self.values(rest.iter().map(|(_, e)| e));
            }
            Expr::Choose(test, yes, no) => {
                self.value(test);
                self.value(yes);
                self.value(no);
            }
            Expr::Slice(base, bounds) => {
                self.value(base);
                self.values(bounds.iter().flatten().map(|b| &**b));
            }
            Expr::Member(base, name) => self.member(e, base, name),
            Expr::Call(what, args) => self.call(what, args),
        }
    }

    fn member(&mut self, whole: &Expr, base: &Expr, name: &str) {
        if let Some(id) = operator_id(whole, self.names) {
            let why = match self.registry.get(&id).is_some() || self.listed(&id).is_some() {
                true => format!("{id} is called with brackets: kreate.ops.{id}(...)"),
                false => match whole.dotted().as_deref().and_then(|d| d.split_once('.')) {
                    Some((root, _)) => unknown_name(root, self.names),
                    None => return,
                },
            };
            return self.tell(why);
        }
        match base {
            Expr::Name(module) if is_module(module) && !self.names.contains(module) => {
                if constant(name).is_none() {
                    self.tell(match is_function(name) {
                        true => format!("{module}.{name} is called with brackets"),
                        false => format!("{module} has no `{name}`"),
                    });
                }
            }
            _ => {
                self.value(base);
                if METHODS.contains(&name) {
                    self.tell(format!("`.{name}` is called with brackets: .{name}()"));
                }
            }
        }
    }

    fn call(&mut self, what: &Expr, args: &[Argument]) {
        if let Some(id) = operator_id(what, self.names) {
            return self.operator(&id, args);
        }
        self.values(args.iter().map(|a| &a.value));
        match what {
            Expr::Name(name) => {
                if !self.defs.contains(name.as_str()) && !is_function(name) {
                    let why = self.unknown_function(name);
                    self.tell(why);
                }
            }
            Expr::Member(base, name) => match &**base {
                Expr::Name(module) if is_module(module) && !self.names.contains(module) => {
                    if !is_function(name) || is_query(name) {
                        let near = did_you_mean(name, FUNCTIONS.iter().chain(RANDOM).copied());
                        self.tell(format!("{module} has no `{name}`{near}"));
                    }
                }
                _ => {
                    self.value(base);
                    if METHODS.contains(&name.as_str()) {
                        return;
                    }
                    // `object.delete()` where `object` is a name of its own.
                    let id = what.dotted().filter(|d| self.registry.get(d).is_some());
                    self.tell(match id {
                        Some(id) => format!(
                            "`{0}` is a name in this script: write kreate.ops.{id}(...)",
                            id.split('.').next().unwrap_or_default()
                        ),
                        None => {
                            let near = did_you_mean(name, METHODS.iter().copied());
                            format!("nothing has `.{name}()`{near}")
                        }
                    });
                }
            },
            _ => self.tell("only a def, a function or an operator can be called"),
        }
    }

    fn unknown_function(&self, name: &str) -> String {
        if self.names.contains(name) {
            return format!("`{name}` is a value, not a def to call");
        }
        match name {
            "map" => return "`map` is not here: [f(x) for x in list] does it".into(),
            "filter" => return "`filter` is not here: [x for x in list if test(x)] does it".into(),
            _ => {}
        }
        // An operator without what stands before it.
        let ids = self.registry.iter().map(|i| i.id);
        let whole = ids.filter(|id| id.rsplit('.').next() == Some(name));
        let whole: Vec<String> = whole.map(|id| format!("kreate.ops.{id}")).collect();
        let near = match whole.is_empty() {
            false => format!(": did you mean {}?", whole.join(", ")),
            true => {
                let own = self.defs.iter().copied();
                let queries = QUERIES.iter().map(|(q, _)| *q);
                let there = FUNCTIONS.iter().chain(RANDOM).copied();
                did_you_mean(name, own.chain(queries).chain(there))
            }
        };
        format!("no function called `{name}`{near}")
    }

    fn listed(&self, id: &str) -> Option<&'a Listed> {
        self.also.iter().find(|(name, ..)| *name == id)
    }

    fn operator(&mut self, id: &str, args: &[Argument]) {
        let (info, listed) = (self.registry.get(id), self.listed(id));
        let there = info.is_some() || listed.is_some();
        if !there {
            let also = self.also.iter().map(|(name, ..)| *name);
            self.tell(ScriptError::unknown_operator(self.registry, id, also).to_string());
        }
        let mut given: HashSet<&str> = HashSet::new();
        let mut named: Vec<(&str, Option<String>)> = Vec::new();
        for a in args {
            self.value(&a.value);
            let name = match &a.how {
                How::Name(name) => name.as_str(),
                How::Names => continue,
                How::Place | How::Places => {
                    let first = match (info, listed) {
                        (Some(info), _) => info.schema.first().map(|d| d.name),
                        (_, Some((.., params))) => params.first().map(|(name, _)| *name),
                        _ => None,
                    };
                    let first = first.unwrap_or("object");
                    self.tell(format!("{id} takes each value by its name: {first}=..."));
                    continue;
                }
            };
            if !given.insert(name) {
                self.tell(format!("`{name}` is given twice"));
            }
            // One that is None is left out.
            if !matches!(a.value, Expr::None) {
                named.push((name, plain_all(&a.value)));
            }
        }
        for e in check_call(self.registry, info, listed, &named) {
            self.tell(e.to_string());
        }
    }
}
