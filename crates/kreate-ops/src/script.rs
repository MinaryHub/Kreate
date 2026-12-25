//! Reading a script line back into an operator call, and running a script.
//!
//! The history already writes itself as a script: every entry renders as
//! `kreate.ops.mesh.translate(translation=(1.4, 0.0, 0.0))`, and the status bar
//! shows the last one. Until this existed nothing could *read* that line, so
//! the script was a record and not a language. This is the inverse of
//! `PropertyMap::to_script_call`, and it is held to being one: a test renders
//! every operator's parameters and parses them back.
//!
//! **The schema is the grammar's type system.** A parsed name has to become the
//! `&'static str` a `PropertyMap` keys on, and a parsed number has to become an
//! enum index, an integer or a float — none of which the text says. Both come
//! from the operator's own `PropertyDesc`s, which is also what makes a typo in
//! a parameter name an error naming the parameter rather than a call that runs
//! with a default the user did not ask for.

mod apart;

pub(crate) use apart::check_call;
pub use apart::{fits, object_called, objects_called, take_apart, Apart};

use crate::history::History;
use crate::operator::{Context, OpError, OpResult, OperatorInfo, OperatorRegistry};
use kreate_reflect::{PropertyDesc, PropertyKind, PropertyMap, PropertyValue};
use kreate_scene::Document;

/// A parsed operator call: the id, as the registry spells it, and its
/// parameters, typed against the operator's schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub op_id: &'static str,
    pub params: PropertyMap,
}

/// Why a line could not be read or run.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScriptError {
    #[error("expected `kreate.ops.<operator>(...)`: {0}")]
    Syntax(String),
    #[error("no operator called `{id}`{near}")]
    UnknownOperator { id: String, near: String },
    #[error("`{op}` has no parameter `{name}`{near}")]
    UnknownParameter {
        op: String,
        name: String,
        near: String,
    },
    #[error("`{name}` wants {wanted}, not `{got}`")]
    WrongType {
        name: String,
        wanted: String,
        got: String,
    },
    #[error("{0}")]
    Operator(String),
}

impl ScriptError {
    /// There is no operator `id`: with the near ones, among them those of
    /// `also`, which whoever runs the line answers itself.
    pub(crate) fn unknown_operator<'a>(
        registry: &'a OperatorRegistry,
        id: &str,
        also: impl Iterator<Item = &'a str>,
    ) -> Self {
        ScriptError::UnknownOperator {
            id: id.to_string(),
            near: did_you_mean(id, registry.iter().map(|i| i.id).chain(also))
                + "; list_operators(search=\"...\") finds one by what it does",
        }
    }

    fn unknown_parameter<'a>(
        op: &str,
        name: &str,
        takes: impl Iterator<Item = &'a str> + Clone,
    ) -> Self {
        let near = did_you_mean(name, takes.clone());
        let takes: Vec<&str> = takes.collect();
        ScriptError::UnknownParameter {
            op: op.to_string(),
            name: name.to_string(),
            near: match takes.is_empty() {
                true => "; it takes none".to_string(),
                false => format!("{near}; it takes {}", takes.join(", ")),
            },
        }
    }
}

impl From<OpError> for ScriptError {
    fn from(e: OpError) -> Self {
        ScriptError::Operator(e.to_string())
    }
}

/// The prefix a rendered line carries. Optional on the way in, so a user can
/// type `mesh.extrude_region(offset=1.0)` and be understood.
const PREFIX: &str = "kreate.ops.";

/// Reads one line.
pub fn parse_call(registry: &OperatorRegistry, line: &str) -> Result<Call, ScriptError> {
    let line = crate::program::without_comment(line).trim();
    let body = line.strip_prefix(PREFIX).unwrap_or(line);
    let open = body
        .find('(')
        .ok_or_else(|| ScriptError::Syntax("missing `(`".into()))?;
    if !body.ends_with(')') {
        return Err(ScriptError::Syntax("missing `)` at the end".into()));
    }
    let id = body[..open].trim();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
    {
        return Err(ScriptError::Syntax(format!("`{id}` is not an operator id")));
    }
    let info = registry
        .get(id)
        .ok_or_else(|| ScriptError::unknown_operator(registry, id, std::iter::empty()))?;
    let args = &body[open + 1..body.len() - 1];

    let mut params = PropertyMap::new();
    for arg in split_args(args)? {
        let (name, raw) = arg
            .split_once('=')
            .ok_or_else(|| ScriptError::Syntax(format!("`{arg}` is not `name=value`")))?;
        let desc = parameter(info, name.trim())?;
        params.set(desc.name, read_value(desc, desc.name, raw.trim())?);
    }
    Ok(Call {
        op_id: info.id,
        params,
    })
}

fn parameter<'a>(info: &'a OperatorInfo, name: &str) -> Result<&'a PropertyDesc, ScriptError> {
    info.schema.iter().find(|d| d.name == name).ok_or_else(|| {
        let takes = info.schema.iter().filter(|d| !d.hidden).map(|d| d.name);
        ScriptError::unknown_parameter(info.id, name, takes)
    })
}

/// What `raw` is for the parameter it is given to, by the `name` the line has
/// for it.
fn read_value(desc: &PropertyDesc, name: &str, raw: &str) -> Result<PropertyValue, ScriptError> {
    let value = parse_value(raw)
        .and_then(|value| with_units(value, desc.unit, name))
        .and_then(|value| coerce(value, &desc.kind, name));
    value.map_err(|e| match e {
        // As it was written, and no more of it than says which it is.
        ScriptError::WrongType { name, wanted, .. } => {
            let mut got: String = raw.chars().take(60).collect();
            if got.len() < raw.len() {
                got.push('…');
            }
            ScriptError::WrongType { name, wanted, got }
        }
        e => e,
    })
}

/// The candidates nearest `wanted` — by edit distance on the whole name and
/// on its last part, so `mesh.extrude` finds `mesh.extrude_region` and
/// `object.fillet` finds `feature.round` only when nothing closer does —
/// said as ": did you mean a, b?", or nothing when none is near.
pub fn did_you_mean<'a>(wanted: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    fn distance(a: &str, b: &str) -> usize {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.chars().enumerate() {
            let mut prev = row[0];
            row[0] = i + 1;
            for (j, cb) in b.iter().enumerate() {
                let here = row[j + 1];
                row[j + 1] = (prev + usize::from(ca != *cb))
                    .min(row[j] + 1)
                    .min(here + 1);
                prev = here;
            }
        }
        row[b.len()]
    }
    // A letter left out is the commonest slip: `sqt` is sqrt before it is set.
    fn left_out(short: &str, long: &str) -> bool {
        let mut long = long.chars();
        short.chars().all(|c| long.any(|l| l == c))
    }
    // The same words in another order: `object.add_modifier`, as another
    // program has it, for `object.modifier_add`.
    fn words(s: &str) -> Vec<&str> {
        let mut words: Vec<&str> = s.split(['.', '_']).collect();
        words.sort_unstable();
        words
    }
    let last = |s: &str| s.rsplit('.').next().unwrap_or(s).to_string();
    let w = wanted.to_lowercase();
    let far = (w.len() / 3).max(2);
    let mut scored: Vec<(usize, usize, &str)> = candidates
        .map(|c| {
            let lc = c.to_lowercase();
            let whole = distance(&w, &lc);
            let (wanted, there) = (last(&w), last(&lc));
            let tail = distance(&wanted, &there);
            // Part of a longer name says which was meant; a short name in a
            // long wrong one — "add" in "add_primitve" — says little.
            let part = if there.contains(&wanted) && wanted.len() > 2 {
                1
            } else if wanted.contains(&there) {
                1 + tail / 2
            } else {
                usize::MAX
            };
            let least = whole.min(tail + 2).min(part);
            let score = match words(&w) == words(&lc) {
                true => 0,
                false => (2 * least).saturating_sub(left_out(&wanted, &there).into()),
            };
            (score, whole, c)
        })
        .filter(|(score, ..)| score.div_ceil(2) <= far)
        .collect();
    scored.sort();
    // Beside one that is nearly it, those that are far off only distract.
    let nearest = scored.first().map_or(0, |(score, ..)| *score);
    let near = scored.iter().filter(|(score, ..)| *score <= nearest + 2);
    let near: Vec<&str> = near.take(3).map(|(.., c)| *c).collect();
    if near.is_empty() {
        String::new()
    } else {
        format!(": did you mean {}?", near.join(", "))
    }
}

/// The comma-separated arguments, respecting parentheses, brackets and quotes.
fn split_args(args: &str) -> Result<Vec<&str>, ScriptError> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    // The quote the text being read ends with.
    let mut in_string = None;
    let mut escaped = false;
    let mut start = 0;
    for (i, c) in args.char_indices() {
        if in_string.is_some() {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if in_string == Some(c) {
                in_string = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_string = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&args[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if in_string.is_some() {
        return Err(ScriptError::Syntax("unterminated string".into()));
    }
    if depth != 0 {
        return Err(ScriptError::Syntax("unbalanced brackets".into()));
    }
    let last = &args[start..];
    if !last.trim().is_empty() {
        out.push(last);
    }
    Ok(out
        .into_iter()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .collect())
}

/// A value as the text has it, before the schema says what it is for.
#[derive(Clone, Debug, PartialEq)]
enum Raw {
    Bool(bool),
    Int(i64),
    Float(f64),
    Tuple(Vec<f64>),
    List(Vec<i64>),
    /// A bracketed list with a number that is not a whole one in it.
    FloatList(Vec<f64>),
    Text(String),
    /// A number with a unit, or a tuple with one in it — `20mm`, `90deg`,
    /// `(10mm, 0, 2cm)` — read once the parameter's unit is known.
    Measured(Vec<String>),
    /// A bracketed list with a unit in it: `[10mm, 0, 2cm]`.
    MeasuredList(Vec<String>),
}

/// A unit written after a number: what it is a measure of.
fn has_unit(text: &str) -> bool {
    let t = text.trim().trim_matches('"').trim();
    let body = t.trim_end_matches(|c: char| c.is_alphabetic() || c == '°' || c == 'µ');
    body.len() < t.len() && !body.is_empty() && body.trim().parse::<f64>().is_ok()
}

/// A number with a unit turned into the parameter's own — metres, radians —
/// by the same calculator the number fields use. A unit the parameter cannot
/// take (`90deg` for a length, `20mm` for a count) is an error, not a guess.
fn with_units(raw: Raw, unit: kreate_reflect::Unit, name: &str) -> Result<Raw, ScriptError> {
    use kreate_reflect::expr::{eval_in, Unit as Field};
    let fields: &[Field] = match unit {
        kreate_reflect::Unit::Length => &[Field::Length],
        kreate_reflect::Unit::Angle => &[Field::Angle],
        kreate_reflect::Unit::Measure => &[Field::Length, Field::Angle],
        _ => &[],
    };
    let one = |text: &str| -> Result<f64, ScriptError> {
        let text = text.trim().trim_matches('"').trim();
        if let Ok(v) = text.parse::<f64>() {
            // A bare number keeps the script's meaning: metres, radians.
            return Ok(v);
        }
        let read = |field| eval_in(text, field, kreate_reflect::LengthUnit::Metres).ok();
        fields.iter().find_map(|f| read(*f)).ok_or_else(|| {
            let wanted = match fields {
                [Field::Angle] => "an angle: radians, or a number with deg or rad",
                [Field::Length] => "a length: metres, or a number with mm, cm, m, in or ft",
                [] => "a plain number: this parameter has no unit",
                _ => "a length or an angle: metres, radians, or a number with its unit",
            };
            wrong(name, wanted)
        })
    };
    Ok(match raw {
        Raw::Measured(parts) if parts.len() == 1 => Raw::Float(one(&parts[0])?),
        Raw::Measured(parts) => Raw::Tuple(parts.iter().map(|p| one(p)).collect::<Result<_, _>>()?),
        Raw::MeasuredList(parts) => {
            Raw::FloatList(parts.iter().map(|p| one(p)).collect::<Result<_, _>>()?)
        }
        Raw::Text(t) if !fields.is_empty() && has_unit(&t) => Raw::Float(one(&t)?),
        other => other,
    })
}

/// The inside of `raw`, when it is all in one pair of brackets.
fn in_brackets(raw: &str) -> Option<&str> {
    let inside = |open, close| raw.strip_prefix(open)?.strip_suffix(close);
    inside('(', ')').or(inside('[', ']'))
}

/// The numbers of a bracket in a row, those of the brackets in it among them:
/// `[(0, 0), (1, 0)]` is the same four as `[0, 0, 1, 0]`, and how points are
/// written by anybody who writes them.
fn in_a_row<'a>(inner: &'a str, level: usize, out: &mut Vec<&'a str>) -> Result<(), ScriptError> {
    if level > 8 {
        return Err(ScriptError::Syntax(
            "brackets too deep in one another".into(),
        ));
    }
    for item in split_args(inner)? {
        match in_brackets(item) {
            Some(inner) => in_a_row(inner, level + 1, out)?,
            None => out.push(item),
        }
    }
    Ok(())
}

fn parse_value(raw: &str) -> Result<Raw, ScriptError> {
    match raw {
        "True" | "true" => return Ok(Raw::Bool(true)),
        "False" | "false" => return Ok(Raw::Bool(false)),
        _ => {}
    }
    if let Some(inner) = in_brackets(raw) {
        let list = raw.starts_with('[');
        let mut items = Vec::new();
        in_a_row(inner, 0, &mut items)?;
        if items.iter().any(|p| has_unit(p)) {
            let items = items.iter().map(|p| p.to_string()).collect();
            return Ok(match list {
                true => Raw::MeasuredList(items),
                false => Raw::Measured(items),
            });
        }
        if list {
            let whole: Option<Vec<i64>> = items.iter().map(|p| p.parse().ok()).collect();
            if let Some(whole) = whole {
                return Ok(Raw::List(whole));
            }
        }
        let numbers = items
            .iter()
            .map(|p| {
                p.parse::<f64>()
                    .map_err(|_| ScriptError::Syntax(format!("`{p}` is not a number")))
            })
            .collect::<Result<_, _>>()?;
        return Ok(match list {
            true => Raw::FloatList(numbers),
            false => Raw::Tuple(numbers),
        });
    }
    if raw.starts_with(['"', '\'']) {
        return unquote(raw).map(Raw::Text);
    }
    if let Ok(i) = raw.parse::<i64>() {
        return Ok(Raw::Int(i));
    }
    if let Ok(f) = raw.parse::<f64>() {
        return Ok(Raw::Float(f));
    }
    if has_unit(raw) {
        return Ok(Raw::Measured(vec![raw.to_string()]));
    }
    Err(ScriptError::Syntax(format!("`{raw}` is not a value")))
}

/// The inverse of `{:?}` on a string: quotes round it, backslash escapes.
fn unquote(raw: &str) -> Result<String, ScriptError> {
    let within = |quote| raw.strip_prefix(quote)?.strip_suffix(quote);
    let inner = within('"')
        .or(within('\''))
        .ok_or_else(|| ScriptError::Syntax(format!("`{raw}` is not a string")))?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('u') => {
                // `\u{1F600}`, as Rust's Debug writes it.
                let rest: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let hex = rest.trim_start_matches('{');
                let code = u32::from_str_radix(hex, 16)
                    .map_err(|_| ScriptError::Syntax(format!("bad escape `\\u{rest}`")))?;
                out.push(
                    char::from_u32(code)
                        .ok_or_else(|| ScriptError::Syntax(format!("bad escape `\\u{rest}`")))?,
                );
            }
            other => {
                return Err(ScriptError::Syntax(format!(
                    "bad escape `\\{}`",
                    other.map(String::from).unwrap_or_default()
                )))
            }
        }
    }
    Ok(out)
}

/// That `name` takes something else. What it was given, [`read_value`] says.
fn wrong(name: &str, wanted: impl Into<String>) -> ScriptError {
    ScriptError::WrongType {
        name: name.to_string(),
        wanted: wanted.into(),
        got: String::new(),
    }
}

/// A colour written as a page or a picker has it, `#RRGGBB`: its red, green and
/// blue from zero to one, as a colour parameter takes them.
fn hex_color(text: &str) -> Option<[f64; 3]> {
    let digits = text.trim().strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let [r, g, b] = [part(0)?, part(2)?, part(4)?];
    Some([r, g, b].map(|c| f64::from(c) / 255.0))
}

/// Which of `variants` a text names: by the name it has here, or by one that it
/// has in other programs, or in speaking.
fn chosen(variants: &[&str], said: &str) -> Option<u32> {
    const ALSO: [(&str, &str); 36] = [
        ("sphere", "uv_sphere"),
        ("icosphere", "ico_sphere"),
        ("box", "cube"),
        ("subtract", "difference"),
        ("intersection", "intersect"),
        ("add", "union"),
        ("new", "new_body"),
        ("center", "centre"),
        ("centre", "center"),
        ("middle", "center"),
        ("middle", "centre"),
        ("vertex", "vert"),
        ("vertices", "vert"),
        ("edges", "edge"),
        ("faces", "face"),
        ("m", "metres"),
        ("meters", "metres"),
        ("cm", "centimetres"),
        ("centimeters", "centimetres"),
        ("mm", "millimetres"),
        ("millimeters", "millimetres"),
        ("in", "inches"),
        ("ft", "feet"),
        ("color", "base_color"),
        ("albedo", "base_color"),
        ("diffuse", "base_color"),
        ("roughness", "metallic_roughness"),
        ("metallic", "metallic_roughness"),
        ("bump", "normal"),
        ("emissive", "emission"),
        ("directional", "sun"),
        ("subsurf", "subdivide"),
        ("subdivision", "subdivide"),
        ("all", "select"),
        ("none", "deselect"),
        ("deselect", "none"),
    ];
    let at = |name: &str| variants.iter().position(|v| v.eq_ignore_ascii_case(name));
    let here = || at(&said.trim().replace([' ', '-'], "_"));
    let elsewhere = || {
        let mut all = ALSO.iter().filter(|(a, _)| a.eq_ignore_ascii_case(said));
        all.find_map(|(_, name)| at(name))
    };
    let index = at(said).or_else(here).or_else(elsewhere)?;
    Some(index as u32)
}

/// What the schema says the value is for, and whether the text can be that.
fn coerce(raw: Raw, kind: &PropertyKind, name: &str) -> Result<PropertyValue, ScriptError> {
    // A whole number written as one that need not be: what arithmetic and a
    // loop's counter come out as.
    let raw = match (kind, raw) {
        (PropertyKind::Enum { .. }, Raw::Float(f)) if f == f.trunc() => Raw::Int(f as i64),
        (PropertyKind::Ints, Raw::FloatList(v) | Raw::Tuple(v))
            if v.iter().all(|f| *f == f.trunc()) =>
        {
            Raw::List(v.into_iter().map(|f| f as i64).collect())
        }
        // A place in square brackets is as good as one in round ones.
        (PropertyKind::Vec3 | PropertyKind::Color, Raw::List(v)) => {
            Raw::Tuple(v.into_iter().map(|i| i as f64).collect())
        }
        (PropertyKind::Vec3 | PropertyKind::Color, Raw::FloatList(v)) => Raw::Tuple(v),
        (_, raw) => raw,
    };
    let raw = match (kind, raw) {
        // A solid colour with how solid it is after it, as other programs have
        // them.
        (PropertyKind::Color, Raw::Tuple(v)) if v.len() == 4 && v[3] == 1.0 => {
            Raw::Tuple(v[..3].to_vec())
        }
        (_, raw) => raw,
    };
    Ok(match (kind, raw) {
        (PropertyKind::Bool, Raw::Bool(b)) => PropertyValue::Bool(b),
        (PropertyKind::Int, Raw::Int(i)) => PropertyValue::Int(i),
        // A whole-number float for an integer parameter is what a user types
        // as `cuts=2.0`; refusing it would be pedantry.
        (PropertyKind::Int, Raw::Float(f)) if f == f.trunc() => PropertyValue::Int(f as i64),
        (PropertyKind::Float, Raw::Float(f)) => PropertyValue::Float(f),
        (PropertyKind::Float, Raw::Int(i)) => PropertyValue::Float(i as f64),
        (PropertyKind::Enum { variants }, Raw::Int(i))
            if (0..variants.len() as i64).contains(&i) =>
        {
            PropertyValue::Enum(i as u32)
        }
        // A variant by name, which is what a person types.
        (PropertyKind::Enum { variants }, Raw::Text(t)) if chosen(variants, &t).is_some() => {
            PropertyValue::Enum(chosen(variants, &t).unwrap_or(0))
        }
        (PropertyKind::Vec3 | PropertyKind::Color, Raw::Tuple(v)) if v.len() == 3 => {
            PropertyValue::Vec3([v[0], v[1], v[2]])
        }
        (PropertyKind::Color, Raw::Text(t)) if hex_color(&t).is_some() => {
            PropertyValue::Vec3(hex_color(&t).unwrap_or_default())
        }
        (PropertyKind::Text, Raw::Text(t)) => PropertyValue::Text(t),
        // An identity as the number it is: `uid=oak`, for what the line that
        // made the oak was worth.
        (PropertyKind::Text, Raw::Int(i)) => PropertyValue::Text(i.to_string()),
        // Below zero is a mistake to name: taken as zero, it would act on the
        // first element instead.
        (PropertyKind::Ints, Raw::List(v)) if v.iter().all(|i| u32::try_from(*i).is_ok()) => {
            PropertyValue::Ints(v.into_iter().map(|i| i as u32).collect())
        }
        (PropertyKind::Floats, Raw::FloatList(v) | Raw::Tuple(v)) => PropertyValue::Floats(v),
        (PropertyKind::Floats, Raw::List(v)) => {
            PropertyValue::Floats(v.into_iter().map(|i| i as f64).collect())
        }
        (kind, _) => {
            let wanted = match kind {
                PropertyKind::Bool => "True or False",
                PropertyKind::Int => "an integer",
                PropertyKind::Float => "a number",
                PropertyKind::Vec3 => "three numbers in parentheses",
                PropertyKind::Color => {
                    "three numbers in parentheses, red, green and blue, or \"#RRGGBB\""
                }
                PropertyKind::Text => "a quoted string",
                PropertyKind::Enum { variants } => {
                    return Err(wrong(name, format!("one of {}", variants.join(", "))));
                }
                PropertyKind::Ints => "a list of integers, none below zero",
                PropertyKind::Floats => "a list of numbers",
            };
            return Err(wrong(name, wanted));
        }
    })
}

/// What a line left out, as it was meant: what it did not mean to change, and
/// for one that says where a thing goes, not at the cursor. What it is that
/// stays as it was.
fn fill_in(
    info: &OperatorInfo,
    ctx: &Context,
    doc: &Document,
    params: &mut PropertyMap,
) -> Vec<&'static str> {
    let says_where = ["location", "rotation", "origin", "axis"]
        .iter()
        .any(|name| params.get(name).is_some());
    let at_cursor = info.schema.iter().find(|d| d.name == "at_cursor");
    if let (true, Some(desc), None) = (says_where, at_cursor, params.get("at_cursor")) {
        params.set(desc.name, PropertyValue::Bool(false));
    }
    let names = info.schema.iter().map(|d| d.name);
    let mut left: Vec<&'static str> = names.filter(|n| params.get(n).is_none()).collect();
    info.fill_from_current(ctx, doc, params);
    left.retain(|n| params.get(n).is_some());
    left
}

/// What happened to one line of a script.
#[derive(Clone, Debug, PartialEq)]
pub struct LineOutcome {
    /// One-based, as an editor counts.
    pub line: usize,
    pub text: String,
    pub result: Result<OpResult, ScriptError>,
}

impl History {
    /// Runs a script, one operator call per line, through the history.
    ///
    /// Each call is its own undo step, exactly as though the user had done it —
    /// the whole reason the history *is* a script. Blank lines and lines
    /// starting with `#` are skipped. A line that fails is reported and does
    /// not stop the rest: a console user wants to see every complaint, and a
    /// macro that half-ran leaves a document the undo stack can take back one
    /// line at a time.
    pub fn run_script(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        mut sessions: Option<&mut crate::EditSessions>,
        ctx: &Context,
        source: &str,
    ) -> Vec<LineOutcome> {
        let mut out = Vec::new();
        for (index, text) in source.lines().enumerate() {
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let result = parse_call(registry, trimmed).and_then(|mut call| {
                let info = registry.get(call.op_id);
                let kept = info.map(|info| fill_in(info, ctx, doc, &mut call.params));
                let done = self.dispatch_in_session(
                    registry,
                    doc,
                    sessions.as_deref_mut(),
                    ctx,
                    call.op_id,
                    &call.params,
                )?;
                if done == OpResult::Finished {
                    self.left_as_it_was(kept.unwrap_or_default());
                }
                Ok(done)
            });
            out.push(LineOutcome {
                line: index + 1,
                text: trimmed.to_string(),
                result,
            });
        }
        out
    }
}

#[cfg(test)]
mod hint_tests {
    use super::*;

    #[test]
    fn a_wrong_name_says_the_near_ones() {
        let ids = [
            "mesh.extrude_region",
            "mesh.inset",
            "object.translate",
            "feature.round",
        ];
        assert!(did_you_mean("mesh.extrude", ids.iter().copied()).contains("mesh.extrude_region"));
        assert!(did_you_mean("object.translat", ids.iter().copied()).contains("object.translate"));
        assert_eq!(did_you_mean("zzzzzz.qqqqqq", ids.iter().copied()), "");
    }
}

#[cfg(test)]
mod tests {
    /// `object="Name"` comes off a line for the caller to select by, unless
    /// the operator has an `object` of its own.
    #[test]
    fn an_object_target_is_taken_off_a_line() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let take_object_target = |r: &OperatorRegistry, line: &str| {
            let apart = take_apart(r, line).unwrap();
            let name = apart.objects.first().map(|n| n.display());
            (apart.line, name)
        };
        let (line, name) = take_object_target(
            &registry,
            "kreate.ops.object.set_transform(object=\"Cube\", location=(1, 2, 3))",
        );
        assert_eq!(name.as_deref(), Some("Cube"));
        assert_eq!(line, "kreate.ops.object.set_transform(location=(1, 2, 3))");
        assert!(parse_call(&registry, &line).is_ok());
        // Its own parameter: left where it is.
        let (line, name) = take_object_target(
            &registry,
            "kreate.ops.sketch.new(plane=\"face\", object=\"Part\")",
        );
        assert_eq!(name, None);
        assert!(line.contains("object="));
        // Not one at all: untouched.
        let (line, name) =
            take_object_target(&registry, "kreate.ops.object.mode_set(mode=\"edit\")");
        assert_eq!(
            (line.as_str(), name),
            ("kreate.ops.object.mode_set(mode=\"edit\")", None)
        );
    }

    /// Units in a script: `20mm` is 0.02, `90deg` a quarter turn, in a tuple
    /// too and quoted too; a unit the parameter cannot take is refused.
    #[test]
    fn numbers_with_units_read_as_metres_and_radians() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let read = |line: &str| parse_call(&registry, line);
        let f = |line: &str, name: &str| match read(line).unwrap().params.get(name) {
            Some(PropertyValue::Float(v)) => *v,
            other => panic!("{other:?}"),
        };
        let v = |line: &str, name: &str| match read(line).unwrap().params.get(name) {
            Some(PropertyValue::Vec3(v)) => *v,
            other => panic!("{other:?}"),
        };
        let same = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} against {b}");
        same(
            f("kreate.ops.mesh.inset(thickness=20mm)", "thickness"),
            0.02,
        );
        same(
            f("kreate.ops.mesh.inset(thickness=\"2cm\")", "thickness"),
            0.02,
        );
        same(
            f("kreate.ops.mesh.inset(thickness=0.02)", "thickness"),
            0.02,
        );
        same(
            f("kreate.ops.object.rotate(angle=90deg)", "angle"),
            std::f64::consts::FRAC_PI_2,
        );
        same(
            f(
                "kreate.ops.object.rotate(angle=1.5707963267948966)",
                "angle",
            ),
            std::f64::consts::FRAC_PI_2,
        );
        same(f("kreate.ops.object.rotate(angle=1.57rad)", "angle"), 1.57);
        let t = v(
            "kreate.ops.object.translate(translation=(10mm, 0, 0.5in))",
            "translation",
        );
        same(t[0], 0.01);
        same(t[1], 0.0);
        same(t[2], 0.0127);
        let r = v(
            "kreate.ops.object.set_transform(rotation=(0, 0, 90deg))",
            "rotation",
        );
        same(r[2], std::f64::consts::FRAC_PI_2);
        assert!(read("kreate.ops.object.rotate(angle=20mm)").is_err());
        assert!(read("kreate.ops.mesh.inset(thickness=90deg)").is_err());
        // In a list as in a tuple.
        let line = "kreate.ops.draft.line(points=[0, 0, 10mm, 2cm])";
        match read(line).unwrap().params.get("points") {
            Some(PropertyValue::Floats(v)) => {
                assert_eq!(v.len(), 4);
                same(v[2], 0.01);
                same(v[3], 0.02);
            }
            other => panic!("{other:?}"),
        }
        assert!(read("kreate.ops.draft.line(points=[0, 0, 10deg, 0])").is_err());
    }

    /// What a loop's counter comes out as fits a list of indices and a
    /// variant by number, and an index below zero is not the first element.
    #[test]
    fn whole_floats_are_indices_and_negative_ones_are_refused() {
        let r = registry();
        let script =
            "for i in range(1, 3):\n    kreate.ops.mesh.select_set(mode=i, elements=[i, i + 1])";
        let lines = crate::program::unroll(script).unwrap();
        let call = parse_call(&r, &lines[0]).unwrap();
        assert_eq!(
            call.params.get("elements"),
            Some(&PropertyValue::Ints(vec![1, 2]))
        );
        assert_eq!(call.params.get("mode"), Some(&PropertyValue::Enum(1)));
        for bad in ["[-1]", "[0.5]", "(-1, 2)"] {
            assert!(
                parse_call(&r, &format!("mesh.select_set(elements={bad})")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_comment_after_a_call_is_not_part_of_it() {
        let r = registry();
        let line = "object.rename(name=\"Bolt #1\")  # the first (of six)";
        let call = parse_call(&r, line).unwrap();
        assert_eq!(
            call.params.get("name"),
            Some(&PropertyValue::Text("Bolt #1".into()))
        );
        let apart = take_apart(&r, "object.set_transform(object=\"Cube\") # moved").unwrap();
        assert_eq!(apart.objects[0].display(), "Cube");
        assert!(apart.line.ends_with("set_transform()"), "{}", apart.line);
    }

    use super::*;

    fn registry() -> OperatorRegistry {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        r
    }

    #[test]
    fn a_rendered_line_reads_back_as_the_call_that_wrote_it() {
        // The inverse relationship the module exists for, held over every
        // kind of value at once.
        let r = registry();
        let mut params = PropertyMap::new();
        params.set("translation", PropertyValue::Vec3([1.4, 0.0, -2.5]));
        let line = params.to_script_call("mesh.translate");
        let call = parse_call(&r, &line).expect("parses");
        assert_eq!(call.op_id, "mesh.translate");
        assert_eq!(call.params, params);
    }

    #[test]
    fn every_builtin_operators_defaults_round_trip() {
        // Each operator's schema, rendered with a representative value of
        // every kind and parsed back. If a kind is added that the parser does
        // not read, this is where it shows.
        let r = registry();
        for info in r.iter() {
            let mut params = PropertyMap::new();
            for desc in info.schema {
                let value = match &desc.kind {
                    PropertyKind::Bool => PropertyValue::Bool(true),
                    PropertyKind::Int => PropertyValue::Int(3),
                    PropertyKind::Float => PropertyValue::Float(0.25),
                    PropertyKind::Vec3 | PropertyKind::Color => {
                        PropertyValue::Vec3([1.0, 0.5, 0.0])
                    }
                    PropertyKind::Text => {
                        PropertyValue::Text("a \"quoted\" name\nwith a break".into())
                    }
                    PropertyKind::Enum { variants } => {
                        PropertyValue::Enum(variants.len() as u32 - 1)
                    }
                    PropertyKind::Ints => PropertyValue::Ints(vec![0, 7, 42]),
                    PropertyKind::Floats => PropertyValue::Floats(vec![0.5, -1.0, 3.0, 1e-7]),
                };
                params.set(desc.name, value);
            }
            // By a choice's number, as older lines have it, and by its name.
            for line in [params.to_script_call(info.id), info.script_call(&params)] {
                let call =
                    parse_call(&r, &line).unwrap_or_else(|e| panic!("{}: {e}\n{line}", info.id));
                assert_eq!(call.op_id, info.id);
                assert_eq!(call.params, params, "{line}");
            }
        }
    }

    #[test]
    fn a_step_is_written_with_its_choices_by_name_and_a_description_as_it_was() {
        let r = registry();
        let (mut history, mut doc) = (History::new(), Document::new());
        let ctx = Context::default();
        let line = r#"object.add_primitive(shape="cylinder", size=0.1)"#;
        let call = parse_call(&r, line).expect("parses");
        let done = history.dispatch(&r, &mut doc, &ctx, call.op_id, &call.params);
        assert_eq!(done, Ok(OpResult::Finished));
        let step = history.last().expect("a step");
        for line in [step.to_script_call(), step.to_script_preview(80)] {
            assert!(line.contains(r#"shape="cylinder""#), "{line}");
        }
        assert!(step.to_script_preview(80).contains("size=0.1,"));
        // As the comment says it, not as its source is written.
        for info in r.iter() {
            for desc in info.schema {
                let doc = desc.doc;
                assert!(
                    !doc.contains(r"\'") && !doc.contains("  "),
                    "{}: {doc}",
                    info.id
                );
            }
        }
    }

    #[test]
    fn the_prefix_is_optional_and_a_variant_can_be_named() {
        let r = registry();
        let call = parse_call(&r, r#"object.add_primitive(shape="torus")"#).expect("parses");
        let shape = call.params.get("shape").expect("shape");
        assert_eq!(*shape, PropertyValue::Enum(7), "torus is the eighth shape");
    }

    #[test]
    fn mistakes_are_named_rather_than_run_with_defaults() {
        let r = registry();
        assert!(matches!(
            parse_call(&r, "mesh.nothing()"),
            Err(ScriptError::UnknownOperator { id, .. }) if id == "mesh.nothing"
        ));
        assert!(matches!(
            parse_call(&r, "mesh.translate(offset=(1.0, 0.0, 0.0))"),
            Err(ScriptError::UnknownParameter { name, .. }) if name == "offset"
        ));
        assert!(matches!(
            parse_call(&r, "mesh.translate(translation=1.0)"),
            Err(ScriptError::WrongType { name, .. }) if name == "translation"
        ));
        assert!(matches!(
            parse_call(&r, "mesh.translate"),
            Err(ScriptError::Syntax(_))
        ));
        assert!(matches!(
            parse_call(&r, r#"object.add_primitive(shape="banana")"#),
            Err(ScriptError::WrongType { .. })
        ));
    }

    #[test]
    fn a_script_runs_line_by_line_and_reports_each() {
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let ctx = Context::default();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "# two cubes and a mistake\nobject.add_primitive(shape=1)\n\nobject.add_primitive(shape=1)\nmesh.nothing()\n",
        );
        assert_eq!(outcomes.len(), 3, "blank and comment lines are skipped");
        assert_eq!(outcomes[0].line, 2);
        assert!(outcomes[0].result.is_ok());
        assert!(outcomes[1].result.is_ok());
        assert!(matches!(
            outcomes[2].result,
            Err(ScriptError::UnknownOperator { .. })
        ));
        assert_eq!(
            doc.object_count(),
            2,
            "the good lines ran; the bad one did not stop them"
        );
        // One undo step per line, as though the user had done each.
        assert!(h.undo(&mut doc));
        assert_eq!(doc.object_count(), 1);
    }

    #[test]
    fn the_history_replays_itself() {
        // Do things, print the script, run it in a fresh document: the same
        // scene. This is what "the history is a script" promises.
        let r = registry();
        let ctx = Context::default();
        let mut a = Document::new();
        let mut h = History::new();
        let mut p = PropertyMap::new();
        p.set("shape", PropertyValue::Enum(5));
        h.dispatch(&r, &mut a, &ctx, "object.add_primitive", &p)
            .unwrap();
        let mut t = PropertyMap::new();
        t.set("translation", PropertyValue::Vec3([2.0, 0.0, 0.0]));
        h.dispatch(&r, &mut a, &ctx, "object.translate", &t)
            .unwrap();
        let script = h.to_script();

        let mut b = Document::new();
        let mut h2 = History::new();
        let outcomes = h2.run_script(&r, &mut b, None, &ctx, &script);
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        assert_eq!(b.object_count(), 1);
        let (id_a, _) = a.objects().next().unwrap();
        let (id_b, _) = b.objects().next().unwrap();
        assert_eq!(
            a.world_transform(id_a).translation,
            b.world_transform(id_b).translation
        );
    }

    #[test]
    fn what_a_line_leaves_out_stays_as_it_was() {
        // Setting one thing must not reset the rest to the defaults: a colour
        // line that also flattened the roughness, or a move that undid a
        // scale, is a script that cannot be written one change at a time.
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let ctx = Context::default();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "object.add_primitive(shape=\"cube\")\n\
             object.set_transform(scale=(2.0, 3.0, 4.0), rotation=(0.5, 0.0, 0.0))\n\
             object.set_transform(location=(1.0, 0.0, 0.0))\n\
             material.new(slot=0)\n\
             material.set_properties(roughness=0.1)\n\
             material.set_properties(color=(1.0, 0.0, 0.0))\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let active = doc.selection.active.expect("the cube is active");
        let t = &doc.object(active).unwrap().transform;
        assert_eq!(t.translation.to_array(), [1.0, 0.0, 0.0]);
        assert_eq!(
            t.scale.to_array(),
            [2.0, 3.0, 4.0],
            "the move kept the scale"
        );
        assert!(
            (kreate_scene::animation::to_euler(t.rotation).x - 0.5).abs() < 1e-9,
            "and the rotation"
        );
        let material = doc
            .material(doc.material_id_at(active, 0).unwrap())
            .unwrap();
        assert!(
            (material.roughness - 0.1).abs() < 1e-6,
            "the colour kept the roughness"
        );
        assert!(material.base_color.as_swatch().r > 0.99);
    }

    #[test]
    fn dimensions_shading_and_material_names_from_a_script() {
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let ctx = Context::default();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "object.add_primitive(shape=\"cube\", size=2.0)\n\
             object.set_dimensions(dimensions=(1.6, 0.9, 0.0))\n\
             object.shade_smooth(angle=0.5)\n\
             material.new(slot=0)\n\
             material.rename(slot=0, name=\"Oak\")\n\
             object.add_primitive(shape=\"cube\")\n\
             material.new(slot=0)\n\
             material.rename(slot=0, name=\"Oak\")\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let first = doc.objects().next().map(|(id, _)| id).unwrap();
        let scale = doc.object(first).unwrap().transform.scale;
        assert!(
            (scale.x - 0.8).abs() < 1e-6 && (scale.y - 0.45).abs() < 1e-6,
            "{scale:?}"
        );
        assert_eq!(scale.z, 1.0, "zero leaves an axis alone");
        let names: Vec<_> = doc.materials().map(|(_, m)| m.name.clone()).collect();
        assert!(
            names.contains(&"Oak".to_string()) && names.contains(&"Oak.001".to_string()),
            "{names:?}"
        );
    }

    #[test]
    fn a_vase_stood_on_a_table_with_its_underside_selected() {
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let ctx = Context::default();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "object.add_primitive(shape=\"cube\", size=1.0)\n\
             object.rename(name=\"Table\")\n\
             object.set_dimensions(dimensions=(1.6, 0.9, 0.75))\n\
             object.set_transform(location=(2.0, 1.0, 0.375))\n\
             object.add_lathe(points=[0.0, 0.0, 0.1, 0.0, 0.12, 0.3, 0.0, 0.3], segments=12)\n\
             object.place_on(target=\"Table\", center=True)\n\
             material.new(slot=0)\n\
             material.new(slot=0)\n\
             data.purge()\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let vase = doc.selection.active.unwrap();
        let (lo, hi) = doc.object_world_bounds(vase).unwrap();
        assert!((lo.z - 0.75).abs() < 1e-6, "on the table top: {lo:?}");
        assert!(
            (lo.x + hi.x - 4.0).abs() < 1e-6 && (lo.y + hi.y - 2.0).abs() < 1e-6,
            "in its middle"
        );
        assert_eq!(
            doc.materials().count(),
            1,
            "the replaced material was purged"
        );

        // Its underside, found by direction rather than by index.
        let edit = Context {
            mode: crate::Mode::EditMesh,
        };
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &edit,
            "mesh.select_where(mode=\"face\", normal=(0.0, 0.0, -1.0))\n",
        );
        assert!(outcomes[0].result.is_ok(), "{outcomes:?}");
        let mesh = doc.mesh(doc.object(vase).unwrap().mesh().unwrap()).unwrap();
        let picked = (0..mesh.num_faces())
            .filter(|f| {
                kreate_mesh::selection::is_selected(mesh, kreate_mesh::attribute::Domain::Face, *f)
            })
            .count();
        assert_eq!(picked, 12, "the bottom fan, and nothing on the sides");

        // And the table's top edge, by a box around it.
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &Context::default(),
            "object.select(name=\"Table\")\nobject.align(target=\"\", axis=\"x\", side=\"min\", to=\"center\")\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let table = doc.selection.active.unwrap();
        assert!(
            doc.object_world_bounds(table).unwrap().0.x.abs() < 1e-6,
            "its left side on the cursor"
        );
    }

    #[test]
    fn rounded_edges_from_a_script() {
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &Context::default(),
            "object.add_primitive(shape=\"cube\")\n\
             object.modifier_add(kind=\"bevel\")\n\
             object.modifier_set_bevel(index=0, width=0.2)\n\
             object.modifier_set_bevel(index=0, segments=4)\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let cube = doc.selection.active.unwrap();
        match &doc.object(cube).unwrap().modifiers[0].kind {
            kreate_scene::ModifierKind::Bevel(b) => {
                assert_eq!(b.segments, 4);
                assert!(
                    (b.width - 0.2).abs() < 1e-6,
                    "setting the segments kept the width"
                );
            }
            other => panic!("{other:?}"),
        }

        // And in edit mode, on the edges themselves.
        let edit = Context {
            mode: crate::Mode::EditMesh,
        };
        let before = doc
            .mesh(doc.object(cube).unwrap().mesh().unwrap())
            .unwrap()
            .num_faces();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &edit,
            "mesh.select(action=0)\nmesh.bevel(width=0.2, segments=3)\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let after = doc.mesh(doc.object(cube).unwrap().mesh().unwrap()).unwrap();
        assert_eq!(
            after.num_faces(),
            before + 12 * 3 + 8 * 9,
            "three strips an edge, and a fan of nine on each corner"
        );
    }

    #[test]
    fn the_top_edges_found_by_direction_and_creased() {
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &Context::default(),
            "object.add_primitive(shape=\"cube\")\n",
        );
        assert!(outcomes[0].result.is_ok());
        let edit = Context {
            mode: crate::Mode::EditMesh,
        };
        // An edge of the top faces their way: up, give or take the half the
        // vertex normals lean out. The four round the top, and none below.
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &edit,
            "mesh.select_where(mode=\"edge\", normal=(0.0, 0.0, 1.0), angle=0.8)\nmesh.crease(value=0.5)\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let cube = doc.selection.active.unwrap();
        let mesh = doc.mesh(doc.object(cube).unwrap().mesh().unwrap()).unwrap();
        let crease = mesh
            .attributes()
            .get_f32(kreate_mesh::attribute::names::CREASE)
            .expect("creased");
        let creased: Vec<_> = mesh
            .edges()
            .iter()
            .zip(crease)
            .filter(|(_, c)| **c > 0.0)
            .map(|(e, _)| *e)
            .collect();
        assert_eq!(creased.len(), 4, "{creased:?}");
        assert!(creased
            .iter()
            .all(|[a, b]| mesh.positions()[*a as usize].z > 0.0
                && mesh.positions()[*b as usize].z > 0.0));
    }

    #[test]
    fn the_physics_tab_changes_the_active_object_and_leaves_the_rest() {
        // A is a rigid body, B is not; with both selected and B active, the
        // tab shows B's settings. Changing one of them must not hand B's
        // "not a rigid body" to A.
        let r = registry();
        let mut doc = Document::new();
        let mut h = History::new();
        let ctx = Context::default();
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "object.add_primitive(shape=\"cube\")\n\
             object.rename(name=\"A\")\n\
             physics.rigid_body_set(enabled=True)\n\
             object.add_primitive(shape=\"cube\", location=(3.0, 0.0, 0.0))\n\
             object.rename(name=\"B\")\n\
             object.select(name=\"A\", extend=True)\n\
             object.select(name=\"B\", extend=True)\n",
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let id = |doc: &Document, name: &str| {
            doc.objects()
                .find(|(_, o)| o.name == name)
                .map(|(i, _)| i)
                .unwrap()
        };
        let (a, b) = (id(&doc, "A"), id(&doc, "B"));
        assert_eq!(doc.selection.active, Some(b));
        assert_eq!(doc.selection.objects.len(), 2);

        // What the tab sends: B's own values, with one changed.
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "physics.rigid_body_set(enabled=False, friction=0.9, active_only=True)\n",
        );
        assert!(outcomes[0].result.is_ok(), "{outcomes:?}");
        assert!(
            doc.object(a).unwrap().physics.rigid.is_some(),
            "A lost its rigid body to B's settings"
        );
        assert!(doc.object(b).unwrap().physics.rigid.is_none());

        // The menu's Add Rigid Body still means the whole selection.
        let outcomes = h.run_script(
            &r,
            &mut doc,
            None,
            &ctx,
            "physics.rigid_body_set(enabled=True, kind=\"passive\")\n",
        );
        assert!(outcomes[0].result.is_ok(), "{outcomes:?}");
        assert!(
            doc.object(a).unwrap().physics.rigid.is_some()
                && doc.object(b).unwrap().physics.rigid.is_some()
        );
    }
}
