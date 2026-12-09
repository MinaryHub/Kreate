//! Skinning: a mesh following an armature's bones.
//!
//! # Weights are the mesh's
//!
//! How much each vertex follows each bone is a point attribute on the mesh,
//! one float layer per bone, named after the bone ([`weight_layer`]) —
//! Blender's vertex groups. On the mesh and not the object, because the
//! weights describe the shape: linked duplicates share them as they share the
//! vertices, and edit mode carries them through every operation the way it
//! carries any other attribute.
//!
//! # Linear blend, normalised
//!
//! Each vertex goes where every bone that weighs on it would put it, averaged
//! by the weights — Blender's Armature modifier with its default settings,
//! weights divided by their total so a vertex whose weights do not sum to one
//! still lands between its bones rather than towards the origin. A vertex no
//! bone weighs on does not move.
//!
//! # Where it runs
//!
//! As the first step of evaluating a bound object, before its modifier stack,
//! which is where Blender users put the Armature modifier. On the CPU for now:
//! the plan's §3-8 puts the per-frame work on the GPU, and this is the
//! reference that pass has to match — the weights and the matrices here are
//! exactly what it will upload.

use kreate_math::{DAffine3, DMat3, DQuat, DVec3};
use kreate_mesh::attribute::{AttrData, Domain};
use kreate_mesh::MeshData;

use crate::armature::{posed, Armature, Pose};

/// The prefix every weight layer's name starts with.
pub const WEIGHT_PREFIX: &str = "weight:";

/// The point attribute holding how much each vertex follows `bone`.
pub fn weight_layer(bone: &str) -> String {
    format!("{WEIGHT_PREFIX}{bone}")
}

/// Each bone's skinning matrix, in the mesh's own space: from where a vertex
/// is at rest to where the bone's pose puts it.
///
/// `mesh_to_armature` takes the mesh object's space to the armature object's:
/// `W_armature⁻¹ · W_mesh`. The matrix is that, then the bone's rest undone and
/// its pose applied, then back: `M⁻¹ · P · R⁻¹ · M`.
pub fn skin_matrices(
    armature: &Armature,
    pose: &Pose,
    mesh_to_armature: DAffine3,
) -> Vec<DAffine3> {
    let back = mesh_to_armature.inverse();
    posed(armature, pose)
        .iter()
        .zip(&armature.bones)
        .map(|(p, bone)| back * *p * bone.rest().inverse() * mesh_to_armature)
        .collect()
}

/// `mesh` with its vertices where the bones put them, or `None` when no bone
/// of `armature` weighs on any vertex — then the mesh is its own answer and
/// nothing needs copying.
pub fn skin(mesh: &MeshData, armature: &Armature, matrices: &[DAffine3]) -> Option<MeshData> {
    skin_with(mesh, armature, matrices, false)
}

/// A bone matrix taken apart for dual-quaternion skinning: the rotation and
/// translation as a unit dual quaternion, and what is left — scale and any
/// shear — as a matrix applied first. `M = T · R · S` exactly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualBone {
    pub real: DQuat,
    pub dual: DQuat,
    pub rest: DMat3,
}

impl DualBone {
    pub fn of(m: &DAffine3) -> Self {
        let (_, r, t) = m.to_scale_rotation_translation();
        let r = r.normalize();
        let dual = DQuat::from_xyzw(t.x, t.y, t.z, 0.0) * r * 0.5;
        Self {
            real: r,
            dual,
            rest: DMat3::from_quat(r.inverse()) * m.matrix3,
        }
    }
}

/// Where the blend of `bones` (weight, bone) puts `p`: Kavan's dual
/// quaternion skinning with the scales blended linearly first. A joint bent
/// far keeps its volume where the linear blend pinches it to a candy wrapper.
pub fn dual_blend(p: DVec3, bones: &[(f64, DualBone)]) -> DVec3 {
    let Some((_, first)) = bones.first() else {
        return p;
    };
    let mut real = DQuat::from_xyzw(0.0, 0.0, 0.0, 0.0);
    let mut dual = DQuat::from_xyzw(0.0, 0.0, 0.0, 0.0);
    let mut rest = DMat3::ZERO;
    let mut total = 0.0;
    for (w, b) in bones {
        // The shorter way round: q and -q are one turn, and adding them cancels.
        let s = if b.real.dot(first.real) < 0.0 { -w } else { *w };
        real += b.real * s;
        dual += b.dual * s;
        rest += b.rest * *w;
        total += w;
    }
    let length = real.length();
    if length < 1e-12 || total <= 0.0 {
        return p;
    }
    let (real, dual) = (real * (1.0 / length), dual * (1.0 / length));
    let q = real.xyz();
    let d = dual.xyz();
    let t = 2.0 * (real.w * d - dual.w * q + q.cross(d));
    real * ((rest * (1.0 / total)) * p) + t
}

/// Compact CSR (Compressed Sparse Row) vertex-to-bone weight table.
///
/// Stores only positive bone influences per vertex instead of one dense
/// `Vec<f32>` per bone, slashing memory by 10–30× on multi-bone rigs and
/// enabling O(V × avg_influences) parallel evaluation.
#[derive(Clone, Debug, PartialEq)]
pub struct SparseWeights {
    /// Length `num_verts + 1`: vertex `v`'s influences occupy `offsets[v]..offsets[v + 1]`.
    pub offsets: Vec<u32>,
    /// Bone indices parallel to [`Self::weights`].
    pub bones: Vec<u32>,
    /// Positive influence weights parallel to [`Self::bones`].
    pub weights: Vec<f32>,
}

impl SparseWeights {
    /// Extracts sparse positive influences from `mesh`'s `"weight:*"` point layers
    /// for `armature`. Returns `None` if no bone weighs on any vertex.
    pub fn from_mesh(mesh: &MeshData, armature: &Armature) -> Option<Self> {
        let (offsets, bones, weights) = influences(mesh, armature)?;
        Some(Self {
            offsets,
            bones,
            weights,
        })
    }

    /// Number of vertices represented.
    pub fn vertex_count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// Total non-zero vertex-bone influence entries.
    pub fn non_zero_count(&self) -> usize {
        self.weights.len()
    }

    /// Approximate heap footprint in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.offsets.len() * std::mem::size_of::<u32>()
            + self.bones.len() * std::mem::size_of::<u32>()
            + self.weights.len() * std::mem::size_of::<f32>()
    }

    /// Evaluates skinning against pre-built sparse influences using linear blend
    /// or dual-quaternion (`preserve_volume`) skinning, parallelized across CPU
    /// cores via `rayon` on meshes with 1024+ vertices.
    pub fn deform(
        &self,
        mesh: &MeshData,
        matrices: &[DAffine3],
        preserve_volume: bool,
    ) -> MeshData {
        let mut out = mesh.clone();
        let positions = out.positions_mut();
        let n = positions.len().min(self.vertex_count());
        if preserve_volume {
            let duals: Vec<DualBone> = matrices.iter().map(DualBone::of).collect();
            let eval_dqs = |(v, p): (usize, &mut glam::Vec3)| {
                let start = self.offsets[v] as usize;
                let end = self.offsets[v + 1] as usize;
                if start == end {
                    return;
                }
                let mut on: Vec<(f64, DualBone)> = Vec::with_capacity(end - start);
                for k in start..end {
                    let b = self.bones[k] as usize;
                    let w = self.weights[k] as f64;
                    if let Some(&d) = duals.get(b) {
                        on.push((w, d));
                    }
                }
                if !on.is_empty() {
                    let at = dual_blend(p.as_dvec3(), &on);
                    *p = glam::Vec3::new(at.x as f32, at.y as f32, at.z as f32);
                }
            };
            if n >= 1024 {
                use rayon::prelude::*;
                positions[..n].par_iter_mut().enumerate().for_each(eval_dqs);
            } else {
                positions[..n].iter_mut().enumerate().for_each(eval_dqs);
            }
            return out;
        }
        let eval_lbs = |(v, p): (usize, &mut glam::Vec3)| {
            let start = self.offsets[v] as usize;
            let end = self.offsets[v + 1] as usize;
            if start == end {
                return;
            }
            let rest = DVec3::new(p.x as f64, p.y as f64, p.z as f64);
            let mut sum = DVec3::ZERO;
            let mut total = 0.0f64;
            for k in start..end {
                let b = self.bones[k] as usize;
                let w = self.weights[k] as f64;
                if let Some(m) = matrices.get(b) {
                    sum += m.transform_point3(rest) * w;
                    total += w;
                }
            }
            if total > 0.0 {
                let at = sum / total;
                *p = glam::Vec3::new(at.x as f32, at.y as f32, at.z as f32);
            }
        };
        if n >= 1024 {
            use rayon::prelude::*;
            positions[..n].par_iter_mut().enumerate().for_each(eval_lbs);
        } else {
            positions[..n].iter_mut().enumerate().for_each(eval_lbs);
        }
        out
    }
}

/// [`skin`], by dual quaternions when `preserve_volume` is set — Blender's
/// Preserve Volume on the Armature modifier.
pub fn skin_with(
    mesh: &MeshData,
    armature: &Armature,
    matrices: &[DAffine3],
    preserve_volume: bool,
) -> Option<MeshData> {
    let n = mesh.num_verts() as usize;
    // Each bone's weights, if the mesh has a layer for it of the right length.
    let layers: Vec<(usize, &[f32])> = armature
        .bones
        .iter()
        .enumerate()
        .filter_map(|(i, bone)| {
            let layer = mesh.attributes().get(&weight_layer(&bone.name))?;
            match (&layer.domain, &layer.data) {
                (Domain::Point, AttrData::F32(w)) if w.len() == n => Some((i, w.as_slice())),
                _ => None,
            }
        })
        .collect();
    if layers.is_empty() {
        return None;
    }
    let mut out = mesh.clone();
    let positions = out.positions_mut();
    if preserve_volume {
        let duals: Vec<DualBone> = matrices.iter().map(DualBone::of).collect();
        let eval_dqs = |(v, p): (usize, &mut glam::Vec3)| {
            let mut on: Vec<(f64, DualBone)> = Vec::new();
            for &(bone, weights) in &layers {
                let w = weights[v] as f64;
                if w > 0.0 {
                    if let Some(&d) = duals.get(bone) {
                        on.push((w, d));
                    }
                }
            }
            if !on.is_empty() {
                let at = dual_blend(p.as_dvec3(), &on);
                *p = glam::Vec3::new(at.x as f32, at.y as f32, at.z as f32);
            }
        };
        if n >= 1024 {
            use rayon::prelude::*;
            positions.par_iter_mut().enumerate().for_each(eval_dqs);
        } else {
            positions.iter_mut().enumerate().for_each(eval_dqs);
        }
        return Some(out);
    }
    let eval_lbs = |(v, p): (usize, &mut glam::Vec3)| {
        let rest = DVec3::new(p.x as f64, p.y as f64, p.z as f64);
        let mut sum = DVec3::ZERO;
        let mut total = 0.0f64;
        for &(bone, weights) in &layers {
            let w = weights[v] as f64;
            if w > 0.0 {
                if let Some(m) = matrices.get(bone) {
                    sum += m.transform_point3(rest) * w;
                    total += w;
                }
            }
        }
        if total > 0.0 {
            let at = sum / total;
            *p = glam::Vec3::new(at.x as f32, at.y as f32, at.z as f32);
        }
    };
    if n >= 1024 {
        use rayon::prelude::*;
        positions.par_iter_mut().enumerate().for_each(eval_lbs);
    } else {
        positions.iter_mut().enumerate().for_each(eval_lbs);
    }
    Some(out)
}

/// The influences [`skin`] reads, as tables: for each vertex, the bones with a
/// positive weight on it and those weights, CSR over the vertices. What a GPU
/// skinning pass uploads once, so it can do per pose exactly what [`skin`]
/// does. `None` when no bone weighs on the mesh, as for [`skin`].
pub fn influences(mesh: &MeshData, armature: &Armature) -> Option<(Vec<u32>, Vec<u32>, Vec<f32>)> {
    let n = mesh.num_verts() as usize;
    let layers: Vec<(u32, &[f32])> = armature
        .bones
        .iter()
        .enumerate()
        .filter_map(|(i, bone)| {
            let layer = mesh.attributes().get(&weight_layer(&bone.name))?;
            match (&layer.domain, &layer.data) {
                (Domain::Point, AttrData::F32(w)) if w.len() == n => Some((i as u32, w.as_slice())),
                _ => None,
            }
        })
        .collect();
    if layers.is_empty() {
        return None;
    }
    let mut offsets = Vec::with_capacity(n + 1);
    let mut bones = Vec::new();
    let mut weights = Vec::new();
    offsets.push(0);
    for v in 0..n {
        for (bone, w) in &layers {
            if w[v] > 0.0 {
                bones.push(*bone);
                weights.push(w[v]);
            }
        }
        offsets.push(bones.len() as u32);
    }
    Some((offsets, bones, weights))
}

/// Weights from distance: each vertex follows the bones nearest it.
///
/// Blender's "With Automatic Weights" solves heat diffusion over the surface;
/// this is the envelope it falls back to — the inverse fourth power of the
/// distance to each bone's segment, so the nearest bone dominates and a
/// vertex midway between two shares them, kept to the four nearest and
/// normalised. It is a starting point for weight painting, which is what
/// Blender's is too.
///
/// `mesh_to_armature` as for [`skin_matrices`]. One layer per bone, every
/// bone's, so a bone that ends up with no weight still has a group to paint.
pub fn automatic_weights(
    mesh: &MeshData,
    armature: &Armature,
    mesh_to_armature: DAffine3,
) -> Vec<(String, Vec<f32>)> {
    let any_deform = armature.bones.iter().any(|b| b.deform);
    let segments: Vec<(DVec3, DVec3)> = armature.bones.iter().map(|b| (b.head, b.tail)).collect();
    let mut layers: Vec<Vec<f32>> = vec![vec![0.0; mesh.num_verts() as usize]; segments.len()];
    for (v, p) in mesh.positions().iter().enumerate() {
        let at = mesh_to_armature.transform_point3(DVec3::new(p.x as f64, p.y as f64, p.z as f64));
        let mut near: Vec<(usize, f64)> = segments
            .iter()
            .enumerate()
            .filter(|(i, _)| !any_deform || armature.bones[*i].deform)
            .map(|(i, (a, b))| (i, distance_to_segment(at, *a, *b)))
            .collect();
        near.sort_by(|x, y| x.1.total_cmp(&y.1));
        near.truncate(4);
        let raw: Vec<(usize, f64)> = near
            .iter()
            .map(|&(i, d)| (i, 1.0 / d.max(1e-4).powi(4)))
            .collect();
        let total: f64 = raw.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for (i, w) in raw {
                layers[i][v] = (w / total) as f32;
            }
        }
    }
    armature
        .bones
        .iter()
        .map(|b| weight_layer(&b.name))
        .zip(layers)
        .collect()
}

/// Weights by heat, as Blender's "With Automatic Weights" makes them: each
/// vertex is warmed by the bone nearest it, and the warmth spreads along the
/// surface — so a thigh's weight runs down its own leg and does not leap the
/// gap to the other, as weights by distance through the air do.
///
/// For each bone, `(L + H) w = H p`: `L` the surface's Laplacian (edges
/// weighted by the inverse square of their length, so it measures in the
/// same units as `H`), `H` each vertex's heat — the inverse square of its
/// distance to its nearest bone — and `p` one where that bone is the
/// nearest. The matrix is the same for every bone; each is solved by
/// conjugate gradients from its own `p`. Then, as [`automatic_weights`]:
/// the four strongest, normalised.
pub fn heat_weights(
    mesh: &MeshData,
    armature: &Armature,
    mesh_to_armature: DAffine3,
    visibility: bool,
) -> Vec<(String, Vec<f32>)> {
    let n = mesh.num_verts() as usize;
    let names: Vec<String> = armature
        .bones
        .iter()
        .map(|b| weight_layer(&b.name))
        .collect();
    if n == 0 || armature.bones.is_empty() {
        return names.into_iter().map(|name| (name, vec![0.0; n])).collect();
    }
    let points: Vec<DVec3> = mesh
        .positions()
        .iter()
        .map(|p| mesh_to_armature.transform_point3(p.as_dvec3()))
        .collect();
    let segments: Vec<(DVec3, DVec3)> = armature.bones.iter().map(|b| (b.head, b.tail)).collect();

    // The edges, weighted, as rows: the Laplacian without its diagonal.
    let lengths: Vec<f64> = mesh
        .edges()
        .iter()
        .map(|e| points[e[0] as usize].distance(points[e[1] as usize]))
        .collect();
    let typical = {
        let mut l: Vec<f64> = lengths.iter().copied().filter(|l| *l > 0.0).collect();
        l.sort_by(f64::total_cmp);
        l.get(l.len() / 2).copied().unwrap_or(1.0)
    };
    let floor = (typical * 1e-3).powi(2);
    let mut rows: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for (e, l) in mesh.edges().iter().zip(&lengths) {
        let (a, b) = (e[0] as usize, e[1] as usize);
        if a == b || a >= n || b >= n {
            continue;
        }
        let w = 1.0 / (l * l).max(floor);
        rows[a].push((b, w));
        rows[b].push((a, w));
    }
    let degree: Vec<f64> = rows
        .iter()
        .map(|r| r.iter().map(|(_, w)| w).sum())
        .collect();

    // Each vertex's nearest bones — all of them, at a tie — and its heat.
    // With `visibility`, the nearest it can see: the line from the bone to
    // the vertex meets no other surface first. A ribcage's side is nearest
    // the upper arm hanging beside it, and the skin between says the arm is
    // not its bone. A vertex that sees none takes the nearest. Off, folds
    // such as a groin are left alone, which on a figure with its arms out
    // tears less — measured on a Mixamo body.
    let triangles: Vec<[u32; 3]> = (0..mesh.num_faces())
        .flat_map(|f| {
            let ring = mesh.face_verts(f);
            (1..ring.len().saturating_sub(1))
                .map(|i| [ring[0], ring[i], ring[i + 1]])
                .collect::<Vec<_>>()
        })
        .collect();
    let flat: Vec<glam::Vec3> = points.iter().map(|p| p.as_vec3()).collect();
    let tree = kreate_math::Bvh::build(&flat, &triangles);
    let gap = (typical * 0.05) as f32;
    let sees = |from: DVec3, to: DVec3| -> bool {
        let span = (to - from).length() as f32;
        if span <= gap {
            return true;
        }
        let ray = kreate_math::Ray::new(from.as_vec3(), (to - from).as_vec3());
        tree.raycast(&flat, &triangles, &ray, span - gap).is_none()
    };
    let any_deform = armature.bones.iter().any(|b| b.deform);
    let near_floor = (typical * 0.1).powi(2);
    let mut nearest: Vec<Vec<usize>> = Vec::with_capacity(n);
    let mut heat: Vec<f64> = Vec::with_capacity(n);
    for p in &points {
        let mut d: Vec<(usize, f64, DVec3)> = segments
            .iter()
            .enumerate()
            .filter(|(i, _)| !any_deform || armature.bones[*i].deform)
            .map(|(i, (a, b))| {
                let on = closest_on_segment(*p, *a, *b);
                (i, on.distance(*p), on)
            })
            .collect();
        d.sort_by(|x, y| x.1.total_cmp(&y.1));
        // The nearest few, tried in order; most vertices see the first.
        let seen = if visibility {
            d.iter()
                .take(6)
                .find(|(_, _, on)| sees(*on, *p))
                .map(|(_, dist, _)| *dist)
        } else {
            Some(d[0].1)
        };
        let best = seen.unwrap_or(d[0].1);
        nearest.push(
            d.iter()
                .filter(|(_, x, on)| {
                    *x <= best * 1.0001 + 1e-9 && (!visibility || seen.is_none() || sees(*on, *p))
                })
                .map(|(i, _, _)| *i)
                .collect(),
        );
        heat.push(1.0 / (best * best).max(near_floor));
    }
    let diagonal: Vec<f64> = degree.iter().zip(&heat).map(|(l, h)| l + h).collect();
    let apply = |x: &[f64], out: &mut [f64]| {
        for (i, row) in rows.iter().enumerate() {
            let mut sum = diagonal[i] * x[i];
            for (j, w) in row {
                sum -= w * x[*j];
            }
            out[i] = sum;
        }
    };

    let mut layers: Vec<Vec<f32>> = vec![vec![0.0; n]; segments.len()];
    for (bone, layer) in layers.iter_mut().enumerate() {
        let p: Vec<f64> = nearest
            .iter()
            .map(|ties| {
                if ties.contains(&bone) {
                    1.0 / ties.len() as f64
                } else {
                    0.0
                }
            })
            .collect();
        if p.iter().all(|v| *v == 0.0) {
            continue;
        }
        let rhs: Vec<f64> = p.iter().zip(&heat).map(|(p, h)| p * h).collect();
        let x = conjugate_gradients(&apply, &diagonal, &rhs, p);
        for (out, v) in layer.iter_mut().zip(x) {
            *out = v.clamp(0.0, 1.0) as f32;
        }
    }

    // The four strongest, normalised; a vertex left with none follows its
    // nearest bone.
    for v in 0..n {
        let mut strongest: Vec<(usize, f32)> = layers
            .iter()
            .enumerate()
            .map(|(i, l)| (i, l[v]))
            .filter(|(_, w)| *w > 0.01)
            .collect();
        strongest.sort_by(|a, b| b.1.total_cmp(&a.1));
        strongest.truncate(4);
        for l in layers.iter_mut() {
            l[v] = 0.0;
        }
        let total: f32 = strongest.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for (i, w) in strongest {
                layers[i][v] = w / total;
            }
        } else if let Some(&i) = nearest[v].first() {
            layers[i][v] = 1.0;
        }
    }
    names.into_iter().zip(layers).collect()
}

/// Solves `A x = b` for a symmetric positive definite `A`, given as a
/// product, by conjugate gradients with the diagonal as preconditioner,
/// from `x`.
fn conjugate_gradients(
    apply: &dyn Fn(&[f64], &mut [f64]),
    diagonal: &[f64],
    b: &[f64],
    mut x: Vec<f64>,
) -> Vec<f64> {
    let n = b.len();
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let mut ax = vec![0.0; n];
    apply(&x, &mut ax);
    let mut r: Vec<f64> = b.iter().zip(&ax).map(|(b, a)| b - a).collect();
    let mut z: Vec<f64> = r
        .iter()
        .zip(diagonal)
        .map(|(r, d)| r / d.max(1e-12))
        .collect();
    let mut d = z.clone();
    let mut rz = dot(&r, &z);
    let stop = dot(b, b).sqrt() * 1e-5;
    let mut ad = vec![0.0; n];
    for _ in 0..2000 {
        if dot(&r, &r).sqrt() <= stop {
            break;
        }
        apply(&d, &mut ad);
        let dad = dot(&d, &ad);
        if dad <= 0.0 {
            break;
        }
        let alpha = rz / dad;
        for i in 0..n {
            x[i] += alpha * d[i];
            r[i] -= alpha * ad[i];
        }
        for i in 0..n {
            z[i] = r[i] / diagonal[i].max(1e-12);
        }
        let next = dot(&r, &z);
        let beta = next / rz.max(1e-300);
        rz = next;
        for i in 0..n {
            d[i] = z[i] + beta * d[i];
        }
    }
    x
}

/// The point of segment `ab` nearest `p`.
fn closest_on_segment(p: DVec3, a: DVec3, b: DVec3) -> DVec3 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 {
        ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    a + ab * t
}

fn distance_to_segment(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 {
        ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * t - p).length()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::armature::Bone;
    use kreate_math::DQuat;

    /// Two bones standing on each other, and a column of vertices beside them.
    fn arm() -> Armature {
        let mut a = Armature::new("Arm");
        a.bones[0].name = "Upper".into();
        a.add_bone(Bone {
            name: "Lower".into(),
            parent: Some(0),
            head: DVec3::Z,
            tail: DVec3::new(0.0, 0.0, 2.0),
            connected: true,
            ..Default::default()
        });
        a
    }

    fn column() -> MeshData {
        let mut m = kreate_mesh::primitives::cube(0.2);
        // Stretch the cube into a column two units tall, from z = 0.
        for p in m.positions_mut() {
            p.z = (p.z + 0.1) * 10.0;
        }
        m
    }

    #[test]
    fn dual_quaternions_agree_with_the_linear_blend_for_one_bone_and_keep_volume_for_two() {
        // A column with rings all the way up, so the joint has vertices.
        let mut m = kreate_mesh::primitives::uv_sphere(0.5, 16, 24);
        for p in m.positions_mut() {
            p.x *= 0.4;
            p.y *= 0.4;
            p.z = (p.z + 0.5) * 2.0;
        }
        let a = arm();
        let mut weighted = m.clone();
        for (name, w) in automatic_weights(&m, &a, DAffine3::IDENTITY) {
            weighted.attributes_mut().insert(
                &name,
                Domain::Point,
                AttrData::F32(std::sync::Arc::new(w)),
            );
        }
        // A twist and a scale on the lower bone: one bone alone is the same
        // matrix either way.
        let mut pose = Pose::default();
        pose.entry("Lower").transform.rotation = DQuat::from_rotation_y(2.4);
        pose.entry("Lower").transform.scale = DVec3::new(1.3, 0.8, 1.1);
        let matrices = skin_matrices(&a, &pose, DAffine3::IDENTITY);
        let p = DVec3::new(0.3, -0.2, 1.7);
        let by_dq = dual_blend(p, &[(1.0, DualBone::of(&matrices[1]))]);
        assert!(by_dq.distance(matrices[1].transform_point3(p)) < 1e-9);
        let linear = skin(&weighted, &a, &matrices).unwrap();
        let dual = skin_with(&weighted, &a, &matrices, true).unwrap();
        // At the joint the twist pinches the linear blend towards the bone;
        // the dual blend keeps it out. Measured as the mean distance from the
        // column's axis of the vertices around the joint.
        let spread = |mesh: &MeshData| {
            let near: Vec<f32> = m
                .positions()
                .iter()
                .zip(mesh.positions())
                .filter(|(rest, _)| (rest.z - 1.0).abs() < 0.3)
                .map(|(_, now)| (now.x * now.x + now.y * now.y).sqrt())
                .collect();
            near.iter().sum::<f32>() / near.len() as f32
        };
        let rest = spread(&weighted);
        assert!(
            spread(&linear) < rest * 0.8,
            "the linear blend should pinch: {} of {rest}",
            spread(&linear)
        );
        assert!(
            spread(&dual) > spread(&linear) * 1.15,
            "{} vs {}",
            spread(&dual),
            spread(&linear)
        );
    }

    #[test]
    fn automatic_weights_follow_the_nearest_bone_and_sum_to_one() {
        let m = column();
        let weights = automatic_weights(&m, &arm(), DAffine3::IDENTITY);
        assert_eq!(
            weights.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["weight:Upper", "weight:Lower"]
        );
        for (v, p) in m.positions().iter().enumerate() {
            let (up, low) = (weights[0].1[v], weights[1].1[v]);
            assert!(((up + low) - 1.0).abs() < 1e-5);
            if p.z < 0.5 {
                assert!(
                    up > 0.9,
                    "a vertex at the bottom follows the upper bone: {up}"
                );
            }
            if p.z > 1.5 {
                assert!(
                    low > 0.9,
                    "a vertex at the top follows the lower bone: {low}"
                );
            }
        }
    }

    #[test]
    fn bending_the_lower_bone_bends_the_top_of_the_column_and_leaves_the_bottom() {
        let mut m = column();
        for (name, w) in automatic_weights(&m, &arm(), DAffine3::IDENTITY) {
            m.attributes_mut()
                .insert(&name, Domain::Point, AttrData::F32(std::sync::Arc::new(w)));
        }
        let a = arm();
        let mut pose = Pose::default();
        // A quarter turn about the lower bone's own X, at the elbow.
        pose.entry("Lower").transform.rotation =
            DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
        let bent = skin(&m, &a, &skin_matrices(&a, &pose, DAffine3::IDENTITY))
            .expect("the mesh is weighted");
        for (rest, now) in m.positions().iter().zip(bent.positions()) {
            if rest.z < 0.5 {
                assert!(
                    (*rest - *now).length() < 0.05,
                    "the bottom moved: {rest:?} -> {now:?}"
                );
            }
            if rest.z > 1.9 {
                // Turned about the elbow: the top swings out sideways and down.
                assert!(
                    now.z < 1.2,
                    "the top did not bend over: {rest:?} -> {now:?}"
                );
            }
        }
    }

    #[test]
    fn at_rest_nothing_moves_and_an_unweighted_mesh_is_left_alone() {
        let mut m = column();
        let a = arm();
        assert!(skin(
            &m,
            &a,
            &skin_matrices(&a, &Pose::default(), DAffine3::IDENTITY)
        )
        .is_none());
        for (name, w) in automatic_weights(&m, &a, DAffine3::IDENTITY) {
            m.attributes_mut()
                .insert(&name, Domain::Point, AttrData::F32(std::sync::Arc::new(w)));
        }
        let still = skin(
            &m,
            &a,
            &skin_matrices(&a, &Pose::default(), DAffine3::IDENTITY),
        )
        .unwrap();
        for (a, b) in m.positions().iter().zip(still.positions()) {
            assert!((*a - *b).length() < 1e-5);
        }
    }

    #[test]
    fn the_matrices_carry_the_objects_placement() {
        // The armature a metre to the side of the mesh: at rest the skin must
        // still be the identity, and a pose must turn about the bone where it
        // really is.
        let a = arm();
        let mesh_to_armature = DAffine3::from_translation(DVec3::new(-1.0, 0.0, 0.0));
        let rest = skin_matrices(&a, &Pose::default(), mesh_to_armature);
        for m in &rest {
            assert!(m.abs_diff_eq(DAffine3::IDENTITY, 1e-12));
        }
        let mut pose = Pose::default();
        pose.entry("Upper").transform.rotation = DQuat::from_rotation_x(std::f64::consts::PI);
        let turned = skin_matrices(&a, &pose, mesh_to_armature)[0];
        // The bone's head, in the mesh's space, is at x = 1: it stays put.
        assert!((turned.transform_point3(DVec3::X) - DVec3::X).length() < 1e-9);
    }
    /// Two legs side by side, each a column on its own bone. By distance,
    /// each leg's inner side takes some of the other's bone across the gap;
    /// by heat, which spreads along the surface, none does.
    #[test]
    fn heat_keeps_each_leg_on_its_own_bone() {
        let mut positions = Vec::new();
        let mut faces: Vec<Vec<u32>> = Vec::new();
        for x in [-0.12f32, 0.12] {
            let mut col = kreate_mesh::primitives::uv_sphere(0.5, 12, 16);
            for p in col.positions_mut() {
                p.x = p.x * 0.18 + x;
                p.y *= 0.18;
                p.z = (p.z + 0.5) * 0.9;
            }
            let base = positions.len() as u32;
            positions.extend(col.positions().iter().copied());
            for f in 0..col.num_faces() {
                faces.push(col.face_verts(f).iter().map(|v| v + base).collect());
            }
        }
        let legs = MeshData::from_faces(positions, &faces);
        let mut rig = Armature::new("Legs");
        rig.bones[0].name = "Thigh.L".into();
        rig.bones[0].head = DVec3::new(0.12, 0.0, 0.9);
        rig.bones[0].tail = DVec3::new(0.12, 0.0, 0.0);
        rig.add_bone(Bone {
            name: "Thigh.R".into(),
            head: DVec3::new(-0.12, 0.0, 0.9),
            tail: DVec3::new(-0.12, 0.0, 0.0),
            ..Default::default()
        });
        let across = |layers: &[(String, Vec<f32>)]| -> f32 {
            let right = &layers
                .iter()
                .find(|(n, _)| n.ends_with("Thigh.R"))
                .expect("R")
                .1;
            legs.positions()
                .iter()
                .zip(right)
                .filter(|(p, _)| p.x > 0.0)
                .map(|(_, w)| *w)
                .fold(0.0, f32::max)
        };
        let by_distance = automatic_weights(&legs, &rig, DAffine3::IDENTITY);
        let by_heat = heat_weights(&legs, &rig, DAffine3::IDENTITY, false);
        assert!(
            across(&by_distance) > 0.01,
            "distance reaches across the gap"
        );
        assert_eq!(across(&by_heat), 0.0, "heat does not");
        // Every vertex followed fully.
        for v in 0..legs.num_verts() as usize {
            let total: f32 = by_heat.iter().map(|(_, w)| w[v]).sum();
            assert!((total - 1.0).abs() < 1e-4, "vertex {v}: {total}");
        }
    }

    /// An arm hanging close beside a body, each a closed column: the body's
    /// side is nearer the arm's bone than its own, but sees it only through
    /// two skins, so it stays on the spine.
    #[test]
    fn heat_does_not_reach_through_the_skin_to_a_bone_beside() {
        let column = |x: f32, radius: f32| {
            let mut c = kreate_mesh::primitives::uv_sphere(0.5, 16, 16);
            for p in c.positions_mut() {
                p.x = p.x * radius * 2.0 + x;
                p.y *= radius * 2.0;
                p.z = (p.z + 0.5) * 1.0;
            }
            c
        };
        let (body, arm) = (column(0.0, 0.2), column(0.3, 0.06));
        let mut positions: Vec<glam::Vec3> = body.positions().to_vec();
        let base = positions.len() as u32;
        positions.extend(arm.positions().iter().copied());
        let mut faces: Vec<Vec<u32>> = (0..body.num_faces())
            .map(|f| body.face_verts(f).to_vec())
            .collect();
        faces.extend(
            (0..arm.num_faces()).map(|f| arm.face_verts(f).iter().map(|v| v + base).collect()),
        );
        let mesh = MeshData::from_faces(positions, &faces);
        let mut rig = Armature::new("Rig");
        rig.bones[0].name = "Spine".into();
        rig.bones[0].head = DVec3::new(0.0, 0.0, 0.0);
        rig.bones[0].tail = DVec3::new(0.0, 0.0, 1.0);
        rig.add_bone(Bone {
            name: "Arm".into(),
            head: DVec3::new(0.3, 0.0, 1.0),
            tail: DVec3::new(0.3, 0.0, 0.0),
            ..Default::default()
        });
        let layers = heat_weights(&mesh, &rig, DAffine3::IDENTITY, true);
        let arm_weights = &layers
            .iter()
            .find(|(n, _)| n.ends_with("Arm"))
            .expect("arm")
            .1;
        // The body's side facing the arm: x near 0.2, between the ends.
        let side = mesh
            .positions()
            .iter()
            .enumerate()
            .take(base as usize)
            .filter(|(_, p)| p.x > 0.18 && p.z > 0.3 && p.z < 0.7)
            .map(|(v, _)| arm_weights[v])
            .fold(0.0f32, f32::max);
        assert!(side < 0.05, "the body's side follows the arm by {side}");
    }

    /// One column on two bones: the bottom on the first, the top on the
    /// second, and a blend between rather than a cut.
    #[test]
    fn heat_blends_across_a_joint() {
        let mut m = kreate_mesh::primitives::uv_sphere(0.5, 12, 32);
        for p in m.positions_mut() {
            p.x *= 0.3;
            p.y *= 0.3;
            p.z = (p.z + 0.5) * 2.0;
        }
        let layers = heat_weights(&m, &arm(), DAffine3::IDENTITY, false);
        let lower = &layers
            .iter()
            .find(|(n, _)| n.ends_with("Lower"))
            .expect("lower")
            .1;
        let mut low = 0.0f32;
        let mut high = 0.0f32;
        let mut between = false;
        for (p, w) in m.positions().iter().zip(lower) {
            if p.z < 0.6 {
                low = low.max(*w);
            }
            if p.z > 1.6 {
                high = high.max(*w);
            }
            if (0.9..1.1).contains(&p.z) && *w > 0.15 && *w < 0.85 {
                between = true;
            }
        }
        assert!(low < 0.05, "the bottom stays on the first: {low}");
        assert!(high > 0.95, "the top goes with the second: {high}");
        assert!(between, "the joint is a blend");
        // Non-deforming control/IK bones must never steal skin weights.
        let cube = kreate_mesh::primitives::cube(1.0);
        let mut arm = Armature::new("Rig");
        arm.bones.clear();
        arm.add_bone(crate::armature::Bone {
            name: "Body".into(),
            head: DVec3::new(0.0, 0.0, -0.5),
            tail: DVec3::new(0.0, 0.0, 0.5),
            deform: true,
            ..Default::default()
        });
        arm.add_bone(crate::armature::Bone {
            name: "IK_Target".into(),
            head: DVec3::new(0.0, 0.0, 0.0),
            tail: DVec3::new(0.1, 0.0, 0.0),
            deform: false,
            ..Default::default()
        });
        for weights in [
            automatic_weights(&cube, &arm, DAffine3::IDENTITY),
            heat_weights(&cube, &arm, DAffine3::IDENTITY, false),
        ] {
            let ik = weights
                .iter()
                .find(|(n, _)| *n == weight_layer("IK_Target"))
                .map(|(_, w)| w)
                .unwrap();
            let body = weights
                .iter()
                .find(|(n, _)| *n == weight_layer("Body"))
                .map(|(_, w)| w)
                .unwrap();
            assert!(ik.iter().all(|&w| w == 0.0), "IK bone got weight: {ik:?}");
            assert!(body.iter().all(|&w| (w - 1.0).abs() < 1e-4));
        }
    }
    #[test]
    fn sparse_weights_matches_dense_skin_and_saves_memory() {
        let mut m = kreate_mesh::primitives::grid(2.0, 32, 32); // 1089 verts -> exercises parallel path
        let n = m.num_verts() as usize;
        let mut a = Armature::new("Rig");
        // Build 30 bones; each vertex is only influenced by 1..2 bones.
        for i in 0..30usize {
            a.add_bone(crate::armature::Bone {
                name: format!("B{i}"),
                parent: i.checked_sub(1),
                head: DVec3::new(0.0, 0.0, i as f64 * 0.1),
                tail: DVec3::new(0.0, 0.0, (i + 1) as f64 * 0.1),
                connected: i > 0,
                ..Default::default()
            });
            let mut w = vec![0.0f32; n];
            for (v, slot) in w.iter_mut().enumerate() {
                if v % 30 == i {
                    *slot = 0.7;
                } else if (v + 1) % 30 == i {
                    *slot = 0.3;
                }
            }
            m.attributes_mut().insert(
                &weight_layer(&format!("B{i}")),
                Domain::Point,
                AttrData::F32(std::sync::Arc::new(w)),
            );
        }
        let mut pose = Pose::default();
        pose.entry("B3").transform.rotation = kreate_math::DQuat::from_rotation_x(0.4);
        pose.entry("B10").transform.translation = DVec3::new(0.2, -0.1, 0.05);
        let matrices = skin_matrices(&a, &pose, DAffine3::IDENTITY);

        let sparse = SparseWeights::from_mesh(&m, &a).expect("sparse weights extracted");
        let dense_bytes = 30 * n * std::mem::size_of::<f32>();
        assert!(
            sparse.memory_bytes() * 4 < dense_bytes,
            "expected >4x memory reduction: sparse={} vs dense={}",
            sparse.memory_bytes(),
            dense_bytes
        );

        for preserve_volume in [false, true] {
            let dense_out = skin_with(&m, &a, &matrices, preserve_volume).unwrap();
            let sparse_out = sparse.deform(&m, &matrices, preserve_volume);
            for (p, q) in dense_out.positions().iter().zip(sparse_out.positions()) {
                assert!(
                    p.distance(*q) < 1e-5,
                    "sparse vs dense mismatch (dqs={preserve_volume}): {p:?} vs {q:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod cost {
    use super::*;

    /// How long skinning a large mesh takes, for the plan's numbers. Ignored:
    /// a timing is a measurement, not a test.
    #[test]
    #[ignore]
    fn skinning_cost() {
        let mut m = kreate_mesh::primitives::grid(2.0, 447, 447);
        let n = m.num_verts() as usize;
        let a = {
            let mut a = Armature::new("Arm");
            a.add_bone(crate::armature::Bone {
                name: "B".into(),
                parent: Some(0),
                head: DVec3::Z,
                tail: DVec3::Z * 2.0,
                connected: true,
                ..Default::default()
            });
            a
        };
        for (name, w) in automatic_weights(&m, &a, DAffine3::IDENTITY) {
            m.attributes_mut()
                .insert(&name, Domain::Point, AttrData::F32(std::sync::Arc::new(w)));
        }
        let mut pose = Pose::default();
        pose.entry("B").transform.rotation = kreate_math::DQuat::from_rotation_x(0.5);
        let matrices = skin_matrices(&a, &pose, DAffine3::IDENTITY);
        let start = std::time::Instant::now();
        let runs = 10;
        for _ in 0..runs {
            std::hint::black_box(skin(&m, &a, &matrices));
        }
        eprintln!(
            "skin {n} vertices: {:.2} ms",
            start.elapsed().as_secs_f64() * 1000.0 / runs as f64
        );
    }
}
