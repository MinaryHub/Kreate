//! A curved face, cut out of its surface.
//!
//! A face's loops are taken onto its surface's parameters, where the surface
//! lies flat. A surface that closes on itself is opened there first: along a
//! cut from one loop to the other where two go round it (a pipe), and up to
//! the point it draws together in where only one does (a cone's side). A ball
//! has no seam and no poles of its own, and is spread out from a point the
//! face leaves free instead. What that makes is an outline with holes, like a
//! flat face's, and it is filled with triangles that are then split until
//! they follow the surface.
//!
//! Which side of a loop the face is on, the file says by the way the loop
//! runs: on a ball or a ring there are two, and both are faces.

use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};

use glam::{DVec2, DVec3};

use super::{area, edge_key, newell, orient, triangulate, Frame, Loop, Reader, Refiner, Surface};

/// A loop on a surface's parameters, run so that the face is to its left.
struct Ring {
    uv: Vec<DVec2>,
    /// Each point's vertex in the mesh.
    ids: Vec<u32>,
    /// How far on the loop is when it is back where it set out: a period of
    /// the surface where it goes round it, and nothing where it does not.
    turn: DVec2,
}

impl Ring {
    fn reverse(&mut self) {
        self.uv.reverse();
        self.ids.reverse();
        self.turn = -self.turn;
    }

    fn shift(&mut self, by: DVec2) {
        for q in &mut self.uv {
            *q += by;
        }
    }

    /// Leaves out where the loop runs into the face and back the way it came:
    /// there is no edge there, only more of the face on either side.
    fn drop_spurs(&mut self) {
        let mut kept: Vec<(DVec2, u32)> = Vec::with_capacity(self.uv.len());
        let back = |a: (DVec2, u32), b: (DVec2, u32), by: DVec2| {
            a.1 == b.1 && (a.0 + by).distance_squared(b.0) <= 1e-18 * b.0.length_squared()
        };
        for p in self.uv.iter().copied().zip(self.ids.iter().copied()) {
            if kept.len() > 1 && back(kept[kept.len() - 2], p, DVec2::ZERO) {
                kept.pop();
            } else {
                kept.push(p);
            }
        }
        // The same across the place where the loop was begun.
        let mut from = 0;
        while kept.len() - from > 3 {
            let (first, last) = (kept[from], kept[kept.len() - 1]);
            if back(first, kept[kept.len() - 2], self.turn) {
                kept.pop();
            } else if back(kept[from + 1], last, self.turn) {
                from += 1;
            } else {
                break;
            }
        }
        (self.uv, self.ids) = kept.into_iter().skip(from).unzip();
    }

    /// The point after the `i`th, the first again after the last.
    fn after(&self, i: usize) -> DVec2 {
        match self.uv.get(i + 1) {
            Some(q) => *q,
            None => self.uv[0] + self.turn,
        }
    }

    /// The loop from its `i`th point once round to that point again.
    fn round(&self, i: usize) -> impl Iterator<Item = (DVec2, u32)> + '_ {
        let n = self.uv.len();
        (i..=i + n).map(move |k| {
            let on = if k < n { DVec2::ZERO } else { self.turn };
            (self.uv[k % n] + on, self.ids[k % n])
        })
    }

    /// Where on the other parameter a loop runs that goes round along `a`:
    /// the middle over the whole of its way.
    fn level(&self, a: usize) -> f64 {
        let mut sum = 0.0;
        for (i, p) in self.uv.iter().enumerate() {
            let q = self.after(i);
            sum += (q[a] - p[a]) * (p[1 - a] + q[1 - a]) * 0.5;
        }
        sum / self.turn[a]
    }

    fn bounds(&self) -> (DVec2, DVec2) {
        self.uv
            .iter()
            .fold((DVec2::MAX, DVec2::MIN), |(lo, hi), q| {
                (lo.min(*q), hi.max(*q))
            })
    }

    /// Moves a hole round the surface to where it lies in the outline.
    fn settle(&mut self, outer: &Ring, periods: [Option<f64>; 2]) {
        if periods == [None, None] {
            return;
        }
        let (lo, hi) = outer.bounds();
        let step = (self.uv.len() / 5).max(1);
        let looks: Vec<DVec2> = self.uv.iter().step_by(step).copied().collect();
        let (here, there) = self.bounds();
        let mut best = (0, DVec2::ZERO);
        for x in turns(periods[0], lo.x - there.x, hi.x - here.x) {
            for y in turns(periods[1], lo.y - there.y, hi.y - here.y) {
                let by = DVec2::new(x, y);
                let inside = looks.iter().filter(|q| holds(&outer.uv, **q + by)).count();
                if inside > best.0 {
                    best = (inside, by);
                }
            }
        }
        if best.0 == 0 {
            let off = (lo + hi - here - there) * 0.5;
            for (a, period) in periods.iter().enumerate() {
                if let Some(p) = period {
                    best.1[a] = (off[a] / p).round() * p;
                }
            }
        }
        self.shift(best.1);
    }
}

/// The whole turns between two shifts, both included; none but no turn at
/// all for a parameter that does not come round.
fn turns(period: Option<f64>, from: f64, to: f64) -> impl Iterator<Item = f64> {
    let (p, first, last) = match period {
        Some(p) => (p, (from / p).ceil() as i64, (to / p).floor() as i64),
        None => (0.0, 0, 0),
    };
    (first..=last).map(move |k| k as f64 * p)
}

/// Whether a polygon holds a point.
fn holds(polygon: &[DVec2], q: DVec2) -> bool {
    let mut inside = false;
    let mut a = polygon[polygon.len() - 1];
    for b in polygon {
        if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        a = *b;
    }
    inside
}

/// Whether two segments meet, an end of one on the other included.
fn meet(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let long = (b - a).length().max((d - c).length());
    let apart = |p: DVec2, q: DVec2, x: DVec2, y: DVec2| {
        let (x, y) = (orient(p, q, x), orient(p, q, y));
        let least = (q - p).length() * long * 1e-9;
        (x > least && y > least) || (x < -least && y < -least)
    };
    if apart(a, b, c, d) || apart(c, d, a, b) {
        return false;
    }
    // On one line, they can still lie one after the other.
    let clear = |i: usize| a[i].max(b[i]) < c[i].min(d[i]) || c[i].max(d[i]) < a[i].min(b[i]);
    !(clear(0) || clear(1))
}

/// What a cut has to keep clear of, in lengths rather than parameters.
struct Ground<'r> {
    rings: Vec<&'r Ring>,
    periods: [Option<f64>; 2],
    scale: DVec2,
}

impl Ground<'_> {
    /// Whether the straight way from `a` to `b` meets no loop but where it
    /// sets out and where it arrives.
    fn clear(&self, a: DVec2, b: DVec2) -> bool {
        let (lo, hi) = (a.min(b), a.max(b));
        let [a, b] = [a, b].map(|q| q * self.scale);
        let way = b - a;
        let least = 1e-9 * (a.abs().max_element() + b.abs().max_element());
        let same = |p: DVec2, q: DVec2| (p - q).abs().max_element() <= least;
        for r in &self.rings {
            for (i, c) in r.uv.iter().enumerate() {
                let (c, d) = (*c, r.after(i));
                let (from, to) = (c.min(d), c.max(d));
                for x in turns(self.periods[0], lo.x - to.x, hi.x - from.x) {
                    for y in turns(self.periods[1], lo.y - to.y, hi.y - from.y) {
                        let by = DVec2::new(x, y);
                        let [c, d] = [c, d].map(|q| (q + by) * self.scale);
                        // From the point they share, side by side.
                        let along = |shared: DVec2, on: DVec2| {
                            let away = if same(shared, a) { way } else { -way };
                            away.perp_dot(on).abs() <= 1e-9 * way.length() * on.length()
                                && away.dot(on) > 0.0
                        };
                        let blocked = match [c, d].map(|q| same(q, a) || same(q, b)) {
                            [false, false] => meet(a, b, c, d),
                            [true, false] => along(c, d - c),
                            [false, true] => along(d, c - d),
                            [true, true] => true,
                        };
                        if blocked {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

/// Loops without the stretches they run both there and back, which is how a
/// seam is written: what is left is what bounds the face.
fn without_seams(loops: Vec<Vec<u32>>) -> Result<Vec<Vec<u32>>, ()> {
    fn steps(l: &[u32]) -> impl Iterator<Item = (u32, u32)> + '_ {
        l.iter()
            .copied()
            .zip(l.iter().copied().cycle().skip(1))
            .filter(|(a, b)| a != b)
    }
    let all: HashSet<(u32, u32)> = loops.iter().flat_map(|l| steps(l)).collect();
    if !all.iter().any(|(a, b)| all.contains(&(*b, *a))) {
        return Ok(loops);
    }
    let left: Vec<(u32, u32)> = loops
        .iter()
        .flat_map(|l| steps(l))
        .filter(|(a, b)| !all.contains(&(*b, *a)))
        .collect();
    // The steps from each vertex, the first of them last to be taken first.
    let mut from: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, (a, _)) in left.iter().enumerate().rev() {
        from.entry(*a).or_default().push(i);
    }
    let mut used = vec![false; left.len()];
    let mut out = Vec::new();
    for first in 0..left.len() {
        if used[first] {
            continue;
        }
        let mut ring = Vec::new();
        let mut at = first;
        loop {
            used[at] = true;
            ring.push(left[at].0);
            if left[at].1 == left[first].0 {
                break;
            }
            let on = from.get_mut(&left[at].1).ok_or(())?;
            at = loop {
                let i = on.pop().ok_or(())?;
                if !used[i] {
                    break i;
                }
            };
        }
        if ring.len() >= 3 {
            out.push(ring);
        }
    }
    Ok(out)
}

/// The ways from a ball's middle that are farthest from the loops of a face
/// on it, one clear of the face and one to it, each with how far that is on a
/// ball of size one. The loops are given by the ways to their points, and run
/// with the face to their left as seen from outside.
fn widest(loops: &[Vec<DVec3>]) -> [(f64, DVec3); 2] {
    let mut best = [(0.0f64, DVec3::Z); 2];
    let mut look = |way: DVec3| {
        let near = loops
            .iter()
            .flatten()
            .map(|p| p.distance(way))
            .fold(f64::MAX, f64::min);
        if near <= best[0].0.min(best[1].0) {
            return;
        }
        // Spread out from there, the loop with the face inside runs round it.
        let s = Surface::Ball(Frame::new(DVec3::ZERO, -way, None), 1.0);
        let free = loops
            .iter()
            .any(|l| area(&l.iter().map(|p| s.invert(*p, None)).collect::<Vec<_>>()) > 0.0);
        let side = &mut best[usize::from(!free)];
        if near > side.0 {
            *side = (near, way);
        }
    };
    // Across from where a loop faces, which for a circle is as far as it gets,
    // and points all over the ball for those that wind about.
    for l in loops {
        if let Some(n) = newell(l).try_normalize() {
            look(-n);
            look(n);
        }
    }
    let golden = PI * (3.0 - 5f64.sqrt());
    for i in 0..400 {
        let z = 1.0 - (f64::from(i) + 0.5) / 200.0;
        let r = (1.0 - z * z).sqrt();
        let (y, x) = (golden * f64::from(i)).sin_cos();
        look(DVec3::new(x * r, y * r, z));
    }
    best
}

impl Reader<'_> {
    /// A face on a curved surface: `same` where it faces as its surface does,
    /// `flip` where the shell it is in turns it round. Nothing is made of one
    /// whose loops do not fit together on the surface.
    pub(super) fn curved(
        &mut self,
        s: &Surface,
        loops: &[Loop],
        same: bool,
        flip: bool,
        mat: i32,
    ) -> Result<(), ()> {
        let sense = same != flip;
        if let Surface::Sphere(f, r) = s {
            let loops = loops
                .iter()
                .map(|l| {
                    let mut ids = l.ids.clone();
                    if same != l.orient {
                        ids.reverse();
                    }
                    ids
                })
                .collect();
            return self.ball(*f, *r, without_seams(loops)?, sense, mat);
        }
        let mut rings = Vec::with_capacity(loops.len());
        for l in loops {
            let mut ring = self.ring(s, l)?;
            ring.drop_spurs();
            if ring.uv.len() < 3 {
                continue;
            }
            if same != l.orient {
                ring.reverse();
            }
            rings.push(ring);
        }
        let outer = self.outline(s, &mut rings)?;
        self.fill(s, outer, rings, sense, mat);
        Ok(())
    }

    /// A face on a ball, `loops` its bounds, each with the face to its left;
    /// the whole ball without any.
    fn ball(
        &mut self,
        f: Frame,
        r: f64,
        mut loops: Vec<Vec<u32>>,
        sense: bool,
        mat: i32,
    ) -> Result<(), ()> {
        if !(r > 0.0 && r.is_finite()) {
            return Err(());
        }
        if loops.is_empty() {
            // Two halves that meet along a circle.
            let mut circle = self.circle(f, r);
            self.spread(f, r, vec![circle.clone()], -f.z, sense, mat)?;
            circle.reverse();
            return self.spread(f, r, vec![circle], f.z, sense, mat);
        }
        let ways: Vec<Vec<DVec3>> = loops
            .iter()
            .map(|l| {
                l.iter()
                    .map(|i| (self.mesh.positions[*i as usize] - f.o).try_normalize())
                    .collect::<Option<_>>()
            })
            .collect::<Option<_>>()
            .ok_or(())?;
        let [(room, mut free), (within, on)] = widest(&ways);
        if room < 0.6 && room < within {
            // Only slits are free, and spread out from one of those its edges
            // would be all there is to see. So a round piece is cut from the
            // middle of the face, and what is left is spread out from there.
            let wide = within.min(1.0) * 0.7;
            let (small, high) = (r * wide, r * (1.0 - wide * wide).sqrt());
            let mut circle = self.circle(Frame::new(f.o + on * high, on, None), small);
            self.spread(f, r, vec![circle.clone()], -on, sense, mat)?;
            circle.reverse();
            loops.push(circle);
            free = on;
        }
        self.spread(f, r, loops, free, sense, mat)
    }

    /// A face on a ball, spread out on a plane from the way `free` leads to.
    fn spread(
        &mut self,
        f: Frame,
        r: f64,
        loops: Vec<Vec<u32>>,
        free: DVec3,
        sense: bool,
        mat: i32,
    ) -> Result<(), ()> {
        let s = Surface::Ball(Frame::new(f.o, -free, None), r);
        let mut rings: Vec<Ring> = loops
            .into_iter()
            .map(|ids| Ring {
                uv: ids
                    .iter()
                    .map(|i| s.invert(self.mesh.positions[*i as usize], None))
                    .collect(),
                ids,
                turn: DVec2::ZERO,
            })
            .collect();
        if !rings.iter().flat_map(|r| &r.uv).all(|q| q.is_finite()) {
            return Err(());
        }
        let outer = (0..rings.len())
            .max_by(|a, b| area(&rings[*a].uv).total_cmp(&area(&rings[*b].uv)))
            .ok_or(())?;
        let outer = rings.remove(outer);
        self.fill(&s, outer, rings, sense, mat);
        Ok(())
    }

    /// New points along a circle, anticlockwise about its frame's z.
    fn circle(&mut self, f: Frame, r: f64) -> Vec<u32> {
        let n = self.segments(r, TAU).max(12);
        (0..n)
            .map(|i| {
                let (y, x) = (TAU * i as f64 / n as f64).sin_cos();
                self.mesh.vertex(f.at(DVec3::new(x * r, y * r, 0.0)))
            })
            .collect()
    }

    /// A loop's points on the surface's parameters, unwrapped where the
    /// surface closes on itself.
    fn ring(&self, s: &Surface, l: &Loop) -> Result<Ring, ()> {
        let n = l.pts.len();
        let periods = s.periods();
        let mut uv = Vec::with_capacity(n);
        let mut hint = None;
        for p in &l.pts {
            let q = s.invert(*p, hint);
            if !q.is_finite() {
                return Err(());
            }
            uv.push(q);
            hint = Some(q);
        }
        let mut singular: Vec<Option<usize>> = l
            .pts
            .iter()
            .zip(&uv)
            .map(|(p, q)| s.singular(*p, *q, self.tol * 0.01))
            .collect();
        let start = singular.iter().position(|s| s.is_none()).ok_or(())?;
        let mut ids = l.ids.clone();
        uv.rotate_left(start);
        ids.rotate_left(start);
        singular.rotate_left(start);

        let mut turn = DVec2::ZERO;
        for (a, period) in periods.iter().enumerate() {
            let Some(p) = *period else { continue };
            let mut prev = uv[0][a];
            for i in 1..n {
                if singular[i] == Some(a) {
                    continue;
                }
                let x = uv[i][a] - p * ((uv[i][a] - prev) / p).round();
                uv[i][a] = x;
                prev = x;
            }
            let d = uv[0][a] - prev;
            let wrapped = d - p * (d / p).round();
            turn[a] = ((prev + wrapped - uv[0][a]) / p).round() * p;
        }

        // A loop that passes through the axis can come back on the other side
        // of the seam: a cone's side from its rim up the seam to the apex and
        // down again. Its angle is free at the axis, so that is where it goes
        // round — not at the seam, where it would fold the face over itself.
        for k in 0..2 {
            if turn[k] == 0.0 {
                continue;
            }
            if let Some(first) = singular.iter().position(|s| *s == Some(k)) {
                for i in first + 1..n {
                    if singular[i] != Some(k) {
                        uv[i][k] -= turn[k];
                    }
                }
                turn[k] = 0.0;
            }
        }

        // A loop that is only the seam, from pole to pole and back — all of a
        // surface turned about an axis — has no width: the way back is the
        // seam's other side.
        for (k, period) in periods.iter().enumerate() {
            let Some(p) = *period else { continue };
            let poles: Vec<usize> = (0..n).filter(|i| singular[*i] == Some(k)).collect();
            if poles.len() < 2 || turn[k] != 0.0 {
                continue;
            }
            let (lo, hi) = (0..n)
                .filter(|i| singular[*i] != Some(k))
                .fold((f64::MAX, f64::MIN), |(lo, hi), i| {
                    (lo.min(uv[i][k]), hi.max(uv[i][k]))
                });
            if hi - lo < p * 1e-6 {
                for q in &mut uv[poles[0] + 1..poles[1]] {
                    q[k] += p;
                }
            }
        }

        // A point on the axis is where the loop crosses it: its angle is that
        // of the way in, that of the way out and all those between.
        let mut out = Ring {
            uv: Vec::with_capacity(n + 4),
            ids: Vec::with_capacity(n + 4),
            turn,
        };
        for i in 0..n {
            let Some(k) = singular[i] else {
                out.uv.push(uv[i]);
                out.ids.push(ids[i]);
                continue;
            };
            let before = out.uv.last().map_or(uv[0][k], |q| q[k]);
            let after = (i + 1..n)
                .find(|j| singular[*j] != Some(k))
                .map_or(uv[0][k] + turn[k], |j| uv[j][k]);
            let whole = periods[k].unwrap_or(s.spans()[k]);
            let steps = ((after - before).abs() / whole * 24.0)
                .ceil()
                .clamp(1.0, 96.0) as usize;
            for step in 0..=steps {
                let mut q = uv[i];
                q[k] = before + (after - before) * step as f64 / steps as f64;
                out.uv.push(q);
                out.ids.push(ids[i]);
            }
        }
        Ok(out)
    }

    /// The one outline round the face, made of the loops that bound it and
    /// taken out of `rings`: what is left there are its holes.
    fn outline(&mut self, s: &Surface, rings: &mut Vec<Ring>) -> Result<Ring, ()> {
        let Some(a) = (0..2).find(|a| rings.iter().any(|r| r.turn[*a] != 0.0)) else {
            // Where the face is outside every loop there is, it is all of its
            // surface but those.
            if s.periods() == [None, None] || rings.iter().any(|r| area(&r.uv) >= 0.0) {
                return largest(rings);
            }
            return match self.whole(s, rings) {
                Ok(outer) => Ok(outer),
                Err(()) => largest(rings),
            };
        };
        let p = s.periods()[a].ok_or(())?;
        let once = |r: &Ring| (r.turn[a].abs() / p).round() == 1.0;
        if rings.iter().any(|r| r.turn[1 - a] != 0.0) {
            return Err(());
        }
        let round: Vec<usize> = (0..rings.len())
            .filter(|i| rings[*i].turn[a] != 0.0)
            .collect();
        if !round.iter().all(|i| once(&rings[*i])) {
            return Err(());
        }
        match round[..] {
            [one] => {
                let r = rings.remove(one);
                self.close_at_pole(s, r, rings, a)
            }
            [one, two] => {
                let r2 = rings.remove(two);
                let r1 = rings.remove(one);
                self.band(s, r1, r2, rings, a)
            }
            _ => Err(()),
        }
    }

    /// One loop that goes once around the surface — a cone's side — closed off
    /// at the point the surface draws together in on the face's side.
    fn close_at_pole(
        &mut self,
        s: &Surface,
        r: Ring,
        holes: &[Ring],
        a: usize,
    ) -> Result<Ring, ()> {
        let b = 1 - a;
        // The face lies to the left of its loop.
        let high = (r.turn[a] > 0.0) == (a == 0);
        let is_pole = |t: &f64| {
            let mut q = r.uv[0];
            q[b] = *t;
            s.singular(s.eval(q), q, self.tol * 0.01) == Some(a)
        };
        let (lo, hi) = s.limits(b);
        let (lo, hi) = (lo.filter(is_pole), hi.filter(is_pole));
        // A cone has the one apex, whatever its loop says.
        let end = if high { hi.or(lo) } else { lo.or(hi) }.ok_or(())?;

        let mut order: Vec<usize> = (0..r.uv.len()).collect();
        let far = |i: &usize| (r.uv[*i][b] - end).abs();
        order.sort_by(|i, j| far(i).total_cmp(&far(j)));
        let to_end = |mut q: DVec2| {
            q[b] = end;
            q
        };
        let ground = Ground {
            rings: std::iter::once(&r).chain(holes).collect(),
            periods: s.periods(),
            scale: self.metric(s, &r.uv),
        };
        let from = order
            .iter()
            .take(400)
            .copied()
            .find(|i| ground.clear(r.uv[*i], to_end(r.uv[*i])))
            .unwrap_or(order[0]);
        let mut points: Vec<(DVec2, u32)> = r.round(from).collect();
        let (first, last) = (points[0].0, points[points.len() - 1].0);
        let pole = self.mesh.vertex(s.eval(to_end(last)));
        // Back along the pole, stopping across from each point of the loop:
        // straight up from there is how a cone is ruled.
        let mut side = vec![to_end(last)];
        for (q, _) in points.iter().rev() {
            let on = (first[a] - last[a]).signum();
            if (q[a] - side[side.len() - 1][a]) * on > 0.0 && (first[a] - q[a]) * on > 0.0 {
                side.push(to_end(*q));
            }
        }
        side.push(to_end(first));
        let cut = self.cut(s, last, to_end(last));
        points.extend(cut.iter().copied());
        points.extend(side.into_iter().map(|q| (q, pole)));
        points.extend(cut.iter().rev().map(|(q, id)| (*q - r.turn, *id)));
        Ok(outline_of(points))
    }

    /// Two loops that each go once around — a pipe between two circles —
    /// joined by a cut into one.
    fn band(
        &mut self,
        s: &Surface,
        r1: Ring,
        mut r2: Ring,
        holes: &[Ring],
        a: usize,
    ) -> Result<Ring, ()> {
        let b = 1 - a;
        let periods = s.periods();
        if (r2.turn[a] > 0.0) == (r1.turn[a] > 0.0) {
            // The face cannot be to the left of both, nor between them.
            r2.reverse();
        } else if let Some(p) = periods[b] {
            // On a ring there is a face on either side of the two. This one goes
            // on from the first to its left until it comes to the second,
            // all the way round where they are in one place.
            let ahead = if (r1.turn[a] > 0.0) == (a == 0) {
                1.0
            } else {
                -1.0
            };
            let gap = r2.level(a) - r1.level(a);
            let on = (gap * ahead).rem_euclid(p);
            let on = if on < p * 1e-9 { p } else { on };
            let mut by = DVec2::ZERO;
            by[b] = ((on * ahead - gap) / p).round() * p;
            r2.shift(by);
        }
        let scale = self.metric(s, &r1.uv);
        let ground = Ground {
            rings: [&r1, &r2].into_iter().chain(holes).collect(),
            periods,
            scale,
        };
        let p = periods[a].ok_or(())?;
        // The second loop's point brought round to beside one of the first.
        let beside = |i: usize, j: usize| {
            let mut q = r2.uv[j];
            q[a] += ((r1.uv[i][a] - q[a]) / p).round() * p;
            q
        };
        let some = |n: usize, of: usize| (0..n).step_by((n / of).max(1));
        let far = |i: usize, j: usize| ((beside(i, j) - r1.uv[i]) * scale).length_squared();
        let mut ways: Vec<(f64, usize, usize)> = some(r1.uv.len(), 128)
            .filter_map(|i| {
                (0..r2.uv.len())
                    .map(|j| (far(i, j), i, j))
                    .min_by(|x, y| x.0.total_cmp(&y.0))
            })
            .collect();
        ways.sort_by(|x, y| x.0.total_cmp(&y.0));
        let shortest = *ways.first().ok_or(())?;
        let clear = |(_, i, j): &(f64, usize, usize)| {
            r1.ids[*i] == r2.ids[*j] || ground.clear(r1.uv[*i], beside(*i, *j))
        };
        let (_, i, j) = ways.into_iter().find(clear).unwrap_or_else(|| {
            // Holes stand in all of those: any two points of the loops.
            let mut ways: Vec<(f64, usize, usize)> = some(r1.uv.len(), 48)
                .flat_map(|i| some(r2.uv.len(), 48).map(move |j| (i, j)))
                .map(|(i, j)| (far(i, j), i, j))
                .collect();
            ways.sort_by(|x, y| x.0.total_cmp(&y.0));
            ways.into_iter().find(clear).unwrap_or(shortest)
        });

        // Once round the first, across, once round the second and back.
        let across = beside(i, j) - r2.uv[j];
        let mut points: Vec<(DVec2, u32)> = r1.round(i).collect();
        let (last, id) = points[points.len() - 1];
        let there: Vec<(DVec2, u32)> = r2
            .round(j)
            .map(|(q, id)| (q + across + r1.turn, id))
            .collect();
        let cut = if id == there[0].1 {
            Vec::new()
        } else {
            self.cut(s, last, there[0].0)
        };
        points.extend(cut.iter().copied());
        points.extend(there);
        points.extend(cut.iter().rev().map(|(q, id)| (*q - r1.turn, *id)));
        Ok(outline_of(points))
    }

    /// All of a surface that closes on itself, but for the holes: opened along
    /// lines that keep clear of them.
    fn whole(&mut self, s: &Surface, holes: &[Ring]) -> Result<Ring, ()> {
        let periods = s.periods();
        // The middle of the widest stretch of a parameter no hole reaches
        // into, or its beginning where there is no hole.
        let open = |a: usize, p: f64| -> Option<f64> {
            let mut taken: Vec<(f64, f64)> = holes
                .iter()
                .map(|h| {
                    let (lo, hi) = h.bounds();
                    let from = lo[a].rem_euclid(p);
                    (from, from + hi[a] - lo[a])
                })
                .collect();
            taken.sort_by(|x, y| x.0.total_cmp(&y.0));
            let Some(first) = taken.first().copied() else {
                return Some(s.limits(a).0.unwrap_or(0.0));
            };
            let mut reach = first.1;
            let mut best = (0.0, 0.0);
            for (from, to) in taken
                .into_iter()
                .skip(1)
                .chain([(first.0 + p, first.1 + p)])
            {
                if from - reach > best.0 {
                    best = (from - reach, (from + reach) * 0.5);
                }
                reach = reach.max(to);
            }
            (best.0 > p * 1e-6).then_some(best.1)
        };
        let points = match periods {
            [Some(p), Some(q)] => {
                let at = DVec2::new(open(0, p).ok_or(())?, open(1, q).ok_or(())?);
                let (x, y) = (DVec2::new(p, 0.0), DVec2::new(0.0, q));
                let corner = self.mesh.vertex(s.eval(at));
                let along = self.cut(s, at, at + x);
                let up = self.cut(s, at, at + y);
                let on = |cut: &[(DVec2, u32)], by: DVec2| -> Vec<(DVec2, u32)> {
                    cut.iter().map(|(q, id)| (*q + by, *id)).collect()
                };
                let mut points = vec![(at, corner)];
                points.extend(on(&along, DVec2::ZERO));
                points.push((at + x, corner));
                points.extend(on(&up, x));
                points.push((at + x + y, corner));
                points.extend(on(&along, y).into_iter().rev());
                points.push((at + y, corner));
                points.extend(on(&up, DVec2::ZERO).into_iter().rev());
                points
            }
            [Some(p), None] | [None, Some(p)] => {
                let a = usize::from(periods[0].is_none());
                let (lo, hi) = s.limits(1 - a);
                let (lo, hi) = (lo.ok_or(())?, hi.ok_or(())?);
                let mut ends = [DVec2::ZERO; 2];
                for (q, end) in ends.iter_mut().zip([lo, hi]) {
                    q[a] = open(a, p).ok_or(())?;
                    q[1 - a] = end;
                }
                let is_pole = |q: DVec2| s.singular(s.eval(q), q, self.tol * 0.01) == Some(a);
                if hi <= lo || !ends.into_iter().all(is_pole) {
                    return Err(());
                }
                let poles = ends.map(|q| self.mesh.vertex(s.eval(q)));
                let up = self.cut(s, ends[0], ends[1]);
                let along = |k: usize, i: usize| {
                    let mut q = ends[k];
                    q[a] += p * i as f64 / 24.0;
                    (q, poles[k])
                };
                let mut round = DVec2::ZERO;
                round[a] = p;
                let mut points: Vec<_> = (0..=24).map(|i| along(0, i)).collect();
                points.extend(up.iter().map(|(q, id)| (*q + round, *id)));
                points.extend((0..=24).rev().map(|i| along(1, i)));
                points.extend(up.iter().rev().copied());
                if a == 1 {
                    points.reverse();
                }
                points
            }
            _ => return Err(()),
        };
        Ok(outline_of(points))
    }

    /// Points along a cut across the surface from `a` to `b`, not including
    /// either: each a vertex both sides of the cut share. None where the
    /// surface is straight that way.
    fn cut(&mut self, s: &Surface, a: DVec2, b: DVec2) -> Vec<(DVec2, u32)> {
        let at = |t: f64| s.eval(a.lerp(b, t));
        let looks = ((b - a).abs() / s.grain()).max_element().clamp(1.0, 250.0);
        let n = looks.ceil() as usize * 4;
        let seen: Vec<DVec3> = (0..=n).map(|i| at(i as f64 / n as f64)).collect();
        let (from, to) = (seen[0], seen[n]);
        let straight = |p: &DVec3| {
            let t = (*p - from).dot(to - from) / (to - from).length_squared();
            t.is_finite() && p.distance(from.lerp(to, t.clamp(0.0, 1.0))) < self.tol * 0.1
        };
        if seen.iter().all(straight) && bend(&seen) < 0.3 {
            return Vec::new();
        }
        let mut points = Vec::new();
        self.adapt(&at, 0.0, 1.0, n, &mut points);
        let last = points.len() - 1;
        points[1..last]
            .iter()
            .map(|(t, p)| (a.lerp(b, *t), self.mesh.vertex(*p)))
            .collect()
    }

    /// Lengths per unit of each parameter about the outline, for the
    /// triangles to be as well shaped on the surface as they are on its
    /// parameters. Where the surface bends less one way than the other they
    /// may be longer that way, so that way counts for less: on a pipe they run
    /// from end to end.
    fn metric(&self, s: &Surface, ring: &[DVec2]) -> DVec2 {
        if matches!(s, Surface::Ball(..)) {
            return DVec2::ONE;
        }
        let h = s.spans() * 1e-3;
        let periods = s.periods();
        let (mut long, mut bent) = (DVec2::ZERO, DVec2::ZERO);
        let step = (ring.len() / 16).max(1);
        let mut looks = 0.0f64;
        for q in ring.iter().step_by(step) {
            let mut q = *q;
            for a in 0..2 {
                if let (None, (Some(lo), Some(hi))) = (periods[a], s.limits(a)) {
                    if hi - lo > h[a] * 4.0 {
                        q[a] = q[a].clamp(lo + h[a], hi - h[a]);
                    }
                }
            }
            let (at, n) = (s.eval(q), s.normal(q));
            for a in 0..2 {
                let mut d = DVec2::ZERO;
                d[a] = h[a];
                let (x, y) = (s.eval(q + d), s.eval(q - d));
                long[a] += x.distance(y) / (2.0 * h[a]);
                bent[a] += (x + y - at * 2.0).dot(n).abs() / (h[a] * h[a]);
            }
            looks += 1.0;
        }
        let known = |v: f64| if v.is_normal() { v } else { 1.0 };
        let long = (long / looks.max(1.0)).map(known);
        // How much it bends for each length along, and over the whole face.
        let bend = bent / looks.max(1.0) / (long * long);
        let most = bend.max_element();
        let (lo, hi) = ring.iter().fold((DVec2::MAX, DVec2::MIN), |(lo, hi), q| {
            (lo.min(*q), hi.max(*q))
        });
        let size = ((hi - lo) * long).length_squared();
        if !(most.is_finite() && most * size > self.tol) {
            return long;
        }
        long * (bend / most).max(DVec2::splat(4e-4)).map(f64::sqrt)
    }

    /// Fills an outline and its holes with triangles that follow the surface.
    fn fill(&mut self, s: &Surface, outer: Ring, mut holes: Vec<Ring>, sense: bool, mat: i32) {
        let periods = s.periods();
        for hole in &mut holes {
            hole.settle(&outer, periods);
        }
        let scale = self.metric(s, &outer.uv);
        let rings: Vec<&Ring> = std::iter::once(&outer).chain(&holes).collect();
        let flat: Vec<Vec<DVec2>> = rings
            .iter()
            .map(|r| r.uv.iter().map(|q| *q * scale).collect())
            .collect();
        let tris = triangulate(&flat);

        let mut fixed = HashSet::new();
        let mut base = 0;
        for r in &rings {
            let n = r.uv.len();
            fixed.extend((0..n).map(|i| edge_key(base + i, base + (i + 1) % n)));
            base += n;
        }
        let uv: Vec<DVec2> = rings.iter().flat_map(|r| r.uv.iter().copied()).collect();
        let mut made: Vec<Option<u32>> = rings
            .iter()
            .flat_map(|r| r.ids.iter().map(|id| Some(*id)))
            .collect();
        let mut refine = Refiner::new(s, uv, tris, fixed, self.tol * 2.0, scale);
        refine.run(20_000);

        let sign = if sense { 1.0 } else { -1.0 };
        made.resize(refine.uv.len(), None);
        let normals: Vec<DVec3> = refine.uv.iter().map(|q| s.normal(*q) * sign).collect();
        for t in &refine.tris {
            let mut c = t.map(|i| *made[i].get_or_insert_with(|| self.mesh.vertex(refine.on[i])));
            let mut n = t.map(|i| normals[i]);
            if !sense {
                c.swap(1, 2);
                n.swap(1, 2);
            }
            self.push_tri(c, n, mat);
        }
    }
}

/// The outline a run of points makes that is closed by going from the last to
/// the first.
fn outline_of(points: Vec<(DVec2, u32)>) -> Ring {
    let (uv, ids) = points.into_iter().unzip();
    Ring {
        uv,
        ids,
        turn: DVec2::ZERO,
    }
}

/// Takes out the loop that holds the most.
fn largest(rings: &mut Vec<Ring>) -> Result<Ring, ()> {
    let size = |r: &Ring| area(&r.uv).abs();
    (0..rings.len())
        .max_by(|a, b| size(&rings[*a]).total_cmp(&size(&rings[*b])))
        .map(|i| rings.remove(i))
        .ok_or(())
}

/// How far a line through points turns on its way, in radians.
pub(super) fn bend(points: &[DVec3]) -> f64 {
    let steps: Vec<DVec3> = points.windows(2).map(|w| w[1] - w[0]).collect();
    steps
        .windows(2)
        .filter(|w| w[0].length_squared() > 0.0 && w[1].length_squared() > 0.0)
        .map(|w| w[0].angle_between(w[1]))
        .sum()
}
