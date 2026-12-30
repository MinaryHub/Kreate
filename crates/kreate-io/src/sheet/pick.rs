//! What on a sheet the pointer is at, and where what was tied to a part is
//! once the part has changed.
//!
//! Both look for what a draughtsman takes a size from: corners, straight
//! edges, circles and their middles. The facets a round wall is made of on
//! the screen are none of these, and are not offered.

use std::collections::BTreeMap;

use kreate_geom2d::DVec2;
use kreate_math::DVec3;
use kreate_scene::sheet::{Anchor, Hold};

use super::rounds::{Kind, Mouth, Round, Skin};
use super::{Job, Placed, Seen};

/// Over the first two directions are one, and under the second an edge is no
/// longer one of the many a curve is made of: cosines.
const STRAIGHT: f64 = 0.99999;
const BENT: f64 = 0.76;
/// Faces that meet less sharply than this have no edge that is drawn.
const SHARP: f64 = 0.866;

/// A straight edge of a part, whole however many pieces its mesh has it in.
pub(super) struct Edge {
    a: DVec3,
    b: DVec3,
    part: usize,
}

/// What of the parts can be pointed at, beside what is round.
#[derive(Default)]
pub(super) struct Marks {
    edges: Vec<Edge>,
    corners: Vec<(DVec3, usize)>,
}

impl Marks {
    pub fn of(job: &Job) -> Marks {
        let mut out = Marks::default();
        for (i, part) in job.parts.iter().enumerate() {
            out.add(i, &Skin::of(part.mesh, &part.place));
        }
        out
    }

    fn add(&mut self, part: usize, skin: &Skin) {
        let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        // Each sharp edge, and whether it is part of one already told.
        let mut told: BTreeMap<(u32, u32), bool> = BTreeMap::new();
        for (&(a, b), faces) in &skin.edges {
            if faces.len() == 2 && skin.turn(faces[0], faces[1]) > SHARP {
                continue;
            }
            next.entry(a).or_default().push(b);
            next.entry(b).or_default().push(a);
            told.insert((a, b), false);
        }
        let key = |a: u32, b: u32| (a.min(b), a.max(b));
        let way = |a: u32, b: u32| (skin.point(b) - skin.point(a)).normalize_or_zero();
        let long = |a: u32, b: u32| skin.point(a).distance(skin.point(b));
        // The one edge that goes on from `at`, come from `from`.
        let on = |from: u32, at: u32| match next[&at].as_slice() {
            [a, b] if *a == from => Some(*b),
            [a, b] if *b == from => Some(*a),
            _ => None,
        };
        // One of the short pieces of a curve: the next goes on a little
        // turned, and is about as long.
        let curved = |from: u32, at: u32| {
            on(from, at).is_some_and(|to| {
                let turn = way(from, at).dot(way(at, to));
                let ratio = long(at, to) / long(from, at).max(1e-12);
                turn < STRAIGHT && turn > BENT && (0.4..2.5).contains(&ratio)
            })
        };
        let all: Vec<(u32, u32)> = told.keys().copied().collect();
        let mut ends: Vec<u32> = Vec::new();
        for (a, b) in all {
            if told[&(a, b)] || curved(a, b) || curved(b, a) {
                continue;
            }
            told.insert((a, b), true);
            // As far each way as it goes on straight.
            let mut far = [(b, a), (a, b)];
            for (from, at) in &mut far {
                while let Some(to) = on(*from, *at) {
                    let straight = way(*from, *at).dot(way(*at, to)) >= STRAIGHT;
                    if !straight || told.insert(key(*at, to), true) == Some(true) {
                        break;
                    }
                    (*from, *at) = (*at, to);
                }
            }
            let (a, b) = (far[0].1, far[1].1);
            ends.extend([a, b]);
            self.edges.push(Edge {
                a: skin.point(a),
                b: skin.point(b),
                part,
            });
        }
        ends.sort_unstable();
        ends.dedup();
        let corners = ends.into_iter().map(|v| (skin.point(v), part));
        self.corners.extend(corners);
    }
}

impl Round {
    /// The circles it has at one of its ends: how wide it is there, and the
    /// seats about its mouth.
    fn radii(&self, end: usize) -> impl Iterator<Item = f64> + '_ {
        let mouths: &[Mouth] = match &self.kind {
            Kind::Hole { mouths, .. } if end == 1 => mouths,
            _ => &[],
        };
        let seats = mouths.iter().map(|m| match m {
            Mouth::Bore { radius, .. } | Mouth::Sink { radius, .. } => *radius,
        });
        std::iter::once(self.radius).chain(seats)
    }

    fn whole(&self) -> bool {
        !matches!(self.kind, Kind::Corner { .. })
    }
}

/// What the pointer is at.
#[derive(Clone, Debug, PartialEq)]
pub enum Caught {
    Point(Anchor),
    /// A straight edge, by its two ends; or one side of something round that
    /// is seen from beside it, or, with `across`, how wide it is there.
    Edge {
        ends: [Anchor; 2],
        across: bool,
    },
    /// A circle, by its middle and a point of it; not `whole` for a rounded
    /// corner.
    Circle {
        middle: Anchor,
        rim: Anchor,
        whole: bool,
    },
}

/// A view as something is looked for on it.
struct Eye<'a> {
    view: &'a Placed,
    toward: DVec3,
    at: DVec2,
}

impl Eye<'_> {
    /// Not cut away in front of what is shown.
    fn there(&self, p: DVec3) -> bool {
        self.view
            .depth
            .is_none_or(|d| p.dot(self.toward) <= d + 1e-6)
    }

    fn off(&self, p: DVec3) -> f64 {
        self.view.see(p).distance(self.at)
    }

    /// How far the pointer is from a line of the page, and how far along the
    /// line the nearest place is. None for one seen end on.
    fn off_line(&self, a: DVec3, b: DVec3) -> Option<(f64, f64)> {
        let (u, v) = (self.view.see(a), self.view.see(b));
        let d = v - u;
        if d.length() < 0.5 {
            return None;
        }
        let t = ((self.at - u).dot(d) / d.length_squared()).clamp(0.0, 1.0);
        Some((self.at.distance(u + d * t), t))
    }

    /// The way across something round that is seen from beside it.
    fn beside(&self, r: &Round) -> Option<DVec3> {
        let across = r.axis.cross(self.toward);
        (r.axis.dot(self.toward).abs() < 0.02 && r.whole()).then(|| across.normalize())
    }

    fn face_on(&self, r: &Round) -> bool {
        r.axis.dot(self.toward).abs() > 0.999
    }

    /// Which end of something round is nearer, of those there to be seen.
    fn near_end(&self, r: &Round) -> Option<usize> {
        let depth = |k: usize| r.ends[k].dot(self.toward);
        let mut ends = [0, 1];
        ends.sort_by(|a, b| depth(*b).total_cmp(&depth(*a)));
        ends.into_iter().find(|k| self.there(r.ends[*k]))
    }
}

/// The nearest found so far; of two in one place, the nearer to the viewer.
struct Best<T>(Option<(f64, f64, T)>);

impl<T> Best<T> {
    fn offer(&mut self, off: f64, near: f64, what: T) {
        let better = self
            .0
            .as_ref()
            .is_none_or(|(o, n, _)| off < o - 0.05 || ((off - o).abs() <= 0.05 && near > n + 1e-9));
        if better {
            self.0 = Some((off, near, what));
        }
    }
}

/// A place on a part, not yet tied to it.
type Spot = (DVec3, Option<usize>, Hold);

enum Found {
    Point(Spot),
    Edge([Spot; 2], bool),
    Circle(Spot, Spot, bool),
}

/// What there is at a place on a view to take a size from, within `reach`
/// millimetres of it: a corner or the middle of a circle, a straight edge,
/// or a circle. Tied to its part.
pub fn catch(at: DVec2, view: &Placed, reach: f64, job: &Job, seen: &mut Seen) -> Option<Caught> {
    let (toward, right) = view.side.basis();
    let eye = Eye { view, toward, at };
    let (marks, rounds) = (seen.marks(job), seen.rounds(job));
    let mut best = Best(None);
    let mut point = |p: DVec3, part: Option<usize>, hold: Hold, handicap: f64| {
        let off = eye.off(p);
        if off <= reach && eye.there(p) {
            best.offer(off + handicap, p.dot(toward), Found::Point((p, part, hold)));
        }
    };
    for (p, part) in &marks.corners {
        point(*p, Some(*part), Hold::Corner, 0.0);
    }
    for e in &marks.edges {
        let middle = (e.a + e.b) * 0.5;
        point(middle, Some(e.part), Hold::Middle, reach * 0.1);
    }
    for r in rounds.iter() {
        let handicap = if r.whole() { 0.0 } else { reach * 0.3 };
        for (end, p) in r.ends.into_iter().enumerate() {
            point(p, r.part, Hold::Centre, handicap);
            if let Some(across) = eye.beside(r) {
                for radius in r.radii(end) {
                    point(p + across * radius, r.part, Hold::Rim, 0.0);
                    point(p - across * radius, r.part, Hold::Rim, 0.0);
                }
            }
        }
    }
    let mut line = |a: Spot, b: Spot, across: bool| {
        let Some((off, t)) = eye.off_line(a.0, b.0) else {
            return;
        };
        if off <= reach && eye.there(a.0) && eye.there(b.0) {
            let near = a.0.lerp(b.0, t).dot(toward);
            best.offer(off + reach * 0.35, near, Found::Edge([a, b], across));
        }
    };
    for e in &marks.edges {
        let end = |p: DVec3| (p, Some(e.part), Hold::Corner);
        line(end(e.a), end(e.b), false);
    }
    for r in rounds.iter() {
        let Some(across) = eye.beside(r) else {
            continue;
        };
        let by = across * r.radius;
        let on = |p: DVec3| (p, r.part, Hold::Rim);
        let [a, b] = r.ends;
        line(on(a + by), on(b + by), false);
        line(on(a - by), on(b - by), false);
        for end in [a, b] {
            line(on(end - by), on(end + by), true);
        }
    }
    let up = view.side.up();
    for r in rounds.iter().filter(|r| eye.face_on(r)) {
        let Some(end) = eye.near_end(r) else {
            continue;
        };
        let middle = r.ends[end];
        let from = at - view.see(middle);
        let way = (right * from.x + up * from.y).normalize_or(right);
        // Not beside a corner's arc, where the circle is not drawn.
        if let Kind::Corner { turn, mid, .. } = &r.kind {
            if way.angle_between(mid.normalize_or(way)) > turn * 0.5 + 0.1 {
                continue;
            }
        }
        for radius in r.radii(1) {
            let off = (from.length() - radius * 1e3 * view.scale).abs();
            if off <= reach {
                let circle = Found::Circle(
                    (middle, r.part, Hold::Centre),
                    (middle + way * radius, r.part, Hold::Rim),
                    r.whole(),
                );
                best.offer(off + reach * 0.1, middle.dot(toward), circle);
            }
        }
    }
    let tied = |(p, part, hold): Spot| match part {
        Some(i) => tied_to(p, i, hold, job),
        None => tied_to_any(p, hold, job),
    };
    Some(match best.0?.2 {
        Found::Point(p) => Caught::Point(tied(p)),
        Found::Edge([a, b], across) => Caught::Edge {
            ends: [tied(a), tied(b)],
            across,
        },
        Found::Circle(middle, rim, whole) => Caught::Circle {
            middle: tied(middle),
            rim: tied(rim),
            whole,
        },
    })
}

/// The place of the parts that is at a place on a view, for a note or a
/// symbol to stand at: a point as [`catch`] finds one, or anywhere along an
/// edge or a circle; and with `surface`, anywhere on the surface there.
pub fn touch(
    at: DVec2,
    view: &Placed,
    reach: f64,
    surface: bool,
    job: &Job,
    seen: &mut Seen,
) -> Option<Anchor> {
    if let Some(Caught::Point(a)) = catch(at, view, reach * 0.5, job, seen) {
        return Some(a);
    }
    match catch(at, view, reach, job, seen) {
        Some(Caught::Point(a)) => return Some(a),
        Some(Caught::Circle { rim, .. }) => return Some(rim),
        Some(Caught::Edge { ends: [a, b], .. }) => {
            let (u, v) = (view.see(a.at), view.see(b.at));
            let d = v - u;
            let t = ((at - u).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0);
            return Some(tie(a.at.lerp(b.at, t), job, seen));
        }
        None => {}
    }
    if !surface {
        return None;
    }
    let (toward, right) = view.side.basis();
    let page = view.to_page(at);
    let flat = right * page.x + view.side.up() * page.y;
    let mut best: Option<(f64, usize)> = None;
    for (i, part) in job.parts.iter().enumerate() {
        // How near the viewer each face that is there is.
        let mut depths: Vec<f64> = Vec::new();
        for f in 0..part.mesh.num_faces() {
            let corner = |v: &u32| {
                let p = part.mesh.positions()[*v as usize].as_dvec3();
                part.place.transform_point3(p)
            };
            let ring: Vec<DVec3> = part.mesh.face_verts(f).iter().map(corner).collect();
            depths.extend(depth_in(&ring, page, view, toward));
        }
        let front = match view.depth {
            Some(cut) => {
                // Within the part at the cut, it is the cut's own face.
                let before = depths.iter().filter(|d| **d > cut + 1e-7).count();
                if before % 2 == 1 {
                    Some(cut)
                } else {
                    let left = depths.into_iter().filter(|d| *d <= cut + 1e-7);
                    left.reduce(f64::max)
                }
            }
            None => depths.into_iter().reduce(f64::max),
        };
        if let Some(d) = front {
            if best.is_none_or(|(b, _)| d > b) {
                best = Some((d, i));
            }
        }
    }
    let (depth, part) = best?;
    Some(tied_to(flat + toward * depth, part, Hold::Place, job))
}

/// How near the viewer a face is at a place of the page, if it is there.
fn depth_in(ring: &[DVec3], page: DVec2, view: &Placed, toward: DVec3) -> Option<f64> {
    let on: Vec<DVec2> = ring.iter().map(|p| view.side.project(*p)).collect();
    let mut inside = false;
    for i in 0..on.len() {
        let (a, b) = (on[i], on[(i + 1) % on.len()]);
        if (a.y <= page.y) != (b.y <= page.y)
            && page.x < a.x + (b.x - a.x) * (page.y - a.y) / (b.y - a.y)
        {
            inside = !inside;
        }
    }
    if !inside {
        return None;
    }
    let normal: DVec3 = (1..ring.len() - 1)
        .map(|k| (ring[k] - ring[0]).cross(ring[k + 1] - ring[0]))
        .sum();
    let slope = normal.dot(toward);
    if slope.abs() < 1e-18 {
        return None;
    }
    let (_, right) = view.side.basis();
    let flat = right * page.x + view.side.up() * page.y;
    Some((ring[0] - flat).dot(normal) / slope)
}

/// How large a part is, from corner to corner.
fn size_of(part: usize, job: &Job) -> f64 {
    let part = &job.parts[part];
    let across = part.mesh.bounds().size().as_dvec3();
    part.place.transform_vector3(across).length()
}

/// A point of the world tied to the part it is on: to the corner, the middle
/// or the circle that is there, if one is. Of several parts there, the
/// smallest.
pub fn tie(p: DVec3, job: &Job, seen: &mut Seen) -> Anchor {
    let (marks, rounds) = (seen.marks(job), seen.rounds(job));
    let slack = 2e-6 + p.length() * 1e-6;
    let near = |q: DVec3| q.distance(p) < slack;
    let mut best: Option<(u8, f64, Option<usize>, Hold)> = None;
    let mut offer = |rank: u8, part: Option<usize>, hold: Hold| {
        let size = part.map_or(f64::MAX, |i| size_of(i, job));
        if best.is_none_or(|(r, s, ..)| (rank, size) < (r, s)) {
            best = Some((rank, size, part, hold));
        }
    };
    for (q, part) in &marks.corners {
        if near(*q) {
            offer(0, Some(*part), Hold::Corner);
        }
    }
    for r in rounds.iter() {
        for (end, middle) in r.ends.into_iter().enumerate() {
            if near(middle) {
                offer(0, r.part, Hold::Centre);
            }
            let from = p - middle;
            let out = from.length();
            if from.dot(r.axis).abs() < slack
                && r.radii(end).any(|r| (out - r).abs() < r * 1e-3 + slack)
            {
                offer(1, r.part, Hold::Rim);
            }
        }
    }
    for e in &marks.edges {
        if near((e.a + e.b) * 0.5) {
            offer(2, Some(e.part), Hold::Middle);
        }
    }
    match best {
        Some((_, _, Some(part), hold)) => tied_to(p, part, hold, job),
        Some((.., hold)) => tied_to_any(p, hold, job),
        None => tied_to_any(p, Hold::Place, job),
    }
}

/// Tied to the smallest part that has it within, or to the place alone.
fn tied_to_any(p: DVec3, hold: Hold, job: &Job) -> Anchor {
    let within = |i: &usize| {
        let part = &job.parts[*i];
        let b = part.mesh.bounds();
        let q = part.place.inverse().transform_point3(p);
        let slack = b.size().as_dvec3().length() * 1e-4 + 1e-6;
        q.cmpge(b.min.as_dvec3() - slack).all() && q.cmple(b.max.as_dvec3() + slack).all()
    };
    (0..job.parts.len())
        .filter(within)
        .min_by(|a, b| size_of(*a, job).total_cmp(&size_of(*b, job)))
        .map_or(Anchor::free(p), |i| tied_to(p, i, hold, job))
}

fn tied_to(p: DVec3, part: usize, hold: Hold, job: &Job) -> Anchor {
    let part = &job.parts[part];
    let Some(of) = part.of else {
        return Anchor::free(p);
    };
    let local = part.place.inverse().transform_point3(p);
    let b = part.mesh.bounds();
    let (lo, size) = (b.min.as_dvec3(), b.size().as_dvec3());
    let mut share = (local - lo) / size.max(DVec3::splat(1e-9));
    for i in 0..3 {
        if size[i] <= 1e-9 {
            share[i] = 0.0;
        }
    }
    Anchor {
        at: p,
        of: Some(of),
        local,
        share,
        hold,
    }
}

/// Where what an anchor is tied to would be by now, if it went with its part
/// and grew with it. None when its part is no longer drawn.
fn expected(anchor: &Anchor, job: &Job) -> Option<(DVec3, usize)> {
    let of = anchor.of?;
    let i = job.parts.iter().position(|p| p.of == Some(of))?;
    let part = &job.parts[i];
    let b = part.mesh.bounds();
    let (lo, size) = (b.min.as_dvec3(), b.size().as_dvec3());
    let there = lo + size * anchor.share;
    let same = there.distance(anchor.local) <= size.length() * 1e-5;
    let at = if same { anchor.local } else { there };
    Some((part.place.transform_point3(at), i))
}

/// Where what something is tied to is by now, in the world, and whether it
/// was found: the corner, or the middle of a circle, nearest to where it
/// would be. `moved` is how far what it goes with is known to have moved on
/// its part.
fn found(anchor: &Anchor, moved: DVec3, job: &Job, seen: &mut Seen) -> (DVec3, bool) {
    let Some((want, i)) = expected(anchor, job) else {
        return (anchor.at, anchor.of.is_none());
    };
    let want = want + moved;
    let reach = size_of(i, job) * 0.2;
    let mut best: Option<(f64, DVec3)> = None;
    let mut offer = |p: DVec3| {
        let d = p.distance(want);
        if d < reach && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, p));
        }
    };
    let on_it = |r: &&Round| r.part.is_none_or(|p| p == i);
    match anchor.hold {
        Hold::Place => return (want, true),
        Hold::Corner => {
            let marks = seen.marks(job);
            let own = marks.corners.iter().filter(|(_, p)| *p == i);
            own.for_each(|(p, _)| offer(*p));
        }
        Hold::Middle => {
            let marks = seen.marks(job);
            let own = marks.edges.iter().filter(|e| e.part == i);
            own.for_each(|e| offer((e.a + e.b) * 0.5));
        }
        Hold::Centre => {
            let rounds = seen.rounds(job);
            let ends = rounds.iter().filter(on_it).flat_map(|r| r.ends);
            ends.for_each(&mut offer);
        }
        Hold::Rim => {
            for r in seen.rounds(job).iter().filter(on_it) {
                for (end, middle) in r.ends.into_iter().enumerate() {
                    let from = want - middle;
                    let out = from - r.axis * from.dot(r.axis);
                    if let Some(out) = out.try_normalize() {
                        r.radii(end).for_each(|r| offer(middle + out * r));
                    }
                }
            }
        }
    }
    best.map_or((want, false), |(_, p)| (p, true))
}

/// Where the points of something written on a sheet are by now, in the
/// world, and whether all that they were tied to is still there.
pub fn resolve(anchors: &[Anchor], job: &Job, seen: &mut Seen) -> (Vec<DVec3>, bool) {
    let mut all = true;
    let mut out: Vec<DVec3> = Vec::with_capacity(anchors.len());
    for (k, a) in anchors.iter().enumerate() {
        // A circle's point goes where the circle's middle went.
        let moved = match anchors.first() {
            Some(first) if k == 1 && first.hold == Hold::Centre && a.hold == Hold::Rim => {
                expected(first, job).map_or(DVec3::ZERO, |(p, _)| out[0] - p)
            }
            _ => DVec3::ZERO,
        };
        let (p, sure) = found(a, moved, job, seen);
        all &= sure;
        out.push(p);
    }
    (out, all)
}
