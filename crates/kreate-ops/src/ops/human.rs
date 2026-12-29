//! People: `object.add_human` puts one in, `object.human_set` changes one.
//!
//! A person keeps the line that made it (`Object::generator`), as a wall
//! does, so its age and its nose stay open to change: the Properties editor's
//! Person panel reads the line back. Unlike a wall's, its mesh is not made
//! again but moved: every person has the same points (`kreate_human`), so a
//! change moves each by how far the old numbers' figure is from the new
//! one's. What was sculpted on it, painted on it or bound to it stays.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kreate_human::{Body, Figure, Look, Model, Picture};
use kreate_math::{DVec3, SceneRgb};
use kreate_mesh::attribute::{AttrData, Domain};
use kreate_mesh::MeshData;
use kreate_reflect::{OpParams as _, PropertyMap, PropertyValue};
use kreate_scene::armature::{Armature, Bone};
use kreate_scene::document::{Material, MaterialId, Object, ObjectData};
use kreate_scene::image::Image;
use kreate_scene::shape::ShapeKey;
use kreate_scene::skin::weight_layer;
use kreate_scene::{DocMut, Document, MeshId, ObjectId};

use super::arch::material;
use super::hairstyle::{dye, grow_on_scalp, HAIR};
use super::human_params::AddHumanParams;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddHuman>();
    registry.register::<HumanSet>();
}

const ADD: &str = "object.add_human";

/// Where the lashes are in [`kreate_human::SLOTS`].
const LASHES: usize = 5;

impl AddHumanParams {
    /// Which of the two sets of points it is made of.
    pub(super) fn of_model(&self) -> Model {
        match self.model {
            0 => Model::Drawn,
            _ => Model::Scanned,
        }
    }

    fn body(&self) -> Body {
        Body {
            model: self.of_model(),
            individual: self.individual,
            difference: self.difference,
            gender: self.gender,
            age: self.age,
            height: self.height,
            weight: self.weight,
            muscle: self.muscle,
            proportions: self.proportions,
            african: self.african,
            asian: self.asian,
            european: self.european,
        }
    }

    fn look(&self) -> Look {
        Look {
            model: self.of_model(),
            skin: self.skin_color,
            lips: self.lip_color,
            hair: self.hair_color,
            iris: self.eye_color,
            scalp: self.cropped_hair,
            brows: self.eyebrows,
            beard: self.beard,
            blush: self.blush,
        }
    }

    fn figure(&self) -> Figure {
        let map = self.to_map();
        let amounts: Vec<(&str, f64)> = kreate_human::sliders()
            .iter()
            .filter_map(|s| match map.get(&s.name) {
                Some(PropertyValue::Float(x)) if *x != 0.0 => Some((s.name.as_str(), *x)),
                _ => None,
            })
            .collect();
        kreate_human::figure(&self.body(), &amounts)
    }

    /// The line that makes the same person: what differs from any, less where
    /// it stands, which is the object's own.
    fn line(&self) -> String {
        let mut kept = PropertyMap::new();
        for (name, value) in self.diff_from_defaults().iter() {
            if !matches!(name, "location" | "rotation") {
                kept.set(name, value.clone());
            }
        }
        kept.to_script_call(ADD)
    }
}

/// Reads a person's line back: its parameters, each held to its limits, since
/// the line may be a file's.
pub fn read_line(line: &str) -> Result<AddHumanParams, OpError> {
    let mut registry = crate::operator::OperatorRegistry::new();
    registry.register::<AddHuman>();
    let call =
        crate::script::parse_call(&registry, line).map_err(|e| OpError::Failed(e.to_string()))?;
    Ok(AddHumanParams::from_map(&call.params))
}

/// The person `id` is, or is the skeleton of: its mesh object and its line.
///
/// Asked of every object the panel draws, so it looks before it parses.
pub fn person(doc: &Document, id: ObjectId) -> Option<(ObjectId, &str)> {
    let line = |id: ObjectId| {
        let line = doc.object(id)?.generator.as_deref()?;
        line.contains("object.add_human(").then_some((id, line))
    };
    line(id).or_else(|| {
        doc.armature_of(id)?;
        let rig = doc.object_uid(id)?;
        let mut skinned = doc.objects().filter(|(_, o)| o.skin == Some(rig));
        skinned.find_map(|(id, _)| line(id))
    })
}

/// For a panel: a person's height where the parameters leave it to its age,
/// put in place of the zero that says so. What it told, for
/// [`untell_height`].
pub fn tell_height(params: &mut PropertyMap) -> Option<f64> {
    let made = AddHumanParams::from_map(params);
    let told = kreate_human::natural_height(&made.body());
    (made.height <= 0.0).then(|| {
        params.set("height", PropertyValue::Float(told));
        told
    })
}

/// The zero again, unless the height has been set to something else.
pub fn untell_height(params: &mut PropertyMap, told: Option<f64>) {
    if told.is_some() && params.get("height").and_then(PropertyValue::as_float) == told {
        params.set("height", PropertyValue::Float(0.0));
    }
}

/// Whether a person's mesh still has the points it was made with: remeshed,
/// decimated or cut, the numbers have nothing left to move.
pub fn is_whole(mesh: &MeshData, person: &AddHumanParams) -> bool {
    mesh.num_verts() as usize == kreate_human::point_count(person.of_model())
}

/// Whether a parameter does anything for such a person, or a panel is to leave
/// it out: only a scanned one is somebody.
pub fn answers(params: &PropertyMap, name: &str) -> bool {
    !matches!(name, "individual" | "difference")
        || AddHumanParams::from_map(params).of_model() == Model::Scanned
}

#[derive(Clone, Copy, PartialEq)]
enum Paint {
    Skin,
    Eyes,
}

/// A person's picture as an image. The last one made is kept: a panel being
/// dragged asks for the same skin again and again, and people who look alike
/// then have one skin in memory between them.
fn picture(
    name: &str,
    look: Option<&Look>,
    make: impl FnOnce() -> Picture,
) -> Result<Image, OpError> {
    static LAST: Mutex<Vec<(String, Option<Look>, Image)>> = Mutex::new(Vec::new());
    let last = || LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, image)) = last()
        .iter()
        .find(|(n, l, _)| n == name && l.as_ref() == look)
    {
        return Ok(image.clone());
    }
    let made = make();
    let mut image = kreate_io::image_import::image_from_rgba8(
        name,
        made.size,
        made.size,
        &made.rgba,
        kreate_scene::ColorSpace::Srgb,
    )
    .map_err(|e| OpError::Failed(e.to_string()))?;
    // The pixels are nowhere but here, and the file is to have them.
    image.source = kreate_scene::image::Source::Painted;
    let mut last = last();
    last.retain(|(n, _, _)| n != name);
    last.push((name.into(), look.copied(), image.clone()));
    Ok(image)
}

/// Puts an image on a material: over the one it has where that is a person's
/// picture nobody else shows, and otherwise as a new one — a photograph put on
/// it by hand is not painted over.
fn wear(d: &mut Document, id: MaterialId, image: Image) {
    let worn = d.material(id).and_then(|m| m.base_color_image);
    let shown = d
        .materials()
        .filter(|(_, m)| worn.is_some() && m.base_color_image == worn)
        .count();
    // A scanned person's skin is twice as fine as a drawn one's, and a drawn
    // one may just have become that.
    let near = |a: u32, b: u32| a == b || a == 2 * b || b == 2 * a;
    let (across, down) = (image.width(), image.height());
    let old = worn.filter(|_| shown == 1).and_then(|i| d.image_mut(i));
    let ours = |old: &&mut Image| {
        old.source == kreate_scene::image::Source::Painted
            && near(old.width(), across)
            && near(old.height(), down)
            && old.format == image.format
    };
    if let Some(old) = old.filter(ours) {
        old.take_pixels(&image);
        return;
    }
    let image = d.add_image(image);
    if let Some(m) = d.material_mut(id) {
        m.base_color_image = Some(image);
    }
}

/// Paints a person's skin or eyes on the material that has them.
fn paint(d: &mut Document, id: MaterialId, what: Paint, look: &Look) -> Result<(), OpError> {
    match what {
        Paint::Skin => {
            // Its eyes are another picture's.
            let of = Look {
                iris: [0.0; 3],
                ..*look
            };
            let image = picture("Skin", Some(&of), || kreate_human::skin_picture(look))?;
            wear(d, id, image);
            if let Some(m) = d.material_mut(id) {
                // What comes back from below is redder than what does not go
                // in: blood is what it meets there.
                let [r, g, b] = look.skin.map(|x| x as f32);
                m.layers.subsurface_color = SceneRgb::new((r * 1.3).min(0.95), g * 0.9, b * 0.8);
            }
            Ok(())
        }
        Paint::Eyes => {
            let of = Look {
                iris: look.iris,
                ..Look::default()
            };
            let image = picture("Eyes", Some(&of), || kreate_human::eye_picture(look))?;
            wear(d, id, image);
            Ok(())
        }
    }
}

/// The materials of a new person, in the order of [`kreate_human::SLOTS`].
/// Its skin, its suit and its eyes are its own; teeth are teeth.
fn materials(d: &mut Document, look: &Look) -> Result<Vec<Option<MaterialId>>, OpError> {
    let own = |d: &mut Document, name: &str, dress: fn(&mut Material)| {
        let mut m = Material {
            name: name.into(),
            ..Default::default()
        };
        dress(&mut m);
        d.add_material(m)
    };
    let skin = own(d, "Skin", |m| {
        m.base_color = SceneRgb::new(1.0, 1.0, 1.0);
        m.roughness = 0.5;
        m.layers.subsurface = 0.0;
        m.layers.subsurface_radius = 0.004;
    });
    paint(d, skin, Paint::Skin, look)?;
    let suit = own(d, "Suit", |m| {
        m.base_color = SceneRgb::new(0.05, 0.075, 0.11);
        m.roughness = 0.75;
        m.layers.sheen_color = SceneRgb::new(0.06, 0.07, 0.09);
        m.layers.sheen_roughness = 0.4;
    });
    let eyes = own(d, "Eyes", |m| {
        m.base_color = SceneRgb::new(1.0, 1.0, 1.0);
        m.roughness = 0.35;
        // Always wet.
        m.layers.coat = 1.0;
        m.layers.coat_roughness = 0.02;
    });
    paint(d, eyes, Paint::Eyes, look)?;
    let mouth = material(d, "Mouth", |m| {
        m.base_color = SceneRgb::new(0.32, 0.075, 0.07);
        m.roughness = 0.3;
    });
    let teeth = material(d, "Teeth", |m| {
        m.base_color = SceneRgb::new(0.72, 0.67, 0.56);
        m.roughness = 0.2;
    });
    let lashes = lashes(d, look.model)?;
    Ok([skin, suit, eyes, mouth, teeth, lashes].map(Some).to_vec())
}

/// The lashes everybody of a model has.
fn lashes(d: &mut Document, model: Model) -> Result<MaterialId, OpError> {
    let name = match model {
        Model::Drawn => "Lashes",
        // On strips of another shape, so with another picture.
        Model::Scanned => "Fine Lashes",
    };
    let id = material(d, name, |m| {
        m.base_color = SceneRgb::new(1.0, 1.0, 1.0);
        m.roughness = 0.6;
        m.double_sided = true;
        // Hairs drawn on a strip, clear between.
        m.alpha_clip = Some(0.4);
    });
    if d.material(id).is_some_and(|m| m.base_color_image.is_none()) {
        let image = picture(name, None, || kreate_human::lash_picture(model))?;
        wear(d, id, image);
    }
    Ok(id)
}

/// A person: a figure standing in a plain suit, whose age, build and face
/// are its parameters, with eyes, teeth and lashes, ready to dress, to
/// sculpt, or with `skeleton` to pose. Changed after with `object.human_set`
/// or in the Properties editor's Person panel.
pub struct AddHuman;

impl Operator for AddHuman {
    type Params = AddHumanParams;
    fn id() -> &'static str {
        ADD
    }
    fn label() -> &'static str {
        "Add Person"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let figure = params.figure();
        let mesh = kreate_human::mesh(&figure, weight_layer);
        let d = doc.document_mut();
        let slots = materials(d, &params.look())?;
        let name = d.unique_object_name("Person");
        let id = d.add_mesh_object(name, mesh);
        let mesh_id = d.object(id).and_then(|o| o.mesh()).expect("a mesh");
        d.set_mesh_slots(mesh_id, slots);
        let angles = DVec3::from_array(params.rotation);
        let o = d.object_mut(id).expect("just added");
        o.transform.translation = DVec3::from_array(params.location);
        if angles.is_finite() {
            o.transform.rotation = kreate_scene::animation::from_euler(angles);
        }
        o.generator = Some(params.line());
        d.selection.clear();
        d.selection.add(id);
        d.selection.active = Some(id);
        if params.expressions {
            give_expressions(d, id, mesh_id, &figure);
        }
        if params.skeleton {
            give_skeleton(d, id, mesh_id, &figure);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct HumanSetParams {
    /// The person's line with its new parameters, as get_scene gives it:
    /// `kreate.ops.object.add_human(age=60, nose_hump=0.5)`. What it leaves
    /// out goes back to the default.
    pub call: String,
}

/// Changes the active person, or the one whose skeleton is active, to a line
/// with other parameters. Its points are moved rather than made again: what
/// was sculpted or painted on it, its pose, its place and its materials stay.
/// Only another `model` has other points: what was sculpted or painted on it
/// goes then, and its pose, its place and its materials still stay.
pub struct HumanSet;

impl Operator for HumanSet {
    type Params = HumanSetParams;
    fn id() -> &'static str {
        "object.human_set"
    }
    fn label() -> &'static str {
        "Set Person"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        ctx.mode.acts_on() == crate::mode::ActsOn::Objects
            && doc
                .selection
                .active
                .is_some_and(|id| person(doc, id).is_some())
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let (id, line) = d
            .selection
            .active
            .and_then(|id| person(d, id))
            .ok_or_else(|| OpError::Failed("select a person".into()))?;
        let old = read_line(line)?;
        let new = read_line(&params.call)?;
        change(doc.document_mut(), id, &old, &new)?;
        Ok(OpResult::Finished)
    }
}

/// Gives the active person what `how` turns on, and says who it is; `None`
/// when no person is active.
pub(super) fn give(
    d: &mut Document,
    how: impl Fn(&mut AddHumanParams),
) -> Result<Option<ObjectId>, OpError> {
    let Some((id, line)) = d.selection.active.and_then(|id| person(d, id)) else {
        return Ok(None);
    };
    let old = read_line(line)?;
    let mut new = old.clone();
    how(&mut new);
    if new != old {
        change(d, id, &old, &new)?;
    }
    Ok(Some(id))
}

fn change(
    d: &mut Document,
    id: ObjectId,
    old: &AddHumanParams,
    new: &AddHumanParams,
) -> Result<(), OpError> {
    let mesh_id = d
        .object(id)
        .and_then(|o| o.mesh())
        .ok_or_else(|| OpError::Failed("the person has no mesh".into()))?;
    if !d.mesh(mesh_id).is_some_and(|m| is_whole(m, old)) {
        return Err(OpError::Failed(
            "this person's mesh has been cut or remeshed: its points are no longer those \
             the numbers move. Undo that, or add a new person"
                .into(),
        ));
    }
    let (before, after) = (old.figure(), new.figure());
    let other_model = before.model != after.model;
    if other_model {
        let haired = d
            .mesh(mesh_id)
            .is_some_and(|m| m.attributes().contains(&weight_layer(HAIR)));
        if let Some(mesh) = d.mesh_mut(mesh_id) {
            *mesh = kreate_human::mesh(&after, weight_layer);
        }
        if haired {
            grow_on_scalp(d, mesh_id, after.model);
        }
        // The shapes made by hand were of the points that are gone. The
        // expressions are given again below, and keep how far they are pulled.
        drop_shapes(d, mesh_id, |name| {
            kreate_human::expressions().iter().any(|e| e == name)
        });
        let lashes = lashes(d, after.model)?;
        let mut slots = d.mesh_slots(mesh_id).to_vec();
        if let Some(slot) = slots.get_mut(LASHES) {
            *slot = Some(lashes);
        }
        d.set_mesh_slots(mesh_id, slots);
    } else if before.points != after.points {
        reshape(d, mesh_id, &before, &after);
    }
    if old.expressions != new.expressions || other_model {
        if new.expressions {
            give_expressions(d, id, mesh_id, &after);
        } else {
            take_expressions(d, mesh_id);
        }
    }
    let rig = skeleton_of(d, id);
    if let Some(armature) = rig.and_then(|rig| d.armature_of(rig)).map(|(a, _)| a) {
        if before.bones != after.bones {
            move_bones(
                d.armature_mut(armature).expect("its bones"),
                &before,
                &after,
            );
        }
    }
    match (rig, old.skeleton, new.skeleton) {
        (None, _, true) => give_skeleton(d, id, mesh_id, &after),
        (Some(rig), true, false) => take_skeleton(d, id, rig),
        _ => {}
    }
    repaint(d, mesh_id, &old.look(), &new.look())?;
    dye(d, id, mesh_id, old.hair_color, new.hair_color);
    // Every object showing this mesh shows the new person.
    let line = new.line();
    let alike: Vec<ObjectId> = d
        .objects()
        .filter(|(other, o)| o.mesh() == Some(mesh_id) && person(d, *other).is_some())
        .map(|(id, _)| id)
        .collect();
    for id in alike {
        if let Some(o) = d.object_mut(id) {
            o.generator = Some(line.clone());
        }
    }
    Ok(())
}

/// Moves a mesh from one figure to another, and its expressions with it.
fn reshape(d: &mut Document, mesh_id: MeshId, before: &Figure, after: &Figure) {
    let Some(mesh) = d.mesh_mut(mesh_id) else {
        return;
    };
    for ((p, a), b) in mesh
        .positions_mut()
        .iter_mut()
        .zip(&before.points)
        .zip(&after.points)
    {
        // Straight to where it goes when it is where it was put, so that
        // going back and forth does not add up.
        *p = if p == a { *b } else { *p + (*b - *a) };
    }
    let names = kreate_human::expressions();
    let layer = |name: &str| kreate_scene::shape::layer(name);
    if !names.iter().any(|n| mesh.attributes().contains(&layer(n))) {
        return;
    }
    let (old, new) = (
        kreate_human::expression_moves(before),
        kreate_human::expression_moves(after),
    );
    for ((name, old), new) in names.iter().zip(&old).zip(&new) {
        let Some(AttrData::F32x3(kept)) =
            mesh.attributes().get(&layer(name)).map(|l| l.data.clone())
        else {
            continue;
        };
        if kept.len() != new.len() {
            continue;
        }
        let moved = kept.iter().zip(old).zip(new);
        let moved = moved.map(|((k, a), b)| if k == a { *b } else { *k + (*b - *a) });
        mesh.attributes_mut().insert(
            &layer(name),
            Domain::Point,
            AttrData::F32x3(Arc::new(moved.collect())),
        );
    }
}

/// The expressions as shape keys, those it does not have yet.
fn give_expressions(d: &mut Document, id: ObjectId, mesh_id: MeshId, figure: &Figure) {
    let names = kreate_human::expressions();
    let moves = kreate_human::expression_moves(figure);
    if let Some(mesh) = d.mesh_mut(mesh_id) {
        for (name, m) in names.iter().zip(moves) {
            let layer = kreate_scene::shape::layer(name);
            if !mesh.attributes().contains(&layer) {
                let data = AttrData::F32x3(Arc::new(m));
                mesh.attributes_mut().insert(&layer, Domain::Point, data);
            }
        }
    }
    let mut sharing: Vec<ObjectId> = d
        .objects()
        .filter(|(_, o)| o.mesh() == Some(mesh_id))
        .map(|(id, _)| id)
        .collect();
    if !sharing.contains(&id) {
        sharing.push(id);
    }
    for id in sharing {
        let Some(o) = d.object_mut(id) else { continue };
        for name in names {
            if !o.shape_keys.iter().any(|k| k.name == *name) {
                o.shape_keys.push(ShapeKey {
                    name: name.clone(),
                    value: 0.0,
                });
            }
        }
    }
}

fn take_expressions(d: &mut Document, mesh_id: MeshId) {
    let names = kreate_human::expressions();
    if let Some(mesh) = d.mesh_mut(mesh_id) {
        for name in names {
            mesh.attributes_mut()
                .remove(&kreate_scene::shape::layer(name));
        }
    }
    drop_shapes(d, mesh_id, |name| !names.iter().any(|n| n == name));
}

/// Takes the shape keys `keep` says no to off every object showing a mesh.
fn drop_shapes(d: &mut Document, mesh_id: MeshId, keep: impl Fn(&str) -> bool) {
    let sharing: Vec<ObjectId> = d
        .objects()
        .filter(|(_, o)| o.mesh() == Some(mesh_id))
        .map(|(id, _)| id)
        .collect();
    for id in sharing {
        let Some(o) = d.object_mut(id) else { continue };
        o.shape_keys.retain(|k| keep(&k.name));
        if o.active_shape.as_ref().is_some_and(|n| !keep(n)) {
            o.active_shape = None;
        }
    }
}

/// The armature object a person's skin follows.
pub(super) fn skeleton_of(d: &Document, id: ObjectId) -> Option<ObjectId> {
    let rig = d.object_by_uid(d.object(id)?.skin?)?;
    d.armature_of(rig).map(|_| rig)
}

/// A skeleton for a person, where it stands, its skin following it.
fn give_skeleton(d: &mut Document, id: ObjectId, mesh_id: MeshId, figure: &Figure) {
    let Some(o) = d.object(id) else { return };
    let name = d.unique_object_name(&format!("{} Skeleton", o.name));
    let mut armature = Armature::new(&name);
    armature.bones.clear();
    for joint in &figure.bones {
        let parent = joint.parent.and_then(|p| armature.bone_index(p));
        let connected = parent.is_some_and(|p| armature.bones[p].tail.distance(joint.head) < 1e-6);
        armature.add_bone(Bone {
            name: joint.name.into(),
            parent,
            head: joint.head,
            tail: joint.tail,
            connected,
            ..Default::default()
        });
    }
    armature.in_front = true;
    let armature = d.add_armature(armature);
    let mut rig = Object::new(name, ObjectData::Armature(armature));
    // Where the person is, and under what it is under.
    let (above, stands) = (o_parent(d, id), d.world_transform(id));
    rig.transform = kreate_math::DTransform::from_affine(stands);
    let rig = d.add_object(rig);
    if let Some(above) = above {
        let _ = d.set_parent(rig, Some(above));
    }
    if d.set_parent(id, Some(rig)).is_err() {
        return;
    }
    let uid = d.object_uid(rig);
    // The weights, unless it has some: they may have been painted since.
    let missing = |m: &MeshData| {
        let has = |b: &kreate_human::Joint| {
            let layer = weight_layer(b.name);
            m.attributes().contains(&layer)
        };
        !figure.bones.iter().any(has)
    };
    if d.mesh(mesh_id).is_some_and(missing) {
        let made = kreate_human::mesh(figure, weight_layer);
        if let Some(mesh) = d.mesh_mut(mesh_id) {
            for bone in &figure.bones {
                let layer = weight_layer(bone.name);
                if let Some(l) = made.attributes().get(&layer) {
                    mesh.attributes_mut()
                        .insert(&layer, Domain::Point, l.data.clone());
                }
            }
        }
    }
    if let Some(o) = d.object_mut(id) {
        o.skin = uid;
    }
    // Moved together until one is picked alone.
    d.selection.add(rig);
    d.selection.active = Some(id);
}

fn o_parent(d: &Document, id: ObjectId) -> Option<ObjectId> {
    d.object(id).and_then(|o| o.parent)
}

fn take_skeleton(d: &mut Document, id: ObjectId, rig: ObjectId) {
    let above = o_parent(d, rig);
    let _ = d.set_parent(id, above);
    if let Some(o) = d.object_mut(id) {
        o.skin = None;
    }
    // Another mesh may follow it, a coat put on the person: it stays then.
    let uid = d.object_uid(rig);
    if !d.objects().any(|(_, o)| o.skin == uid) {
        d.remove_object(rig);
    }
    d.selection.active = Some(id);
}

/// Moves each bone as its joint moves, keeping what was changed by hand.
fn move_bones(armature: &mut Armature, before: &Figure, after: &Figure) {
    let joints: HashMap<&str, _> = before
        .bones
        .iter()
        .zip(&after.bones)
        .map(|(a, b)| (a.name, (a, b)))
        .collect();
    let to = |p: DVec3, a: DVec3, b: DVec3| if p == a { b } else { p + (b - a) };
    for bone in &mut armature.bones {
        if let Some((a, b)) = joints.get(bone.name.as_str()) {
            bone.head = to(bone.head, a.head, b.head);
            bone.tail = to(bone.tail, a.tail, b.tail);
        }
    }
    armature.reconnect();
}

/// Paints the skin and the eyes again where what they are painted from has
/// changed; a skin painted by hand is left alone until then.
fn repaint(d: &mut Document, mesh_id: MeshId, old: &Look, new: &Look) -> Result<(), OpError> {
    let eyes = old.iris != new.iris;
    let skin = Look {
        iris: old.iris,
        ..*new
    } != *old;
    for (slot, what, changed) in [(0, Paint::Skin, skin), (2, Paint::Eyes, eyes)] {
        let Some(Some(id)) = d.mesh_slots(mesh_id).get(slot).copied() else {
            continue;
        };
        if !changed {
            continue;
        }
        let id = own_material(d, mesh_id, slot, id);
        paint(d, id, what, new)?;
    }
    Ok(())
}

/// The material in a slot, its own: a copy of a person shares it with the
/// one it is a copy of, until one of them is painted.
fn own_material(d: &mut Document, mesh_id: MeshId, slot: usize, id: MaterialId) -> MaterialId {
    let others = d
        .meshes()
        .any(|(m, _)| m != mesh_id && d.mesh_slots(m).contains(&Some(id)));
    let Some(m) = d.material(id).filter(|_| others) else {
        return id;
    };
    // Its picture is made new; the maps put on it by hand are the same.
    let copy = Material {
        base_color_image: None,
        ..m.clone()
    };
    let copy = d.add_material(copy);
    let mut slots = d.mesh_slots(mesh_id).to_vec();
    slots[slot] = Some(copy);
    d.set_mesh_slots(mesh_id, slots);
    copy
}

#[cfg(test)]
mod tests {
    use super::super::human_params::{BODY, GROUPS, LOOK, OPTIONS};
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::OperatorRegistry;
    use glam::Vec3;

    struct Scene {
        r: OperatorRegistry,
        h: History,
        doc: Document,
    }

    impl Scene {
        fn new() -> Self {
            let mut r = OperatorRegistry::new();
            crate::register_builtin(&mut r);
            Self {
                r,
                h: History::new(),
                doc: Document::new(),
            }
        }
        fn run(&mut self, line: &str) -> Result<OpResult, OpError> {
            let call = crate::script::parse_call(&self.r, line).expect("it reads");
            let ctx = Context { mode: Mode::Object };
            self.h
                .dispatch(&self.r, &mut self.doc, &ctx, call.op_id, &call.params)
        }
        fn set(&mut self, args: &str) {
            let line = format!("kreate.ops.object.add_human({args})");
            self.run(&format!("kreate.ops.object.human_set(call={line:?})"))
                .unwrap_or_else(|e| panic!("{args}: {e:?}"));
        }
        fn person(&self) -> (ObjectId, MeshId) {
            let active = self.doc.selection.active.expect("active");
            let (id, _) = person(&self.doc, active).expect("a person");
            (id, self.doc.object(id).unwrap().mesh().unwrap())
        }
        fn mesh(&self) -> &MeshData {
            self.doc.mesh(self.person().1).unwrap()
        }
        fn tall(&self) -> f32 {
            let b = self.mesh().bounds();
            b.max.z - b.min.z
        }
    }

    /// Every slider of the figure has its parameter, with its limits, and
    /// its place in the panel; and there is no parameter that does nothing.
    #[test]
    fn the_parameters_are_the_figures_sliders() {
        let grouped: Vec<&str> = GROUPS.iter().flat_map(|g| g.1).copied().collect();
        for s in kreate_human::sliders() {
            let desc = AddHumanParams::schema().iter().find(|d| d.name == s.name);
            let desc = desc.unwrap_or_else(|| panic!("no parameter for {}", s.name));
            assert_eq!(desc.min.is_some_and(|m| m < 0.0), s.signed, "{}", s.name);
            assert!(!desc.doc.is_empty(), "{}", s.name);
            assert_eq!(grouped.iter().filter(|g| **g == s.name).count(), 1);
        }
        let known: Vec<&str> = grouped
            .into_iter()
            .chain(BODY)
            .chain(LOOK)
            .chain(OPTIONS)
            .chain(["location", "rotation"])
            .collect();
        assert_eq!(known.len(), AddHumanParams::schema().len());
        for desc in AddHumanParams::schema() {
            assert!(known.contains(&desc.name), "{}", desc.name);
        }
    }

    /// Added, then changed from its line, moved and sculpted meanwhile: the
    /// same object where it was moved to, with the dent still in it; and an
    /// undo takes the change back.
    #[test]
    fn a_person_is_changed_and_keeps_what_was_done_to_it() {
        let mut s = Scene::new();
        s.run("kreate.ops.object.add_human(height=1.6)").unwrap();
        let (id, mesh_id) = s.person();
        assert!((s.tall() - 1.6).abs() < 1e-3);
        s.doc.object_mut(id).unwrap().transform.translation = DVec3::X;
        let dent = Vec3::new(0.0, 0.004, 0.0);
        s.doc.mesh_mut(mesh_id).unwrap().positions_mut()[100] += dent;
        s.set("height=1.85, nose_width=1.0, gender=1.0");
        assert_eq!(s.doc.object_count(), 1);
        assert!((s.tall() - 1.85).abs() < 1e-3);
        let made = read_line(s.doc.object(id).unwrap().generator.as_deref().unwrap()).unwrap();
        assert_eq!((made.height, made.nose_width), (1.85, 1.0));
        let off = s.mesh().positions()[100] - made.figure().points[100];
        assert!((off - dent).length() < 1e-5, "{off}");
        assert_eq!(s.mesh().positions()[5000], made.figure().points[5000]);
        assert_eq!(s.doc.object(id).unwrap().transform.translation, DVec3::X);
        assert!(s.h.undo(&mut s.doc));
        assert!((s.tall() - 1.6).abs() < 1e-3);
    }

    /// With a skeleton its skin follows the bones, which are where the new
    /// numbers' joints are after a change; and it can be taken away and given
    /// again where the person stands.
    #[test]
    fn a_skeleton_comes_and_goes_and_grows_with_the_person() {
        let mut s = Scene::new();
        s.run("kreate.ops.object.add_human(skeleton=True, location=(2, 0, 0))")
            .unwrap();
        let (id, _) = s.person();
        let rig = skeleton_of(&s.doc, id).expect("its skeleton");
        assert_eq!(s.doc.object(id).unwrap().parent, Some(rig));
        let head = |s: &Scene, rig| {
            let (_, a) = s.doc.armature_of(rig).unwrap();
            let bone = a.bone_index("Head").expect("a head");
            assert_eq!(a.bones.len(), 51);
            assert!(a.bones[a.bone_index("ForeArm.L").unwrap()].connected);
            a.bones[bone].tail.z
        };
        let before = head(&s, rig);
        // Picked by its skeleton, it is the same person.
        s.doc.selection.active = Some(rig);
        s.set("skeleton=True, height=2.0");
        assert!(head(&s, rig) > before + 0.15);
        let x = |s: &Scene, id| s.doc.world_transform(id).translation.x;
        assert!((x(&s, id) - 2.0).abs() < 1e-9);
        s.set("height=2.0");
        assert_eq!(s.doc.object_count(), 1);
        assert!(s.doc.object(id).unwrap().skin.is_none());
        assert!((x(&s, id) - 2.0).abs() < 1e-9);
        s.set("skeleton=True, height=2.0");
        let rig = skeleton_of(&s.doc, id).expect("a new one");
        assert!((x(&s, rig) - 2.0).abs() < 1e-9 && (x(&s, id) - 2.0).abs() < 1e-9);
    }

    /// Expressions are shape keys that follow the face, and go when asked.
    #[test]
    fn expressions_are_shape_keys_of_the_face_it_has() {
        let mut s = Scene::new();
        s.run("kreate.ops.object.add_human(expressions=True)")
            .unwrap();
        let (id, _) = s.person();
        assert_eq!(s.doc.object(id).unwrap().shape_keys.len(), 52);
        let wide = |s: &Scene| {
            let layer = kreate_scene::shape::layer("jawOpen");
            let Some(AttrData::F32x3(v)) = s.mesh().attributes().get(&layer).map(|l| &l.data)
            else {
                panic!("no such key");
            };
            v.iter().map(|m| m.length()).fold(0.0, f32::max)
        };
        let grown = wide(&s);
        s.set("expressions=True, age=2");
        assert!(wide(&s) < grown * 0.95, "{} {grown}", wide(&s));
        s.set("age=2");
        assert!(s.doc.object(id).unwrap().shape_keys.is_empty());
        let layer = kreate_scene::shape::layer("jawOpen");
        assert!(!s.mesh().attributes().contains(&layer));
    }

    /// Its colours are painted when they change and only then, and a copy's
    /// are its own once they do.
    #[test]
    fn painting_one_person_leaves_its_copy_alone() {
        let mut s = Scene::new();
        s.run("kreate.ops.object.add_human()").unwrap();
        let (first, first_mesh) = s.person();
        let skin = |s: &Scene, mesh: MeshId| {
            let id = s.doc.mesh_slots(mesh)[0].unwrap();
            s.doc.material(id).unwrap().base_color_image.unwrap()
        };
        let image = skin(&s, first_mesh);
        let revision = s.doc.image(image).unwrap().clone();
        s.set("age=50");
        assert!(s.doc.image(image).unwrap().shares_pixels(&revision));
        s.run("kreate.ops.object.duplicate()").unwrap();
        let (second, second_mesh) = s.person();
        assert!(first != second && first_mesh != second_mesh);
        assert_eq!(skin(&s, second_mesh), image);
        s.set("age=50, skin_color=(0.1, 0.05, 0.03)");
        assert_ne!(skin(&s, second_mesh), image);
        assert!(s.doc.image(image).unwrap().shares_pixels(&revision));
        // The one that is alone with it is painted in place.
        let own = skin(&s, second_mesh);
        s.set("age=50, skin_color=(0.2, 0.1, 0.06)");
        assert_eq!(skin(&s, second_mesh), own);
        assert!(!s.doc.image(own).unwrap().shares_pixels(&revision));
        // A photograph put on it is left, and the paint is a picture beside.
        s.doc.image_mut(own).unwrap().source = kreate_scene::image::Source::File("me.png".into());
        s.set("age=50, skin_color=(0.3, 0.1, 0.06)");
        assert_ne!(skin(&s, second_mesh), own);
        // Teeth are the same for everybody.
        assert_eq!(
            s.doc.mesh_slots(first_mesh)[4],
            s.doc.mesh_slots(second_mesh)[4]
        );
    }

    /// Another model is another mesh on the same object: where it stands, its
    /// skeleton with its pose, its expressions with how far they are pulled and
    /// its materials stay; and an undo takes it back.
    #[test]
    fn a_person_of_another_model_is_the_same_object() {
        let mut s = Scene::new();
        s.run(
            "kreate.ops.object.add_human(skeleton=True, expressions=True, height=1.7, \
             location=(2, 0, 0))",
        )
        .unwrap();
        let (id, mesh_id) = s.person();
        let rig = skeleton_of(&s.doc, id).expect("its skeleton");
        let o = s.doc.object_mut(id).unwrap();
        let key = o.shape_keys.iter_mut().find(|k| k.name == "jawOpen");
        key.expect("a jaw").value = 0.5;
        o.shape_keys.push(ShapeKey {
            name: "By Hand".into(),
            value: 1.0,
        });
        let (materials, images) = (s.doc.materials().count(), s.doc.images().count());
        let skin = s.doc.mesh_slots(mesh_id)[0];
        s.set("model=\"scanned\", skeleton=True, expressions=True, height=1.7");
        assert_eq!(s.person(), (id, mesh_id));
        assert_eq!(skeleton_of(&s.doc, id), Some(rig));
        s.mesh().assert_valid();
        assert_eq!(
            s.mesh().num_verts() as usize,
            kreate_human::point_count(Model::Scanned)
        );
        assert!((s.tall() - 1.7).abs() < 1e-3);
        assert!((s.doc.world_transform(id).translation.x - 2.0).abs() < 1e-9);
        let o = s.doc.object(id).unwrap();
        assert_eq!(o.shape_keys.len(), 52);
        assert!(o
            .shape_keys
            .iter()
            .any(|k| k.name == "jawOpen" && k.value == 0.5));
        let layer = kreate_scene::shape::layer("jawOpen");
        assert!(s.mesh().attributes().contains(&layer));
        // Its joints are the new figure's.
        let made = read_line(o.generator.as_deref().unwrap()).unwrap().figure();
        let (_, a) = s.doc.armature_of(rig).unwrap();
        for joint in &made.bones {
            let bone = &a.bones[a.bone_index(joint.name).expect("the same bones")];
            assert!((bone.head - joint.head).length() < 1e-9, "{}", joint.name);
        }
        // Its skin is painted on the material it had, in the picture it had;
        // the lashes alone are others.
        assert_eq!(s.doc.mesh_slots(mesh_id)[0], skin);
        assert_eq!(s.doc.materials().count(), materials + 1);
        assert_eq!(s.doc.images().count(), images + 1);
        let shown = s.doc.material(skin.unwrap()).unwrap().base_color_image;
        assert_eq!(s.doc.image(shown.unwrap()).unwrap().width(), 2048);
        assert!(s.h.undo(&mut s.doc));
        assert_eq!(
            s.mesh().num_verts() as usize,
            kreate_human::point_count(Model::Drawn)
        );
        assert_eq!(s.doc.object(id).unwrap().shape_keys.len(), 53);
    }

    /// One scanned person after another: the same mesh moved, each somebody
    /// else, and the panel offers the number to scanned ones alone.
    #[test]
    fn an_individual_is_a_number_of_a_scanned_person() {
        let mut s = Scene::new();
        s.run("kreate.ops.object.add_human(model=\"scanned\", height=1.7)")
            .unwrap();
        let (_, mesh_id) = s.person();
        let dent = Vec3::new(0.0, 0.004, 0.0);
        s.doc.mesh_mut(mesh_id).unwrap().positions_mut()[100] += dent;
        let middle = s.mesh().positions().to_vec();
        s.set("model=\"scanned\", height=1.7, individual=7");
        let seventh = s.mesh().positions().to_vec();
        assert!(seventh != middle && (s.tall() - 1.7).abs() < 1e-3);
        let made =
            read_line("kreate.ops.object.add_human(model=\"scanned\", height=1.7, individual=7)");
        let made = made.unwrap();
        assert!((seventh[100] - dent - made.figure().points[100]).length() < 1e-5);
        assert!(answers(&made.to_map(), "individual"));
        assert!(answers(&made.to_map(), "age"));
        let drawn = AddHumanParams::default().to_map();
        assert!(!answers(&drawn, "individual") && !answers(&drawn, "difference"));
        assert!(answers(&drawn, "model"));
    }

    /// A mesh with other points is refused, in words, and a line that is not
    /// a person's too.
    #[test]
    fn a_mesh_that_is_no_longer_a_person_is_refused() {
        let mut s = Scene::new();
        s.run("kreate.ops.object.add_human()").unwrap();
        assert!(s
            .run("kreate.ops.object.human_set(call=\"kreate.ops.object.add_wall()\")")
            .is_err());
        let (_, mesh_id) = s.person();
        *s.doc.mesh_mut(mesh_id).unwrap() =
            kreate_mesh::arch::wall(1.0, 1.0, 0.1, Default::default());
        let said = s.run("kreate.ops.object.human_set(call=\"kreate.ops.object.add_human()\")");
        assert!(format!("{said:?}").contains("remeshed"), "{said:?}");
    }

    /// A panel shows the height a person has, and the line has none until one
    /// is set.
    #[test]
    fn a_height_that_was_not_asked_for_is_told_and_not_kept() {
        let height = |m: &PropertyMap| m.get("height").and_then(PropertyValue::as_float);
        let mut map = read_line("kreate.ops.object.add_human(gender=1)")
            .unwrap()
            .to_map();
        let told = tell_height(&mut map);
        assert_eq!(height(&map), Some(1.76));
        untell_height(&mut map, told);
        assert_eq!(height(&map), Some(0.0));
        let told = tell_height(&mut map);
        map.set("height", PropertyValue::Float(1.8));
        untell_height(&mut map, told);
        assert_eq!(height(&map), Some(1.8));
        assert_eq!(tell_height(&mut map), None);
    }

    /// The line is what differs from any person, and limits hold a file's.
    #[test]
    fn a_persons_line_is_short_and_held_to_its_limits() {
        let p = AddHumanParams {
            age: 40.0,
            location: [1.0; 3],
            ..Default::default()
        };
        assert_eq!(p.line(), "kreate.ops.object.add_human(age=40.0)");
        let read = read_line("kreate.ops.object.add_human(age=4000, nose_width=-9)").unwrap();
        assert_eq!((read.age, read.nose_width), (90.0, -1.5));
    }
}
