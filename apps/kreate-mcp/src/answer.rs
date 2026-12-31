//! Kreate's answers as an assistant reads them: what they say, in as few
//! words as it can be said.
//!
//! What an assistant is told it reads again with every step it takes after,
//! and past some fifty thousand characters it is not told at all: its program
//! puts the answer in a file and hands over the path. Kreate answers with
//! every field of every object, and with a mesh's single precision written out
//! as a double's seventeen digits; two thirds of that said nothing.
//!
//! What comes out is JSON still, for whoever parses it. Left out is what goes
//! without saying — visible, unturned, no parent — and each tool's description
//! says so.

use serde_json::{json, Map, Value};

/// The most of an answer that is sent, in characters: a client shows an
/// assistant fifty thousand, and counts what is wrapped round them too.
pub const MOST: usize = 45_000;

/// Past this many characters, objects listed in full are asked for again in
/// short, if nobody said which it should be.
pub const FULL_UP_TO: usize = 30_000;

type Fields = Map<String, Value>;

// --- writing ----------------------------------------------------------------

/// What is read first of a thing. The rest follows by the alphabet.
const FIRST: [&str; 36] = [
    "ok",
    "stopped",
    "errors",
    "error",
    "fix",
    "nothing_run",
    "rolled_back",
    "pending_approval",
    "lines_run",
    "lines_left",
    "note",
    "warning",
    "warnings",
    "at",
    "id",
    "name",
    "object",
    "uid",
    "type",
    "kind",
    "index",
    "parent",
    "location",
    "rotation_degrees",
    "scale",
    "dimensions",
    "bounds",
    "min",
    "max",
    "display_length",
    "file",
    "mode",
    "active",
    "changes",
    "added",
    "removed",
];

/// `value` as JSON: an entry of the whole a line, an item of a list of things
/// a line, and no spaces besides.
pub fn text(value: &Value) -> String {
    let mut out = String::new();
    write(&mut out, value, 0);
    out
}

fn write(out: &mut String, value: &Value, depth: usize) {
    match value {
        Value::Object(map) => {
            let place = |k: &str| FIRST.iter().position(|f| *f == k).unwrap_or(FIRST.len());
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(k, _)| place(k));
            out.push('{');
            for (i, (key, value)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(if depth == 0 { ",\n" } else { "," });
                }
                out.push_str(&json!(key).to_string());
                out.push(':');
                match key.ends_with("degrees") {
                    true => write(out, &degrees(value), depth + 1),
                    false => write(out, value, depth + 1),
                }
            }
            out.push('}');
        }
        Value::Array(items) => {
            let rows = depth <= 1 && items.len() > 1 && items.iter().any(wants_a_line);
            let least = noise(items);
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if rows {
                    out.push('\n');
                }
                match item.as_f64() {
                    Some(x) if x.abs() < least => out.push('0'),
                    _ => write(out, item, depth + 1),
                }
            }
            out.push(']');
        }
        Value::Number(n) if n.is_f64() => out.push_str(&number(n.as_f64().unwrap_or(0.0))),
        other => out.push_str(&other.to_string()),
    }
}

/// Degrees to a ten-thousandth: what is finer is what the way there from
/// radians left.
fn degrees(value: &Value) -> Value {
    match value {
        Value::Array(all) => all.iter().map(degrees).collect(),
        Value::Number(n) if n.is_f64() => {
            json!((n.as_f64().unwrap_or(0.0) * 1e4).round() / 1e4)
        }
        other => other.clone(),
    }
}

/// Whether a list's item is a thing, or a sentence, rather than a number or a
/// name.
fn wants_a_line(item: &Value) -> bool {
    item.is_object() || item.is_array() || item.as_str().is_some_and(|t| t.len() > 40)
}

/// Below what a component of a vector is only what single precision left of a
/// nought: the 4e-8 that a turn by 90° puts beside its 1.
fn noise(items: &[Value]) -> f64 {
    if items.len() < 2 || !items.iter().all(Value::is_number) {
        return 0.0;
    }
    let sizes = items.iter().filter_map(Value::as_f64).map(f64::abs);
    (sizes.fold(0.0, f64::max) * 1e-7).min(1e-6)
}

/// `x` as short as it can be said: to a micrometre, or to six digits where
/// that is finer. One of single precision is written as that number is, where
/// that is shorter still.
fn number(x: f64) -> String {
    if x.abs() < 1e-12 {
        return "0".into();
    }
    if x.fract() == 0.0 && x.abs() < 1e15 {
        return format!("{x:.0}");
    }
    let rounded = if x.abs() >= 0.01 {
        trimmed(&format!("{x:.6}"))
    } else if x.abs() >= 1e-4 {
        let places = (5.0 - x.abs().log10().floor()) as usize;
        trimmed(&format!("{x:.places$}"))
    } else {
        // 3.74085e-5: the volume of something small in cubic metres.
        let text = format!("{x:.5e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        format!("{}e{power}", trimmed(digits))
    };
    let single = x as f32;
    if f64::from(single) == x {
        let exact = single.to_string();
        if exact.len() < rounded.len() {
            return exact;
        }
    }
    rounded
}

fn trimmed(digits: &str) -> String {
    match digits.contains('.') {
        true => digits.trim_end_matches('0').trim_end_matches('.').into(),
        false => digits.into(),
    }
}

// --- leaving out what goes without saying -----------------------------------

/// Whether two values are the same but for how a number was written.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-7,
            _ => a == b,
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        _ => a == b,
    }
}

fn leave_out(map: &mut Fields, usual: &[(&str, Value)]) {
    for (key, value) in usual {
        if map.get(*key).is_some_and(|v| same(v, value)) {
            map.remove(*key);
        }
    }
}

/// Whether there is nothing in it: null, "", [] or {}.
fn empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(t) => t.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

fn list<'a>(map: &'a Fields, key: &str) -> &'a [Value] {
    map.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

// --- names by the dozen -----------------------------------------------------

/// A name without the number it ends in: "Chair.012" and "Chair_7" are both
/// chairs, and so is "Chair_7.001".
fn stem(name: &str) -> &str {
    let mut at = name;
    loop {
        let less = at
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .trim_end_matches(['.', '_', '-', ' ']);
        if less.is_empty() || less.len() == at.len() {
            return at;
        }
        at = less;
    }
}

/// How many there are of each kind of name, the most first: "96 Bolt, 4 Leg".
fn by_stem<'a>(names: impl Iterator<Item = &'a str>, most: usize) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for name in names {
        let stem = stem(name);
        let at = *seen.entry(stem).or_insert_with(|| {
            counts.push((stem, 0));
            counts.len() - 1
        });
        counts[at].1 += 1;
    }
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let more = counts.len().saturating_sub(most);
    let mut said: Vec<String> = counts
        .iter()
        .take(most)
        .map(|(stem, n)| format!("{n} {stem}"))
        .collect();
    if more > 0 {
        said.push(format!("{more} other names"));
    }
    said.join(", ")
}

/// Names, those that run on in a row said as "Bolt … Bolt.095 (96)".
fn names_in_brief(names: &[Value]) -> Value {
    const A_FEW: usize = 6;
    let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
    if names.len() <= 2 * A_FEW {
        return json!(names);
    }
    let mut out: Vec<String> = Vec::new();
    for run in names.chunk_by(|a, b| stem(a) == stem(b)) {
        match run {
            [first, .., last] if run.len() > A_FEW => {
                out.push(format!("{first} … {last} ({})", run.len()));
            }
            _ => out.extend(run.iter().map(|n| n.to_string())),
        }
    }
    const MOST_NAMES: usize = 80;
    if out.len() > MOST_NAMES {
        let more = out.len() - MOST_NAMES;
        out.truncate(MOST_NAMES);
        out.push(format!("… and {more} more"));
    }
    json!(out)
}

// --- the scene --------------------------------------------------------------

/// The last step, no longer than it takes to know which it was.
const LAST: usize = 160;

/// What an answer says of the document besides what is in it: the unit its
/// person reads, the view, the last step.
fn about(map: &mut Fields) {
    // Metres and radians: the tools say so.
    if let Some(units) = map.remove("units") {
        let shown = units.get("display_length").cloned();
        map.insert("display_length".into(), shown.unwrap_or_default());
    }
    leave_out(map, &[("cursor", json!([0, 0, 0]))]);
    if let Some(Value::Object(view)) = map.get_mut("view") {
        leave_out(
            view,
            &[
                ("exposure_ev", json!(0)),
                ("metered", json!(false)),
                ("orthographic", json!(false)),
            ],
        );
        view.retain(|_, v| !empty(v));
    }
    if let Some(Value::String(step)) = map.get_mut("last_operation") {
        *step = in_brief(without_prefix(step), LAST);
    }
}

/// A line without what every one of them may begin with.
fn without_prefix(line: &str) -> &str {
    line.strip_prefix("kreate.ops.").unwrap_or(line)
}

/// What the user means by "this" and "here": what `get_context` gives.
pub fn context(mut answer: Value) -> Value {
    if let Some(map) = answer.as_object_mut() {
        about(map);
        map.retain(|_, v| !empty(v));
    }
    answer
}

/// The clock, and what moves with it, from when to when.
pub fn timeline(mut answer: Value) -> Value {
    let Some(Value::Array(moving)) = answer.get_mut("animated") else {
        return answer;
    };
    for one in moving.iter_mut().filter_map(Value::as_object_mut) {
        if let Some(Value::Object(mut action)) = one.remove("action") {
            // Its own, that is called by its name.
            let own = format!("{}Action", one["object"].as_str().unwrap_or_default());
            leave_out(&mut action, &[("name", json!(own))]);
            one.insert("keys".into(), Value::Object(action));
        }
        one.retain(|_, v| !empty(v));
    }
    answer
}

/// The scene, without what goes without saying: what `get_scene` gives.
pub fn scene(mut answer: Value) -> Value {
    let Some(map) = answer.as_object_mut() else {
        return answer;
    };
    // A material is called by its name, unless two share it.
    let names: Vec<String> = list(map, "materials")
        .iter()
        .map(|m| text_of(m, "name").to_string())
        .collect();
    let one = |name: &str| names.iter().filter(|n| *n == name).count() == 1;
    if let Some(Value::Array(objects)) = map.get_mut("objects") {
        objects
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .for_each(|o| object(o, &one));
    }
    let listed = list(map, "objects");
    let short = !listed.is_empty() && listed.iter().all(|o| o.get("uid").is_none());
    if short {
        let called = || listed.iter().map(|o| text_of(o, "name"));
        let kinds: std::collections::HashSet<&str> = called().map(stem).collect();
        // Worth saying where it is shorter than the list.
        let many = kinds.len() * 2 <= listed.len();
        let kinds = many.then(|| by_stem(called(), 40));
        let rows: Vec<Value> = listed.iter().map(row).collect();
        map.insert("by_name".into(), json!(kinds));
        map.insert("columns".into(), json!(COLUMNS));
        map.insert("objects".into(), json!(rows));
    }
    if let Some(Value::Array(materials)) = map.get_mut("materials") {
        materials
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .for_each(material);
    }
    if list(map, "objects")
        .iter()
        .any(|o| o.get("bones").is_some())
    {
        map.insert("bones_are".into(), json!(BONE));
    }
    if map.get("object_count") == map.get("objects_listed") {
        map.remove("objects_listed");
    }
    about(map);
    // An empty scene says that it is.
    let nothing = map.get("object_count") == Some(&json!(0));
    map.retain(|k, v| !empty(v) || (k == "objects" && nothing));
    answer
}

/// Whether other programs follow this object by its identity: what KOrchestra
/// reads of it (its place in millimetres, its turn in degrees) stays as it is.
fn followed(o: &Fields) -> bool {
    o.contains_key("entity_uid") || o.contains_key("engineering_kind")
}

fn object(o: &mut Fields, one: &dyn Fn(&str) -> bool) {
    if followed(o) {
        return;
    }
    let in_short = !o.contains_key("scale");
    // Radians, which degrees say as well: a script takes 45deg.
    o.remove("rotation");
    let world = o.remove("world_position_mm");
    let turned = o.remove("rotation_deg");
    if in_short {
        o.remove("uid");
    }
    // Of one that hangs from another, where it is in the world too: of any
    // other that is what its location and its rotation say.
    if o.get("parent").is_some_and(|p| !p.is_null()) || in_short {
        let metres = world.as_ref().and_then(Value::as_array).map(|mm| {
            mm.iter()
                .filter_map(Value::as_f64)
                .map(|x| x / 1000.0)
                .collect::<Vec<_>>()
        });
        if let Some(metres) = metres.filter(|m| o.get("location").is_some_and(|l| !near(l, m))) {
            o.insert("world_location".into(), json!(metres));
        }
        if let Some(turned) = turned {
            let own = o.get("rotation_degrees").cloned();
            if !same(&turned, &json!([0, 0, 0])) && own.is_none_or(|own| !alike(&own, &turned)) {
                o.insert("world_rotation_degrees".into(), turned);
            }
        }
    }
    leave_out(
        o,
        &[
            ("visible", json!(true)),
            ("selected", json!(false)),
            ("active", json!(false)),
            ("scale", json!([1, 1, 1])),
            ("rotation_degrees", json!([0, 0, 0])),
        ],
    );
    if let Some(Value::Array(slots)) = o.get_mut("materials") {
        for slot in slots.iter_mut() {
            let name = text_of(slot, "name");
            if one(name) {
                *slot = json!(name);
            }
        }
    }
    if let Some(Value::Object(light)) = o.get_mut("light") {
        leave_out(
            light,
            &[
                ("color", json!([1, 1, 1])),
                ("exposure", json!(0)),
                ("spread", json!(std::f64::consts::PI)),
            ],
        );
    }
    if let Some(Value::Array(bones)) = o.get_mut("bones") {
        let all = json!(bones.len());
        bones.iter_mut().for_each(bone);
        let keyed = o.get_mut("animation").and_then(|a| a.get_mut("bones"));
        if let Some(keyed) = keyed {
            if keyed.as_array().is_some_and(|k| json!(k.len()) == all) {
                *keyed = json!("all");
            }
        }
    }
    if let Some(Value::Object(camera)) = o.get_mut("camera") {
        if camera.get("auto_exposure") == Some(&json!(true)) {
            camera.remove("iso");
        }
        leave_out(
            camera,
            &[
                ("auto_exposure", json!(true)),
                ("meter_picture", json!(true)),
                ("exposure_compensation", json!(0)),
                ("white_balance", json!(6500)),
                ("f_stop", json!(0)),
                ("f_stop", Value::Null),
            ],
        );
    }
    if let Some(Value::Array(features)) = o.get_mut("features") {
        features
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .for_each(feature);
    }
    if let Some(Value::Object(drawing)) = o.get_mut("drawing") {
        drawing.remove("detail");
    }
    o.retain(|_, v| !empty(v));
}

/// What each entry of a bone's row is.
const BONE: &str = "[name, parent, head, tail, {how it is posed}]; where a posed bone begins is \
                    said if that is not its parent's end";

/// A bone as a row: a rig has dozens, and each said the same six keys.
fn bone(b: &mut Value) {
    let Some(mut map) = b.as_object().cloned() else {
        return;
    };
    let mut row: Vec<Value> = ["name", "parent", "head", "tail"]
        .map(|key| map.remove(key).unwrap_or_default())
        .into();
    // Joined to its parent, it begins where that ends, at rest and posed.
    if map.remove("connected") == Some(json!(true)) {
        map.remove("posed_head");
    }
    if !map.is_empty() {
        row.push(Value::Object(map));
    }
    *b = json!(row);
}

fn near(a: &Value, b: &[f64]) -> bool {
    a.as_array().is_some_and(|a| {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(a, b)| a.as_f64().is_some_and(|a| (a - b).abs() < 1e-6))
    })
}

/// Whether two turns, in degrees, are the same but for rounding.
fn alike(a: &Value, b: &Value) -> bool {
    let Some(b) = b.as_array() else { return false };
    let b: Vec<f64> = b.iter().filter_map(Value::as_f64).collect();
    a.as_array().is_some_and(|a| {
        a.len() == b.len()
            && a.iter()
                .zip(&b)
                .all(|(a, b)| a.as_f64().is_some_and(|a| (a - b).abs() < 1e-3))
    })
}

/// A step of a body's design, without the options it does not use and without
/// the line that changes it, which is the same for every one.
fn feature(f: &mut Fields) {
    f.remove("edit");
    let kept = ["index", "order", "kind", "amount", "amount_is"];
    f.retain(|k, v| {
        let unused = empty(v) || *v == json!(false) || v.as_f64() == Some(0.0);
        kept.contains(&k.as_str()) && !v.is_null() || !unused
    });
}

fn material(m: &mut Fields) {
    if m.get("emission_strength_nits").and_then(Value::as_f64) == Some(0.0) {
        m.remove("emission");
        m.remove("emission_strength_nits");
    }
    leave_out(
        m,
        &[
            ("metallic", json!(0)),
            ("alpha", json!(1)),
            ("transmission", json!(0)),
            ("ior", json!(1.5)),
            ("uses_nodes", json!(false)),
        ],
    );
    m.retain(|_, v| !empty(v));
}

/// What each entry of a row of the short listing is.
const COLUMNS: [&str; 7] = [
    "name",
    "type",
    "location in the world",
    "dimensions",
    "rotation in the world, degrees",
    "parent",
    "state",
];

/// One object of a long list as a row, its empty end left off.
fn row(o: &Value) -> Value {
    let get = |key: &str| o.get(key).cloned().unwrap_or(Value::Null);
    let mut state = Vec::new();
    if o.get("visible") == Some(&json!(false)) {
        state.push("hidden");
    }
    if o.get("selected") == Some(&json!(true)) {
        state.push("selected");
    }
    if o.get("boolean_failed").is_some() {
        state.push("boolean failed");
    }
    let place = match get("world_location") {
        Value::Null => get("location"),
        world => world,
    };
    let mut row = vec![
        get("name"),
        get("type"),
        place,
        get("dimensions"),
        get("world_rotation_degrees"),
        get("parent"),
        json!(state.join(", ")),
    ];
    while row.last().is_some_and(empty) {
        row.pop();
    }
    json!(row)
}

// --- a script's answer ------------------------------------------------------

/// How much of a script's line is said again.
const LINE: usize = 300;
/// Of how many lines something is said, and how many printed ones are.
const NOTES: usize = 30;
const PRINTED: usize = 200;
/// Of how many objects it is said what of them changed.
const CHANGED: usize = 60;

fn in_brief(line: &str, most: usize) -> String {
    match line.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.into(),
    }
}

/// What a script did, and what it could not: what `run_script` gives, and
/// whether a line of it failed.
///
/// Kreate says of each line what became of it. Of one that did what it says
/// there is nothing to say; what the lines came to is in `changes`.
pub fn run(answer: Value) -> (Value, bool) {
    let Value::Object(mut map) = answer else {
        return (answer, false);
    };
    let Some(Value::Array(lines)) = map.remove("lines") else {
        return (Value::Object(map), false);
    };
    let (mut done, mut left) = (0usize, 0usize);
    let mut errors = Vec::new();
    let mut printed = Vec::new();
    let mut notes: Vec<(String, Vec<Value>, String)> = Vec::new();
    let mut materials = Vec::new();
    let mut images = Vec::new();
    for l in &lines {
        let (line, at) = (text_of(l, "line"), l.get("at").unwrap_or(&Value::Null));
        materials.extend(l.get("materials_created").and_then(Value::as_array));
        images.extend(l.get("images_created").and_then(Value::as_array));
        if l.get("ok") == Some(&json!(false)) {
            let why = text_of(l, "error");
            if why.starts_with("skipped") {
                left += 1;
            } else {
                let line = in_brief(line, LINE);
                errors.push(json!({ "line": at, "text": line, "error": why }));
            }
            continue;
        }
        done += 1;
        let result = text_of(l, "result");
        if l.get("printed").is_some() {
            printed.push(result);
            continue;
        }
        // What it said of itself, but for the modes it went through and what
        // it selected, which is how every line does it.
        let said = match l.get("warning").and_then(Value::as_str) {
            Some(warning) => warning,
            None => {
                let said = result.strip_prefix("finished").unwrap_or_default();
                let said = said.strip_prefix(": ").unwrap_or_default();
                said.split(" (").next().unwrap_or_default()
            }
        };
        if said.is_empty() {
            continue;
        }
        match notes.iter_mut().find(|(s, ..)| s == said) {
            Some((_, at_lines, _)) => at_lines.push(at.clone()),
            None => notes.push((said.into(), vec![at.clone()], in_brief(line, LINE))),
        }
    }
    let failed = !errors.is_empty();
    let mut out = Fields::new();
    out.insert("ok".into(), json!(!failed));
    if failed {
        let at = errors[0].get("line").cloned().unwrap_or_default();
        out.insert(
            "fix".into(),
            json!(format!(
                "run_script(fix=[{{\"line\": {at}, \"text\": \"...\"}}]) puts these lines right and \
                 runs the script again from its start, what ran of it undone"
            )),
        );
        out.insert("errors".into(), json!(errors));
    }
    if map.remove("nothing_run").is_none() || !failed {
        out.insert("lines_run".into(), json!(done));
    } else {
        out.insert("nothing_run".into(), json!(true));
    }
    if left > 0 {
        out.insert("lines_left".into(), json!(left));
    }
    if !notes.is_empty() {
        let more = notes.len().saturating_sub(NOTES);
        let mut said: Vec<Value> = notes
            .into_iter()
            .take(NOTES)
            .map(|(said, at, line)| {
                let mut at = at;
                at.dedup();
                let at = if at.len() == 1 {
                    at.remove(0)
                } else {
                    json!(at)
                };
                json!({ "line": at, "text": line, "said": said })
            })
            .collect();
        if more > 0 {
            said.push(json!(format!("… and {more} more")));
        }
        out.insert("notes".into(), json!(said));
    }
    if !printed.is_empty() {
        let more = printed.len().saturating_sub(PRINTED);
        printed.truncate(PRINTED);
        let mut printed: Vec<String> = printed.into_iter().map(str::to_string).collect();
        if more > 0 {
            printed.push(format!("… and {more} more"));
        }
        out.insert("printed".into(), json!(printed));
    }
    for (key, made) in [("materials_created", materials), ("images_created", images)] {
        let made: Vec<&Value> = made.into_iter().flatten().collect();
        if !made.is_empty() {
            out.insert(key.into(), by_uid(&made));
        }
    }
    if let Some(changes) = map.remove("changes") {
        let said = changed(changes);
        // After an error there is enough to read.
        if !(failed && said.is_string()) {
            out.insert("changes".into(), said);
        }
    }
    for (key, value) in map {
        if !empty(&value) {
            out.insert(key, value);
        }
    }
    (Value::Object(out), failed)
}

/// Things made, by name with their uids; as they came where two share a name.
fn by_uid(made: &[&Value]) -> Value {
    let mut out = Fields::new();
    for m in made {
        let uid = m.get("uid").cloned().unwrap_or_default();
        if out.insert(text_of(m, "name").into(), uid).is_some() {
            return json!(made);
        }
    }
    Value::Object(out)
}

/// What was added, removed and changed, or that nothing was.
fn changed(changes: Value) -> Value {
    let Value::Object(mut map) = changes else {
        return changes;
    };
    for key in ["added", "removed"] {
        if let Some(Value::Array(names)) = map.get(key) {
            let brief = names_in_brief(names);
            map.insert(key.into(), brief);
        }
    }
    if let Some(Value::Array(things)) = map.get_mut("changed") {
        for thing in things.iter_mut().filter_map(Value::as_object_mut) {
            // As get_scene gives a turn.
            if let Some(turn) = thing.remove("rotation") {
                thing.insert("rotation_degrees".into(), in_degrees(&turn));
            }
            // From what to what, but for what only a last digit tells apart.
            thing.retain(|_, v| match v.as_array().map(Vec::as_slice) {
                Some([was, is]) => text(was) != text(is),
                _ => true,
            });
        }
        let more = things.len().saturating_sub(CHANGED);
        if more > 0 {
            let rest = by_stem(things[CHANGED..].iter().map(|t| text_of(t, "name")), 20);
            things.truncate(CHANGED);
            things.push(json!(format!("… and {more} more: {rest}")));
        }
    }
    map.retain(|_, v| !empty(v));
    match map.is_empty() {
        true => json!("nothing"),
        false => Value::Object(map),
    }
}

/// Radians, however deep in lists, as degrees.
fn in_degrees(turn: &Value) -> Value {
    match turn {
        Value::Array(all) => all.iter().map(in_degrees).collect(),
        other => other
            .as_f64()
            .map_or(other.clone(), |x| json!(x.to_degrees())),
    }
}

/// What any answer may carry besides its own: what the person did since the
/// last one, and what was asked for before and has come.
const THEIRS: &str = "user_changes_since_your_last_call";
const ARRIVED: &str = "arrived_since_your_last_call";

/// The news an answer carries, in short.
pub fn also(answer: &mut Value) {
    if let Some(Value::Object(theirs)) = answer.get_mut(THEIRS) {
        if let Some(changes) = theirs.remove("changes") {
            theirs.insert("changes".into(), changed(changes));
        }
        if let Some(Value::Array(steps)) = theirs.get_mut("steps") {
            for step in steps {
                *step = json!(without_prefix(step.as_str().unwrap_or_default()));
            }
        }
    }
}

/// The news of an answer without the rest of it.
pub fn news(answer: &Value) -> Value {
    let mut news = Fields::new();
    for key in [THEIRS, ARRIVED] {
        if let Some(said) = answer.get(key) {
            news.insert(key.into(), said.clone());
        }
    }
    Value::Object(news)
}

/// Puts the news of an answer that is not given into the one that is: Kreate
/// tells it once.
pub fn tell_news(answer: &mut Value, news: Value) {
    if let (Value::Object(answer), Value::Object(news)) = (answer, news) {
        for (key, said) in news {
            answer.entry(key).or_insert(said);
        }
    }
}

// --- the operators ----------------------------------------------------------

/// The operators asked for, to read: the line that runs each, what it does and
/// what its parameters are. Not as JSON, of which a third would be quotes and
/// the same four keys.
pub fn operators(mut answer: Value) -> String {
    let news = news(&answer);
    let Some(map) = answer.as_object_mut() else {
        return text(&answer);
    };
    let mut out = Vec::new();
    for told in list(map, "operators") {
        let Some(call) = told.get("call").and_then(Value::as_str) else {
            // One of many: a line that says it all.
            out.push(told.as_str().map_or_else(|| text(told), str::to_string));
            continue;
        };
        let mut said = format!("{call}\n  {}", text_of(told, "does"));
        if let Some(left_out) = told.get("left_out").and_then(Value::as_str) {
            said.push_str(&format!(" What is left out {left_out}."));
        }
        let params = told.get("params").and_then(Value::as_array);
        for param in params.into_iter().flatten().filter_map(Value::as_str) {
            said.push_str(&format!("\n  - {param}"));
        }
        out.push(said);
    }
    let more: Vec<&str> = list(map, "more").iter().filter_map(Value::as_str).collect();
    if !more.is_empty() {
        out.push(format!("Others:\n{}", more.join("\n")));
    }
    if let Some(Value::Object(families)) = map.get("families") {
        for (family, names) in families {
            let names = names.as_str().unwrap_or_default();
            out.push(format!("{family}: {names}"));
        }
    }
    if let Some(note) = map.get("note").and_then(Value::as_str) {
        out.insert(0, note.into());
    }
    if !empty(&news) {
        out.push(fitted(news, MOST, ""));
    }
    out.join("\n")
}

// --- what a search of the libraries found -----------------------------------

/// Things found, without what goes without saying; a licence that is the same
/// for all is said once.
pub fn found(mut answer: Value) -> Value {
    /// So many of the words it is found by.
    const TAGS: usize = 8;
    let Some(map) = answer.as_object_mut() else {
        return answer;
    };
    let licences: Vec<Value> = list(map, "found")
        .iter()
        .map(|f| f.get("licence").cloned().unwrap_or_default())
        .collect();
    let one = licences.first().filter(|l| !empty(l)).cloned();
    let one = one.filter(|one| licences.iter().all(|l| l == one));
    if let Some(Value::Array(found)) = map.get_mut("found") {
        for f in found.iter_mut().filter_map(Value::as_object_mut) {
            if let Some(Value::Array(tags)) = f.get_mut("tags") {
                tags.truncate(TAGS);
                let tags: Vec<&str> = tags.iter().filter_map(Value::as_str).collect();
                let tags = json!(tags.join(" "));
                f.insert("tags".into(), tags);
            }
            leave_out(f, &[("animated", json!(false))]);
            f.retain(|k, v| !empty(v) && !(k == "licence" && one.is_some()));
        }
    }
    if let Some(one) = one {
        map.insert("licence".into(), one);
    }
    answer
}

// --- a mesh, a drawing, the history -----------------------------------------

/// A mesh's vertices and faces as rows, what each entry is said once.
pub fn mesh(mut answer: Value) -> Value {
    let Some(map) = answer.as_object_mut() else {
        return answer;
    };
    let rows = |items: &[Value], keys: &[&str]| -> Value {
        let row = |item: &Value| {
            let index = item.get("index").cloned().unwrap_or_default();
            let mut row = vec![index];
            for key in keys {
                match item.get(*key) {
                    // The position's own numbers, one level less deep.
                    Some(Value::Array(p)) if keys.len() == 1 => row.extend(p.iter().cloned()),
                    other => row.push(other.cloned().unwrap_or_default()),
                }
            }
            json!(row)
        };
        items.iter().map(row).collect()
    };
    let vertices = rows(list(map, "vertices"), &["position"]);
    map.insert("vertices".into(), vertices);
    map.insert("vertices_are".into(), json!("[index, x, y, z]"));
    if map.contains_key("faces") {
        let faces = rows(list(map, "faces"), &["vertices", "normal", "center"]);
        map.insert("faces".into(), faces);
        let what = "[index, [its vertices], [normal], [center]]";
        map.insert("faces_are".into(), json!(what));
    }
    map.remove("units");
    leave_out(map, &[("omitted", json!(0))]);
    answer
}

/// A drawing, its constraints and dimensions said as `draft.constrain` and
/// `draft.dimension` take them.
pub fn drawing(mut answer: Value) -> Value {
    let Some(map) = answer.as_object_mut() else {
        return answer;
    };
    let layer = map.get("current_layer").cloned().unwrap_or_default();
    let layers = list(map, "layers").len();
    if let Some(Value::Array(entities)) = map.get_mut("entities") {
        for entity in entities.iter_mut().filter_map(Value::as_object_mut) {
            leave_out(entity, &[("layer", layer.clone())]);
            if entity.get("type") == Some(&json!("curve")) {
                if let Some(Value::Object(mut curve)) = entity.remove("curve") {
                    entity.remove("type");
                    let kind = curve.remove("type").unwrap_or_default();
                    let kind = kind.as_str().unwrap_or("curve").to_string();
                    entity.insert(kind, Value::Object(curve));
                }
            }
            if entity.get("type") == Some(&json!("dimension")) {
                let refs = list(entity, "refs").iter().map(part).collect::<Vec<_>>();
                entity.insert("refs".into(), json!(refs.join(" ")));
                entity.remove("text_at");
                leave_out(entity, &[("driving", json!(true))]);
            }
            entity.retain(|_, v| !empty(v));
        }
    }
    if let Some(Value::Array(constraints)) = map.get_mut("constraints") {
        for (i, c) in constraints.iter_mut().enumerate() {
            if let Some(said) = c.as_object().and_then(constraint) {
                *c = json!(format!("{i}: {said}"));
            }
        }
    }
    if layers <= 1 {
        map.remove("layers");
        map.remove("current_layer");
    }
    map.retain(|_, v| !empty(v));
    answer
}

/// `[3, "end"]` as a script writes it: `3.end`, and the whole of 3 as `3`.
fn part(r: &Value) -> String {
    match r.as_array().map(Vec::as_slice) {
        Some([id, whole]) if whole == "whole" => id.to_string(),
        Some([id, Value::String(what)]) => format!("{id}.{what}"),
        _ => r.to_string(),
    }
}

/// A constraint as its kind and what it holds, if that is all it is.
fn constraint(c: &Fields) -> Option<String> {
    let kind = c.get("type")?.as_str()?;
    let mut said = kind.to_string();
    for (key, value) in c {
        match (key.as_str(), value) {
            ("type", _) | (_, Value::Null) => {}
            ("a" | "b" | "c", Value::Array(_)) => said.push_str(&format!(" {}", part(value))),
            _ => return None,
        }
    }
    Some(said)
}

/// The history's steps as "12: object.delete()", without their labels.
pub fn history(mut answer: Value) -> Value {
    let Some(map) = answer.as_object_mut() else {
        return answer;
    };
    for key in ["done", "undone"] {
        let steps: Vec<Value> = list(map, key)
            .iter()
            .map(|s| (s.get("step"), without_prefix(text_of(s, "line"))))
            .map(|(step, line)| match step {
                Some(step) => json!(format!("{step}: {line}")),
                None => json!(line),
            })
            .collect();
        map.insert(key.into(), json!(steps));
    }
    // Nothing undone: the last step is where it stands.
    let last = map.get("steps").cloned().unwrap_or_default();
    leave_out(
        map,
        &[
            ("cursor", last),
            ("can_undo", json!(true)),
            ("can_redo", json!(false)),
            ("evicted", json!(0)),
        ],
    );
    map.retain(|_, v| !empty(v));
    answer
}

// --- what is too long -------------------------------------------------------

/// `answer` as text, its longest lists cut at the end until it is no longer
/// than `most`, and said what is missing; `how` says how to ask for it.
pub fn fitted(mut answer: Value, most: usize, how: &str) -> String {
    let mut out = text(&answer);
    let lists = answer.as_object().into_iter().flatten();
    let whole: Vec<(String, usize)> = lists
        .filter_map(|(k, v)| Some((k.clone(), v.as_array()?.len())))
        .collect();
    // The note is counted with the rest: a few rounds, never many.
    for _ in 0..8 {
        let over = out.chars().count().saturating_sub(most);
        let Some(map) = answer.as_object_mut().filter(|_| over > 0) else {
            break;
        };
        let lists = map.iter_mut().filter_map(|(_, v)| match v {
            Value::Array(items) if items.len() > 1 => Some(items),
            _ => None,
        });
        let longest = lists.max_by_key(|items| items.iter().map(length).sum::<usize>());
        let Some(items) = longest else {
            break;
        };
        let mut cut = 0;
        while cut < over + 200 && items.len() > 1 {
            cut += items.pop().map_or(0, |i| length(&i));
        }
        let missing = whole.iter().filter_map(|(key, had)| {
            let left = had - map.get(key)?.as_array()?.len();
            (left > 0).then(|| format!("the last {left} of {had} `{key}`"))
        });
        let missing = missing.collect::<Vec<_>>().join(" and ");
        let note = format!("too long to give whole: without {missing}{how}");
        map.insert("left_out".into(), json!(note));
        out = text(&answer);
    }
    // One thing that is too long by itself.
    if let Some((at, _)) = out.char_indices().nth(most + 200) {
        out.truncate(at);
        out.push_str("… (too long to give whole)");
    }
    out
}

fn length(item: &Value) -> usize {
    text(item).chars().count() + 2
}

#[cfg(test)]
mod tests;
