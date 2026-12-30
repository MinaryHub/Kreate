//! What the assistants at the bridge are told of the operators.
//!
//! An assistant has no menus to look through: this is its manual, and it pays
//! for every word it reads. So a question that a few operators answer gets
//! those in full — the line that runs each, with what its parameters are when
//! they are left out, and a word on every one that its name does not explain —
//! a family gets a line each, and everything at once is a list of names.

use std::collections::HashMap;
use std::sync::OnceLock;

use kreate_ops::operator::{OperatorInfo, OperatorRegistry};
use kreate_reflect::{PropertyDesc, PropertyKind, PropertyValue, Unit};
use serde_json::{json, Value};

mod notes;

/// A filter that leaves no more than these gets them in full.
const IN_FULL: usize = 8;
/// One that leaves more than these gets their names alone.
const LINES: usize = 130;
/// An operator with more parameters than this has its sliders told together.
const MANY: usize = 60;
/// How many a search tells in full, and how many more by a line each.
const BEST: usize = 5;
const MORE: usize = 12;

/// Hidden parameters that are the program's own: it fills them in from its
/// state, or they stand for a gesture. The rest of the hidden ones are hidden
/// because the pointer says them — which region, which corner — and a script,
/// which has no pointer, has to.
fn is_the_programs(d: &PropertyDesc) -> bool {
    d.hidden
        && (d.name.starts_with("aux_")
            || matches!(
                d.name,
                "active_only"
                    | "all_selected"
                    | "also"
                    | "auto_merge"
                    | "autokey"
                    | "data"
                    | "frame_x"
                    | "frame_y"
                    | "join"
                    | "joins"
                    | "key_frame"
                    | "only_selected"
                    | "own_space"
                    | "staged"
                    | "symmetry"
                    | "uid"
            ))
}

/// One thing that a line of a script can call: an operator, or something the
/// application does itself that is written like one.
#[derive(Clone, Copy)]
enum Entry<'a> {
    Operator(&'a OperatorInfo),
    App(&'static kreate_ops::program::Listed),
}

/// Everything there is to call.
fn entries(registry: &OperatorRegistry) -> impl Iterator<Item = Entry<'_>> {
    let app = crate::appcall::LISTING.iter().map(Entry::App);
    registry.iter().map(Entry::Operator).chain(app)
}

impl<'a> Entry<'a> {
    fn id(self) -> &'static str {
        match self {
            Entry::Operator(info) => info.id,
            Entry::App((id, ..)) => id,
        }
    }

    /// What it does, in English.
    fn does(self, texts: &'a Texts) -> &'a str {
        match self {
            Entry::Operator(info) => texts.does(info.id),
            Entry::App((_, does, _)) => does,
        }
    }

    /// The parameters that a script gives.
    fn params(self) -> impl Iterator<Item = &'static PropertyDesc> {
        let schema: &'static [PropertyDesc] = match self {
            Entry::Operator(info) => info.schema,
            Entry::App(_) => &[],
        };
        schema.iter().filter(|d| !is_the_programs(d))
    }

    /// The call, with what each parameter is when a line leaves it out — or by
    /// its name alone where leaving it out leaves it as it is.
    fn call(self, choices: bool) -> String {
        let info = match self {
            Entry::Operator(info) => info,
            Entry::App((id, _, params)) => {
                let names: Vec<&str> = params.iter().map(|(name, _)| *name).collect();
                return format!("{id}({})", names.join(", "));
            }
        };
        let defaults = info.defaults();
        let params: Vec<String> = self
            .params()
            .filter(|d| !self.is_one_of_many(d))
            .map(|d| {
                // What says which of several things the line is about is never
                // read from the document.
                let which = matches!(
                    d.name,
                    "slot" | "index" | "uid" | "body" | "target" | "variable" | "id" | "bone"
                );
                match (defaults.get(d.name), d.kind) {
                    (_, PropertyKind::Enum { variants }) if info.keeps && !which && choices => {
                        format!("{}: {}", d.name, variants.join("|"))
                    }
                    (Some(value), _) if !info.keeps || which => {
                        format!("{}={}", d.name, literal(d, value, choices))
                    }
                    _ => d.name.to_string(),
                }
            })
            .collect();
        format!("{}({})", info.id, params.join(", "))
    }

    /// Whether `d` is one of a hundred sliders, as a person's nose and ears
    /// are: from so much to so much, and nothing to it at zero. Their names
    /// say it, and each with its own line they are longer than an assistant
    /// is shown.
    fn is_one_of_many(self, d: &PropertyDesc) -> bool {
        let Entry::Operator(info) = self else {
            return false;
        };
        info.schema.len() > MANY
            && (d.kind, d.unit) == (PropertyKind::Float, Unit::None)
            && d.max == Some(1.5)
            && info
                .defaults()
                .get(d.name)
                .and_then(PropertyValue::as_float)
                == Some(0.0)
    }

    /// Those, by how far they go: `-1.5 to 1.5, 0 for none: head_width, ...`.
    fn the_many(self) -> Vec<String> {
        let mut by_limits: Vec<(f64, Vec<&str>)> = Vec::new();
        for d in self.params().filter(|d| self.is_one_of_many(d)) {
            let least = d.min.unwrap_or_default();
            match by_limits.iter_mut().find(|(min, _)| *min == least) {
                Some((_, names)) => names.push(d.name),
                None => by_limits.push((least, vec![d.name])),
            }
        }
        let line = |(min, names): (f64, Vec<&str>)| {
            format!(
                "and {} to 1.5, 0 for none: {}",
                number(min),
                names.join(", ")
            )
        };
        by_limits.into_iter().map(line).collect()
    }

    /// All there is to say of it, its parameters' texts to about `most` letters.
    fn in_full(self, texts: &Texts, most: usize) -> Value {
        let mut out = json!({
            "id": self.id(),
            "does": self.does(texts),
            "call": format!("kreate.ops.{}", self.call(false)),
        });
        let params: Vec<String> = match self {
            Entry::App((_, _, params)) => {
                let said = |(name, doc): &(&str, &str)| format!("{name}: {doc}");
                params.iter().map(said).collect()
            }
            Entry::Operator(info) => {
                if info.keeps {
                    out["left_out"] = json!("stays as it is");
                }
                let alone = self.params().filter(|d| !self.is_one_of_many(d));
                let told = alone.filter_map(|d| said_of(d, most));
                told.chain(self.the_many()).collect()
            }
        };
        if !params.is_empty() {
            out["params"] = json!(params);
        }
        out
    }

    /// The call on a line of its own, choices in it, with a few words on what
    /// it does when `told`.
    fn in_a_line(self, texts: &Texts, told: bool) -> String {
        let call = self.call(true);
        match told {
            true => format!("{call} - {}", shortened(self.does(texts), 90)),
            false => call,
        }
    }
}

/// A value as a script writes it, an angle in degrees and a choice — with
/// `choices` — as all there are of them, the one that is meant when none is
/// given first.
fn literal(d: &PropertyDesc, value: &PropertyValue, choices: bool) -> String {
    let list = |v: &[f64]| v.iter().map(|x| number(*x)).collect::<Vec<_>>().join(", ");
    match (value, d.kind) {
        (PropertyValue::Enum(i), PropertyKind::Enum { variants }) => {
            let default = variants.get(*i as usize).copied().unwrap_or_default();
            if !choices {
                return format!("'{default}'");
            }
            let others = variants.iter().filter(|v| **v != default);
            let all: Vec<&str> = std::iter::once(default).chain(others.copied()).collect();
            all.join("|")
        }
        (PropertyValue::Bool(b), _) => if *b { "True" } else { "False" }.to_string(),
        (PropertyValue::Float(x), _) if d.unit == Unit::Angle && *x != 0.0 => {
            let degrees = (x.to_degrees() * 1000.0).round() / 1000.0;
            format!("{degrees}deg")
        }
        (PropertyValue::Float(x), _) => number(*x),
        (PropertyValue::Vec3(v), _) => format!("({})", list(v)),
        (PropertyValue::Floats(v), _) => format!("[{}]", list(v)),
        (PropertyValue::Text(t), _) if !t.contains(['\'', '\\', '\n']) => format!("'{t}'"),
        (value, _) => d.script_value(value),
    }
}

/// A number in as few figures as say it: 0.1 for the single that is nearest to
/// it, and 2 for 2.0.
fn number(x: f64) -> String {
    let single = x as f32;
    match f64::from(single) == x {
        true => single.to_string(),
        false => x.to_string(),
    }
}

/// What there is to say of a parameter that its name and its default do not:
/// `size (m, from 0.0001): Overall size…`. `None` for nothing.
fn said_of(d: &PropertyDesc, most: usize) -> Option<String> {
    let limits = match (d.min, d.max) {
        (Some(min), Some(max)) => format!("{} to {}", number(min), number(max)),
        (None, Some(max)) => format!("up to {}", number(max)),
        (Some(min), None) if min != 0.0 && min != 1.0 => format!("from {}", number(min)),
        _ => String::new(),
    };
    let kind = match (d.kind, d.unit) {
        (PropertyKind::Enum { variants }, _) => variants.join("|"),
        (_, Unit::Measure) => "m or rad".into(),
        (_, Unit::Length) => "m".into(),
        (_, Unit::Angle) => "rad".into(),
        _ => String::new(),
    };
    let doc = shortened(&plain(d.doc), most);
    // Lengths are in metres and angles in radians everywhere: no news.
    let plain_from_its_name = matches!(d.unit, Unit::Length | Unit::Angle);
    if doc.is_empty() && limits.is_empty() && (kind.is_empty() || plain_from_its_name) {
        return None;
    }
    let facts: Vec<String> = [kind, limits]
        .into_iter()
        .filter(|f| !f.is_empty())
        .collect();
    let facts = match facts.is_empty() {
        true => String::new(),
        false => format!(" ({})", facts.join(", ")),
    };
    let doc = match doc.is_empty() {
        true => doc,
        false => format!(": {doc}"),
    };
    Some(format!("{}{facts}{doc}", d.name))
}

/// A parameter's comment without what is there for whoever reads the source:
/// the sentences that send the reader to some other place in it, and the ones
/// after the first that say why it is so and not as it is elsewhere.
fn plain(doc: &str) -> String {
    let for_the_source =
        |s: &str| s.contains("[`") || s.contains("::") || s.contains('§') || s.starts_with("See ");
    let reasons = ["Blender", "Fusion", "panel", "document state"];
    let kept = |(i, s): &(usize, &str)| {
        !for_the_source(s) && (*i == 0 || !reasons.iter().any(|r| s.contains(r)))
    };
    sentences(doc)
        .into_iter()
        .enumerate()
        .filter(kept)
        .map(|(_, s)| s)
        .collect::<Vec<_>>()
        .join(" ")
        .replace("**", "")
        .replace('`', "")
}

/// The sentences of a text, each with its full stop.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = rest
            .match_indices(". ")
            .map(|(at, _)| at + 1)
            // Not the stop of `e.g.` or of `x, y.`: what follows a sentence
            // starts with a capital letter.
            .find(|at| {
                let next = rest[*at..].trim_start().chars().next();
                next.is_some_and(|c| !c.is_lowercase()) && !rest[..*at].ends_with("e.g.")
            })
            .unwrap_or(rest.len());
        out.push(rest[..end].trim());
        rest = rest[end..].trim_start();
    }
    out
}

/// As many whole sentences as fit in about `most` letters, and never none.
fn shortened(text: &str, most: usize) -> String {
    let mut out = String::new();
    for sentence in sentences(text) {
        if !out.is_empty() && out.chars().count() + sentence.chars().count() > most {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(sentence);
    }
    // A first sentence that is long by itself: to the last word that fits.
    if out.chars().count() > most + most / 2 {
        let cut: String = out.chars().take(most).collect();
        let at = cut.rfind(' ').unwrap_or(cut.len());
        out = format!("{}…", cut[..at].trim_end_matches([',', ';', ':', ' ']));
    }
    out
}

// --- the texts, in every language --------------------------------------------

/// What the operators are called and said to do.
struct Texts(HashMap<&'static str, Text>);

/// One operator's, in small letters for what a word is looked for in.
#[derive(Default)]
struct Text {
    does: String,
    names: Vec<String>,
    said: Vec<String>,
}

impl Texts {
    fn does(&self, id: &str) -> &str {
        self.0.get(id).map_or("", |t| &t.does)
    }

    fn read(ids: &[&'static str]) -> Self {
        let catalogs = ["en-US", "ko-KR"].map(crate::shell::load_catalog);
        let texts = |key: &str| -> Vec<String> {
            let there = catalogs.iter().filter(|c| c.has(key));
            there.map(|c| c.get(key).to_string()).collect()
        };
        let small = |all: &[String]| all.iter().map(|t| t.to_lowercase()).collect();
        let one = |id: &'static str| {
            let names = texts(&kreate_ui::command_info::name_key(id));
            let mut said = texts(&kreate_ui::command_info::description_key(id));
            said.extend(notes::of(id).map(str::to_string));
            let text = Text {
                does: said.first().cloned().unwrap_or_default(),
                names: small(&names),
                said: small(&said),
            };
            (id, text)
        };
        Texts(ids.iter().map(|id| one(id)).collect())
    }
}

static TEXTS: OnceLock<Texts> = OnceLock::new();

fn texts(registry: &OperatorRegistry) -> &'static Texts {
    TEXTS.get_or_init(|| {
        let ids: Vec<_> = registry.iter().map(|i| i.id).collect();
        Texts::read(&ids)
    })
}

// --- the answers ---------------------------------------------------------------

/// What the bridge is asked: by words (`search`), or by a part of the ids
/// (`filter`), or neither for all there are.
///
/// The first to ask waits for the texts of every operator to be read, most of a
/// second in a debug build: not a question for the window's own thread.
pub fn asked(registry: &OperatorRegistry, params: &Value) -> Value {
    let text = |name: &str| params.get(name).and_then(Value::as_str).unwrap_or("");
    match text("search").trim() {
        "" => listing(registry, text("filter")),
        words => search(registry, words),
    }
}

/// The operators with `filter` in their id.
pub fn listing(registry: &OperatorRegistry, filter: &str) -> Value {
    let filter = filter.trim();
    let filter = filter.strip_prefix("kreate.ops.").unwrap_or(filter);
    let texts = texts(registry);
    // Asked for by its whole name: that one, and not those that have it in
    // theirs.
    let exact: Vec<Entry> = entries(registry).filter(|e| e.id() == filter).collect();
    let found = match exact.is_empty() {
        false => exact,
        true => entries(registry)
            .filter(|e| e.id().contains(filter))
            .collect(),
    };
    match found.len() {
        0 => search(registry, filter),
        1..=IN_FULL => {
            let most = if found.len() <= 2 { 360 } else { 120 };
            let all: Vec<_> = found.iter().map(|e| e.in_full(texts, most)).collect();
            json!({ "operators": all })
        }
        n if n <= LINES => {
            let all: Vec<_> = found.iter().map(|e| e.in_a_line(texts, false)).collect();
            json!({
                "operators": all,
                "note": "of a|b|c the first is the default; what has no = stays as it is when left out; a whole id as the filter says what each parameter is",
            })
        }
        n => {
            let mut families: Vec<(&str, Vec<&str>)> = Vec::new();
            let mut all: Vec<&str> = found.iter().map(|e| e.id()).collect();
            all.sort_unstable();
            for id in all {
                let (family, name) = id.split_once('.').unwrap_or((id, ""));
                match families.last_mut() {
                    Some((last, names)) if *last == family => names.push(name),
                    _ => families.push((family, vec![name])),
                }
            }
            let families: serde_json::Map<String, Value> = families
                .into_iter()
                .map(|(family, names)| (family.to_string(), json!(names.join(" "))))
                .collect();
            json!({
                "families": families,
                "matched": n,
                "note": "names only: search= finds by what is wanted, filter=\"mesh.\" gives a family's calls, filter=\"mesh.bevel\" everything about one",
            })
        }
    }
}

/// The operators that answer to `words` — in their ids, their names and
/// descriptions in English and in Korean, their parameters and their choices —
/// best first: "구멍", "round the edges" and "fillet" all find their way.
pub fn search(registry: &OperatorRegistry, words: &str) -> Value {
    let texts = texts(registry);
    let found = ranked(registry, texts, words);
    let best = found.first().map_or(0.0, |(score, _)| *score);
    let in_full = found
        .iter()
        .take(BEST)
        .take_while(|(score, _)| *score >= best * 0.5)
        .count();
    let full: Vec<_> = found[..in_full]
        .iter()
        .map(|(_, e)| e.in_full(texts, 120))
        .collect();
    let more: Vec<_> = found[in_full..]
        .iter()
        .take(MORE)
        .map(|(_, e)| e.in_a_line(texts, true))
        .collect();
    let mut out = json!({ "operators": full, "matched": found.len() });
    if !more.is_empty() {
        out["more"] = json!(more);
    }
    if found.is_empty() {
        out["note"] = json!("nothing by these words: try others, or no filter for every name");
    }
    out
}

/// What something is called elsewhere, or in speaking, and what it is here.
const ALSO: [(&str, &str); 35] = [
    ("fillet", "round"),
    ("chamfer", "bevel"),
    ("subtract", "boolean"),
    ("difference", "boolean"),
    ("union", "boolean"),
    ("cut", "boolean"),
    ("move", "translate"),
    ("resize", "scale"),
    ("size", "dimensions"),
    ("copy", "duplicate"),
    ("clone", "duplicate"),
    ("combine", "join"),
    ("tube", "sweep"),
    ("pipe", "sweep"),
    ("wire", "sweep"),
    ("vase", "lathe"),
    ("bottle", "lathe"),
    ("spin", "lathe"),
    ("color", "material"),
    ("colour", "material"),
    ("texture", "image"),
    ("hdri", "world"),
    ("sky", "world"),
    ("background", "world"),
    ("lamp", "light"),
    ("folder", "collection"),
    ("animate", "keyframe"),
    ("skeleton", "armature"),
    ("rig", "armature"),
    ("bones", "armature"),
    ("morph", "shape_key"),
    ("aim", "look_at"),
    ("kinematics", "ik"),
    ("cad", "feature"),
    ("smooth", "subdivide"),
];

/// Words that hold a sentence together, and are in half of the texts by chance.
const SAYS_NOTHING: [&str; 26] = [
    "a",
    "an",
    "and",
    "another",
    "as",
    "at",
    "between",
    "by",
    "do",
    "each",
    "for",
    "from",
    "how",
    "i",
    "in",
    "into",
    "is",
    "it",
    "of",
    "on",
    "one",
    "or",
    "something",
    "the",
    "to",
    "with",
];

/// A word and the forms of it that a text may have it in, less of them than a
/// dictionary would give: without its ending.
fn forms(word: &str) -> Vec<String> {
    let mut out = vec![word.to_string()];
    let endings: &[&str] = match word.is_ascii() {
        true => &["ing", "es", "ed", "s"],
        // What Korean puts after a noun.
        false => &[
            "으로", "에서", "을", "를", "이", "가", "은", "는", "에", "의", "로", "와", "과", "도",
        ],
    };
    let least = if word.is_ascii() { 3 } else { 1 };
    for ending in endings {
        if let Some(stem) = word.strip_suffix(ending) {
            if stem.chars().count() >= least {
                out.push(stem.to_string());
            }
        }
    }
    out
}

/// How well an entry answers to one form of a word.
fn strength(e: Entry, texts: &Texts, word: &str) -> f64 {
    const NONE: &Text = &Text {
        does: String::new(),
        names: Vec::new(),
        said: Vec::new(),
    };
    let id = e.id();
    let text = texts.0.get(id).unwrap_or(NONE);
    let whole = |t: &str| t.split(|c: char| !c.is_alphanumeric()).any(|w| w == word);
    let mut best: f64 = 0.0;
    let mut has = |found: bool, strength: f64| {
        if found {
            best = best.max(strength);
        }
    };
    has(whole(id), 6.0);
    has(text.names.iter().any(|n| whole(n)), 5.0);
    has(id.contains(word), 4.0);
    has(text.names.iter().any(|n| n.contains(word)), 4.0);
    has(text.said.iter().any(|d| whole(d)), 2.5);
    has(text.said.iter().any(|d| d.contains(word)), 2.0);
    if let Entry::App((_, does, _)) = e {
        has(does.to_lowercase().contains(word), 2.0);
    }
    for d in e.params() {
        has(d.name == word, 3.5);
        has(whole(d.name), 1.5);
        if let PropertyKind::Enum { variants } = d.kind {
            has(variants.iter().any(|v| *v == word || whole(v)), 3.0);
        }
    }
    best
}

fn ranked<'r>(registry: &'r OperatorRegistry, texts: &Texts, words: &str) -> Vec<(f64, Entry<'r>)> {
    let asked = words.trim().to_lowercase();
    let asked = asked.strip_prefix("kreate.ops.").unwrap_or(&asked);
    let apart = |c: char| c.is_whitespace() || matches!(c, ',' | '/' | '(' | ')' | '"' | '\'');
    let every: Vec<&str> = asked.split(apart).filter(|w| !w.is_empty()).collect();
    let telling: Vec<&str> = every
        .iter()
        .copied()
        .filter(|w| !SAYS_NOTHING.contains(w))
        .collect();
    let words = if telling.is_empty() { every } else { telling };
    let all: Vec<Entry> = entries(registry).collect();
    let mut scores = vec![0.0; all.len()];
    let mut said = vec![0usize; all.len()];
    for word in &words {
        let forms = forms(word);
        let also = ALSO.iter().filter(|(a, _)| forms.iter().any(|f| f == a));
        let also: Vec<&str> = also.map(|(_, here)| *here).collect();
        let of = |e: &Entry| {
            let plain = forms.iter().map(|f| strength(*e, texts, f));
            let other = also.iter().map(|w| strength(*e, texts, w) * 0.5);
            plain.chain(other).fold(0.0, f64::max)
        };
        let strengths: Vec<f64> = all.iter().map(of).collect();
        let having = strengths.iter().filter(|s| **s > 0.0).count();
        // A word that many answer to tells little: `the`, `object`, `add`.
        let weight = (all.len() as f64 / having.max(1) as f64).ln().max(0.05);
        for (i, s) in strengths.iter().enumerate() {
            scores[i] += s * weight;
            said[i] += usize::from(*s > 0.0);
        }
    }
    let mut found: Vec<(f64, Entry)> = all
        .into_iter()
        .zip(scores)
        .zip(said)
        .filter(|((_, score), _)| *score > 0.0)
        // Those that answer to every word before those that answer to one of
        // them, however well.
        .map(|((e, score), said)| (score * said as f64 / words.len() as f64, e))
        .collect();
    for (score, e) in &mut found {
        if e.id() == asked {
            *score = f64::MAX;
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id().cmp(b.1.id())));
    let least = found.first().map_or(0.0, |(best, _)| best.min(1e6) * 0.2);
    found.retain(|(score, _)| *score >= least);
    found
}

#[cfg(test)]
mod tests;
