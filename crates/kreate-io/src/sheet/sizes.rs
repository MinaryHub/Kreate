//! The sizes that can be told from the parts, and are written without being
//! asked for: how large they are, the holes with all that a drill needs to
//! know, what is round, the rounded corners — and where the holes are.
//!
//! Each is said once on a sheet, on the first view that shows it square.

use std::f64::consts::{FRAC_PI_4, PI, TAU};

use kreate_geom2d::DVec2;
use kreate_scene::sheet::{Side, SizeKind};

use super::pen::{Bit, Ground, Layers, Pen, Words};
use super::rounds::{End, Kind, Mouth, Round};
use super::{Job, Laid, Placed, Room};

/// Places nearer than this are one, in metres.
const SAME: f64 = 1e-5;

/// More places than this one way are told by one line from a common nought,
/// and not each by a line of its own.
const LINES: usize = 4;

/// What a sheet has said already.
pub(super) struct Told {
    /// How large it is along each of the world's axes.
    overall: [bool; 3],
    rounds: Vec<bool>,
    corners: Vec<f64>,
}

impl Told {
    pub fn new(rounds: usize) -> Told {
        Told {
            overall: [false; 3],
            rounds: vec![false; rounds],
            corners: Vec::new(),
        }
    }
}

/// Words with a line to what they are about, which may be any of several.
struct Callout {
    lines: Vec<Vec<Bit>>,
    /// The middle of each, how far from it the line ends, and which way when
    /// that matters.
    at: Vec<(DVec2, f64, Option<DVec2>)>,
}

/// How places one way are written.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// From the view's edge to a place.
    One(f64),
    /// The same, and from there on as many times the same step.
    Run { from: f64, step: f64, times: usize },
    /// Every place from the edge, on one line.
    All(Vec<f64>),
}

/// The sizes of a view, on its page in metres.
#[derive(Default)]
pub(super) struct Sizes {
    /// Whether it says how wide and how high the parts are.
    overall: [bool; 2],
    across: Vec<Row>,
    up: Vec<Row>,
    /// Where each of the places is that the rows go to.
    places: Vec<(DVec2, f64)>,
    /// What is seen end on, with a cross on its middle.
    middles: Vec<(DVec2, f64)>,
    /// What is seen from its side, with a line along its axis.
    axes: Vec<(DVec2, DVec2)>,
    /// The circles that holes are set on.
    pitches: Vec<(DVec2, f64)>,
    callouts: Vec<Callout>,
    lo: DVec2,
    hi: DVec2,
}

fn word(s: impl Into<String>) -> Bit {
    Bit::Word(s.into())
}

/// What a hole needs to be made: a line for it, and one for each thing at its
/// mouth.
fn hole_lines(
    radius: f64,
    end: End,
    mouths: &[Mouth],
    thread: Option<&str>,
    job: &Job,
) -> Vec<Vec<Bit>> {
    let across = |r: f64| format!("Ø{}", job.length(r * 2.0));
    let mut first = match thread {
        // The drill is for whoever has to drill it.
        Some(t) => vec![word(format!("{t} ({})", across(radius)))],
        None => vec![word(across(radius))],
    };
    match end {
        End::Through => first.push(word(format!(" {}", job.labels.through))),
        End::Blind(depth) => {
            first.extend([word(" "), Bit::Deep, word(job.length(depth))]);
        }
        End::Closed => {}
    }
    let mut lines = vec![first];
    for m in mouths {
        lines.push(match m {
            Mouth::Bore { radius, depth } => vec![
                Bit::Bore,
                word(format!("{} ", across(*radius))),
                Bit::Deep,
                word(job.length(*depth)),
            ],
            Mouth::Sink { radius, angle } => vec![
                Bit::Sink,
                word(format!("{} × {:.0}°", across(*radius), angle.to_degrees())),
            ],
        });
    }
    lines
}

/// Words that follow each other as one.
fn joined(line: Vec<Bit>) -> Vec<Bit> {
    let mut out: Vec<Bit> = Vec::new();
    for b in line {
        match (out.last_mut(), b) {
            (Some(Bit::Word(a)), Bit::Word(b)) => a.push_str(&b),
            (_, b) => out.push(b),
        }
    }
    out
}

impl Sizes {
    /// What `l` has to say that was not `told` yet. `behind` is where it is
    /// cut, along the way to the viewer: what is nearer is not there.
    pub fn of(
        l: &Laid,
        behind: Option<f64>,
        rounds: &[Round],
        job: &Job,
        told: &mut Told,
    ) -> Sizes {
        let (side, lo, hi) = (l.side, l.lo, l.hi);
        let (toward, right) = side.basis();
        let mut s = Sizes {
            lo,
            hi,
            ..Default::default()
        };
        let there =
            |r: &Round| behind.is_none_or(|at| r.ends.iter().any(|e| e.dot(toward) < at - SAME));
        for r in rounds.iter().filter(|r| there(r)) {
            let along = side.project(r.axis).length();
            if along > 0.999 && !matches!(r.kind, Kind::Corner { .. } | Kind::Rim) {
                let (a, b) = (side.project(r.ends[0]), side.project(r.ends[1]));
                let same = |(p, q): &(DVec2, DVec2)| {
                    (p.distance(a) < SAME && q.distance(b) < SAME)
                        || (p.distance(b) < SAME && q.distance(a) < SAME)
                };
                if a.distance(b) > SAME && !s.axes.iter().any(same) {
                    s.axes.push((a, b));
                }
            }
        }
        if !l.view.sizes {
            // The lines through what is round belong to the view all the same.
            for r in rounds.iter().filter(|r| there(r)) {
                s.middle(side, r);
            }
            return s;
        }
        for (i, axis) in [right, side.up()].into_iter().enumerate() {
            let k = (0..3).find(|k| axis[*k].abs() > 0.5).unwrap_or(0);
            if !told.overall[k] {
                told.overall[k] = true;
                s.overall[i] = true;
            }
        }
        // What is seen end on and not told yet, with what it says.
        let mut said: Vec<(usize, Vec<Vec<Bit>>)> = Vec::new();
        for (i, r) in rounds.iter().enumerate().filter(|(_, r)| there(r)) {
            if side.project(r.axis).length() > 0.02 {
                continue;
            }
            s.middle(side, r);
            if told.rounds[i] {
                continue;
            }
            told.rounds[i] = true;
            let lines = match &r.kind {
                Kind::Hole {
                    end,
                    mouths,
                    thread,
                } => hole_lines(r.radius, *end, mouths, thread.as_deref(), job),
                Kind::Boss | Kind::Rim => {
                    vec![vec![word(format!("Ø{}", job.length(r.radius * 2.0)))]]
                }
                Kind::Corner { .. } => vec![vec![word(format!("R{}", job.length(r.radius)))]],
            };
            said.push((i, lines.into_iter().map(joined).collect()));
        }
        s.corners(side, rounds, &said, told);
        s.holes(side, rounds, &said, job);
        s
    }

    fn middle(&mut self, side: Side, r: &Round) {
        let slot = matches!(r.kind, Kind::Corner { turn, .. } if (turn - PI).abs() < 0.1);
        if side.project(r.axis).length() > 0.02 || (matches!(r.kind, Kind::Corner { .. }) && !slot)
        {
            return;
        }
        let at = side.project(r.ends[0]);
        match self.middles.iter_mut().find(|(c, _)| c.distance(at) < SAME) {
            Some(m) => m.1 = m.1.max(r.widest),
            None => self.middles.push((at, r.widest)),
        }
    }

    /// The rounded corners: a radius once, for all there are of it.
    fn corners(
        &mut self,
        side: Side,
        rounds: &[Round],
        said: &[(usize, Vec<Vec<Bit>>)],
        told: &mut Told,
    ) {
        for (i, lines) in said {
            let r = &rounds[*i];
            let Kind::Corner { bends, .. } = r.kind else {
                continue;
            };
            let same = |v: f64| (v - r.radius).abs() < r.radius * 1e-3 + 1e-6;
            if told.corners.iter().any(|v| same(*v)) {
                continue;
            }
            told.corners.push(r.radius);
            // Counted wherever they are: a block rounded all about has some
            // on every view, and one word for them.
            let all = |o: &&Round| matches!(o.kind, Kind::Corner { .. }) && same(o.radius);
            let count = if bends {
                1
            } else {
                rounds.iter().filter(all).count()
            };
            let mut at: Vec<(DVec2, f64, Option<DVec2>)> = Vec::new();
            for (j, _) in said {
                let o = &rounds[*j];
                if let Kind::Corner { mid, .. } = o.kind {
                    let c = side.project(o.ends[0]);
                    let way = side.project(mid).normalize_or(DVec2::X);
                    if same(o.radius)
                        && !at.iter().any(|(p, _, w)| {
                            p.distance(c) < SAME && w.is_some_and(|w| w.dot(way) > 0.99)
                        })
                    {
                        at.push((c, o.radius, Some(way)));
                    }
                }
            }
            self.callouts.push(Callout {
                lines: counted(lines.clone(), count),
                at,
            });
        }
    }

    /// The holes and what is round, one callout for all that are the same,
    /// and where they are.
    fn holes(&mut self, side: Side, rounds: &[Round], said: &[(usize, Vec<Vec<Bit>>)], job: &Job) {
        // Those that say the same, and each of the places they are at.
        type Group<'a> = (&'a Vec<Vec<Bit>>, Vec<(DVec2, f64)>);
        let mut groups: Vec<Group> = Vec::new();
        for (i, lines) in said {
            let r = &rounds[*i];
            if matches!(r.kind, Kind::Corner { .. }) {
                continue;
            }
            let at = side.project(r.ends[0]);
            let k = groups.iter().position(|(l, _)| *l == lines);
            let k = k.unwrap_or_else(|| {
                groups.push((lines, Vec::new()));
                groups.len() - 1
            });
            if !groups[k].1.iter().any(|(p, _)| p.distance(at) < SAME) {
                groups[k].1.push((at, r.widest));
            }
        }
        let middle = (self.lo + self.hi) * 0.5;
        let least = (self.hi - self.lo).min_element();
        // Round as a whole, seen end on: its middle is the view's, which says
        // nothing about where anything is.
        let fills = groups
            .iter()
            .flat_map(|(_, at)| at)
            .any(|(p, r)| p.distance(middle) < SAME && r * 2.0 >= least * 0.98);
        let all: Vec<DVec2> = groups
            .iter()
            .flat_map(|(_, at)| at.iter().map(|(p, _)| *p))
            .collect();
        let mut places: Vec<(DVec2, f64)> = Vec::new();
        let mut place = |p: DVec2, r: f64| {
            if fills && p.distance(middle) < SAME {
                return;
            }
            match places.iter_mut().find(|(q, _)| q.distance(p) < SAME) {
                Some(q) => q.1 = q.1.max(r),
                None => places.push((p, r)),
            }
        };
        for (lines, at) in groups {
            let mut lines = counted(lines.clone(), at.len());
            let points: Vec<DVec2> = at.iter().map(|(p, _)| *p).collect();
            let ring = ring_of(&points).filter(|(c, r)| {
                // Four holes on the corners of a square are on a circle, too:
                // it is one they were set on when something is in its middle.
                points.len() > 4
                    || (fills && c.distance(middle) < SAME)
                    || all.iter().any(|p| p.distance(*c) < r * 1e-3 + SAME)
            });
            if let Some((c, r)) = ring {
                lines.push(vec![word(format!("PCD Ø{}", job.length(r * 2.0)))]);
                self.pitches.push((c, r));
                place(c, 0.0);
            } else {
                for (p, r) in &at {
                    place(*p, *r);
                }
            }
            self.callouts.push(Callout {
                lines,
                at: at.iter().map(|(p, r)| (*p, *r, None)).collect(),
            });
        }
        // The slots' ends, which are corners by their walls.
        for (i, _) in said {
            let r = &rounds[*i];
            if matches!(r.kind, Kind::Corner { turn, .. } if (turn - PI).abs() < 0.1) {
                place(side.project(r.ends[0]), r.radius);
            }
        }
        self.across = rows(places.iter().map(|(p, _)| p.x - self.lo.x).collect());
        self.up = rows(places.iter().map(|(p, _)| p.y - self.lo.y).collect());
        self.places = places;
    }

    /// How far out the lines go for the first row, and from one to the next.
    fn steps(height: f64) -> (f64, f64) {
        (height * 3.2, height * 2.4)
    }

    /// How far out the rows of one way go.
    fn reach(rows: &[Row], height: f64) -> f64 {
        let (first, step) = Self::steps(height);
        match rows {
            [] => 0.0,
            // The numbers stand on their ends, six figures long at most.
            [Row::All(_)] => first + height * 6.0,
            _ => first + step * (rows.len() - 1) as f64 + height * 1.6,
        }
    }

    /// How far out the sizes go on each side of the view.
    pub fn out(&self, height: f64) -> Room {
        let overall = |there: bool, more: f64| {
            if there {
                Self::steps(height).0 + more
            } else {
                0.0
            }
        };
        Room {
            left: overall(self.overall[1], height * 1.6),
            right: Self::reach(&self.up, height),
            below: overall(self.overall[0], 2.0),
            above: Self::reach(&self.across, height),
        }
    }

    /// The room all of it wants about the view.
    pub fn room(&self, height: f64) -> Room {
        let least = 8.0;
        let side = |out: f64| (out + 3.0).max(least);
        let out = self.out(height);
        // The callouts go where there is room beside the view.
        let words = if self.callouts.is_empty() { 0.0 } else { 8.0 };
        Room {
            left: side(out.left) + words * 0.5,
            right: side(out.right) + words,
            below: side(out.below),
            above: side(out.above) + words * 0.5,
        }
    }

    pub fn draw(self, pen: &mut Pen, layers: &Layers, ground: &mut Ground, job: &Job, at: &Placed) {
        let mm = 1e3 * at.scale;
        let factor = 1.0 / (mm * job.metres_per_unit);
        let layer = layers.dim;
        for (c, r) in &self.middles {
            let (c, reach) = (at.to_paper(*c), r * mm + 2.0);
            for way in [DVec2::X, DVec2::Y] {
                let (a, b) = (c - way * reach, c + way * reach);
                if reach > 8.0 {
                    pen.chain(layers.centre, a, b);
                } else {
                    pen.line(layers.centre, a, b);
                }
            }
        }
        for (a, b) in &self.axes {
            let (a, b) = (at.to_paper(*a), at.to_paper(*b));
            let way = (b - a).normalize_or_zero() * 2.5;
            if a.distance(b) > 1.0 {
                pen.chain(layers.centre, a - way, b + way);
            }
        }
        for (c, r) in &self.pitches {
            pen.chain_circle(layers.centre, at.to_paper(*c), r * mm);
        }
        let (first, step) = Self::steps(pen.height);
        let (lo, hi) = (at.lo, at.hi);
        // How large it is, under it and on its left.
        let size = self.hi - self.lo;
        if self.overall[0] {
            let words: Words = job.length(size.x).into();
            let level = DVec2::new((lo.x + hi.x) * 0.5, lo.y - first);
            let wide = words.width(pen.height);
            let level = clear_of(ground, level, DVec2::X, hi.x - lo.x, wide, pen.height);
            let b = DVec2::new(hi.x, lo.y);
            let took = pen.length(layer, SizeKind::Horizontal, lo, b, level, &words, factor);
            ground.take(took.0, took.1);
        }
        if self.overall[1] {
            let words: Words = job.length(size.y).into();
            let level = DVec2::new(lo.x - first, (lo.y + hi.y) * 0.5);
            let wide = words.width(pen.height);
            let level = clear_of(ground, level, DVec2::Y, hi.y - lo.y, wide, pen.height);
            let b = DVec2::new(lo.x, hi.y);
            let took = pen.length(layer, SizeKind::Vertical, lo, b, level, &words, factor);
            ground.take(took.0, took.1);
        }
        // Where things are, over it and on its right.
        for (k, rows) in [&self.across, &self.up].into_iter().enumerate() {
            let along = [DVec2::X, DVec2::Y][k];
            let out = along.perp() * if k == 0 { 1.0 } else { -1.0 };
            let edge = if k == 0 {
                DVec2::new(lo.x, hi.y)
            } else {
                DVec2::new(hi.x, lo.y)
            };
            let kind = [SizeKind::Horizontal, SizeKind::Vertical][k];
            // From past the outermost of what is at that place.
            let start = |v: f64| {
                let far = self
                    .places
                    .iter()
                    .filter(|(p, _)| ((*p - self.lo).dot(along) - v).abs() < SAME)
                    .map(|(p, r)| (at.to_paper(*p) - edge).dot(out) + r * mm + 2.0)
                    .fold(f64::NEG_INFINITY, f64::max);
                edge + along * v * mm + out * far.min(0.0)
            };
            for (i, row) in rows.iter().enumerate() {
                let level = first + step * i as f64;
                let mut length = |a: DVec2, b: DVec2, words: Words| {
                    let middle = (a + b) * 0.5;
                    let line = middle + out * (level - (middle - edge).dot(out));
                    let took = pen.length(layer, kind, a, b, line, &words, factor);
                    ground.take(took.0, took.1);
                };
                match row {
                    Row::One(v) => length(edge, start(*v), job.length(*v).into()),
                    Row::Run { from, step, times } => {
                        if *from > SAME {
                            length(edge, start(*from), job.length(*from).into());
                        }
                        let whole = step * *times as f64;
                        let words =
                            format!("{times}x {} (={})", job.length(*step), job.length(whole));
                        length(start(*from), start(from + whole), words.into());
                    }
                    Row::All(places) => {
                        ladder(
                            pen, layers, ground, job, edge, along, out, level, mm, places, &start,
                        );
                    }
                }
            }
        }
        for c in self.callouts {
            call(pen, layers, ground, at, c);
        }
    }
}

/// Where on a size's line its words go: in the `middle` of it, or beside what
/// goes through them there, as the line of a section does.
fn clear_of(
    ground: &Ground,
    middle: DVec2,
    along: DVec2,
    long: f64,
    wide: f64,
    height: f64,
) -> DVec2 {
    let across = along.perp();
    let cost = |by: f64| {
        let c = middle + along * by + across * height * 0.9;
        let half = along * wide * 0.5 + across.abs() * height * 0.5;
        ground.cost(c - half, c + half)
    };
    let aside = wide * 0.5 + 2.0;
    if cost(0.0) < 1.0 || aside + wide * 0.5 > long * 0.5 - height {
        return middle;
    }
    let by = [0.0, aside, -aside].into_iter();
    let best = by.min_by(|a, b| cost(*a).total_cmp(&cost(*b)));
    middle + along * best.unwrap_or(0.0)
}

/// So many of them, before the first line.
fn counted(mut lines: Vec<Vec<Bit>>, count: usize) -> Vec<Vec<Bit>> {
    if count > 1 {
        if let Some(first) = lines.first_mut() {
            let mut whole = vec![word(format!("{count}x "))];
            whole.append(first);
            *first = joined(whole);
        }
    }
    lines
}

/// The circle that points are spaced evenly on, three or more.
fn ring_of(points: &[DVec2]) -> Option<(DVec2, f64)> {
    let n = points.len();
    if n < 3 {
        return None;
    }
    let c = points.iter().copied().sum::<DVec2>() / n as f64;
    let r = points.iter().map(|p| p.distance(c)).sum::<f64>() / n as f64;
    if r < SAME
        || points
            .iter()
            .any(|p| (p.distance(c) - r).abs() > r * 1e-3 + 2e-6)
    {
        return None;
    }
    let mut turns: Vec<f64> = points.iter().map(|p| (*p - c).to_angle()).collect();
    turns.sort_by(f64::total_cmp);
    let each = TAU / n as f64;
    let even = (0..n).all(|i| {
        let next = if i + 1 < n {
            turns[i + 1]
        } else {
            turns[0] + TAU
        };
        (next - turns[i] - each).abs() < 0.01
    });
    even.then_some((c, r))
}

/// The rows that say where places are, from the edge.
fn rows(mut at: Vec<f64>) -> Vec<Row> {
    at.sort_by(f64::total_cmp);
    at.dedup_by(|a, b| (*a - *b).abs() < SAME);
    at.retain(|v| *v > SAME);
    let mut out = Vec::new();
    let mut i = 0;
    while i < at.len() {
        // As many as go on by one step.
        let mut j = i + 1;
        while j + 1 < at.len() && ((at[j + 1] - at[j]) - (at[i + 1] - at[i])).abs() < SAME {
            j += 1;
        }
        if j < at.len() && j - i >= 2 {
            out.push(Row::Run {
                from: at[i],
                step: (at[j] - at[i]) / (j - i) as f64,
                times: j - i,
            });
            i = j + 1;
        } else {
            out.push(Row::One(at[i]));
            i += 1;
        }
    }
    if out.len() > LINES {
        return vec![Row::All(at)];
    }
    out
}

/// Many places from one edge: a line with a nought at its end, an arrow at
/// each, and the numbers over them, moved apart where they are close.
#[allow(clippy::too_many_arguments)]
fn ladder(
    pen: &mut Pen,
    layers: &Layers,
    ground: &mut Ground,
    job: &Job,
    edge: DVec2,
    along: DVec2,
    out: DVec2,
    level: f64,
    mm: f64,
    places: &[f64],
    start: &dyn Fn(f64) -> DVec2,
) {
    let h = pen.height;
    let layer = layers.dim;
    let line = edge + out * level;
    let last = places.last().copied().unwrap_or(0.0) * mm;
    pen.line(layer, line, line + along * last);
    pen.circle(layer, line, h * 0.3);
    // Where each number stands: over its place, or as near as the one before
    // lets it.
    let apart = h * 1.35;
    let mut stands: Vec<f64> = Vec::new();
    for v in std::iter::once(&0.0).chain(places) {
        let least = stands.last().map_or(f64::NEG_INFINITY, |s| s + apart);
        stands.push((v * mm).max(least));
    }
    let end = line + out * h * 1.4;
    for (i, v) in std::iter::once(&0.0).chain(places).enumerate() {
        let on = line + along * v * mm;
        let from = if i == 0 { edge } else { start(*v) };
        pen.line(layer, from + out, on);
        let foot = end + along * stands[i];
        pen.line(layer, on, foot);
        if i > 0 {
            pen.arrow(layer, on, along);
        }
        let words = job.length(*v);
        let wide = super::pen::width(&words, h);
        // Along the way out, read from the bottom or from the right.
        let turn = if out.y > 0.5 { FRAC_PI_4 * 2.0 } else { 0.0 };
        let base = foot + out * 0.6 - DVec2::from_angle(turn).perp() * h * 0.5;
        pen.text_turned(
            layer,
            base,
            h,
            &words,
            kreate_scene::drawing::TextAlign::Left,
            turn,
        );
        let half = along * h * 0.5;
        let (a, b) = (foot - half, foot + half + out * (wide + 0.6));
        ground.take(a.min(b), a.max(b));
    }
}

/// Puts a callout where it lies over nothing, or over as little as can be,
/// and draws it.
fn call(pen: &mut Pen, layers: &Layers, ground: &mut Ground, at: &Placed, c: Callout) {
    let h = pen.height;
    let pitch = h * 1.7;
    let wide = c
        .lines
        .iter()
        .map(|l| pen.bits_width(l))
        .fold(0.0, f64::max);
    let tall = pitch * (c.lines.len() - 1) as f64 + h;
    let mm = 1e3 * at.scale;
    let shoulder = 1.5;
    struct Try {
        cost: f64,
        rim: DVec2,
        knee: DVec2,
        side: f64,
        lo: DVec2,
    }
    let mut best: Option<Try> = None;
    for (middle, radius, way) in c.at.iter().take(12) {
        let middle = at.to_paper(*middle);
        for k in 0..16 {
            let dir = DVec2::from_angle(FRAC_PI_4 + TAU * f64::from(k) / 16.0);
            let (rim, turned) = match way {
                Some(way) => (middle + *way * radius * mm, dir.dot(*way)),
                None => (middle + dir * radius * mm, 1.0),
            };
            // A corner's line comes from outside it, or from inside.
            if turned.abs() < 0.5 {
                continue;
            }
            let side = if dir.x < -1e-6 { -1.0 } else { 1.0 };
            for far in [
                4.0, 7.0, 10.0, 14.0, 19.0, 25.0, 32.0, 40.0, 50.0, 62.0, 76.0,
            ] {
                let knee = rim + dir * far;
                let x = knee.x + side * (shoulder + 0.8);
                let lo = DVec2::new(
                    if side > 0.0 { x } else { x - wide },
                    knee.y + h * 0.5 - tall,
                );
                let hi = lo + DVec2::new(wide, tall);
                let gap = DVec2::splat(0.7);
                let cost = ground.cost(lo - gap, hi + gap)
                    + ground.line_cost(rim, knee)
                    + far * 0.6
                    + f64::from(k.min(16 - k)) * 0.15
                    + if turned < 0.0 { 3.0 } else { 0.0 }
                    // A level or an upright line is read as one of the part's.
                    + if k % 4 == 2 { 4.0 } else { 0.0 };
                if best.as_ref().is_none_or(|b| cost < b.cost) {
                    best = Some(Try {
                        cost,
                        rim,
                        knee,
                        side,
                        lo,
                    });
                }
            }
        }
    }
    let Some(b) = best else { return };
    let layer = layers.dim;
    pen.leader(layer, b.knee, b.rim);
    pen.line(layer, b.knee, b.knee + DVec2::X * b.side * shoulder);
    let last = c.lines.len() - 1;
    for (i, line) in c.lines.iter().enumerate() {
        let y = b.lo.y + pitch * (last - i) as f64;
        // Against the line it hangs on.
        let x = if b.side > 0.0 {
            b.lo.x
        } else {
            b.lo.x + wide - pen.bits_width(line)
        };
        pen.bits(layer, DVec2::new(x, y), line);
    }
    ground.take(b.lo, b.lo + DVec2::new(wide, tall));
    ground.lines.push((b.knee, b.rim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_math::DVec3;

    #[test]
    fn places_are_told_by_as_few_lines_as_will_do() {
        let mm = |v: &[f64]| v.iter().map(|v| v * 1e-3).collect::<Vec<_>>();
        assert_eq!(rows(mm(&[10.0, 50.0])), [Row::One(0.01), Row::One(0.05)]);
        // Three or more with one step between are one run of them.
        let run = rows(mm(&[10.0, 30.0, 50.0, 70.0]));
        assert!(
            matches!(run[..], [Row::Run { from, step, times: 3 }]
                if (from - 0.01).abs() < 1e-9 && (step - 0.02).abs() < 1e-9),
            "{run:?}"
        );
        let mixed = rows(mm(&[5.0, 10.0, 30.0, 50.0]));
        assert!(matches!(
            mixed[..],
            [Row::One(_), Row::Run { times: 2, .. }]
        ));
        let many = rows(mm(&[1.0, 3.0, 7.0, 15.0, 31.0, 63.0]));
        assert!(matches!(&many[..], [Row::All(v)] if v.len() == 6));
        assert!(rows(vec![0.0]).is_empty(), "on the edge itself");
    }

    #[test]
    fn holes_set_evenly_on_a_circle_are_known_by_it() {
        let c = DVec2::new(0.02, 0.01);
        let on = |n: usize, r: f64| {
            (0..n)
                .map(|i| c + DVec2::from_angle(0.3 + TAU * i as f64 / n as f64) * r)
                .collect::<Vec<_>>()
        };
        let (at, r) = ring_of(&on(6, 0.025)).expect("a ring");
        assert!(at.distance(c) < 1e-12 && (r - 0.025).abs() < 1e-12);
        let mut one_off = on(6, 0.025);
        one_off[2] += DVec2::splat(0.001);
        assert!(ring_of(&one_off).is_none());
        let mut one_less = on(6, 0.025);
        one_less.pop();
        assert!(ring_of(&one_less).is_none(), "not even any more");
        assert!(ring_of(&on(2, 0.01)).is_none());
    }

    #[test]
    fn a_place_seen_square_is_where_the_world_has_it() {
        assert_eq!(
            Side::Top.project(DVec3::new(1.0, 2.0, 3.0)),
            DVec2::new(1.0, 2.0)
        );
    }
}
