//! What a part is made of and how it looks, as Fusion keeps the two apart.
//!
//! A physical material is the stuff: its weight, its strength, the name in the
//! parts list, and the look it has of itself ([`super::object`]'s
//! `material.apply_physical`). An appearance lies over that and is only seen:
//! on a whole part, on one slot of it, or on single faces — a steel cover
//! painted red with its machined faces bright. Here are the appearances, and
//! what is done to a material wherever it is used.

use std::collections::BTreeMap;

use kreate_math::DVec3;
use kreate_mesh::attribute::{names, AttrType, Domain};
use kreate_mesh::patches::Patches;
use kreate_mesh::MeshData;
use kreate_reflect::{PropertyMap, PropertyValue};
use kreate_scene::document::Grain;
use kreate_scene::engineering::{typical, Property};
use kreate_scene::looks::{nearest, FaceSlot};
use kreate_scene::{feature, material_library};
use kreate_scene::{DocMut, Document, Material, MaterialId, MeshId, ObjectId, Uid};

use super::object::{free_material_name, library_material, material_named};
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<ApplyAppearance>();
    registry.register::<ClearAppearance>();
    registry.register::<ReplaceMaterial>();
    registry.register::<DuplicateMaterial>();
    registry.register::<DeleteMaterial>();
    registry.register::<SelectObjects>();
    registry.register::<SetPhysical>();
    registry.register::<SetGrain>();
}

// --- naming a material --------------------------------------------------------

/// The material a script's line is about: the one it names, and the slot.
pub(super) fn which(given: &PropertyMap) -> (String, u32) {
    let called = match given.get("material") {
        Some(PropertyValue::Text(s)) => s.trim().to_string(),
        _ => String::new(),
    };
    let slot = match given.get("slot") {
        Some(PropertyValue::Int(i)) => u32::try_from(*i).unwrap_or(0),
        _ => 0,
    };
    (called, slot)
}

/// The document's material called so, or with no name the one the active
/// object shows in `slot`.
pub(super) fn meant(doc: &Document, called: &str, slot: u32) -> Option<MaterialId> {
    match called.trim() {
        "" => super::object::material_in_slot(doc, slot),
        called => material_named(doc, called),
    }
}

/// That there is no material called so, with those that nearly are.
pub(super) fn unknown(doc: &Document, called: &str) -> OpError {
    let own = doc.materials().map(|(_, m)| m.name.as_str());
    let library = material_library::LIBRARY.iter().map(|m| m.id);
    let near = crate::script::did_you_mean(called, own.chain(library));
    OpError::Failed(format!(
        "no material has the uid or the name {called:?}{near}; get_scene lists them, and \
         material.new makes one"
    ))
}

/// The library's stuff that `called` names, by its id. After `library:` it is
/// that and no material of the document's that has the same name.
fn of_library(called: &str) -> Option<&'static material_library::PhysicalMaterial> {
    let id = called.strip_prefix("library:").unwrap_or(called);
    material_library::find(&id.trim().to_lowercase().replace([' ', '-'], "_"))
}

/// The material called so: the document's, or else the library's, brought in
/// as `name`, which when empty is the library's own.
fn brought(d: &mut Document, called: &str, name: &str) -> Result<MaterialId, OpError> {
    let called = called.trim();
    if let Some(there) = material_named(d, called) {
        return Ok(there);
    }
    match of_library(called) {
        Some(entry) => {
            let made = library_material(d, entry, "");
            let name = name.trim();
            if made.1 && !name.is_empty() {
                let free = free_material_name(d, name, Some(made.0));
                if let Some(m) = d.material_mut(made.0) {
                    m.name = free;
                }
            }
            Ok(made.0)
        }
        None => Err(unknown(d, called)),
    }
}

/// One of the document's own.
fn own(d: &Document, called: &str) -> Result<MaterialId, OpError> {
    material_named(d, called).ok_or_else(|| unknown(d, called))
}

fn name_of(d: &Document, id: MaterialId) -> String {
    d.material(id).map_or(String::new(), |m| m.name.clone())
}

// --- the slots under the faces --------------------------------------------------

/// The selected objects that have a surface, the active one among them.
fn parts(d: &Document) -> Vec<ObjectId> {
    let mut out: Vec<ObjectId> = Vec::new();
    for id in d.selection.active.iter().chain(&d.selection.objects) {
        if d.object(*id).is_some_and(|o| o.mesh().is_some()) && !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

/// The objects that show `mesh`.
fn users(d: &Document, mesh: MeshId) -> Vec<ObjectId> {
    let shows = d.objects().filter(|(_, o)| o.mesh() == Some(mesh));
    shows.map(|(id, _)| id).collect()
}

/// The slots that are given new stuff with `slot`: that one, and those that
/// are of the same and are there for faces painted out of it.
pub(super) fn same_stuff(d: &Document, mesh: MeshId, slot: usize) -> Vec<usize> {
    let slots = d.mesh_slots(mesh);
    let was = slots.get(slot).copied().flatten();
    let painted = |at: usize| {
        let mut shows = d.objects().filter(|(_, o)| o.mesh() == Some(mesh));
        shows.any(|(_, o)| o.looks.of(at).is_some())
    };
    let others = (0..slots.len()).filter(|at| *at != slot && slots[*at] == was && painted(*at));
    std::iter::once(slot).chain(others).collect()
}

/// Has the selected objects that say themselves what `slot` is made of, and
/// not by their mesh, say `material`. Whether any did.
pub(super) fn own_word(d: &mut Document, slot: usize, material: MaterialId) -> bool {
    let mut changed = false;
    for id in parts(d) {
        let own = d.object(id).and_then(|o| o.material_overrides.get(slot));
        if own.is_some_and(|own| own.is_some_and(|m| m != material)) {
            d.set_made_of(id, slot, Some(material));
            changed = true;
        }
    }
    changed
}

/// The looks that lie over `slot` of the selected objects, by name; nothing
/// where what they are made of is what is seen.
pub(super) fn painted_over(d: &Document, slot: usize) -> String {
    let mut named: Vec<String> = Vec::new();
    for id in parts(d) {
        let look = d.object(id).and_then(|o| o.looks.of(slot));
        let name = look.map(|m| name_of(d, m));
        named.extend(name.filter(|n| !named.contains(n)));
    }
    named.join(", ")
}

/// A slot of `object`'s for faces that are in `from` and are to look as
/// `look`: of the same stuff, on this object and on every other that shows its
/// mesh. One that is there already, or a new one.
fn slot_beside(
    d: &mut Document,
    object: ObjectId,
    from: usize,
    look: Option<MaterialId>,
) -> Option<usize> {
    let mesh = d.object(object)?.mesh()?;
    let users = users(d, mesh);
    let span = d.shown_slots(object).len().max(d.mesh_slots(mesh).len());
    let same = |d: &Document, at: usize| {
        users.iter().all(|u| {
            let seen = |slot| d.object(*u).and_then(|o| o.looks.of(slot));
            d.made_of(*u, at) == d.made_of(*u, from)
                && match *u == object {
                    true => seen(at) == look,
                    false => seen(at) == seen(from),
                }
        })
    };
    if let Some(there) = (0..span).find(|at| *at != from && same(d, *at)) {
        return Some(there);
    }
    // Past every slot anybody speaks of, and past the first, which is there
    // for a mesh that has none.
    let reach = users
        .iter()
        .map(|u| d.shown_slots(*u).len())
        .max()
        .unwrap_or(0);
    let new = reach.max(span).max(from + 1).max(1);
    let stuff = d.mesh_slots(mesh).get(from).copied().flatten();
    d.set_mesh_slot(mesh, new, stuff);
    for user in users {
        let Some(o) = d.object_mut(user) else {
            continue;
        };
        if let Some(own) = o.material_overrides.get(from).copied().flatten() {
            o.material_overrides.resize(new + 1, None);
            o.material_overrides[new] = Some(own);
        }
        let seen = o.looks.of(from);
        o.looks.set(new, if user == object { look } else { seen });
    }
    Some(new)
}

/// The slot of each of a mesh's faces.
fn slot_of(mesh: &MeshData, face: u32) -> usize {
    let layer = mesh.attributes().get_i32(names::MATERIAL_INDEX);
    let slot = layer.and_then(|l| l.get(face as usize)).copied();
    slot.unwrap_or(0).max(0) as usize
}

/// The faces of a mesh by the slot they are in, of `faces` or of all.
fn by_slot(mesh: &MeshData, faces: Option<&[u32]>) -> BTreeMap<usize, Vec<u32>> {
    let mut out: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    let mut put = |f: u32| out.entry(slot_of(mesh, f)).or_default().push(f);
    match faces {
        Some(faces) => faces.iter().copied().for_each(&mut put),
        None => (0..mesh.num_faces()).for_each(&mut put),
    }
    out
}

/// What a face is to look like.
#[derive(Clone, Copy, PartialEq)]
enum Paint {
    As(MaterialId),
    /// As the rest of its part does.
    Off,
}

/// Paints faces of the mesh an object holds. Whether anything changed.
fn paint_mesh(d: &mut Document, object: ObjectId, faces: &[u32], paint: Paint) -> bool {
    let Some(mesh) = d.object(object).and_then(|o| o.mesh()) else {
        return false;
    };
    let Some(held) = d.mesh(mesh) else {
        return false;
    };
    let all = by_slot(held, None);
    let asked = by_slot(held, Some(faces));
    let mut moved: Vec<(Vec<u32>, usize)> = Vec::new();
    let mut emptied: Vec<usize> = Vec::new();
    let mut changed = false;
    for (from, faces) in asked {
        let seen = d.object(object).and_then(|o| o.looks.of(from));
        let whole = all.get(&from).is_some_and(|all| all.len() == faces.len());
        // The largest other part of the same stuff is the one they were
        // painted out of.
        let rest = all
            .iter()
            .filter(|(at, _)| paint == Paint::Off && **at != from)
            .filter(|(at, _)| d.made_of(object, **at) == d.made_of(object, from))
            .max_by_key(|(_, faces)| faces.len())
            .filter(|(_, rest)| rest.len() >= faces.len())
            .map(|(at, _)| *at);
        if let Some(rest) = rest.filter(|_| seen.is_some()) {
            changed = true;
            moved.push((faces, rest));
            emptied.extend(whole.then_some(from));
            continue;
        }
        let look = match paint {
            Paint::As(m) => Some(m),
            Paint::Off => None,
        };
        if look == seen {
            continue;
        }
        changed = true;
        if whole {
            if let Some(o) = d.object_mut(object) {
                o.looks.set(from, look);
            }
        } else if let Some(to) = slot_beside(d, object, from, look) {
            moved.push((faces, to));
        }
    }
    if moved.is_empty() {
        return changed;
    }
    if let Some(held) = d.mesh_mut(mesh) {
        let count = held.num_faces() as usize;
        held.attributes_mut()
            .ensure(names::MATERIAL_INDEX, Domain::Face, AttrType::I32, count);
        if let Some(layer) = held.attributes_mut().make_mut_i32(names::MATERIAL_INDEX) {
            for (faces, to) in moved {
                for f in faces {
                    layer[f as usize] = to as i32;
                }
            }
        }
    }
    // A slot that was there for those faces alone goes too, when it is the
    // last; one between others keeps its number, and shows nothing of its own.
    for from in emptied.into_iter().rev() {
        let last = from > 0 && from + 1 == d.mesh_slots(mesh).len();
        for user in users(d, mesh) {
            let Some(o) = d.object_mut(user) else {
                continue;
            };
            if user == object || last {
                o.looks.set(from, None);
            }
            if last {
                o.material_overrides.truncate(from);
            }
        }
        if last {
            let slots = d.mesh_slots(mesh)[..from].to_vec();
            d.set_mesh_slots(mesh, slots);
        }
    }
    changed
}

/// Paints one face of a body — the one with the polygon `face` — which is
/// found on it again whenever the body is built anew.
fn paint_body(
    d: &mut Document,
    object: ObjectId,
    body: &MeshData,
    face: u32,
    paint: Paint,
) -> bool {
    let patches = Patches::of(body);
    let from = slot_of(body, face);
    let (mut there, mut was) = (Vec::new(), Vec::new());
    if let Some(o) = d.object(object) {
        for f in &o.looks.faces {
            match f.find(body, &patches).contains(&face) {
                true => was.push(*f),
                false => there.push(*f),
            }
        }
    }
    let seen = |d: &Document, slot: usize| d.object(object).and_then(|o| o.looks.of(slot));
    let under = seen(d, from);
    let look = match paint {
        Paint::As(m) => Some(m),
        // Its own paint off, it is as the rest; with none of its own, it shows
        // the stuff.
        Paint::Off if !was.is_empty() => under,
        Paint::Off => None,
    };
    let now = was.last().map_or(under, |f| seen(d, f.slot as usize));
    if now == look {
        return false;
    }
    if look != under {
        let Some(slot) = slot_beside(d, object, from, look) else {
            return false;
        };
        there.push(FaceSlot::of(body, &patches, face, slot as u32));
    }
    if let Some(o) = d.object_mut(object) {
        o.looks.faces = there;
    }
    true
}

/// How far from the mesh an object holds the point of a face may be, as a part
/// of its size, and be on it: a smoothed surface leaves the cage it was made
/// from, and a copy an array makes is further off than that.
const OFF_THE_CAGE: f64 = 0.15;

/// Paints the faces of `object` that `points` are on, each looking its
/// `facing`'s way, in the world.
fn paint_at(
    d: &mut Document,
    object: ObjectId,
    points: &[f64],
    facing: &[f64],
    paint: Paint,
) -> Result<bool, OpError> {
    let world = d.world_transform(object);
    let back = world.inverse();
    let mut changed = false;
    let facing = facing.as_chunks::<3>().0;
    for (n, at) in points.as_chunks::<3>().0.iter().enumerate() {
        let way = facing.get(n).map_or(DVec3::ZERO, |w| DVec3::from_array(*w));
        let local = back.transform_point3(DVec3::from_array(*at));
        // A normal goes the other way round: by the transpose.
        let way = world.matrix3.transpose() * way;
        let body = feature::unpainted_body_of(d, object);
        let held = d.object(object).and_then(|o| d.mesh(o.mesh()?));
        let Some(mesh) = body.as_ref().or(held).filter(|m| !m.is_empty()) else {
            return Ok(changed);
        };
        let Some((face, off)) =
            nearest(mesh, local, way).or_else(|| nearest(mesh, local, DVec3::ZERO))
        else {
            return Ok(changed);
        };
        let b = mesh.bounds();
        if off > f64::from((b.max - b.min).length()) * OFF_THE_CAGE {
            let name = d.object(object).map_or("", |o| o.name.as_str());
            return Err(OpError::Failed(format!(
                "that face of {name} is made by a modifier: apply the modifier, and it can be \
                 painted by itself"
            )));
        }
        changed |= match body {
            Some(body) => paint_body(d, object, &body, face, paint),
            None => {
                let whole = Patches::of(mesh).at(mesh, face);
                paint_mesh(d, object, &whole, paint)
            }
        };
    }
    Ok(changed)
}

/// The faces selected in edit mode, of each object in it that has any.
fn picked_faces(d: &Document) -> Vec<(ObjectId, Vec<u32>)> {
    let targets = super::mesh::edit_targets(d).into_iter();
    let picked = targets.filter_map(|t| {
        let flags = d.mesh(t.mesh)?.attributes().get_bool(names::SELECT_FACE)?;
        let on = flags.iter().enumerate().filter(|(_, on)| **on);
        let faces: Vec<u32> = on.map(|(f, _)| f as u32).collect();
        (!faces.is_empty()).then_some((t.object, faces))
    });
    picked.collect()
}

/// Paints what a line or a click is about, `slot` below nought being all of a
/// part.
fn paint_all(
    doc: &mut DocMut<'_>,
    ctx: &Context,
    (slot, points, facing): (i64, &[f64], &[f64]),
    paint: Paint,
) -> Result<bool, OpError> {
    if points.len() % 3 != 0 || !points.iter().chain(facing).all(|x| x.is_finite()) {
        return Err(OpError::Failed(
            "faces is a point on each face, three numbers to a point: faces=[x, y, z, …]".into(),
        ));
    }
    let d = doc.document_mut();
    if !points.is_empty() {
        let Some(object) = d.selection.active.filter(|id| parts(d).contains(id)) else {
            return Err(OpError::Failed("name the object that has the face".into()));
        };
        return paint_at(d, object, points, facing, paint);
    }
    if ctx.mode.edits_elements() && slot < 0 {
        let picked = picked_faces(d);
        if picked.is_empty() {
            return Err(OpError::Failed("select the faces first".into()));
        }
        let mut changed = false;
        for (object, faces) in picked {
            changed |= paint_mesh(d, object, &faces, paint);
        }
        return Ok(changed);
    }
    let look = match paint {
        Paint::As(m) => Some(m),
        Paint::Off => None,
    };
    let mut changed = false;
    for id in parts(d) {
        let Some(mesh) = d.object(id).and_then(|o| o.mesh()) else {
            continue;
        };
        if look.is_some() && d.mesh_slots(mesh).is_empty() {
            d.set_mesh_slot(mesh, 0, None);
        }
        let span = d.shown_slots(id).len();
        let Some(o) = d.object(id) else { continue };
        let mut looks = o.looks.clone();
        match usize::try_from(slot) {
            Ok(slot) if slot >= span => {
                return Err(OpError::Failed(format!(
                    "{} has {span} slot(s), numbered from 0",
                    o.name
                )))
            }
            Ok(slot) => looks.set(slot, look),
            Err(_) if look.is_none() => looks = Default::default(),
            Err(_) => (0..span).for_each(|slot| looks.set(slot, look)),
        }
        if looks != o.looks {
            changed = true;
            if let Some(o) = d.object_mut(id) {
                o.looks = looks;
            }
        }
    }
    Ok(changed)
}

fn done(changed: bool) -> Result<OpResult, OpError> {
    Ok(match changed {
        true => OpResult::Finished,
        false => OpResult::Cancelled,
    })
}

// --- appearances ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ApplyAppearanceParams {
    /// The material to look like: its name or uid, or the id of one in the
    /// library, `car_paint_red`.
    pub material: String,
    /// One slot of the selected parts; -1 is all of each, or in edit mode the
    /// selected faces.
    #[param(min = -1.0)]
    pub slot: i64,
    /// Single faces of the active object, by a point on each, in the world:
    /// x, y, z, x, y, z, … The whole flat or round side a point is on is
    /// painted.
    #[param(unit = "length")]
    pub faces: Vec<f64>,
    /// The way each of them looks there, for a sheet so thin that both its
    /// sides are at the point.
    pub facing: Vec<f64>,
    /// What to call one that comes out of the library now; empty is its name
    /// there.
    pub name: String,
}

impl Default for ApplyAppearanceParams {
    fn default() -> Self {
        Self {
            material: String::new(),
            name: String::new(),
            slot: -1,
            faces: Vec::new(),
            facing: Vec::new(),
        }
    }
}

/// Fusion's Appearance: a look over what a part is made of, which goes on
/// weighing what it did.
pub struct ApplyAppearance;

impl Operator for ApplyAppearance {
    type Params = ApplyAppearanceParams;

    fn id() -> &'static str {
        "material.apply_appearance"
    }
    fn label() -> &'static str {
        "Apply Appearance"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !parts(doc).is_empty()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let material = brought(doc.document_mut(), &params.material, &params.name)?;
        let on = (params.slot, &params.faces[..], &params.facing[..]);
        let changed = paint_all(doc, ctx, on, Paint::As(material))?;
        if !changed {
            crate::report::say("it looks so already");
        }
        done(changed)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ClearAppearanceParams {
    /// One slot of the selected parts; -1 is all of each, or in edit mode the
    /// selected faces.
    #[param(min = -1.0)]
    pub slot: i64,
    /// Single faces of the active object, by a point on each, in the world.
    #[param(unit = "length")]
    pub faces: Vec<f64>,
    /// The way each of them looks there.
    pub facing: Vec<f64>,
}

impl Default for ClearAppearanceParams {
    fn default() -> Self {
        Self {
            slot: -1,
            faces: Vec::new(),
            facing: Vec::new(),
        }
    }
}

/// Takes the look off again: the stuff under it shows.
pub struct ClearAppearance;

impl Operator for ClearAppearance {
    type Params = ClearAppearanceParams;

    fn id() -> &'static str {
        "material.clear_appearance"
    }
    fn label() -> &'static str {
        "Clear Appearance"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        let painted = |id: &ObjectId| doc.object(*id).is_some_and(|o| !o.looks.is_empty());
        parts(doc).iter().any(painted)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let on = (params.slot, &params.faces[..], &params.facing[..]);
        done(paint_all(doc, ctx, on, Paint::Off)?)
    }
}

// --- a material wherever it is used ---------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ReplaceMaterialParams {
    /// The material that goes, by name or uid.
    pub material: String,
    /// The one that takes its place everywhere: a name, a uid, or an id of the
    /// library's.
    pub with: String,
    /// What to call one that comes out of the library now; empty is its name
    /// there.
    pub name: String,
}

/// Fusion's drop of one appearance onto another in the design: all that has
/// the one has the other, and the one is gone.
pub struct ReplaceMaterial;

impl Operator for ReplaceMaterial {
    type Params = ReplaceMaterialParams;

    fn id() -> &'static str {
        "material.replace"
    }
    fn label() -> &'static str {
        "Replace Material"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.materials().next().is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let old = own(doc.document(), &params.material)?;
        let d = doc.document_mut();
        let new = brought(d, &params.with, &params.name)?;
        if new == old {
            return Ok(OpResult::Cancelled);
        }
        let places = d.replace_material(old, Some(new));
        d.remove_material(old);
        crate::report::say(match places {
            1 => "in one place".to_string(),
            n => format!("in {n} places"),
        });
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DuplicateMaterialParams {
    /// The material to copy, by name or uid; or the id of one in the library.
    pub material: String,
    /// What to call the copy; empty is the same with a number.
    pub name: String,
}

/// Makes another material as one is, to be changed by itself. Nothing is made
/// of it yet.
pub struct DuplicateMaterial;

impl Operator for DuplicateMaterial {
    type Params = DuplicateMaterialParams;

    fn id() -> &'static str {
        "material.duplicate"
    }
    fn label() -> &'static str {
        "Duplicate Material"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let called = params.material.trim();
        let d = doc.document_mut();
        if let Some(id) = material_named(d, called) {
            copied(d, id, &params.name, |_| {});
            return Ok(OpResult::Finished);
        }
        let entry = of_library(called).ok_or_else(|| unknown(d, called))?;
        let name = match params.name.trim() {
            "" => entry.id.replace('_', " "),
            name => name.to_string(),
        };
        let name = free_material_name(d, &name, None);
        d.add_material(entry.material(&name));
        Ok(OpResult::Finished)
    }
}

/// Another material as `id` is, but for `change`.
fn copied(
    d: &mut Document,
    id: MaterialId,
    name: &str,
    change: impl FnOnce(&mut Material),
) -> Option<MaterialId> {
    let mut copy = d.material(id)?.clone();
    let name = match name.trim() {
        "" => copy.name.clone(),
        name => name.to_string(),
    };
    copy.name = free_material_name(d, &name, None);
    copy.uid = Uid::NONE;
    copy.linkage = kreate_scene::Linkage::Local;
    change(&mut copy);
    Some(d.add_material(copy))
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DeleteMaterialParams {
    /// The material, by name or uid.
    pub material: String,
}

/// Fusion's Unassign and Delete.
pub struct DeleteMaterial;

impl Operator for DeleteMaterial {
    type Params = DeleteMaterialParams;

    fn id() -> &'static str {
        "material.delete"
    }
    fn label() -> &'static str {
        "Delete Material"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.materials().next().is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = own(doc.document(), &params.material)?;
        done(doc.document_mut().remove_material(id))
    }
}

/// The objects that show a material or are made of it.
pub fn wearers(d: &Document, material: MaterialId) -> Vec<ObjectId> {
    let wears = |id: ObjectId| {
        let span = d.shown_slots(id).len();
        (0..span).any(|slot| {
            d.material_id_at(id, slot) == Some(material) || d.made_of(id, slot) == Some(material)
        })
    };
    let all = d.objects().map(|(id, _)| id);
    all.filter(|id| wears(*id)).collect()
}

/// Fusion's Select Objects: what has this material on.
pub struct SelectObjects;

impl Operator for SelectObjects {
    type Params = DeleteMaterialParams;

    fn id() -> &'static str {
        "material.select_objects"
    }
    fn label() -> &'static str {
        "Select Objects by Material"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.materials().next().is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = own(doc.document(), &params.material)?;
        let d = doc.document_mut();
        let found = wearers(d, id);
        if found.is_empty() {
            crate::report::say("nothing has it on");
            return Ok(OpResult::Cancelled);
        }
        d.selection.clear();
        for id in found {
            d.selection.add(id);
        }
        Ok(OpResult::Finished)
    }
}

// --- what it is like -------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetPhysicalParams {
    /// Which slot of the active object. See
    /// [`super::object::SetMaterialParams::slot`].
    #[param(min = 0.0)]
    pub slot: u32,
    /// The material by its name or its uid, instead of by a slot.
    pub material: String,
    /// Kilograms per cubic metre. Nought is not said, here and below: the
    /// scene's density, the library's figure or none.
    #[param(min = 0.0, soft_max = 20000.0)]
    pub density: f64,
    /// How stiff it is, in gigapascals.
    #[param(min = 0.0, soft_max = 400.0)]
    pub youngs_modulus: f64,
    #[param(min = 0.0, max = 0.5)]
    pub poisson_ratio: f64,
    /// Where it gives for good, in megapascals.
    #[param(min = 0.0, soft_max = 2000.0)]
    pub yield_strength: f64,
    /// Where it parts, in megapascals.
    #[param(min = 0.0, soft_max = 2000.0)]
    pub tensile_strength: f64,
    /// Watts per metre and kelvin.
    #[param(min = 0.0, soft_max = 500.0)]
    pub thermal_conductivity: f64,
    /// Joules per kilogram and kelvin.
    #[param(min = 0.0, soft_max = 5000.0)]
    pub specific_heat: f64,
    /// Micrometres per metre and kelvin.
    #[param(min = 0.0, soft_max = 300.0)]
    pub thermal_expansion: f64,
}

impl SetPhysicalParams {
    fn figure(&mut self, property: Property) -> &mut f64 {
        match property {
            Property::Stiffness => &mut self.youngs_modulus,
            Property::PoissonRatio => &mut self.poisson_ratio,
            Property::YieldStrength => &mut self.yield_strength,
            Property::TensileStrength => &mut self.tensile_strength,
            Property::ThermalConductivity => &mut self.thermal_conductivity,
            Property::SpecificHeat => &mut self.specific_heat,
            Property::ThermalExpansion => &mut self.thermal_expansion,
        }
    }

    /// The figures a material has, its stuff's where it has none of its own.
    pub fn of(material: &Material) -> Self {
        let mut out = Self {
            density: material.density.unwrap_or(0.0),
            ..Self::default()
        };
        for (property, value) in material_library::engineering_of(material).iter() {
            *out.figure(property) = value;
        }
        out
    }
}

/// The physical tab of Fusion's material editor: what a material weighs and
/// what it bears.
pub struct SetPhysical;

/// The material `slot` of the active object is made of, or the one called so.
fn stuff_meant(doc: &Document, called: &str, slot: u32) -> Option<MaterialId> {
    match called.trim() {
        "" => doc.made_of(doc.selection.active?, slot as usize),
        called => material_named(doc, called),
    }
}

impl Operator for SetPhysical {
    type Params = SetPhysicalParams;

    fn id() -> &'static str {
        "material.set_physical"
    }
    fn label() -> &'static str {
        "Physical Properties"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.materials().next().is_some()
    }

    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, given: &PropertyMap) -> Option<Self::Params> {
        let (material, slot) = which(given);
        let id = stuff_meant(doc, &material, slot)?;
        Some(SetPhysicalParams {
            slot,
            material,
            ..SetPhysicalParams::of(doc.material(id)?)
        })
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let called = params.material.trim();
        let Some(id) = stuff_meant(doc.document(), called, params.slot) else {
            return Err(match called {
                "" => OpError::Failed("that slot is made of nothing yet".into()),
                called => unknown(doc.document(), called),
            });
        };
        let d = doc.document_mut();
        let Some(material) = d.material_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        let was = (material.density, material.engineering);
        let told = params.density.is_finite() && params.density > 0.0;
        material.density = told.then_some(params.density);
        let stuff = material
            .physical
            .as_deref()
            .map(typical)
            .unwrap_or_default();
        let mut asked = params.clone();
        for property in Property::ALL {
            // The library's own figure is not one of this material's.
            let value = Some(*asked.figure(property));
            let own = value.filter(|_| value != stuff.get(property));
            material.engineering.set(property, own);
        }
        done(was != (material.density, material.engineering))
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetGrainParams {
    /// Which slot of each selected object. See
    /// [`super::object::SetMaterialParams::slot`].
    #[param(min = 0.0)]
    pub slot: u32,
    /// The material by its name or its uid, wherever it is used, instead of
    /// what the selected parts show in a slot.
    pub material: String,
    /// The axis of the object that wood's grain and brushed metal's lines run
    /// along: `x`, `y` or `z`. Empty is as `rotation` says.
    pub axis: String,
    /// The pattern turned about X, then Y, then Z, from along X.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
    /// How many times as large as the library has it.
    #[param(min = 0.01, max = 100.0)]
    pub scale: f64,
    /// On everything that has the material, and not on the selected parts
    /// alone, which get one of their own.
    pub everywhere: bool,
}

impl Default for SetGrainParams {
    fn default() -> Self {
        Self {
            slot: 0,
            material: String::new(),
            axis: String::new(),
            rotation: [0.0; 3],
            scale: 1.0,
            everywhere: false,
        }
    }
}

/// Fusion's texture map controls, for the library's patterns: which way the
/// grain runs in a part, and how large it is.
pub struct SetGrain;

impl Operator for SetGrain {
    type Params = SetGrainParams;

    fn id() -> &'static str {
        "material.set_grain"
    }
    fn label() -> &'static str {
        "Grain Direction"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.materials().next().is_some()
    }

    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, given: &PropertyMap) -> Option<Self::Params> {
        let (material, slot) = which(given);
        let shown = doc.material(meant(doc, &material, slot)?)?;
        Some(SetGrainParams {
            slot,
            material,
            rotation: shown.grain.turn.map(|a| f64::from(a).to_radians()),
            scale: f64::from(shown.grain.scale),
            ..SetGrainParams::default()
        })
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let turn = match params.axis.trim().to_lowercase().as_str() {
            "" => params.rotation.map(|a| a.to_degrees() as f32),
            axis => match ["x", "y", "z"].iter().position(|a| *a == axis) {
                Some(axis) => Grain::along(axis).turn,
                None => {
                    return Err(OpError::Failed(format!(
                        "axis is x, y or z, and not {axis:?}"
                    )))
                }
            },
        };
        let grain = Grain {
            scale: params.scale as f32,
            turn,
        }
        .held();
        let slot = params.slot as usize;
        let d = doc.document_mut();
        let called = params.material.trim();
        // The materials seen there, and on which of the parts each.
        let mut seen: Vec<(MaterialId, Vec<ObjectId>)> = Vec::new();
        if !called.is_empty() {
            seen.push((own(d, called)?, Vec::new()));
        }
        let targets = match called.is_empty() {
            true => parts(d),
            false => Vec::new(),
        };
        for id in targets {
            let Some(material) = d.material_id_at(id, slot) else {
                continue;
            };
            match seen.iter_mut().find(|(m, _)| *m == material) {
                Some((_, on)) => on.push(id),
                None => seen.push((material, vec![id])),
            }
        }
        let (mut changed, mut plain) = (false, Vec::new());
        for (id, on) in seen {
            let Some(material) = d.material(id) else {
                continue;
            };
            if !material_library::has_grain(material) {
                plain.push(material.name.clone());
                continue;
            }
            if material.grain == grain {
                continue;
            }
            changed = true;
            let everywhere = params.everywhere || !called.is_empty();
            let alone = everywhere || wearers(d, id).iter().all(|w| on.contains(w));
            if alone {
                if let Some(material) = d.material_mut(id) {
                    material_library::lay_grain(material, grain);
                }
                continue;
            }
            let mut wanted = material.clone();
            material_library::lay_grain(&mut wanted, grain);
            let there = d.materials().find(|(_, m)| same_but_name(m, &wanted));
            let made = match there.map(|(id, _)| id) {
                Some(there) => Some(there),
                None => copied(d, id, "", |m| {
                    material_library::lay_grain(m, grain);
                }),
            };
            for object in on {
                put_instead(d, object, id, made);
            }
        }
        if !changed && !plain.is_empty() {
            return Err(OpError::Failed(format!(
                "{} has no grain to turn: only the library's materials with a pattern have. A \
                 picture is turned with uv.transform",
                plain.join(", ")
            )));
        }
        done(changed)
    }
}

/// Whether two materials are one, whatever they are called.
fn same_but_name(a: &Material, b: &Material) -> bool {
    let told = |m: &Material| {
        let mut m = m.clone();
        m.name.clear();
        m.uid = Uid::NONE;
        if let Some(nodes) = &mut m.graph {
            nodes.name.clear();
        }
        m
    };
    told(a) == told(b)
}

/// Has one object have `with` wherever it has `material`, and no other object
/// that shows the same mesh.
fn put_instead(d: &mut Document, object: ObjectId, material: MaterialId, with: Option<MaterialId>) {
    let Some(mesh) = d.object(object).and_then(|o| o.mesh()) else {
        return;
    };
    let shared = users(d, mesh).len() > 1;
    for slot in 0..d.shown_slots(object).len() {
        if d.object(object).and_then(|o| o.looks.of(slot)) == Some(material) {
            if let Some(o) = d.object_mut(object) {
                o.looks.set(slot, with);
            }
        }
        if d.made_of(object, slot) != Some(material) {
            continue;
        }
        let own = d
            .object(object)
            .and_then(|o| o.material_overrides.get(slot).copied());
        if !shared || own.flatten().is_some() {
            d.set_made_of(object, slot, with);
        } else if let Some(o) = d.object_mut(object) {
            if o.material_overrides.len() <= slot {
                o.material_overrides.resize(slot + 1, None);
            }
            o.material_overrides[slot] = with;
        }
    }
}
