//! Faces as a person sees them.
//!
//! The top of a box is one face to whoever points at it, and may be two
//! triangles or forty; the side of a cylinder is one, and is as many strips as
//! it was cut into. Here a mesh's own faces are put together into those: what
//! goes on flat, and what goes on round.
//!
//! What parts two faces is a crease — an edge the surface turns at by more
//! than a strip of a round face does to the next — or another material, or a
//! change of pace: a flat side runs into the fillet at its edge without a
//! crease, and is told from it by being many times as wide as the fillet's
//! strips are.

use std::collections::HashMap;

use kreate_math::{DVec3, Vec3};

use crate::attribute::names;
use crate::mesh_data::MeshData;

/// How far two faces beside each other lean apart and are one flat one; and
/// how far, and are one round one. In degrees.
const FLAT: f32 = 0.5;
const ROUND: f32 = 24.0;
/// How many times as wide as the next a strip of a round face may be.
const PACE: f64 = 4.0;

/// What lies beside what in a mesh, and the way each of its faces looks.
#[derive(Clone, Debug)]
pub struct Patches {
    normals: Vec<Vec3>,
    areas: Vec<f64>,
    slots: Vec<i32>,
    /// The point each vertex is at: a mesh with split normals, or out of a CAD
    /// kernel, has a vertex once for each face it is on.
    point: Vec<u32>,
    beside: HashMap<[u32; 2], Vec<u32>>,
    /// The flat piece each face is of, and the faces of each.
    flat_of: Vec<u32>,
    flat: Vec<Vec<u32>>,
}

impl Patches {
    pub fn of(mesh: &MeshData) -> Self {
        let p = mesh.positions();
        let mut places: HashMap<[u32; 3], u32> = HashMap::new();
        let point: Vec<u32> = p
            .iter()
            .map(|p| {
                let next = places.len() as u32;
                // Nought and minus nought are one place.
                let key = p.to_array().map(|c| (c + 0.0).to_bits());
                *places.entry(key).or_insert(next)
            })
            .collect();
        let count = mesh.num_faces() as usize;
        let mut normals = Vec::with_capacity(count);
        let mut areas = Vec::with_capacity(count);
        let mut beside: HashMap<[u32; 2], Vec<u32>> = HashMap::new();
        for face in 0..mesh.num_faces() {
            let ring = mesh.face_verts(face);
            let first = ring
                .first()
                .map_or(DVec3::ZERO, |v| p[*v as usize].as_dvec3());
            let mut square = DVec3::ZERO;
            for pair in ring.windows(2).skip(1) {
                let [a, b] = [pair[0], pair[1]].map(|v| p[v as usize].as_dvec3() - first);
                square += a.cross(b);
            }
            normals.push(square.normalize_or_zero().as_vec3());
            areas.push(square.length() * 0.5);
            for edge in edges(mesh, &point, face) {
                beside.entry(edge).or_default().push(face);
            }
        }
        let slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        let slots = (0..count).map(|f| slots.and_then(|s| s.get(f)).map_or(0, |s| (*s).max(0)));
        let mut out = Self {
            normals,
            areas,
            slots: slots.collect(),
            point,
            beside,
            flat_of: vec![u32::MAX; count],
            flat: Vec::new(),
        };
        let level = FLAT.to_radians().cos();
        for start in 0..mesh.num_faces() {
            if out.flat_of[start as usize] != u32::MAX {
                continue;
            }
            let piece = out.flat.len() as u32;
            out.flat_of[start as usize] = piece;
            let mut faces = vec![start];
            let mut at = 0;
            while let Some(from) = faces.get(at).copied() {
                at += 1;
                for edge in edges(mesh, &out.point, from) {
                    for to in &out.beside[&edge] {
                        let new = out.flat_of[*to as usize] == u32::MAX;
                        if new && out.alike(from, *to) && out.lean(from, *to) > level {
                            out.flat_of[*to as usize] = piece;
                            faces.push(*to);
                        }
                    }
                }
            }
            out.flat.push(faces);
        }
        out
    }

    /// The cosine of the angle between two faces.
    fn lean(&self, a: u32, b: u32) -> f32 {
        self.normals[a as usize].dot(self.normals[b as usize])
    }

    /// Whether two faces are of one material.
    fn alike(&self, a: u32, b: u32) -> bool {
        self.slots[a as usize] == self.slots[b as usize]
    }

    /// How big faces are together, in square metres.
    pub fn area(&self, faces: &[u32]) -> f64 {
        faces.iter().map(|f| self.areas[*f as usize]).sum()
    }

    /// The way a face looks.
    pub fn normal(&self, face: u32) -> Vec3 {
        self.normals.get(face as usize).copied().unwrap_or_default()
    }

    /// The faces that are one with `face`: a flat side, whole, or a round one.
    /// `mesh` is the one this is of. Empty for a face it does not have.
    pub fn at(&self, mesh: &MeshData, face: u32) -> Vec<u32> {
        let Some(start) = self.flat_of.get(face as usize).copied() else {
            return Vec::new();
        };
        let round = ROUND.to_radians().cos();
        let mut pieces = vec![start];
        let mut seen: std::collections::HashSet<u32> = pieces.iter().copied().collect();
        let mut at = 0;
        while let Some(from) = pieces.get(at).copied() {
            at += 1;
            // The pieces beside this one, and how long the edge to each is.
            let mut next: HashMap<u32, f64> = HashMap::new();
            for f in &self.flat[from as usize] {
                for (edge, long) in edges(mesh, &self.point, *f).zip(lengths(mesh, *f)) {
                    for to in &self.beside[&edge] {
                        let piece = self.flat_of[*to as usize];
                        if piece != from
                            && !seen.contains(&piece)
                            && self.alike(*f, *to)
                            && self.lean(*f, *to) > round
                        {
                            *next.entry(piece).or_default() += long;
                        }
                    }
                }
            }
            let size = |piece: u32| self.area(&self.flat[piece as usize]);
            let mut next: Vec<(u32, f64)> = next.into_iter().collect();
            next.sort_unstable_by_key(|(piece, _)| *piece);
            for (piece, long) in next {
                let (a, b) = (size(from) / long, size(piece) / long);
                if a <= b * PACE && b <= a * PACE {
                    seen.insert(piece);
                    pieces.push(piece);
                }
            }
        }
        let faces = pieces.iter().flat_map(|p| &self.flat[*p as usize]);
        faces.copied().collect()
    }

    /// The outline of faces, as pairs of vertices.
    pub fn outline(&self, mesh: &MeshData, faces: &[u32]) -> Vec<[u32; 2]> {
        let inside: std::collections::HashSet<u32> = faces.iter().copied().collect();
        let mut out = Vec::new();
        for f in faces {
            let ring = mesh.face_verts(*f);
            for (i, edge) in edges(mesh, &self.point, *f).enumerate() {
                let within = self.beside[&edge].iter().filter(|f| inside.contains(f));
                if within.count() == 1 {
                    out.push([ring[i], ring[(i + 1) % ring.len()]]);
                }
            }
        }
        out
    }

    /// The edges a person would draw it with, as pairs of vertices: where it
    /// turns sharply, where it ends, and where another material begins. Of all
    /// its faces, or of those in one material's slot.
    pub fn creases(&self, mesh: &MeshData, slot: Option<i32>) -> Vec<[u32; 2]> {
        let round = ROUND.to_radians().cos();
        let of = |f: &u32| slot.is_none_or(|s| self.slots[*f as usize] == s);
        let mut out = Vec::new();
        for f in (0..mesh.num_faces()).filter(of) {
            let ring = mesh.face_verts(f);
            for (i, edge) in edges(mesh, &self.point, f).enumerate() {
                let beside = &self.beside[&edge];
                let smooth = match beside[..] {
                    [a, b] => self.alike(a, b) && self.lean(a, b) > round,
                    _ => false,
                };
                // Once, though both its faces have it.
                if !smooth && beside.iter().filter(|f| of(f)).min() == Some(&f) {
                    out.push([ring[i], ring[(i + 1) % ring.len()]]);
                }
            }
        }
        out
    }
}

/// The edges of a face, each by the points at its ends, the lower first.
fn edges<'a>(
    mesh: &'a MeshData,
    point: &'a [u32],
    face: u32,
) -> impl Iterator<Item = [u32; 2]> + 'a {
    let ring = mesh.face_verts(face);
    (0..ring.len()).map(move |i| {
        let [a, b] = [ring[i], ring[(i + 1) % ring.len()]].map(|v| point[v as usize]);
        [a.min(b), a.max(b)]
    })
}

/// How long each of them is.
fn lengths(mesh: &MeshData, face: u32) -> impl Iterator<Item = f64> + '_ {
    let (ring, p) = (mesh.face_verts(face), mesh.positions());
    (0..ring.len()).map(move |i| {
        let [a, b] = [ring[i], ring[(i + 1) % ring.len()]].map(|v| p[v as usize]);
        f64::from(a.distance(b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attribute::{AttrData, Domain};
    use crate::primitives;

    fn piece(mesh: &MeshData, face: u32) -> Vec<u32> {
        let mut faces = Patches::of(mesh).at(mesh, face);
        faces.sort_unstable();
        faces
    }

    /// The same, cut into triangles that share no vertex: as an STL file has it.
    fn shattered(mesh: &MeshData) -> MeshData {
        let (mut points, mut faces) = (Vec::new(), Vec::new());
        for f in 0..mesh.num_faces() {
            let ring = mesh.face_verts(f);
            for i in 1..ring.len() - 1 {
                let at = points.len() as u32;
                points
                    .extend([ring[0], ring[i], ring[i + 1]].map(|v| mesh.positions()[v as usize]));
                faces.push(vec![at, at + 1, at + 2]);
            }
        }
        MeshData::from_faces(points, &faces)
    }

    #[test]
    fn a_flat_side_is_whole_and_ends_at_its_edges() {
        let cube = primitives::cube(2.0);
        let patches = Patches::of(&cube);
        for f in 0..6 {
            assert_eq!(patches.at(&cube, f), [f]);
            assert_eq!(patches.outline(&cube, &[f]).len(), 4);
            assert!((patches.area(&[f]) - 4.0).abs() < 1e-5);
        }
        let broken = shattered(&cube);
        assert_eq!(broken.num_faces(), 12);
        for f in 0..12 {
            let two = piece(&broken, f);
            assert_eq!(two, [f / 2 * 2, f / 2 * 2 + 1]);
            assert_eq!(Patches::of(&broken).outline(&broken, &two).len(), 4);
        }
        assert!(patches.at(&cube, 6).is_empty(), "a face it does not have");
    }

    #[test]
    fn a_part_is_drawn_with_its_creases() {
        let cube = shattered(&primitives::cube(2.0));
        assert_eq!(Patches::of(&cube).creases(&cube, None).len(), 12);
        let mut cylinder = primitives::cylinder(1.0, 2.0, 32);
        let drawn = |m: &MeshData, slot| Patches::of(m).creases(m, slot).len();
        assert_eq!(drawn(&cylinder, None), 64, "its two rims");
        let lid = |f: u32| cylinder.face_verts(f).len() != 4;
        let lid = (0..cylinder.num_faces()).find(|f| lid(*f)).unwrap();
        let mut slots = vec![0; cylinder.num_faces() as usize];
        slots[lid as usize] = 1;
        let layer = AttrData::I32(std::sync::Arc::new(slots));
        cylinder
            .attributes_mut()
            .insert(names::MATERIAL_INDEX, Domain::Face, layer);
        assert_eq!(drawn(&cylinder, Some(1)), 32, "one of them");
    }

    #[test]
    fn a_round_side_is_one_however_it_is_cut() {
        let cylinder = primitives::cylinder(1.0, 2.0, 32);
        let round = (0..cylinder.num_faces()).filter(|f| cylinder.face_verts(*f).len() == 4);
        let round: Vec<u32> = round.collect();
        assert_eq!(round.len(), 32);
        assert_eq!(piece(&cylinder, round[5]), round);
        let broken = shattered(&cylinder);
        let side = (0..broken.num_faces())
            .find(|f| Patches::of(&broken).normal(*f).z.abs() < 0.1)
            .unwrap();
        let whole = piece(&broken, side);
        assert_eq!(whole.len(), 64, "every strip, both triangles of each");
    }

    /// A flat side that runs into a round edge without a crease is another
    /// face than the edge.
    #[test]
    fn a_flat_side_stops_where_a_fillet_starts() {
        // A bar's section: flat, a quarter round in eight strips, flat.
        let mut ring = vec![[0.0, 0.0], [1.0, 0.0]];
        for i in 0..=8 {
            let a = std::f32::consts::FRAC_PI_2 * i as f32 / 8.0;
            ring.push([0.9 + 0.1 * a.cos(), 0.9 + 0.1 * a.sin()]);
        }
        ring.push([0.0, 1.0]);
        let n = ring.len() as u32;
        let points = [0.0, 3.0].iter().flat_map(|y| {
            let y = *y;
            ring.iter().map(move |[x, z]| Vec3::new(*x, y, *z))
        });
        let faces: Vec<Vec<u32>> = (0..n)
            .map(|i| vec![i, (i + 1) % n, (i + 1) % n + n, i + n])
            .collect();
        let mesh = MeshData::from_faces(points.collect(), &faces);
        assert_eq!(piece(&mesh, 1), [1], "the upright side");
        assert_eq!(piece(&mesh, 6), (2..10).collect::<Vec<_>>(), "the round");
        assert_eq!(piece(&mesh, 10), [10], "the top");
    }

    #[test]
    fn another_material_is_another_face() {
        let mut cylinder = primitives::cylinder(1.0, 2.0, 32);
        let round = |f: &u32| cylinder.face_verts(*f).len() == 4;
        let round: Vec<u32> = (0..cylinder.num_faces()).filter(round).collect();
        let mut slots = vec![0; cylinder.num_faces() as usize];
        for f in &round[..8] {
            slots[*f as usize] = 1;
        }
        let layer = AttrData::I32(std::sync::Arc::new(slots));
        cylinder
            .attributes_mut()
            .insert(names::MATERIAL_INDEX, Domain::Face, layer);
        assert_eq!(piece(&cylinder, round[2]).len(), 8);
        assert_eq!(piece(&cylinder, round[20]).len(), 24);
    }
}
