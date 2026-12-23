//! Multi-constraint 3D assembly mate solver, non-destructive exploded states,
//! and indented Bill of Materials (BOM) generation.

use std::collections::{BTreeMap, HashMap};

use kreate_math::{DAffine3, DQuat, DVec3};
use kreate_reflect::Uid;

use crate::document::{Document, ObjectId};
use crate::modifier::{EvalCtx, ModifierCache};

/// Geometric constraint between two assembly parts (`body_a` and `body_b`).
#[derive(Clone, Debug, PartialEq)]
pub enum AssemblyMateKind {
    /// Planar contact: face point `anchor_a` / normal `axis_a` on `body_a`
    /// lies at `offset` metres along `axis_b` from `anchor_b` on `body_b`,
    /// with normals anti-parallel (`flip = true`, face-to-face) or parallel
    /// (`flip = false`, flush).
    Planar { offset: f64, flip: bool },
    /// Concentric axes: line `(anchor_a, axis_a)` aligns coaxially with
    /// `(anchor_b, axis_b)`. When `axial_offset` is `Some(d)`, also pins the
    /// axial distance along `axis_b` to `d`.
    Concentric { axial_offset: Option<f64> },
    /// Pins the Euclidean distance between `anchor_a` and `anchor_b`.
    Distance { distance: f64 },
    /// Keeps unit directions `axis_a` and `axis_b` parallel.
    Parallel,
    /// Keeps unit directions `axis_a` and `axis_b` perpendicular (90°).
    Perpendicular,
    /// Constrains the angle between `axis_a` and `axis_b` to `radians`.
    Angle { radians: f64 },
}

/// One assembly mate linking two bodies in their respective local frames.
#[derive(Clone, Debug, PartialEq)]
pub struct AssemblyMate {
    pub body_a: Uid,
    pub anchor_a: DVec3,
    pub axis_a: DVec3,
    pub body_b: Uid,
    pub anchor_b: DVec3,
    pub axis_b: DVec3,
    pub kind: AssemblyMateKind,
}

/// Rigid pose (position + orientation) of a body in world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidPose {
    pub translation: DVec3,
    pub rotation: DQuat,
}

impl RigidPose {
    pub fn transform_point(&self, p: DVec3) -> DVec3 {
        self.translation + self.rotation * p
    }
    pub fn transform_dir(&self, d: DVec3) -> DVec3 {
        (self.rotation * d).normalize_or_zero()
    }
}

/// Outcome of the multi-constraint 3D rigid-body assembly solver.
#[derive(Clone, Debug)]
pub struct SolveReport {
    pub poses: HashMap<Uid, RigidPose>,
    pub iterations: usize,
    pub max_residual: f64,
    pub converged: bool,
}

/// Evaluates scalar residuals for all `mates` under `poses`.
fn eval_residuals(mates: &[AssemblyMate], poses: &HashMap<Uid, RigidPose>) -> Vec<f64> {
    let mut r = Vec::with_capacity(mates.len() * 4);
    for m in mates {
        let (Some(pa), Some(pb)) = (poses.get(&m.body_a), poses.get(&m.body_b)) else {
            continue;
        };
        let wa = pa.transform_point(m.anchor_a);
        let wb = pb.transform_point(m.anchor_b);
        let na = pa.transform_dir(m.axis_a);
        let nb = pb.transform_dir(m.axis_b);
        let diff = wa - wb;
        match m.kind {
            AssemblyMateKind::Planar { offset, flip } => {
                // Distance from anchor_a to plane of B at `offset` along nb.
                r.push(diff.dot(nb) - offset);
                // Align normals: na == -nb if flip else na == nb.
                let target = if flip { -nb } else { nb };
                let cross = na.cross(target);
                r.push(cross.x);
                r.push(cross.y);
                r.push(cross.z);
                // Keep sign consistent when nearly anti-aligned.
                let dot_err = (1.0 - na.dot(target)).max(0.0);
                if dot_err > 1.5 {
                    r.push(dot_err);
                } else {
                    r.push(0.0);
                }
            }
            AssemblyMateKind::Concentric { axial_offset } => {
                // Radial displacement perpendicular to nb must be zero.
                let radial = diff - nb * diff.dot(nb);
                r.push(radial.x);
                r.push(radial.y);
                r.push(radial.z);
                // Axes must be parallel (cross product == 0).
                let cross = na.cross(nb);
                r.push(cross.x);
                r.push(cross.y);
                r.push(cross.z);
                if let Some(ax) = axial_offset {
                    r.push(diff.dot(nb) - ax);
                }
            }
            AssemblyMateKind::Distance { distance } => {
                r.push(diff.length() - distance);
            }
            AssemblyMateKind::Parallel => {
                let cross = na.cross(nb);
                r.push(cross.x);
                r.push(cross.y);
                r.push(cross.z);
            }
            AssemblyMateKind::Perpendicular => {
                r.push(na.dot(nb));
            }
            AssemblyMateKind::Angle { radians } => {
                r.push(na.dot(nb) - radians.cos());
            }
        }
    }
    r
}

/// Perturbs a single scalar DOF `dof` (0..3 translation, 3..6 small-angle
/// rotation on `SO(3)`) of `pose` by `eps`.
fn perturb(pose: RigidPose, dof: usize, eps: f64) -> RigidPose {
    match dof {
        0 => RigidPose {
            translation: pose.translation + DVec3::new(eps, 0.0, 0.0),
            rotation: pose.rotation,
        },
        1 => RigidPose {
            translation: pose.translation + DVec3::new(0.0, eps, 0.0),
            rotation: pose.rotation,
        },
        2 => RigidPose {
            translation: pose.translation + DVec3::new(0.0, 0.0, eps),
            rotation: pose.rotation,
        },
        3 => RigidPose {
            translation: pose.translation,
            rotation: (DQuat::from_rotation_x(eps) * pose.rotation).normalize(),
        },
        4 => RigidPose {
            translation: pose.translation,
            rotation: (DQuat::from_rotation_y(eps) * pose.rotation).normalize(),
        },
        _ => RigidPose {
            translation: pose.translation,
            rotation: (DQuat::from_rotation_z(eps) * pose.rotation).normalize(),
        },
    }
}

/// Solves a dense symmetric positive-definite linear system `A x = b` via
/// Gaussian elimination with partial pivoting.
fn solve_linear(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for col in 0..n {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (row, rvec) in a.iter().enumerate().skip(col + 1) {
            if rvec[col].abs() > best {
                best = rvec[col].abs();
                pivot = row;
            }
        }
        if best < 1e-15 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        let diag = a[col][col];
        let (above, below) = a.split_at_mut(col + 1);
        let pivoted = &above[col];
        for (row, rvec) in below.iter_mut().enumerate().map(|(i, r)| (col + 1 + i, r)) {
            let f = rvec[col] / diag;
            if f.abs() < 1e-18 {
                continue;
            }
            for (x, p) in rvec.iter_mut().zip(pivoted).skip(col) {
                *x -= f * p;
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for row in (0..n).rev() {
        let mut sum = b[row];
        for k in (row + 1)..n {
            sum -= a[row][k] * x[k];
        }
        x[row] = sum / a[row][row];
    }
    Some(x)
}

/// Solves a multi-constraint 3D assembly simultaneously using damped
/// Levenberg-Marquardt over `SE(3)` poses for all ungrounded bodies.
///
/// Bodies listed in `grounded` stay fixed at their initial poses.
pub fn solve_assembly(
    initial: &HashMap<Uid, RigidPose>,
    grounded: &[Uid],
    mates: &[AssemblyMate],
    max_iters: usize,
) -> SolveReport {
    let mut poses = initial.clone();
    let mut free_bodies: Vec<Uid> = initial
        .keys()
        .copied()
        .filter(|u| !grounded.contains(u))
        .collect();
    free_bodies.sort_by_key(|u| u.raw());
    let n_vars = free_bodies.len() * 6;
    if n_vars == 0 || mates.is_empty() {
        let res = eval_residuals(mates, &poses);
        let max_residual = res.iter().map(|v| v.abs()).fold(0.0f64, f64::max);
        return SolveReport {
            poses,
            iterations: 0,
            max_residual,
            converged: max_residual < 1e-6,
        };
    }

    let eps = 1e-6;
    let mut lambda = 1e-3;
    let mut iterations = 0usize;
    let mut r = eval_residuals(mates, &poses);
    let mut cost: f64 = r.iter().map(|v| v * v).sum();

    for iter in 0..max_iters {
        iterations = iter + 1;
        let max_res = r.iter().map(|v| v.abs()).fold(0.0f64, f64::max);
        if max_res < 1e-7 {
            return SolveReport {
                poses,
                iterations: iter,
                max_residual: max_res,
                converged: true,
            };
        }
        // Numerical Jacobian J (residuals x n_vars), stored column-major for fast J^T J.
        let mut cols: Vec<Vec<f64>> = Vec::with_capacity(n_vars);
        for &uid in &free_bodies {
            let base = poses[&uid];
            for dof in 0..6 {
                poses.insert(uid, perturb(base, dof, eps));
                let r_plus = eval_residuals(mates, &poses);
                let col: Vec<f64> = r_plus
                    .iter()
                    .zip(&r)
                    .map(|(rp, r0)| (rp - r0) / eps)
                    .collect();
                cols.push(col);
            }
            poses.insert(uid, base);
        }

        // Normal equations: (J^T J + lambda I) dx = -J^T r
        let mut jtj = vec![vec![0.0; n_vars]; n_vars];
        let mut jtr = vec![0.0; n_vars];
        for i in 0..n_vars {
            let mut rhs = 0.0;
            for (c, r) in cols[i].iter().zip(&r) {
                rhs -= c * r;
            }
            jtr[i] = rhs;
            for j in i..n_vars {
                let mut dot = 0.0;
                for (a, b) in cols[i].iter().zip(&cols[j]) {
                    dot += a * b;
                }
                jtj[i][j] = dot;
                jtj[j][i] = dot;
            }
            jtj[i][i] += lambda * jtj[i][i].max(1.0);
        }

        let Some(dx) = solve_linear(jtj, jtr) else {
            lambda *= 10.0;
            continue;
        };

        let mut trial = poses.clone();
        for (bi, &uid) in free_bodies.iter().enumerate() {
            let p = trial[&uid];
            let dt = DVec3::new(dx[bi * 6], dx[bi * 6 + 1], dx[bi * 6 + 2]);
            let dw = DVec3::new(dx[bi * 6 + 3], dx[bi * 6 + 4], dx[bi * 6 + 5]);
            let angle = dw.length();
            let dq = if angle > 1e-12 {
                DQuat::from_axis_angle(dw / angle, angle)
            } else {
                DQuat::IDENTITY
            };
            trial.insert(
                uid,
                RigidPose {
                    translation: p.translation + dt,
                    rotation: (dq * p.rotation).normalize(),
                },
            );
        }

        let r_trial = eval_residuals(mates, &trial);
        let cost_trial: f64 = r_trial.iter().map(|v| v * v).sum();
        if cost_trial < cost {
            poses = trial;
            r = r_trial;
            cost = cost_trial;
            lambda = (lambda * 0.3).max(1e-9);
        } else {
            lambda = (lambda * 5.0).min(1e6);
        }
    }

    let max_residual = r.iter().map(|v| v.abs()).fold(0.0f64, f64::max);
    SolveReport {
        poses,
        iterations,
        max_residual,
        converged: max_residual < 1e-5,
    }
}

/// Non-destructive exploded view state: stores per-object displacement vectors
/// without altering the authored `object.transform`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExplodedState {
    /// Active explosion factor in `0.0..=1.0`.
    pub factor: f64,
    /// Per-object world displacement at `factor = 1.0`.
    pub offsets: BTreeMap<Uid, DVec3>,
}

impl ExplodedState {
    /// Generates radial explosion vectors away from the assembly centroid for
    /// every visible mesh object in `doc`.
    pub fn auto_radial(doc: &Document, spread: f64) -> Self {
        let mut centers: Vec<(Uid, DVec3)> = Vec::new();
        for (id, obj) in doc.objects() {
            if !doc.is_shown(id) || obj.mesh().is_none() {
                continue;
            }
            let w = doc.world_transform(id);
            centers.push((obj.uid, w.translation));
        }
        if centers.is_empty() {
            return Self::default();
        }
        let mean = centers.iter().map(|(_, c)| *c).sum::<DVec3>() / centers.len() as f64;
        let mut offsets = BTreeMap::new();
        for (i, (uid, c)) in centers.into_iter().enumerate() {
            let v = c - mean;
            let dir = if v.length() > 1e-6 {
                v.normalize()
            } else {
                // Break exact coincidence deterministically along Z.
                DVec3::new(0.0, 0.0, (i as f64 + 1.0) * 0.25)
            };
            offsets.insert(uid, dir * spread);
        }
        Self {
            factor: 1.0,
            offsets,
        }
    }

    /// Evaluates the non-destructive exploded world transform of `id`.
    pub fn world_transform(&self, doc: &Document, id: ObjectId) -> DAffine3 {
        let mut w = doc.world_transform(id);
        let f = self.factor.clamp(0.0, 1.0);
        if f > 0.0 {
            if let Some(uid) = doc.object_uid(id) {
                if let Some(&delta) = self.offsets.get(&uid) {
                    w.translation += delta * f;
                }
            }
        }
        w
    }
}

/// Solves all multi-part constraints stored in `doc.design.assembly_mates`
/// (holding `doc.design.grounded` fixed) and writes the converged world poses
/// back into each moving object's local transform.
pub fn solve_document_assembly(doc: &mut Document) -> SolveReport {
    let mut mates = doc.design.assembly_mates.clone();
    let grounded = doc.design.grounded.clone();
    let mut initial: HashMap<Uid, RigidPose> = HashMap::new();
    let mut worlds: HashMap<Uid, DAffine3> = HashMap::new();
    for m in &mates {
        for uid in [m.body_a, m.body_b] {
            if let Some(id) = doc.object_by_uid(uid) {
                initial.entry(uid).or_insert_with(|| {
                    let w = doc.world_transform(id);
                    worlds.insert(uid, w);
                    let (_, r, t) = w.to_scale_rotation_translation();
                    RigidPose {
                        translation: t,
                        rotation: r.normalize(),
                    }
                });
            }
        }
    }
    // A mate keeps its faces in each part's own space, before the part is
    // sized; the solver only turns and moves. Each face where the part's size
    // puts it, or a part scaled to twice its size was mated at half of it.
    for m in &mut mates {
        for (uid, anchor, axis) in [
            (m.body_a, &mut m.anchor_a, &mut m.axis_a),
            (m.body_b, &mut m.anchor_b, &mut m.axis_b),
        ] {
            if let (Some(w), Some(pose)) = (worlds.get(&uid), initial.get(&uid)) {
                let back = pose.rotation.inverse();
                *anchor = back * (w.transform_point3(*anchor) - pose.translation);
                *axis = back * w.transform_vector3(*axis).normalize_or_zero();
            }
        }
    }
    let report = solve_assembly(&initial, &grounded, &mates, 60);
    // Apply solved world poses back into each object's local transform,
    // parents before what hangs from them: mating hangs one part from the
    // other, and a child written first was carried off with its parent after.
    // The grounded ones too, for one hanging from a part that moved.
    let mut order: Vec<(usize, u64, ObjectId, DAffine3)> = report
        .poses
        .iter()
        .filter_map(|(uid, pose)| {
            let id = doc.object_by_uid(*uid)?;
            let (from, world) = (initial.get(uid)?, worlds.get(uid)?);
            // The turn and the move alone, over the part as it was: its
            // size, and any skew its parents give it, stay.
            let moved = DAffine3::from_rotation_translation(pose.rotation, pose.translation)
                * DAffine3::from_rotation_translation(from.rotation, from.translation).inverse()
                * *world;
            let mut depth = 0;
            let mut above = doc.object(id)?.parent;
            while let Some(p) = above {
                depth += 1;
                above = doc.object(p).and_then(|o| o.parent);
            }
            Some((depth, uid.raw(), id, moved))
        })
        .collect();
    order.sort_by_key(|(depth, uid, _, _)| (*depth, *uid));
    for (_, _, id, target_world) in order {
        if doc.world_transform(id).abs_diff_eq(target_world, 1e-12) {
            continue;
        }
        let local = doc.above(id).inverse() * target_world;
        let (ls, lr, lt) = local.to_scale_rotation_translation();
        if lt.is_finite() && lr.is_finite() && ls.is_finite() {
            if let Some(o) = doc.object_mut(id) {
                o.transform.translation = lt;
                o.transform.rotation = lr.normalize();
                o.transform.scale = ls;
            }
        }
    }
    report
}

/// One row of an indented hierarchical Bill of Materials (BOM).
#[derive(Clone, Debug, PartialEq)]
pub struct BomRow {
    /// Hierarchical item number (e.g. `"1"`, `"1.1"`, `"1.2"`, `"2"`).
    pub item_no: String,
    pub depth: usize,
    pub name: String,
    pub quantity: u32,
    pub material: String,
    /// Bounding box dimensions `[dx, dy, dz]` in millimetres, along the
    /// part's own axes at the size it is in the scene.
    pub size_mm: [f64; 3],
    /// Estimated single-part volume in cubic centimetres. A part with others
    /// hanging from it is an assembly, and this is all of them and itself.
    pub volume_cm3: f64,
    /// Estimated single-part mass in kilograms (using `doc.design.density`),
    /// likewise.
    pub mass_kg: f64,
}

/// Returns true if `id` is a real physical mesh part (not a camera, light,
/// sketch/drawing, or empty helper).
fn is_bom_part(doc: &Document, id: ObjectId) -> bool {
    let Some(obj) = doc.object(id) else {
        return false;
    };
    obj.visible
        && obj.mesh().is_some()
        && obj.drawing.is_none()
        && obj.sketch_lines.is_empty()
        && obj.curve.is_none()
}

/// Returns true if `id` is either a physical part or an assembly node that
/// contains at least one physical part descendant.
fn has_bom_content(doc: &Document, id: ObjectId) -> bool {
    let Some(obj) = doc.object(id) else {
        return false;
    };
    if !obj.visible {
        return false;
    }
    if is_bom_part(doc, id) {
        return true;
    }
    doc.objects()
        .filter(|(_, o)| o.parent == Some(id))
        .any(|(cid, _)| has_bom_content(doc, cid))
}

/// One part's size in millimetres and volume in cubic centimetres, as the
/// scene shows it: what its features and modifiers make, at its scale. The
/// mesh it holds would not do — a body made from sketches holds an empty one.
fn measured(doc: &Document, id: ObjectId, eval: &mut ModifierCache) -> ([f64; 3], f64) {
    let Some(mesh) = eval.evaluated(doc, id, &EvalCtx::still()) else {
        return ([0.0; 3], 0.0);
    };
    let b = mesh.bounds();
    if b.is_empty() {
        return ([0.0; 3], 0.0);
    }
    let w = doc.world_transform(id).matrix3;
    let scale = DVec3::new(w.x_axis.length(), w.y_axis.length(), w.z_axis.length());
    let size = (b.max - b.min).as_dvec3() * scale * 1000.0;
    let volume = kreate_mesh::measure::mass_properties(&mesh, |p| p).volume * w.determinant();
    (size.to_array(), volume.abs() * 1e6)
}

/// Whether two measured numbers are one part's, given how they were rounded
/// on the way: a turned copy measures the same but for the last digits.
fn same_size(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1e-3)
}

/// Builds an indented hierarchical Bill of Materials from the visible scene tree,
/// excluding cameras, lights, sketches, and empty helper nodes.
pub fn build_bom(doc: &Document) -> Vec<BomRow> {
    fn visit(
        doc: &Document,
        children: &[ObjectId],
        prefix: &str,
        depth: usize,
        eval: &mut ModifierCache,
        out: &mut Vec<BomRow>,
    ) {
        // Group sibling leaf parts that share the same mesh and material, and
        // are the same size: a linked copy scaled up is another part to make.
        let mut idx = 0u32;
        let mut emitted_mesh: Vec<(Uid, usize)> = Vec::new();
        for &id in children {
            if !has_bom_content(doc, id) {
                continue;
            }
            let Some(obj) = doc.object(id) else {
                continue;
            };
            let kids: Vec<ObjectId> = doc
                .objects()
                .filter(|(_, o)| o.parent == Some(id))
                .map(|(cid, _)| cid)
                .filter(|&cid| has_bom_content(doc, cid))
                .collect();
            let mat_name = doc
                .material_at(id, 0)
                .map(|m| m.name.clone())
                .unwrap_or_default();

            // What this object is itself: nothing, for an empty that groups.
            let (size_mm, volume_cm3) = if is_bom_part(doc, id) {
                measured(doc, id, eval)
            } else {
                ([0.0; 3], 0.0)
            };
            let mass_kg = volume_cm3 * 1e-6 * doc.density_of(id).max(0.0);

            if kids.is_empty() {
                let mesh_uid = obj.mesh().and_then(|m| doc.mesh_uid(m));
                let same = emitted_mesh.iter().find(|(uid, row)| {
                    let row = &out[*row];
                    Some(*uid) == mesh_uid
                        && row.material == mat_name
                        && same_size(row.volume_cm3, volume_cm3)
                        && (0..3).all(|k| same_size(row.size_mm[k], size_mm[k]))
                });
                if let Some(&(_, row_idx)) = same {
                    out[row_idx].quantity += 1;
                    continue;
                }
                idx += 1;
                let item_no = if prefix.is_empty() {
                    format!("{idx}")
                } else {
                    format!("{prefix}.{idx}")
                };
                let row_idx = out.len();
                out.push(BomRow {
                    item_no,
                    depth,
                    name: obj.name.clone(),
                    quantity: 1,
                    material: mat_name,
                    size_mm,
                    volume_cm3,
                    mass_kg,
                });
                if let Some(muid) = mesh_uid {
                    emitted_mesh.push((muid, row_idx));
                }
            } else {
                idx += 1;
                let item_no = if prefix.is_empty() {
                    format!("{idx}")
                } else {
                    format!("{prefix}.{idx}")
                };
                let sub_row_idx = out.len();
                out.push(BomRow {
                    item_no: item_no.clone(),
                    depth,
                    name: obj.name.clone(),
                    quantity: 1,
                    material: mat_name,
                    size_mm,
                    volume_cm3: 0.0,
                    mass_kg: 0.0,
                });
                visit(doc, &kids, &item_no, depth + 1, eval, out);
                // Roll up descendant volume and mass onto the sub-assembly
                // row, over its own: a plate with bolts mated to it weighs
                // what the plate does too.
                let mut sub_vol = volume_cm3;
                let mut sub_mass = mass_kg;
                for child_row in &out[sub_row_idx + 1..] {
                    if child_row.depth == depth + 1 {
                        sub_vol += child_row.volume_cm3 * child_row.quantity as f64;
                        sub_mass += child_row.mass_kg * child_row.quantity as f64;
                    }
                }
                out[sub_row_idx].volume_cm3 = sub_vol;
                out[sub_row_idx].mass_kg = sub_mass;
            }
        }
    }

    let roots: Vec<ObjectId> = doc
        .objects()
        .filter(|(_, o)| o.parent.is_none())
        .map(|(id, _)| id)
        .collect();
    let mut rows = Vec::new();
    visit(doc, &roots, "", 0, &mut ModifierCache::new(), &mut rows);
    rows
}

/// Formats an indented BOM as RFC-4180 CSV.
pub fn format_bom_csv(rows: &[BomRow]) -> String {
    let mut csv =
        String::from("Item,Name,Qty,Material,SizeX_mm,SizeY_mm,SizeZ_mm,Volume_cm3,Mass_kg\n");
    for r in rows {
        let name = r.name.replace('"', "\"\"");
        let mat = r.material.replace('"', "\"\"");
        use std::fmt::Write as _;
        let _ = writeln!(
            csv,
            "{},\"{}\",{},\"{}\",{:.2},{:.2},{:.2},{:.3},{:.4}",
            r.item_no,
            name,
            r.quantity,
            mat,
            r.size_mm[0],
            r.size_mm[1],
            r.size_mm[2],
            r.volume_cm3,
            r.mass_kg
        );
    }
    csv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_constraint_solver_aligns_plate_with_two_concentric_bolts_and_planar_mate() {
        let base_uid = Uid::from_raw(1);
        let plate_uid = Uid::from_raw(2);
        let mut init = HashMap::new();
        init.insert(
            base_uid,
            RigidPose {
                translation: DVec3::ZERO,
                rotation: DQuat::IDENTITY,
            },
        );
        // Start plate offset & tilted away from its mated position.
        init.insert(
            plate_uid,
            RigidPose {
                translation: DVec3::new(0.05, -0.04, 0.08),
                rotation: DQuat::from_euler(glam::EulerRot::XYZ, 0.25, -0.2, 0.4),
            },
        );

        let mates = vec![
            // Bottom of plate (z=0, normal -Z) flush against top of base (z=0.01, normal +Z)
            AssemblyMate {
                body_a: plate_uid,
                anchor_a: DVec3::ZERO,
                axis_a: -DVec3::Z,
                body_b: base_uid,
                anchor_b: DVec3::new(0.0, 0.0, 0.01),
                axis_b: DVec3::Z,
                kind: AssemblyMateKind::Planar {
                    offset: 0.0,
                    flip: true,
                },
            },
            // Bolt hole 1 at (0, 0) concentric
            AssemblyMate {
                body_a: plate_uid,
                anchor_a: DVec3::ZERO,
                axis_a: DVec3::Z,
                body_b: base_uid,
                anchor_b: DVec3::ZERO,
                axis_b: DVec3::Z,
                kind: AssemblyMateKind::Concentric { axial_offset: None },
            },
            // Bolt hole 2 at (0.05, 0) concentric (locks Z rotation too!)
            AssemblyMate {
                body_a: plate_uid,
                anchor_a: DVec3::new(0.05, 0.0, 0.0),
                axis_a: DVec3::Z,
                body_b: base_uid,
                anchor_b: DVec3::new(0.05, 0.0, 0.0),
                axis_b: DVec3::Z,
                kind: AssemblyMateKind::Concentric { axial_offset: None },
            },
        ];

        let report = solve_assembly(&init, &[base_uid], &mates, 60);
        assert!(
            report.converged,
            "solver should converge, residual={}",
            report.max_residual
        );
        let p = report.poses[&plate_uid];
        assert!(
            p.translation.distance(DVec3::new(0.0, 0.0, 0.01)) < 1e-5,
            "got {:?}",
            p.translation
        );
        assert!(p.transform_dir(DVec3::X).dot(DVec3::X) > 0.9999);
        assert!(p.transform_dir(DVec3::Z).dot(DVec3::Z) > 0.9999);
    }

    #[test]
    fn exploded_state_and_indented_bom_preserve_scene_transforms() {
        let mut doc = Document::new();
        let sub = doc.add_object(crate::Object::new("Gearbox", crate::ObjectData::Empty));
        let bolt_mesh = doc.add_mesh(kreate_mesh::primitives::cube(0.01));
        let mut b1 = crate::Object::new("M4_Bolt", crate::ObjectData::Mesh(bolt_mesh));
        b1.transform.translation = DVec3::new(0.02, 0.0, 0.0);
        let b1_id = doc.add_object(b1);
        let mut b2 = crate::Object::new("M4_Bolt", crate::ObjectData::Mesh(bolt_mesh));
        b2.transform.translation = DVec3::new(-0.02, 0.0, 0.0);
        let b2_id = doc.add_object(b2);
        doc.set_parent(b1_id, Some(sub)).unwrap();
        doc.set_parent(b2_id, Some(sub)).unwrap();

        let bom = build_bom(&doc);
        assert_eq!(bom.len(), 2);
        assert_eq!(bom[0].item_no, "1");
        assert_eq!(bom[0].name, "Gearbox");
        assert_eq!(bom[1].item_no, "1.1");
        assert_eq!(bom[1].quantity, 2);
        assert!(format_bom_csv(&bom).contains("1.1,\"M4_Bolt\",2"));

        let exploded = ExplodedState::auto_radial(&doc, 0.1);
        let w_b1 = exploded.world_transform(&doc, b1_id);
        assert!((w_b1.translation.x - 0.12).abs() < 1e-6);
        // Authored transform stays untouched.
        assert!((doc.object(b1_id).unwrap().transform.translation.x - 0.02).abs() < 1e-9);
    }

    #[test]
    fn bom_excludes_cameras_lights_sketches_and_rolls_up_mass() {
        let mut doc = Document::new();
        doc.design.density = 7850.0; // Steel kg/m^3
        let cam_id = doc.add_camera(crate::Camera::default());
        let _cam = doc.add_object(crate::Object::new(
            "Camera",
            crate::ObjectData::Camera(cam_id),
        ));
        let light_id = doc.add_light(crate::Light::default());
        let _light = doc.add_object(crate::Object::new(
            "Sun",
            crate::ObjectData::Light(light_id),
        ));
        let _empty = doc.add_object(crate::Object::new("Helper", crate::ObjectData::Empty));

        let sub = doc.add_object(crate::Object::new("Frame", crate::ObjectData::Empty));
        // 10 cm cube = 0.001 m^3 => 7.85 kg in steel.
        let m = doc.add_mesh(kreate_mesh::primitives::cube(0.1));
        let p1 = doc.add_object(crate::Object::new("Block", crate::ObjectData::Mesh(m)));
        let p2 = doc.add_object(crate::Object::new("Block", crate::ObjectData::Mesh(m)));
        doc.set_parent(p1, Some(sub)).unwrap();
        doc.set_parent(p2, Some(sub)).unwrap();

        let bom = build_bom(&doc);
        assert_eq!(
            bom.len(),
            2,
            "only Frame + Block should appear, got {bom:?}"
        );
        assert_eq!(bom[0].name, "Frame");
        assert_eq!(bom[1].name, "Block");
        assert_eq!(bom[1].quantity, 2);
        assert!(
            (bom[1].mass_kg - 7.85).abs() < 0.05,
            "got {}",
            bom[1].mass_kg
        );
        assert!(
            (bom[0].mass_kg - 15.70).abs() < 0.1,
            "sub-assembly should roll up qty*mass, got {}",
            bom[0].mass_kg
        );
        let csv = format_bom_csv(&bom);
        assert!(
            csv.starts_with("Item,Name,Qty,Material,SizeX_mm,SizeY_mm,SizeZ_mm,Volume_cm3,Mass_kg")
        );
    }

    #[test]
    fn a_bom_measures_what_is_shown_at_its_size_and_a_parent_weighs_itself_too() {
        let mut doc = Document::new();
        doc.design.density = 1000.0;
        let m = doc.add_mesh(kreate_mesh::primitives::cube(0.1));
        let plate = doc.add_object(crate::Object::new("Plate", crate::ObjectData::Mesh(m)));
        doc.object_mut(plate).unwrap().transform.scale = DVec3::new(2.0, 1.0, 1.0);
        // Two the same, one of them turned, and a linked copy half as big.
        for (name, scale, turn) in [("Pin", 1.0, 0.0), ("Pin", 1.0, 0.7), ("Stud", 0.5, 0.0)] {
            let id = doc.add_object(crate::Object::new(name, crate::ObjectData::Mesh(m)));
            let o = doc.object_mut(id).unwrap();
            o.transform.scale = DVec3::splat(scale);
            o.transform.rotation = DQuat::from_rotation_x(turn);
            doc.set_parent(id, Some(plate)).unwrap();
        }
        // A body made from features holds an empty mesh, as the operators
        // that start one leave it.
        let empty = doc.add_mesh(kreate_mesh::MeshData::empty());
        let hollow = doc.add_object(crate::Object::new("Body", crate::ObjectData::Mesh(empty)));
        doc.set_parent(hollow, Some(plate)).unwrap();
        let bom = build_bom(&doc);
        let names: Vec<(&str, u32)> = bom.iter().map(|r| (&*r.name, r.quantity)).collect();
        assert_eq!(names, [("Plate", 1), ("Pin", 2), ("Stud", 1), ("Body", 1)]);
        assert!((bom[0].size_mm[0] - 200.0).abs() < 1e-3, "{:?}", bom[0]);
        assert!((bom[2].size_mm[0] - 50.0).abs() < 1e-3, "{:?}", bom[2]);
        // 2 kg of plate, two pins of one, and an eighth.
        assert!((bom[0].mass_kg - 4.125).abs() < 1e-3, "{:?}", bom[0]);
        assert_eq!(bom[3].size_mm, [0.0; 3], "nothing, not minus infinity");
    }

    #[test]
    fn a_bom_measures_the_body_a_sketch_makes() {
        let mut doc = Document::new();
        doc.design.density = 1000.0;
        let corners = [(0.0, 0.0), (0.1, 0.0), (0.1, 0.1), (0.0, 0.1)]
            .map(|(x, y)| kreate_math::Vec3::new(x, y, 0.0));
        let square = kreate_mesh::MeshData::from_faces(corners.to_vec(), &[]);
        let sketch = doc.add_mesh_object("Sketch", square);
        doc.object_mut(sketch).unwrap().sketch_lines = vec![[0, 1], [1, 2], [2, 3], [3, 0]];
        let held = doc.add_mesh(kreate_mesh::MeshData::empty());
        let body = doc.add_object(crate::Object::new("Body", crate::ObjectData::Mesh(held)));
        doc.object_mut(body).unwrap().features = vec![crate::feature::Feature {
            sketch: doc.object_uid(sketch).unwrap(),
            shape: crate::feature::Shape::Extrude {
                distance: 0.2,
                symmetric: false,
                more: Default::default(),
            },
            seeds: vec![[0.05, 0.05]],
            operation: crate::feature::Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        }];
        let bom = build_bom(&doc);
        assert_eq!(bom.len(), 1, "{bom:?}");
        assert!((bom[0].mass_kg - 2.0).abs() < 1e-3, "{:?}", bom[0]);
        assert!((bom[0].size_mm[2] - 200.0).abs() < 1e-3, "{:?}", bom[0]);
    }

    /// A face-to-face mate of `a`'s bottom onto `b`'s top, cubes of side one
    /// before they are scaled, and one that keeps their middles in line.
    fn stacked(a: Uid, b: Uid) -> [AssemblyMate; 2] {
        let mate = |anchor: f64, axis_a, kind| AssemblyMate {
            body_a: a,
            anchor_a: DVec3::new(0.0, 0.0, -anchor),
            axis_a,
            body_b: b,
            anchor_b: DVec3::new(0.0, 0.0, anchor),
            axis_b: DVec3::Z,
            kind,
        };
        let planar = AssemblyMateKind::Planar {
            offset: 0.0,
            flip: true,
        };
        let inline = AssemblyMateKind::Concentric { axial_offset: None };
        [mate(0.5, -DVec3::Z, planar), mate(0.0, DVec3::Z, inline)]
    }

    #[test]
    fn scaled_parts_are_mated_at_the_size_they_are() {
        let mut doc = Document::new();
        let base = doc.add_mesh_object("Base", kreate_mesh::primitives::cube(1.0));
        let part = doc.add_mesh_object("Part", kreate_mesh::primitives::cube(1.0));
        doc.object_mut(base).unwrap().transform.scale = DVec3::new(1.0, 1.0, 3.0);
        let o = doc.object_mut(part).unwrap();
        o.transform.scale = DVec3::splat(2.0);
        o.transform.translation = DVec3::new(0.3, -0.2, 4.0);
        let (b, p) = (doc.object_uid(base).unwrap(), doc.object_uid(part).unwrap());
        doc.design.grounded = vec![b];
        doc.design.assembly_mates = stacked(p, b).to_vec();
        let report = solve_document_assembly(&mut doc);
        assert!(report.converged, "residual={}", report.max_residual);
        // Half the base's three and half the part's two.
        let t = doc.object(part).unwrap().transform;
        assert!(
            t.translation.distance(DVec3::new(0.0, 0.0, 2.5)) < 1e-4,
            "{t:?}"
        );
        assert!(t.scale.distance(DVec3::splat(2.0)) < 1e-6, "{t:?}");
    }

    #[test]
    fn a_tower_of_parts_hung_from_each_other_lands_where_it_was_solved() {
        // Each part hung from the one below, as mating them leaves it, and
        // several of them so that no order but the right one works out.
        let mut doc = Document::new();
        let ids: Vec<ObjectId> = (0..6)
            .map(|i| {
                let id = doc.add_mesh_object("Part", kreate_mesh::primitives::cube(1.0));
                let at = DVec3::new(0.1 * i as f64, 0.0, 1.3 * i as f64);
                doc.object_mut(id).unwrap().transform.translation = at;
                id
            })
            .collect();
        let uids: Vec<Uid> = ids.iter().map(|i| doc.object_uid(*i).unwrap()).collect();
        doc.design.grounded = vec![uids[0]];
        for i in 1..6 {
            doc.set_parent(ids[i], Some(ids[i - 1])).unwrap();
            doc.design
                .assembly_mates
                .extend(stacked(uids[i], uids[i - 1]));
        }
        let report = solve_document_assembly(&mut doc);
        assert!(report.converged, "residual={}", report.max_residual);
        for (i, id) in ids.iter().enumerate() {
            let at = doc.world_transform(*id).translation;
            assert!(
                at.distance(DVec3::new(0.0, 0.0, i as f64)) < 1e-3,
                "part {i} is at {at:?}"
            );
        }
    }

    #[test]
    fn solve_document_assembly_writes_converged_poses_back() {
        let mut doc = Document::new();
        let m = doc.add_mesh(kreate_mesh::primitives::cube(0.02));
        let base_id = doc.add_object(crate::Object::new("Base", crate::ObjectData::Mesh(m)));
        let mut plate = crate::Object::new("Plate", crate::ObjectData::Mesh(m));
        plate.transform.translation = DVec3::new(0.05, -0.02, 0.09);
        let plate_id = doc.add_object(plate);

        let base_uid = doc.object_uid(base_id).unwrap();
        let plate_uid = doc.object_uid(plate_id).unwrap();
        doc.design.grounded.push(base_uid);
        doc.design.assembly_mates.push(AssemblyMate {
            body_a: plate_uid,
            anchor_a: DVec3::ZERO,
            axis_a: -DVec3::Z,
            body_b: base_uid,
            anchor_b: DVec3::new(0.0, 0.0, 0.02),
            axis_b: DVec3::Z,
            kind: AssemblyMateKind::Planar {
                offset: 0.0,
                flip: true,
            },
        });
        doc.design.assembly_mates.push(AssemblyMate {
            body_a: plate_uid,
            anchor_a: DVec3::ZERO,
            axis_a: DVec3::Z,
            body_b: base_uid,
            anchor_b: DVec3::ZERO,
            axis_b: DVec3::Z,
            kind: AssemblyMateKind::Concentric { axial_offset: None },
        });

        let report = solve_document_assembly(&mut doc);
        assert!(report.converged, "residual={}", report.max_residual);
        let plate_t = doc.world_transform(plate_id).translation;
        assert!(
            plate_t.distance(DVec3::new(0.0, 0.0, 0.02)) < 1e-4,
            "plate should land at (0, 0, 0.02), got {plate_t:?}"
        );
        // Base stays grounded at origin.
        assert!(doc.world_transform(base_id).translation.length() < 1e-9);
    }
}
