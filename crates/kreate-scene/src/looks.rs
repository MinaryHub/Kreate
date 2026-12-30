//! Faces of a body that look otherwise than the rest of it.
//!
//! A body's mesh is made again with every change to its features, and a number
//! a face had is another face's then. So what is kept of a painted face is
//! where it was, which way it looked and how big it was
//! ([`FaceSlot`]), and here it is found on the body as it is now and given its
//! slot. A face that is gone — its boss taken away — is not looked for on
//! something else.

use kreate_math::{DVec3, Vec3};
use kreate_mesh::attribute::{names, AttrType, Domain};
use kreate_mesh::patches::Patches;
use kreate_mesh::MeshData;

pub use crate::document::{FaceSlot, Looks};

/// How many times as big or as small as it was a face may be that has moved,
/// and be that face still.
const ANOTHER_SIZE: f64 = 3.0;

impl FaceSlot {
    /// The face of `mesh` that its polygon `face` is of, to be kept in `slot`.
    pub fn of(mesh: &MeshData, patches: &Patches, face: u32, slot: u32) -> Self {
        let whole = patches.at(mesh, face);
        Self {
            at: middle(mesh, face).to_array(),
            normal: patches.normal(face).as_dvec3().to_array(),
            area: patches.area(&whole),
            slot,
        }
    }

    /// Its polygons on `mesh`, the body as it is now; none where it is gone.
    pub fn find(&self, mesh: &MeshData, patches: &Patches) -> Vec<u32> {
        let (at, facing) = (DVec3::from(self.at), DVec3::from(self.normal));
        let Some(under) = crate::topo::face_under(mesh, at, facing, false) else {
            return Vec::new();
        };
        let whole = patches.at(mesh, under.face);
        let size = patches.area(&whole);
        let stayed = {
            let b = mesh.bounds();
            let near = f64::from((b.max - b.min).length()) * 1e-4;
            under.at.distance(at) <= near && under.beside <= near
        };
        let alike = size <= self.area * ANOTHER_SIZE && self.area <= size * ANOTHER_SIZE;
        match stayed || alike {
            true => whole,
            false => Vec::new(),
        }
    }
}

/// The middle of a polygon's corners.
fn middle(mesh: &MeshData, face: u32) -> DVec3 {
    let ring = mesh.face_verts(face);
    let sum: DVec3 = ring
        .iter()
        .map(|v| mesh.positions()[*v as usize].as_dvec3())
        .sum();
    sum / ring.len().max(1) as f64
}

/// Puts each of `faces` in its slot on `mesh`, a body just built. A later one
/// goes over an earlier one.
pub fn lay(mesh: &mut MeshData, faces: &[FaceSlot]) {
    if faces.is_empty() || mesh.is_empty() {
        return;
    }
    let patches = Patches::of(mesh);
    let count = mesh.num_faces() as usize;
    let found: Vec<(Vec<u32>, u32)> = faces
        .iter()
        .map(|f| (f.find(mesh, &patches), f.slot))
        .collect();
    if found.iter().all(|(faces, _)| faces.is_empty()) {
        return;
    }
    mesh.attributes_mut()
        .ensure(names::MATERIAL_INDEX, Domain::Face, AttrType::I32, count);
    if let Some(layer) = mesh.attributes_mut().make_mut_i32(names::MATERIAL_INDEX) {
        for (faces, slot) in found {
            for f in faces {
                layer[f as usize] = slot as i32;
            }
        }
    }
}

/// The polygon of `mesh` nearest to `at` that looks `facing`'s way, and how
/// far off it is. `facing` nought is any way.
pub fn nearest(mesh: &MeshData, at: DVec3, facing: DVec3) -> Option<(u32, f64)> {
    let p = mesh.positions();
    let mut best: Option<(u32, f64)> = None;
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        if ring.len() < 3 {
            continue;
        }
        let first = p[ring[0] as usize];
        let mut off = f64::INFINITY;
        let mut way = Vec3::ZERO;
        for pair in ring[1..].windows(2) {
            let [a, b] = [pair[0], pair[1]].map(|v| p[v as usize]);
            way += (a - first).cross(b - first);
            let corners = [first, a, b].map(|p| p.as_dvec3());
            off = off.min(crate::topo::nearest_on(corners, at).distance(at));
        }
        if facing != DVec3::ZERO && way.as_dvec3().dot(facing) <= 0.0 {
            continue;
        }
        if best.is_none_or(|(_, b)| off < b) {
            best = Some((f, off));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_mesh::primitives;

    fn boxed(size: Vec3) -> MeshData {
        let mut mesh = primitives::cube(1.0);
        for p in mesh.positions_mut() {
            *p = (*p + Vec3::splat(0.5)) * size;
        }
        mesh
    }

    fn slots(mesh: &MeshData) -> Vec<i32> {
        mesh.attributes()
            .get_i32(names::MATERIAL_INDEX)
            .map_or(Vec::new(), |s| s.to_vec())
    }

    fn top(mesh: &MeshData) -> u32 {
        let patches = Patches::of(mesh);
        (0..mesh.num_faces())
            .find(|f| patches.normal(*f).z > 0.9)
            .unwrap()
    }

    #[test]
    fn a_painted_face_is_found_where_the_body_has_it_now() {
        let mesh = boxed(Vec3::new(0.2, 0.1, 0.05));
        let kept = FaceSlot::of(&mesh, &Patches::of(&mesh), top(&mesh), 3);
        // Higher, wider, and both.
        for size in [
            Vec3::new(0.2, 0.1, 0.05),
            Vec3::new(0.2, 0.1, 0.4),
            Vec3::new(0.5, 0.1, 0.05),
            Vec3::new(0.3, 0.12, 0.02),
        ] {
            let mut now = boxed(size);
            lay(&mut now, &[kept]);
            let slots = slots(&now);
            let top = top(&now) as usize;
            assert_eq!(slots[top], 3, "{size}");
            assert_eq!(slots.iter().filter(|s| **s != 0).count(), 1, "{size}");
        }
    }

    /// The top of a boss, when the boss is taken away, is not the whole top of
    /// what it stood on.
    #[test]
    fn a_face_that_is_gone_is_not_another() {
        let boss = FaceSlot {
            at: [0.1, 0.05, 0.08],
            normal: [0.0, 0.0, 1.0],
            area: 0.0004,
            slot: 1,
        };
        let mut plate = boxed(Vec3::new(0.2, 0.1, 0.05));
        lay(&mut plate, &[boss]);
        assert!(slots(&plate).is_empty(), "nothing is painted");
    }

    #[test]
    fn a_round_side_is_kept_whole_through_another_radius() {
        let made = |r: f32| primitives::cylinder(r, 0.1, 48);
        let mesh = made(0.02);
        let side = (0..mesh.num_faces())
            .find(|f| mesh.face_verts(*f).len() == 4)
            .unwrap();
        let kept = FaceSlot::of(&mesh, &Patches::of(&mesh), side, 1);
        let mut now = made(0.03);
        lay(&mut now, &[kept]);
        assert_eq!(slots(&now).iter().sum::<i32>(), 48);
    }

    #[test]
    fn the_nearest_face_is_of_the_side_that_is_looked_at() {
        // A thin sheet: from above its lower side is as near as its upper.
        let mesh = boxed(Vec3::new(1.0, 1.0, 1e-6));
        let (f, off) = nearest(&mesh, DVec3::new(0.5, 0.5, 0.0), DVec3::Z).unwrap();
        assert_eq!(f, top(&mesh));
        assert!(off < 1e-5);
    }
}
