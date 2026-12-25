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

/// Where a face has gone.
#[derive(Clone, Copy, Debug)]
pub struct Under {
    /// What of its plane is under the point asked for.
    pub at: DVec3,
    pub normal: DVec3,
    pub area: f64,
}

/// The face of `mesh` that is under `at`, along the way it was `facing`: the
/// one that `at` lies on, or where that face has gone.
///
/// `any_part` is for a mesh that nothing says the making of. There the plane
/// is held to as long as any of the mesh lies in it: what is under `at` itself
/// may have been covered or cut away.
pub fn face_under(mesh: &MeshData, at: DVec3, facing: DVec3, any_part: bool) -> Option<Under> {
    /// Turned further from it than this, it is another face: 60°.
    const ANOTHER: f64 = 0.5;
    /// What a way along the face counts, against one off it: a face goes up
    /// and down with what it is made by, and seldom to the side.
    const ALONG: f64 = 3.0;
    const OFF: f64 = 0.35;
    const TURNED: f64 = 2.0;
    let size = extent(mesh);
    let point = |v: u32| mesh.positions()[v as usize].as_dvec3();
    let mut best: Option<(f64, Under)> = None;
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        if ring.len() < 3 {
            continue;
        }
        let first = point(ring[0]);
        let pairs = ring[1..].windows(2);
        let square = pairs.map(|p| (point(p[0]) - first).cross(point(p[1]) - first));
        let square: DVec3 = square.sum();
        let normal = square.normalize_or_zero();
        let straight = normal.dot(facing);
        if straight < ANOTHER {
            continue;
        }
        // Where the way through `at` meets its plane.
        let off = (first - at).dot(normal) / straight;
        let found = Under {
            at: at + facing * off,
            normal,
            area: square.length() * 0.5,
        };
        if any_part && still(size, at, facing, &found) {
            return Some(found);
        }
        let least = off.abs() * OFF + (1.0 - straight) * size * TURNED;
        if best.is_some_and(|(b, _)| b <= least) {
            continue;
        }
        let along = beside(found.at, normal, ring.iter().map(|v| point(*v)));
        let score = least + along * ALONG;
        if best.is_none_or(|(b, _)| score < b) {
            best = Some((score, found));
        }
    }
    best.map(|(_, found)| found)
}

/// From one corner of the box round a mesh to the other.
fn extent(mesh: &MeshData) -> f64 {
    let bounds = mesh.bounds();
    match bounds.is_empty() {
        true => 0.0,
        false => (bounds.max - bounds.min).as_dvec3().length(),
    }
}

/// Whether a face found is where it was, to what single precision holds of a
/// thing of this `size`.
fn still(size: f64, at: DVec3, facing: DVec3, found: &Under) -> bool {
    at.distance(found.at) <= size * 1e-6 && facing.dot(found.normal) > 1.0 - 1e-9
}

/// How far a point of a polygon's plane lies beside the polygon: nought in it.
fn beside(p: DVec3, normal: DVec3, ring: impl Iterator<Item = DVec3> + Clone) -> f64 {
    // Seen along the axis that it faces most.
    let (u, v) = match normal.abs().max_position() {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    let sides = ring.clone().zip(ring.cycle().skip(1));
    let mut inside = false;
    let mut nearest = f64::INFINITY;
    for (a, b) in sides {
        if (a[v] > p[v]) != (b[v] > p[v]) {
            let crossed = a[u] + (p[v] - a[v]) / (b[v] - a[v]) * (b[u] - a[u]);
            inside ^= p[u] < crossed;
        }
        let side = b - a;
        let way = (p - a).dot(side) / side.length_squared().max(f64::MIN_POSITIVE);
        nearest = nearest.min(p.distance(a + side * way.clamp(0.0, 1.0)));
    }
    match inside {
        true => 0.0,
        false => nearest,
    }
}

/// A drawing on a face, in the space of what it hangs from: the point of the
/// face's plane under its origin, the way the plane faces, and how far off the
/// plane it stands itself.
fn on_its_face(doc: &crate::Document, id: crate::ObjectId) -> Option<(DVec3, DVec3, f64)> {
    let o = doc.object(id)?;
    let face = o.host_face?;
    let to_host = doc.world_transform(o.parent?).inverse();
    let origin = to_host.transform_point3(doc.world_transform(id).translation);
    let facing = DVec3::from_array(face.normal).normalize_or_zero();
    if facing == DVec3::ZERO || !origin.is_finite() {
        return None;
    }
    let off = (origin - DVec3::from_array(face.center)).dot(facing);
    Some((origin - facing * off, facing, off))
}

/// What [`seat`] goes by: a drawing it has put in its place, asked for again
/// with the same mesh, is there still.
pub fn seat_of(doc: &crate::Document, id: crate::ObjectId) -> Option<[f64; 6]> {
    let (at, facing, _) = on_its_face(doc, id)?;
    Some([at.x, at.y, at.z, facing.x, facing.y, facing.z])
}

/// Puts a drawing that was made on a face of its parent, [`crate::Object`]'s
/// `host_face`, back on that face, where `mesh` has it now. Whether it moved.
///
/// It goes off the face's old plane or with its turn, and never along it: what
/// was drawn stays over the same spot of the part. See [`face_under`] for
/// `any_part`.
pub fn seat(
    doc: &mut crate::Document,
    id: crate::ObjectId,
    mesh: &MeshData,
    any_part: bool,
) -> bool {
    let Some((at, facing, off)) = on_its_face(doc, id) else {
        return false;
    };
    let size = extent(mesh);
    let found = face_under(mesh, at, facing, any_part);
    let Some(found) = found.filter(|f| !still(size, at, facing, f)) else {
        return false;
    };
    let host = doc.object(id).and_then(|o| o.parent);
    let host = host.map(|h| doc.world_transform(h)).unwrap_or_default();
    // A way in the host's space, as a plane's normal is one in the world.
    let upright = host.matrix3.inverse().transpose();
    let old = (upright * facing).normalize_or_zero();
    let new = (upright * found.normal).normalize_or_zero();
    let turned = old.dot(new) < 1.0 - 1e-9;
    let (_, mut rotation, _) = doc.world_transform(id).to_scale_rotation_translation();
    if turned {
        rotation = kreate_math::DQuat::from_rotation_arc(old, new) * rotation;
    }
    let place = host.transform_point3(found.at + found.normal * off);
    let above = doc.above(id);
    let (_, frame, _) = above.to_scale_rotation_translation();
    let Some(drawing) = doc.object_mut(id) else {
        return false;
    };
    drawing.transform.translation = above.inverse().transform_point3(place);
    if turned {
        drawing.transform.rotation = (frame.inverse() * rotation).normalize();
        drawing.keep_angles();
    }
    if let Some(face) = &mut drawing.host_face {
        face.center = found.at.to_array();
        face.normal = if turned { found.normal } else { facing }.to_array();
        face.area = found.area;
    }
    true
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
        assert!(seat(&mut doc, sketch_id, &mesh_25, false));
        assert!(!seat(&mut doc, sketch_id, &mesh_25, false), "there");
        let z = doc.world_transform(sketch_id).translation.z;
        assert!(
            (z - 0.025).abs() < 1e-5,
            "top-face sketch did not follow extrude height to 0.025: got {z}"
        );
    }

    /// A block 4 wide, 2 deep and `high`, its top going up by `rise` from one
    /// end of X to the other.
    fn block(high: f32, rise: f32) -> MeshData {
        let mut mesh = kreate_mesh::primitives::cube(1.0);
        for p in mesh.positions_mut() {
            let up = if p.z > 0.0 {
                high + rise * (p.x + 0.5)
            } else {
                0.0
            };
            *p = kreate_math::Vec3::new(p.x * 4.0, p.y * 2.0, up);
        }
        mesh
    }

    #[test]
    fn a_point_beside_a_polygon_is_told_how_far() {
        let ring = [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [0.0, 3.0],
        ];
        let ring = ring.map(|[x, y]| DVec3::new(x, y, 5.0));
        for (x, y, far) in [
            (0.5, 2.0, 0.0),
            (1.5, 0.5, 0.0),
            (1.5, 2.0, 0.5),
            (3.0, 0.5, 1.0),
            (-3.0, -4.0, 5.0),
        ] {
            let p = DVec3::new(x, y, 5.0);
            let told = beside(p, DVec3::Z, ring.iter().copied());
            assert!((told - far).abs() < 1e-12, "{p}: {told}");
        }
    }

    /// Over the same spot of the part, on a host that is moved, turned and
    /// sized, and as far off the face as it stood.
    #[test]
    fn a_drawing_goes_with_its_face_up_and_round() {
        let mut doc = crate::Document::new();
        let host = doc.add_mesh_object("Block", block(1.0, 0.0));
        let place = &mut doc.object_mut(host).unwrap().transform;
        place.translation = DVec3::new(3.0, -2.0, 7.0);
        place.rotation = kreate_math::DQuat::from_rotation_z(0.6);
        place.scale = DVec3::splat(2.0);
        let turned = place.rotation;
        let world = doc.world_transform(host);
        let mut drawing = crate::Object::new("Drawing", crate::ObjectData::Empty);
        // A tenth off the face, at x = 1 of it.
        drawing.transform.translation = world.transform_point3(DVec3::new(1.0, 0.5, 1.1));
        drawing.transform.rotation = turned;
        drawing.host_face = Some(FaceRef {
            feature_order: 0,
            normal: [0.0, 0.0, 1.0],
            center: [-1.0, 0.0, 1.0],
            area: 0.0,
            surface_kind: 0,
        });
        let id = doc.add_object(drawing);
        doc.set_parent(id, Some(host)).unwrap();
        let there = |doc: &crate::Document| {
            let own = doc.world_transform(host).inverse() * doc.world_transform(id);
            let way = own.transform_vector3(DVec3::Z).normalize();
            (own.translation, way)
        };
        assert!(!seat(&mut doc, id, &block(1.0, 0.0), false), "it is there");
        assert!(seat(&mut doc, id, &block(3.0, 0.0), false));
        let (at, way) = there(&doc);
        assert!(at.distance(DVec3::new(1.0, 0.5, 3.1)) < 1e-6, "{at}");
        assert!(way.distance(DVec3::Z) < 1e-9, "{way}");
        // Tilted: three quarters of the way up the slope.
        assert!(seat(&mut doc, id, &block(3.0, 1.0), false));
        let (at, way) = there(&doc);
        let up = DVec3::new(-0.25, 0.0, 1.0).normalize();
        assert!(way.distance(up) < 1e-6, "{way}");
        let on = DVec3::new(1.0, 0.5, 3.75) + up * 0.1;
        assert!(at.distance(on) < 1e-6, "{at} {on}");
        // And back.
        assert!(seat(&mut doc, id, &block(1.0, 0.0), false));
        assert!(!seat(&mut doc, id, &block(1.0, 0.0), false));
        let (_, way) = there(&doc);
        assert!(way.distance(DVec3::Z) < 1e-6, "{way}");
    }

    /// What is under a drawing on a mesh of no making is held to while any of
    /// the plane is left; a body's own steps say which face it was.
    #[test]
    fn a_covered_face_is_still_there() {
        // The middle of a plate at 1, covered up to 2, and what is left of
        // the plate beside it.
        let corner = |x: f32, y: f32, z: f32| kreate_math::Vec3::new(x, y, z);
        let points = vec![
            corner(-0.5, -0.5, 2.0),
            corner(0.5, -0.5, 2.0),
            corner(0.5, 0.5, 2.0),
            corner(-0.5, 0.5, 2.0),
            corner(-2.0, -1.0, 1.0),
            corner(-0.5, -1.0, 1.0),
            corner(-0.5, 1.0, 1.0),
            corner(-2.0, 1.0, 1.0),
        ];
        let mesh = MeshData::from_faces(points, &[vec![0, 1, 2, 3], vec![4, 5, 6, 7]]);
        let at = DVec3::new(0.0, 0.0, 1.0);
        let held = face_under(&mesh, at, DVec3::Z, true).unwrap();
        assert!(held.at.distance(at) < 1e-9, "{held:?}");
        let raised = face_under(&mesh, at, DVec3::Z, false).unwrap();
        assert!((raised.at.z - 2.0).abs() < 1e-6, "{raised:?}");
        assert!(face_under(&mesh, at, DVec3::NEG_Z, true).is_none());
        assert!(face_under(&MeshData::empty(), at, DVec3::Z, false).is_none());
    }
}
