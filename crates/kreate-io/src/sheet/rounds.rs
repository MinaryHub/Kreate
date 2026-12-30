//! What is round in the parts of a sheet: the holes, with their
//! counterbores, countersinks and depths; the bosses and shafts; the corners
//! that are rounded; and the rims of what is round otherwise.
//!
//! They are found by their walls and not by their rims. A rim is lost as
//! soon as its edge is rounded or chamfered, and the hole is there as before.
//! From the exact shape where there is one, whose round faces say what they
//! are, and otherwise from the mesh — so a hole is found whether a feature,
//! a boolean or an import made it.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

use kreate_math::{Bvh, DAffine3, DVec3, Ray, Vec3};
use kreate_mesh::MeshData;

use super::Part;

/// The most two facets of one round wall turn from each other: a wall of
/// eight sides turns 45° at each.
const COARSEST: f64 = 46.5 * std::f64::consts::PI / 180.0;
/// Under this two faces are one flat facet, cut in pieces.
const FLAT: f64 = 0.3 * std::f64::consts::PI / 180.0;

/// A round wall: a drum, or a cone where its two radii differ.
#[derive(Clone, Debug)]
pub(super) struct Wall {
    /// The part it is a wall of.
    part: usize,
    /// A point of the axis, and the way it goes, of length one.
    at: DVec3,
    axis: DVec3,
    /// Where along the axis from `at` it starts and ends, the lower first,
    /// and how far from the axis it is at each.
    along: [f64; 2],
    radii: [f64; 2],
    /// How far round it goes, in radians.
    turn: f64,
    /// The way its middle lies from the axis, for one that does not go all
    /// the way round.
    mid: DVec3,
    /// The part is outside it, as about a hole.
    hole: bool,
}

impl Wall {
    fn whole(&self) -> bool {
        self.turn > TAU - COARSEST
    }

    fn drum(&self) -> bool {
        (self.radii[0] - self.radii[1]).abs() <= self.radii[0].max(self.radii[1]) * 1e-3
    }

    fn widest(&self) -> f64 {
        self.radii[0].max(self.radii[1])
    }
}

/// A hole that is threaded, which its wall does not tell.
#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    /// Its mouth, in the world, and the way out of it.
    pub at: DVec3,
    pub out: DVec3,
    /// Its designation: `M6`.
    pub name: String,
    /// The hole it is cut in: how wide, and how deep, or nothing for one
    /// that goes through.
    pub drill: f64,
    pub depth: Option<f64>,
    /// Its body has patterns or mirrored copies of it: a hole like it in all
    /// but the thread is one of them.
    pub repeated: bool,
}

/// How a hole ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum End {
    Through,
    /// Its full width goes this deep from the surface it is drilled into.
    Blind(f64),
    /// No way in: a hollow. Or it is not known.
    Closed,
}

/// What a hole has at its mouth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mouth {
    /// Wider, and flat at the bottom: how wide and how deep.
    Bore { radius: f64, depth: f64 },
    /// Wider toward the surface: how wide there, and the angle between its
    /// sides.
    Sink { radius: f64, angle: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Hole {
        end: End,
        mouths: Vec<Mouth>,
        thread: Option<String>,
    },
    /// Round on the outside: a boss, a pin, a shaft's step.
    Boss,
    /// The rim of something round that is no drum: a cone's end, a cut ball.
    Rim,
    /// A rounded corner, or the end of a slot: how far round it goes, and the
    /// way its middle lies.
    Corner {
        turn: f64,
        mid: DVec3,
        /// There are others of its radius that go round a bend, and so are
        /// not to be counted.
        bends: bool,
    },
}

/// Something round in the parts, in the world.
#[derive(Clone, Debug)]
pub(super) struct Round {
    /// The axis' two ends.
    pub ends: [DVec3; 2],
    pub axis: DVec3,
    pub radius: f64,
    /// The widest it gets: a counterbore's radius.
    pub widest: f64,
    /// The part it is on; a tapped hole whose thread is cut does not say.
    pub part: Option<usize>,
    pub kind: Kind,
}

/// A mesh as this looks at it: placed in the world, with points that are one
/// point one number, and each edge with the faces on it.
pub(super) struct Skin {
    points: Vec<DVec3>,
    rings: Vec<Vec<u32>>,
    /// Each face's normal, as long as twice its area.
    areas: Vec<DVec3>,
    pub edges: BTreeMap<(u32, u32), Vec<u32>>,
}

impl Skin {
    pub fn of(mesh: &MeshData, place: &DAffine3) -> Skin {
        let mut ids: BTreeMap<[i64; 3], u32> = BTreeMap::new();
        let mut points: Vec<DVec3> = Vec::new();
        let welded: Vec<u32> = mesh
            .positions()
            .iter()
            .map(|p| {
                let w = place.transform_point3(p.as_dvec3());
                let key = [w.x, w.y, w.z].map(|c| (c * 1e6).round() as i64);
                *ids.entry(key).or_insert_with(|| {
                    points.push(w);
                    points.len() as u32 - 1
                })
            })
            .collect();
        // A mirrored part's faces wind the other way about.
        let flip = place.matrix3.determinant() < 0.0;
        let mut rings = Vec::with_capacity(mesh.num_faces() as usize);
        let mut areas = Vec::with_capacity(mesh.num_faces() as usize);
        let mut edges: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
        for f in 0..mesh.num_faces() {
            let ring: Vec<u32> = mesh
                .face_verts(f)
                .iter()
                .map(|v| welded[*v as usize])
                .collect();
            let first = points[ring[0] as usize];
            let mut area = DVec3::ZERO;
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                area += (points[a as usize] - first).cross(points[b as usize] - first);
                if a != b {
                    edges.entry((a.min(b), a.max(b))).or_default().push(f);
                }
            }
            rings.push(ring);
            areas.push(if flip { -area } else { area });
        }
        Skin {
            points,
            rings,
            areas,
            edges,
        }
    }

    pub fn point(&self, v: u32) -> DVec3 {
        self.points[v as usize]
    }

    /// The cosine of the angle one face turns from another.
    pub fn turn(&self, f: u32, g: u32) -> f64 {
        let normal = |f: u32| self.areas[f as usize].normalize_or_zero();
        normal(f).dot(normal(g))
    }

    /// The rims: closed runs of sharp or open edges, eight or more, that lie
    /// in a plane at one distance from their middle.
    fn rims(&self) -> Vec<Wall> {
        let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for ((a, b), faces) in &self.edges {
            // A drum's own facets, of eight sides or more, meet less sharply.
            let sharp = match faces.as_slice() {
                [_] => true,
                [f, g] => {
                    let n = self.areas[*f as usize].normalize_or_zero();
                    n.dot(self.areas[*g as usize].normalize_or_zero()) < 0.5
                }
                _ => false,
            };
            if sharp {
                next.entry(*a).or_default().push(*b);
                next.entry(*b).or_default().push(*a);
            }
        }
        let mut out = Vec::new();
        let mut used: BTreeSet<u32> = BTreeSet::new();
        for (&start, ways) in &next {
            if ways.len() != 2 || used.contains(&start) {
                continue;
            }
            let mut ring = vec![start];
            let (mut before, mut at) = (start, ways[0]);
            let closed = loop {
                if at == start {
                    break true;
                }
                let Some(w) = next.get(&at).filter(|w| w.len() == 2) else {
                    break false;
                };
                if ring.len() > self.points.len() {
                    break false;
                }
                ring.push(at);
                let on = if w[0] == before { w[1] } else { w[0] };
                before = at;
                at = on;
            };
            used.extend(ring.iter().copied());
            if !closed || ring.len() < 8 {
                continue;
            }
            let centre = ring.iter().map(|v| self.point(*v)).sum::<DVec3>() / ring.len() as f64;
            let (mut least, mut most, mut sum) = (f64::INFINITY, 0.0f64, 0.0);
            let mut axis = DVec3::ZERO;
            for i in 0..ring.len() {
                let a = self.point(ring[i]) - centre;
                let b = self.point(ring[(i + 1) % ring.len()]) - centre;
                least = least.min(a.length());
                most = most.max(a.length());
                sum += a.length();
                axis += a.cross(b);
            }
            let radius = sum / ring.len() as f64;
            let axis = axis.normalize_or_zero();
            let flat = ring
                .iter()
                .all(|v| (self.point(*v) - centre).dot(axis).abs() <= radius * 0.02);
            if radius < 1e-6 || most - least > radius * 0.02 || axis == DVec3::ZERO || !flat {
                continue;
            }
            out.push(Wall {
                part: 0,
                at: centre,
                axis,
                along: [0.0, 0.0],
                radii: [radius, radius],
                turn: TAU,
                mid: DVec3::ZERO,
                hole: false,
            });
        }
        out
    }

    /// The round walls, each from facets that meet along lines one way at one
    /// distance from an axis.
    fn walls(&self) -> Vec<Wall> {
        // The flat facets the faces make.
        let mut facet = Groups::new(self.rings.len());
        let turned = |f: u32, g: u32| {
            let (n, m) = (self.areas[f as usize], self.areas[g as usize]);
            n.cross(m).length().atan2(n.dot(m))
        };
        for faces in self.edges.values() {
            if let [f, g] = faces.as_slice() {
                if f != g && turned(*f, *g) <= FLAT {
                    facet.join(*f, *g);
                }
            }
        }
        let mut faces_of: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for f in 0..self.rings.len() as u32 {
            faces_of.entry(facet.of(f)).or_default().push(f);
        }
        let normal: BTreeMap<u32, DVec3> = faces_of
            .iter()
            .map(|(k, fs)| {
                let sum: DVec3 = fs.iter().map(|f| self.areas[*f as usize]).sum();
                (*k, sum.normalize_or_zero())
            })
            .collect();
        // Where two facets meet, with the edges they meet along.
        let mut meets: BTreeMap<(u32, u32), Vec<(u32, u32)>> = BTreeMap::new();
        let mut beside: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        for (edge, faces) in &self.edges {
            let [f, g] = faces.as_slice() else { continue };
            let (f, g) = (facet.of(*f), facet.of(*g));
            if f != g {
                meets.entry((f.min(g), f.max(g))).or_default().push(*edge);
                beside.entry(f).or_default().insert(g);
                beside.entry(g).or_default().insert(f);
            }
        }

        /// Two facets of a wall, and the circle that their far sides and the
        /// line between them lie on.
        struct Hinge {
            facets: [u32; 2],
            line: DVec3,
            centre: DVec3,
            radius: f64,
            hole: bool,
            /// Points of the line, and the far side of each facet.
            points: Vec<DVec3>,
            far: [DVec3; 2],
        }
        let mut hinges: Vec<Hinge> = Vec::new();
        for ((f, g), edges) in &meets {
            let (n, m) = (normal[f], normal[g]);
            let turn = n.cross(m).length().atan2(n.dot(m));
            if !(FLAT..=COARSEST).contains(&turn) {
                continue;
            }
            let longest = edges
                .iter()
                .map(|(a, b)| self.point(*b) - self.point(*a))
                .max_by(|p, q| p.length_squared().total_cmp(&q.length_squared()));
            let Some(line) = longest.and_then(DVec3::try_normalize) else {
                continue;
            };
            let at = self.point(edges[0].0);
            // The farthest a facet goes from the line, square to it.
            let far = |k: &u32| {
                faces_of[k]
                    .iter()
                    .flat_map(|f| &self.rings[*f as usize])
                    .map(|v| {
                        let d = self.point(*v) - at;
                        d - line * d.dot(line)
                    })
                    .max_by(|p, q| p.length_squared().total_cmp(&q.length_squared()))
                    .unwrap_or(DVec3::ZERO)
            };
            let (p, q) = (far(f), far(g));
            // The circle through the line and both far sides, all three seen
            // along the line.
            let w = p.cross(q);
            let d = 2.0 * w.length_squared();
            if d <= 0.0 {
                continue;
            }
            let c = (q.length_squared() * w.cross(p) + p.length_squared() * q.cross(w)) / d;
            let radius = c.length();
            let least = p.length().min(q.length());
            // A circle that turns further at its facets than they do is not
            // theirs.
            if !radius.is_finite() || least < 1e-7 || p.length().max(q.length()) > radius * 0.85 {
                continue;
            }
            hinges.push(Hinge {
                facets: [*f, *g],
                line,
                centre: at + c,
                radius,
                hole: q.dot(n) > 0.0,
                points: edges
                    .iter()
                    .flat_map(|(a, b)| [self.point(*a), self.point(*b)])
                    .collect(),
                far: [at + p, at + q],
            });
        }
        // Hinges of one facet and one circle are one wall's.
        let mut wall = Groups::new(hinges.len());
        let mut on: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (i, h) in hinges.iter().enumerate() {
            for f in h.facets {
                on.entry(f).or_default().push(i as u32);
            }
        }
        for list in on.values_mut() {
            list.sort_by(|a, b| {
                hinges[*a as usize]
                    .radius
                    .total_cmp(&hinges[*b as usize].radius)
            });
            for (k, a) in list.iter().enumerate() {
                let h = &hinges[*a as usize];
                for b in list[k + 1..].iter().take(200) {
                    let o = &hinges[*b as usize];
                    if o.radius > h.radius * 1.04 {
                        break;
                    }
                    let apart = o.centre - h.centre;
                    let apart = (apart - h.line * apart.dot(h.line)).length();
                    if h.hole == o.hole
                        && h.line.cross(o.line).length() < 0.005
                        && apart < h.radius * 0.05
                    {
                        wall.join(*a, *b);
                    }
                }
            }
        }
        let mut of_wall: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for i in 0..hinges.len() as u32 {
            of_wall.entry(wall.of(i)).or_default().push(i);
        }
        let mut out = Vec::new();
        for list in of_wall.values() {
            if list.len() < 2 {
                continue;
            }
            let mine: Vec<&Hinge> = list.iter().map(|i| &hinges[*i as usize]).collect();
            let first = mine[0].line;
            let axis = mine
                .iter()
                .map(|h| {
                    if h.line.dot(first) < 0.0 {
                        -h.line
                    } else {
                        h.line
                    }
                })
                .sum::<DVec3>()
                .normalize_or_zero();
            // The lines about a ring's rounded edge lean to its axis, if by
            // little where that begins.
            if mine.iter().any(|h| h.line.cross(axis).length() > 0.01) {
                continue;
            }
            let points: Vec<DVec3> = mine.iter().flat_map(|h| h.points.iter().copied()).collect();
            let Some((centre, radius)) = circle_about(&points, axis) else {
                continue;
            };
            let round = |p: DVec3| {
                let d = p - centre;
                d - axis * d.dot(axis)
            };
            let slack = (radius * 0.002).max(3e-6);
            if points
                .iter()
                .any(|p| (round(*p).length() - radius).abs() > slack)
            {
                continue;
            }
            // How far round: where its lines are, and the far sides of the
            // facets at its ends that lie on it too.
            let x = round(points[0]).normalize_or_zero();
            let y = axis.cross(x);
            let mut angles: Vec<f64> = mine
                .iter()
                .flat_map(|h| [h.points[0], h.far[0], h.far[1]])
                .map(round)
                .filter(|d| (d.length() - radius).abs() <= slack)
                .map(|d| d.dot(y).atan2(d.dot(x)))
                .collect();
            angles.sort_by(f64::total_cmp);
            angles.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
            let (mut gap, mut after) = (0.0, 0.0);
            for (i, a) in angles.iter().enumerate() {
                let next = angles
                    .get(i + 1)
                    .copied()
                    .unwrap_or(angles.first().copied().unwrap_or(0.0) + TAU);
                if next - a > gap {
                    (gap, after) = (next - a, next);
                }
            }
            let whole = gap <= COARSEST;
            if whole && angles.len() < 8 {
                continue;
            }
            let turn = if whole { TAU } else { TAU - gap };
            let middle = after + turn * 0.5;
            let (lo, hi) = span(points.iter().map(|p| (*p - centre).dot(axis)));
            if hi - lo < 1e-7 {
                continue;
            }
            let hole = mine[0].hole;
            out.push(Wall {
                part: 0,
                at: centre,
                axis,
                along: [lo, hi],
                radii: [radius, radius],
                turn,
                mid: x * middle.cos() + y * middle.sin(),
                hole,
            });
            if !whole {
                continue;
            }
            // The cones that go on from it: a countersink, a drill's point, a
            // chamfer. Facets with two of their sides on circles of this axis.
            let mine: BTreeSet<u32> = mine.iter().flat_map(|h| h.facets).collect();
            let mut cones: BTreeMap<[i64; 4], (usize, [f64; 4])> = BTreeMap::new();
            let near = (radius * 0.01).max(4e-6);
            for f in mine
                .iter()
                .filter_map(|f| beside.get(f))
                .flatten()
                .filter(|f| !mine.contains(f))
                .collect::<BTreeSet<_>>()
            {
                let sides: Vec<(f64, f64)> = faces_of[f]
                    .iter()
                    .flat_map(|f| &self.rings[*f as usize])
                    .map(|v| {
                        let p = self.point(*v);
                        ((p - centre).dot(axis), round(p).length())
                    })
                    .collect();
                let (lo, hi) = span(sides.iter().map(|s| s.0));
                if hi - lo < near {
                    continue;
                }
                let at = |z: f64| {
                    let r: Vec<f64> = sides
                        .iter()
                        .filter(|s| (s.0 - z).abs() < near)
                        .map(|s| s.1)
                        .collect();
                    let (a, b) = span(r.iter().copied());
                    (b - a < near).then_some((a + b) * 0.5)
                };
                let (Some(a), Some(b)) = (at(lo), at(hi)) else {
                    continue;
                };
                let two = sides
                    .iter()
                    .all(|s| (s.0 - lo).abs() < near || (s.0 - hi).abs() < near);
                if !two || (a - b).abs() < near {
                    continue;
                }
                let key = [lo, hi, a, b].map(|v| (v / (near * 4.0)).round() as i64);
                cones.entry(key).or_insert((0, [lo, hi, a, b])).0 += 1;
            }
            for (count, [lo, hi, a, b]) in cones.into_values() {
                if count < 6 {
                    continue;
                }
                out.push(Wall {
                    part: 0,
                    at: centre,
                    axis,
                    along: [lo, hi],
                    radii: [a, b],
                    turn: TAU,
                    mid: DVec3::ZERO,
                    hole,
                });
            }
        }
        out
    }
}

/// The least and the most of some numbers.
fn span(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    })
}

/// The circle nearest some points as they are seen along an axis: its middle,
/// at the height of the points' middle, and its radius.
fn circle_about(points: &[DVec3], axis: DVec3) -> Option<(DVec3, f64)> {
    let middle = points.iter().copied().sum::<DVec3>() / points.len().max(1) as f64;
    let x = axis.any_orthonormal_vector();
    let y = axis.cross(x);
    let flat: Vec<(f64, f64)> = points
        .iter()
        .map(|p| ((*p - middle).dot(x), (*p - middle).dot(y)))
        .collect();
    // x² + y² = 2ax + 2by + c, by least squares about the middle.
    let (mut xx, mut xy, mut yy, mut xz, mut yz, mut z) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for (u, v) in &flat {
        let s = u * u + v * v;
        xx += u * u;
        xy += u * v;
        yy += v * v;
        xz += u * s;
        yz += v * s;
        z += s;
    }
    let det = xx * yy - xy * xy;
    if det <= (xx + yy).powi(2) * 1e-12 {
        return None;
    }
    let a = (xz * yy - yz * xy) / det * 0.5;
    let b = (yz * xx - xz * xy) / det * 0.5;
    let radius = (z / flat.len() as f64 + a * a + b * b).sqrt();
    (radius.is_finite() && radius > 1e-6).then_some((middle + x * a + y * b, radius))
}

/// What belongs together, joined two by two.
struct Groups(Vec<u32>);

impl Groups {
    fn new(n: usize) -> Self {
        Groups((0..n as u32).collect())
    }

    fn of(&mut self, mut i: u32) -> u32 {
        while self.0[i as usize] != i {
            let up = self.0[self.0[i as usize] as usize];
            self.0[i as usize] = up;
            i = up;
        }
        i
    }

    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.of(a), self.of(b));
        self.0[a.max(b) as usize] = a.min(b);
    }
}

/// A part to feel about in: which of its faces a line meets first.
struct Solid {
    middle: DVec3,
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    tree: Bvh,
}

impl Solid {
    fn of(mesh: &MeshData, place: &DAffine3) -> Solid {
        let world: Vec<DVec3> = mesh
            .positions()
            .iter()
            .map(|p| place.transform_point3(p.as_dvec3()))
            .collect();
        let middle = world.iter().copied().sum::<DVec3>() / world.len().max(1) as f64;
        let points: Vec<Vec3> = world.iter().map(|p| (*p - middle).as_vec3()).collect();
        let triangles = mesh.triangulate().indices.as_chunks::<3>().0.to_vec();
        let tree = Bvh::build(&points, &triangles);
        Solid {
            middle,
            points,
            triangles,
            tree,
        }
    }

    /// How far it is from a point to the part, one way.
    fn far(&self, from: DVec3, way: DVec3) -> Option<f64> {
        let ray = Ray::new((from - self.middle).as_vec3(), way.as_vec3());
        self.tree
            .raycast(&self.points, &self.triangles, &ray, f32::MAX)
            .map(|h| f64::from(h.t))
    }
}

/// The most faces a part is felt over: past it, it is a scan or a model of
/// something grown, and has no drilled holes to look for.
const MOST_FACES: u32 = 600_000;

/// The round walls an exact shape says it has.
fn told(shape: &kreate_occt::Shape) -> Vec<Wall> {
    let wall = |b: kreate_occt::Barrel| {
        let axis = DVec3::from(b.axis).try_normalize()?;
        let (mut along, mut radii) = (b.along, b.radii);
        if along[0] > along[1] {
            along.swap(0, 1);
            radii.swap(0, 1);
        }
        Some(Wall {
            part: 0,
            at: b.at.into(),
            axis,
            along,
            radii,
            turn: b.turn,
            mid: b.mid.into(),
            hole: b.hole,
        })
    };
    shape.barrels().into_iter().filter_map(wall).collect()
}

/// Everything round in the parts; `threads` are the holes known to be tapped.
pub(super) fn find(parts: &[Part], threads: &[Thread]) -> Vec<Round> {
    use rayon::prelude::*;
    let met: Vec<(Vec<Wall>, Vec<Wall>)> = parts
        .par_iter()
        .enumerate()
        .map(|(i, part)| {
            if part.mesh.num_faces() > MOST_FACES {
                return Default::default();
            }
            let skin = Skin::of(part.mesh, &part.place);
            let mut walls = match part.solid {
                Some(solid) => told(solid),
                None => skin.walls(),
            };
            for w in &mut walls {
                w.part = i;
            }
            let mut rims = skin.rims();
            for r in &mut rims {
                r.part = i;
            }
            (walls, rims)
        })
        .collect();
    let mut walls = Vec::new();
    let mut rims = Vec::new();
    for (w, r) in met {
        walls.extend(w);
        rims.extend(r);
    }
    halves_joined(&mut walls);
    let mut out = holes(parts, &walls, threads);
    bosses(&walls, &mut out);
    corners(&walls, &mut out);
    rims_left(&walls, rims, &mut out);
    out
}

/// Whether two walls go round one axis.
fn one_axis(a: &Wall, b: &Wall) -> bool {
    let apart = b.at - a.at;
    let r = a.widest().min(b.widest());
    a.axis.cross(b.axis).length() < 2e-3
        && (apart - a.axis * apart.dot(a.axis)).length() < (r * 0.02).max(5e-6)
}

/// A drum in pieces — two half turns, as many a modeller writes one, or one
/// cut by a slot along it — is one drum.
fn halves_joined(walls: &mut Vec<Wall>) {
    let mut i = 0;
    while i < walls.len() {
        let mut j = i + 1;
        while j < walls.len() {
            let (a, b) = (&walls[i], &walls[j]);
            let same = !a.whole()
                && !b.whole()
                && a.hole == b.hole
                && a.part == b.part
                && one_axis(a, b)
                && {
                    let [lo, hi] = on_axis_of(a, b);
                    let slack = a.widest() * 0.01 + 1e-6;
                    let flipped = a.axis.dot(b.axis) < 0.0;
                    let r = if flipped {
                        [b.radii[1], b.radii[0]]
                    } else {
                        b.radii
                    };
                    (lo - a.along[0]).abs() < slack
                        && (hi - a.along[1]).abs() < slack
                        && (r[0] - a.radii[0]).abs() < slack
                        && (r[1] - a.radii[1]).abs() < slack
                };
            if same && a.turn + b.turn > TAU - COARSEST {
                walls[i].turn = TAU;
                walls.remove(j);
                break;
            }
            j += 1;
        }
        i += 1;
    }
}

/// Where a wall starts and ends along another's axis, from that one's point.
fn on_axis_of(a: &Wall, b: &Wall) -> [f64; 2] {
    let at = (b.at - a.at).dot(a.axis);
    let s = b.axis.dot(a.axis).signum();
    let (p, q) = (at + s * b.along[0], at + s * b.along[1]);
    [p.min(q), p.max(q)]
}

/// The holes: walls about one axis, one going on where another ends.
fn holes(parts: &[Part], walls: &[Wall], threads: &[Thread]) -> Vec<Round> {
    let mut solids: BTreeMap<usize, Solid> = BTreeMap::new();
    let inside: Vec<&Wall> = walls.iter().filter(|w| w.hole && w.whole()).collect();
    let mut taken = vec![false; inside.len()];
    let mut out = Vec::new();
    // The tapped ones first, which say themselves what they are. A thread
    // that is cut leaves no round wall at all.
    for t in threads {
        let Some(axis) = t.out.try_normalize() else {
            continue;
        };
        let radius = t.drill * 0.5;
        let deep = t.depth.unwrap_or(0.0);
        let mut part = None;
        for (i, w) in inside.iter().enumerate() {
            let apart = t.at - w.at;
            let off = (apart - w.axis * apart.dot(w.axis)).length();
            if w.axis.cross(axis).length() < 2e-3
                && off < radius * 0.1
                && w.widest() < radius * 1.6
                && (w.at + w.axis * w.along[1] - t.at).dot(axis).abs()
                    < deep + (w.along[1] - w.along[0]) + radius * 4.0
            {
                taken[i] = true;
                part = Some(w.part);
            }
        }
        out.push(Round {
            ends: [t.at - axis * deep, t.at],
            axis,
            radius,
            widest: radius,
            part,
            kind: Kind::Hole {
                end: t.depth.map_or(End::Through, End::Blind),
                mouths: Vec::new(),
                thread: Some(t.name.clone()),
            },
        });
    }
    for i in 0..inside.len() {
        if taken[i] || !inside[i].drum() {
            continue;
        }
        let a = inside[i];
        let mut stack = vec![(i, a.along, a.radii)];
        taken[i] = true;
        let (mut lo, mut hi) = (a.along[0], a.along[1]);
        loop {
            let before = stack.len();
            for (j, b) in inside.iter().enumerate() {
                if taken[j] || a.part != b.part || !one_axis(a, b) {
                    continue;
                }
                let along = on_axis_of(a, b);
                // Its rounded edge may lie between one wall and the next.
                let gap = a.widest().max(b.widest()) * 0.6 + 1e-6;
                if along[0] > hi + gap || along[1] < lo - gap {
                    continue;
                }
                let radii = if a.axis.dot(b.axis) < 0.0 {
                    [b.radii[1], b.radii[0]]
                } else {
                    b.radii
                };
                taken[j] = true;
                stack.push((j, along, radii));
                lo = lo.min(along[0]);
                hi = hi.max(along[1]);
            }
            if stack.len() == before {
                break;
            }
        }
        // The hole proper is the narrowest drum of them.
        let Some(&(_, along, [radius, _])) = stack
            .iter()
            .filter(|(j, ..)| inside[*j].drum())
            .min_by(|p, q| p.2[0].total_cmp(&q.2[0]))
        else {
            continue;
        };
        let middle = a.at + a.axis * ((along[0] + along[1]) * 0.5);
        let part = &parts[a.part];
        let solid = &*solids
            .entry(a.part)
            .or_insert_with(|| Solid::of(part.mesh, &part.place));
        // Whether there is a bottom each way: met beside the axis, no
        // farther past the end than a round or pointed bottom goes.
        let shut = |up: bool| {
            let way = if up { a.axis } else { -a.axis };
            let end = if up { hi } else { -lo };
            let start = (along[0] + along[1]) * 0.5 * if up { 1.0 } else { -1.0 };
            let x = a.axis.any_orthonormal_vector();
            let y = a.axis.cross(x);
            (0..3)
                .filter(|k| {
                    let turn = f64::from(*k) * TAU / 3.0 + 0.4;
                    let beside = (x * turn.cos() + y * turn.sin()) * radius * 0.35;
                    solid
                        .far(middle + beside, way)
                        .is_some_and(|t| start + t < end + radius * 1.05)
                })
                .count()
                >= 2
        };
        let (up, down) = (!shut(true), !shut(false));
        // From here on, up is out of the hole.
        let widest_at = |up: bool| {
            stack
                .iter()
                .filter(|(_, al, _)| {
                    if up {
                        al[1] > hi - 1e-6
                    } else {
                        al[0] < lo + 1e-6
                    }
                })
                .map(|(.., r)| r[0].max(r[1]))
                .fold(0.0, f64::max)
        };
        let flip = match (up, down) {
            (true, false) => false,
            (false, true) => true,
            _ => widest_at(false) > widest_at(true) * 1.001,
        };
        let axis = if flip { -a.axis } else { a.axis };
        let turned = |[p, q]: [f64; 2], r: [f64; 2]| {
            if flip {
                ([-q, -p], [r[1], r[0]])
            } else {
                ([p, q], r)
            }
        };
        let (along, _) = turned(along, [radius, radius]);
        let (lo, hi) = if flip { (-hi, -lo) } else { (lo, hi) };
        // The surface it is drilled into, past an edge that is rounded.
        let surface = |edge: f64, radius: f64, way: f64| {
            level(solid, a.at, axis * way, edge * way, radius) * way
        };
        let mut mouths = Vec::new();
        let mut widest = radius;
        for (j, al, r) in &stack {
            let (al, r) = turned(*al, *r);
            let w = r[0].max(r[1]);
            if w <= radius * 1.02 {
                continue;
            }
            let upward = (al[0] + al[1]) * 0.5 > (along[0] + along[1]) * 0.5;
            if inside[*j].drum() {
                let depth = if upward {
                    surface(hi, widest_at(!flip), 1.0) - al[0]
                } else {
                    al[1] - surface(lo, widest_at(flip), -1.0)
                };
                widest = widest.max(w);
                mouths.push(Mouth::Bore { radius: w, depth });
            } else if w >= radius * 1.5 && r[0].min(r[1]) > radius * 0.5 {
                // A narrower one is an edge broken, not a seat for a screw.
                let angle = 2.0 * ((r[0] - r[1]).abs() / (al[1] - al[0]).max(1e-9)).atan();
                widest = widest.max(w);
                mouths.push(Mouth::Sink { radius: w, angle });
            }
        }
        let wide = |m: &Mouth| match m {
            Mouth::Bore { radius, .. } | Mouth::Sink { radius, .. } => *radius,
        };
        mouths.sort_by(|a, b| wide(a).total_cmp(&wide(b)));
        let end = match (up, down) {
            (true, true) => End::Through,
            (false, false) => End::Closed,
            _ => End::Blind(surface(hi, widest_at(!flip), 1.0) - along[0]),
        };
        out.push(Round {
            ends: [a.at + axis * lo, a.at + axis * hi],
            axis,
            radius,
            widest,
            part: Some(a.part),
            kind: Kind::Hole {
                end,
                mouths,
                thread: None,
            },
        });
    }
    // The copies of a tapped hole are tapped.
    for t in threads.iter().filter(|t| t.repeated) {
        for r in &mut out {
            let same = (r.radius - t.drill * 0.5).abs() < t.drill * 0.005;
            if let Kind::Hole { end, thread, .. } = &mut r.kind {
                if same && thread.is_none() && (*end == End::Through) == t.depth.is_none() {
                    *thread = Some(t.name.clone());
                    if let Some(depth) = t.depth {
                        *end = End::Blind(depth);
                    }
                }
            }
        }
    }
    out
}

/// How high the surface about a hole's mouth is, along `out` from `at`, whose
/// wall ends at `edge`: there, or past the rounding or the chamfer that
/// breaks the edge, where it is level again on most sides.
fn level(solid: &Solid, at: DVec3, out: DVec3, edge: f64, radius: f64) -> f64 {
    let x = out.any_orthonormal_vector();
    let y = out.cross(x);
    let start = edge - radius * 0.05 - 1e-6;
    let mut found: Vec<f64> = Vec::new();
    for k in 0..4 {
        let turn = f64::from(k) * TAU / 4.0 + 0.3;
        let way = x * turn.cos() + y * turn.sin();
        let mut before: Option<f64> = None;
        let mut step = radius * 0.06;
        let mut from = radius * 1.01 + 2e-6;
        for _ in 0..16 {
            let Some(t) = solid.far(at + out * start + way * from, out) else {
                break;
            };
            let high = start + t;
            if let Some(b) = before {
                if high < b - 1e-6 {
                    break;
                }
                if high - b < radius * 1e-3 + 1e-6 {
                    found.push(high);
                    break;
                }
            }
            before = Some(high);
            from += step;
            step *= 1.3;
        }
    }
    found.sort_by(f64::total_cmp);
    match found.len() {
        0 | 1 => edge,
        n => {
            let (lo, mid) = (found[0], found[n / 2]);
            // A slope gives a height on each side, and none is the surface's.
            if found[n - 1] - lo < radius * 0.02 + 2e-6 && mid > edge {
                mid
            } else {
                edge
            }
        }
    }
}

/// What is round on the outside, once for each width along an axis.
fn bosses(walls: &[Wall], out: &mut Vec<Round>) {
    let mut seen: Vec<(&Wall, usize)> = Vec::new();
    for w in walls.iter().filter(|w| !w.hole && w.whole() && w.drum()) {
        let r = w.radii[0];
        let same = seen.iter().find(|(o, _)| {
            o.part == w.part && (o.radii[0] - r).abs() < r * 1e-3 + 1e-6 && one_axis(o, w)
        });
        let ends = w.along.map(|z| w.at + w.axis * z);
        if let Some((_, at)) = same {
            // The same step again farther on: one drum with a groove in it.
            let round = &mut out[*at];
            let zs = round
                .ends
                .iter()
                .chain(&ends)
                .map(|p| (*p - w.at).dot(w.axis));
            let (lo, hi) = span(zs);
            round.ends = [w.at + w.axis * lo, w.at + w.axis * hi];
            continue;
        }
        seen.push((w, out.len()));
        out.push(Round {
            ends,
            axis: w.axis,
            radius: r,
            widest: r,
            part: Some(w.part),
            kind: Kind::Boss,
        });
    }
}

/// The rounded corners and the ends of slots.
fn corners(walls: &[Wall], out: &mut Vec<Round>) {
    let parts: Vec<&Wall> = walls
        .iter()
        .filter(|w| !w.whole() && w.drum() && (1.0..=3.5).contains(&w.turn))
        .collect();
    // A rounded edge that goes round a bend is, in a mesh, one short piece
    // after another, each leaning a little from the last: where one ends the
    // next begins.
    let ends = |w: &Wall| w.along.map(|z| w.at + w.axis * z);
    let key = |p: DVec3, by: [i64; 3]| {
        let c = (p * 2e4).round();
        [c.x as i64 + by[0], c.y as i64 + by[1], c.z as i64 + by[2]]
    };
    let mut at: BTreeMap<[i64; 3], Vec<usize>> = BTreeMap::new();
    for (i, w) in parts.iter().enumerate() {
        for p in ends(w) {
            at.entry(key(p, [0; 3])).or_default().push(i);
        }
    }
    let bent = |i: usize| {
        let w = parts[i];
        ends(w).into_iter().any(|p| {
            (0..27).any(|n| {
                let by = [n % 3 - 1, n / 3 % 3 - 1, n / 9 - 1];
                at.get(&key(p, by)).into_iter().flatten().any(|j| {
                    let o = parts[*j];
                    let lean = w.axis.cross(o.axis).length();
                    *j != i
                        && lean > 1e-3
                        && lean < 0.75
                        && (o.radii[0] - w.radii[0]).abs() < w.radii[0] * 0.02
                        && ends(o)
                            .iter()
                            .any(|q| q.distance(p) < w.radii[0] * 0.02 + 5e-6)
                })
            })
        })
    };
    let bent: Vec<bool> = (0..parts.len()).map(bent).collect();
    let rings: Vec<f64> = (0..parts.len())
        .filter(|i| bent[*i])
        .map(|i| parts[i].radii[0])
        .collect();
    for (w, _) in parts.iter().zip(&bent).filter(|(_, bent)| !**bent) {
        let r = w.radii[0];
        let bends = rings.iter().any(|v| (v - r).abs() < r * 0.02);
        out.push(Round {
            ends: w.along.map(|z| w.at + w.axis * z),
            axis: w.axis,
            radius: w.radii[0],
            widest: w.radii[0],
            part: Some(w.part),
            kind: Kind::Corner {
                turn: w.turn,
                mid: w.mid,
                bends,
            },
        });
    }
}

/// The rims that no wall found accounts for: those of a cone, of a cut ball,
/// of a plate with no thickness.
fn rims_left(walls: &[Wall], rims: Vec<Wall>, out: &mut Vec<Round>) {
    for rim in rims {
        let r = rim.radii[0];
        let told = walls.iter().filter(|w| w.whole()).any(|w| {
            if !one_axis(w, &rim) {
                return false;
            }
            let z = on_axis_of(w, &rim)[0];
            let near = w.widest().max(r) * 0.5;
            z > w.along[0] - near && z < w.along[1] + near
        });
        if !told {
            out.push(Round {
                ends: [rim.at, rim.at],
                axis: rim.axis,
                radius: r,
                widest: r,
                part: Some(rim.part),
                kind: Kind::Rim,
            });
        }
    }
}
