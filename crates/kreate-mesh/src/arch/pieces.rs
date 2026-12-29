//! What building elements are put together from: closed solids, each face
//! with its material slot and its UVs in metres.
//!
//! Every shape goes in through [`Pieces::push`], which turns one that came
//! inside out and leaves out one with no inside — a size that is not a
//! number, a board thinner than nothing — so what is built is always solid.
//!
//! The UVs run along each piece: U with the grain, V across it, a metre to
//! the unit, so timber's grain follows a stile up and a rail across, and a
//! picture of bricks is the size it was taken at on any wall. Each piece
//! reads its texture somewhere else than the last, as no two boards are cut
//! from the same place.

use std::collections::BTreeSet;
use std::sync::Arc;

use kreate_math::{Quat, Vec2, Vec3};

use crate::attribute::{names, AttrData, Domain};
use crate::mesh_data::MeshData;
use crate::primitives;
use crate::tessellate::newell_normal;

/// Sides round a rod or a rail: enough that it is smooth, no more.
pub(super) const ROUND: u32 = 16;

pub(super) fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

pub(super) fn v2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// `x` kept between `lo` and `hi`, never failing: parameters come from
/// files and scripts, and a bound worked out from them — a handle's height
/// under a door 5 cm tall — can fall below the other. `f32::clamp` stops the
/// program then; this gives `lo`, as it does for a value that is not a
/// number.
pub(super) fn within(x: f32, lo: f32, hi: f32) -> f32 {
    if hi >= lo {
        x.max(lo).min(hi)
    } else {
        lo
    }
}

/// Whether there is more than `least` of `x`; a value that is not a number is
/// not.
pub(super) fn exceeds(x: f32, least: f32) -> bool {
    x > least
}

/// How many times `step` goes into `length`, at least `least` and never more
/// than a few hundred.
pub(super) fn count(length: f32, step: f32, least: u32) -> u32 {
    ((length / step.max(1e-4)).round().clamp(0.0, 600.0) as u32).max(least)
}

/// One face going in: its corners, their UVs, its slot.
struct Face {
    corners: Vec<u32>,
    uvs: Vec<Vec2>,
    slot: i32,
}

/// A mesh put together from closed pieces, each face with its slot.
#[derive(Default)]
pub struct Pieces {
    positions: Vec<Vec3>,
    faces: Vec<Vec<u32>>,
    slots: Vec<i32>,
    uvs: Vec<Vec2>,
    /// Edges that are creases however little the surface turns over them: the
    /// mitres of a frame, whose sides all but lie in one plane.
    mitres: BTreeSet<(u32, u32)>,
    pieces: u32,
}

impl Pieces {
    /// Puts a closed solid in. One wound inside out is turned; one that
    /// holds nothing, or has a point that is not a number, is left out. Where
    /// its first point went in, or `None`.
    fn push(&mut self, points: &[Vec3], mut faces: Vec<Face>) -> Option<u32> {
        if points.is_empty() || !points.iter().all(|p| p.is_finite()) {
            return None;
        }
        let o = points[0].as_dvec3();
        let at = |i: u32| points[i as usize].as_dvec3() - o;
        let six: f64 = faces
            .iter()
            .flat_map(|f| (1..f.corners.len().saturating_sub(1)).map(move |i| (f, i)))
            .map(|(f, i)| at(f.corners[0]).dot(at(f.corners[i]).cross(at(f.corners[i + 1]))))
            .sum();
        if six.is_nan() || six.abs() < 1e-12 {
            return None;
        }
        if six < 0.0 {
            for f in &mut faces {
                f.corners.reverse();
                f.uvs.reverse();
            }
        }
        // The first is read from where it lies, so a wall's bricks start at
        // its foot; the others each from somewhere else.
        let k = self.pieces as f32;
        let shift = v2((k * 0.754_878).fract() * 5.0, (k * 0.569_84).fract() * 3.0);
        self.pieces += 1;
        let start = self.positions.len() as u32;
        self.positions.extend_from_slice(points);
        for f in faces {
            self.faces
                .push(f.corners.iter().map(|c| start + c).collect());
            self.uvs.extend(f.uvs.iter().map(|uv| *uv + shift));
            self.slots.push(f.slot);
        }
        Some(start)
    }

    /// A face with its texture laid flat on it, U along `grain`.
    fn laid(points: &[Vec3], corners: Vec<u32>, grain: Vec3, slot: i32) -> Face {
        let ring: Vec<Vec3> = corners.iter().map(|c| points[*c as usize]).collect();
        let n = newell_normal(&ring).normalize_or(Vec3::Z);
        let on = |d: Vec3| d - n * d.dot(n);
        let mut u = on(grain);
        if u.length_squared() < 0.02 {
            // The end of the board.
            u = on(if n.z.abs() < 0.9 { Vec3::Z } else { Vec3::X });
        }
        let mut u = u.normalize_or(Vec3::X);
        let mut w = n.cross(u);
        // The right way up where there is an up.
        if w.z < -1e-3 {
            (u, w) = (-u, -w);
        }
        let uvs = ring.iter().map(|p| v2(p.dot(u), p.dot(w))).collect();
        Face { corners, uvs, slot }
    }

    /// A closed solid by its points and faces, wound either way, but all the
    /// same one.
    pub(super) fn solid(&mut self, points: &[Vec3], faces: Vec<Vec<u32>>, grain: Vec3, slot: i32) {
        let faces = faces
            .into_iter()
            .map(|f| Self::laid(points, f, grain, slot))
            .collect();
        self.push(points, faces);
    }

    /// A box between two corners, its grain along its longest side.
    pub fn cuboid(&mut self, a: Vec3, b: Vec3, slot: i32) {
        self.cuboid_along(a, b, longest(b - a), slot);
    }

    pub(super) fn cuboid_along(&mut self, a: Vec3, b: Vec3, grain: Vec3, slot: i32) {
        let (lo, hi) = (a.min(b), a.max(b));
        if (hi - lo).min_element() <= 0.0 {
            return;
        }
        let mut points = Vec::with_capacity(8);
        for z in [lo.z, hi.z] {
            points.push(v(lo.x, lo.y, z));
            points.push(v(hi.x, lo.y, z));
            points.push(v(hi.x, hi.y, z));
            points.push(v(lo.x, hi.y, z));
        }
        let faces = [
            [0, 3, 2, 1],
            [4, 5, 6, 7],
            [0, 1, 5, 4],
            [1, 2, 6, 5],
            [2, 3, 7, 6],
            [3, 0, 4, 7],
        ];
        self.solid(&points, faces.map(Vec::from).to_vec(), grain, slot);
    }

    /// A box with its edges taken off, `cut` in from each: what catches the
    /// light on anything that has been handled.
    pub(super) fn block(&mut self, a: Vec3, b: Vec3, cut: f32, slot: i32) {
        let (lo, hi) = (a.min(b), a.max(b));
        let size = hi - lo;
        let cut = within(cut, 0.0, size.min_element() * 0.3);
        if size.min_element() <= 0.0 || cut < 1e-5 {
            return self.cuboid(a, b, slot);
        }
        // Three points a corner, each on one of the faces that meet there.
        let mut points = Vec::with_capacity(24);
        let sign = [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0f32],
        ];
        let (mid, half) = ((lo + hi) * 0.5, size * 0.5);
        for s in sign {
            for axis in 0..3 {
                let mut p = Vec3::ZERO;
                for k in 0..3 {
                    let reach = if k == axis { half[k] } else { half[k] - cut };
                    p[k] = mid[k] + s[k] * reach;
                }
                points.push(p);
            }
        }
        let at = |corner: u32, axis: u32| corner * 3 + axis;
        let sides: [([u32; 4], u32); 6] = [
            ([0, 3, 2, 1], 2),
            ([4, 5, 6, 7], 2),
            ([0, 1, 5, 4], 1),
            ([1, 2, 6, 5], 0),
            ([2, 3, 7, 6], 1),
            ([3, 0, 4, 7], 0),
        ];
        let mut faces: Vec<Vec<u32>> = Vec::with_capacity(26);
        // Each edge of the box is met by two sides, going opposite ways.
        let mut edges: Vec<([u32; 2], u32)> = Vec::with_capacity(24);
        for (ring, axis) in sides {
            faces.push(ring.iter().map(|c| at(*c, axis)).collect());
            for i in 0..4 {
                edges.push(([ring[i], ring[(i + 1) % 4]], axis));
            }
        }
        for (i, ([a, b], one)) in edges.iter().enumerate() {
            for ([c, d], other) in &edges[i + 1..] {
                if (a, b) == (d, c) {
                    faces.push(vec![
                        at(*b, *one),
                        at(*a, *one),
                        at(*a, *other),
                        at(*b, *other),
                    ]);
                }
            }
        }
        for (corner, s) in sign.iter().enumerate() {
            let c = corner as u32;
            faces.push(if s[0] * s[1] * s[2] > 0.0 {
                vec![at(c, 0), at(c, 1), at(c, 2)]
            } else {
                vec![at(c, 2), at(c, 1), at(c, 0)]
            });
        }
        self.solid(&points, faces, longest(size), slot);
    }

    /// The polygon `outline`, each point put in place by `at`, run along
    /// `by`.
    pub(super) fn run(
        &mut self,
        outline: &[Vec2],
        at: impl Fn(Vec2) -> Vec3,
        by: Vec3,
        grain: Vec3,
        slot: i32,
    ) {
        if outline.len() < 3 {
            return;
        }
        let n = outline.len() as u32;
        let mut points: Vec<Vec3> = outline.iter().map(|q| at(*q)).collect();
        points.extend(outline.iter().map(|q| at(*q) + by));
        let mut faces = vec![(0..n).collect::<Vec<u32>>(), (n..2 * n).rev().collect()];
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![i, n + i, n + j, j]);
        }
        self.solid(&points, faces, grain, slot);
    }

    /// A prism: the polygon `yz` (in the YZ plane) run along X from `x0` to
    /// `x1`. Either winding is taken, here and in the two below.
    pub fn prism_x(&mut self, yz: &[Vec2], x0: f32, x1: f32, slot: i32) {
        if x1 > x0 {
            self.run(yz, |q| v(x0, q.x, q.y), Vec3::X * (x1 - x0), Vec3::X, slot);
        }
    }

    /// A prism: the polygon `xz` (in the XZ plane) run along Y from `y0` to
    /// `y1`.
    pub fn prism_y(&mut self, xz: &[Vec2], y0: f32, y1: f32, slot: i32) {
        if y1 > y0 {
            self.run(xz, |q| v(q.x, y0, q.y), Vec3::Y * (y1 - y0), Vec3::Y, slot);
        }
    }

    /// A prism: the polygon `xy` (in the XY plane) run up from `z0` to `z1`.
    pub fn prism_z(&mut self, xy: &[Vec2], z0: f32, z1: f32, slot: i32) {
        if z1 > z0 {
            self.run(xy, |q| v(q.x, q.y, z0), Vec3::Z * (z1 - z0), Vec3::X, slot);
        }
    }

    /// A moulding: `profile` carried along a flat `path`, its corners
    /// mitred. The path lies in the plane across `normal`; in the profile x
    /// is to the right of the way it runs, seen from the normal's tip —
    /// outward, for a path that goes round anticlockwise — and y along the
    /// normal.
    pub(super) fn moulding(
        &mut self,
        path: &[Vec3],
        normal: Vec3,
        profile: &[Vec2],
        closed: bool,
        slot: i32,
    ) {
        let slots = vec![slot; profile.len()];
        self.moulding_of(path, normal, profile, closed, &slots, false);
    }

    /// A moulding with a slot for each of the profile's edges, its texture
    /// running round the profile, or, for a wall, `flat` on each face.
    pub(super) fn moulding_of(
        &mut self,
        path: &[Vec3],
        normal: Vec3,
        profile: &[Vec2],
        closed: bool,
        slots: &[i32],
        flat: bool,
    ) {
        let (n, m) = (path.len(), profile.len());
        if n < 2 || m < 3 || slots.len() < m || (closed && n < 3) {
            return;
        }
        let legs = if closed { n } else { n - 1 };
        let way: Vec<Vec3> = (0..legs)
            .map(|i| (path[(i + 1) % n] - path[i]).normalize_or(Vec3::X))
            .collect();
        let right = |leg: usize| way[leg].cross(normal);
        let mut points = Vec::with_capacity(n * m);
        for (i, p) in path.iter().enumerate() {
            let before = if i > 0 {
                Some(i - 1)
            } else {
                closed.then_some(n - 1)
            };
            let after = (i < legs).then_some(i);
            let out = match (before, after) {
                (Some(a), Some(b)) => {
                    let (a, b) = (right(a), right(b));
                    (a + b) / (1.0 + a.dot(b)).max(0.05)
                }
                (Some(one), None) | (None, Some(one)) => right(one),
                (None, None) => return,
            };
            points.extend(profile.iter().map(|q| *p + out * q.x + normal * q.y));
        }
        let mut around = vec![0.0f32];
        for j in 0..m {
            around.push(around[j] + profile[j].distance(profile[(j + 1) % m]));
        }
        let mut faces = Vec::with_capacity(legs * m + 2);
        let mut gone = 0.0;
        for i in 0..legs {
            let next = (i + 1) % n;
            let along = |k: u32| (points[k as usize] - path[i]).dot(way[i]) + gone;
            for j in 0..m {
                let k = (j + 1) % m;
                let at = |ring: usize, q: usize| (ring * m + q) as u32;
                let corners = vec![at(i, j), at(i, k), at(next, k), at(next, j)];
                if flat {
                    faces.push(Self::laid(&points, corners, way[i], slots[j]));
                    continue;
                }
                let uvs = vec![
                    v2(along(corners[0]), around[j]),
                    v2(along(corners[1]), around[j + 1]),
                    v2(along(corners[2]), around[j + 1]),
                    v2(along(corners[3]), around[j]),
                ];
                faces.push(Face {
                    corners,
                    uvs,
                    slot: slots[j],
                });
            }
            gone += path[i].distance(path[next]);
        }
        if !closed {
            let end = ((n - 1) * m) as u32;
            let m = m as u32;
            for corners in [(0..m).rev().collect(), (end..end + m).collect()] {
                faces.push(Self::laid(&points, corners, normal, slots[0]));
            }
        }
        let Some(start) = self.push(&points, faces) else {
            return;
        };
        for i in usize::from(!closed)..legs {
            if way[(i + legs - 1) % legs].dot(way[i]) > 0.97 {
                continue;
            }
            let ring = start + (i * m) as u32;
            for j in 0..m as u32 {
                let (a, b) = (ring + j, ring + (j + 1) % m as u32);
                self.mitres.insert((a.min(b), a.max(b)));
            }
        }
    }

    /// A frame round a rectangle, `profile` run round its edge: x outward
    /// from it, y along the normal. The rectangle is in the XZ plane at `y`;
    /// `facing` is −1 for one seen from the front, 1 from behind.
    pub(super) fn frame(
        &mut self,
        (x0, x1): (f32, f32),
        (z0, z1): (f32, f32),
        y: f32,
        facing: f32,
        profile: &[Vec2],
        slot: i32,
    ) {
        if x1 <= x0 || z1 <= z0 {
            return;
        }
        let mut path = [v(x0, y, z0), v(x1, y, z0), v(x1, y, z1), v(x0, y, z1)];
        if facing > 0.0 {
            path.reverse();
        }
        self.moulding(&path, Vec3::Y * facing, profile, true, slot);
    }

    /// A shape carried through `rings`, each as many points as the first,
    /// closed at both ends.
    pub(super) fn loft(&mut self, rings: &[Vec<Vec3>], slot: i32) {
        let Some(m) = rings.first().map(Vec::len) else {
            return;
        };
        if rings.len() < 2 || m < 3 || rings.iter().any(|r| r.len() != m) {
            return;
        }
        let points: Vec<Vec3> = rings.iter().flatten().copied().collect();
        let mut around = vec![0.0f32];
        for j in 0..m {
            around.push(around[j] + rings[0][j].distance(rings[0][(j + 1) % m]));
        }
        let mut faces = Vec::with_capacity((rings.len() - 1) * m + 2);
        let mut gone = 0.0;
        for i in 0..rings.len() - 1 {
            let next = gone + rings[i][0].distance(rings[i + 1][0]);
            for j in 0..m {
                let k = (j + 1) % m;
                let at = |ring: usize, q: usize| (ring * m + q) as u32;
                faces.push(Face {
                    corners: vec![at(i, j), at(i, k), at(i + 1, k), at(i + 1, j)],
                    uvs: vec![
                        v2(gone, around[j]),
                        v2(gone, around[j + 1]),
                        v2(next, around[j + 1]),
                        v2(next, around[j]),
                    ],
                    slot,
                });
            }
            gone = next;
        }
        let end = ((rings.len() - 1) * m) as u32;
        let along = rings[rings.len() - 1][0] - rings[0][0];
        for corners in [
            (0..m as u32).rev().collect(),
            (end..end + m as u32).collect(),
        ] {
            faces.push(Self::laid(&points, corners, along, slot));
        }
        self.push(&points, faces);
    }

    /// A round bar bent along a path, `resolution` steps of a curve between
    /// its points, one for straight lines.
    pub(super) fn tube(&mut self, path: &[Vec3], radius: f32, resolution: u32, slot: i32) {
        let profile = primitives::circle_profile(radius, ROUND);
        self.bar(path, &profile, resolution, slot);
    }

    /// A bar of any section carried along a path, upright: the profile's x
    /// is up, its y to the right of the way it goes.
    pub(super) fn bar(&mut self, path: &[Vec3], profile: &[Vec2], resolution: u32, slot: i32) {
        if !path.iter().all(|p| p.is_finite()) || !profile.iter().all(|p| p.is_finite()) {
            return;
        }
        let m = primitives::sweep(&primitives::Sweep {
            path,
            profile,
            resolution,
            closed: false,
            scale: (1.0, 1.0),
            caps: true,
        });
        let long: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
        let round: f32 = (0..profile.len())
            .map(|i| profile[i].distance(profile[(i + 1) % profile.len()]))
            .sum();
        self.shape(&m, |p| p, |uv| v2(uv.y * long, uv.x * round), slot);
    }

    /// A round rod between two points.
    pub(super) fn rod(&mut self, a: Vec3, b: Vec3, radius: f32, slot: i32) {
        self.tube(&[a, b], radius, 1, slot);
    }

    /// A turned shape: `profile` as radius and height, bottom to top, stood
    /// at `at` with its axis along `axis`.
    pub(super) fn turned(
        &mut self,
        profile: &[(f32, f32)],
        at: Vec3,
        axis: Vec3,
        sides: u32,
        slot: i32,
    ) {
        if !profile.iter().all(|(r, z)| r.is_finite() && z.is_finite()) {
            return;
        }
        let m = primitives::lathe(profile, sides);
        let long: f32 = profile
            .windows(2)
            .map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1))
            .sum();
        let wide = profile.iter().map(|p| p.0).fold(0.0, f32::max) * std::f32::consts::TAU;
        let turn = Quat::from_rotation_arc(Vec3::Z, axis.normalize_or(Vec3::Z));
        self.shape(
            &m,
            |p| at + turn * p,
            |uv| v2(uv.y * long, uv.x * wide),
            slot,
        );
    }

    /// Another mesh's faces, moved by `offset`.
    pub fn mesh(&mut self, m: &MeshData, offset: Vec3, slot: i32) {
        self.shape(m, |p| p + offset, |uv| uv, slot);
    }

    /// Another mesh, its points and its UVs put in place.
    fn shape(
        &mut self,
        m: &MeshData,
        place: impl Fn(Vec3) -> Vec3,
        lay: impl Fn(Vec2) -> Vec2,
        slot: i32,
    ) {
        let points: Vec<Vec3> = m.positions().iter().map(|p| place(*p)).collect();
        let uvs = m.attributes().get_f32x2(names::UV);
        let mut corner = 0;
        let faces = m
            .faces()
            .map(|f| {
                let from = corner;
                corner += f.len();
                match uvs {
                    Some(uvs) if uvs.len() >= corner => Face {
                        corners: f.to_vec(),
                        uvs: uvs[from..corner].iter().map(|uv| lay(*uv)).collect(),
                        slot,
                    },
                    _ => Self::laid(&points, f.to_vec(), Vec3::X, slot),
                }
            })
            .collect();
        self.push(&points, faces);
    }

    /// Where the points put in from now on start, for [`Pieces::place`].
    pub(super) fn mark(&self) -> usize {
        self.positions.len()
    }

    /// Moves everything put in since `mark`: a leaf swung open, the second
    /// flight of a stair. `by` turns and moves; it does not mirror.
    pub(super) fn place(&mut self, mark: usize, by: impl Fn(Vec3) -> Vec3) {
        for p in &mut self.positions[mark..] {
            *p = by(*p);
        }
    }

    pub fn finish(self) -> MeshData {
        let mut m = MeshData::from_faces(self.positions, &self.faces);
        let attributes = m.attributes_mut();
        attributes.insert(
            names::MATERIAL_INDEX,
            Domain::Face,
            AttrData::I32(Arc::new(self.slots)),
        );
        attributes.insert(
            names::UV,
            Domain::Corner,
            AttrData::F32x2(Arc::new(self.uvs)),
        );
        if !self.mitres.is_empty() {
            let mitred = |e: &[u32; 2]| self.mitres.contains(&(e[0].min(e[1]), e[0].max(e[1])));
            let sharp = m.edges().iter().map(mitred).collect();
            m.attributes_mut().insert(
                names::SHARP_EDGE,
                Domain::Edge,
                AttrData::Bool(Arc::new(sharp)),
            );
        }
        m
    }
}

/// The axis a box is longest along: X where two are alike.
fn longest(size: Vec3) -> Vec3 {
    let s = size.abs();
    if s.x >= s.y && s.x >= s.z {
        Vec3::X
    } else if s.y >= s.z {
        Vec3::Y
    } else {
        Vec3::Z
    }
}

/// `p` turned about the upright line through `about`.
pub(super) fn turned_about(p: Vec3, about: Vec3, angle: f32) -> Vec3 {
    about + Quat::from_rotation_z(angle) * (p - about)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::measure::mass_properties;

    pub(in crate::arch) fn closed_with_volume(m: &MeshData) -> f64 {
        let mp = mass_properties(m, |p| p);
        assert!(mp.closed, "every piece closed");
        assert!(mp.volume > 0.0, "faces out: {}", mp.volume);
        let uvs = m.attributes().get_f32x2(names::UV).expect("UVs");
        assert_eq!(uvs.len(), m.num_corners() as usize);
        assert!(uvs.iter().all(|uv| uv.is_finite()));
        mp.volume
    }

    /// The points of the faces in a slot.
    pub(in crate::arch) fn part(m: &MeshData, slot: i32) -> Vec<Vec3> {
        let slots = m.attributes().get_i32(names::MATERIAL_INDEX).unwrap();
        m.faces()
            .zip(slots)
            .filter(|(_, s)| **s == slot)
            .flat_map(|(f, _)| f.iter().map(|c| m.positions()[*c as usize]))
            .collect()
    }

    /// The least and the greatest of some points.
    pub(in crate::arch) fn reach(points: &[Vec3]) -> (Vec3, Vec3) {
        (
            points.iter().copied().reduce(Vec3::min).expect("some"),
            points.iter().copied().reduce(Vec3::max).expect("some"),
        )
    }

    fn volume_of(make: impl Fn(&mut Pieces)) -> f64 {
        let mut p = Pieces::default();
        make(&mut p);
        closed_with_volume(&p.finish())
    }

    #[track_caller]
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-3 * b.abs().max(1e-3), "{a} is not {b}");
    }

    #[test]
    fn every_shape_is_solid_and_the_size_it_says() {
        near(
            volume_of(|p| p.cuboid(v(0., 0., 0.), v(1., 2., 3.), 0)),
            6.0,
        );
        // Twelve edges less a triangular prism each, near enough.
        let cut = volume_of(|p| p.block(v(0., 0., 0.), v(1., 1., 1.), 0.01, 0));
        assert!(cut < 1.0 && cut > 1.0 - 12.0 * 0.0001, "{cut}");
        let square = [v2(0., 0.), v2(1., 0.), v2(1., 1.), v2(0., 1.)];
        near(volume_of(|p| p.prism_x(&square, 0., 2., 0)), 2.0);
        near(volume_of(|p| p.prism_y(&square, 0., 2., 0)), 2.0);
        near(volume_of(|p| p.prism_z(&square, 0., 2., 0)), 2.0);
        near(
            volume_of(|p| p.rod(v(0., 0., 0.), v(0., 0., 1.), 0.1, 0)),
            std::f64::consts::PI * 0.01 * 0.974,
        );
        // A frame 0.1 wide outside a square metre, 0.05 thick.
        let bar = [v2(0., 0.), v2(0.1, 0.), v2(0.1, 0.05), v2(0., 0.05)];
        for facing in [-1.0, 1.0] {
            near(
                volume_of(|p| p.frame((0., 1.), (0., 1.), 0., facing, &bar, 0)),
                (1.44 - 1.0) * 0.05,
            );
        }
    }

    /// A frame of nearly flat mouldings has its mitres as creases, or each
    /// side would be shaded over into the next.
    #[test]
    fn a_frames_mitres_are_creases() {
        let mut p = Pieces::default();
        let profile = [v2(0.0, 0.0), v2(0.07, 0.0), v2(0.07, 0.016), v2(0.0, 0.018)];
        let round = [v(0., 0., 0.), v(1., 0., 0.), v(1., 1., 0.), v(0., 1., 0.)];
        p.moulding(&round, Vec3::Z, &profile, true, 0);
        let m = p.finish();
        let sharp = m.attributes().get_bool(names::SHARP_EDGE).unwrap();
        assert_eq!(sharp.iter().filter(|s| **s).count(), 16);
        let mut straight = Pieces::default();
        straight.moulding(&round[..2], Vec3::Z, &profile, false, 0);
        let m = straight.finish();
        assert!(m.attributes().get_bool(names::SHARP_EDGE).is_none());
    }

    /// U runs along a board whichever way it lies, a metre to the unit.
    #[test]
    fn the_grain_follows_the_board() {
        for (to, axis) in [(v(2., 0.1, 0.05), 0), (v(0.05, 0.1, 2.), 2)] {
            let mut p = Pieces::default();
            p.cuboid(Vec3::ZERO, to, 0);
            let m = p.finish();
            let uvs = m.attributes().get_f32x2(names::UV).unwrap();
            let mut corner = 0;
            for f in m.faces() {
                let ring: Vec<Vec3> = f.iter().map(|c| m.positions()[*c as usize]).collect();
                let uv = &uvs[corner..corner + f.len()];
                corner += f.len();
                let long = |d: &dyn Fn(usize) -> f32| {
                    (0..ring.len()).map(d).fold(f32::NEG_INFINITY, f32::max)
                        - (0..ring.len()).map(d).fold(f32::INFINITY, f32::min)
                };
                let there = long(&|i| ring[i][axis]);
                if there > 1.0 {
                    assert!((long(&|i| uv[i].x) - there).abs() < 1e-4);
                }
            }
        }
    }

    #[test]
    fn what_has_no_inside_is_left_out() {
        let mut p = Pieces::default();
        p.cuboid(Vec3::ZERO, v(1.0, 0.0, 1.0), 0);
        p.cuboid(Vec3::ZERO, v(1.0, f32::NAN, 1.0), 0);
        p.block(Vec3::ZERO, v(1.0, f32::NAN, 1.0), 0.1, 0);
        p.rod(Vec3::ZERO, Vec3::ZERO, 0.1, 0);
        p.rod(Vec3::ZERO, v(0.0, f32::NAN, 0.0), 0.1, 0);
        p.turned(&[(0.0, 0.0), (f32::NAN, 1.0)], Vec3::ZERO, Vec3::Z, 8, 0);
        assert_eq!(p.finish().num_faces(), 0);
    }
}
