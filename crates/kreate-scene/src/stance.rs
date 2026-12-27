//! How an object's mesh stands: its shape keys mixed in and its armature's
//! pose on it, and the way back from there.
//!
//! What is stored is the mesh at rest. What is seen — before the modifier
//! stack — is that with each key's offsets added and every vertex taken along
//! by its bones. A brush touches what is seen, and a line that shapes by
//! number is said of what is seen; what either changes is what is stored.
//!
//! Both steps give a vertex an affine map of its own: linear blending is the
//! weighted mean of the bones' matrices, and dual quaternions a turn and a
//! shift picked by the vertex's weights alone. So a change seen is a change
//! stored through the inverse of that map, exactly, and the vertices nobody
//! touched stay as they are to the last bit.
//!
//! # A key made active
//!
//! What is shaped while a key is active goes into that key, as in Blender,
//! and leaves the basis alone. The active key then stands turned all the way
//! up, whatever its value: shaping it is setting what that end looks like.
//! While a key is traded into the mesh (`editing_shape`) the mesh's own
//! positions are the key's shape already, and are what is written.

use std::sync::Arc;

use kreate_math::{DAffine3, DMat3, DQuat, DVec3, Vec3};
use kreate_mesh::attribute::{names, AttrData, Domain};
use kreate_mesh::MeshData;

use crate::document::{ArmatureId, Document, ObjectId};
use crate::shape::{self, ShapeKey};
use crate::skin::{DualBone, SparseWeights};

/// What of an object, besides its mesh, decides how the mesh stands. Cheap to
/// take, and to compare with what it was the last time.
#[derive(Clone, Debug, PartialEq)]
pub struct Bearing {
    /// The keys mixed in, and how far.
    keys: Vec<ShapeKey>,
    /// The key that takes what is changed; `None` for the mesh's positions.
    into: Option<String>,
    /// The armature followed, each bone's matrix in the object's space, and
    /// whether the joints keep their volume.
    bones: Option<(ArmatureId, Vec<DAffine3>, bool)>,
}

impl Bearing {
    /// How `id` bears its mesh, or `None` when it shows it as it is stored —
    /// or shows no stored mesh at all, but its features' body or its curve.
    pub fn of(doc: &Document, id: ObjectId) -> Option<Self> {
        let object = doc.object(id)?;
        if !object.features.is_empty() || object.curve.is_some() {
            return None;
        }
        let mesh = doc.mesh(object.mesh()?)?;
        let mut keys = Vec::new();
        let mut into = None;
        if object.editing_shape.is_none() {
            into = object
                .active_shape
                .clone()
                .filter(|name| object.shape_keys.iter().any(|k| k.name == *name))
                .filter(|name| mesh.attributes().contains(&shape::layer(name)));
            keys = object
                .shape_keys
                .iter()
                .filter_map(|k| {
                    let value = if into.as_ref() == Some(&k.name) {
                        1.0
                    } else {
                        k.value
                    };
                    (value != 0.0).then(|| ShapeKey {
                        name: k.name.clone(),
                        value,
                    })
                })
                .collect();
        }
        let bones = doc
            .skin_matrices(id)
            .map(|(armature, matrices)| (armature, matrices, object.preserve_volume))
            // At rest the bones leave every vertex where it is.
            .filter(|(_, matrices, _)| {
                matrices
                    .iter()
                    .any(|m| !m.abs_diff_eq(DAffine3::IDENTITY, 1e-12))
            });
        (into.is_some() || !keys.is_empty() || bones.is_some()).then_some(Self {
            keys,
            into,
            bones,
        })
    }
}

/// An object's mesh as it stands, and what takes a change of that back into
/// what is stored.
#[derive(Clone, Debug)]
pub struct Stance {
    bearing: Bearing,
    stored: MeshData,
    /// Each vertex before the bones: where it is stored, and what the keys add.
    rest: Arc<Vec<Vec3>>,
    /// Each vertex as it is seen.
    stands: Arc<Vec<Vec3>>,
    /// What the bones do to each vertex; `None` when they move none.
    maps: Option<Arc<Vec<DAffine3>>>,
    shown: MeshData,
}

impl Stance {
    /// How `id`'s mesh stands, or `None` when it stands as it is stored.
    pub fn of(doc: &Document, id: ObjectId) -> Option<Self> {
        Self::with(doc, id, Bearing::of(doc, id)?)
    }

    /// The same, of a bearing already taken from `doc`.
    pub fn with(doc: &Document, id: ObjectId, bearing: Bearing) -> Option<Self> {
        let stored = doc.mesh(doc.object(id)?.mesh()?)?.clone();
        let mixed = shape::mix(&stored, &bearing.keys);
        let rest = mixed.as_ref().unwrap_or(&stored).positions().to_vec();
        let weights = bearing
            .bones
            .as_ref()
            .and_then(|(armature, ..)| SparseWeights::from_mesh(&stored, doc.armature(*armature)?));
        let maps = weights
            .zip(bearing.bones.as_ref())
            .map(|(weights, (_, matrices, volume))| vertex_maps(&weights, matrices, *volume));
        if maps.is_none() && bearing.into.is_none() && mixed.is_none() {
            return None;
        }
        let stands = match &maps {
            Some(maps) => rest
                .iter()
                .zip(maps)
                .map(|(p, m)| m.transform_point3(p.as_dvec3()).as_vec3())
                .collect(),
            None => rest.clone(),
        };
        let stands = Arc::new(stands);
        let mut shown = stored.clone();
        shown.attributes_mut().insert(
            names::POSITION,
            Domain::Point,
            AttrData::F32x3(stands.clone()),
        );
        Some(Self {
            bearing,
            stored,
            rest: Arc::new(rest),
            stands,
            maps: maps.map(Arc::new),
            shown,
        })
    }

    /// Whether this is still how a mesh borne this way stands.
    pub fn fits(&self, bearing: &Bearing, stored: &MeshData) -> bool {
        let (was, now) = (self.stored.attributes(), stored.attributes());
        self.bearing == *bearing
            && self.stored.same_topology(stored)
            && was.len() == now.len()
            && was.iter().all(|layer| {
                now.get(&layer.name)
                    .is_some_and(|l| l.data.same_bits_as(&layer.data))
            })
    }

    /// The mesh with its vertices where they are seen; every other layer as it
    /// is stored.
    pub fn mesh(&self) -> &MeshData {
        &self.shown
    }

    /// The shape key that takes what is changed, if one does.
    pub fn key(&self) -> Option<&str> {
        self.bearing.into.as_deref()
    }

    /// The pose, for what has to go through the shape at rest: the mirror
    /// image of a place. `None` when no bone moves the mesh.
    pub fn posed(&self) -> Option<kreate_mesh::sculpt::Posed> {
        Some(kreate_mesh::sculpt::Posed {
            rest: self.rest.clone(),
            stands: self.stands.clone(),
            maps: self.maps.clone()?,
        })
    }

    /// How vertex `v` has to change where it is stored for it to be seen to
    /// change by `change`. `None` where a bone has squashed it flat, and no
    /// change of it could be seen.
    pub fn back(&self, v: usize, change: DVec3) -> Option<DVec3> {
        let Some(map) = self.maps.as_ref().and_then(|m| m.get(v)) else {
            return Some(change);
        };
        let size = map.matrix3.determinant();
        (size.is_finite() && size.abs() > 1e-12).then(|| map.matrix3.inverse() * change)
    }

    /// Adds changes, already taken [back](Self::back), to the key that takes
    /// them. `false`, and nothing done, when no key does: they are the
    /// positions'.
    pub fn write_key(&self, mesh: &mut MeshData, changes: &[(u32, Vec3)]) -> bool {
        let Some(name) = self.key() else {
            return false;
        };
        let layer = shape::layer(name);
        let n = mesh.num_verts() as usize;
        let mut offsets = match mesh.attributes().get(&layer).map(|l| &l.data) {
            Some(AttrData::F32x3(v)) if v.len() == n => v.to_vec(),
            _ => return false,
        };
        for (v, change) in changes {
            offsets[*v as usize] += *change;
        }
        mesh.attributes_mut()
            .insert(&layer, Domain::Point, AttrData::F32x3(Arc::new(offsets)));
        true
    }
}

/// Each vertex's own map: what the bones that weigh on it do to it together.
/// A vertex no bone weighs on stays.
fn vertex_maps(weights: &SparseWeights, matrices: &[DAffine3], volume: bool) -> Vec<DAffine3> {
    use rayon::prelude::*;
    let duals: Vec<DualBone> = if volume {
        matrices.iter().map(DualBone::of).collect()
    } else {
        Vec::new()
    };
    (0..weights.vertex_count())
        .into_par_iter()
        .with_min_len(1024)
        .map(|v| {
            let on = weights.offsets[v] as usize..weights.offsets[v + 1] as usize;
            let bones = on.map(|k| (weights.bones[k] as usize, weights.weights[k] as f64));
            if volume {
                let on: Vec<(f64, DualBone)> = bones
                    .filter_map(|(b, w)| Some((w, *duals.get(b)?)))
                    .collect();
                dual_map(&on)
            } else {
                linear_map(bones.filter_map(|(b, w)| Some((w, *matrices.get(b)?))))
            }
        })
        .collect()
}

/// The weighted mean of the bones' matrices, which is what the linear blend
/// of the places they give is.
fn linear_map(on: impl Iterator<Item = (f64, DAffine3)>) -> DAffine3 {
    let (mut turn, mut shift, mut total) = (DMat3::ZERO, DVec3::ZERO, 0.0);
    for (w, m) in on {
        turn += m.matrix3 * w;
        shift += m.translation * w;
        total += w;
    }
    if total <= 0.0 {
        return DAffine3::IDENTITY;
    }
    DAffine3 {
        matrix3: turn * (1.0 / total),
        translation: shift / total,
    }
}

/// What [`crate::skin::dual_blend`] does to every point, as one map.
fn dual_map(on: &[(f64, DualBone)]) -> DAffine3 {
    let Some((_, first)) = on.first() else {
        return DAffine3::IDENTITY;
    };
    let nothing = DQuat::from_xyzw(0.0, 0.0, 0.0, 0.0);
    let (mut real, mut dual, mut own, mut total) = (nothing, nothing, DMat3::ZERO, 0.0);
    for (w, b) in on {
        let s = if b.real.dot(first.real) < 0.0 { -w } else { *w };
        real += b.real * s;
        dual += b.dual * s;
        own += b.rest * *w;
        total += w;
    }
    let length = real.length();
    if length < 1e-12 || total <= 0.0 {
        return DAffine3::IDENTITY;
    }
    let (real, dual) = (real * (1.0 / length), dual * (1.0 / length));
    let (q, d) = (real.xyz(), dual.xyz());
    DAffine3 {
        matrix3: DMat3::from_quat(real) * own * (1.0 / total),
        translation: 2.0 * (real.w * d - dual.w * q + q.cross(d)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::armature::{Armature, Bone};
    use crate::document::{Object, ObjectData};
    use crate::modifier::{EvalCtx, ModifierCache};

    /// A column with rings all the way up, on two bones that are turned,
    /// stretched and bent at the joint, with one key half on and one active.
    fn bent(volume: bool) -> (Document, ObjectId) {
        let mut doc = Document::new();
        let mut column = kreate_mesh::primitives::uv_sphere(0.5, 16, 24);
        for p in column.positions_mut() {
            *p = Vec3::new(p.x * 0.4, p.y * 0.4, (p.z + 0.5) * 2.0);
        }
        let mut arm = Armature::new("Arm");
        arm.bones[0].name = "Upper".into();
        arm.add_bone(Bone {
            name: "Lower".into(),
            parent: Some(0),
            head: DVec3::Z,
            tail: DVec3::new(0.0, 0.0, 2.0),
            connected: true,
            ..Default::default()
        });
        for (name, w) in crate::skin::automatic_weights(&column, &arm, DAffine3::IDENTITY) {
            let layer = AttrData::F32(Arc::new(w));
            column.attributes_mut().insert(&name, Domain::Point, layer);
        }
        for (name, way) in [("Half", Vec3::X), ("Active", Vec3::Y)] {
            let all = column.positions().iter();
            let offsets = all.map(|p| way * p.z * 0.1).collect();
            let layer = AttrData::F32x3(Arc::new(offsets));
            let mesh = column.attributes_mut();
            mesh.insert(&shape::layer(name), Domain::Point, layer);
        }
        let arm = doc.add_armature(arm);
        let rig = doc.add_object(Object::new("Rig", ObjectData::Armature(arm)));
        let id = doc.add_mesh_object("Column", column);
        let rig_uid = doc.object(rig).unwrap().uid;
        let pose = &mut doc.object_mut(rig).unwrap().pose;
        pose.entry("Upper").transform.rotation = DQuat::from_rotation_y(0.4);
        let lower = &mut pose.entry("Lower").transform;
        lower.rotation = DQuat::from_rotation_x(1.2);
        lower.scale = DVec3::new(1.0, 1.5, 0.8);
        let object = doc.object_mut(id).unwrap();
        object.transform.translation = DVec3::new(0.0, 0.1, 0.0);
        object.skin = Some(rig_uid);
        object.preserve_volume = volume;
        let key = |name: &str, value| ShapeKey {
            name: name.into(),
            value,
        };
        object.shape_keys = vec![key("Half", 0.5), key("Active", 1.0)];
        object.active_shape = Some("Active".into());
        (doc, id)
    }

    fn shown(doc: &Document, id: ObjectId) -> Vec<Vec3> {
        let scene = ModifierCache::new().evaluate_scene(doc, &EvalCtx::still());
        let (_, mesh) = scene.iter().find(|(i, _)| *i == id).unwrap();
        mesh.positions().to_vec()
    }

    fn apart(a: &[Vec3], b: &[Vec3]) -> f32 {
        let all = a.iter().zip(b).map(|(a, b)| a.distance(*b));
        all.fold(0.0, f32::max)
    }

    /// Where a stance says a vertex is seen is where the scene draws it, and
    /// a change taken back and stored is the change drawn: with either blend,
    /// into the key and into the mesh.
    #[test]
    fn a_stance_is_what_is_drawn_and_leads_back() {
        for (volume, keyed) in [(false, true), (true, true), (false, false), (true, false)] {
            let (mut doc, id) = bent(volume);
            if !keyed {
                doc.object_mut(id).unwrap().active_shape = None;
            }
            let stance = Stance::of(&doc, id).expect("posed");
            let before = shown(&doc, id);
            assert!(apart(stance.mesh().positions(), &before) < 1e-5, "{volume}");

            let push = |v: usize| Vec3::new(0.01, -0.02, 0.03) * (v % 3) as f32;
            let back: Vec<(u32, Vec3)> = (0..before.len())
                .filter_map(|v| {
                    let change = stance.back(v, push(v).as_dvec3())?;
                    Some((v as u32, change.as_vec3()))
                })
                .collect();
            let mesh = doc.object(id).unwrap().mesh().unwrap();
            let mesh = doc.mesh_mut(mesh).unwrap();
            let basis = mesh.positions().to_vec();
            assert_eq!(stance.write_key(mesh, &back), keyed);
            if keyed {
                assert_eq!(mesh.positions(), basis);
            } else {
                for (v, change) in &back {
                    mesh.positions_mut()[*v as usize] += *change;
                }
            }
            let wanted: Vec<Vec3> = (0..).zip(&before).map(|(v, p)| *p + push(v)).collect();
            assert!(apart(&shown(&doc, id), &wanted) < 1e-5, "{volume}, {keyed}");
        }
    }

    /// An active key is seen, and shaped, turned all the way up, whatever its
    /// value; and nothing stands otherwise than stored without a reason.
    #[test]
    fn an_active_key_stands_turned_up() {
        let (mut doc, id) = bent(false);
        let up = Stance::of(&doc, id).unwrap();
        doc.object_mut(id).unwrap().shape_keys[1].value = 0.2;
        let low = Stance::of(&doc, id).unwrap();
        assert_eq!(up.mesh().positions(), low.mesh().positions());
        assert_eq!(low.key(), Some("Active"));

        let object = doc.object_mut(id).unwrap();
        object.skin = None;
        object.active_shape = None;
        object.shape_keys.clear();
        assert!(Stance::of(&doc, id).is_none());
    }
}
