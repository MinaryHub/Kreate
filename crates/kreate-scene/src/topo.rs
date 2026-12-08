//! Persistent topological naming (`FaceRef`, `EdgeRef`) for parametric CAD.
//!
//! Instead of binding fillets, chamfers, shells, or face-sketches to brittle
//! integer face/edge indices that shift whenever an upstream feature changes
//! topology, callers record a [`FaceRef`] or [`EdgeRef`] capturing the
//! entity's birth feature order and geometric invariants (normal/tangent,
//! surface/curve kind, centroid/midpoint, and area/length). On rebuild,
//! [`FaceRef::resolve`] and [`EdgeRef::resolve`] match against either OCCT
//! B-rep signatures or tessellated `MeshData` signatures.

use kreate_math::DVec3;
use kreate_mesh::MeshData;
use kreate_occt::{EdgeSignature, FaceSignature};

/// Persistent reference to a B-rep or mesh face across parametric rebuilds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceRef {
    /// Timeline order of the feature that birthed this face (0 if unknown).
    pub feature_order: u64,
    /// Outward unit normal in body space.
    pub normal: [f64; 3],
    /// Centroid in body space.
    pub center: [f64; 3],
    /// Reference surface area in square metres.
    pub area: f64,
    /// Surface classification (`0` = plane, `1` = cylinder, `2` = cone, `3` = sphere, `4` = torus, `255` = mesh).
    pub surface_kind: u8,
}

/// Persistent reference to a B-rep or mesh edge across parametric rebuilds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeRef {
    /// Timeline order of the feature that birthed this edge (0 if unknown).
    pub feature_order: u64,
    pub start: [f64; 3],
    pub mid: [f64; 3],
    pub end: [f64; 3],
    pub length: f64,
    /// Curve classification (`0` = line, `1` = circle/arc, `2` = ellipse, ..., `255` = mesh).
    pub curve_kind: u8,
}

impl FaceRef {
    pub fn from_signature(feature_order: u64, sig: FaceSignature) -> Self {
        Self {
            feature_order,
            normal: sig.normal,
            center: sig.center,
            area: sig.area,
            surface_kind: sig.surface_kind,
        }
    }

    /// Resolves this persistent reference against a freshly rebuilt set of
    /// face signatures, returning the best matching face.
    ///
    /// Prioritizes matching surface kind and outward normal alignment so a face
    /// shifted along its own normal (e.g. changing an extrude depth) resolves
    /// reliably even when other faces are added or reordered.
    pub fn resolve(&self, candidates: &[FaceSignature]) -> Option<FaceSignature> {
        if candidates.is_empty() {
            return None;
        }
        let want_n = DVec3::from_array(self.normal).normalize_or_zero();
        let want_c = DVec3::from_array(self.center);
        let scale = self.area.abs().sqrt().max(1e-3);

        let mut best: Option<(f64, FaceSignature)> = None;
        for &cand in candidates {
            let n = DVec3::from_array(cand.normal).normalize_or_zero();
            let c = DVec3::from_array(cand.center);
            let normal_err = (1.0 - want_n.dot(n)).clamp(0.0, 2.0);
            // Penalize perpendicular drift far more than drift along the face
            // normal (changing extrude depth translates a top face along `want_n`).
            let dc = c - want_c;
            let axial = dc.dot(want_n).abs();
            let lateral = (dc - want_n * dc.dot(want_n)).length();
            let dist_err = (lateral * 3.0 + axial * 0.35) / scale;
            let area_ratio = if self.area > 1e-12 && cand.area > 1e-12 {
                (self.area / cand.area).ln().abs()
            } else {
                0.0
            };
            let kind_penalty = if self.surface_kind == 255
                || cand.surface_kind == 255
                || self.surface_kind == cand.surface_kind
            {
                0.0
            } else {
                5.0
            };
            let score = kind_penalty + normal_err * 8.0 + dist_err + area_ratio * 0.5;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, cand));
            }
        }
        best.map(|(_, sig)| sig)
    }
}

impl EdgeRef {
    pub fn from_signature(feature_order: u64, sig: EdgeSignature) -> Self {
        Self {
            feature_order,
            start: sig.start,
            mid: sig.mid,
            end: sig.end,
            length: sig.length,
            curve_kind: sig.curve_kind,
        }
    }

    /// Resolves this persistent edge reference against rebuilt edge signatures.
    pub fn resolve(&self, candidates: &[EdgeSignature]) -> Option<EdgeSignature> {
        if candidates.is_empty() {
            return None;
        }
        let want_a = DVec3::from_array(self.start);
        let want_m = DVec3::from_array(self.mid);
        let want_b = DVec3::from_array(self.end);
        let want_dir = (want_b - want_a).normalize_or_zero();
        let scale = self.length.max(1e-3);

        let mut best: Option<(f64, EdgeSignature)> = None;
        for &cand in candidates {
            let a = DVec3::from_array(cand.start);
            let m = DVec3::from_array(cand.mid);
            let b = DVec3::from_array(cand.end);
            let dir = (b - a).normalize_or_zero();
            let dir_err = if want_dir != DVec3::ZERO && dir != DVec3::ZERO {
                1.0 - want_dir.dot(dir).abs()
            } else {
                0.0
            };
            let mid_err = m.distance(want_m) / scale;
            let len_err = if self.length > 1e-12 && cand.length > 1e-12 {
                (self.length / cand.length).ln().abs()
            } else {
                0.0
            };
            let kind_penalty = if self.curve_kind == 255
                || cand.curve_kind == 255
                || self.curve_kind == cand.curve_kind
            {
                0.0
            } else {
                4.0
            };
            let score = kind_penalty + dir_err * 6.0 + mid_err * 2.0 + len_err * 0.75;
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, cand));
            }
        }
        best.map(|(_, sig)| sig)
    }
}

/// Extracts face signatures directly from a tessellated `MeshData` when the
/// OCCT B-rep kernel is not active.
pub fn face_signatures_from_mesh(mesh: &MeshData) -> Vec<FaceSignature> {
    let pos = mesh.positions();
    let mut out = Vec::with_capacity(mesh.num_faces() as usize);
    for f in 0..mesh.num_faces() {
        let verts = mesh.face_verts(f);
        if verts.len() < 3 {
            continue;
        }
        let mut center = DVec3::ZERO;
        for &v in verts {
            center += pos[v as usize].as_dvec3();
        }
        center /= verts.len() as f64;
        let p0 = pos[verts[0] as usize].as_dvec3();
        let mut area_vec = DVec3::ZERO;
        for i in 1..verts.len() - 1 {
            let a = pos[verts[i] as usize].as_dvec3() - p0;
            let b = pos[verts[i + 1] as usize].as_dvec3() - p0;
            area_vec += a.cross(b);
        }
        let area = 0.5 * area_vec.length();
        let normal = area_vec.normalize_or_zero();
        out.push(FaceSignature {
            index: f,
            center: center.to_array(),
            normal: normal.to_array(),
            area,
            surface_kind: 255,
        });
    }
    out
}

/// Extracts edge signatures directly from a tessellated `MeshData`.
pub fn edge_signatures_from_mesh(mesh: &MeshData) -> Vec<EdgeSignature> {
    let pos = mesh.positions();
    mesh.edges()
        .iter()
        .enumerate()
        .map(|(i, &[a, b])| {
            let pa = pos[a as usize].as_dvec3();
            let pb = pos[b as usize].as_dvec3();
            let mid = (pa + pb) * 0.5;
            EdgeSignature {
                index: i as u32,
                start: pa.to_array(),
                mid: mid.to_array(),
                end: pb.to_array(),
                length: pa.distance(pb),
                curve_kind: 255,
            }
        })
        .collect()
}

/// Resolves persistent [`EdgeRef`]s against rebuilt edge signatures, returning
/// up-to-date 3D edge midpoints (or falling back to legacy `fallback` points
/// when `refs` is empty).
pub fn resolve_edge_points(
    refs: &[EdgeRef],
    fallback: &[[f64; 3]],
    sigs: &[EdgeSignature],
) -> Vec<[f64; 3]> {
    if refs.is_empty() || sigs.is_empty() {
        return fallback.to_vec();
    }
    let mut pts = Vec::with_capacity(refs.len());
    for r in refs {
        if let Some(resolved) = r.resolve(sigs) {
            pts.push(resolved.mid);
        }
    }
    if pts.is_empty() {
        fallback.to_vec()
    } else {
        pts
    }
}

/// Resolves persistent [`FaceRef`]s to their current 3D centroids (for OCCT
/// `Shape::shell` open-face selection on arbitrary/angled/multi-face shells).
pub fn resolve_face_centers(refs: &[FaceRef], sigs: &[FaceSignature]) -> Vec<[f64; 3]> {
    if refs.is_empty() || sigs.is_empty() {
        return Vec::new();
    }
    refs.iter()
        .filter_map(|r| r.resolve(sigs).map(|s| s.center))
        .collect()
}

/// Resolves persistent [`FaceRef`]s to mesh face indices (for mesh-kernel
/// `Shell` open-face selection on arbitrary/angled/multi-face shells).
pub fn resolve_face_indices(refs: &[FaceRef], sigs: &[FaceSignature]) -> Vec<u32> {
    if refs.is_empty() || sigs.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(refs.len());
    for r in refs {
        if let Some(s) = r.resolve(sigs) {
            if !out.contains(&s.index) {
                out.push(s.index);
            }
        }
    }
    out
}

/// Updates any child sketch/datum attached to a face of `host` via
/// [`crate::Object::host_face`] after `host`'s evaluated mesh changes (e.g. an
/// upstream extrude depth or face tilt edit). Tracks both translation and
/// normal-tilt rotation. Returns how many attachments moved.
pub fn sync_face_attached_sketches(
    doc: &mut crate::Document,
    host: crate::ObjectId,
    host_mesh: &MeshData,
) -> usize {
    let attached: Vec<(crate::ObjectId, FaceRef)> = doc
        .objects()
        .filter_map(|(id, o)| (o.parent == Some(host)).then_some((id, o.host_face?)))
        .collect();
    if attached.is_empty() {
        return 0;
    }
    let sigs = face_signatures_from_mesh(host_mesh);
    if sigs.is_empty() {
        return 0;
    }
    let host_world = doc.world_transform(host);
    let mut moved = 0usize;
    for (child_id, face_ref) in attached {
        let Some(resolved) = face_ref.resolve(&sigs) else {
            continue;
        };
        let old_n = DVec3::from_array(face_ref.normal).normalize_or_zero();
        let new_n = DVec3::from_array(resolved.normal).normalize_or_zero();
        let old_c = DVec3::from_array(face_ref.center);
        let new_c = DVec3::from_array(resolved.center);

        let tilted = old_n != DVec3::ZERO
            && new_n != DVec3::ZERO
            && old_n.dot(new_n).clamp(-1.0, 1.0) < 1.0 - 1e-10;
        let rot_local = if tilted {
            kreate_math::DQuat::from_rotation_arc(old_n, new_n)
        } else {
            kreate_math::DQuat::IDENTITY
        };
        // When planar-only (no tilt), shift strictly along the face normal so
        // sketch X/Y coordinates stay intact; when the host face tilts, follow
        // the full centroid displacement too.
        let delta_local = if tilted {
            new_c - old_c
        } else {
            new_n * (new_c - old_c).dot(new_n)
        };
        if !tilted && delta_local.length_squared() < 1e-18 {
            continue;
        }
        let Some(child) = doc.object_mut(child_id) else {
            continue;
        };
        // Convert host-local delta/rotation into child's transform space (accounting for parent_inverse).
        let world_delta = host_world.transform_vector3(delta_local);
        let child_parent_mat = host_world * child.parent_inverse;
        let child_parent_inv = child_parent_mat.inverse();
        let local_delta = child_parent_inv.transform_vector3(world_delta);
        child.transform.translation += local_delta;
        if tilted {
            let (_, host_q, _) = host_world.to_scale_rotation_translation();
            let (_, cp_q, _) = child_parent_mat.to_scale_rotation_translation();
            let world_rot = host_q * rot_local * host_q.inverse();
            let local_rot = (cp_q.inverse() * world_rot * cp_q).normalize();
            child.transform.rotation = (local_rot * child.transform.rotation).normalize();
        }
        if let Some(hf) = &mut child.host_face {
            hf.center = resolved.center;
            hf.normal = resolved.normal;
            hf.area = resolved.area;
        }
        moved += 1;
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_ref_tracks_top_face_after_extrude_height_and_topology_change() {
        let box_before = kreate_mesh::primitives::cube(2.0);
        let sigs_before = face_signatures_from_mesh(&box_before);
        let top = sigs_before
            .iter()
            .copied()
            .find(|s| s.normal[2] > 0.9)
            .expect("top face");
        let face_ref = FaceRef::from_signature(1, top);

        // Simulate rebuilding the part with doubled Z height and shifted face ordering.
        let mut taller = kreate_mesh::primitives::cube(2.0);
        for p in taller.positions_mut() {
            if p.z > 0.0 {
                p.z += 3.0;
            }
        }
        let mut sigs_after = face_signatures_from_mesh(&taller);
        sigs_after.reverse();
        let resolved = face_ref.resolve(&sigs_after).expect("resolved");
        assert!(resolved.normal[2] > 0.99);
        assert!((resolved.center[2] - 4.0).abs() < 1e-5);
    }

    #[test]
    fn edge_ref_tracks_target_edge_when_edge_order_reverses() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let sigs = edge_signatures_from_mesh(&cube);
        let picked = sigs[3];
        let eref = EdgeRef::from_signature(1, picked);
        let mut shuffled = sigs.clone();
        shuffled.reverse();
        let resolved = eref.resolve(&shuffled).expect("resolved");
        assert_eq!(resolved.index, picked.index);
    }

    #[test]
    fn face_attached_sketch_follows_extrude_height_change() {
        let mut doc = crate::Document::new();
        // Host block extruded 10 mm high: z in [0, 0.01].
        let mut mesh_10 = kreate_mesh::primitives::cube(1.0);
        for p in mesh_10.positions_mut() {
            p.x *= 0.04;
            p.y *= 0.02;
            p.z = (p.z + 0.5) * 0.01;
        }
        let host = doc.add_mesh_object("Plate", mesh_10);

        // Sketch attached to the top face (+Z at z = 0.01).
        let mut sketch = crate::Object::new("TopSketch", crate::ObjectData::Empty);
        sketch.transform.translation = DVec3::new(0.0, 0.0, 0.01);
        sketch.host_face = Some(FaceRef {
            feature_order: 1,
            normal: [0.0, 0.0, 1.0],
            center: [0.0, 0.0, 0.01],
            area: 0.04 * 0.02,
            surface_kind: 0,
        });
        let sketch_id = doc.add_object(sketch);
        doc.set_parent(sketch_id, Some(host)).unwrap();

        // Extrude height changes from 10 mm to 25 mm.
        let mut mesh_25 = kreate_mesh::primitives::cube(1.0);
        for p in mesh_25.positions_mut() {
            p.x *= 0.04;
            p.y *= 0.02;
            p.z = (p.z + 0.5) * 0.025;
        }
        let moved = sync_face_attached_sketches(&mut doc, host, &mesh_25);
        assert_eq!(moved, 1);
        let z = doc.world_transform(sketch_id).translation.z;
        assert!(
            (z - 0.025).abs() < 1e-5,
            "top-face sketch did not follow extrude height to 0.025: got {z}"
        );
    }
}
