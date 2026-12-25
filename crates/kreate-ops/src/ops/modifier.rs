//! Operators that edit an object's modifier stack.
//!
//! The stack is document state, so every change to it goes through an operator
//! like every other document change — there is no "the panel writes it
//! directly" shortcut. That is what makes a modifier undoable, scriptable and
//! recordable without any of those being thought about here.
//!
//! # One setter per kind, rather than one generic one
//!
//! A single `modifier_set { index, field, value }` would need its own reflection
//! layer over the parameter structs and would give the properties panel nothing
//! to draw. A setter per kind carries that kind's parameters as ordinary
//! reflected fields, so the existing schema-driven property editor draws the
//! panel with the right ranges, units and tooltips, and adding a fourth modifier
//! adds its panel.
//!
//! Every one of these acts on the **active** object, which is the object whose
//! properties the panel is showing. Applying a modifier change to every selected
//! object would be a different operation and a surprising default: the user is
//! looking at one stack.

use kreate_mesh::modifiers::{
    ArrayParams, BevelParams, BooleanOp, DecimateParams, DeformMode, DisplaceParams, MirrorParams,
    ScrewParams, ShrinkwrapParams, SimpleDeformParams, SolidifyParams, SubdivideParams,
    WeightedNormalParams, WeldParams, WrapMode,
};
use kreate_ops_derive::OpParams;
use kreate_scene::modifier::{BooleanModifier, ModifierInstance, ModifierKind};
use kreate_scene::{DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};

/// The modifier kinds, in the order the "add" menu offers them.
pub const KINDS: &[&str] = &[
    "mirror",
    "subdivide",
    "array",
    "solidify",
    "bevel",
    "boolean",
    "path_array",
    "triangulate",
    "weld",
    "displace",
    "simple_deform",
    "screw",
    "decimate",
    "shrinkwrap",
    "weighted_normal",
    "openings",
];

fn kind_of(index: u32) -> ModifierKind {
    match index {
        0 => ModifierKind::Mirror(MirrorParams::default()),
        1 => ModifierKind::Subdivide(SubdivideParams::default()),
        3 => ModifierKind::Solidify(SolidifyParams::default()),
        4 => ModifierKind::Bevel(BevelParams::default()),
        5 => ModifierKind::Boolean(BooleanModifier::default()),
        6 => ModifierKind::PathArray(kreate_scene::modifier::PathArrayModifier::default()),
        7 => ModifierKind::Triangulate,
        8 => ModifierKind::Weld(WeldParams::default()),
        9 => ModifierKind::Displace(DisplaceParams::default()),
        10 => ModifierKind::SimpleDeform(SimpleDeformParams::default()),
        11 => ModifierKind::Screw(ScrewParams::default()),
        12 => ModifierKind::Decimate(DecimateParams::default()),
        13 => ModifierKind::Shrinkwrap(kreate_scene::modifier::ShrinkwrapModifier::default()),
        14 => ModifierKind::WeightedNormal(WeightedNormalParams::default()),
        15 => ModifierKind::Openings,
        _ => ModifierKind::Array(ArrayParams::default()),
    }
}

/// The object a modifier operator acts on.
///
/// Every operator here polls on this, so the `Cancelled` branch each `execute`
/// has for a missing target is not reached through the registry. It is still not
/// a panic: `Operator::execute` is public, an add-on can call it, and crashing a
/// user's session over a stale selection would be the wrong trade.
fn target(doc: &Document) -> Option<ObjectId> {
    let id = doc.selection.active?;
    let object = doc.object(id)?;
    // A linked datablock may not be edited, but a modifier stack belongs to the
    // *object*, so a linked mesh can still be mirrored locally. It is the object
    // that has to be local.
    object.linkage.is_editable().then_some(id)
}

/// Whether an object has a modifier at `index`.
fn has(doc: &Document, id: ObjectId, index: u32) -> bool {
    doc.object(id)
        .is_some_and(|o| (index as usize) < o.modifiers.len())
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddParams {
    /// Which modifier to add.
    #[param(variants(
        "mirror",
        "subdivide",
        "array",
        "solidify",
        "bevel",
        "boolean",
        "path_array",
        "triangulate",
        "weld",
        "displace",
        "simple_deform",
        "screw",
        "decimate",
        "shrinkwrap",
        "weighted_normal",
        "openings"
    ))]
    pub kind: u32,
}

/// Appends a modifier to the active object's stack.
pub struct Add;

impl Operator for Add {
    type Params = AddParams;

    fn id() -> &'static str {
        "object.modifier_add"
    }
    fn label() -> &'static str {
        "Add Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        // Appended rather than inserted at the top: the stack reads input at the
        // bottom and output at the top, so a new modifier acts on everything
        // already there, which is what a user adding one to a finished stack
        // means.
        doc.document_mut()
            .object_mut(id)
            .expect("target checked")
            .modifiers
            .push(ModifierInstance::new(kind_of(params.kind)));
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct IndexParams {
    /// Which entry in the stack, counting from the bottom.
    #[param(min = 0, unit = "count")]
    pub index: u32,
}

/// Removes one modifier from the active object's stack.
pub struct Remove;

impl Operator for Remove {
    type Params = IndexParams;

    fn id() -> &'static str {
        "object.modifier_remove"
    }
    fn label() -> &'static str {
        "Remove Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if !has(doc.document(), id, params.index) {
            return Ok(OpResult::Cancelled);
        }
        doc.document_mut()
            .object_mut(id)
            .expect("target checked")
            .modifiers
            .remove(params.index as usize);
        Ok(OpResult::Finished)
    }
}

/// Bakes one modifier into the mesh and takes it off the stack — Blender's
/// Apply. Only in object mode, and not for a mesh another object shares: the
/// other object would change too, which Blender refuses the same way.
pub struct Apply;

impl Operator for Apply {
    type Params = IndexParams;

    fn id() -> &'static str {
        "object.modifier_apply"
    }
    fn label() -> &'static str {
        "Apply Modifier"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        ctx.mode.acts_on() == crate::mode::ActsOn::Objects && target(doc).is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let d = doc.document();
        let Some(mesh) = d.object(id).and_then(|o| o.mesh()) else {
            return Ok(OpResult::Cancelled);
        };
        if d.mesh_users(mesh) > 1 {
            return Err(OpError::Failed(
                "a mesh used by more than one object cannot have a modifier applied".into(),
            ));
        }
        // A body is what its features build: there is no mesh of its own to
        // bake into, and baked into the empty one it holds the modifier was
        // taken off and its work with it.
        if d.object(id)
            .is_some_and(|o| !o.features.is_empty() || o.curve.is_some())
        {
            return Err(OpError::Failed(
                "a body built from sketches keeps its modifiers live: convert it to a mesh first (feature.to_mesh) to apply one".into(),
            ));
        }
        let Some(result) = kreate_scene::modifier::apply_one(d, id, params.index as usize) else {
            return Ok(OpResult::Cancelled);
        };
        let d = doc.document_mut();
        if let Some(m) = d.mesh_mut(mesh) {
            *m = result;
        }
        d.object_mut(id)
            .expect("target checked")
            .modifiers
            .remove(params.index as usize);
        Ok(OpResult::Finished)
    }
}

/// Switches one modifier on or off, keeping its parameters.
pub struct Toggle;

impl Operator for Toggle {
    type Params = IndexParams;

    fn id() -> &'static str {
        "object.modifier_toggle"
    }
    fn label() -> &'static str {
        "Toggle Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if !has(doc.document(), id, params.index) {
            return Ok(OpResult::Cancelled);
        }
        let object = doc.document_mut().object_mut(id).expect("target checked");
        let entry = &mut object.modifiers[params.index as usize];
        entry.enabled = !entry.enabled;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MoveParams {
    /// Which entry to move, counting from the bottom.
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// How far to move it. Negative is down the stack, towards the input.
    #[param(min = -64, max = 64, unit = "count")]
    pub offset: i32,
}

/// Reorders the stack.
///
/// The order is the whole meaning of a linear stack — mirroring a subdivision is
/// not subdividing a mirror — so moving an entry is a document change like any
/// other rather than a view preference.
pub struct Move;

impl Operator for Move {
    type Params = MoveParams;

    fn id() -> &'static str {
        "object.modifier_move"
    }
    fn label() -> &'static str {
        "Move Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some_and(|id| doc.object(id).is_some_and(|o| o.modifiers.len() > 1))
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if !has(doc.document(), id, params.index) || params.offset == 0 {
            return Ok(OpResult::Cancelled);
        }
        let object = doc.document_mut().object_mut(id).expect("target checked");
        let from = params.index as usize;
        // Clamped rather than refused: a user holding the "move up" button at the
        // top of the stack means "as far as it goes", and an error there would
        // read as the button being broken.
        let to = (from as i64 + params.offset as i64).clamp(0, object.modifiers.len() as i64 - 1)
            as usize;
        if to == from {
            return Ok(OpResult::Cancelled);
        }
        let entry = object.modifiers.remove(from);
        object.modifiers.insert(to, entry);
        Ok(OpResult::Finished)
    }
}

/// Writes a modifier's parameters, if the entry is of the expected kind.
///
/// The kind check is not paranoia: these operators are re-run from the adjust
/// panel and from scripts, where the stack may have changed since. Writing
/// mirror parameters over an array would be a silent replacement of one
/// modifier by another.
/// A modifier's parameters, in its setter operator's terms.
///
/// The panel edits this and hands it straight back to the operator, so the
/// values shown are the values applied — there is no third representation to
/// drift out of step.
pub fn setter_params(
    doc: &Document,
    index: u32,
    kind: &ModifierKind,
) -> crate::property::PropertyMap {
    let mut p = crate::property::PropertyMap::new();
    p.set("index", kreate_reflect::PropertyValue::Int(index as i64));
    match kind {
        ModifierKind::Mirror(m) => {
            p.set("x", kreate_reflect::PropertyValue::Bool(m.x));
            p.set("y", kreate_reflect::PropertyValue::Bool(m.y));
            p.set("z", kreate_reflect::PropertyValue::Bool(m.z));
            p.set(
                "merge_threshold",
                kreate_reflect::PropertyValue::Float(m.merge_threshold as f64),
            );
        }
        ModifierKind::Subdivide(sub) => {
            p.set(
                "levels",
                kreate_reflect::PropertyValue::Int(sub.levels as i64),
            );
            p.set("smooth", kreate_reflect::PropertyValue::Bool(sub.smooth));
        }
        ModifierKind::Solidify(s) => {
            p.set(
                "thickness",
                kreate_reflect::PropertyValue::Float(s.thickness as f64),
            );
            p.set(
                "offset",
                kreate_reflect::PropertyValue::Float(s.offset as f64),
            );
        }
        ModifierKind::Bevel(b) => {
            p.set(
                "width",
                kreate_reflect::PropertyValue::Float(b.width as f64),
            );
            p.set(
                "angle",
                kreate_reflect::PropertyValue::Float(b.angle as f64),
            );
            p.set(
                "segments",
                kreate_reflect::PropertyValue::Int(b.segments as i64),
            );
        }
        ModifierKind::Boolean(b) => {
            let name = doc
                .object_by_uid(b.operand)
                .and_then(|id| doc.object(id))
                .map(|o| o.name.clone())
                .unwrap_or_default();
            p.set("object", kreate_reflect::PropertyValue::Text(name));
            p.set(
                "operation",
                kreate_reflect::PropertyValue::Enum(match b.op {
                    kreate_mesh::modifiers::BooleanOp::Difference => 0,
                    kreate_mesh::modifiers::BooleanOp::Union => 1,
                    kreate_mesh::modifiers::BooleanOp::Intersect => 2,
                }),
            );
        }
        ModifierKind::PathArray(m) => {
            let name = doc
                .object_by_uid(m.path)
                .and_then(|id| doc.object(id))
                .map(|o| o.name.clone())
                .unwrap_or_default();
            p.set("object", kreate_reflect::PropertyValue::Text(name));
            p.set(
                "count",
                kreate_reflect::PropertyValue::Int(m.params.count as i64),
            );
            p.set(
                "spacing",
                kreate_reflect::PropertyValue::Float(m.params.spacing as f64),
            );
            p.set(
                "start",
                kreate_reflect::PropertyValue::Float(m.params.start as f64),
            );
            p.set(
                "offset",
                kreate_reflect::PropertyValue::Vec3(m.params.offset.as_dvec3().to_array()),
            );
            p.set("align", kreate_reflect::PropertyValue::Bool(m.params.align));
        }
        ModifierKind::Triangulate | ModifierKind::Openings => {}
        ModifierKind::Weld(w) => {
            p.set(
                "distance",
                kreate_reflect::PropertyValue::Float(w.distance as f64),
            );
        }
        ModifierKind::Displace(d) => {
            p.set(
                "strength",
                kreate_reflect::PropertyValue::Float(d.strength as f64),
            );
            p.set(
                "noise",
                kreate_reflect::PropertyValue::Float(d.noise as f64),
            );
            p.set(
                "scale",
                kreate_reflect::PropertyValue::Float(d.scale as f64),
            );
        }
        ModifierKind::SimpleDeform(s) => {
            let mode = DeformMode::ALL
                .iter()
                .position(|m| *m == s.mode)
                .unwrap_or(0) as u32;
            p.set("mode", kreate_reflect::PropertyValue::Enum(mode));
            p.set("axis", kreate_reflect::PropertyValue::Enum(s.axis.min(2)));
            p.set(
                "amount",
                kreate_reflect::PropertyValue::Float(s.amount as f64),
            );
        }
        ModifierKind::Screw(s) => {
            p.set("axis", kreate_reflect::PropertyValue::Enum(s.axis.min(2)));
            p.set(
                "angle",
                kreate_reflect::PropertyValue::Float(s.angle as f64),
            );
            p.set(
                "pitch",
                kreate_reflect::PropertyValue::Float(s.pitch as f64),
            );
            p.set("steps", kreate_reflect::PropertyValue::Int(s.steps as i64));
            p.set("turns", kreate_reflect::PropertyValue::Int(s.turns as i64));
        }
        ModifierKind::Decimate(d) => {
            p.set(
                "ratio",
                kreate_reflect::PropertyValue::Float(d.ratio as f64),
            );
        }
        ModifierKind::Shrinkwrap(m) => {
            let name = doc
                .object_by_uid(m.target)
                .and_then(|id| doc.object(id))
                .map(|o| o.name.clone())
                .unwrap_or_default();
            p.set("object", kreate_reflect::PropertyValue::Text(name));
            let mode = WrapMode::ALL
                .iter()
                .position(|w| *w == m.params.mode)
                .unwrap_or(0) as u32;
            p.set("mode", kreate_reflect::PropertyValue::Enum(mode));
            p.set(
                "offset",
                kreate_reflect::PropertyValue::Float(m.params.offset as f64),
            );
        }
        ModifierKind::WeightedNormal(w) => {
            p.set(
                "weight",
                kreate_reflect::PropertyValue::Float(w.weight as f64),
            );
            p.set(
                "threshold",
                kreate_reflect::PropertyValue::Float(w.threshold as f64),
            );
            p.set(
                "keep_sharp",
                kreate_reflect::PropertyValue::Bool(w.keep_sharp),
            );
            p.set(
                "face_angle",
                kreate_reflect::PropertyValue::Bool(w.face_angle),
            );
        }
        ModifierKind::Array(a) => {
            p.set("count", kreate_reflect::PropertyValue::Int(a.count as i64));
            p.set(
                "relative",
                kreate_reflect::PropertyValue::Vec3([
                    a.relative.x as f64,
                    a.relative.y as f64,
                    a.relative.z as f64,
                ]),
            );
            p.set(
                "constant",
                kreate_reflect::PropertyValue::Vec3([
                    a.constant.x as f64,
                    a.constant.y as f64,
                    a.constant.z as f64,
                ]),
            );
        }
    }
    p
}

/// What a setter's line left out, from the modifier at the index it names:
/// see [`Operator::current`]. `None` when that modifier is another kind.
///
/// The index left out too, it is the last of its kind, which is the one just
/// added: an array beside a mirror is not the first in the stack, and a script
/// that did not count got nothing done.
fn current_modifier<P: crate::property::OpParams>(
    doc: &Document,
    given: &crate::property::PropertyMap,
    id: &str,
) -> Option<P> {
    let object = doc.object(target(doc)?)?;
    let index = match given.get("index") {
        Some(kreate_reflect::PropertyValue::Int(i)) => u32::try_from(*i).ok()?,
        _ => object.modifiers.iter().rposition(|m| m.kind.id() == id)? as u32,
    };
    let kind = &object.modifiers.get(index as usize)?.kind;
    (kind.id() == id).then(|| P::from_map(&setter_params(doc, index, kind)))
}

fn set_kind(doc: &mut DocMut<'_>, index: u32, kind: ModifierKind) -> Result<OpResult, OpError> {
    let Some(id) = target(doc.document()) else {
        return Ok(OpResult::Cancelled);
    };
    let is = doc.document().object(id).map(|o| {
        let there = o.modifiers.get(index as usize);
        there.map(|m| m.kind.id())
    });
    match is.flatten() {
        Some(is) if is == kind.id() => {}
        Some(is) => {
            crate::report::say(format!(
                "modifier {index} of this object is a {is}, and not a {}",
                kind.id()
            ));
            return Ok(OpResult::Cancelled);
        }
        None => {
            crate::report::say(format!(
                "this object has no modifier {index}: object.modifier_add(kind={:?}) adds one",
                kind.id()
            ));
            return Ok(OpResult::Cancelled);
        }
    }
    let object = doc.document_mut().object_mut(id).expect("target checked");
    object.modifiers[index as usize].kind = kind;
    Ok(OpResult::Finished)
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetMirrorParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// Reflect across the YZ plane.
    pub x: bool,
    /// Reflect across the XZ plane.
    pub y: bool,
    /// Reflect across the XY plane.
    pub z: bool,
    /// A vertex closer than this to a mirror plane is welded to its reflection.
    #[param(min = 0.0, soft_max = 0.1, unit = "length")]
    pub merge_threshold: f64,
}

impl Default for SetMirrorParams {
    fn default() -> Self {
        let d = MirrorParams::default();
        Self {
            index: 0,
            x: d.x,
            y: d.y,
            z: d.z,
            merge_threshold: d.merge_threshold as f64,
        }
    }
}

/// Sets a mirror modifier's parameters.
pub struct SetMirror;

impl Operator for SetMirror {
    type Params = SetMirrorParams;

    fn id() -> &'static str {
        "object.modifier_set_mirror"
    }
    fn label() -> &'static str {
        "Mirror Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }

    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "mirror")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Mirror(MirrorParams {
                x: params.x,
                y: params.y,
                z: params.z,
                merge_threshold: params.merge_threshold as f32,
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetSubdivideParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// Each level splits every edge in half.
    #[param(min = 0, max = 6, unit = "count")]
    pub levels: u32,
    /// Smooth the surface toward its limit rather than only refining topology.
    ///
    /// On is the subdivision *surface* a user is usually after; off adds
    /// topology and leaves the shape exactly where it was, which is a different
    /// tool rather than a lesser one.
    pub smooth: bool,
}

impl Default for SetSubdivideParams {
    fn default() -> Self {
        let d = SubdivideParams::default();
        Self {
            index: 0,
            levels: d.levels,
            smooth: d.smooth,
        }
    }
}

/// Sets a subdivision modifier's parameters.
pub struct SetSubdivide;

impl Operator for SetSubdivide {
    type Params = SetSubdivideParams;

    fn id() -> &'static str {
        "object.modifier_set_subdivide"
    }
    fn label() -> &'static str {
        "Subdivision Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }

    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "subdivide")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Subdivide(SubdivideParams {
                levels: params.levels,
                smooth: params.smooth,
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetArrayParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// Total copies including the original.
    #[param(min = 1, max = 1000, unit = "count")]
    pub count: u32,
    /// Offset as a fraction of the bounding box, per axis.
    #[param(soft_max = 4.0)]
    pub relative: [f64; 3],
    /// Offset in metres, added to the relative one.
    #[param(unit = "length")]
    pub constant: [f64; 3],
}

impl Default for SetArrayParams {
    fn default() -> Self {
        let d = ArrayParams::default();
        Self {
            index: 0,
            count: d.count,
            relative: [
                d.relative.x as f64,
                d.relative.y as f64,
                d.relative.z as f64,
            ],
            constant: [
                d.constant.x as f64,
                d.constant.y as f64,
                d.constant.z as f64,
            ],
        }
    }
}

/// Sets an array modifier's parameters.
pub struct SetArray;

impl Operator for SetArray {
    type Params = SetArrayParams;

    fn id() -> &'static str {
        "object.modifier_set_array"
    }
    fn label() -> &'static str {
        "Array Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }

    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "array")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let v = |a: [f64; 3]| kreate_math::Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
        set_kind(
            doc,
            params.index,
            ModifierKind::Array(ArrayParams {
                count: params.count,
                relative: v(params.relative),
                constant: v(params.constant),
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetSolidifyParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// How thick.
    #[param(soft_min = -1.0, soft_max = 1.0, unit = "length")]
    pub thickness: f64,
    /// Where the surface sits in the thickness: −1 inside it, 1 outside.
    #[param(min = -1.0, max = 1.0, step = 0.05)]
    pub offset: f64,
}

impl Default for SetSolidifyParams {
    fn default() -> Self {
        let d = SolidifyParams::default();
        Self {
            index: 0,
            thickness: d.thickness as f64,
            offset: d.offset as f64,
        }
    }
}

/// Sets a solidify modifier's parameters.
pub struct SetSolidify;

impl Operator for SetSolidify {
    type Params = SetSolidifyParams;
    fn id() -> &'static str {
        "object.modifier_set_solidify"
    }
    fn label() -> &'static str {
        "Solidify Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "solidify")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Solidify(SolidifyParams {
                thickness: params.thickness as f32,
                offset: params.offset as f32,
            }),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetTriangulateParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
}

/// A triangulate modifier has nothing to set; this is its panel's empty
/// page, so every kind has one.
pub struct SetTriangulate;

impl Operator for SetTriangulate {
    type Params = SetTriangulateParams;
    fn id() -> &'static str {
        "object.modifier_set_triangulate"
    }
    fn label() -> &'static str {
        "Triangulate Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(doc, params.index, ModifierKind::Triangulate)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetOpeningsParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
}

/// Openings have nothing to set either: the doors and windows that hang from
/// the object say what they are.
pub struct SetOpenings;

impl Operator for SetOpenings {
    type Params = SetOpeningsParams;
    fn id() -> &'static str {
        "object.modifier_set_openings"
    }
    fn label() -> &'static str {
        "Openings Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(doc, params.index, ModifierKind::Openings)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetWeldParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// Vertices nearer than this become one.
    #[param(min = 0.0, soft_max = 0.01, unit = "length")]
    pub distance: f64,
}

impl Default for SetWeldParams {
    fn default() -> Self {
        Self {
            index: 0,
            distance: WeldParams::default().distance as f64,
        }
    }
}

/// Sets a weld modifier's parameters.
pub struct SetWeld;

impl Operator for SetWeld {
    type Params = SetWeldParams;
    fn id() -> &'static str {
        "object.modifier_set_weld"
    }
    fn label() -> &'static str {
        "Weld Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "weld")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Weld(WeldParams {
                distance: params.distance.max(0.0) as f32,
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetDisplaceParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// How far along the normals; negative sinks the surface.
    #[param(soft_min = -1.0, soft_max = 1.0, unit = "length")]
    pub strength: f64,
    /// How much of it is noise: 0 a plain push, 1 all noise.
    #[param(min = 0.0, max = 1.0, step = 0.05)]
    pub noise: f64,
    /// How big the noise's lumps are.
    #[param(min = 0.0001, soft_max = 10.0, unit = "length")]
    pub scale: f64,
}

impl Default for SetDisplaceParams {
    fn default() -> Self {
        let d = DisplaceParams::default();
        Self {
            index: 0,
            strength: d.strength as f64,
            noise: d.noise as f64,
            scale: d.scale as f64,
        }
    }
}

/// Sets a displace modifier's parameters.
pub struct SetDisplace;

impl Operator for SetDisplace {
    type Params = SetDisplaceParams;
    fn id() -> &'static str {
        "object.modifier_set_displace"
    }
    fn label() -> &'static str {
        "Displace Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "displace")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Displace(DisplaceParams {
                strength: params.strength as f32,
                noise: params.noise.clamp(0.0, 1.0) as f32,
                scale: params.scale.max(1e-6) as f32,
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetSimpleDeformParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    #[param(variants("twist", "bend", "taper", "stretch"))]
    pub mode: u32,
    #[param(variants("x", "y", "z"))]
    pub axis: u32,
    /// Radians for a twist or a bend; a factor for a taper (1 is a point)
    /// or a stretch (1 is twice as long).
    #[param(soft_min = -6.3, soft_max = 6.3, unit = "measure")]
    pub amount: f64,
}

impl Default for SetSimpleDeformParams {
    fn default() -> Self {
        let d = SimpleDeformParams::default();
        Self {
            index: 0,
            mode: 0,
            axis: d.axis,
            amount: d.amount as f64,
        }
    }
}

/// Sets a simple deform modifier's parameters.
pub struct SetSimpleDeform;

impl Operator for SetSimpleDeform {
    type Params = SetSimpleDeformParams;
    fn id() -> &'static str {
        "object.modifier_set_simple_deform"
    }
    fn label() -> &'static str {
        "Simple Deform Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "simple_deform")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::SimpleDeform(SimpleDeformParams {
                mode: DeformMode::ALL
                    .get(params.mode as usize)
                    .copied()
                    .unwrap_or_default(),
                axis: params.axis.min(2),
                amount: params.amount as f32,
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetScrewParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// The axis swept round, through the object's origin.
    #[param(variants("x", "y", "z"))]
    pub axis: u32,
    /// How far round; a whole turn closes a ring.
    #[param(min = 0.0, max = 6.3, unit = "angle")]
    pub angle: f64,
    /// How far along the axis one whole turn rises; 0 is a plain revolve.
    #[param(soft_min = -1.0, soft_max = 1.0, unit = "length")]
    pub pitch: f64,
    /// Steps round one whole turn.
    #[param(min = 3, max = 512, unit = "count")]
    pub steps: u32,
    /// Whole turns on top of the angle, for a spring.
    #[param(min = 0, max = 1000, unit = "count")]
    pub turns: u32,
}

impl Default for SetScrewParams {
    fn default() -> Self {
        let d = ScrewParams::default();
        Self {
            index: 0,
            axis: d.axis,
            angle: d.angle as f64,
            pitch: d.pitch as f64,
            steps: d.steps,
            turns: d.turns,
        }
    }
}

/// Sets a screw modifier's parameters.
pub struct SetScrew;

impl Operator for SetScrew {
    type Params = SetScrewParams;
    fn id() -> &'static str {
        "object.modifier_set_screw"
    }
    fn label() -> &'static str {
        "Screw Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "screw")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Screw(ScrewParams {
                axis: params.axis.min(2),
                angle: params.angle as f32,
                pitch: params.pitch as f32,
                steps: params.steps.clamp(3, 512),
                turns: params.turns.min(1000),
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetDecimateParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// The share of the triangles kept.
    #[param(min = 0.0, max = 1.0, step = 0.05)]
    pub ratio: f64,
}

impl Default for SetDecimateParams {
    fn default() -> Self {
        Self {
            index: 0,
            ratio: DecimateParams::default().ratio as f64,
        }
    }
}

/// Sets a decimate modifier's parameters.
pub struct SetDecimate;

impl Operator for SetDecimate {
    type Params = SetDecimateParams;
    fn id() -> &'static str {
        "object.modifier_set_decimate"
    }
    fn label() -> &'static str {
        "Decimate Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "decimate")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Decimate(DecimateParams {
                ratio: params.ratio.clamp(0.0, 1.0) as f32,
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetShrinkwrapParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// The object whose surface is wrapped onto, by name.
    pub object: String,
    /// Onto the nearest point of the surface, or where a line along each
    /// vertex's normal meets it.
    #[param(variants("nearest", "project"))]
    pub mode: u32,
    /// How far off the surface the vertices are left.
    #[param(soft_min = -0.1, soft_max = 0.1, unit = "length")]
    pub offset: f64,
}

impl Default for SetShrinkwrapParams {
    fn default() -> Self {
        let d = ShrinkwrapParams::default();
        Self {
            index: 0,
            object: String::new(),
            mode: 0,
            offset: d.offset as f64,
        }
    }
}

/// Sets a shrinkwrap modifier's parameters.
pub struct SetShrinkwrap;

impl Operator for SetShrinkwrap {
    type Params = SetShrinkwrapParams;
    fn id() -> &'static str {
        "object.modifier_set_shrinkwrap"
    }
    fn label() -> &'static str {
        "Shrinkwrap Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "shrinkwrap")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let target_uid = if params.object.trim().is_empty() {
            kreate_scene::Uid::NONE
        } else {
            let name = params.object.trim();
            d.objects()
                .find(|(_, o)| o.name == name)
                .and_then(|(id, _)| d.object_uid(id))
                .ok_or_else(|| OpError::Failed(format!("no object called {name:?}")))?
        };
        set_kind(
            doc,
            params.index,
            ModifierKind::Shrinkwrap(kreate_scene::modifier::ShrinkwrapModifier {
                target: target_uid,
                params: ShrinkwrapParams {
                    mode: WrapMode::ALL
                        .get(params.mode as usize)
                        .copied()
                        .unwrap_or_default(),
                    offset: params.offset as f32,
                },
            }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetBevelParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// How wide the chamfer is.
    #[param(min = 0.0, soft_max = 1.0, unit = "length")]
    pub width: f64,
    /// Edges sharper than this are bevelled.
    #[param(min = 0.0, max = 3.0, unit = "angle")]
    pub angle: f64,
    /// Strips across each edge: one is a flat chamfer, more round it off.
    #[param(min = 1, max = 64, unit = "count")]
    pub segments: u32,
}

impl Default for SetBevelParams {
    fn default() -> Self {
        let d = BevelParams::default();
        Self {
            index: 0,
            width: d.width as f64,
            angle: d.angle as f64,
            segments: d.segments,
        }
    }
}

/// Sets a bevel modifier's parameters.
pub struct SetBevel;

impl Operator for SetBevel {
    type Params = SetBevelParams;
    fn id() -> &'static str {
        "object.modifier_set_bevel"
    }
    fn label() -> &'static str {
        "Bevel Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "bevel")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::Bevel(BevelParams {
                width: params.width as f32,
                angle: params.angle as f32,
                segments: params.segments.clamp(1, 64),
            }),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetBooleanParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// The other object, by name: what cuts, joins or is kept.
    pub object: String,
    /// What to do with it.
    #[param(variants("difference", "union", "intersect"))]
    pub operation: u32,
}

/// Sets a boolean modifier's object and operation. The object is named here
/// and held by its identity, so renaming it later does not break the link.
pub struct SetBoolean;

impl Operator for SetBoolean {
    type Params = SetBooleanParams;
    fn id() -> &'static str {
        "object.modifier_set_boolean"
    }
    fn label() -> &'static str {
        "Boolean Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "boolean")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let operand = if params.object.is_empty() {
            kreate_scene::Uid::default()
        } else {
            let Some(uid) = d
                .objects()
                .find(|(_, o)| o.name == params.object)
                .and_then(|(id, _)| d.object_uid(id))
            else {
                return Err(OpError::Failed(format!(
                    "no object called {}",
                    params.object
                )));
            };
            uid
        };
        let op = match params.operation {
            1 => BooleanOp::Union,
            2 => BooleanOp::Intersect,
            _ => BooleanOp::Difference,
        };
        set_kind(
            doc,
            params.index,
            ModifierKind::Boolean(BooleanModifier { operand, op }),
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetPathArrayParams {
    /// Which entry in the stack.
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// The object whose edges — or a sketch's lines — the copies follow,
    /// by name.
    pub object: String,
    /// How many copies.
    #[param(min = 1.0, max = 1000.0)]
    pub count: u32,
    /// The step along the path; zero spreads them over the whole of it.
    #[param(min = 0.0, unit = "length")]
    pub spacing: f64,
    /// Where the first copy sits, along the path from its start.
    #[param(unit = "length")]
    pub start: f64,
    /// Each copy moved from the path: along it, across it, up from it.
    #[param(unit = "length")]
    pub offset: [f64; 3],
    /// The copies turn to follow the path.
    pub align: bool,
}

impl Default for SetPathArrayParams {
    fn default() -> Self {
        let d = kreate_mesh::modifiers::PathArrayParams::default();
        Self {
            index: 0,
            object: String::new(),
            count: d.count,
            spacing: d.spacing as f64,
            start: d.start as f64,
            offset: [0.0; 3],
            align: d.align,
        }
    }
}

/// Sets a path array's path and how its copies sit along it. The object is
/// named here and held by its identity, so renaming it keeps the link.
pub struct SetPathArray;

impl Operator for SetPathArray {
    type Params = SetPathArrayParams;
    fn id() -> &'static str {
        "object.modifier_set_path_array"
    }
    fn label() -> &'static str {
        "Path Array Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "path_array")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let path = if params.object.is_empty() {
            kreate_scene::Uid::default()
        } else {
            let Some(uid) = d
                .objects()
                .find(|(_, o)| o.name == params.object)
                .and_then(|(id, _)| d.object_uid(id))
            else {
                return Err(OpError::Failed(format!(
                    "no object called {}",
                    params.object
                )));
            };
            uid
        };
        set_kind(
            doc,
            params.index,
            ModifierKind::PathArray(kreate_scene::modifier::PathArrayModifier {
                path,
                params: kreate_mesh::modifiers::PathArrayParams {
                    count: params
                        .count
                        .clamp(1, kreate_mesh::modifiers::array::MAX_COUNT),
                    spacing: params.spacing.max(0.0) as f32,
                    start: params.start as f32,
                    offset: kreate_math::DVec3::from_array(params.offset).as_vec3(),
                    align: params.align,
                },
            }),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct BooleanParams {
    /// What the selected objects do to the active one.
    #[param(variants("difference", "union", "intersect"))]
    pub operation: u32,
    /// Bake the result into the mesh now and delete the cutters. Off, the
    /// boolean stays a modifier — live, the cutters kept and drawn as wire —
    /// to be applied later with `object.modifier_apply`.
    pub apply: bool,
}

/// Blender's Bool Tool in one step: the active object gets a boolean for each
/// other selected mesh, that mesh as its cutter.
///
/// Without it a boolean is three trips — make the target active, add the
/// modifier, find the cutter in a list — with nothing on screen until the
/// last. Here the selection already says which is which, the way Join reads
/// it: the cutters selected, the target last so that it is active.
pub struct Boolean;

/// The other selected meshes, in selection order: what [`Boolean`] cuts with.
fn cutters(doc: &Document, target: ObjectId) -> Vec<ObjectId> {
    doc.selection
        .objects
        .iter()
        .copied()
        .filter(|id| *id != target && doc.object(*id).and_then(|o| o.mesh()).is_some())
        .collect()
}

impl Operator for Boolean {
    type Params = BooleanParams;
    fn id() -> &'static str {
        "object.boolean"
    }
    fn label() -> &'static str {
        "Boolean"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some_and(|id| {
            doc.object(id).and_then(|o| o.mesh()).is_some() && !cutters(doc, id).is_empty()
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some(id) = target(d).filter(|id| d.object(*id).and_then(|o| o.mesh()).is_some()) else {
            return Err(OpError::Failed(
                "the active object has to be a mesh: select the cutters, then the object to cut"
                    .into(),
            ));
        };
        let operands: Vec<_> = cutters(d, id)
            .into_iter()
            .filter_map(|c| d.object_uid(c))
            .collect();
        if operands.is_empty() {
            return Err(OpError::Failed(
                "select the cutters too, then the object to cut last".into(),
            ));
        }
        let op = match params.operation {
            1 => BooleanOp::Union,
            2 => BooleanOp::Intersect,
            _ => BooleanOp::Difference,
        };
        let count = operands.len();
        let object = doc.document_mut().object_mut(id).expect("target checked");
        for operand in &operands {
            object
                .modifiers
                .push(ModifierInstance::new(ModifierKind::Boolean(
                    BooleanModifier {
                        operand: *operand,
                        op,
                    },
                )));
        }
        if params.apply {
            bake_last(doc, id, count, &operands)?;
        }
        Ok(OpResult::Finished)
    }
}

/// Bakes the last `count` modifiers of `id` into its mesh, in order, takes
/// them off, and deletes the objects `remove` names: a boolean made and
/// applied in one step, its cutters gone. An error, with nothing baked, when
/// the mesh is shared or a boolean was too big to finish.
pub(crate) fn bake_last(
    doc: &mut DocMut<'_>,
    id: ObjectId,
    count: usize,
    remove: &[kreate_scene::Uid],
) -> Result<(), OpError> {
    let d = doc.document();
    let mesh = d
        .object(id)
        .and_then(|o| o.mesh())
        .ok_or_else(|| OpError::Failed("not a mesh".into()))?;
    // A body built from sketches has no mesh of its own to bake into: the
    // cut stays live on it, its cutters kept, as with apply left off. Baked
    // into the empty mesh it holds, the cut was lost and the cutters with it.
    if d.object(id)
        .is_some_and(|o| !o.features.is_empty() || o.curve.is_some())
    {
        return Ok(());
    }
    if d.mesh_users(mesh) > 1 {
        return Err(OpError::Failed(
            "a mesh used by more than one object cannot have a boolean applied: leave apply off"
                .into(),
        ));
    }
    let _ = kreate_scene::modifier::take_boolean_gave_up();
    let mut work = d.clone();
    // Where the new ones start. Each is taken off once baked, so the next
    // is at the same place: worked out again from the shrinking list it
    // pointed one earlier each time, and past the start with two or more.
    let Some(first) = work
        .object(id)
        .expect("target")
        .modifiers
        .len()
        .checked_sub(count)
    else {
        return Err(OpError::Failed("nothing to apply".into()));
    };
    for _ in 0..count {
        let last = first;
        let baked = kreate_scene::modifier::apply_one(&work, id, last)
            .ok_or_else(|| OpError::Failed("nothing to apply".into()))?;
        if kreate_scene::modifier::take_boolean_gave_up() {
            return Err(OpError::Failed(
                "the boolean has too many faces to finish: nothing was applied".into(),
            ));
        }
        *work.mesh_mut(mesh).expect("checked") = baked;
        work.object_mut(id).expect("target").modifiers.remove(last);
    }
    let d = doc.document_mut();
    *d.mesh_mut(mesh).expect("checked") = work.mesh(mesh).expect("checked").clone();
    let o = d.object_mut(id).expect("target");
    o.modifiers.truncate(first);
    for uid in remove {
        if let Some(c) = d.object_by_uid(*uid) {
            d.remove_object(c);
        }
    }
    d.selection.clear();
    d.selection.add(id);
    d.selection.active = Some(id);
    Ok(())
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetWeightedNormalParams {
    #[param(min = 0, unit = "count")]
    pub index: u32,
    /// Area weighting factor (1..=100); larger faces dominate thin bevels.
    #[param(min = 1.0, max = 100.0, step = 1.0)]
    pub weight: f64,
    /// Angle threshold above which sharp edges split smoothing groups.
    #[param(min = 0.0, max = 3.15, unit = "angle")]
    pub threshold: f64,
    /// Respect sharp edge marks and angle splits.
    pub keep_sharp: bool,
    /// Weight corners by interior face angle as well as area.
    pub face_angle: bool,
}

impl Default for SetWeightedNormalParams {
    fn default() -> Self {
        let d = WeightedNormalParams::default();
        Self {
            index: 0,
            weight: d.weight as f64,
            threshold: d.threshold as f64,
            keep_sharp: d.keep_sharp,
            face_angle: d.face_angle,
        }
    }
}

/// Sets a weighted normal modifier's parameters.
pub struct SetWeightedNormal;

impl Operator for SetWeightedNormal {
    type Params = SetWeightedNormalParams;
    fn id() -> &'static str {
        "object.modifier_set_weighted_normal"
    }
    fn label() -> &'static str {
        "Weighted Normal Modifier"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        target(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        current_modifier(doc, given, "weighted_normal")
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        set_kind(
            doc,
            params.index,
            ModifierKind::WeightedNormal(WeightedNormalParams {
                weight: params.weight.clamp(1.0, 100.0) as f32,
                threshold: params.threshold.clamp(0.0, std::f64::consts::PI) as f32,
                keep_sharp: params.keep_sharp,
                face_angle: params.face_angle,
            }),
        )
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<Boolean>();
    registry.register::<SetSolidify>();
    registry.register::<SetBevel>();
    registry.register::<SetBoolean>();
    registry.register::<SetPathArray>();
    registry.register::<SetTriangulate>();
    registry.register::<SetWeld>();
    registry.register::<SetDisplace>();
    registry.register::<SetSimpleDeform>();
    registry.register::<SetScrew>();
    registry.register::<SetDecimate>();
    registry.register::<SetShrinkwrap>();
    registry.register::<SetWeightedNormal>();
    registry.register::<SetOpenings>();
    registry.register::<Add>();
    registry.register::<Apply>();
    registry.register::<Remove>();
    registry.register::<Toggle>();
    registry.register::<Move>();
    registry.register::<SetMirror>();
    registry.register::<SetSubdivide>();
    registry.register::<SetArray>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::OperatorRegistry;
    use crate::{PropertyMap, PropertyValue};
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::ModifierCache;

    /// The four plain-mesh modifiers: added by index, set, evaluated, and
    /// read back from the file as they were.
    #[test]
    fn triangulate_weld_displace_and_simple_deform_are_added_set_and_saved() {
        let (r, mut h, mut doc, id, c) = setup();
        let kinds = ["triangulate", "weld", "displace", "simple_deform"];
        for kind in kinds {
            let index = KINDS.iter().position(|k| *k == kind).unwrap() as u32;
            run(
                &r,
                &mut h,
                &mut doc,
                &c,
                "object.modifier_add",
                &[("kind", PropertyValue::Enum(index))],
            );
        }
        let ids: Vec<&str> = doc
            .object(id)
            .unwrap()
            .modifiers
            .iter()
            .map(|m| m.kind.id())
            .collect();
        assert_eq!(ids, kinds);
        run(
            &r,
            &mut h,
            &mut doc,
            &c,
            "object.modifier_set_displace",
            &[
                ("index", PropertyValue::Int(2)),
                ("strength", PropertyValue::Float(0.25)),
                ("noise", PropertyValue::Float(0.0)),
                ("scale", PropertyValue::Float(1.0)),
            ],
        );
        run(
            &r,
            &mut h,
            &mut doc,
            &c,
            "object.modifier_set_simple_deform",
            &[
                ("index", PropertyValue::Int(3)),
                ("mode", PropertyValue::Enum(0)),
                ("axis", PropertyValue::Enum(2)),
                ("amount", PropertyValue::Float(1.0)),
            ],
        );
        // Evaluated: triangles, pushed out a quarter, twisted.
        let mut cache = ModifierCache::new();
        let shown = cache
            .evaluated(&doc, id, &kreate_scene::modifier::EvalCtx::still())
            .unwrap();
        assert!(shown.faces().all(|f| f.len() == 3));
        assert!(shown.positions().iter().all(|p| p.length() > 1.73 * 0.99));
        // Through the file, each kind with its numbers.
        let bytes = kreate_io::container::write(&doc, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let (_, o) = back.objects().next().unwrap();
        assert_eq!(o.modifiers.len(), 4);
        assert_eq!(
            o.modifiers[2].kind,
            doc.object(id).unwrap().modifiers[2].kind
        );
        assert_eq!(
            o.modifiers[3].kind,
            doc.object(id).unwrap().modifiers[3].kind
        );
    }

    /// A shrinkwrap reads its target as a boolean reads its cutter: a cube
    /// wrapped onto a sphere lies on it, and the file keeps the target.
    #[test]
    fn a_shrinkwrap_reads_its_target_and_screw_and_decimate_are_set() {
        let (r, mut h, mut doc, id, c) = setup();
        doc.add_mesh_object("Ball", kreate_mesh::primitives::uv_sphere(2.0, 32, 16));
        let wrap = KINDS.iter().position(|k| *k == "shrinkwrap").unwrap() as u32;
        run(
            &r,
            &mut h,
            &mut doc,
            &c,
            "object.modifier_add",
            &[("kind", PropertyValue::Enum(wrap))],
        );
        run(
            &r,
            &mut h,
            &mut doc,
            &c,
            "object.modifier_set_shrinkwrap",
            &[
                ("index", PropertyValue::Int(0)),
                ("object", PropertyValue::Text("Ball".into())),
                ("mode", PropertyValue::Enum(0)),
                ("offset", PropertyValue::Float(0.0)),
            ],
        );
        let mut cache = ModifierCache::new();
        let shown = cache
            .evaluated(&doc, id, &kreate_scene::modifier::EvalCtx::still())
            .unwrap();
        for p in shown.positions() {
            assert!((p.length() - 2.0).abs() < 0.02, "{p:?}");
        }
        let bytes = kreate_io::container::write(&doc, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let (_, o) = back.objects().find(|(_, o)| o.name == "Cube").unwrap();
        assert_eq!(
            o.modifiers[0].kind,
            doc.object(id).unwrap().modifiers[0].kind
        );
        // A screw and a decimate on a fresh cube, set and read back.
        let (r, mut h, mut doc, id, c) = setup();
        for (kind, op, pairs) in [
            (
                "screw",
                "object.modifier_set_screw",
                vec![
                    ("index", PropertyValue::Int(0)),
                    ("pitch", PropertyValue::Float(0.5)),
                    ("turns", PropertyValue::Int(2)),
                ],
            ),
            (
                "decimate",
                "object.modifier_set_decimate",
                vec![
                    ("index", PropertyValue::Int(1)),
                    ("ratio", PropertyValue::Float(0.3)),
                ],
            ),
        ] {
            let k = KINDS.iter().position(|x| *x == kind).unwrap() as u32;
            run(
                &r,
                &mut h,
                &mut doc,
                &c,
                "object.modifier_add",
                &[("kind", PropertyValue::Enum(k))],
            );
            run(&r, &mut h, &mut doc, &c, op, &pairs);
        }
        let mods = &doc.object(id).unwrap().modifiers;
        assert!(matches!(
            mods[0].kind,
            ModifierKind::Screw(ScrewParams { turns: 2, .. })
        ));
        assert!(
            matches!(mods[1].kind, ModifierKind::Decimate(DecimateParams { ratio }) if (ratio - 0.3).abs() < 1e-6)
        );
    }

    /// A registry, a history and a document holding one selected cube.
    fn setup() -> (OperatorRegistry, History, Document, ObjectId, Context) {
        let mut r = OperatorRegistry::new();
        register(&mut r);
        let mut doc = Document::new();
        let id = doc.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        doc.selection.add(id);
        (r, History::new(), doc, id, Context::default())
    }

    fn run(
        r: &OperatorRegistry,
        h: &mut History,
        d: &mut Document,
        c: &Context,
        id: &str,
        pairs: &[(&'static str, PropertyValue)],
    ) -> OpResult {
        let mut p = PropertyMap::new();
        for (k, v) in pairs {
            p.set(k, v.clone());
        }
        h.dispatch(r, d, c, id, &p).expect(id)
    }

    /// Adds a modifier by its index in [`KINDS`].
    fn add(
        r: &OperatorRegistry,
        h: &mut History,
        d: &mut Document,
        c: &Context,
        kind: u32,
    ) -> OpResult {
        run(
            r,
            h,
            d,
            c,
            "object.modifier_add",
            &[("kind", PropertyValue::Enum(kind))],
        )
    }

    fn kinds(doc: &Document, id: ObjectId) -> Vec<&'static str> {
        doc.object(id)
            .unwrap()
            .modifiers
            .iter()
            .map(|m| m.kind.id())
            .collect()
    }

    #[test]
    fn adding_a_modifier_appends_it() {
        // Appended rather than inserted at the bottom: a modifier added to a
        // finished stack should act on everything already there.
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 0);
        add(&r, &mut h, &mut d, &c, 2);
        assert_eq!(kinds(&d, id), vec!["mirror", "array"]);
    }

    #[test]
    fn a_modifier_change_is_one_undo_step() {
        // The reason these are operators at all: nothing here had to think about
        // undo, and a modifier the user regrets comes back off in one step.
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 1);
        assert_eq!(kinds(&d, id), vec!["subdivide"]);

        assert!(h.undo(&mut d), "one step back");
        assert!(d.object(id).unwrap().modifiers.is_empty());
    }

    #[test]
    fn removing_a_modifier_leaves_the_rest_in_order() {
        let (r, mut h, mut d, id, c) = setup();
        for kind in [0u32, 1, 2] {
            add(&r, &mut h, &mut d, &c, kind);
        }
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_remove",
            &[("index", PropertyValue::Int(1))],
        );
        assert_eq!(kinds(&d, id), vec!["mirror", "array"]);
    }

    #[test]
    fn an_index_past_the_end_is_refused_rather_than_panicking() {
        // These operators are re-run from the adjust panel and from scripts,
        // where the stack may have changed since.
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 0);
        let result = run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_remove",
            &[("index", PropertyValue::Int(7))],
        );
        assert_eq!(result, OpResult::Cancelled);
        assert_eq!(kinds(&d, id), vec!["mirror"]);
    }

    #[test]
    fn toggling_keeps_the_parameters() {
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 2);
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_set_array",
            &[
                ("index", PropertyValue::Int(0)),
                ("count", PropertyValue::Int(5)),
            ],
        );
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_toggle",
            &[("index", PropertyValue::Int(0))],
        );

        let entry = d.object(id).unwrap().modifiers[0];
        assert!(!entry.enabled);
        assert_eq!(
            entry.kind,
            ModifierKind::Array(ArrayParams {
                count: 5,
                ..Default::default()
            }),
            "toggling off must not lose what the modifier was set to"
        );

        // And a disabled modifier really does nothing.
        let mut cache = ModifierCache::new();
        assert_eq!(
            cache
                .evaluated(&d, id, &kreate_scene::modifier::EvalCtx::still())
                .unwrap()
                .num_verts(),
            8
        );
    }

    #[test]
    fn moving_a_modifier_changes_the_result() {
        // The order is the whole meaning of a linear stack, which is why moving
        // an entry is a document change rather than a view preference.
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 0);
        add(&r, &mut h, &mut d, &c, 2);

        let mut cache = ModifierCache::new();
        let before = cache
            .evaluated(&d, id, &kreate_scene::modifier::EvalCtx::still())
            .unwrap()
            .bounds();

        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_move",
            &[
                ("index", PropertyValue::Int(1)),
                ("offset", PropertyValue::Int(-1)),
            ],
        );
        assert_eq!(kinds(&d, id), vec!["array", "mirror"]);

        let after = cache
            .evaluated(&d, id, &kreate_scene::modifier::EvalCtx::still())
            .unwrap()
            .bounds();
        assert_ne!(before.min.x, after.min.x, "reordering changed nothing");
    }

    #[test]
    fn moving_past_the_end_clamps_rather_than_failing() {
        // A user holding "move up" at the top of the stack means "as far as it
        // goes"; an error there reads as the button being broken.
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 0);
        add(&r, &mut h, &mut d, &c, 1);
        add(&r, &mut h, &mut d, &c, 2);

        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_move",
            &[
                ("index", PropertyValue::Int(0)),
                ("offset", PropertyValue::Int(99)),
            ],
        );
        assert_eq!(kinds(&d, id), vec!["subdivide", "array", "mirror"]);
    }

    #[test]
    fn a_setter_refuses_an_entry_of_another_kind() {
        // Writing mirror parameters over an array would silently replace one
        // modifier with another — and these operators are re-run from the adjust
        // panel, where the stack may have moved on.
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 2);
        let result = run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_set_mirror",
            &[
                ("index", PropertyValue::Int(0)),
                ("y", PropertyValue::Bool(true)),
            ],
        );
        assert_eq!(result, OpResult::Cancelled);
        assert_eq!(kinds(&d, id), vec!["array"]);
    }

    #[test]
    fn a_setter_writes_through_to_the_geometry() {
        let (r, mut h, mut d, id, c) = setup();
        add(&r, &mut h, &mut d, &c, 1);
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_set_subdivide",
            &[
                ("index", PropertyValue::Int(0)),
                ("levels", PropertyValue::Int(2)),
            ],
        );

        let mut cache = ModifierCache::new();
        assert_eq!(
            cache
                .evaluated(&d, id, &kreate_scene::modifier::EvalCtx::still())
                .unwrap()
                .num_faces(),
            96
        );
    }

    /// Dispatches an add, returning the error rather than unwrapping it.
    ///
    /// `poll` refusing is not a failure of the operator — it is the mechanism by
    /// which a menu entry greys out — so the two are distinguished here.
    fn try_add(
        r: &OperatorRegistry,
        h: &mut History,
        d: &mut Document,
        c: &Context,
    ) -> Result<OpResult, OpError> {
        let mut p = PropertyMap::new();
        p.set("kind", PropertyValue::Enum(0));
        h.dispatch(r, d, c, "object.modifier_add", &p)
    }

    #[test]
    fn nothing_happens_without_an_active_object() {
        // Refused by `poll`, so the operator never runs and nothing reaches the
        // history — which is also what greys the panel out.
        let (r, mut h, mut d, _, c) = setup();
        d.selection.clear();
        d.add_object(Object::new("Empty", ObjectData::Empty));
        assert!(matches!(
            try_add(&r, &mut h, &mut d, &c),
            Err(OpError::PollFailed(..))
        ));
        assert!(!h.can_undo(), "a refused operator must not leave a step");
    }

    #[test]
    fn a_linked_object_refuses_the_change() {
        let (r, mut h, mut d, id, c) = setup();
        d.object_mut(id).unwrap().linkage = kreate_scene::Linkage::Linked {
            library: "lib.kreate".into(),
            name: "Cube".into(),
        };
        assert!(matches!(
            try_add(&r, &mut h, &mut d, &c),
            Err(OpError::PollFailed(..))
        ));
        assert!(d.object(id).unwrap().modifiers.is_empty());
    }

    #[test]
    fn every_operator_is_registered_under_its_own_id() {
        let (r, ..) = setup();
        for id in [
            "object.modifier_add",
            "object.modifier_remove",
            "object.modifier_toggle",
            "object.modifier_move",
            "object.modifier_set_mirror",
            "object.modifier_set_subdivide",
            "object.modifier_set_array",
            "object.modifier_set_solidify",
            "object.modifier_set_bevel",
            "object.modifier_set_boolean",
            "object.modifier_set_path_array",
            "object.modifier_set_weighted_normal",
            "object.modifier_apply",
        ] {
            assert!(r.get(id).is_some(), "{id} is not registered");
        }
    }

    #[test]
    fn the_add_menu_and_the_kind_list_agree() {
        // The variant list drives the dropdown; `kind_of` turns the choice into a
        // modifier. They are two lists and would otherwise drift apart silently.
        assert_eq!(KINDS.len(), 16);
        for (i, name) in KINDS.iter().enumerate() {
            assert_eq!(kind_of(i as u32).id(), *name);
        }
        let schema = <AddParams as kreate_reflect::OpParams>::schema();
        let field = schema
            .iter()
            .find(|d| d.name == "kind")
            .expect("the kind field is reflected");
        match field.kind {
            kreate_reflect::PropertyKind::Enum { variants } => assert_eq!(variants, KINDS),
            other => panic!("expected an enum, got {other:?}"),
        }
    }

    /// With `apply`, the boolean is in the mesh at once: no modifier, the
    /// cutter deleted, one undo step back to both.
    #[test]
    fn a_boolean_applied_in_one_step_cuts_the_mesh_and_removes_the_cutter() {
        let (r, mut h, mut d, id, c) = setup();
        let mut small = kreate_mesh::primitives::cube(1.0);
        for p in small.positions_mut() {
            *p += kreate_math::Vec3::new(1.0, 0.0, 0.0);
        }
        let cutter = d.add_mesh_object("Cutter", small);
        d.selection.clear();
        d.selection.add(cutter);
        d.selection.add(id);
        d.selection.active = Some(id);
        let before = d.objects().count();
        let mut p = PropertyMap::new();
        p.set("apply", PropertyValue::Bool(true));
        h.dispatch(&r, &mut d, &c, "object.boolean", &p).unwrap();
        assert_eq!(d.objects().count(), before - 1);
        assert!(d.object(id).unwrap().modifiers.is_empty());
        let mesh = d.mesh(d.object(id).unwrap().mesh().unwrap()).unwrap();
        let v = kreate_mesh::measure::mass_properties(mesh, |q| q).volume;
        assert!((v - (8.0 - 0.5)).abs() < 1e-3, "{v}");
        assert!(h.undo(&mut d));
        assert_eq!(d.objects().count(), before);
    }

    /// Two cutters applied at once, on an object that already has a
    /// modifier of its own: both cut, its own stays. Each baked boolean was
    /// looked for one place earlier than the last, and the second went past
    /// the start of the stack and brought the program down.
    #[test]
    fn two_cutters_applied_at_once_both_cut_and_the_stack_before_them_stays() {
        let (r, mut h, mut d, id, c) = setup();
        d.object_mut(id)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Mirror(
                Default::default(),
            )));
        let cutter = |d: &mut Document, name: &str, x: f32| {
            let mut small = kreate_mesh::primitives::cube(1.0);
            for p in small.positions_mut() {
                *p += kreate_math::Vec3::new(x, 0.0, 0.0);
            }
            d.add_mesh_object(name, small)
        };
        let (a, b) = (cutter(&mut d, "A", 1.0), cutter(&mut d, "B", -1.0));
        d.selection.clear();
        d.selection.add(a);
        d.selection.add(b);
        d.selection.add(id);
        d.selection.active = Some(id);
        let mut p = PropertyMap::new();
        p.set("apply", PropertyValue::Bool(true));
        h.dispatch(&r, &mut d, &c, "object.boolean", &p).unwrap();
        let o = d.object(id).unwrap();
        assert_eq!(o.modifiers.len(), 1, "its own mirror is left");
        assert!(matches!(o.modifiers[0].kind, ModifierKind::Mirror(_)));
        let mesh = d.mesh(o.mesh().unwrap()).unwrap();
        let v = kreate_mesh::measure::mass_properties(mesh, |q| q).volume;
        assert!((v - (8.0 - 0.5 - 0.5)).abs() < 1e-3, "both cut: {v}");
        assert!(d.object(a).is_none() && d.object(b).is_none());
    }

    #[test]
    fn one_step_boolean_cuts_the_active_object_with_the_rest_of_the_selection() {
        let (r, mut h, mut d, id, c) = setup();
        let cutter = d.add_mesh_object("Cutter", kreate_mesh::primitives::cube(1.0));
        // Only the target selected: nothing to cut with, so nothing offered.
        assert!(!r.get("object.boolean").unwrap().poll(&c, &d));
        d.selection.clear();
        d.selection.add(cutter);
        d.selection.add(id);
        d.selection.active = Some(id);
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.boolean",
            &[("operation", PropertyValue::Enum(2))],
        );
        let stack = &d.object(id).unwrap().modifiers;
        assert_eq!(stack.len(), 1);
        let ModifierKind::Boolean(b) = stack[0].kind else {
            panic!("not a boolean")
        };
        assert_eq!(d.object_by_uid(b.operand), Some(cutter));
        assert_eq!(b.op, BooleanOp::Intersect);
        // The cutter's own stack is left alone.
        assert!(d.object(cutter).unwrap().modifiers.is_empty());
    }

    #[test]
    fn a_boolean_is_given_its_cutter_by_name_and_keeps_it_through_a_rename() {
        let (r, mut h, mut d, id, c) = setup();
        let cutter = d.add_mesh_object("Cutter", kreate_mesh::primitives::cube(1.0));
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_add",
            &[("kind", PropertyValue::Enum(5))],
        );
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_set_boolean",
            &[
                ("index", PropertyValue::Int(0)),
                ("object", PropertyValue::Text("Cutter".into())),
                ("operation", PropertyValue::Enum(1)),
            ],
        );
        let ModifierKind::Boolean(b) = d.object(id).unwrap().modifiers[0].kind else {
            panic!("not a boolean")
        };
        assert_eq!(d.object_by_uid(b.operand), Some(cutter));
        assert_eq!(b.op, BooleanOp::Union);
        d.object_mut(cutter).unwrap().name = "Renamed".into();
        let ModifierKind::Boolean(b) = d.object(id).unwrap().modifiers[0].kind else {
            panic!()
        };
        assert_eq!(
            d.object_by_uid(b.operand),
            Some(cutter),
            "a rename broke the link"
        );
        // A name nothing has is an error, not a silent no-op.
        let mut p = PropertyMap::new();
        p.set("object", PropertyValue::Text("Nobody".into()));
        assert!(h
            .dispatch(&r, &mut d, &c, "object.modifier_set_boolean", &p)
            .is_err());
    }

    #[test]
    fn apply_bakes_the_modifier_into_the_mesh_and_takes_it_off() {
        let (r, mut h, mut d, id, c) = setup();
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_add",
            &[("kind", PropertyValue::Enum(3))],
        );
        let mut cache = ModifierCache::new();
        let drawn = cache
            .evaluated(&d, id, &kreate_scene::modifier::EvalCtx::still())
            .unwrap()
            .num_faces();
        run(
            &r,
            &mut h,
            &mut d,
            &c,
            "object.modifier_apply",
            &[("index", PropertyValue::Int(0))],
        );
        let o = d.object(id).unwrap();
        assert!(o.modifiers.is_empty());
        assert_eq!(
            d.mesh(o.mesh().unwrap()).unwrap().num_faces(),
            drawn,
            "the mesh is not what was drawn"
        );
        // One step to undo, and it all comes back.
        assert!(h.undo(&mut d));
        assert_eq!(d.object(id).unwrap().modifiers.len(), 1);
        assert_eq!(
            d.mesh(d.object(id).unwrap().mesh().unwrap())
                .unwrap()
                .num_faces(),
            6
        );
        // A shared mesh is refused.
        let mesh = d.object(id).unwrap().mesh().unwrap();
        d.add_object(Object::new("Twin", ObjectData::Mesh(mesh)));
        let mut p = PropertyMap::new();
        p.set("index", PropertyValue::Int(0));
        assert!(h
            .dispatch(&r, &mut d, &c, "object.modifier_apply", &p)
            .is_err());
    }
}
