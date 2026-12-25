//! The functions a script has without asking the scene, and what a list, a
//! dict, a text or a vector can be asked and told.

use super::parse::Op;
use super::run::{combine, position};
use super::value::{find, first, put, Room, Value};
use std::cmp::Ordering;

type Done = Result<Value, String>;

/// Every function there is, the scene's own questions apart.
pub(super) const FUNCTIONS: &[&str] = &[
    "Vector",
    "abs",
    "acos",
    "all",
    "any",
    "asin",
    "atan",
    "atan2",
    "bool",
    "ceil",
    "chr",
    "clamp",
    "cos",
    "degrees",
    "dict",
    "dist",
    "divmod",
    "enumerate",
    "exp",
    "fabs",
    "float",
    "floor",
    "hypot",
    "int",
    "isclose",
    "len",
    "lerp",
    "list",
    "log",
    "log10",
    "log2",
    "max",
    "min",
    "ord",
    "pow",
    "print",
    "radians",
    "range",
    "reversed",
    "round",
    "set",
    "sin",
    "sorted",
    "sqrt",
    "str",
    "sum",
    "tan",
    "trunc",
    "tuple",
    "vec",
    "zip",
];

/// And those of chance, which are the runner's to answer.
pub(super) const RANDOM: &[&str] = &[
    "choice",
    "gauss",
    "normalvariate",
    "randint",
    "random",
    "sample",
    "seed",
    "shuffle",
    "uniform",
];

/// What can be asked or told with a dot: `names.append(name)`.
pub(super) const METHODS: &[&str] = &[
    "add",
    "append",
    "capitalize",
    "center",
    "clear",
    "copy",
    "count",
    "cross",
    "dot",
    "endswith",
    "extend",
    "find",
    "format",
    "get",
    "index",
    "insert",
    "isdigit",
    "items",
    "join",
    "keys",
    "lerp",
    "ljust",
    "lower",
    "lstrip",
    "normalized",
    "pop",
    "remove",
    "replace",
    "reverse",
    "rjust",
    "rstrip",
    "setdefault",
    "sort",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "title",
    "update",
    "upper",
    "values",
    "zfill",
];

/// As many numbers as `range` counts out.
const LONGEST: f64 = 100_000.0;

/// As many numbers as go into a vector: a place, a colour, a box.
const WIDEST: usize = 16;

/// The functions of one number.
fn of_one(name: &str) -> Option<fn(f64) -> f64> {
    Some(match name {
        "abs" | "fabs" => f64::abs,
        "acos" => f64::acos,
        "asin" => f64::asin,
        "atan" => f64::atan,
        "ceil" => f64::ceil,
        "cos" => f64::cos,
        "degrees" => f64::to_degrees,
        "exp" => f64::exp,
        "floor" => f64::floor,
        "log10" => f64::log10,
        "log2" => f64::log2,
        "radians" => f64::to_radians,
        "sin" => f64::sin,
        "sqrt" => f64::sqrt,
        "tan" => f64::tan,
        "trunc" => f64::trunc,
        _ => return None,
    })
}

fn finite(name: &str, x: f64) -> Done {
    match x.is_finite() {
        true => Ok(Value::Number(x)),
        false => Err(format!("{name} comes to no number")),
    }
}

/// What `value` holds, or why `name` cannot go through it.
fn things(name: &str, value: &Value, room: Room) -> Result<Vec<Value>, String> {
    room.holds(value.apart())?;
    counted(name, value)
}

/// The same, of what has been counted already.
fn counted(name: &str, value: &Value) -> Result<Vec<Value>, String> {
    value
        .items()
        .ok_or_else(|| format!("{name} takes a list, not {}", value.kind()))
}

/// `xs` as they are written, with `between` between them.
pub(super) fn joined(xs: &[Value], between: &str, room: Room) -> Result<String, String> {
    let mut out = String::new();
    for (i, x) in xs.iter().enumerate() {
        if i > 0 {
            out.push_str(between);
        }
        out.push_str(&x.display());
        room.holds_text(out.len())?;
    }
    Ok(out)
}

fn vector(xs: Vec<f64>) -> Done {
    match xs.len() <= WIDEST {
        true => Ok(Value::Vector(xs)),
        false => Err(format!(
            "a vector holds {WIDEST} numbers at most: use a list"
        )),
    }
}

pub(super) fn call(name: &str, args: Vec<Value>, named: Vec<(String, Value)>, room: Room) -> Done {
    if name == "dict" {
        let mut pairs = Vec::new();
        for arg in &args {
            merge(&mut pairs, arg, room)?;
        }
        for (key, value) in named {
            put(&mut pairs, Value::Text(key), value)?;
        }
        return Ok(Value::Dict(pairs.into()));
    }
    let known: &[&str] = match name {
        "sorted" => &["reverse"],
        "enumerate" | "sum" => &["start"],
        "min" | "max" => &["default"],
        "round" => &["ndigits"],
        "isclose" => &["abs_tol", "rel_tol"],
        "zip" => &["strict"],
        _ => &[],
    };
    if let Some((key, _)) = named.iter().find(|(k, _)| !known.contains(&k.as_str())) {
        return Err(match key.as_str() {
            "key" => format!("{name} has no `key`: put what it goes by first, in (key, thing)"),
            _ => format!("{name} has no `{key}`"),
        });
    }
    let option = |key: &str| named.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let number = |i: usize| -> Result<f64, String> {
        let arg = args.get(i).ok_or_else(|| format!("{name} wants more"))?;
        arg.number()
            .ok_or_else(|| format!("{name} takes a number, not {}", arg.kind()))
    };
    let wants = |counts: &[usize]| -> Result<(), String> {
        if counts.contains(&args.len()) {
            return Ok(());
        }
        let counts: Vec<String> = counts.iter().map(usize::to_string).collect();
        Err(format!(
            "{name} takes {}, not {}",
            counts.join(" or "),
            args.len()
        ))
    };
    if let Some(f) = of_one(name) {
        wants(&[1])?;
        return finite(name, f(number(0)?));
    }
    match name {
        "atan2" => {
            wants(&[2])?;
            finite(name, number(0)?.atan2(number(1)?))
        }
        "log" => {
            wants(&[1, 2])?;
            let base = if args.len() == 2 {
                number(1)?.ln()
            } else {
                1.0
            };
            finite(name, number(0)?.ln() / base)
        }
        "pow" => {
            wants(&[2])?;
            combine(Op::Pow, args[0].clone(), args[1].clone(), room)
        }
        "divmod" => {
            wants(&[2])?;
            Ok(Value::Tuple(vec![
                combine(Op::Whole, args[0].clone(), args[1].clone(), room)?,
                combine(Op::Rem, args[0].clone(), args[1].clone(), room)?,
            ]))
        }
        "clamp" => {
            wants(&[3])?;
            finite(name, number(0)?.max(number(1)?).min(number(2)?))
        }
        "lerp" => {
            wants(&[3])?;
            blend(&args[0], &args[1], number(2)?, room)
        }
        "hypot" => {
            let xs = (0..args.len()).map(number).collect::<Result<Vec<_>, _>>()?;
            finite(name, xs.iter().map(|x| x * x).sum::<f64>().sqrt())
        }
        "dist" => {
            wants(&[2])?;
            match (args[0].numbers(), args[1].numbers()) {
                (Some(a), Some(b)) if a.len() == b.len() => {
                    let apart = a.iter().zip(&b).map(|(a, b)| (a - b).powi(2));
                    finite(name, apart.sum::<f64>().sqrt())
                }
                _ => Err("dist takes two points of as many numbers".into()),
            }
        }
        "isclose" => {
            wants(&[2])?;
            let (a, b) = (number(0)?, number(1)?);
            let within = |key, other| option(key).and_then(Value::number).unwrap_or(other);
            let near = within("rel_tol", 1e-9) * a.abs().max(b.abs());
            Ok(Value::Bool(
                (a - b).abs() <= near.max(within("abs_tol", 0.0)),
            ))
        }
        "round" => {
            wants(&[1, 2])?;
            let digits = args.get(1).or(option("ndigits")).and_then(Value::number);
            let (x, digits) = (number(0)?, digits.unwrap_or(0.0).clamp(-30.0, 30.0) as i32);
            finite(
                name,
                match digits {
                    // To the even one from the middle, as Python has it, and by
                    // the number's own digits.
                    0.. => format!("{x:.*}", digits as usize).parse().unwrap_or(x),
                    _ => {
                        let by = 10f64.powi(-digits);
                        (x / by).round_ties_even() * by
                    }
                },
            )
        }
        "int" | "float" => {
            wants(&[1])?;
            let x = match args[0].text() {
                Some(t) => t.trim().parse().ok().filter(|x: &f64| !x.is_nan()),
                None => args[0].number(),
            };
            let x = x.ok_or_else(|| {
                format!(
                    "{} is not a number",
                    Value::Tuple(vec![args[0].clone()]).display()
                )
            })?;
            // A uid stays the whole number it is.
            Ok(match (&args[0], name) {
                (uid @ Value::Uid(_), _) => uid.clone(),
                (_, "int") => Value::Number(x.trunc()),
                _ => Value::Number(x),
            })
        }
        "str" => Ok(Value::Text(
            args.first().map(Value::display).unwrap_or_default(),
        )),
        "bool" => Ok(Value::Bool(args.first().is_some_and(Value::truthy))),
        "chr" => {
            wants(&[1])?;
            char::from_u32(number(0)? as u32)
                .map(|c| Value::Text(c.to_string()))
                .ok_or_else(|| "chr takes a letter's number".into())
        }
        "ord" => match args.first().and_then(Value::text).map(|t| t.chars()) {
            Some(mut letters) => letters
                .next()
                .map(|c| Value::Number(f64::from(u32::from(c))))
                .ok_or_else(|| "ord takes one letter".into()),
            None => Err("ord takes one letter".into()),
        },
        "len" => {
            wants(&[1])?;
            let count = args[0].count();
            count
                .map(|n| Value::Number(n as f64))
                .ok_or_else(|| format!("{} has no length", args[0].kind()))
        }
        "range" => {
            wants(&[1, 2, 3])?;
            let xs = (0..args.len()).map(number).collect::<Result<Vec<_>, _>>()?;
            let (from, to, step) = match xs.as_slice() {
                [to] => (0.0, *to, 1.0),
                [from, to] => (*from, *to, 1.0),
                [from, to, step, ..] => (*from, *to, *step),
                [] => return Err("range takes where to stop".into()),
            };
            if step == 0.0 {
                return Err("range cannot go by zero".into());
            }
            // A hair less than whole: 0 to 1 by 0.1 is ten steps, whatever is
            // lost in dividing.
            let count = ((to - from) / step - 1e-9).ceil().max(0.0);
            if count.is_nan() || count > LONGEST {
                return Err(format!("range of {count} is more than {LONGEST}"));
            }
            let counted = (0..count as usize).map(|i| Value::Number(from + step * i as f64));
            Ok(Value::list(counted.collect()))
        }
        "vec" | "Vector" => match args.as_slice() {
            [one] => match one.numbers() {
                Some(xs) => vector(xs),
                None => Err(format!("a vector is made of numbers, not {}", one.kind())),
            },
            _ => vector((0..args.len()).map(number).collect::<Result<_, _>>()?),
        },
        "min" | "max" => {
            let held = match args.as_slice() {
                [one] => Some(things(name, one, room)?),
                _ => None,
            };
            let wanted = match name {
                "min" => Ordering::Less,
                _ => Ordering::Greater,
            };
            let mut best: Option<&Value> = None;
            for (i, x) in held.as_ref().unwrap_or(&args).iter().enumerate() {
                room.has_time(i)?;
                best = Some(match best {
                    None => x,
                    Some(b) => match x.order(b) {
                        None => {
                            let kinds = (x.kind(), b.kind());
                            return Err(format!("{} and {} cannot be compared", kinds.0, kinds.1));
                        }
                        Some(o) if o == wanted => x,
                        Some(_) => b,
                    },
                });
            }
            best.or(option("default"))
                .cloned()
                .ok_or_else(|| format!("{name} of nothing"))
        }
        "sum" => {
            wants(&[1, 2])?;
            let mut xs = things(name, &args[0], room)?.into_iter();
            // From its first, so that vectors add up too.
            let start = args.get(1).or(option("start")).cloned();
            let start = start.or_else(|| xs.next()).unwrap_or(Value::Number(0.0));
            // A list may hold a long one many times over, and lists and texts
            // are as long together as one after another.
            let mut long = start.made();
            xs.try_fold(start, |all, x| {
                long = long.saturating_add(x.made());
                room.holds(long)?;
                combine(Op::Add, all, x, room)
            })
        }
        "any" | "all" => {
            wants(&[1])?;
            let xs = things(name, &args[0], room)?;
            Ok(Value::Bool(match name {
                "any" => xs.iter().any(Value::truthy),
                _ => xs.iter().all(Value::truthy),
            }))
        }
        "list" | "tuple" | "set" | "reversed" | "sorted" => {
            wants(&[0, 1])?;
            let mut xs = match args.first() {
                Some(one) => things(name, one, room)?,
                None => Vec::new(),
            };
            match name {
                "tuple" => return Ok(Value::Tuple(xs)),
                "reversed" => xs.reverse(),
                "sorted" => xs = Value::sorted(xs, option("reverse").is_some_and(Value::truthy))?,
                // Each of them once, in the order they came.
                "set" => {
                    let mut once: Vec<Value> = Vec::new();
                    for (i, x) in xs.into_iter().enumerate() {
                        room.has_time(i)?;
                        if first(&once, &x, room)?.is_none() {
                            once.push(x);
                        }
                    }
                    xs = once;
                }
                _ => {}
            }
            Ok(Value::list(xs))
        }
        "enumerate" => {
            wants(&[1, 2])?;
            let from = args.get(1).or(option("start")).and_then(Value::number);
            let from = from.unwrap_or(0.0);
            let xs = things(name, &args[0], room)?.into_iter().enumerate();
            Ok(Value::list(
                xs.map(|(i, x)| Value::Tuple(vec![Value::Number(from + i as f64), x]))
                    .collect(),
            ))
        }
        "zip" => {
            // All of them together: they may be one list, many times over.
            let all = args.iter().map(Value::apart);
            room.holds(all.fold(0, usize::saturating_add))?;
            let rows: Vec<Vec<Value>> = args
                .iter()
                .map(|a| counted(name, a))
                .collect::<Result<_, _>>()?;
            let count = rows.iter().map(Vec::len).min().unwrap_or(0);
            Ok(Value::list(
                (0..count)
                    .map(|i| Value::Tuple(rows.iter().map(|r| r[i].clone()).collect()))
                    .collect(),
            ))
        }
        _ => Err(format!("no function called `{name}`")),
    }
}

/// `t` of the way from one number or vector to another.
fn blend(a: &Value, b: &Value, t: f64, room: Room) -> Done {
    let part = |v: &Value, by: f64| combine(Op::Mul, v.clone(), Value::Number(by), room);
    combine(Op::Add, part(a, 1.0 - t)?, part(b, t)?, room)
}

/// Adds to a dict's keys and values those of another dict, or of a list of
/// pairs.
fn merge(pairs: &mut Vec<Value>, from: &Value, room: Room) -> Result<(), String> {
    let mut more = Vec::new();
    match from {
        Value::Dict(held) => {
            room.holds(held.made())?;
            more.extend(held.get().iter().cloned());
        }
        _ => {
            for pair in things("dict", from, room)? {
                match pair.count() {
                    Some(2) => more.extend(pair.items().unwrap_or_default()),
                    _ => return Err("a dict is made of (key, value) pairs".into()),
                }
            }
        }
    }
    let (mut more, mut i) = (more.into_iter(), 0);
    while let (Some(key), Some(value)) = (more.next(), more.next()) {
        room.has_time(i)?;
        put(pairs, key, value)?;
        i += 1;
    }
    Ok(())
}

/// `on.name(args)`.
pub(super) fn method(
    on: &Value,
    name: &str,
    mut args: Vec<Value>,
    named: &[(String, Value)],
    room: Room,
) -> Done {
    let missing = || {
        Err(match METHODS.contains(&name) {
            true => format!("{} has no `.{name}()` like that", on.kind()),
            false => format!("{} has no `.{name}()`", on.kind()),
        })
    };
    if let Some((key, _)) = named.first() {
        let fits = matches!((name, key.as_str()), ("sort", "reverse") | ("format", _));
        if !fits {
            return Err(format!("`.{name}()` has no `{key}`"));
        }
    }
    match on {
        Value::List(xs) => match (name, args.len()) {
            ("append", 1) => xs.change().append(&mut args),
            ("add", 1) => {
                let held = first(&xs.get(), &args[0], room)?;
                if held.is_none() {
                    xs.change().append(&mut args);
                }
            }
            ("extend" | "update", 1) => {
                let more = counted(name, &args[0])?;
                xs.change().extend(more);
            }
            ("insert", 2) => {
                let at = args[0].number().ok_or("insert takes a place and a thing")?;
                let mut xs = xs.change();
                let at = if at < 0.0 { at + xs.len() as f64 } else { at };
                let at = at.clamp(0.0, xs.len() as f64) as usize;
                xs.insert(at, args.remove(1));
            }
            ("pop", 0 | 1) => {
                let mut xs = xs.change();
                if xs.is_empty() {
                    return Err("the list has nothing left in it".into());
                }
                let last = Value::Number(-1.0);
                let at = position(args.first().unwrap_or(&last), xs.len())?;
                return Ok(xs.remove(at));
            }
            ("remove", 1) => {
                let at = first(&xs.get(), &args[0], room)?;
                let at = at.ok_or_else(|| format!("{} is not in the list", args[0].display()))?;
                drop(xs.change().remove(at));
            }
            ("clear", 0) => drop(std::mem::take(&mut *xs.change())),
            ("reverse", 0) => xs.change().reverse(),
            ("sort", 0) => {
                let backwards = named.first().is_some_and(|(_, v)| v.truthy());
                // Out of it meanwhile: what is in it may hold it.
                let things = std::mem::take(&mut *xs.change());
                let sorted = Value::sorted(things, backwards)?;
                *xs.change() = sorted;
            }
            ("copy", 0) => return Ok(Value::list(xs.get().clone())),
            ("index" | "count", 1) => return among(&xs.get(), name, &args[0], room),
            _ => return missing(),
        },
        Value::Dict(xs) => match (name, args.len()) {
            ("keys", 0) => return Ok(Value::list(on.items().unwrap_or_default())),
            ("values", 0) => {
                let xs = xs.get();
                return Ok(Value::list(xs.iter().skip(1).step_by(2).cloned().collect()));
            }
            ("items", 0) => {
                let xs = xs.get();
                let pairs = xs.chunks(2).map(|p| Value::Tuple(p.to_vec()));
                return Ok(Value::list(pairs.collect()));
            }
            ("get", 1 | 2) => {
                let xs = xs.get();
                let held = find(&xs, &args[0]).map(|at| xs[at].clone());
                return Ok(held.unwrap_or(args.get(1).cloned().unwrap_or(Value::None)));
            }
            ("setdefault", 2) => {
                let held = find(&xs.get(), &args[0]);
                if let Some(at) = held {
                    return Ok(xs.get()[at].clone());
                }
                args[0].is_key()?;
                let value = args[1].clone();
                xs.change().append(&mut args);
                return Ok(value);
            }
            ("pop", 1 | 2) => {
                let held = find(&xs.get(), &args[0]);
                let Some(at) = held else {
                    return match args.len() {
                        2 => Ok(args.remove(1)),
                        _ => Err(format!("nothing is under {}", args[0].display())),
                    };
                };
                let mut xs = xs.change();
                xs.remove(at - 1);
                return Ok(xs.remove(at - 1));
            }
            ("update", 1) => {
                // Out of it meanwhile, too: given itself, it stays as it is.
                let mut pairs = std::mem::take(&mut *xs.change());
                merge(&mut pairs, &args[0], room)?;
                *xs.change() = pairs;
            }
            ("clear", 0) => drop(std::mem::take(&mut *xs.change())),
            ("copy", 0) => return Ok(Value::Dict(xs.get().clone().into())),
            _ => return missing(),
        },
        Value::Tuple(xs) => match (name, args.len()) {
            ("index" | "count", 1) => return among(xs, name, &args[0], room),
            _ => return missing(),
        },
        Value::Vector(xs) => {
            let other = args.first().and_then(Value::numbers);
            let other = other.filter(|o| o.len() == xs.len());
            return match (name, args.len(), other) {
                ("copy", 0, _) => Ok(on.clone()),
                ("normalized", 0, _) => {
                    let long = xs.iter().map(|x| x * x).sum::<f64>().sqrt();
                    match long > 0.0 {
                        true => Ok(Value::Vector(xs.iter().map(|x| x / long).collect())),
                        false => Ok(on.clone()),
                    }
                }
                ("dot", 1, Some(o)) => {
                    Ok(Value::Number(xs.iter().zip(&o).map(|(a, b)| a * b).sum()))
                }
                ("cross", 1, Some(o)) if o.len() == 3 => Ok(Value::Vector(vec![
                    xs[1] * o[2] - xs[2] * o[1],
                    xs[2] * o[0] - xs[0] * o[2],
                    xs[0] * o[1] - xs[1] * o[0],
                ])),
                ("lerp", 2, Some(_)) => {
                    let t = args[1].number().ok_or("lerp takes how far, from 0 to 1")?;
                    blend(on, &args[0], t, room)
                }
                _ => missing(),
            };
        }
        Value::Text(t) => return of_text(t, name, &args, named, room).unwrap_or_else(missing),
        _ => return missing(),
    }
    Ok(Value::None)
}

/// Where in `xs` the first `wanted` is, or how many of it there are.
fn among(xs: &[Value], name: &str, wanted: &Value, room: Room) -> Done {
    if name == "count" {
        let mut count = 0;
        for (i, x) in xs.iter().enumerate() {
            room.has_time(i)?;
            count += usize::from(x.same(wanted));
        }
        return Ok(Value::Number(count as f64));
    }
    first(xs, wanted, room)?
        .map(|i| Value::Number(i as f64))
        .ok_or_else(|| format!("{} is not in it", wanted.display()))
}

/// What a text can be asked. `None` for what it cannot.
fn of_text(
    t: &str,
    name: &str,
    args: &[Value],
    named: &[(String, Value)],
    room: Room,
) -> Option<Done> {
    let text = |s: String| Some(Ok(Value::Text(s)));
    let arg = |i: usize| args.get(i).and_then(Value::text);
    let of = |letters: Option<&str>, c: char| match letters {
        Some(letters) => letters.contains(c),
        None => c.is_whitespace(),
    };
    match (name, args.len()) {
        ("upper", 0) => text(t.to_uppercase()),
        ("lower", 0) => text(t.to_lowercase()),
        ("strip", _) => text(t.trim_matches(|c| of(arg(0), c)).to_string()),
        ("lstrip", _) => text(t.trim_start_matches(|c| of(arg(0), c)).to_string()),
        ("rstrip", _) => text(t.trim_end_matches(|c| of(arg(0), c)).to_string()),
        ("capitalize", 0) => {
            let mut letters = t.chars();
            let first = letters.next().map(|c| c.to_uppercase().to_string());
            text(first.unwrap_or_default() + &letters.as_str().to_lowercase())
        }
        ("title", 0) => {
            let mut inside = false;
            let mut out = String::new();
            for c in t.chars() {
                match inside {
                    true => out.extend(c.to_lowercase()),
                    false => out.extend(c.to_uppercase()),
                }
                inside = c.is_alphabetic();
            }
            text(out)
        }
        ("replace", 2) if arg(0) != Some("") => {
            let (old, new) = (arg(0)?, arg(1)?);
            let by = new.len().saturating_sub(old.len());
            let longer = t.matches(old).count().saturating_mul(by);
            let fits = room.holds_text(t.len().saturating_add(longer));
            Some(fits.map(|()| Value::Text(t.replace(old, new))))
        }
        ("startswith", 1) => Some(Ok(Value::Bool(t.starts_with(arg(0)?)))),
        ("endswith", 1) => Some(Ok(Value::Bool(t.ends_with(arg(0)?)))),
        ("isdigit", 0) => {
            let all = !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
            Some(Ok(Value::Bool(all)))
        }
        ("count", 1) if arg(0) != Some("") => {
            Some(Ok(Value::Number(t.matches(arg(0)?).count() as f64)))
        }
        ("find" | "index", 1) => {
            let at = t.find(arg(0)?).map(|i| t[..i].chars().count() as f64);
            Some(match (at, name) {
                (Some(at), _) => Ok(Value::Number(at)),
                (None, "find") => Ok(Value::Number(-1.0)),
                _ => Err(format!("{} is not in it", args[0].display())),
            })
        }
        ("splitlines", 0) => Some(parted(t, t.lines(), room)),
        ("split", 0) => Some(parted(t, t.split_whitespace(), room)),
        ("split", 1) if arg(0) != Some("") => Some(parted(t, t.split(arg(0)?), room)),
        // Parted so many times at most.
        ("split", 2) if arg(0) != Some("") => {
            let most = args[1].number().filter(|n| *n >= 0.0);
            let most = most.map_or(usize::MAX, |n| (n as usize).saturating_add(1));
            Some(parted(t, t.splitn(most, arg(0)?), room))
        }
        ("join", 1) => {
            args[0].count()?;
            let parts = things(name, &args[0], room);
            let all = parts.and_then(|parts| joined(&parts, t, room));
            Some(all.map(Value::Text))
        }
        ("zfill" | "rjust" | "ljust" | "center", 1 | 2) => {
            let width = args[0].number()?.clamp(0.0, 1000.0) as usize;
            let side = match name {
                "ljust" => '<',
                "center" => '^',
                _ => '>',
            };
            let fill = match name {
                "zfill" => "0",
                _ => arg(1).unwrap_or(" "),
            };
            // `-5` with zeros before it is `-05`.
            let (sign, digits) = match t.strip_prefix('-') {
                Some(digits) if name == "zfill" => ("-", digits),
                _ => ("", t),
            };
            let width = width.saturating_sub(sign.len());
            let filled = Value::from(digits).formatted(&format!("{fill}{side}{width}"));
            Some(filled.map(|f| Value::Text(format!("{sign}{f}"))))
        }
        ("format", _) => Some(format(t, args, named, room).map(Value::Text)),
        _ => None,
    }
}

/// The parts of `t` as a list. Counted first: each is a text of its own, and
/// those of a long one take far more than it did.
fn parted<'t>(t: &str, parts: impl Iterator<Item = &'t str> + Clone, room: Room) -> Done {
    let count = parts.clone().count();
    room.holds(count.saturating_add(t.len() / 8))?;
    Ok(Value::list(parts.map(Value::from).collect()))
}

/// `"Leg_{:02d}".format(i)`: each `{}`, `{0}` or `{name}` with its value in
/// its place.
fn format(
    t: &str,
    args: &[Value],
    named: &[(String, Value)],
    room: Room,
) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = t;
    let mut next = 0;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let brace = &rest[at..=at];
        rest = &rest[at + 1..];
        // Two of them are one to write.
        if let Some(after) = rest.strip_prefix(brace) {
            out.push_str(brace);
            rest = after;
            continue;
        }
        let end = rest.find('}').filter(|_| brace == "{");
        let end = end.ok_or("a brace in the text has no other: two of them write one")?;
        let (which, spec) = rest[..end].split_once(':').unwrap_or((&rest[..end], ""));
        rest = &rest[end + 1..];
        let value = match which.parse::<usize>() {
            Ok(i) => args.get(i),
            Err(_) if which.is_empty() => {
                next += 1;
                args.get(next - 1)
            }
            Err(_) => named.iter().find(|(k, _)| k == which).map(|(_, v)| v),
        };
        let value = value.ok_or_else(|| format!("nothing is given for `{{{which}}}`"))?;
        out.push_str(&value.formatted(spec)?);
        room.holds_text(out.len())?;
    }
    out.push_str(rest);
    Ok(out)
}

/// `"Leg_%02d" % i`, the older way to say the same.
pub(super) fn percent(t: &str, with: Value, room: Room) -> Result<String, String> {
    let mut values = match with {
        Value::Tuple(xs) => xs,
        one => vec![one],
    }
    .into_iter();
    let mut out = String::new();
    let mut rest = t;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('%') {
            out.push('%');
            rest = after;
            continue;
        }
        let end = rest
            .find(|c: char| c.is_ascii_alphabetic())
            .ok_or("a `%` in the text says nothing of how: `%%` writes one")?;
        let spec = &rest[..=end];
        rest = &rest[end + 1..];
        let value = values
            .next()
            .ok_or("fewer values after the `%` than in the text")?;
        // What is cut off, here, and refused by a format string.
        let value = match (spec.ends_with(['d', 'i']), value.number()) {
            (true, Some(x)) => Value::Number(x.trunc()),
            _ => value,
        };
        out.push_str(&value.formatted(spec)?);
        room.holds_text(out.len())?;
    }
    out.push_str(rest);
    match values.next() {
        Some(_) => Err("more values after the `%` than in the text".into()),
        None => Ok(out),
    }
}
