//! What a building's drawings have that a machine part's have not: its walls
//! as one where a plan cuts them, its doors, windows and stairs by their
//! signs, its rooms by their names and areas, the lines it is set out by, the
//! heights of its storeys, and rows of sizes from wall to wall.
//!
//! What the parts are to the building is told with the job
//! ([`super::Job::building`]); the shapes are those of the parts themselves.

use std::f64::consts::{FRAC_PI_2, PI};

use kreate_geom2d::DVec2;
use kreate_math::DVec3;
use kreate_scene::design::{GridLine, Storey};
use kreate_scene::drawing::{LayerId, TextAlign};
use kreate_scene::sheet::{Side, SizeKind};

use super::pen::{width, Ground, Layers, Pen};
use super::{Clip, Job, Laid, Placed, Room, Within, SMALL, TEXT};

/// Places nearer than this are one, in metres.
const SAME: f64 = 1e-3;

/// What a part is to a building.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Element {
    /// Nothing of the building's: a table in it, a bracket.
    #[default]
    Other,
    Wall,
    Opening,
    Stairs,
    Column,
    Railing,
    Slab,
    Roof,
    /// A curtain wall: bars and glass.
    Glazing,
}

/// A stretch of a wall, in the world.
#[derive(Clone, Debug, PartialEq)]
pub struct WallLine {
    /// Its part in the job.
    pub part: usize,
    /// Its middle, seen from above.
    pub ends: [DVec2; 2],
    pub thickness: f64,
    /// Its foot and its head.
    pub z: [f64; 2],
    /// The doors and windows in it: from where to where along it, and from
    /// where to where up.
    pub openings: Vec<([f64; 2], [f64; 2])>,
}

/// How a layer of a wall is filled where it is cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fill {
    /// Nothing: a cavity, and what is too thin to be filled.
    #[default]
    None,
    Masonry,
    Concrete,
    Wood,
    /// Insulation: to and fro between its faces.
    Soft,
    /// Metal.
    Solid,
}

/// A stretch of one layer of a wall, in the world.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    /// Its wall in the job.
    pub part: usize,
    pub fill: Fill,
    /// Its faces seen from above, the front one first.
    pub faces: [[DVec2; 2]; 2],
    pub z: [f64; 2],
    /// The wall's first, whose front is the wall's own.
    pub first: bool,
}

/// A line of a sign, seen from above, in the world.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Line(Vec<DVec2>),
    Loop(Vec<DVec2>),
    Dashed(Vec<DVec2>),
    Arc {
        centre: DVec2,
        radius: f64,
        start: f64,
        sweep: f64,
    },
}

/// How a door or a window is drawn on a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub part: usize,
    /// Its own foot and head, and those of the wall it is in.
    pub z: [f64; 2],
    pub wall: [f64; 2],
    pub marks: Vec<Mark>,
    /// What it is called in the table of its like; empty for no table.
    pub tag: Tag,
}

/// The mark of a door or a window, by which a table has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tag {
    pub words: String,
    /// The middle of the opening, seen from above, and the way out of the
    /// wall there.
    pub at: DVec2,
    pub out: DVec2,
    pub door: bool,
}

/// How a stair is drawn on a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct StairSign {
    pub part: usize,
    pub z: [f64; 2],
    /// The front edge of each step, and how high it is.
    pub steps: Vec<([DVec2; 2], f64)>,
    /// Its flights and landings, closed, and from where to where they go up.
    pub flights: Vec<(Vec<DVec2>, [f64; 2])>,
    /// Where one walks, from its foot to its head.
    pub walk: Vec<DVec3>,
    /// Seen from the storey it comes to, the floor there being open over it.
    pub open: bool,
}

/// A room to be written into.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomTag {
    pub name: String,
    /// Its floor, in square metres.
    pub area: f64,
    pub outline: Vec<DVec2>,
    pub z: [f64; 2],
}

/// What is known of a building beside its parts' shapes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Building {
    /// What each of the job's parts is.
    pub elements: Vec<Element>,
    pub walls: Vec<WallLine>,
    pub bands: Vec<Band>,
    pub signs: Vec<Sign>,
    pub stairs: Vec<StairSign>,
    pub rooms: Vec<RoomTag>,
    pub storeys: Vec<Storey>,
    pub grid: Vec<GridLine>,
}

fn holds(z: [f64; 2], at: f64) -> bool {
    z[0] <= at && at < z[1]
}

impl Building {
    pub fn element(&self, part: usize) -> Element {
        self.elements.get(part).copied().unwrap_or_default()
    }

    /// The storey whose floor is under a height: the plan cut there is its.
    pub fn storey_of(&self, z: f64) -> Option<&Storey> {
        self.storeys
            .iter()
            .filter(|s| s.level <= z + 1e-6)
            .max_by(|a, b| a.level.total_cmp(&b.level))
    }

    /// Whether a plan cut at `cut` has a sign for a part, and not its shape.
    pub(super) fn signed(&self, part: usize, cut: f64) -> bool {
        self.signs
            .iter()
            .any(|s| s.part == part && holds(s.wall, cut))
            || self.stairs.iter().any(|s| s.part == part && s.shown(cut))
    }

    /// Whether a plan cut at `cut` has the lines of a part that are under
    /// the cut: those of a wall that is cut are its foot and its skirting.
    pub(super) fn beyond(&self, part: usize, cut: f64) -> bool {
        let through = self.walls.iter().any(|w| w.part == part && holds(w.z, cut));
        !through && !self.signed(part, cut)
    }
}

impl StairSign {
    /// Whether it is in a plan cut there: cut through itself, or seen
    /// through the open floor it comes to.
    fn shown(&self, cut: f64) -> bool {
        holds(self.z, cut) || (self.open && cut >= self.z[1] && cut < self.z[1] + 2.2)
    }
}

/// The outline of what several parts are cut to as one shape: what is within
/// another of them, or between two that touch, is left out.
pub(super) fn outline_of(cuts: &[&Vec<Vec<DVec2>>]) -> Vec<(DVec2, DVec2)> {
    // How far to each side of a line it is looked what is there.
    const ASIDE: f64 = 2e-4;
    let within: Vec<Within> = cuts.iter().map(|l| Within::of(l)).collect();
    let mut out = Vec::new();
    let mut at: Vec<f64> = Vec::new();
    for (i, own) in within.iter().enumerate() {
        for (a, b) in &own.edges {
            let (a, b) = (*a, *b);
            let d = b - a;
            let long = d.length();
            if long < 1e-6 {
                continue;
            }
            let way = d / long;
            let aside = way.perp() * ASIDE;
            at.clear();
            at.extend([0.0, 1.0]);
            for (_, other) in within.iter().enumerate().filter(|(j, _)| *j != i) {
                other.crossed(a, b, &mut at);
                // Where one that runs along it starts and ends.
                for (p, _) in &other.edges {
                    let t = (*p - a).dot(way);
                    if t > 0.0 && t < long && (*p - a).perp_dot(way).abs() < ASIDE * 3.0 {
                        at.push(t / long);
                    }
                }
            }
            at.sort_by(f64::total_cmp);
            let mut from: Option<f64> = None;
            for w in at.windows(2) {
                if w[1] - w[0] < 1e-9 {
                    continue;
                }
                let middle = a.lerp(b, (w[0] + w[1]) * 0.5);
                let (p, q) = (middle + aside, middle - aside);
                let full = |p: DVec2| within.iter().any(|c| c.has(p));
                // An earlier part's edge there is the same line.
                let told = within[..i].iter().any(|c| c.has(p) != c.has(q));
                let kept = !told && !(full(p) && full(q));
                match (kept, from) {
                    (true, None) => from = Some(w[0]),
                    (false, Some(f)) => {
                        out.push((a.lerp(b, f), a.lerp(b, w[0])));
                        from = None;
                    }
                    _ => {}
                }
            }
            if let Some(f) = from {
                out.push((a.lerp(b, f), b));
            }
        }
    }
    out
}

/// How thick a wall has to be on the paper for its layers to be told apart,
/// in millimetres.
const LAYERED: f64 = 2.5;

/// Draws the layers of a wall where a plan or a section cuts it: a line
/// between each two, and what each is filled with. False for one that has no
/// layers, or is too thin on the paper for them.
pub(super) fn draw_layers(
    pen: &mut Pen,
    layers: &Layers,
    clip: Clip,
    b: &Building,
    l: &Laid,
    at: &Placed,
    (part, loops): (usize, &[Vec<DVec2>]),
) -> bool {
    let Some(cut) = l.cut else { return false };
    // Each band's faces on the paper.
    let mut bands: Vec<([[DVec2; 2]; 2], &Band)> = Vec::new();
    for band in b.bands.iter().filter(|w| w.part == part) {
        let faces = if l.side == Side::Top {
            band.faces.map(|f| f.map(|p| at.to_paper(p)))
        } else {
            // Where the cut goes through each face, from its foot to its head.
            let Some(axis) = l.side.axis() else { continue };
            let through = |[p, q]: [DVec2; 2]| {
                let (a, c) = (p[axis] - cut, q[axis] - cut);
                ((a < 0.0) != (c < 0.0)).then(|| p.lerp(q, a / (a - c)))
            };
            let (Some(near), Some(far)) = (through(band.faces[0]), through(band.faces[1])) else {
                continue;
            };
            let up = |p: DVec2| band.z.map(|z| at.see(p.extend(z)));
            [up(near), up(far)]
        };
        bands.push((faces, band));
    }
    let thick = |[a, c]: &[[DVec2; 2]; 2]| {
        let along = (a[1] - a[0]).normalize_or_zero();
        (c[0] - a[0]).perp_dot(along).abs()
    };
    let most = bands
        .iter()
        .filter(|(_, w)| w.first)
        .map(|(f, w)| {
            let of = b.bands.iter().filter(|o| o.part == w.part);
            let whole: f64 = of
                .filter(|o| o.z == w.z)
                .map(|o| o.faces[0][0].distance(o.faces[1][0]))
                .sum();
            let first = w.faces[0][0].distance(w.faces[1][0]).max(1e-9);
            // As much as the first is, so are all of them.
            thick(f) * (whole / first).min(100.0)
        })
        .fold(0.0, f64::max);
    if bands.is_empty() || most < LAYERED {
        return false;
    }
    let within = Within::of(loops);
    let put = |pen: &mut Pen, layer: LayerId, a: DVec2, c: DVec2| {
        for (p, q) in within.inside(a, c) {
            if let Some((p, q)) = clip.part(p, q) {
                pen.line(layer, p, q);
            }
        }
    };
    for ([near, far], band) in &bands {
        if !band.first {
            put(pen, layers.beyond, near[0], near[1]);
        }
        let outline = [near[0], near[1], far[1], far[0]];
        let rows: &[(f64, f64)] = match band.fill {
            Fill::None | Fill::Soft => &[],
            Fill::Masonry => &[(45.0, 1.5)],
            Fill::Concrete => &[(45.0, 1.5), (135.0, 3.0)],
            Fill::Wood => &[(135.0, 1.0)],
            Fill::Solid => &[(45.0, 0.6)],
        };
        for (angle, gap) in rows {
            for (a, c) in super::hatch(&[outline.to_vec()], *gap, angle.to_radians()) {
                put(pen, layers.hatch, a, c);
            }
        }
        if band.fill == Fill::Soft {
            let step = thick(&[*near, *far]).max(0.6) * 0.45;
            let n = (near[0].distance(near[1]) / step)
                .round()
                .clamp(1.0, 4000.0) as usize;
            let corner = |k: usize| {
                let t = k as f64 / n as f64;
                let side = if k.is_multiple_of(2) { near } else { far };
                side[0].lerp(side[1], t)
            };
            for k in 0..n {
                put(pen, layers.hatch, corner(k), corner(k + 1));
            }
        }
    }
    true
}

/// Draws the signs of the doors, the windows and the stairs a plan has.
/// What it drew is told, for words not to be put over it.
pub(super) fn draw_signs(
    pen: &mut Pen,
    layers: &Layers,
    clip: Clip,
    b: &Building,
    cut: f64,
    at: &Placed,
    job: &Job,
) -> Vec<(DVec2, DVec2)> {
    let mm = 1e3 * at.scale;
    let mut lines = Vec::new();
    let mut round: Vec<(DVec2, DVec2)> = Vec::new();
    let mut path = |pen: &mut Pen, layer: LayerId, points: &[DVec2], closed: bool| {
        let n = points.len();
        let count = if closed { n } else { n.saturating_sub(1) };
        for k in 0..count {
            let (p, q) = (at.to_paper(points[k]), at.to_paper(points[(k + 1) % n]));
            if let Some((p, q)) = clip.part(p, q) {
                pen.line(layer, p, q);
                lines.push((p, q));
            }
        }
    };
    for s in b.signs.iter().filter(|s| holds(s.wall, cut)) {
        // One over the cut is drawn as what is over it is; one under it is
        // seen from above, if the wall over it were not there.
        let over = !holds(s.z, cut);
        for m in &s.marks {
            match m {
                Mark::Line(p) if over => path(pen, layers.hidden, p, false),
                Mark::Loop(p) if over => path(pen, layers.hidden, p, true),
                Mark::Line(p) => path(pen, layers.sign, p, false),
                Mark::Loop(p) => path(pen, layers.sign, p, true),
                Mark::Dashed(p) => path(pen, layers.hidden, p, false),
                Mark::Arc {
                    centre,
                    radius,
                    start,
                    sweep,
                } => {
                    let n = 12;
                    let p: Vec<DVec2> = (0..=n)
                        .map(|k| {
                            let turn = start + sweep * f64::from(k) / f64::from(n);
                            *centre + DVec2::from_angle(turn) * *radius
                        })
                        .collect();
                    if clip.0.is_none() && !over {
                        pen.arc(
                            layers.beyond,
                            at.to_paper(*centre),
                            radius * mm,
                            *start,
                            *sweep,
                        );
                        let on = |w: &[DVec2]| (at.to_paper(w[0]), at.to_paper(w[1]));
                        round.extend(p.windows(2).map(on));
                        continue;
                    }
                    path(
                        pen,
                        if over { layers.hidden } else { layers.beyond },
                        &p,
                        false,
                    );
                }
            }
        }
    }
    for s in b.stairs.iter().filter(|s| s.shown(cut)) {
        let through = holds(s.z, cut);
        // Up to the cut it is drawn as seen, over it as what is over it.
        let seen = |z: f64| !through || z <= cut;
        for (ends, z) in &s.steps {
            let layer = if seen(*z) { layers.sign } else { layers.hidden };
            path(pen, layer, ends, false);
        }
        for (outline, z) in &s.flights {
            if !through || z[1] <= cut {
                path(pen, layers.sign, outline, true);
            } else if z[0] > cut {
                path(pen, layers.hidden, outline, true);
            } else {
                // A flight that is cut: each side as far as the cut goes.
                let part = (cut - z[0]) / (z[1] - z[0]).max(1e-9);
                for (from, to) in sides_of(outline) {
                    let middle = from.lerp(to, part);
                    path(pen, layers.sign, &[from, middle], false);
                    path(pen, layers.hidden, &[middle, to], false);
                }
                if let [a, b, .., d] = outline[..] {
                    path(pen, layers.sign, &[a, b], false);
                    // The line it is broken at, askew, with its kink.
                    let (p, q) = (a.lerp(d, part), b.lerp(outline[2], part));
                    let up = (d - a).normalize_or_zero();
                    let lean = up * p.distance(q) * 0.18;
                    let (p, q) = (p - lean, q + lean);
                    let over = (q - p) * 0.06;
                    let m = (p + q) * 0.5;
                    let kink = up * p.distance(q) * 0.12;
                    let side = (q - p) * 0.05;
                    path(
                        pen,
                        layers.sign,
                        &[p - over, m - side, m + kink, m - kink, m + side, q + over],
                        false,
                    );
                }
            }
        }
        // The way up, or down to where it comes from.
        let mut walk: Vec<DVec2> = Vec::new();
        for w in s.walk.windows(2) {
            if walk.is_empty() {
                walk.push(w[0].truncate());
            }
            if through && w[1].z > cut {
                let t = ((cut - w[0].z) / (w[1].z - w[0].z).max(1e-9)).clamp(0.0, 1.0);
                // Short of the line it is broken at.
                walk.push(w[0].lerp(w[1], (t - 0.12).max(0.05)).truncate());
                break;
            }
            walk.push(w[1].truncate());
        }
        if !through {
            walk.reverse();
        }
        path(pen, layers.beyond, &walk, false);
        if let (None, [first, on, ..], [.., before, last]) = (clip.0, &walk[..], &walk[..]) {
            let (p, q) = (at.to_paper(*before), at.to_paper(*last));
            pen.arrow(layers.beyond, q, (q - p).normalize_or_zero());
            let start = at.to_paper(*first);
            pen.circle(layers.beyond, start, 0.6);
            let words = if through {
                &job.labels.up
            } else {
                &job.labels.down
            };
            let away = (start - at.to_paper(*on)).normalize_or(DVec2::NEG_Y);
            let to = start + away * (pen.height * 0.5 + 1.4);
            let base = DVec2::new(
                to.x + away.x * width(words, pen.height) * 0.5,
                to.y - pen.height * 0.5,
            );
            pen.text(layers.text, base, pen.height, words, TextAlign::Center);
        }
    }
    lines.append(&mut round);
    lines
}

/// The two long sides of a flight, which starts with its foot: from the foot
/// up.
fn sides_of(outline: &[DVec2]) -> Vec<(DVec2, DVec2)> {
    match outline[..] {
        [a, b, c, d] => vec![(a, d), (b, c)],
        _ => Vec::new(),
    }
}

/// The rows of sizes about a view of a building, the lines it is set out by
/// and the heights of its storeys, on the view's page in metres.
#[derive(Default)]
pub(super) struct Chains {
    /// Under the view, on its right, over it and on its left: the places each
    /// row goes from one to the next of, the nearest row first.
    rows: [Vec<Vec<f64>>; 4],
    /// The grid's lines: across which way, where, and the name.
    grid: Vec<(usize, f64, String)>,
    /// Storeys: how high on the page, and what is written.
    levels: Vec<(f64, String)>,
    /// Where the ground is.
    ground: Option<f64>,
    /// The rooms, with their walls.
    rooms: Vec<RoomTag>,
    /// The doors and windows.
    tags: Vec<Tag>,
    lo: DVec2,
    hi: DVec2,
}

/// Places in order, each once.
fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < SAME);
    v
}

/// Whether two rows tell the same.
fn alike(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < SAME)
}

/// The size of the circle a grid line's name is in, in millimetres.
const BUBBLE: f64 = 4.0;

impl Chains {
    pub fn of(l: &Laid, b: &Building, job: &Job) -> Chains {
        let mut c = Chains {
            lo: l.lo,
            hi: l.hi,
            ..Default::default()
        };
        match (l.side, l.cut) {
            (Side::Top, Some(cut)) => c.plan(b, cut, l.view.sizes),
            (Side::Front | Side::Back | Side::Left | Side::Right, _) => {
                c.upright(l, b, job, l.view.sizes);
            }
            _ => {}
        }
        c
    }

    fn plan(&mut self, b: &Building, cut: f64, sized: bool) {
        self.grid = b
            .grid
            .iter()
            .map(|g| (g.axis.min(1) as usize, g.at, g.name.clone()))
            .collect();
        self.rooms = b
            .rooms
            .iter()
            .filter(|r| holds(r.z, cut))
            .cloned()
            .collect();
        let signs = b.signs.iter().filter(|s| holds(s.wall, cut));
        self.tags = signs
            .map(|s| s.tag.clone())
            .filter(|t| !t.words.is_empty())
            .collect();
        let walls: Vec<&WallLine> = b.walls.iter().filter(|w| holds(w.z, cut)).collect();
        if !sized || walls.is_empty() {
            return;
        }
        let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for w in &walls {
            let aside = (w.ends[1] - w.ends[0]).normalize_or_zero().perp() * w.thickness * 0.5;
            for p in w.ends {
                for q in [p + aside, p - aside] {
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
            }
        }
        // `k` the way a row runs: 0 along X, 1 along Y.
        for k in 0..2 {
            let runs = |w: &&&WallLine| {
                let d = (w.ends[1] - w.ends[0]).normalize_or_zero();
                d[1 - k].abs() < 0.01
            };
            // The lines of the grid, or the middles of the walls across.
            let mut set_out: Vec<f64> = self
                .grid
                .iter()
                .filter(|(axis, ..)| *axis == k)
                .map(|(_, at, _)| *at)
                .collect();
            let gridded = set_out.len() > 1;
            if !gridded {
                set_out = walls
                    .iter()
                    .filter(|w| {
                        let d = (w.ends[1] - w.ends[0]).normalize_or_zero();
                        d[k].abs() < 0.01
                    })
                    .map(|w| w.ends[0][k])
                    .collect();
            }
            let set_out = sorted(set_out);
            let whole = vec![lo[k], hi[k]];
            for (side, out) in [([0, 3][k], -1.0), ([2, 1][k], 1.0)] {
                let mut near: Vec<f64> = Vec::new();
                for w in walls.iter().filter(runs) {
                    let d = (w.ends[1] - w.ends[0]).normalize_or_zero();
                    for (span, z) in &w.openings {
                        let middle = w.ends[0] + d * (span[0] + span[1]) * 0.5;
                        // Of the walls on this side, those nothing is before.
                        let hid = walls.iter().any(|o| {
                            !std::ptr::eq(*o, *w) && before(o, middle, w.thickness, k, out)
                        });
                        if !hid && (holds(*z, cut) || z[0] > cut) {
                            near.extend(span.map(|x| (w.ends[0] + d * x)[k]));
                        }
                    }
                }
                let rows = &mut self.rows[side];
                if !near.is_empty() {
                    near.extend(&whole);
                    rows.push(sorted(near));
                }
                // What both sides would say is said under it and on its left.
                if out < 0.0 {
                    if set_out.len() > 1 {
                        rows.push(set_out.clone());
                    }
                    if !rows.last().is_some_and(|r| alike(r, &whole)) {
                        rows.push(whole.clone());
                    }
                }
            }
        }
    }

    /// An elevation or a section.
    fn upright(&mut self, l: &Laid, b: &Building, job: &Job, sized: bool) {
        let (_, right) = l.side.basis();
        // The page's X along the world's X or Y, one way or the other.
        let k = usize::from(right.y.abs() > 0.5);
        let sign = right.to_array()[k];
        self.grid = b
            .grid
            .iter()
            .filter(|g| g.axis as usize == k)
            .map(|g| (0, g.at * sign, g.name.clone()))
            .collect();
        let foot = b.walls.iter().map(|w| w.z[0]).reduce(f64::min);
        let ground = b.storeys.iter().map(|s| s.level).reduce(f64::min).or(foot);
        self.ground = ground.filter(|_| l.cut.is_none());
        let signed = |v: f64| {
            if v.abs() < 5e-4 {
                return "±0".to_string();
            }
            let s = job.length(v);
            if v > 0.0 {
                format!("+{s}")
            } else {
                s
            }
        };
        for s in &b.storeys {
            self.levels
                .push((s.level, format!("{}  {}", s.name, signed(s.level))));
        }
        if let Some(top) = b.storeys.iter().max_by(|a, b| a.level.total_cmp(&b.level)) {
            let z = top.level + top.height;
            if top.height > 0.0 {
                self.levels.push((z, signed(z)));
            }
        }
        if !sized {
            return;
        }
        // Up: from storey to storey, or where the walls start and end.
        let mut up: Vec<f64> = self.levels.iter().map(|(z, _)| *z).collect();
        if up.is_empty() {
            up = b.walls.iter().flat_map(|w| w.z).collect();
        }
        let mut up = sorted(up);
        up.retain(|z| *z > self.lo.y - SAME && *z < self.hi.y + SAME);
        let low = ground.unwrap_or(self.lo.y).max(self.lo.y);
        let whole = vec![low, self.hi.y];
        if up.len() > 1 && up.len() <= 12 {
            // On to the top of the roof.
            if self.hi.y - up[up.len() - 1] > 0.05 {
                up.push(self.hi.y);
            }
            self.rows[3].push(up);
        }
        if !self.rows[3].last().is_some_and(|r| alike(r, &whole)) {
            self.rows[3].push(whole);
        }
        // Along: the grid, and the walls from end to end.
        let set_out = sorted(self.grid.iter().map(|(_, at, _)| *at).collect());
        if set_out.len() > 1 {
            self.rows[0].push(set_out);
        }
        let mut ends = (f64::INFINITY, f64::NEG_INFINITY);
        for w in &b.walls {
            let aside = (w.ends[1] - w.ends[0]).normalize_or_zero().perp() * w.thickness * 0.5;
            for p in w.ends {
                for q in [p + aside, p - aside] {
                    ends = (ends.0.min(q[k] * sign), ends.1.max(q[k] * sign));
                }
            }
        }
        if ends.1 - ends.0 > SAME {
            let whole = vec![ends.0, ends.1];
            if !self.rows[0].last().is_some_and(|r| alike(r, &whole)) {
                self.rows[0].push(whole);
            }
        }
    }

    /// How far out the first row is, and from one to the next.
    fn steps(height: f64) -> (f64, f64) {
        (height * 4.0, height * 3.6)
    }

    /// Whether the grid's names go on a side: under it, or on its left.
    fn named(&self, side: usize) -> bool {
        let axis = match side {
            0 => 0,
            3 => 1,
            _ => return false,
        };
        self.grid.iter().any(|(a, ..)| *a == axis)
    }

    /// How far out all of it goes on each side.
    pub fn out(&self, height: f64) -> Room {
        let (first, step) = Self::steps(height);
        let side = |i: usize| {
            let rows = self.rows[i].len();
            let rows = match rows {
                0 => 0.0,
                n => first + step * (n - 1) as f64 + height * 1.6,
            };
            let name = if self.named(i) {
                BUBBLE * 2.0 + 3.0
            } else {
                0.0
            };
            rows + name
        };
        let words = self.levels.iter().map(|(_, w)| width(w, height));
        let levels = match words.fold(0.0, f64::max) {
            0.0 => 0.0,
            w => w + 8.0,
        };
        Room {
            left: side(3),
            right: side(1).max(levels),
            below: side(0),
            above: side(2),
        }
    }

    pub fn room(&self, height: f64) -> Room {
        let out = self.out(height);
        let side = |v: f64| (v + 3.0).max(8.0);
        Room {
            left: side(out.left),
            right: side(out.right),
            below: side(out.below),
            above: side(out.above),
        }
    }

    pub fn draw(self, pen: &mut Pen, layers: &Layers, ground: &mut Ground, job: &Job, at: &Placed) {
        let h = pen.height;
        let mm = 1e3 * at.scale;
        let factor = 1.0 / (mm * job.metres_per_unit);
        let (first, step) = Self::steps(h);
        let (lo, hi) = (at.lo, at.hi);
        // On the paper, the place `v` of a row that runs along `k`.
        let place = |k: usize, v: f64| at.to_paper(DVec2::splat(v))[k];

        if let Some(z) = self.ground {
            let y = place(1, z);
            pen.line(
                layers.cut,
                DVec2::new(lo.x - 6.0, y),
                DVec2::new(hi.x + 6.0, y),
            );
        }
        for (side, rows) in self.rows.iter().enumerate() {
            let k = [0, 1, 0, 1][side];
            let out = [-1.0, 1.0, 1.0, -1.0][side];
            let edge = [lo.y, hi.x, hi.y, lo.x][side];
            for (i, row) in rows.iter().enumerate() {
                let level = edge + out * (first + step * i as f64);
                let row: Vec<f64> = row.iter().map(|v| place(k, *v)).collect();
                chain(pen, layers, ground, job, k, edge, out, level, &row, factor);
            }
        }
        for (axis, v, name) in &self.grid {
            let side = [0, 3][*axis];
            let far = match self.rows[side].len() {
                0 => 3.0,
                n => first + step * (n - 1) as f64 + h * 1.2,
            };
            let on = place(*axis, *v);
            let across = 1 - axis;
            let (mut a, mut b) = (DVec2::ZERO, DVec2::ZERO);
            (a[*axis], b[*axis]) = (on, on);
            a[across] = lo[across] - far;
            b[across] = hi[across] + 5.0;
            pen.chain(layers.grid, a, b);
            let mut c = a;
            c[across] -= BUBBLE;
            pen.circle(layers.grid, c, BUBBLE);
            let tall = (BUBBLE * 1.7 / width(name, 1.0).max(0.1)).min(TEXT);
            let base = c - DVec2::new(0.0, tall * 0.5);
            pen.text(layers.text, base, tall, name, TextAlign::Center);
            ground.take(c - BUBBLE, c + BUBBLE);
        }
        for (z, words) in &self.levels {
            let y = place(1, *z);
            let long = width(words, h) + 7.0;
            let (a, b) = (DVec2::new(hi.x + 1.0, y), DVec2::new(hi.x + 1.0 + long, y));
            pen.line(layers.dim, a, b);
            // A triangle standing on it.
            let tip = DVec2::new(a.x + 2.5, y);
            let wing = DVec2::new(h * 0.55, h * 0.9);
            pen.path(
                layers.dim,
                &[tip, tip + wing, tip + DVec2::new(-wing.x, wing.y)],
                true,
            );
            let base = tip + DVec2::new(h * 0.55 + 1.0, h * 0.35);
            pen.text(layers.text, base, h, words, TextAlign::Left);
            ground.take(a, DVec2::new(b.x, y + h * 1.5));
        }
        for t in &self.tags {
            opening_tag(pen, layers, ground, t, at);
        }
        for room in &self.rooms {
            tag(pen, layers, ground, room, at);
        }
    }
}

/// Whether a wall is between another's opening, its middle at `p`, and the
/// outside: over or under it when the rows run along X.
fn before(w: &WallLine, p: DVec2, thickness: f64, k: usize, out: f64) -> bool {
    let (a, b) = (w.ends[0], w.ends[1]);
    let (from, to) = (
        a[k].min(b[k]) - w.thickness * 0.5,
        a[k].max(b[k]) + w.thickness * 0.5,
    );
    if p[k] <= from || p[k] >= to {
        return false;
    }
    let across = 1 - k;
    let t = if (b[k] - a[k]).abs() > 1e-6 {
        ((p[k] - a[k]) / (b[k] - a[k])).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let there = a[across] + (b[across] - a[across]) * t;
    // One that stands against it is the same wall.
    (there - p[across]) * out > (thickness + w.thickness) * 0.5 + 0.1
}

/// A row of sizes, each from one place to the next: a line through them all,
/// a stroke at each, and the numbers over it, those too long for their place
/// one higher.
#[allow(clippy::too_many_arguments)]
fn chain(
    pen: &mut Pen,
    layers: &Layers,
    ground: &mut Ground,
    job: &Job,
    k: usize,
    edge: f64,
    out: f64,
    level: f64,
    places: &[f64],
    factor: f64,
) {
    let [first, .., last] = places else { return };
    let h = pen.height;
    let layer = layers.dim;
    let point = |along: f64, across: f64| {
        let mut p = DVec2::ZERO;
        p[k] = along;
        p[1 - k] = across;
        p
    };
    // Read from the bottom, or from the right: the numbers over the line or
    // on its left.
    let over = if k == 0 { 1.0 } else { -1.0 };
    let turn = if k == 0 { 0.0 } else { FRAC_PI_2 };
    pen.line(layer, point(first - 1.0, level), point(last + 1.0, level));
    let slant = point(0.9, 0.9 * over);
    for v in places {
        pen.line(layer, point(*v, edge + out), point(*v, level + out));
        let on = point(*v, level);
        pen.line(layers.sign, on - slant, on + slant);
    }
    // Those that do not go in stand further out, where no other line is.
    let outward = if out * over > 0.0 { 1.0 } else { -1.0 };
    // Where the numbers of each height end.
    let mut ends = [f64::NEG_INFINITY; 3];
    for w in places.windows(2) {
        let long = w[1] - w[0];
        let words = job.length(long * factor * job.metres_per_unit);
        let wide = width(&words, h);
        // A little smaller, if it goes in then.
        let small = ((long - h * 0.3) / wide).min(1.0);
        let h = if small >= 0.75 { h * small } else { h };
        let wide = width(&words, h);
        let middle = (w[0] + w[1]) * 0.5;
        let fits = |ends: &[f64; 3], i: usize| middle - wide * 0.5 > ends[i] + h * 0.25;
        let low = small >= 0.75;
        let i = if low {
            0
        } else {
            (1..3).find(|i| fits(&ends, *i)).unwrap_or(2)
        };
        ends[i] = middle + wide * 0.5;
        let up = match i {
            0 => h * 0.35,
            _ if outward > 0.0 => h * (0.35 + 1.25 * i as f64),
            _ => -h * (1.35 + 1.25 * (i - 1) as f64),
        };
        let base = point(middle, level + over * up);
        let drawn = pen.d.entities.len();
        if i > 0 && up > 0.0 {
            pen.line(
                layer,
                point(middle, level),
                point(middle, level + over * (up - h * 0.15)),
            );
        }
        pen.text_turned(layer, base, h, &words, TextAlign::Center, turn);
        let top = point(middle, level + over * (up + h));
        let half = point(wide * 0.5, 0.0);
        let (a, b) = (base - half, top + half);
        ground.take(a.min(b), a.max(b));
        let kind = [SizeKind::Horizontal, SizeKind::Vertical][k];
        pen.mark(
            kind,
            vec![point(w[0], edge), point(w[1], edge)],
            point(middle, level),
            (base + top) * 0.5,
            &words.into(),
            factor,
            drawn,
        );
    }
}

/// A door's mark in a circle, or a window's in a hexagon, beside it on the
/// side of the wall where it lies over the least.
fn opening_tag(pen: &mut Pen, layers: &Layers, ground: &mut Ground, t: &Tag, at: &Placed) {
    let tall = SMALL.max(pen.height * 0.8);
    let r = (width(&t.words, tall) * 0.5 + tall * 0.45).max(tall * 1.15);
    let middle = at.to_paper(t.at);
    let out = t.out.normalize_or(DVec2::NEG_Y);
    let mut best: Option<(f64, DVec2)> = None;
    for side in [1.0, -1.0] {
        for off in [2.0, 4.0, 7.0, 11.0, 16.0] {
            for along in [0.0, 5.0, -5.0, 10.0, -10.0] {
                let c = middle + out * side * (r + off) + out.perp() * along;
                let half = DVec2::splat(r);
                let far = off + f64::abs(along) * 0.6;
                let cost = ground.cost(c - half, c + half) + far * 0.5;
                if best.is_none_or(|(b, _)| cost < b) {
                    best = Some((cost, c));
                }
            }
        }
    }
    let Some((_, c)) = best else { return };
    if t.door {
        pen.circle(layers.sign, c, r);
    } else {
        let corner = |k: i32| c + DVec2::from_angle(f64::from(k) * PI / 3.0) * r * 1.1;
        let corners: Vec<DVec2> = (0..6).map(corner).collect();
        pen.path(layers.sign, &corners, true);
    }
    if c.distance(middle) > r + 5.0 {
        let way = (middle - c).normalize_or_zero();
        pen.line(layers.dim, c + way * r, middle);
    }
    let base = c - DVec2::new(0.0, tall * 0.5);
    pen.text(layers.text, base, tall, &t.words, TextAlign::Center);
    ground.take(c - r, c + r);
}

/// A room's name and its floor's area, where they lie over the least.
fn tag(pen: &mut Pen, layers: &Layers, ground: &mut Ground, room: &RoomTag, at: &Placed) {
    // i18n-exempt: a measured value
    let area = format!("{:.2} m²", room.area);
    let tall = TEXT.max(pen.height);
    let small = SMALL.max(pen.height * 0.8);
    let wide = width(&room.name, tall).max(width(&area, small));
    let half = DVec2::new(wide * 0.5 + 0.8, (tall + small) * 0.5 + 1.6);
    let outline: Vec<DVec2> = room.outline.iter().map(|p| at.to_paper(*p)).collect();
    let (lo, hi) = outline
        .iter()
        .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(*p), hi.max(*p))
        });
    if !lo.is_finite() {
        return;
    }
    let rings = [outline];
    let within = Within::of(&rings);
    let middle = (lo + hi) * 0.5;
    let n = 24;
    let mut best: Option<(f64, DVec2)> = None;
    for i in 0..=n {
        for j in 0..=n {
            let t = DVec2::new(f64::from(i), f64::from(j)) / f64::from(n);
            // Its middle first of all.
            let c = middle + (t - 0.5) * (hi - lo) * 0.9;
            let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
            let out = corners
                .iter()
                .filter(|(x, y)| !within.has(c + half * DVec2::new(*x, *y)))
                .count();
            let cost =
                ground.cost(c - half, c + half) + out as f64 * 60.0 + c.distance(middle) * 0.25;
            if best.is_none_or(|(b, _)| cost < b) {
                best = Some((cost, c));
            }
        }
    }
    let Some((_, c)) = best else { return };
    let gap = 1.2;
    let foot = c.y - (tall + small + gap) * 0.5;
    pen.text(
        layers.text,
        DVec2::new(c.x, foot + small + gap),
        tall,
        &room.name,
        TextAlign::Center,
    );
    pen.text(
        layers.text,
        DVec2::new(c.x, foot),
        small,
        &area,
        TextAlign::Center,
    );
    ground.take(c - half, c + half);
}

/// A door's swing, as seen from above: from shut to square open about its
/// hinge. `shut` is the way from the hinge to its edge when it is shut, and
/// `left` whether it opens to the left of that.
pub fn swing(hinge: DVec2, shut: DVec2, left: bool) -> Mark {
    Mark::Arc {
        centre: hinge,
        radius: shut.length(),
        start: shut.to_angle().rem_euclid(2.0 * PI),
        sweep: if left { FRAC_PI_2 } else { -FRAC_PI_2 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, w: f64, h: f64) -> Vec<Vec<DVec2>> {
        let at = |a: f64, b: f64| DVec2::new(x + a, y + b);
        vec![vec![at(0.0, 0.0), at(w, 0.0), at(w, h), at(0.0, h)]]
    }

    fn long(lines: &[(DVec2, DVec2)]) -> f64 {
        lines.iter().map(|(a, b)| a.distance(*b)).sum()
    }

    /// Walls that lie over each other, or touch, have one outline round all
    /// of them.
    #[test]
    fn walls_that_meet_are_drawn_as_one() {
        let (a, b) = (square(0.0, 0.0, 4.0, 0.2), square(1.0, 0.1, 0.2, 3.0));
        let t = outline_of(&[&a, &b]);
        // Round the T: the bar's 8.4 less the 0.2 the stem goes out at, and
        // the stem's two sides from there and its head.
        assert!(
            (long(&t) - (8.4 - 0.2 + 2.0 * 2.9 + 0.2)).abs() < 1e-6,
            "{}",
            long(&t)
        );
        // Side by side, the line between them is not there.
        let (a, b) = (square(0.0, 0.0, 1.0, 1.0), square(1.0, 0.0, 1.0, 1.0));
        assert!((long(&outline_of(&[&a, &b])) - 6.0).abs() < 1e-6);
        // The same twice is there once, and apart they are two.
        assert!((long(&outline_of(&[&a, &a])) - 4.0).abs() < 1e-6);
        let c = square(3.0, 0.0, 1.0, 1.0);
        assert!((long(&outline_of(&[&a, &c])) - 8.0).abs() < 1e-6);
    }
}
