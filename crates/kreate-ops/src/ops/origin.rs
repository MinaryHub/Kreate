//! The 3D cursor, and where an object's origin sits relative to its geometry.
//!
//! # The cursor is the document's
//!
//! Blender keeps the 3D cursor in the scene, and so does this: it is saved
//! with the file, it is where the next object appears, and a rotation can turn
//! about it. Setting it is an operator, so a script that places things at the
//! cursor replays with the cursor where it was.
//!
//! # Moving an origin moves nothing on screen
//!
//! An object's origin is where its transform puts the mesh's zero. Setting it
//! somewhere else is two changes that cancel: the vertices shift one way in
//! the mesh, the object shifts the other way in its parent. Applying a
//! transform is the same bargain the other way round — the transform goes
//! into the vertices and comes out of the object. In both, what hangs from
//! the object (its children) is held where it was, and so is every other
//! object using the same mesh.

use kreate_math::{DAffine3, DMat3, DQuat, DTransform, DVec3};
use kreate_scene::curve::Curve;
use kreate_scene::document::ObjectId;
use kreate_scene::{DocMut, Document, MeshId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<CursorSet>();
    registry.register::<OriginSet>();
    registry.register::<TransformApply>();
}

// --- the cursor -----------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct CursorSetParams {
    /// Where the cursor goes, in the world.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// Turn it too: the work plane. Off, its turn is left as it is.
    pub orient: bool,
    /// How it is turned, as Euler XYZ, when `orient` is on.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

/// Puts the 3D cursor somewhere — `Shift+Right-click`, and the snap menu's
/// "Cursor to Selected" and "Cursor to World Origin".
pub struct CursorSet;

impl Operator for CursorSet {
    type Params = CursorSetParams;
    fn id() -> &'static str {
        "scene.cursor_set"
    }
    fn label() -> &'static str {
        "Set 3D Cursor"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = DVec3::from_array(params.location);
        let turn = params
            .orient
            .then(|| kreate_scene::animation::from_euler(DVec3::from_array(params.rotation)));
        let d = doc.document();
        let same_turn = turn.is_none_or(|q| q.abs_diff_eq(d.cursor_rotation, 1e-12));
        if !at.is_finite() || turn.is_some_and(|q| !q.is_finite()) || (at == d.cursor && same_turn)
        {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        d.cursor = at;
        if let Some(q) = turn {
            d.cursor_rotation = q.normalize();
        }
        Ok(OpResult::Finished)
    }
}

// --- shared ---------------------------------------------------------------------

/// Only in object mode: in edit mode the origin is not what the user is
/// working on, and Blender offers neither there.
fn objects_mode(ctx: &Context, doc: &Document) -> bool {
    ctx.mode.acts_on() == crate::mode::ActsOn::Objects && !doc.selection.is_empty()
}

/// The selected objects that are meshes, one per mesh: the first selected user
/// of each, which is the one the new origin is measured against.
fn selected_meshes(doc: &Document) -> Vec<(ObjectId, MeshId)> {
    let mut out: Vec<(ObjectId, MeshId)> = Vec::new();
    for id in doc
        .selection
        .active
        .into_iter()
        .chain(doc.selection.objects.iter().copied())
    {
        let Some(mesh) = doc.object(id).and_then(|o| o.mesh()) else {
            continue;
        };
        if !out.iter().any(|(_, m)| *m == mesh) {
            out.push((id, mesh));
        }
    }
    out
}

/// Why `object`'s shape cannot be moved within its own space, when it cannot:
/// what it shows is worked out from something this does not reach, so only
/// its transform would change and the picture would jump.
fn not_reachable(doc: &Document, object: ObjectId) -> Option<&'static str> {
    let o = doc.object(object)?;
    if !o.features.is_empty() {
        Some("a body is built from its features: convert it to a mesh first (feature.to_mesh)")
    } else if o.drawing.is_some() {
        Some("a drawing's place is its plane: edit the drawing instead")
    } else {
        None
    }
}

/// Moves what `mesh` holds through `change`, and the solid it was cut from
/// with it, if it has one: the part of a CAD file is the same part after.
fn move_mesh(mesh: &mut kreate_mesh::MeshData, change: DAffine3) {
    let source = mesh.cad_source().cloned();
    move_shape(mesh, change);
    if let Some(source) = source {
        mesh.set_cad_source(source.solid, change * source.place);
    }
}

/// Moves the vertices, and what is measured from them — a shape key's
/// offsets, authored normals — with the faces turned over when the change
/// mirrors them, so that outside stays out.
fn move_shape(mesh: &mut kreate_mesh::MeshData, change: DAffine3) {
    use kreate_mesh::attribute::{names, AttrData};
    for p in mesh.positions_mut() {
        *p = change.transform_point3(p.as_dvec3()).as_vec3();
    }
    let linear = change.matrix3;
    if linear == DMat3::IDENTITY {
        return;
    }
    // Offsets go with the vertices; a normal by the inverse transpose, which
    // is not the same thing under an uneven scale.
    let across = linear.inverse().transpose();
    let moved: Vec<_> = mesh
        .attributes()
        .iter()
        .filter_map(|layer| {
            let normal = &*layer.name == names::CUSTOM_NORMAL;
            let AttrData::F32x3(values) = &layer.data else {
                return None;
            };
            if !normal && !layer.name.starts_with("shape:") {
                return None;
            }
            let values = values
                .iter()
                .map(|v| match normal {
                    true => (across * v.as_dvec3()).normalize_or_zero().as_vec3(),
                    false => (linear * v.as_dvec3()).as_vec3(),
                })
                .collect();
            Some((
                layer.name.to_string(),
                layer.domain,
                AttrData::F32x3(std::sync::Arc::new(values)),
            ))
        })
        .collect();
    for (name, domain, data) in moved {
        mesh.attributes_mut().insert(&name, domain, data);
    }
    if linear.determinant() < 0.0 {
        let mut bm = kreate_mesh::BMesh::from_mesh_data(mesh);
        let faces: Vec<_> = bm.face_ids().collect();
        for f in faces {
            bm.reverse_face(f);
        }
        *mesh = bm.to_mesh_data();
    }
}

/// Whether `curve` can go through `change` and look the same, and if not why.
/// The run itself always can. What is swept along it is round, or stands up
/// from the ground, and has one size: it takes an even scale, and a ribbon
/// only a turn about the vertical.
fn curve_takes(curve: &Curve, change: DAffine3) -> Result<(), &'static str> {
    let wire = curve.bevel_depth <= 0.0 && curve.extrude <= 0.0 && !curve.fill;
    let linear = change.matrix3;
    if wire || linear == DMat3::IDENTITY {
        return Ok(());
    }
    let scale = linear.determinant().cbrt();
    let turn = linear * scale.recip();
    if !scale.is_finite()
        || scale <= 0.0
        || !(turn.transpose() * turn).abs_diff_eq(DMat3::IDENTITY, 1e-6)
    {
        return Err("a curve with a thickness takes only an even scale: convert it to a mesh first (curve.to_mesh)");
    }
    if curve.extrude > 0.0 && !(turn * DVec3::Z).abs_diff_eq(DVec3::Z, 1e-6) {
        return Err("a ribbon would twist when its turn is applied: convert it to a mesh first (curve.to_mesh)");
    }
    Ok(())
}

fn move_curve(curve: &mut Curve, change: DAffine3) {
    for p in curve.splines.iter_mut().flat_map(|s| &mut s.points) {
        p.position = change.transform_point3(p.position);
        p.left = change.transform_point3(p.left);
        p.right = change.transform_point3(p.right);
    }
    let scale = change.matrix3.determinant().abs().cbrt();
    curve.bevel_depth *= scale;
    curve.extrude *= scale;
}

/// Replaces `mesh`'s vertices `v` with `change(v)`, and every object using it
/// with a transform that puts the result where the old vertices were, whose
/// children stay put too.
///
/// `keep` is what the object's transform becomes, given the old one: for an
/// origin move, the same transform shifted; for an apply, the transform with
/// the applied parts taken out. The vertex change is then whatever makes the
/// two agree, `keep⁻¹ · old`, worked out per object — and it has to be the
/// same for every user of the mesh, which the callers see to.
fn rebase(
    doc: &mut Document,
    mesh: MeshId,
    change: DAffine3,
    keep: impl Fn(&DTransform) -> DTransform,
) {
    if let Some(m) = doc.mesh_mut(mesh) {
        move_mesh(m, change);
    }
    let users: Vec<ObjectId> = doc
        .objects()
        .filter(|(_, o)| o.mesh() == Some(mesh))
        .map(|(id, _)| id)
        .collect();
    for id in users {
        let Some(old) = doc.object(id).map(|o| o.transform) else {
            continue;
        };
        let new = keep(&old);
        // The children hang from the object's frame, which just moved by
        // `new⁻¹ · old` — the same `change` — so their link takes it back.
        let children: Vec<ObjectId> = doc
            .objects()
            .filter(|(_, o)| o.parent == Some(id))
            .map(|(c, _)| c)
            .collect();
        for c in children {
            if let Some(o) = doc.object_mut(c) {
                o.parent_inverse = change * o.parent_inverse;
            }
        }
        if let Some(o) = doc.object_mut(id) {
            o.transform = new;
            // A curve object shows its curve and not the mesh.
            if let Some(curve) = &mut o.curve {
                move_curve(curve, change);
            }
        }
    }
}

// --- origin ---------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct OriginSetParams {
    /// Where the origin goes: to the middle of the geometry, to the 3D cursor,
    /// the geometry to where the origin is, or to the bottom-centre of the mesh.
    #[param(variants(
        "origin_to_geometry",
        "origin_to_cursor",
        "geometry_to_origin",
        "origin_to_bottom"
    ))]
    pub kind: u32,
}

/// Blender's Set Origin: moves the selected meshes' origins without moving
/// what is drawn, or moves the geometry onto the origin.
pub struct OriginSet;

impl Operator for OriginSet {
    type Params = OriginSetParams;
    fn id() -> &'static str {
        "object.origin_set"
    }
    fn label() -> &'static str {
        "Set Origin"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        objects_mode(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let targets = selected_meshes(doc.document());
        let mut changed = false;
        let mut refused = None;
        for (object, mesh) in targets {
            let d = doc.document();
            if let Some(why) = not_reachable(d, object) {
                refused = Some(why);
                continue;
            }
            let Some(data) = kreate_scene::modifier::shown_base(d, object) else {
                continue;
            };
            if data.num_verts() == 0 {
                continue;
            }
            // Where the new origin is, in the mesh's own space. The middle is
            // the median of the vertices, Blender's default for this.
            let middle = data
                .positions()
                .iter()
                .fold(DVec3::ZERO, |s, p| s + p.as_dvec3())
                / data.num_verts() as f64;
            let target = match params.kind {
                1 => {
                    let to_local = d.world_transform(object).inverse();
                    if !to_local.is_finite() {
                        continue;
                    }
                    to_local.transform_point3(d.cursor)
                }
                3 => {
                    let mut lo = DVec3::splat(f64::INFINITY);
                    let mut hi = DVec3::splat(f64::NEG_INFINITY);
                    for p in data.positions() {
                        let dp = p.as_dvec3();
                        lo = lo.min(dp);
                        hi = hi.max(dp);
                    }
                    DVec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, lo.z)
                }
                _ => middle,
            };
            if target.length() < 1e-12 {
                continue;
            }
            let change = DAffine3::from_translation(-target);
            let d = doc.document_mut();
            if params.kind == 2 {
                // The geometry comes to the origin: the objects stay, and so
                // the drawing moves. Nothing to compensate.
                if let Some(m) = d.mesh_mut(mesh) {
                    move_mesh(m, change);
                }
                if let Some(curve) = d.object_mut(object).and_then(|o| o.curve.as_mut()) {
                    move_curve(curve, change);
                }
            } else {
                rebase(d, mesh, change, |t| {
                    // The object moves by where the old zero now is, as its
                    // own rotation and scale carry it.
                    let mut moved = *t;
                    moved.translation += t.rotation * (t.scale * target);
                    moved
                });
            }
            changed = true;
        }
        finish(changed, refused)
    }
}

/// How it ended: an error when nothing was changed because it could not be,
/// and a word about what was left out when only some of it was.
fn finish(changed: bool, refused: Option<&'static str>) -> Result<OpResult, OpError> {
    match (changed, refused) {
        (false, Some(why)) => Err(OpError::Failed(why.into())),
        (false, None) => Ok(OpResult::Cancelled),
        (true, why) => {
            if let Some(why) = why {
                crate::report::say(format!("some objects were left as they were: {why}"));
            }
            Ok(OpResult::Finished)
        }
    }
}

// --- apply ----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct TransformApplyParams {
    pub location: bool,
    pub rotation: bool,
    pub scale: bool,
}

impl Default for TransformApplyParams {
    fn default() -> Self {
        Self {
            location: false,
            rotation: true,
            scale: true,
        }
    }
}

/// Blender's `Ctrl+A`: bakes the chosen parts of the selected meshes'
/// transforms into their vertices and resets them, leaving everything where
/// it was on screen.
///
/// Refused for a mesh another object also uses: the other object's transform
/// would have to take the change back, and that is a different transform for
/// each of them — Blender refuses the same case.
pub struct TransformApply;

impl Operator for TransformApply {
    type Params = TransformApplyParams;
    fn id() -> &'static str {
        "object.transform_apply"
    }
    fn label() -> &'static str {
        "Apply Transform"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        objects_mode(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let targets = selected_meshes(doc.document());
        let mut changed = false;
        let mut refused = None;
        for (object, mesh) in targets {
            let d = doc.document();
            if let Some(why) = not_reachable(d, object) {
                refused = Some(why);
                continue;
            }
            if d.mesh_users(mesh) > 1 {
                refused =
                    Some("a mesh used by more than one object cannot have its transform applied");
                continue;
            }
            let Some(old) = d.object(object).map(|o| o.transform) else {
                continue;
            };
            let keep = DTransform {
                translation: if params.location {
                    DVec3::ZERO
                } else {
                    old.translation
                },
                rotation: if params.rotation {
                    DQuat::IDENTITY
                } else {
                    old.rotation
                },
                scale: if params.scale { DVec3::ONE } else { old.scale },
            };
            if keep == old {
                continue;
            }
            let inverse = keep.to_affine().inverse();
            if !inverse.is_finite() {
                continue;
            }
            // What the vertices take on so that `keep` draws them where `old`
            // did. Rotation kept with a scale applied, or the other way round
            // with a scale that is not the same on every axis, bakes a shear
            // into the mesh — the only way the picture can stay the same.
            let change = inverse * old.to_affine();
            if let Some(Err(why)) = d
                .object(object)
                .and_then(|o| o.curve.as_ref())
                .map(|c| curve_takes(c, change))
            {
                refused = Some(why);
                continue;
            }
            rebase(doc.document_mut(), mesh, change, |_| keep);
            changed = true;
        }
        finish(changed, refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::OperatorRegistry;
    use crate::{PropertyMap, PropertyValue};
    use kreate_scene::document::{Object, ObjectData};

    fn run(
        doc: &mut Document,
        op: &str,
        pairs: &[(&'static str, PropertyValue)],
    ) -> Result<OpResult, OpError> {
        let mut r = OperatorRegistry::new();
        crate::ops::register_builtin(&mut r);
        let mut p = PropertyMap::new();
        for (k, v) in pairs {
            p.set(k, v.clone());
        }
        let ctx = Context::default();
        let mut h = History::new();
        h.dispatch(&r, doc, &ctx, op, &p).map(|_| {
            if h.entries().is_empty() {
                OpResult::Cancelled
            } else {
                OpResult::Finished
            }
        })
    }

    /// A 2-unit cube off-centre in its own mesh (its middle at (1, 0, 0)),
    /// placed at (0, 0, 3), turned and stretched, with a child hanging off it.
    fn scene() -> (Document, ObjectId, ObjectId) {
        let mut doc = Document::new();
        let mut mesh = kreate_mesh::primitives::cube(2.0);
        for p in mesh.positions_mut() {
            p.x += 1.0;
        }
        let mesh = doc.add_mesh(mesh);
        let mut cube = Object::new("Cube", ObjectData::Mesh(mesh));
        cube.transform = DTransform {
            translation: DVec3::new(0.0, 0.0, 3.0),
            rotation: DQuat::from_rotation_z(0.7),
            scale: DVec3::new(2.0, 1.0, 1.5),
        };
        let cube = doc.add_object(cube);
        let mut child = Object::new("Child", ObjectData::Empty);
        child.transform.translation = DVec3::new(5.0, 1.0, 0.0);
        let child = doc.add_object(child);
        doc.set_parent(child, Some(cube)).unwrap();
        doc.selection.add(cube);
        (doc, cube, child)
    }

    /// Every vertex of the cube, in the world.
    fn drawn(doc: &Document, cube: ObjectId) -> Vec<DVec3> {
        let world = doc.world_transform(cube);
        let mesh = doc.mesh(doc.object(cube).unwrap().mesh().unwrap()).unwrap();
        mesh.positions()
            .iter()
            .map(|p| world.transform_point3(p.as_dvec3()))
            .collect()
    }

    fn same(a: &[DVec3], b: &[DVec3]) -> bool {
        a.iter().zip(b).all(|(p, q)| (*p - *q).length() < 1e-5)
    }

    #[test]
    fn the_cursor_is_set_and_setting_it_where_it_is_does_nothing() {
        let mut doc = Document::new();
        let at = [1.0, -2.0, 0.5];
        assert_eq!(
            run(
                &mut doc,
                "scene.cursor_set",
                &[("location", PropertyValue::Vec3(at))]
            )
            .unwrap(),
            OpResult::Finished
        );
        assert_eq!(doc.cursor, DVec3::from_array(at));
        assert_eq!(
            run(
                &mut doc,
                "scene.cursor_set",
                &[("location", PropertyValue::Vec3(at))]
            )
            .unwrap(),
            OpResult::Cancelled
        );
    }

    #[test]
    fn origin_to_geometry_moves_the_origin_and_nothing_on_screen() {
        let (mut doc, cube, child) = scene();
        let before = drawn(&doc, cube);
        let child_before = doc.world_transform(child).translation;
        run(
            &mut doc,
            "object.origin_set",
            &[("kind", PropertyValue::Enum(0))],
        )
        .unwrap();
        assert!(same(&before, &drawn(&doc, cube)), "the cube moved");
        assert!(
            (doc.world_transform(child).translation - child_before).length() < 1e-6,
            "the child moved"
        );
        // The origin is now the middle of what is drawn.
        let middle = before.iter().fold(DVec3::ZERO, |s, p| s + *p) / before.len() as f64;
        assert!((doc.object(cube).unwrap().transform.translation - middle).length() < 1e-6);
    }

    #[test]
    fn origin_to_cursor_puts_the_origin_on_the_cursor() {
        let (mut doc, cube, _) = scene();
        doc.cursor = DVec3::new(-1.0, 2.0, 0.5);
        let before = drawn(&doc, cube);
        run(
            &mut doc,
            "object.origin_set",
            &[("kind", PropertyValue::Enum(1))],
        )
        .unwrap();
        assert!(same(&before, &drawn(&doc, cube)));
        assert!((doc.world_transform(cube).translation - doc.cursor).length() < 1e-6);
    }

    #[test]
    fn geometry_to_origin_moves_the_geometry_instead() {
        let (mut doc, cube, _) = scene();
        let at = doc.object(cube).unwrap().transform.translation;
        run(
            &mut doc,
            "object.origin_set",
            &[("kind", PropertyValue::Enum(2))],
        )
        .unwrap();
        let now = drawn(&doc, cube);
        let middle = now.iter().fold(DVec3::ZERO, |s, p| s + *p) / now.len() as f64;
        assert!(
            (middle - at).length() < 1e-6,
            "the geometry did not come to the origin"
        );
    }

    #[test]
    fn applying_rotation_and_scale_bakes_them_in_and_keeps_the_picture() {
        let (mut doc, cube, child) = scene();
        let before = drawn(&doc, cube);
        let child_before = doc.world_transform(child);
        run(&mut doc, "object.transform_apply", &[]).unwrap();
        let t = doc.object(cube).unwrap().transform;
        assert_eq!((t.rotation, t.scale), (DQuat::IDENTITY, DVec3::ONE));
        assert_eq!(
            t.translation,
            DVec3::new(0.0, 0.0, 3.0),
            "location was not asked for"
        );
        assert!(same(&before, &drawn(&doc, cube)));
        assert!(
            doc.world_transform(child).abs_diff_eq(child_before, 1e-6),
            "the child moved"
        );
        // All of it, location too.
        run(
            &mut doc,
            "object.transform_apply",
            &[("location", PropertyValue::Bool(true))],
        )
        .unwrap();
        assert_eq!(doc.object(cube).unwrap().transform, DTransform::IDENTITY);
        assert!(same(&before, &drawn(&doc, cube)));
    }

    #[test]
    fn a_shared_mesh_cannot_have_its_transform_applied() {
        let (mut doc, cube, _) = scene();
        let mesh = doc.object(cube).unwrap().mesh().unwrap();
        doc.add_object(Object::new("Twin", ObjectData::Mesh(mesh)));
        assert!(run(&mut doc, "object.transform_apply", &[]).is_err());
        // Moving the origin is fine: every user is compensated.
        let before = drawn(&doc, cube);
        run(
            &mut doc,
            "object.origin_set",
            &[("kind", PropertyValue::Enum(0))],
        )
        .unwrap();
        assert!(same(&before, &drawn(&doc, cube)));
    }

    #[test]
    fn applying_a_mirror_keeps_the_outside_out() {
        let (mut doc, cube, _) = scene();
        doc.object_mut(cube).unwrap().transform.scale = DVec3::new(-1.0, 1.0, 1.0);
        let mesh = doc.object(cube).unwrap().mesh().unwrap();
        let volume = |doc: &Document| -> f64 {
            let m = doc.mesh(mesh).unwrap();
            let at = |v: u32| m.positions()[v as usize].as_dvec3();
            (0..m.num_faces())
                .flat_map(|f| {
                    let r = m.face_verts(f).to_vec();
                    (1..r.len() - 1).map(move |i| (r[0], r[i], r[i + 1]))
                })
                .map(|(a, b, c)| at(a).dot(at(b).cross(at(c))) / 6.0)
                .sum()
        };
        assert!(volume(&doc) > 7.9);
        let before = drawn(&doc, cube);
        run(&mut doc, "object.transform_apply", &[]).unwrap();
        assert!(same(&before, &drawn(&doc, cube)));
        assert!(volume(&doc) > 7.9, "inside out: {}", volume(&doc));
    }

    /// A part from a CAD file is still that part with its origin elsewhere or
    /// its turn applied, and what the file said of it is where its points are.
    #[test]
    fn the_solid_of_a_part_goes_along() {
        let (mut doc, cube, _) = scene();
        doc.cursor = DVec3::new(-1.0, 2.0, 0.5);
        let mesh = doc.object(cube).unwrap().mesh().unwrap();
        // In the file it is in inches, and has its middle at zero.
        let inch = 0.0254;
        let data = doc.mesh_mut(mesh).unwrap();
        let points = data.positions().iter();
        let said: Vec<DVec3> = points.map(|p| (p.as_dvec3() - DVec3::X) / inch).collect();
        let solid = kreate_mesh::CadSolid {
            file: std::sync::Arc::from(&b"file"[..]),
            faces: std::sync::Arc::from([1; 6]),
        };
        let there =
            DAffine3::from_mat3_translation(DMat3::from_diagonal(DVec3::splat(inch)), DVec3::X);
        data.set_cad_source(solid, there);
        let origin = |kind| {
            (
                "object.origin_set",
                vec![("kind", PropertyValue::Enum(kind))],
            )
        };
        let apply = ("object.transform_apply", Vec::new());
        for (k, (op, pairs)) in [origin(0), origin(1), apply, origin(2), origin(3)]
            .into_iter()
            .enumerate()
        {
            if k == 2 {
                // It turns the faces over too.
                doc.object_mut(cube).unwrap().transform.scale.x *= -1.0;
            }
            let was = doc.mesh(mesh).unwrap().positions().to_vec();
            run(&mut doc, op, &pairs).unwrap();
            let data = doc.mesh(mesh).unwrap();
            assert_ne!(data.positions(), was, "{k} did nothing");
            let source = data.cad_source().expect("the same part");
            assert_eq!(&*source.solid.file, b"file");
            for (p, said) in data.positions().iter().zip(&said) {
                let off = source.place.transform_point3(*said) - p.as_dvec3();
                assert!(off.length() < 1e-6, "{k}: {off}");
            }
        }
        // One that was worked on is no longer it, and does not become it.
        doc.mesh_mut(mesh).unwrap().positions_mut()[0].z += 0.25;
        doc.cursor = DVec3::X;
        run(
            &mut doc,
            "object.origin_set",
            &[("kind", PropertyValue::Enum(1))],
        )
        .unwrap();
        assert!(doc.mesh(mesh).unwrap().cad_source().is_none());
    }

    #[test]
    fn applying_carries_a_shape_key_with_the_mesh() {
        let (mut doc, cube, _) = scene();
        let mesh = doc.object(cube).unwrap().mesh().unwrap();
        run(&mut doc, "object.shape_key_add", &[]).unwrap();
        run(&mut doc, "object.shape_key_add", &[]).unwrap();
        let key = doc.object(cube).unwrap().shape_keys.last().unwrap().clone();
        let layer = kreate_scene::shape::layer(&key.name);
        let n = doc.mesh(mesh).unwrap().num_verts() as usize;
        let pushed = kreate_mesh::attribute::AttrData::F32x3(std::sync::Arc::new(vec![
            kreate_math::Vec3::X;
            n
        ]));
        doc.mesh_mut(mesh).unwrap().attributes_mut().insert(
            &layer,
            kreate_mesh::attribute::Domain::Point,
            pushed,
        );
        let mixed = |doc: &Document| -> Vec<DVec3> {
            let key = kreate_scene::shape::ShapeKey {
                name: key.name.clone(),
                value: 1.0,
            };
            let m = kreate_scene::shape::mix(doc.mesh(mesh).unwrap(), &[key]).unwrap();
            let world = doc.world_transform(cube);
            m.positions()
                .iter()
                .map(|p| world.transform_point3(p.as_dvec3()))
                .collect()
        };
        let before = mixed(&doc);
        run(&mut doc, "object.transform_apply", &[]).unwrap();
        assert!(same(&before, &mixed(&doc)), "the key pushes another way");
    }

    #[test]
    fn a_curve_is_applied_through_its_points_and_a_body_is_refused() {
        let mut doc = Document::new();
        run(&mut doc, "object.add_curve", &[]).unwrap();
        let id = doc.selection.active.unwrap();
        let shown = |doc: &Document| -> Vec<DVec3> {
            let world = doc.world_transform(id);
            let curve = doc.object(id).unwrap().curve.clone().unwrap();
            curve
                .sampled()
                .iter()
                .flat_map(|(p, _)| p.iter().map(|p| world.transform_point3(p.position)))
                .collect()
        };
        doc.object_mut(id).unwrap().transform.scale = DVec3::splat(2.0);
        doc.object_mut(id)
            .unwrap()
            .curve
            .as_mut()
            .unwrap()
            .bevel_depth = 0.1;
        let before = shown(&doc);
        run(&mut doc, "object.transform_apply", &[]).unwrap();
        assert_eq!(doc.object(id).unwrap().transform.scale, DVec3::ONE);
        assert!(same(&before, &shown(&doc)), "the curve jumped");
        assert!((doc.object(id).unwrap().curve.as_ref().unwrap().bevel_depth - 0.2).abs() < 1e-9);
        // Its origin on the cursor, and the curve where it was.
        doc.cursor = DVec3::new(3.0, 1.0, 0.0);
        run(
            &mut doc,
            "object.origin_set",
            &[("kind", PropertyValue::Enum(1))],
        )
        .unwrap();
        assert!(same(&before, &shown(&doc)));
        assert!((doc.world_transform(id).translation - doc.cursor).length() < 1e-9);
        // A round tube squashed one way is not a round tube.
        doc.object_mut(id).unwrap().transform.scale = DVec3::new(1.0, 1.0, 3.0);
        assert!(run(&mut doc, "object.transform_apply", &[]).is_err());

        let body = &mut doc.object_mut(id).unwrap();
        body.curve = None;
        body.features = vec![kreate_scene::feature::Feature {
            shape: kreate_scene::feature::Shape::Shell {
                thickness: 0.1,
                open: 0,
                open_faces: Vec::new(),
            },
            sketch: kreate_reflect::Uid::NONE,
            seeds: Vec::new(),
            operation: kreate_scene::feature::Operation::Join,
            order: 0,
            suppressed: false,
            name: String::new(),
        }];
        let why = run(&mut doc, "object.transform_apply", &[]).unwrap_err();
        assert!(why.to_string().contains("feature.to_mesh"), "{why}");
    }
}
