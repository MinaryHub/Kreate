//! What a line says besides its operator's own parameters: which objects it
//! acts on, and of the one it makes its name, its place, what it is made of
//! and what it hangs from.
//!
//! A part of a model was four lines — made, sized, named, painted — and each
//! acted on whatever was active by the time it ran. Said in one line, they are
//! still the same steps of the history, done to what that line made:
//!
//! ```text
//! object.add_text(text="EXIT", name="Sign", location=(0, 0, 2.2), material="Red")
//! ```

use super::{
    did_you_mean, fill_in, in_brackets, parse_value, read_value, split_args, wrong, Raw,
    ScriptError, PREFIX,
};
use crate::history::History;
use crate::operator::{Context, OpResult, OperatorInfo, OperatorRegistry};
use crate::program::{Listed, Value};
use kreate_reflect::{DatablockKind, PropertyDesc, PropertyKind, PropertyMap, PropertyValue, Uid};
use kreate_scene::{material_library, Document, ObjectId};
use std::collections::HashSet;

/// What can be said of an object as it is made, in the order it is done, each
/// with the operator and the parameter of it that does it.
const SAID_OF_IT: [(&str, &str, &str); 10] = [
    ("location", "object.set_transform", "location"),
    ("rotation", "object.set_transform", "rotation"),
    ("scale", "object.set_transform", "scale"),
    ("dimensions", "object.set_dimensions", "dimensions"),
    // A name, or a place: see `read_said`.
    ("look_at", "object.look_at", "target"),
    ("fit", "object.look_at", "fit"),
    ("material", "material.link", "uid"),
    ("parent", "object.parent_one", "parent"),
    ("collection", "object.move_to_collection", "collection"),
    ("name", "object.rename", "name"),
];

/// What an operator makes, for a line to say something of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Makes {
    /// New objects.
    New,
    /// The active object anew, out of all that are selected.
    Active,
    /// A new object out of the one being edited, which stays the active one.
    Aside,
}

fn makes(id: &str) -> Option<Makes> {
    Some(match id {
        "object.boolean" | "object.join" => Makes::Active,
        "mesh.separate" => Makes::Aside,
        "curve.path3d"
        | "draft.new"
        | "feature.extrude"
        | "feature.loft"
        | "feature.revolve"
        | "feature.sheet_metal"
        | "feature.sweep"
        | "object.duplicate"
        | "object.import"
        | "object.link_library"
        | "object.loft"
        | "object.sweep_along"
        | "sketch.make_solid"
        | "sketch.new" => Makes::New,
        _ if id.starts_with("object.add_") => Makes::New,
        _ => return None,
    })
}

/// Whether `id` acts on the active object alone, where several may be named:
/// `objects=[...]` is then a line for each of them, and not one for the last.
fn one_at_a_time(id: &str) -> bool {
    matches!(
        id,
        "anim.keyframe_delete_property"
            | "anim.keyframe_insert_property"
            | "camera.set_properties"
            | "curve.set"
            | "curve.spline_set"
            | "curve.to_mesh"
            | "feature.to_mesh"
            | "geo.enable"
            | "light.set_profile"
            | "light.set_properties"
            | "material.add_slot"
            | "material.link"
            | "material.remove_slot"
            | "material.set_image"
            | "material.set_properties"
            | "material.use_nodes"
            | "mesh.bake_textures"
            | "mesh.repair_manifold"
            | "object.add_hairstyle"
            | "object.align"
            | "object.arch_set"
            | "object.follow_path_set"
            | "object.hole"
            | "object.human_set"
            | "object.rename"
            | "object.set_dimensions"
            | "object.set_engineering"
            | "object.shape_key_add"
            | "object.shape_key_remove"
            | "object.shape_key_set"
            | "object.vertex_group_add"
            | "object.vertex_group_remove"
            | "object.vertex_weights_mirror"
            | "object.vertex_weights_set"
            | "object.vertex_weights_smooth"
            | "paint.fill_vertex_color"
            | "paint.new_texture"
            | "physics.particles_add"
            | "physics.particles_remove"
            | "physics.particles_set"
            | "pose.clear_transform"
            | "sculpt.displace_image"
            | "sculpt.quad_remesh"
            | "sculpt.voxel_remesh"
    ) || id.starts_with("object.modifier_")
}

/// Makes a material on no object, and which slot it is for: naming objects
/// says whose.
const MAKES_MATERIAL: &str = "material.new";

/// What can be said of what `id` makes.
fn said_of(id: &str) -> impl Iterator<Item = &'static (&'static str, &'static str, &'static str)> {
    let makes = makes(id);
    SAID_OF_IT.iter().filter(move |(name, ..)| match makes {
        None => false,
        // One being edited cannot be left for another to be moved or painted.
        Some(Makes::Aside) => matches!(*name, "name" | "parent"),
        Some(_) => true,
    })
}

/// What a parameter is called by whoever has not looked it up, or has another
/// program's name for it: the first of the names after it that the line takes
/// is the one meant. Only words that mean the same.
const OTHERWISE: [(&str, &[&str]); 30] = [
    ("angles", &["rotation"]),
    ("at", &["location"]),
    ("base_color", &["color"]),
    ("bone_name", &["bone"]),
    ("by", &["translation"]),
    ("center", &["centre"]),
    ("centered", &["centred"]),
    ("centre", &["center"]),
    ("colour", &["color"]),
    ("delta", &["translation"]),
    ("emission_color", &["emission"]),
    ("end", &["frame_end"]),
    ("file", &["path"]),
    ("filename", &["path"]),
    ("filepath", &["path"]),
    ("frame_end", &["end"]),
    ("frame_start", &["start"]),
    ("kind", &["shape"]),
    ("metalness", &["metallic"]),
    ("new_name", &["name"]),
    ("offset", &["translation"]),
    ("opacity", &["alpha"]),
    ("pos", &["location"]),
    ("position", &["location"]),
    ("rot", &["rotation"]),
    ("shape", &["kind"]),
    ("start", &["frame_start"]),
    ("type", &["kind", "shape"]),
    ("vertex_group", &["group"]),
    ("vertex_weight", &["weight"]),
];

/// Where an argument goes.
enum Goes<'a> {
    /// To the operator, for this parameter of its.
    Own(&'a PropertyDesc),
    /// It names the objects the line acts on.
    Objects,
    /// It is said of the object that is made.
    Said(&'static str, &'a PropertyDesc),
    /// To the modifier that is added, by the operator that sets one.
    Modifier(&'a OperatorInfo, &'a PropertyDesc),
    /// To the modifier that is added, of a kind that is not known yet.
    SomeModifier,
}

/// One call's operator, with what its arguments say about each other.
struct Call<'a> {
    registry: &'a OperatorRegistry,
    info: Option<&'a OperatorInfo>,
    /// What sets the modifier it adds, once the kind is known.
    setter: Option<&'a OperatorInfo>,
    /// `target` is among the arguments: for the few operators that call what
    /// they work with `object`, that is it, and `object` is what every other
    /// line means by it.
    has_target: bool,
}

const ADDS_MODIFIER: &str = "object.modifier_add";
const SETS_MODIFIER: &str = "object.modifier_set_";

fn param<'a>(info: &'a OperatorInfo, name: &str) -> Option<&'a PropertyDesc> {
    info.schema.iter().find(|d| d.name == name)
}

impl<'a> Call<'a> {
    fn of<'n>(
        registry: &'a OperatorRegistry,
        info: Option<&'a OperatorInfo>,
        args: impl Iterator<Item = (&'n str, Option<&'n str>)>,
    ) -> Self {
        let adds = info.filter(|i| i.id == ADDS_MODIFIER);
        // Left out, it is the first kind there is.
        let mut kind = Some("0");
        let mut has_target = false;
        for (name, raw) in args {
            match name {
                "kind" | "type" => kind = raw,
                "target" => has_target = true,
                _ => {}
            }
        }
        let setter = adds.zip(kind).and_then(|(adds, kind)| {
            let desc = param(adds, "kind")?;
            match (read_value(desc, "kind", kind).ok()?, &desc.kind) {
                (PropertyValue::Enum(i), PropertyKind::Enum { variants }) => {
                    registry.get(&format!("{SETS_MODIFIER}{}", variants.get(i as usize)?))
                }
                _ => None,
            }
        });
        Self {
            registry,
            info,
            setter,
            has_target,
        }
    }

    fn id(&self) -> &'static str {
        self.info.map_or("", |i| i.id)
    }

    fn goes(&self, name: &str) -> Option<Goes<'a>> {
        self.takes(name).or_else(|| {
            let (_, here) = OTHERWISE.iter().find(|(other, _)| *other == name)?;
            here.iter().find_map(|name| self.takes(name))
        })
    }

    fn takes(&self, name: &str) -> Option<Goes<'a>> {
        let sets = self.info.filter(|i| i.id.starts_with(SETS_MODIFIER));
        if self.has_target {
            match (name, sets.and_then(|i| param(i, "object"))) {
                ("target", Some(desc)) => return Some(Goes::Own(desc)),
                ("object", Some(_)) => return Some(Goes::Objects),
                _ => {}
            }
        }
        if let Some(desc) = self.info.and_then(|i| param(i, name)) {
            return Some(Goes::Own(desc));
        }
        if matches!(name, "object" | "objects") {
            return Some(Goes::Objects);
        }
        if self.id() == ADDS_MODIFIER {
            let name = if name == "target" { "object" } else { name };
            return match self.setter {
                Some(setter) => {
                    let desc = param(setter, name).filter(|_| name != "index")?;
                    Some(Goes::Modifier(setter, desc))
                }
                None => {
                    let mut all = self.registry.iter();
                    all.any(|i| i.id.starts_with(SETS_MODIFIER) && param(i, name).is_some())
                        .then_some(Goes::SomeModifier)
                }
            };
        }
        let (said, by, of_it) = said_of(self.id()).find(|(n, ..)| *n == name)?;
        Some(Goes::Said(said, param(self.registry.get(by)?, of_it)?))
    }

    /// There is no parameter `name`, with all that there are.
    fn unknown(&self, name: &str) -> ScriptError {
        let own = self.info.map_or(&[][..], |i| i.schema);
        let own = own.iter().filter(|d| !d.hidden).map(|d| d.name);
        let set = self.setter.map_or(&[][..], |i| i.schema);
        let set = set.iter().map(|d| match d.name {
            "object" => "target",
            name => name,
        });
        let mut takes: Vec<&str> = own.clone().collect();
        takes.extend(set.filter(|n| *n != "index"));
        for (said, ..) in said_of(self.id()) {
            if !takes.contains(said) {
                takes.push(said);
            }
        }
        let mut e = ScriptError::unknown_parameter(self.id(), name, takes.into_iter());
        if let ScriptError::UnknownParameter { near, .. } = &mut e {
            if matches!(name, "name" | "names" | "obj" | "target" | "object_name") {
                near.push_str("; object=\"Name\" says which object a line acts on");
            }
        }
        e
    }
}

/// The objects a value names: one by its name or its uid, or several in a
/// list.
fn named(name: &str, raw: &str) -> Result<Vec<Value>, ScriptError> {
    let one = |raw: &str| match parse_value(raw) {
        Ok(Raw::Text(t)) => Some(Value::Text(t)),
        Ok(Raw::Int(i)) => u64::try_from(i).ok().map(Value::Uid),
        _ => None,
    };
    let items = match in_brackets(raw) {
        Some(inner) => split_args(inner)?,
        None => vec![raw],
    };
    let found: Option<Vec<Value>> = items.into_iter().map(one).collect();
    match found {
        // Nothing named is not "whatever is selected": the line would delete
        // that instead.
        Some(found) if found.is_empty() => Err(ScriptError::Operator(format!(
            "`{name}` names no object: the list is empty"
        ))),
        Some(found) => Ok(found),
        None => {
            let mut e = wrong(name, "an object's name in quotes, or a list of them");
            if let ScriptError::WrongType { got, .. } = &mut e {
                *got = raw.chars().take(60).collect();
            }
            Err(e)
        }
    }
}

/// What is said of an object that is made: as the parameter it is for reads
/// it, but that a place may be given to look at, or several things, and not
/// only a name.
fn read_said(
    name: &'static str,
    desc: &PropertyDesc,
    raw: &str,
    registry: &OperatorRegistry,
) -> Result<PropertyValue, ScriptError> {
    if name == "look_at" && in_brackets(raw).is_some() {
        let names = named(name, raw).unwrap_or_default();
        let names = names.iter().map(|n| match n {
            Value::Text(name) => Some(name.as_str()),
            _ => None,
        });
        let names: Option<Vec<&str>> = names.collect();
        if let Some(names) = names.filter(|n| !n.is_empty()) {
            return Ok(PropertyValue::Text(names.join(", ")));
        }
        if let Some(place) = registry
            .get("object.look_at")
            .and_then(|i| param(i, "point"))
        {
            return read_value(place, name, raw);
        }
    }
    read_value(desc, name, raw)
}

/// What there is wrong with one call's arguments, as far as it can be told
/// before its script runs: each with its value when that is known already.
/// `listed` is a call the application answers itself.
pub(crate) fn check_call(
    registry: &OperatorRegistry,
    info: Option<&OperatorInfo>,
    listed: Option<&Listed>,
    args: &[(&str, Option<String>)],
) -> Vec<ScriptError> {
    if let (None, Some((id, _, params))) = (info, listed) {
        let known = |name: &str| {
            matches!(name, "object" | "objects") || params.iter().any(|(p, _)| *p == name)
        };
        let unknown = args.iter().filter(|(name, _)| !known(name));
        let takes = || params.iter().map(|(p, _)| *p);
        return unknown
            .map(|(name, _)| ScriptError::unknown_parameter(id, name, takes()))
            .collect();
    }
    if info.is_none() {
        return Vec::new();
    }
    let call = Call::of(
        registry,
        info,
        args.iter().map(|(n, raw)| (*n, raw.as_deref())),
    );
    let mut wrong = Vec::new();
    for (name, raw) in args {
        let raw = raw.as_deref();
        let done = match (call.goes(name), raw) {
            (None, _) => Err(call.unknown(name)),
            (Some(Goes::Own(_)), Some(raw)) if call.id() == SELECT && *name == "name" => {
                named(name, raw).map(|_| ())
            }
            (Some(Goes::Own(desc) | Goes::Modifier(_, desc)), Some(raw)) => {
                read_value(desc, name, raw).map(|_| ())
            }
            (Some(Goes::Objects), Some(raw)) => named(name, raw).map(|_| ()),
            (Some(Goes::Said(said, desc)), Some(raw)) => {
                read_said(said, desc, raw, registry).map(|_| ())
            }
            _ => Ok(()),
        };
        wrong.extend(done.err());
    }
    wrong
}

const SELECT: &str = "object.select";

/// A line told apart.
#[derive(Clone)]
pub struct Apart {
    /// The line with what is its operator's own, and nothing else.
    pub line: String,
    /// The objects it names, the one to be the active one last.
    pub objects: Vec<Value>,
    makes: Option<Makes>,
    /// What it says of the object it makes, by the names of [`SAID_OF_IT`].
    said: PropertyMap,
    /// What it says of the modifier it adds, and the operator that does it.
    modifier: Option<(&'static str, PropertyMap)>,
}

/// Tells a line apart: what is for its operator, and what is for whoever runs
/// it to do before and after.
///
/// Every operator acts on the selection, so a script said `object.select`
/// before nearly every line; `object="Name"` is that line folded into the one
/// after it. An operator with an `object` parameter of its own keeps it (a
/// sketch on a face names the part that way). A line that cannot be read is
/// left as it is: the ordinary parse says why.
pub fn take_apart(registry: &OperatorRegistry, line: &str) -> Result<Apart, ScriptError> {
    let line = crate::program::without_comment(line).trim();
    let mut apart = Apart {
        line: line.to_string(),
        objects: Vec::new(),
        makes: None,
        said: PropertyMap::new(),
        modifier: None,
    };
    let body = line.strip_prefix(PREFIX).unwrap_or(line);
    let (Some(open), true) = (body.find('('), body.ends_with(')')) else {
        return Ok(apart);
    };
    let id = body[..open].trim();
    let Ok(args) = split_args(&body[open + 1..body.len() - 1]) else {
        return Ok(apart);
    };
    let pairs: Vec<Option<(&str, &str)>> = args
        .iter()
        .map(|arg| arg.split_once('=').map(|(n, raw)| (n.trim(), raw.trim())))
        .collect();
    let info = registry.get(id);
    let known = pairs.iter().flatten().map(|(n, raw)| (*n, Some(*raw)));
    let call = Call::of(registry, info, known);
    let mut kept: Vec<String> = Vec::new();
    for (arg, pair) in args.iter().zip(&pairs) {
        let Some((name, raw)) = *pair else {
            kept.push(arg.to_string());
            continue;
        };
        match call.goes(name) {
            Some(Goes::Objects) => apart.objects = named(name, raw)?,
            // Several to select are named as one is.
            Some(Goes::Own(_)) if id == SELECT && name == "name" => {
                apart.objects = named(name, raw)?;
            }
            Some(Goes::Own(desc)) => kept.push(format!("{}={raw}", desc.name)),
            Some(Goes::Said(said, desc)) => {
                apart.said.set(said, read_said(said, desc, raw, registry)?);
            }
            Some(Goes::Modifier(setter, desc)) => {
                let (_, set) = apart
                    .modifier
                    .get_or_insert_with(|| (setter.id, PropertyMap::new()));
                set.set(desc.name, read_value(desc, name, raw)?);
            }
            Some(Goes::SomeModifier) | None if info.is_some() => return Err(call.unknown(name)),
            _ => kept.push(arg.to_string()),
        }
    }
    // What a select names is what it selects, and not what it acts on.
    if id == SELECT && !apart.objects.is_empty() {
        let mut names: Vec<String> = apart.objects.drain(..).map(|n| n.display()).collect();
        let last = names.pop().unwrap_or_default();
        kept.insert(0, format!("name={}", crate::program::quote(&last)));
        if !names.is_empty() {
            kept.insert(
                1,
                format!("also={}", crate::program::quote(&names.join("\n"))),
            );
        }
    }
    apart.makes = makes(id);
    apart.line = format!("{PREFIX}{id}({})", kept.join(", "));
    Ok(apart)
}

/// What an object is made of, as a line names it.
enum Stuff {
    /// A material of the document.
    There(Uid),
    /// One of the library's, by its id.
    Library(&'static str),
}

/// The object a line means by `what`: its name, or its uid.
pub fn object_called(doc: &Document, what: &Value) -> Result<ObjectId, String> {
    let by_uid = |uid: u64| doc.object_by_uid(Uid::from_raw(uid));
    let name = match what {
        Value::Text(name) => name.as_str(),
        Value::Uid(uid) => {
            return by_uid(*uid).ok_or_else(|| format!("no object has the uid {uid}"));
        }
        Value::Number(n) if *n >= 0.0 && *n == n.trunc() => {
            return by_uid(*n as u64).ok_or_else(|| format!("no object has the uid {n}"));
        }
        other => {
            return Err(format!(
                "an object is named by a text, not {}",
                other.kind()
            ))
        }
    };
    let by_name = doc.objects().find(|(_, o)| o.name == name);
    let called = by_name.map(|(id, _)| id);
    let called = called.or_else(|| by_uid(name.trim().parse().ok()?));
    called.ok_or_else(|| {
        let near = did_you_mean(name, doc.objects().map(|(_, o)| o.name.as_str()));
        match near.is_empty() {
            true => format!(
                "no object called {name:?}: get_scene lists the names (a second \"Cube\" is \
                 \"Cube.001\")"
            ),
            false => format!("no object called {name:?}{near}"),
        }
    })
}

/// Whether a name fits a pattern: `*` is any letters or none, `?` one.
pub fn fits(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut i, mut j) = (0, 0);
    // The last star, and how far into the name it has reached.
    let mut star = None;
    while j < n.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            (i, j) = (i + 1, j + 1);
        } else if let Some((at, reached)) = star {
            star = Some((at, reached + 1));
            (i, j) = (at + 1, reached + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// The objects a line means by `names`, in that order and each once: by their
/// names or uids, or all whose names fit one with a `*` or a `?` in it.
pub fn objects_called(doc: &Document, names: &[Value]) -> Result<Vec<ObjectId>, String> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for what in names {
        let pattern = match what {
            Value::Text(name) if name.contains(['*', '?']) => Some(name.as_str()),
            _ => None,
        };
        // One that is called just so is meant by it.
        let fitting: Vec<ObjectId> = match (object_called(doc, what), pattern) {
            (Ok(id), _) => vec![id],
            (Err(e), None) => return Err(e),
            (Err(_), Some(pattern)) => {
                let all = doc.objects().filter(|(_, o)| fits(pattern, &o.name));
                all.map(|(id, _)| id).collect()
            }
        };
        if let (true, Some(pattern)) = (fitting.is_empty(), pattern) {
            let bare = pattern.replace(['*', '?'], "");
            let near = did_you_mean(&bare, doc.objects().map(|(_, o)| o.name.as_str()));
            return Err(format!("no object's name fits {pattern:?}{near}"));
        }
        found.extend(fitting.into_iter().filter(|id| seen.insert(*id)));
    }
    Ok(found)
}

/// The material called `what`: one of the document's by its uid or its name,
/// or else one of the library's.
fn material_called(doc: &Document, what: &str) -> Result<Stuff, String> {
    let what = what.trim();
    let there = crate::ops::object::material_named(doc, what);
    let id = what.to_lowercase().replace([' ', '-'], "_");
    there
        .and_then(|id| doc.material_uid(id))
        .map(Stuff::There)
        .or_else(|| material_library::find(&id).map(|m| Stuff::Library(m.id)))
        .ok_or_else(|| {
            let own = doc.materials().map(|(_, m)| m.name.as_str());
            let near = did_you_mean(
                what,
                own.chain(material_library::LIBRARY.iter().map(|m| m.id)),
            );
            format!(
                "no material called {what:?}{near}: material.new(name=..., color=...) makes one, \
                 and the library has {}",
                material_library::LIBRARY
                    .iter()
                    .map(|m| m.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// What a line names, found before it runs: a wrong name is told with nothing
/// made yet.
struct Found {
    material: Option<Stuff>,
    parent: Option<Uid>,
}

impl Apart {
    fn find(&self, doc: &Document) -> Result<Found, ScriptError> {
        let said = |name: &str| self.said.get(name).and_then(|v| v.as_text());
        let told = |name: &str, why: String| ScriptError::Operator(format!("`{name}`: {why}"));
        let object = |name: &str| -> Result<Option<ObjectId>, ScriptError> {
            let called = said(name).map(|what| object_called(doc, &Value::Text(what.into())));
            called.transpose().map_err(|e| told(name, e))
        };
        let faces = said("look_at").filter(|what| what.trim() != "$cursor");
        let faces = faces.map(|what| crate::ops::look_at::meant(doc, what));
        faces.transpose().map_err(|e| told("look_at", e))?;
        let stuff = said("material").map(|what| material_called(doc, what));
        Ok(Found {
            material: stuff.transpose().map_err(|e| told("material", e))?,
            parent: object("parent")?.and_then(|id| doc.object_uid(id)),
        })
    }
}

/// The steps one line comes to.
struct Steps<'a> {
    history: &'a mut History,
    registry: &'a OperatorRegistry,
    doc: &'a mut Document,
    sessions: Option<&'a mut crate::EditSessions>,
    ctx: &'a Context,
    /// What the operators said of what they did.
    said: Vec<String>,
}

impl Steps<'_> {
    fn dispatch(&mut self, id: &str, mut params: PropertyMap) -> Result<OpResult, ScriptError> {
        let _ = crate::report::take();
        let info = self.registry.get(id);
        let kept = info.map(|info| fill_in(info, self.ctx, self.doc, &mut params));
        let done = self.history.dispatch_in_session(
            self.registry,
            self.doc,
            self.sessions.as_deref_mut(),
            self.ctx,
            id,
            &params,
        )?;
        // One that had nothing to do says so, and it is no news here: the
        // object is where it was asked to be.
        if done == OpResult::Finished {
            self.history.left_as_it_was(kept.unwrap_or_default());
            self.said.extend(crate::report::take());
        }
        Ok(done)
    }

    /// Does one of the things said of an object that was made: to `on`, for an
    /// operator that acts on the active one, which it is made for that. With
    /// `alone` it is the only one selected, too.
    fn give(
        &mut self,
        said: &str,
        on: Option<(ObjectId, bool)>,
        id: &str,
        params: PropertyMap,
    ) -> Result<(), ScriptError> {
        if let Some((object, alone)) = on {
            let chosen = &self.doc.selection;
            if chosen.active != Some(object) || (alone && chosen.objects.len() != 1) {
                self.choose(&[object])?;
            }
        }
        self.dispatch(id, params)
            .map(|_| ())
            .map_err(|e| ScriptError::Operator(format!("`{said}`: {e}")))
    }

    /// Selects these, the last of them the active one, unless they are. A step
    /// of its own: what is done again after an undo acts on what is selected
    /// by then.
    fn choose(&mut self, objects: &[ObjectId]) -> Result<(), ScriptError> {
        let chosen = &self.doc.selection;
        let is_so = chosen.active == objects.last().copied()
            && chosen.objects.len() == objects.len()
            && objects.iter().all(|id| chosen.contains(*id));
        let name = |id: &ObjectId| self.doc.object(*id).map(|o| o.name.clone());
        let mut names: Vec<String> = objects.iter().filter_map(name).collect();
        let Some(last) = names.pop().filter(|_| !is_so) else {
            return Ok(());
        };
        let mut params = PropertyMap::new();
        params.set("name", PropertyValue::Text(last));
        params.set("also", PropertyValue::Text(names.join("\n")));
        self.dispatch(SELECT, params).map(|_| ())
    }
}

fn text(what: impl ToString) -> PropertyValue {
    PropertyValue::Text(what.to_string())
}

impl Apart {
    /// Does what the line says of what it made.
    fn finish(&self, steps: &mut Steps<'_>, found: &Found, last: Uid) -> Result<(), ScriptError> {
        if let Some((id, set)) = &self.modifier {
            // Its index left out, it is the last of its kind: this one.
            steps.dispatch(id, set.clone())?;
        }
        let Some((first, _)) = self.said.iter().next() else {
            return Ok(());
        };
        let chosen = steps.doc.selection.clone();
        let made: Vec<ObjectId> = match self.makes {
            Some(Makes::Active) => chosen.active.into_iter().collect(),
            _ => {
                let doc = &*steps.doc;
                let new = |uid: &Uid| doc.made_after(last, *uid);
                let all = doc
                    .objects()
                    .filter_map(|(id, _)| Some((doc.object_uid(id)?, id)));
                let mut made: Vec<(Uid, ObjectId)> = all.filter(|(uid, _)| new(uid)).collect();
                made.sort_unstable_by_key(|(uid, _)| *uid);
                made.into_iter().map(|(_, id)| id).collect()
            }
        };
        let of_it: HashSet<ObjectId> = made.iter().copied().collect();
        let above = |doc: &Document, id: ObjectId| {
            let parent = doc.object(id).and_then(|o| o.parent);
            parent.filter(|p| of_it.contains(p))
        };
        let active = chosen.active.filter(|id| of_it.contains(id));
        let Some(main) = active.or(made.last().copied()) else {
            return Err(ScriptError::Operator(format!(
                "`{first}` is said of the object a line makes, and this one made none"
            )));
        };
        // Of a thing in parts, what they all hang from: a sofa read from a
        // file, and not its last cushion.
        let up = std::iter::successors(Some(main), |id| above(steps.doc, *id));
        let main = up.take(made.len()).last().unwrap_or(main);

        // Its place, and the others' that came with it.
        for id in [
            "object.set_transform",
            "object.set_dimensions",
            "object.look_at",
        ] {
            let mut params = PropertyMap::new();
            let mut whose = Vec::new();
            for (said, _, param) in SAID_OF_IT.iter().filter(|(_, by, _)| *by == id) {
                let Some(value) = self.said.get(said) else {
                    continue;
                };
                whose.push(*said);
                let place = *said == "look_at" && matches!(value, PropertyValue::Vec3(_));
                params.set(if place { "point" } else { param }, value.clone());
            }
            if whose.is_empty() {
                continue;
            }
            if id == "object.set_transform" && chosen.objects.len() > 1 {
                params.set("all_selected", PropertyValue::Bool(true));
            }
            steps.give(&whose.join(", "), Some((main, false)), id, params)?;
        }

        // What is selected of it is what the operator means by the thing it
        // made: not the pane of a window, nor the cutter behind a hole.
        if let Some(stuff) = &found.material {
            let mut painted = HashSet::new();
            let selected = chosen.lookup();
            let all = made.iter().filter(|id| selected.contains(id));
            for id in all.copied().chain([main]) {
                let mesh = steps.doc.object(id).and_then(|o| o.mesh());
                if !mesh.is_some_and(|mesh| painted.insert(mesh)) {
                    continue;
                }
                let mut params = PropertyMap::new();
                let by = match stuff {
                    Stuff::There(uid) => {
                        params.set("uid", text(uid.raw()));
                        "material.link"
                    }
                    Stuff::Library(preset) => {
                        params.set("preset", text(preset));
                        "material.apply_physical"
                    }
                };
                steps.give("material", Some((id, true)), by, params)?;
            }
            if painted.is_empty() {
                return Err(ScriptError::Operator(
                    "`material`: what this line makes has no surface to put one on".into(),
                ));
            }
        }

        let uid = |doc: &Document, id: ObjectId| text(doc.object_uid(id).map_or(0, |u| u.raw()));
        if let Some(parent) = found.parent {
            let all = made.iter().copied();
            let tops = all.filter(|id| above(steps.doc, *id).is_none());
            for id in tops.collect::<Vec<_>>() {
                let mut params = PropertyMap::new();
                params.set("child", uid(steps.doc, id));
                params.set("parent", text(parent.raw()));
                steps.give("parent", None, "object.parent_one", params)?;
            }
        }
        if let Some(name) = self.said.get("collection") {
            for id in &made {
                let there = steps
                    .doc
                    .find_collection(name.as_text().unwrap_or_default());
                let mut params = PropertyMap::new();
                params.set("collection", name.clone());
                params.set("new", PropertyValue::Bool(there.is_none()));
                params.set("uid", uid(steps.doc, *id));
                steps.give("collection", None, "object.move_to_collection", params)?;
            }
        }
        // The last of it, so that until then it goes by the name it had.
        if let Some(name) = self.said.get("name") {
            let mut named = vec![(main, name.clone())];
            // A person is who is named, not the skeleton they hang from; that
            // is theirs.
            let person = crate::ops::human::person(steps.doc, main).map(|(id, _)| id);
            if let Some(person) = person.filter(|id| *id != main) {
                let theirs = format!("{} Skeleton", name.as_text().unwrap_or_default());
                named = vec![(person, name.clone()), (main, text(theirs))];
            }
            for (id, name) in named {
                let mut params = PropertyMap::new();
                params.set("name", name);
                if steps.doc.selection.active != Some(id) {
                    params.set("uid", uid(steps.doc, id));
                }
                steps.give("name", None, "object.rename", params)?;
            }
        }
        match chosen.active.filter(|id| chosen.contains(*id)) {
            Some(active) => {
                let others = chosen.objects.iter().filter(|id| **id != active);
                let all: Vec<ObjectId> = others.copied().chain([active]).collect();
                steps.choose(&all)
            }
            None => {
                steps.doc.selection = chosen;
                Ok(())
            }
        }
    }

    /// Does the line once, to what is selected, and what it says of what that
    /// makes.
    fn once(
        &self,
        steps: &mut Steps<'_>,
        call: &super::Call,
        found: &Found,
    ) -> Result<(OpResult, Vec<String>), ScriptError> {
        let last = steps.doc.last_uid(DatablockKind::Object);
        let result = steps.dispatch(call.op_id, call.params.clone())?;
        if result != OpResult::Finished {
            // It made nothing to say anything of. Why, it may have said.
            return Ok((result, crate::report::take().into_iter().collect()));
        }
        self.finish(steps, found, last)?;
        Ok((result, std::mem::take(&mut steps.said)))
    }

    /// Does the line to each of `objects` by itself, for an operator that acts
    /// on the active one alone: what it came to for any of them, and what was
    /// said, with whom it was said of when that was not all of them.
    fn each(
        &self,
        steps: &mut Steps<'_>,
        call: &super::Call,
        found: &Found,
        objects: &[ObjectId],
    ) -> Result<(OpResult, Vec<String>), ScriptError> {
        let mut came_to = OpResult::Cancelled;
        let mut told: Vec<(String, Vec<String>)> = Vec::new();
        for id in objects {
            let name = steps.doc.object(*id).map(|o| o.name.clone());
            let name = name.unwrap_or_default();
            steps.choose(&[*id])?;
            let done = self.once(steps, call, found);
            let (result, mut said) =
                done.map_err(|e| ScriptError::Operator(format!("{name}: {e}")))?;
            if result == OpResult::Finished {
                came_to = result;
            } else if said.is_empty() {
                said.push("nothing to do".into());
            }
            for what in said {
                match told.iter_mut().find(|(w, _)| *w == what) {
                    Some((_, of)) => of.push(name.clone()),
                    None => told.push((what, vec![name.clone()])),
                }
            }
        }
        steps.choose(objects)?;
        let told = told.into_iter().map(|(what, of)| match of.len() {
            n if n == objects.len() => what,
            1..=6 => format!("{}: {what}", of.join(", ")),
            n => format!("{} and {} more: {what}", of[..5].join(", "), n - 5),
        });
        Ok((came_to, told.collect()))
    }
}

/// Gives the material a line made to the objects it names, in the slot it was
/// made for.
fn hand_out(
    steps: &mut Steps<'_>,
    call: &super::Call,
    last: Uid,
    objects: &[ObjectId],
) -> Result<(), ScriptError> {
    let doc = &*steps.doc;
    let all = doc.materials().filter_map(|(id, _)| doc.material_uid(id));
    let Some(made) = all.filter(|uid| doc.made_after(last, *uid)).max() else {
        return Ok(());
    };
    for id in objects {
        let name = steps.doc.object(*id).map(|o| o.name.clone());
        steps.choose(&[*id])?;
        let mut params = PropertyMap::new();
        params.set("uid", text(made.raw()));
        if let Some(slot) = call.params.get("slot") {
            params.set("slot", slot.clone());
        }
        steps
            .dispatch("material.link", params)
            .map_err(|e| ScriptError::Operator(format!("{}: {e}", name.unwrap_or_default())))?;
        // One that was made on this object is there already.
        let _ = crate::report::take();
    }
    steps.choose(objects)
}

impl History {
    /// Runs a line with all that it says: its operator, and then what it says
    /// of what that made, each a step of its own. What it came to, and what
    /// its operators said of it.
    ///
    /// All of it or none: with a step that fails, those before it are undone.
    pub fn run_line(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        sessions: Option<&mut crate::EditSessions>,
        ctx: &Context,
        apart: &Apart,
    ) -> Result<(OpResult, Vec<String>), ScriptError> {
        let call = super::parse_call(registry, &apart.line)?;
        let found = apart.find(doc)?;
        let named = objects_called(doc, &apart.objects).map_err(ScriptError::Operator)?;
        let start = self.state();
        let mut steps = Steps {
            history: &mut *self,
            registry,
            doc: &mut *doc,
            sessions,
            ctx,
            said: Vec::new(),
        };
        let done = if named.len() > 1 && one_at_a_time(call.op_id) {
            apart.each(&mut steps, &call, &found, &named)
        } else if !named.is_empty() && call.op_id == MAKES_MATERIAL {
            let last = steps.doc.last_uid(DatablockKind::Material);
            apart.once(&mut steps, &call, &found).and_then(|done| {
                hand_out(&mut steps, &call, last, &named)?;
                Ok(done)
            })
        } else {
            apart.once(&mut steps, &call, &found)
        };
        let nothing = !matches!(done, Ok((OpResult::Finished, _)));
        if nothing && self.state().is_past(start) {
            self.undo_to(doc, start);
            // Its own steps: nobody is to redo half a line.
            drop(self.take_redo_tail());
        }
        done
    }
}

#[cfg(test)]
mod tests;
