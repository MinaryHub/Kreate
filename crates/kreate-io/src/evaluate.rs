//! A document as it looks, for the exporters to write.
//!
//! An object's mesh in the document is the cage it is edited by. What it shows
//! is that put through its features, its curve, its modifiers and its nodes,
//! and a body made of features alone has nothing in its mesh at all: written
//! from the document as it stands, it exported empty.

use std::sync::Arc;

use kreate_math::{DAffine3, Vec3};
use kreate_mesh::attribute::{names, AttrData, Domain};
use kreate_mesh::MeshData;
use kreate_scene::document::{Document, ObjectData, ObjectId};
use kreate_scene::modifier::{EvalCtx, ModifierCache};

/// A copy of `doc` holding the objects `keep` picks, each with its evaluated
/// mesh in place of what makes it.
///
/// Hidden objects are kept when picked: a robot's collision shapes are hidden
/// and are exported. A skinned or shape-keyed mesh is evaluated at rest, as the
/// exporters write its skeleton and its shapes beside it. An object that looks
/// just as its mesh does keeps it, so that instances stay instances.
pub fn evaluated_document(
    doc: &Document,
    cache: &mut ModifierCache,
    ctx: &EvalCtx,
    keep: impl Fn(ObjectId) -> bool,
) -> Document {
    let mut out = doc.clone();
    let kept: Vec<ObjectId> = doc
        .objects()
        .map(|(id, _)| id)
        .filter(|id| keep(*id))
        .collect();
    // One whose parent stays behind stands where it stood.
    for id in &kept {
        let parent = doc.object(*id).and_then(|o| o.parent);
        if parent.is_some_and(|p| !keep(p)) {
            let _ = out.set_parent(*id, None);
        }
    }
    let gone: Vec<ObjectId> = doc
        .objects()
        .map(|(id, _)| id)
        .filter(|id| !keep(*id))
        .collect();
    for id in gone {
        out.remove_object(id);
    }

    // Evaluated in the document it came from, where a boolean's cutter and a
    // feature's sketch still are.
    for id in kept {
        let Some(object) = doc.object(id) else {
            continue;
        };
        let Some(stored) = object.mesh().and_then(|m| doc.mesh_arc(m)) else {
            continue;
        };
        let rigged = object.skin.is_some() || !object.shape_keys.is_empty();
        let evaluated = if rigged {
            cache.evaluated_rest(doc, id, ctx)
        } else {
            cache.evaluated(doc, id, ctx)
        };
        let Some(evaluated) = evaluated.filter(|m| !m.is_empty()) else {
            continue;
        };
        if Arc::ptr_eq(&evaluated, stored) && object.material_overrides.is_empty() {
            continue;
        }
        // The slots its faces name, with this object's own over them: an
        // exporter reads the mesh's.
        let mut slots = object
            .mesh()
            .map(|m| doc.mesh_slots(m).to_vec())
            .unwrap_or_default();
        for (at, over) in object.material_overrides.iter().enumerate() {
            if over.is_some() {
                if at >= slots.len() {
                    slots.resize(at + 1, None);
                }
                slots[at] = *over;
            }
        }
        let mesh = out.add_mesh(MeshData::clone(&evaluated));
        out.set_mesh_slots(mesh, slots);
        if let Some(object) = out.object_mut(id) {
            object.data = ObjectData::Mesh(mesh);
            object.curve = None;
            object.modifiers.clear();
            object.features.clear();
            object.geometry_nodes = None;
            object.material_overrides.clear();
        }
    }
    out
}

/// What a robot is exported from: all of `doc`, the hidden collision shapes
/// and the joints between the links with it.
///
/// With `selected`, only that. In a robot a picked link brings what hangs from
/// it — its meshes are objects under it, and a link without them is nothing —
/// and in anything else only what was picked goes, as in every other format.
pub fn evaluated_robot(
    doc: &Document,
    cache: &mut ModifierCache,
    ctx: &EvalCtx,
    selected: Option<&[ObjectId]>,
) -> Document {
    let robot = doc.objects().any(|(_, o)| o.robot.is_some());
    evaluated_document(doc, cache, ctx, |id| {
        let Some(selected) = selected else {
            return true;
        };
        let mut at = Some(id);
        for _ in 0..=doc.object_count() {
            let Some(id) = at else { break };
            if selected.contains(&id) {
                return true;
            }
            if !robot {
                break;
            }
            at = doc.object(id).and_then(|o| o.parent);
        }
        false
    })
}

/// `mesh` placed in the world by `world`, its faces turned round when that
/// mirrors it: a mirrored part comes out inside out otherwise. For a format
/// that has nowhere to put a transform.
pub fn placed(mesh: &MeshData, world: DAffine3) -> MeshData {
    let mut out = if world.matrix3.determinant() < 0.0 {
        turned_round(mesh)
    } else {
        mesh.clone()
    };
    for p in out.positions_mut() {
        *p = world.transform_point3(p.as_dvec3()).as_vec3();
    }
    if let Some(normals) = out.attributes().get_f32x3(names::CUSTOM_NORMAL) {
        let turn = world.matrix3.inverse().transpose();
        let turned: Vec<Vec3> = normals
            .iter()
            .map(|n| turn.mul_vec3(n.as_dvec3()).normalize_or_zero().as_vec3())
            .collect();
        out.attributes_mut().insert(
            names::CUSTOM_NORMAL,
            Domain::Corner,
            AttrData::F32x3(Arc::new(turned)),
        );
    }
    out
}

/// The mesh with every face wound the other way, each corner keeping what it
/// carries and each edge what is on it.
fn turned_round(mesh: &MeshData) -> MeshData {
    // Each corner of the new mesh, by where it was in the old.
    let from: Vec<u32> = (0..mesh.num_faces())
        .flat_map(|f| mesh.face_corner_range(f).rev())
        .map(|c| c as u32)
        .collect();
    let old = mesh.corner_verts();
    let mut out = MeshData::from_flat_faces(
        mesh.positions().to_vec(),
        mesh.face_offsets().to_vec(),
        from.iter().map(|c| old[*c as usize]).collect(),
    );
    // The edges are numbered as the faces come to them, which is another order
    // now.
    let place: std::collections::HashMap<[u32; 2], u32> = mesh
        .edges()
        .iter()
        .zip(0u32..)
        .map(|(e, i)| (*e, i))
        .collect();
    let edges: Vec<u32> = out
        .edges()
        .iter()
        .map(|e| place.get(e).copied().unwrap_or(u32::MAX))
        .collect();
    for layer in mesh.attributes().iter() {
        let data = match layer.domain {
            Domain::Corner => layer.data.gather(&from),
            Domain::Edge => layer.data.gather(&edges),
            Domain::Point | Domain::Face => layer.data.clone(),
        };
        out.attributes_mut().insert(&layer.name, layer.domain, data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_math::{DVec3, Vec2};
    use kreate_mesh::primitives;
    use kreate_scene::document::Object;
    use kreate_scene::modifier::{ModifierInstance, ModifierKind};

    fn evaluated(doc: &Document, keep: impl Fn(ObjectId) -> bool) -> Document {
        evaluated_document(doc, &mut ModifierCache::new(), &EvalCtx::still(), keep)
    }

    #[test]
    fn a_mirrored_part_is_placed_the_right_way_out() {
        let cube = primitives::cube(1.0);
        let volume = |m: &MeshData| kreate_mesh::measure::mass_properties(m, |p| p).volume;
        assert!(volume(&cube) > 0.0);
        let mirror = DAffine3::from_scale(DVec3::new(-2.0, 1.0, 1.0));
        assert!((volume(&placed(&cube, mirror)) - 2.0).abs() < 1e-6);
        // And one that is only turned is not touched but for where it is.
        let turn = DAffine3::from_rotation_z(1.0);
        assert!((volume(&placed(&cube, turn)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_face_turned_round_keeps_each_corners_uv_and_each_edges_mark() {
        let mut mesh = MeshData::from_faces(
            vec![Vec3::ZERO, Vec3::X, Vec3::ONE, Vec3::Y],
            &[vec![0, 1, 2], vec![0, 2, 3]],
        );
        // Each corner's UV says which vertex it is of, and each edge's crease
        // which two it joins.
        let uvs = mesh
            .corner_verts()
            .iter()
            .map(|v| Vec2::splat(*v as f32))
            .collect();
        let creases = mesh
            .edges()
            .iter()
            .map(|[a, b]| (a * 10 + b) as f32)
            .collect();
        let attributes = mesh.attributes_mut();
        attributes.insert(names::UV, Domain::Corner, AttrData::F32x2(Arc::new(uvs)));
        attributes.insert(
            names::CREASE,
            Domain::Edge,
            AttrData::F32(Arc::new(creases)),
        );
        let turned = turned_round(&mesh);
        assert!(turned.validate().is_empty());
        assert_eq!(turned.face_verts(0), &[2, 1, 0]);
        let uvs = turned.attributes().get_f32x2(names::UV).expect("uvs");
        for (v, uv) in turned.corner_verts().iter().zip(uvs) {
            assert_eq!(uv.x, *v as f32);
        }
        let creases = turned.attributes().get_f32(names::CREASE).expect("creases");
        for ([a, b], crease) in turned.edges().iter().zip(creases) {
            assert_eq!(*crease, (a * 10 + b) as f32);
        }
    }

    #[test]
    fn an_object_is_written_as_it_looks_and_instances_stay_instances() {
        let mut doc = Document::new();
        let smooth = doc.add_mesh_object("Smooth", primitives::cube(1.0));
        doc.object_mut(smooth).expect("it").modifiers = vec![ModifierInstance::new(
            ModifierKind::Subdivide(kreate_mesh::modifiers::SubdivideParams {
                levels: 1,
                ..Default::default()
            }),
        )];
        let shared = doc.add_mesh(primitives::cube(1.0));
        for name in ["One", "Two"] {
            doc.add_object(Object::new(name, ObjectData::Mesh(shared)));
        }
        let out = evaluated(&doc, |_| true);
        let mesh = |name: &str| {
            let (_, o) = out.objects().find(|(_, o)| o.name == name).expect("there");
            o.mesh().expect("a mesh")
        };
        assert_eq!(out.mesh(mesh("Smooth")).map(|m| m.num_faces()), Some(24));
        assert_eq!(mesh("One"), mesh("Two"));
        // The document itself is as it was.
        let cage = doc
            .object(smooth)
            .and_then(|o| o.mesh())
            .and_then(|m| doc.mesh(m));
        assert_eq!(cage.map(|m| m.num_faces()), Some(6));
    }

    #[test]
    fn a_picked_link_brings_its_meshes_and_what_hangs_from_it() {
        use kreate_scene::robot::RobotPart;
        let mut doc = Document::new();
        let mut add = |name: &str, parent: Option<ObjectId>, link: bool| {
            let mut o = Object::new(name, ObjectData::Empty);
            o.robot = link.then_some(RobotPart::Link { inertial: None });
            let id = doc.add_object(o);
            if parent.is_some() {
                doc.set_parent(id, parent).expect("parented");
            }
            id
        };
        let base = add("base", None, true);
        let arm = add("arm", Some(base), true);
        add("arm mesh", Some(arm), false);
        let names = |picked: &[ObjectId]| {
            let out = evaluated_robot(
                &doc,
                &mut ModifierCache::new(),
                &EvalCtx::still(),
                Some(picked),
            );
            out.objects()
                .map(|(_, o)| o.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&[arm]), ["arm", "arm mesh"]);
        assert_eq!(names(&[base]).len(), 3);
    }
}
