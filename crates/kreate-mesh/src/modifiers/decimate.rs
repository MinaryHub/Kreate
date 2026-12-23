//! The decimate modifier: fewer triangles, the shape kept — edges collapsed
//! cheapest first, the cost of each the squared distance its new vertex
//! would stand from the planes of the faces it had (Garland and Heckbert's
//! quadric error metric). A scan or a sculpt brought down to what a game
//! or a web page can carry.
//!
//! An open border, a UV seam and the line between two materials are held by
//! planes of their own, standing on them: the planes of the faces say nothing
//! against an edge moving *within* the surface, and a flat sheet's outline
//! would be eaten away for nothing.

use kreate_math::{DVec3, Vec2, Vec3, Vec4};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use crate::attribute::{names, AttrData, Domain};
use crate::MeshData;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecimateParams {
    /// The share of the triangles kept, 0 to 1.
    pub ratio: f32,
}

impl Default for DecimateParams {
    fn default() -> Self {
        Self { ratio: 0.5 }
    }
}

/// A symmetric 4 × 4 quadric, the upper triangle.
#[derive(Clone, Copy, Debug, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: DVec3, d: f64) -> Self {
        let (a, b, c) = (n.x, n.y, n.z);
        Self([
            a * a,
            a * b,
            a * c,
            a * d,
            b * b,
            b * c,
            b * d,
            c * c,
            c * d,
            d * d,
        ])
    }

    fn add(&mut self, other: &Quadric) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a += b;
        }
    }

    fn scaled(mut self, by: f64) -> Self {
        for q in &mut self.0 {
            *q *= by;
        }
        self
    }

    fn cost(&self, v: DVec3) -> f64 {
        let q = &self.0;
        let (x, y, z) = (v.x, v.y, v.z);
        q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate {
    cost: f64,
    a: u32,
    b: u32,
    at: Vec3,
    /// How far along from `a` to `b` that is, for what the vertices carry.
    t: f32,
    /// How many collapses each end had taken when this was costed: a
    /// candidate costed before either end moved is of a place and a quadric
    /// that are no longer there.
    stamps: [u32; 2],
}

impl Eq for Candidate {}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        // The heap pops the largest: reversed, so the cheapest comes first.
        other
            .cost
            .partial_cmp(&self.cost)
            .unwrap_or(Ordering::Equal)
    }
}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// How much more a border, a seam or a material's edge weighs than the
/// surface: enough that it only gives way when nothing else is left to.
const LINE_WEIGHT: f64 = 1000.0;

/// A layer on its way through the collapses, one value per vertex or per
/// triangle corner. Numbers are kept apart as floats, to be blended when what
/// they are on moves; the rest go where their element goes.
struct Carried {
    name: Box<str>,
    data: AttrData,
    /// Numbers per element, 0 where the layer has none.
    width: usize,
    values: Vec<f32>,
}

impl Carried {
    fn new(name: &str, data: AttrData) -> Self {
        let (width, values) = match &data {
            AttrData::F32(v) => (1, v.to_vec()),
            AttrData::F32x2(v) => (2, v.iter().flat_map(|v| v.to_array()).collect()),
            AttrData::F32x3(v) => (3, v.iter().flat_map(|v| v.to_array()).collect()),
            AttrData::F32x4(v) => (4, v.iter().flat_map(|v| v.to_array()).collect()),
            AttrData::U8x4(v) => (4, v.iter().flatten().map(|c| *c as f32).collect()),
            AttrData::I32(_) | AttrData::Bool(_) => (0, Vec::new()),
        };
        Self {
            name: name.into(),
            data,
            width,
            values,
        }
    }

    fn at(&self, i: usize) -> [f32; 4] {
        let mut out = [0.0; 4];
        let start = i * self.width;
        out[..self.width].copy_from_slice(&self.values[start..start + self.width]);
        out
    }

    fn set(&mut self, i: usize, value: [f32; 4]) {
        let start = i * self.width;
        self.values[start..start + self.width].copy_from_slice(&value[..self.width]);
    }

    /// The layer again, its elements in `order`.
    fn finish(self, order: &[u32]) -> AttrData {
        let v = &self.values;
        let whole = match &self.data {
            AttrData::F32(_) => AttrData::F32(Arc::new(self.values)),
            AttrData::F32x2(_) => AttrData::F32x2(Arc::new(
                v.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| Vec2::from_array(*c))
                    .collect(),
            )),
            AttrData::F32x3(_) => {
                let unit = &*self.name == names::CUSTOM_NORMAL;
                let vector = |c: &[f32; 3]| {
                    let v = Vec3::from_array(*c);
                    if unit {
                        v.normalize_or_zero()
                    } else {
                        v
                    }
                };
                AttrData::F32x3(Arc::new(v.as_chunks::<3>().0.iter().map(vector).collect()))
            }
            AttrData::F32x4(_) => AttrData::F32x4(Arc::new(
                v.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| Vec4::from_array(*c))
                    .collect(),
            )),
            AttrData::U8x4(_) => AttrData::U8x4(Arc::new(
                v.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| c.map(|n| n.round().clamp(0.0, 255.0) as u8))
                    .collect(),
            )),
            AttrData::I32(_) | AttrData::Bool(_) => self.data,
        };
        whole.gather(order)
    }
}

fn blend(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

fn alike(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= 1e-5)
}

/// The layers of `domain` a decimation keeps: every one but the selection,
/// which is of vertices and faces that are gone, and the positions, which it
/// works out itself.
fn kept(input: &MeshData, domain: Domain) -> impl Iterator<Item = &crate::attribute::Layer> {
    input
        .attributes()
        .iter_domain(domain)
        .filter(|l| !names::is_selection(&l.name) && &*l.name != names::POSITION)
}

/// `input` with about `ratio` of its triangles left.
///
/// Triangulated first; what comes out is triangles. A collapse that would
/// turn a triangle inside out is passed over, which keeps the surface from
/// folding on itself.
pub fn decimate(input: &MeshData, params: &DecimateParams) -> MeshData {
    let ratio = params.ratio.clamp(0.0, 1.0);
    if input.is_empty() || !ratio.is_finite() || ratio >= 1.0 {
        return input.clone();
    }
    let tri = input.triangulate_corners();
    let corner_verts = input.corner_verts();
    let (tri_corners_slice, _) = tri.corners.as_chunks::<3>();
    let mut pos: Vec<Vec3> = input.positions().to_vec();
    let mut tris: Vec<[u32; 3]> = tri_corners_slice
        .iter()
        .map(|c| {
            [
                corner_verts[c[0] as usize],
                corner_verts[c[1] as usize],
                corner_verts[c[2] as usize],
            ]
        })
        .collect();
    let tri_corners: Vec<[u32; 3]> = tri_corners_slice.to_vec();
    let tri_faces: &[u32] = &tri.tri_to_face;
    let mut alive = vec![true; tris.len()];
    let target = ((tris.len() as f32 * ratio).round() as usize).max(2);
    let mut live = tris.len();
    if live <= target {
        return input.clone();
    }

    // The quadric at each vertex: the planes of its triangles.
    let mut quadrics = vec![Quadric::default(); pos.len()];
    for t in &tris {
        let (a, b, c) = (
            pos[t[0] as usize].as_dvec3(),
            pos[t[1] as usize].as_dvec3(),
            pos[t[2] as usize].as_dvec3(),
        );
        let n = (b - a).cross(c - a);
        let len = n.length();
        if len < 1e-18 {
            continue;
        }
        let n = n / len;
        let q = Quadric::plane(n, -n.dot(a));
        for v in t {
            quadrics[*v as usize].add(&q);
        }
    }
    // What each vertex and each triangle corner carries.
    let mut on_verts: Vec<Carried> = kept(input, Domain::Point)
        .map(|l| Carried::new(&l.name, l.data.clone()))
        .collect();
    let flat_corners: Vec<u32> = tri_corners.iter().flatten().copied().collect();
    let mut on_corners: Vec<Carried> = kept(input, Domain::Corner)
        .map(|l| Carried::new(&l.name, l.data.gather(&flat_corners)))
        .collect();

    // The lines that hold: an edge on one triangle, between two materials, or
    // where the texture is cut. On each stands a plane square to the surface,
    // so a vertex may still move along the line but not off it.
    let mut sides: Vec<((u32, u32), u32, u32)> = Vec::with_capacity(tris.len() * 3);
    for (i, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            sides.push(((a.min(b), a.max(b)), i as u32, k as u32));
        }
    }
    sides.sort_unstable();
    let materials = input.attributes().get_i32(names::MATERIAL_INDEX);
    let seams: HashSet<(u32, u32)> = input
        .attributes()
        .get_bool(names::SEAM)
        .into_iter()
        .flat_map(|seam| input.edges().iter().zip(seam))
        .filter(|(_, seam)| **seam)
        .map(|([a, b], _)| (*a.min(b), *a.max(b)))
        .collect();
    for edge in sides.chunk_by(|x, y| x.0 == y.0) {
        let ends = edge[0].0;
        // The two corners a triangle has on this edge, in its ends' order.
        let corners = |(_, t, k): &((u32, u32), u32, u32)| {
            let (i, j) = (t * 3 + k, t * 3 + (k + 1) % 3);
            if tris[*t as usize][*k as usize] == ends.0 {
                [i, j]
            } else {
                [j, i]
            }
        };
        let holds = match edge {
            [one, two] => {
                let (x, y) = (corners(one), corners(two));
                seams.contains(&ends)
                    || materials.is_some_and(|m| {
                        m.get(tri_faces[one.1 as usize] as usize)
                            != m.get(tri_faces[two.1 as usize] as usize)
                    })
                    || on_corners
                        .iter()
                        .filter(|l| matches!(l.data, AttrData::F32x2(_)))
                        .any(|l| {
                            x.iter()
                                .zip(&y)
                                .any(|(i, j)| !alike(l.at(*i as usize), l.at(*j as usize)))
                        })
            }
            _ => true,
        };
        if !holds {
            continue;
        }
        let a = pos[ends.0 as usize].as_dvec3();
        let along = pos[ends.1 as usize].as_dvec3() - a;
        for (_, t, _) in edge {
            let face = normal_of(&tris[*t as usize], &pos, None).as_dvec3();
            let n = along.cross(face).normalize_or_zero();
            if n == DVec3::ZERO {
                continue;
            }
            let q = Quadric::plane(n, -n.dot(a)).scaled(LINE_WEIGHT);
            quadrics[ends.0 as usize].add(&q);
            quadrics[ends.1 as usize].add(&q);
        }
    }

    // The triangles at each vertex.
    let mut vtris: Vec<Vec<u32>> = vec![Vec::new(); pos.len()];
    for (i, t) in tris.iter().enumerate() {
        for v in t {
            vtris[*v as usize].push(i as u32);
        }
    }
    // Where a vertex went when it was collapsed away.
    let mut merged: Vec<u32> = (0..pos.len() as u32).collect();
    let find = |merged: &Vec<u32>, mut v: u32| {
        while merged[v as usize] != v {
            v = merged[v as usize];
        }
        v
    };

    // Bumped on each end of every collapse.
    let mut stamp: Vec<u32> = vec![0; pos.len()];
    let candidate =
        |a: u32, b: u32, pos: &[Vec3], quadrics: &[Quadric], stamp: &[u32]| -> Candidate {
            let mut q = quadrics[a as usize];
            q.add(&quadrics[b as usize]);
            let (pa, pb) = (pos[a as usize], pos[b as usize]);
            // The cheapest of the two ends and their middle: no matrix to
            // invert, and never a vertex flung off the surface.
            let mid = (pa + pb) * 0.5;
            let best = [(pa, 0.0), (pb, 1.0), (mid, 0.5)]
                .into_iter()
                .map(|(p, t)| (q.cost(p.as_dvec3()), p, t))
                .min_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(Ordering::Equal))
                .expect("three");
            Candidate {
                cost: best.0.max(0.0),
                a,
                b,
                at: best.1,
                t: best.2,
                stamps: [stamp[a as usize], stamp[b as usize]],
            }
        };
    let mut heap: BinaryHeap<Candidate> = BinaryHeap::new();
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    for t in &tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let key = (a.min(b), a.max(b));
            if seen.insert(key) {
                heap.push(candidate(key.0, key.1, &pos, &quadrics, &stamp));
            }
        }
    }

    while live > target {
        let Some(c) = heap.pop() else { break };
        // Stale: an end has moved since, so its place and cost are of a
        // surface that is gone — collapsing to `c.at` would put the survivor
        // back where an earlier one stood. Every edge round a survivor is
        // costed afresh below, so a stale one is only dropped.
        if c.stamps != [stamp[c.a as usize], stamp[c.b as usize]] {
            continue;
        }
        let (a, b) = (find(&merged, c.a), find(&merged, c.b));
        if a == b {
            continue;
        }
        // Still an edge?
        if !vtris[a as usize]
            .iter()
            .any(|t| alive[*t as usize] && tris[*t as usize].contains(&b))
        {
            continue;
        }
        // The link condition: the two ends share, as neighbours, only the
        // far corners of the triangles on the edge itself. Any other shared
        // neighbour would leave two triangles over one edge — a fin — and
        // the surface no longer closed.
        let neighbours = |v: u32| -> Vec<u32> {
            let mut out = Vec::new();
            for t in &vtris[v as usize] {
                if alive[*t as usize] {
                    for w in tris[*t as usize] {
                        if w != v && !out.contains(&w) {
                            out.push(w);
                        }
                    }
                }
            }
            out
        };
        let (na, nb) = (neighbours(a), neighbours(b));
        let shared = na.iter().filter(|v| nb.contains(v)).count();
        let across = vtris[a as usize]
            .iter()
            .filter(|t| alive[**t as usize] && tris[**t as usize].contains(&b))
            .count();
        if shared != across {
            continue;
        }
        // Would any triangle round `a` or `b` that survives turn over, or be
        // flattened to a line? A triangle with no area has no side to be on,
        // so the collapse after would turn it over unseen.
        let mut flips = false;
        for v in [a, b] {
            for t in &vtris[v as usize] {
                let tri = tris[*t as usize];
                if !alive[*t as usize] || (tri.contains(&a) && tri.contains(&b)) {
                    continue;
                }
                let before = normal_of(&tri, &pos, None);
                let after = normal_of(&tri, &pos, Some((v, c.at)));
                let slight = slimness(&tri, &pos, Some((v, c.at)));
                if before.dot(after) < 0.0 || (slight < SLIM && slimness(&tri, &pos, None) >= SLIM)
                {
                    flips = true;
                    break;
                }
            }
            if flips {
                break;
            }
        }
        if flips {
            continue;
        }
        // What the vertices carry goes where they go: part of the way from one
        // end's to the other's.
        for l in on_verts.iter_mut().filter(|l| l.width > 0) {
            let value = blend(l.at(a as usize), l.at(b as usize), c.t);
            l.set(a as usize, value);
        }
        // And the corners, along the edge as the triangles on it have it. A
        // corner that has another value there is across a seam, on a part of the
        // texture the edge is not on, and stays where it was.
        let corner = |t: u32, v: u32| {
            let k = tris[t as usize].iter().position(|w| *w == v);
            t as usize * 3 + k.expect("a triangle at the vertex")
        };
        let around = |v: u32| vtris[v as usize].iter().filter(|t| alive[**t as usize]);
        let (gone, left_a): (Vec<u32>, Vec<u32>) =
            around(a).partition(|t| tris[**t as usize].contains(&b));
        let moving: Vec<(usize, bool)> = left_a
            .iter()
            .map(|t| (corner(*t, a), false))
            .chain(
                around(b)
                    .filter(|t| !gone.contains(t))
                    .map(|t| (corner(*t, b), true)),
            )
            .collect();
        for l in on_corners.iter_mut().filter(|l| l.width > 0) {
            let edge: Vec<([f32; 4], [f32; 4])> = gone
                .iter()
                .map(|t| (l.at(corner(*t, a)), l.at(corner(*t, b))))
                .collect();
            for (i, from_b) in &moving {
                let own = l.at(*i);
                let on = edge
                    .iter()
                    .find(|(at_a, at_b)| alike(own, if *from_b { *at_b } else { *at_a }));
                if let Some((at_a, at_b)) = on {
                    l.set(*i, blend(*at_a, *at_b, c.t));
                }
            }
        }
        // Collapse b into a, at the chosen place.
        pos[a as usize] = c.at;
        stamp[a as usize] += 1;
        stamp[b as usize] += 1;
        let qb = quadrics[b as usize];
        quadrics[a as usize].add(&qb);
        merged[b as usize] = a;
        let moved: Vec<u32> = vtris[b as usize].clone();
        for t in moved {
            if !alive[t as usize] {
                continue;
            }
            let tri = &mut tris[t as usize];
            if tri.contains(&a) {
                alive[t as usize] = false;
                live -= 1;
                continue;
            }
            for v in tri.iter_mut() {
                if *v == b {
                    *v = a;
                }
            }
            vtris[a as usize].push(t);
        }
        vtris[b as usize].clear();
        // The edges round the survivor, costed again.
        let mut around: Vec<u32> = Vec::new();
        for t in &vtris[a as usize] {
            if alive[*t as usize] {
                for v in tris[*t as usize] {
                    if v != a && !around.contains(&v) {
                        around.push(v);
                    }
                }
            }
        }
        for v in around {
            heap.push(candidate(a.min(v), a.max(v), &pos, &quadrics, &stamp));
        }
    }

    // Out: the live triangles over the vertices still in use, with which
    // vertex, face and triangle corner each came from, for the layers.
    let mut index = vec![u32::MAX; pos.len()];
    let mut out_pos: Vec<Vec3> = Vec::new();
    let mut out_vert_src: Vec<u32> = Vec::new();
    let mut out_face_src: Vec<u32> = Vec::with_capacity(live);
    let mut out_corner_src: Vec<u32> = Vec::with_capacity(live * 3);
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(live);
    for (i, t) in tris.iter().enumerate() {
        if !alive[i] {
            continue;
        }
        let mut face = Vec::with_capacity(3);
        for v in t {
            let v = *v as usize;
            if index[v] == u32::MAX {
                index[v] = out_pos.len() as u32;
                out_pos.push(pos[v]);
                out_vert_src.push(v as u32);
            }
            face.push(index[v]);
        }
        if face[0] != face[1] && face[1] != face[2] && face[0] != face[2] {
            faces.push(face);
            out_face_src.push(tri_faces[i]);
            out_corner_src.extend((0..3).map(|k| i as u32 * 3 + k));
        }
    }
    let mut out = MeshData::from_faces(out_pos, &faces);
    for layer in kept(input, Domain::Face) {
        out.attributes_mut()
            .insert(&layer.name, Domain::Face, layer.data.gather(&out_face_src));
    }
    for (domain, layers, order) in [
        (Domain::Point, on_verts, &out_vert_src),
        (Domain::Corner, on_corners, &out_corner_src),
    ] {
        for layer in layers {
            let name = layer.name.clone();
            out.attributes_mut()
                .insert(&name, domain, layer.finish(order));
        }
    }

    // An edge's layers, from the edge that became it. A collapse lays two of a
    // triangle's edges on each other: the one with something on it — a crease,
    // a seam — is the one kept.
    if kept(input, Domain::Edge).next().is_some() {
        let marked = |e: usize| {
            kept(input, Domain::Edge).any(|l| match &l.data {
                AttrData::F32(v) => v.get(e).is_some_and(|v| *v != 0.0),
                AttrData::Bool(v) => v.get(e).copied().unwrap_or(false),
                _ => false,
            })
        };
        let mut came_from: HashMap<(u32, u32), u32> = HashMap::new();
        for wanted in [true, false] {
            for (e, [a, b]) in input.edges().iter().enumerate() {
                if marked(e) == wanted {
                    let (a, b) = (find(&merged, *a), find(&merged, *b));
                    came_from.entry((a.min(b), a.max(b))).or_insert(e as u32);
                }
            }
        }
        let order: Vec<u32> = out
            .edges()
            .iter()
            .map(|[a, b]| {
                let (a, b) = (out_vert_src[*a as usize], out_vert_src[*b as usize]);
                let key = (a.min(b), a.max(b));
                came_from.get(&key).copied().unwrap_or(u32::MAX)
            })
            .collect();
        for layer in kept(input, Domain::Edge) {
            out.attributes_mut()
                .insert(&layer.name, Domain::Edge, layer.data.gather(&order));
        }
    }
    out
}

/// A triangle's area against its longest side squared, doubled, below which it
/// is as good as a line.
const SLIM: f32 = 1e-4;

fn slimness(tri: &[u32; 3], pos: &[Vec3], moved: Option<(u32, Vec3)>) -> f32 {
    let p = tri.map(|v| match moved {
        Some((m, at)) if m == v => at,
        _ => pos[v as usize],
    });
    let longest = (0..3)
        .map(|i| p[i].distance_squared(p[(i + 1) % 3]))
        .fold(0.0, f32::max);
    if longest > 0.0 {
        normal_of(tri, pos, moved).length() / longest
    } else {
        0.0
    }
}

fn normal_of(tri: &[u32; 3], pos: &[Vec3], moved: Option<(u32, Vec3)>) -> Vec3 {
    let at = |v: u32| match moved {
        Some((m, p)) if m == v => p,
        _ => pos[v as usize],
    };
    let (a, b, c) = (at(tri[0]), at(tri[1]), at(tri[2]));
    (b - a).cross(c - a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    #[test]
    fn a_sphere_comes_down_to_about_the_ratio_and_stays_a_sphere() {
        let sphere = primitives::uv_sphere(1.0, 48, 24);
        let out = decimate(&sphere, &DecimateParams { ratio: 0.25 });
        let before = sphere.triangulate().indices.len() / 3;
        let after = out.num_faces() as usize;
        assert!(
            after < before / 3 && after > before / 6,
            "{before} -> {after}"
        );
        assert!(out.faces().all(|f| f.len() == 3));
        for p in out.positions() {
            assert!((p.length() - 1.0).abs() < 0.05, "{p:?}");
        }
        assert!(crate::measure::is_closed(&out), "still closed");
    }

    #[test]
    fn a_ratio_of_one_leaves_the_mesh_alone() {
        let cube = primitives::cube(2.0);
        let out = decimate(&cube, &DecimateParams { ratio: 1.0 });
        assert_eq!(out.num_faces(), 6);
    }

    #[test]
    fn decimate_preserves_uvs_materials_and_skin_weights() {
        let mut sphere = primitives::uv_sphere(1.0, 24, 12);
        let nv = sphere.num_verts() as usize;
        let nf = sphere.num_faces() as usize;
        sphere.attributes_mut().insert(
            "skin:Root",
            crate::attribute::Domain::Point,
            crate::attribute::AttrData::F32(std::sync::Arc::new(vec![1.0; nv])),
        );
        sphere.attributes_mut().insert(
            crate::attribute::names::MATERIAL_INDEX,
            crate::attribute::Domain::Face,
            crate::attribute::AttrData::I32(std::sync::Arc::new(vec![2; nf])),
        );
        let out = decimate(&sphere, &DecimateParams { ratio: 0.5 });
        let uvs = out
            .attributes()
            .get_f32x2(crate::attribute::names::UV)
            .expect("UV layer preserved");
        assert_eq!(uvs.len(), out.num_corners() as usize);
        let mats = out
            .attributes()
            .get_i32(crate::attribute::names::MATERIAL_INDEX)
            .expect("material_index layer preserved");
        assert_eq!(mats.len(), out.num_faces() as usize);
        assert!(mats.iter().all(|&m| m == 2));
        let weights = out
            .attributes()
            .get_f32("skin:Root")
            .expect("skin weight layer preserved");
        assert_eq!(weights.len(), out.num_verts() as usize);
        assert!(weights.iter().all(|&w| (w - 1.0).abs() < 1e-6));
    }

    #[test]
    fn a_flat_sheet_keeps_its_outline_its_materials_and_its_texture() {
        // Sixteen squares each way, flat, two materials side by side, and a
        // texture laid straight across: nearly everything can go, and what is
        // left has to look the same.
        let mut sheet = primitives::grid(2.0, 16, 16);
        let half: Vec<i32> = (0..sheet.num_faces())
            .map(|f| {
                let ring = sheet.face_verts(f);
                let x: f32 = ring.iter().map(|v| sheet.positions()[*v as usize].x).sum();
                (x > 0.0) as i32
            })
            .collect();
        let uvs: Vec<Vec2> = sheet
            .corner_verts()
            .iter()
            .map(|v| sheet.positions()[*v as usize].truncate())
            .collect();
        let crease: Vec<f32> = sheet
            .edges()
            .iter()
            .map(|[a, b]| {
                let on = |v: &u32| sheet.positions()[*v as usize].x.abs() < 1e-6;
                (on(a) && on(b)) as u8 as f32
            })
            .collect();
        let store = sheet.attributes_mut();
        store.insert(
            names::MATERIAL_INDEX,
            Domain::Face,
            AttrData::I32(Arc::new(half)),
        );
        store.insert(names::UV, Domain::Corner, AttrData::F32x2(Arc::new(uvs)));
        store.insert(names::CREASE, Domain::Edge, AttrData::F32(Arc::new(crease)));
        let out = decimate(&sheet, &DecimateParams { ratio: 0.1 });
        assert!(out.num_faces() <= 60, "{} left", out.num_faces());
        let p = out.positions();
        let area = |material: i32| -> f32 {
            let m = out.attributes().get_i32(names::MATERIAL_INDEX).unwrap();
            (0..out.num_faces())
                .filter(|f| m[*f as usize] == material)
                .map(|f| {
                    let r = out.face_verts(f);
                    let [a, b, c] = [r[0], r[1], r[2]].map(|v| p[v as usize]);
                    (b - a).cross(c - a).length() * 0.5
                })
                .sum()
        };
        assert!((area(0) - 2.0).abs() < 1e-3, "{}", area(0));
        assert!((area(1) - 2.0).abs() < 1e-3, "{}", area(1));
        let uvs = out.attributes().get_f32x2(names::UV).unwrap();
        for (uv, v) in uvs.iter().zip(out.corner_verts()) {
            let at = p[*v as usize].truncate();
            assert!((*uv - at).length() < 1e-4, "{uv:?} at {at:?}");
        }
        // The crease still runs down the middle, end to end, and nowhere else.
        let crease = out.attributes().get_f32(names::CREASE).unwrap();
        let mut length = 0.0;
        for ([a, b], c) in out.edges().iter().zip(crease) {
            let (a, b) = (p[*a as usize], p[*b as usize]);
            let middle = a.x.abs() < 1e-4 && b.x.abs() < 1e-4;
            assert_eq!(*c > 0.0, middle, "{a:?} {b:?}");
            length += if middle { a.distance(b) } else { 0.0 };
        }
        assert!((length - 2.0).abs() < 1e-3, "{length}");
    }

    #[test]
    fn a_collapse_puts_its_vertex_where_it_cost_least() {
        // The positions were copied over from the source along with the other
        // layers, and every vertex stood back where it had started.
        let sphere = primitives::uv_sphere(1.0, 24, 12);
        let out = decimate(&sphere, &DecimateParams { ratio: 0.3 });
        let moved = out
            .positions()
            .iter()
            .filter(|p| !sphere.positions().contains(p))
            .count();
        assert!(moved > 0, "no vertex went anywhere");
    }
}
