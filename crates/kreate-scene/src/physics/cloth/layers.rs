//! A cloth against itself: a fold does not go through the cloth under it.
//!
//! Each step the corners that are near a face, or will be by its end, and
//! the edges that are near an edge, are found; and in each part of the step
//! every such pair is pushed apart while it is nearer than the distance asked
//! for. Which side of the other each was on is settled when they are found,
//! so that one that did get through within a step is pushed back the way it
//! came. One that is still on the wrong side at the end of it is remembered.

use std::collections::HashMap;

use rayon::prelude::*;

use kreate_math::{Aabb, Bvh, DVec3, Vec3};

use super::team::Points;
use super::{Rows, Weave};

/// Friction between two layers.
const GRIP: f64 = 0.35;

/// Of how far apart two things are at rest, how near they may come: what is
/// next to one another in the sheet is nearer than the distance asked for
/// and is not to be blown apart by it.
const NEXT: f64 = 0.7;

/// How much further off than the distance asked for a pair is still worth
/// watching, as a part of it.
const WATCH: f64 = 0.1;

/// How many vertices or edges are looked at in one go.
const RUN: usize = 128;

/// Two things nearer than they are to be.
#[derive(Clone, Copy, Debug)]
pub struct Pair {
    edges: bool,
    /// A corner and the three of a face, or the ends of two edges.
    pub ends: [u32; 4],
    /// The way from the second to the first is what these make of the four.
    pub weights: [f64; 4],
    pub normal: DVec3,
    pub gap: f64,
    /// How heavy the two are to push apart.
    pub mass: f64,
}

/// What a cloth needs to be kept off itself.
#[derive(Clone, Debug)]
pub struct Layers {
    gap: f64,
    tris: Vec<[u32; 3]>,
    /// The edges of the triangles, each once, as a triangle with no width.
    /// Only those longer than the distance asked for: two shorter ones do not
    /// pass one another without a corner of one coming too near a face.
    edges: Vec<[u32; 3]>,
    faces: Bvh,
    lines: Bvh,
    /// Where all of it was at rest.
    rest: Vec<DVec3>,
    start: Vec<Vec3>,
    /// The way each triangle, and each vertex, faces.
    faced: Vec<Vec3>,
    facing: Vec<Vec3>,
    /// Two parts of the sheet that were nearer than this at rest, and face
    /// the same way, are beside one another and not on one another.
    reach: f32,
    /// What each goes through in the step if nothing stops it.
    ways: Vec<Aabb>,
    /// How far round each is looked: as far as it is to be kept off, or if
    /// that is more, as far as one end of an edge can be from what passes
    /// that near its middle.
    off: Vec<f32>,
    /// What may come near what: whether it is two edges, and which, or a
    /// corner and which face.
    near: Vec<(bool, u32, u32)>,
    pub pairs: Vec<Pair>,
    /// Each vertex's pairs, and which of the four it is.
    rows: Rows<(u32, u32)>,
    /// What each is moved by to part it from what is too near.
    moves: Points,
    /// The pairs that ended the last step on the wrong side of one another,
    /// and which side is the right one.
    wrong: HashMap<[u32; 4], bool>,
}

/// Where a cloth is and is going to, while it is looked at.
struct Look<'a> {
    x: &'a [DVec3],
    goal: &'a [DVec3],
    weave: &'a Weave,
}

/// How two things lie: how far apart, the way from the second to the first,
/// and what each of the four corners counts.
struct Lie {
    apart: f64,
    normal: DVec3,
    weights: [f64; 4],
}

impl Lie {
    fn new(off: DVec3, weights: [f64; 4]) -> Self {
        let apart = off.length();
        Self {
            apart,
            normal: off / apart.max(1e-300),
            weights,
        }
    }

    /// A corner against a face.
    fn corner(p: [DVec3; 4]) -> Self {
        let [b, c, d] = nearest_on_face(p[0], p[1], p[2], p[3]);
        let on = p[1] * b + p[2] * c + p[3] * d;
        Self::new(p[0] - on, [1.0, -b, -c, -d])
    }

    /// An edge against an edge, where both pass one another between their
    /// ends; at an end it is a corner against a face.
    fn cross(p: [DVec3; 4]) -> Option<Self> {
        let (u, v, w) = (p[1] - p[0], p[3] - p[2], p[0] - p[2]);
        let (a, b, c) = (u.dot(u), u.dot(v), v.dot(v));
        let (d, e) = (u.dot(w), v.dot(w));
        let det = a * c - b * b;
        if det <= 1e-9 * a * c {
            return None;
        }
        let s = (b * e - c * d) / det;
        let t = (a * e - b * d) / det;
        if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&t) {
            return None;
        }
        let off = w + u * s - v * t;
        Some(Self::new(off, [1.0 - s, s, t - 1.0, -t]))
    }

    /// The same for two edges wherever they are: where they pass one another
    /// past their ends, what is nearest of the two is a corner.
    fn between(p: [DVec3; 4]) -> Self {
        Self::cross(p).unwrap_or_else(|| {
            let [a, b, c, d] = p;
            let corners = [[a, c, d, d], [b, c, d, d], [c, a, b, b], [d, a, b, b]];
            let near = corners.map(Self::corner).into_iter();
            near.min_by(|a, b| a.apart.total_cmp(&b.apart))
                .unwrap_or_else(|| Self::corner(corners[0]))
        })
    }
}

/// What each corner of a triangle counts in the point of it nearest `p`.
/// Ericson's, §5.1.5.
fn nearest_on_face(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> [f64; 3] {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let s = 1.0 / (va + vb + vc);
    [va * s, vb * s, vc * s]
}

/// On which side of the second of a pair the first is that is `normal`'s way
/// from it. An edge has no sides, but two have a way they pass one another.
fn side(edges: bool, [a, b, c, d]: [DVec3; 4], normal: DVec3) -> bool {
    let up = if edges {
        (b - a).cross(d - c)
    } else {
        (c - b).cross(d - b)
    };
    up.dot(normal) > 0.0
}

impl Layers {
    pub fn new(weave: &Weave, x: &[DVec3], gap: f64) -> Self {
        let long = |e: &[u32; 3]| x[e[0] as usize].distance(x[e[1] as usize]) > gap;
        let mut edges: Vec<[u32; 3]> = weave
            .tris
            .iter()
            .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
            .map(|(a, b)| [a.min(b), a.max(b), a.max(b)])
            .filter(long)
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let wide = gap * (1.0 + WATCH);
        let mut off = vec![wide as f32; x.len()];
        for [a, b, _] in &edges {
            let half = x[*a as usize].distance(x[*b as usize]) * 0.5;
            for i in [a, b] {
                let off = &mut off[*i as usize];
                *off = off.max(half.hypot(wide) as f32);
            }
        }
        let at: Vec<Vec3> = x.iter().map(|p| p.as_vec3()).collect();
        let sides = weave.tris.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2])]);
        let sides = sides.map(|(a, b)| x[a as usize].distance(x[b as usize]));
        let side = sides.sum::<f64>() / (weave.tris.len() * 2).max(1) as f64;
        Self {
            gap,
            faced: vec![Vec3::ZERO; weave.tris.len()],
            facing: vec![Vec3::ZERO; x.len()],
            reach: (wide.hypot(side * 0.5) * 1.5 + side * 2.0) as f32,
            faces: Bvh::build(&at, &weave.tris),
            lines: Bvh::build(&at, &edges),
            tris: weave.tris.clone(),
            edges,
            rest: x.to_vec(),
            start: at.clone(),
            pairs: Vec::new(),
            rows: Rows::new(x.len(), &[]),
            moves: Points::new(&vec![DVec3::ZERO; x.len()]),
            ways: vec![Aabb::EMPTY; x.len()],
            off,
            near: Vec::new(),
            wrong: HashMap::new(),
        }
    }

    /// How far the cloth is kept off itself, and how near two parts of it
    /// were at rest that are beside one another.
    pub fn gap(&self) -> (f64, f32) {
        (self.gap, self.reach)
    }

    /// The edges that are kept off one another.
    pub fn edges(&self) -> impl Iterator<Item = [u32; 2]> + '_ {
        self.edges.iter().map(|[a, b, _]| [*a, *b])
    }

    /// The trees of the faces and of the edges.
    pub fn trees(&self) -> [&Bvh; 2] {
        [&self.faces, &self.lines]
    }

    /// How far round each vertex faces are looked for, and where it was at
    /// rest.
    pub fn corners(&self) -> (&[f32], &[Vec3]) {
        (&self.off, &self.start)
    }

    /// Finds what is near what at `x`, or will be when each has gone to its
    /// `goal`.
    pub fn find(&mut self, weave: &Weave, x: &[DVec3], goal: &[DVec3]) {
        // What all of it moves by brings no two parts nearer.
        let sum: DVec3 = x.iter().zip(goal).map(|(x, g)| *g - *x).sum();
        let drift = sum / x.len().max(1) as f64;
        self.ways
            .par_iter_mut()
            .zip(x.par_iter().zip(goal))
            .with_min_len(1024)
            .for_each(|(b, (x, g))| {
                *b = Aabb::from_points([x.as_vec3(), (*g - drift).as_vec3()]);
            });
        self.search(weave, x);

        let look = Look { x, goal, weave };
        let this = &*self;
        let found: Vec<Vec<Pair>> = self
            .near
            .par_chunks(RUN)
            .map(|run| {
                let mut out = Vec::new();
                for &(edge, a, b) in run {
                    this.meet(edge, a, b, &look, &mut out);
                }
                out
            })
            .collect();
        self.pairs = found.concat();
        let mut rows = Vec::with_capacity(self.pairs.len() * 4);
        for (k, p) in self.pairs.iter().enumerate() {
            for (j, i) in p.ends.iter().enumerate() {
                rows.push((*i, (k as u32, j as u32)));
            }
        }
        self.rows = Rows::new(x.len(), &rows);
    }

    /// Finds what may come near what.
    fn search(&mut self, weave: &Weave, x: &[DVec3]) {
        let at = |i: u32| x[i as usize];
        self.faced
            .par_iter_mut()
            .zip(&self.tris)
            .with_min_len(1024)
            .for_each(|(n, t)| {
                let [a, b, c] = t.map(at);
                *n = (b - a).cross(c - a).normalize_or_zero().as_vec3();
            });
        self.facing
            .par_iter_mut()
            .enumerate()
            .with_min_len(1024)
            .for_each(|(i, n)| {
                let round = weave.faces.row(i).iter();
                let sum: Vec3 = round.map(|f| self.faced[*f as usize]).sum();
                *n = sum.normalize_or_zero();
            });
        let way = |i: u32| self.ways[i as usize];
        let boxes = |of: &[[u32; 3]]| -> Vec<Aabb> {
            of.par_iter()
                .with_min_len(1024)
                .map(|[a, b, c]| way(*a).union(way(*b)).union(way(*c)))
                .collect()
        };
        let (faces, lines) = (boxes(&self.tris), boxes(&self.edges));
        self.faces.refit_boxes(&faces);
        self.lines.refit_boxes(&lines);

        let this = &*self;
        let corners: Vec<u32> = (0..x.len() as u32).collect();
        let near: Vec<Vec<(bool, u32, u32)>> = corners
            .par_chunks(RUN)
            .map_init(Vec::new, |stack, run| {
                let mut out = Vec::new();
                for i in run {
                    this.corner(*i, &faces, stack, &mut out);
                }
                out
            })
            .collect();
        self.near = near.concat();
        // Two edges that pass one another have an end that is near a face.
        let mut some = vec![false; x.len()];
        for (_, i, _) in &self.near {
            some[*i as usize] = true;
        }
        let this = &*self;
        let ask: Vec<u32> = (0..self.edges.len() as u32)
            .filter(|e| {
                let [a, b, _] = self.edges[*e as usize];
                some[a as usize] || some[b as usize]
            })
            .collect();
        let near: Vec<Vec<(bool, u32, u32)>> = ask
            .par_chunks(RUN)
            .map_init(Vec::new, |stack, run| {
                let mut out = Vec::new();
                for e in run {
                    this.line(*e, &some, &lines, stack, &mut out);
                }
                out
            })
            .collect();
        self.near.extend(near.concat());
    }

    /// `b` and so much round it.
    fn wider(b: Aabb, by: f32) -> Aabb {
        Aabb::new(b.min - Vec3::splat(by), b.max + Vec3::splat(by))
    }

    /// Whether two parts of the sheet, a vertex of each and the way each
    /// faces given, are beside one another in it.
    fn beside(&self, a: u32, facing: Vec3, b: u32, other: Vec3) -> bool {
        let apart = self.start[a as usize].distance_squared(self.start[b as usize]);
        apart < self.reach * self.reach && facing.dot(other) > 0.5
    }

    /// Every face near corner `i`.
    fn corner(
        &self,
        i: u32,
        faces: &[Aabb],
        stack: &mut Vec<u32>,
        out: &mut Vec<(bool, u32, u32)>,
    ) {
        let facing = self.facing[i as usize];
        let around = Self::wider(self.ways[i as usize], self.off[i as usize]);
        self.faces.each_overlap(&around, stack, |f| {
            if !faces[f as usize].intersects(&around) {
                return;
            }
            let t = self.tris[f as usize];
            if !self.beside(i, facing, t[0], self.faced[f as usize]) && !t.contains(&i) {
                out.push((false, i, f));
            }
        });
    }

    /// Every edge near edge `e` that comes after it.
    fn line(
        &self,
        e: u32,
        some: &[bool],
        lines: &[Aabb],
        stack: &mut Vec<u32>,
        out: &mut Vec<(bool, u32, u32)>,
    ) {
        let [a, b, _] = self.edges[e as usize];
        let way = |a: u32, b: u32| {
            (self.facing[a as usize] + self.facing[b as usize]).normalize_or_zero()
        };
        let facing = way(a, b);
        let around = self.ways[a as usize].union(self.ways[b as usize]);
        let around = Self::wider(around, (self.gap * (1.0 + WATCH)) as f32);
        self.lines.each_overlap(&around, stack, |f| {
            if !lines[f as usize].intersects(&around) {
                return;
            }
            let [c, d, _] = self.edges[f as usize];
            // Of two that are both looked for, the first finds the other.
            if f <= e && (f == e || some[c as usize] || some[d as usize]) {
                return;
            }
            let joined = a == c || a == d || b == c || b == d;
            if !joined && !self.beside(a, facing, c, way(c, d)) {
                out.push((true, e, f));
            }
        });
    }

    /// Whether two edges, or a corner and a face, are to be pushed apart.
    fn meet(&self, edges: bool, a: u32, b: u32, look: &Look, out: &mut Vec<Pair>) {
        let ends = if edges {
            let ([a, b, _], [c, d, _]) = (self.edges[a as usize], self.edges[b as usize]);
            [a, b, c, d]
        } else {
            let [b, c, d] = self.tris[b as usize];
            [a, b, c, d]
        };
        let at = ends.map(|i| look.x[i as usize]);
        let lie = if edges {
            Lie::cross(at)
        } else {
            Some(Lie::corner(at))
        };
        let Some(Lie {
            mut apart,
            mut normal,
            weights,
        }) = lie
        else {
            return;
        };
        if apart < 1e-9 {
            return;
        }
        if !self.wrong.is_empty() {
            let right = self.wrong.get(&ends);
            if right.is_some_and(|r| *r != side(edges, at, normal)) {
                (apart, normal) = (-apart, -normal);
            }
        }
        // How much nearer they are about to come.
        let by = |i: u32| look.goal[i as usize] - look.x[i as usize];
        let go: DVec3 = ends.iter().zip(weights).map(|(i, w)| by(*i) * w).sum();
        let nearest = apart + go.dot(normal).min(0.0) - self.gap * WATCH;
        if nearest >= self.gap {
            return;
        }
        let rest = ends.map(|i| self.rest[i as usize]);
        let rest = if edges {
            Lie::between(rest)
        } else {
            Lie::corner(rest)
        };
        let rest = rest.apart;
        let gap = self.gap.min(rest * NEXT);
        if nearest >= gap {
            return;
        }
        let heavy: f64 = ends
            .iter()
            .zip(weights)
            .map(|(i, w)| w * w * look.weave.light[*i as usize])
            .sum();
        if heavy <= 0.0 {
            return;
        }
        out.push(Pair {
            edges,
            ends,
            weights,
            normal,
            gap,
            mass: 1.0 / heavy,
        });
    }

    /// The step is over: remembers what is on the wrong side of what. `seen`
    /// is where they were when they were found.
    pub fn settle(&mut self, x: &Points, seen: &[DVec3]) {
        let wrong: Vec<([u32; 4], bool)> = self
            .pairs
            .par_iter()
            .with_min_len(512)
            .filter_map(|p| {
                let off: DVec3 = p
                    .ends
                    .iter()
                    .zip(p.weights)
                    .map(|(i, w)| x.at(*i as usize) * w)
                    .sum();
                let seen = p.ends.map(|i| seen[i as usize]);
                (off.dot(p.normal) <= 0.0).then(|| (p.ends, side(p.edges, seen, p.normal)))
            })
            .collect();
        self.wrong.clear();
        self.wrong.extend(wrong);
    }

    /// Works out what vertex `i` is to be moved by to part it from all that
    /// is too near it. `was` is where they were a moment ago, `light` how
    /// easily each is moved.
    #[inline]
    pub fn part(&self, i: usize, x: &Points, was: &Points, light: &[f64]) {
        let (mut sum, mut count) = (DVec3::ZERO, 0.0);
        for &(k, j) in self.rows.row(i) {
            let p = &self.pairs[k as usize];
            let (mut off, mut slid) = (DVec3::ZERO, DVec3::ZERO);
            for (e, w) in p.ends.iter().zip(p.weights) {
                let e = *e as usize;
                let at = x.at(e);
                off += at * w;
                slid += (at - was.at(e)) * w;
            }
            let short = p.gap - off.dot(p.normal);
            if short <= 0.0 {
                continue;
            }
            // Its own part of what brings the two that far apart, and holds
            // them from sliding by as much as that push can.
            let own = p.weights[j as usize] * light[i] * p.mass;
            let along = slid - p.normal * slid.dot(p.normal);
            let hold = (GRIP * short / along.length().max(1e-12)).min(1.0);
            sum += (p.normal * short - along * hold) * own;
            count += 1.0;
        }
        // All that are too near move at once: together no more than the
        // one that asks for the most would have it.
        self.moves
            .put(i, if count > 1.0 { sum / count } else { sum });
    }

    /// What [`Layers::part`] worked out for vertex `i`.
    #[inline]
    pub fn moved(&self, i: usize) -> DVec3 {
        self.moves.at(i)
    }
}
