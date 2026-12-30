//! Stairs: one flight, two round a landing, or a spiral — concrete under
//! boards or open treads on stringers — with their railings.

use kreate_math::{Vec2, Vec3};

use super::pieces::{exceeds, turned_about, v, v2, within, Pieces};
use super::railing::{Along, Railing};
use crate::mesh_data::MeshData;

/// Slots of a stair: 0 the concrete, 1 the treads, 2 the stringers, posts and
/// the rest of the steel, 3 the risers, 4 the handrail, 5 the glass.
pub const STAIR_SLOTS: [&str; 6] = [
    "Concrete",
    "Stair Treads",
    "Stair Metal",
    "Stair Risers",
    "Handrail",
    "Glass",
];
const CONCRETE: i32 = 0;
const TREAD: i32 = 1;
const METAL: i32 = 2;
const RISER: i32 = 3;
const HANDRAIL: i32 = 4;
const GLASS: i32 = 5;

/// How a stair goes up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StairShape {
    Straight,
    /// A quarter turn at a landing.
    L,
    /// Back beside itself from a landing.
    U,
    /// Round a pole.
    Spiral,
}

/// What carries open treads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stringers {
    /// A plate at each side.
    Sides,
    /// One beam under their middle.
    Centre,
    None,
}

/// A stair, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct Stairs {
    pub shape: StairShape,
    pub width: f32,
    /// The height it climbs, and how far its steps run, all together; a
    /// landing comes on top of that.
    pub height: f32,
    pub length: f32,
    pub steps: u32,
    /// Which way it turns, climbing.
    pub turn_right: bool,
    /// Concrete under the treads, or open treads.
    pub solid: bool,
    /// The concrete's thickness under the steps, its underside sloping with
    /// them; zero is solid down to the floor.
    pub waist: f32,
    pub stringers: Stringers,
    pub tread: f32,
    /// How far each tread stands out over the riser under it.
    pub nosing: f32,
    /// Railings on the left and on the right, climbing.
    pub rails: [bool; 2],
    pub railing: Railing,
}

impl Default for Stairs {
    fn default() -> Self {
        Self {
            shape: StairShape::Straight,
            width: 1.0,
            height: 2.7,
            length: 3.6,
            steps: 15,
            turn_right: true,
            solid: true,
            waist: 0.15,
            stringers: Stringers::Sides,
            tread: 0.04,
            nosing: 0.025,
            rails: [true, true],
            railing: Railing {
                height: 0.9,
                ..Railing::default()
            },
        }
    }
}

/// A stair lower than this is solid to the floor: nobody walks under it, and
/// a doorstep is a block.
const LOW: f32 = 1.0;
/// A riser board's thickness.
const BOARD: f32 = 0.012;
/// Between the two flights of a stair that turns back.
const WELL: f32 = 0.1;

pub fn stairs(s: &Stairs) -> MeshData {
    let mut p = Pieces::default();
    let sizes = s.width.min(s.height).min(s.length);
    if !exceeds(sizes, 0.0) || !(s.width + s.height + s.length).is_finite() {
        return p.finish();
    }
    let n = s.steps.clamp(1, 200);
    let shape = if n < 4 && s.shape != StairShape::Spiral {
        // Too few to turn.
        StairShape::Straight
    } else {
        s.shape
    };
    let make = Make::new(s, n);
    match shape {
        StairShape::Straight => {
            make.flight(&mut p, 0.0, n, true);
            for side in make.sides() {
                let x = side * make.rail_at();
                let foot = |q: Vec3| make.tread_at(0.0, n, q.y);
                let path = [make.pitch(0.0, x, 0.5), make.pitch(0.0, x, n as f32 - 0.5)];
                make.railing([true, true]).run(&mut p, &path, &foot);
            }
        }
        StairShape::L | StairShape::U => make.turning(&mut p, shape == StairShape::U),
        StairShape::Spiral => make.spiral(&mut p),
    }
    p.finish()
}

/// A stair as it is drawn from above, in its own space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StairPlan {
    /// The front edge of each step, and the height of its tread.
    pub steps: Vec<([Vec2; 2], f32)>,
    /// Its flights and its landings, closed, a flight's foot first; and from
    /// where to where each goes up.
    pub flights: Vec<(Vec<Vec2>, [f32; 2])>,
    /// Where one walks, from its foot to its head.
    pub walk: Vec<Vec3>,
}

impl StairPlan {
    /// All of its ground: a turned one's two flights and its landing, a
    /// spiral's circle, as closed outlines.
    pub fn footprint(&self) -> Vec<Vec<Vec2>> {
        self.flights.iter().map(|(o, _)| o.clone()).collect()
    }
}

/// What is drawn of a stair on a plan.
pub fn stair_plan(s: &Stairs) -> StairPlan {
    let mut plan = StairPlan::default();
    let sizes = s.width.min(s.height).min(s.length);
    if !exceeds(sizes, 0.0) || !(s.width + s.height + s.length).is_finite() {
        return plan;
    }
    let n = s.steps.clamp(1, 200);
    let make = Make::new(s, n);
    let (w, g, r) = (make.w, make.g, make.r);
    // A flight at the origin, put in its place: its steps, its outline, the
    // way up its middle.
    let mut flight = |place: &dyn Fn(Vec3) -> Vec3, risers: u32, treads: u32, z0: f32| {
        let at = |x: f32, y: f32| place(v(x, y, 0.0)).truncate();
        for i in 0..risers {
            let y = g * i as f32;
            plan.steps
                .push(([at(-w, y), at(w, y)], z0 + r * (i + 1) as f32));
        }
        let end = g * treads as f32;
        plan.flights.push((
            vec![at(-w, 0.0), at(w, 0.0), at(w, end), at(-w, end)],
            [z0, z0 + r * risers as f32],
        ));
        let (a, b) = (at(0.0, 0.0), at(0.0, end));
        plan.walk.push(a.extend(z0));
        plan.walk.push(b.extend(z0 + r * risers as f32));
    };
    match s.shape {
        StairShape::L | StairShape::U if n >= 4 => {
            let back = s.shape == StairShape::U;
            let (first, y1, start, turn) = make.second_flight(back);
            let level = r * first as f32;
            flight(&|q| q, first, first - 1, 0.0);
            let place = |q: Vec3| turned_about(q, Vec3::ZERO, turn) + start;
            flight(&place, n - first, n - first, level);
            let ((x0, x1), y2) = make.landing_plan(back, y1);
            plan.flights.push((
                vec![v2(x0, y1), v2(x1, y1), v2(x1, y2), v2(x0, y2)],
                [level, level],
            ));
            // Over the middle of the landing.
            let middle = y1 + w;
            let top = plan.walk.split_off(1);
            let mut turn = vec![v(0.0, middle, level)];
            if back {
                turn.push(v(start.x, middle, level));
            }
            plan.walk.extend(turn);
            plan.walk.extend(top.into_iter().skip(2));
        }
        StairShape::Spiral => {
            let (pole, outer, at) = make.round_the_pole();
            for i in 0..n {
                let ends = [at(pole * 0.8, i as f32), at(outer, i as f32)];
                plan.steps
                    .push((ends.map(|p| p.truncate()), r * (i + 1) as f32));
            }
            let points = (n * 2).max(8);
            let turn = |k: u32| n as f32 * k as f32 / points as f32;
            let mut outline: Vec<Vec2> = (0..=points)
                .map(|k| at(outer, turn(k)).truncate())
                .collect();
            outline.extend(
                (0..=points)
                    .rev()
                    .map(|k| at(pole * 0.8, turn(k)).truncate()),
            );
            plan.flights.push((outline, [0.0, s.height]));
            let on = pole + s.width * 0.667;
            plan.walk = (0..=points)
                .map(|k| at(on, turn(k)).with_z(r * turn(k)))
                .collect();
        }
        _ => flight(&|q| q, n, n, 0.0),
    }
    plan
}

/// The opening a floor needs over a stair, seen from above in the stair's
/// own space: the ground of its steps from `above` up, in as few pieces as
/// have its corners. Read off the mesh, so one stretched or edited by hand
/// has the opening it shows.
pub fn stairwell(mesh: &MeshData, above: f32) -> Vec<Vec<Vec2>> {
    let points = mesh.positions();
    // What is trodden on: level, and wider than a rail.
    let mut treads: Vec<Vec<Vec2>> = Vec::new();
    for face in mesh.faces() {
        let ring: Vec<Vec3> = face.iter().map(|c| points[*c as usize]).collect();
        let n: Vec3 = (1..ring.len().saturating_sub(1))
            .map(|i| (ring[i] - ring[0]).cross(ring[i + 1] - ring[0]))
            .sum();
        let area = n.length() * 0.5;
        if n.z < n.length() * 0.999 || !exceeds(area, 0.01) || ring[0].z < above - 1e-4 {
            continue;
        }
        let around: f32 = (0..ring.len())
            .map(|i| ring[i].distance(ring[(i + 1) % ring.len()]))
            .sum();
        if area > around * 0.04 {
            treads.push(ring.iter().map(|p| p.truncate()).collect());
        }
    }
    if treads.is_empty() {
        return Vec::new();
    }
    let square = |p: &Vec<Vec2>| {
        p.len() == 4
            && (0..4).all(|i| {
                let d = p[(i + 1) % 4] - p[i];
                d.x.abs().min(d.y.abs()) < 1e-3 + d.length() * 1e-3
            })
    };
    let boxed = |p: &Vec<Vec2>| {
        p.iter()
            .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), q| {
                (lo.min(*q), hi.max(*q))
            })
    };
    if !treads.iter().all(square) {
        // Round a pole: all about it.
        let all: Vec<Vec2> = treads.iter().flatten().copied().collect();
        return vec![hull(all)];
    }
    let mut boxes: Vec<(Vec2, Vec2)> = treads.iter().map(boxed).collect();
    let area = |(lo, hi): (Vec2, Vec2)| (hi - lo).max(Vec2::ZERO).element_product();
    // Two are one when there is next to nothing in their box beside them:
    // steps in a row first, and then two flights side by side.
    for spare in [0.01, 0.12] {
        while let Some((i, j, both)) = (0..boxes.len())
            .flat_map(|i| (i + 1..boxes.len()).map(move |j| (i, j)))
            .find_map(|(i, j)| {
                let (a, b) = (boxes[i], boxes[j]);
                let both = (a.0.min(b.0), a.1.max(b.1));
                let shared = area((a.0.max(b.0), a.1.min(b.1)));
                let more = area(both) - (area(a) + area(b) - shared);
                (more <= area(both) * spare).then_some((i, j, both))
            })
        {
            boxes[i] = both;
            boxes.swap_remove(j);
        }
    }
    boxes
        .into_iter()
        .map(|(a, b)| vec![a, v2(b.x, a.y), b, v2(a.x, b.y)])
        .collect()
}

/// The convex outline round points, anticlockwise.
fn hull(mut p: Vec<Vec2>) -> Vec<Vec2> {
    p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    p.dedup_by(|a, b| a.distance(*b) < 1e-4);
    let mut out: Vec<Vec2> = Vec::new();
    for pass in 0..2 {
        let start = out.len();
        let each: Box<dyn Iterator<Item = &Vec2>> = match pass {
            0 => Box::new(p.iter()),
            _ => Box::new(p.iter().rev()),
        };
        for q in each {
            while out.len() >= start + 2 {
                let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
                if (b - a).perp_dot(*q - b) > 1e-7 {
                    break;
                }
                out.pop();
            }
            out.push(*q);
        }
        out.pop();
    }
    out
}

struct Make<'a> {
    s: &'a Stairs,
    n: u32,
    /// Half the width, the going and the rise of a step.
    w: f32,
    g: f32,
    r: f32,
    /// The treads' and the riser boards' thickness, the nosing.
    tread: f32,
    board: f32,
    nose: f32,
    /// The concrete's thickness straight down from the steps' inner corners,
    /// the treads' too; `None` for solid to the floor.
    waist: Option<f32>,
}

impl<'a> Make<'a> {
    fn new(s: &'a Stairs, n: u32) -> Self {
        let (g, r) = (s.length / n as f32, s.height / n as f32);
        let tread = within(s.tread, 0.005, r * 0.6);
        let board = if s.solid { BOARD.min(g * 0.1) } else { 0.0 };
        let slope = (g * g + r * r).sqrt() / g;
        let waist = (exceeds(s.waist, 0.01) && s.height >= LOW)
            .then(|| s.waist.min(s.height) * slope + tread);
        Self {
            s,
            n,
            w: s.width * 0.5,
            g,
            r,
            tread,
            board,
            nose: within(s.nosing, 0.0, g * 0.4),
            waist,
        }
    }

    fn sides(&self) -> impl Iterator<Item = f32> {
        let [left, right] = self.s.rails;
        [(left, -1.0), (right, 1.0)]
            .into_iter()
            .filter(|(there, _)| *there)
            .map(|(_, side)| side)
    }

    /// How far off the middle a railing stands: on the treads, or on the
    /// stringers beside them.
    fn rail_at(&self) -> f32 {
        let post = self.s.railing.post;
        (self.w - (post * 0.95).min(post * 0.5 + 0.03) - 0.008).max(self.w * 0.3)
    }

    fn railing(&self, ends: [bool; 2]) -> Along<'_> {
        Along {
            r: &self.s.railing,
            slots: [METAL, HANDRAIL, GLASS],
            ends,
            past: self.s.railing.post * 0.5 + 0.02,
        }
    }

    /// The line over the noses of a flight that starts at `z0`, `at` steps
    /// along it.
    fn pitch(&self, z0: f32, x: f32, at: f32) -> Vec3 {
        v(x, self.g * at, z0 + self.r * (at + 1.0))
    }

    /// The top of the tread at `y` along a flight of `steps`.
    fn tread_at(&self, z0: f32, steps: u32, y: f32) -> f32 {
        let step = ((y + self.board + self.nose) / self.g).floor();
        z0 + self.r * (within(step, 0.0, steps as f32 - 1.0) + 1.0)
    }

    /// A flight along +Y from the origin at `z0`, `risers` up; its last tread
    /// is level with the floor it comes to, or that floor is a landing.
    fn flight(&self, p: &mut Pieces, z0: f32, risers: u32, last: bool) {
        let treads = if last { risers } else { risers - 1 };
        let (g, r, t) = (self.g, self.r, self.tread);
        let w = if !self.s.solid && self.s.stringers == Stringers::Sides {
            // Between the stringers, let into them.
            self.w - self.stringer() + 0.002
        } else {
            self.w
        };
        for i in 0..risers {
            let (y, top) = (g * i as f32, z0 + r * (i + 1) as f32);
            if self.s.solid {
                let under = top - r;
                p.cuboid_along(
                    v(-w, y - self.board, under),
                    v(w, y, top - t),
                    Vec3::X,
                    RISER,
                );
            }
            if i < treads {
                let front = y - self.board - self.nose;
                self.nosed(p, w, front, y + g, top);
            }
        }
        if self.s.solid {
            self.concrete(p, z0, treads);
        } else {
            self.carried(p, z0, treads);
        }
    }

    /// A tread board, its front edge eased.
    fn nosed(&self, p: &mut Pieces, w: f32, front: f32, back: f32, top: f32) {
        let t = self.tread;
        let e = (t * 0.2).min(0.004);
        let profile = [
            v2(front + e, top),
            v2(front, top - e),
            v2(front, top - t + e),
            v2(front + e, top - t),
            v2(back, top - t),
            v2(back, top),
        ];
        p.prism_x(&profile, -w, w, TREAD);
    }

    /// The concrete under a flight, its steps cut for the boards.
    fn concrete(&self, p: &mut Pieces, z0: f32, treads: u32) {
        let (g, r) = (self.g, self.r);
        let end = g * treads as f32;
        let mut profile = vec![v2(0.0, z0)];
        for i in 0..treads {
            let top = z0 + r * (i + 1) as f32 - self.tread;
            profile.push(v2(g * i as f32, top));
            profile.push(v2(g * (i + 1) as f32, top));
        }
        profile.remove(0);
        // Its underside: the floor, or a slope down to it.
        match self.waist {
            Some(waist) => {
                let under = |y: f32| z0 + y * r / g - waist;
                let lands = (waist - z0) * g / r;
                if lands >= end {
                    profile.extend([v2(end, 0.0), v2(0.0, 0.0)]);
                } else {
                    profile.push(v2(end, under(end)));
                    if lands > 0.0 {
                        profile.extend([v2(lands, 0.0), v2(0.0, 0.0)]);
                    } else {
                        profile.push(v2(0.0, under(0.0)));
                    }
                }
            }
            None => profile.extend([v2(end, 0.0), v2(0.0, 0.0)]),
        }
        p.prism_x(&profile, -self.w, self.w, CONCRETE);
    }

    /// A side stringer's thickness.
    fn stringer(&self) -> f32 {
        0.04f32.min(self.s.width * 0.1)
    }

    /// What carries the treads of an open flight.
    fn carried(&self, p: &mut Pieces, z0: f32, treads: u32) {
        let (g, r) = (self.g, self.r);
        let (from, to) = (-self.nose, g * treads as f32);
        let slope = r / g;
        // A band along the pitch, from `low` to `high` over the line of the
        // steps' inner corners, cut off level at the floor and plumb at its
        // ends.
        let band = |low: f32, high: f32, from: f32| {
            let line = |y: f32| z0 + y * slope;
            // Where its upper edge comes out of the floor, if it starts
            // under it.
            let from = from.max((-high - z0) / slope);
            let mut profile = vec![v2(to, line(to) + high), v2(from, line(from) + high)];
            let bottom = line(from) + low;
            if bottom < 0.0 {
                let lands = (-low - z0) / slope;
                profile.push(v2(from, 0.0));
                if lands < to {
                    profile.push(v2(lands, 0.0));
                    profile.push(v2(to, line(to) + low));
                } else {
                    profile.push(v2(to, 0.0));
                }
            } else {
                profile.push(v2(from, bottom));
                profile.push(v2(to, line(to) + low));
            }
            profile
        };
        match self.s.stringers {
            Stringers::Sides => {
                let t = self.stringer();
                let deep = 0.12f32.min(self.s.height * 0.3);
                let profile = band(-deep, r + 0.025, from - 0.02);
                for side in [-1.0f32, 1.0] {
                    let (a, b) = (side * self.w, side * (self.w - t));
                    p.prism_x(&profile, a.min(b), a.max(b), METAL);
                }
            }
            Stringers::Centre => {
                let half = (self.s.width * 0.12).min(0.09);
                let deep = 0.2f32.min(self.s.height * 0.3);
                let top = -self.tread;
                p.prism_x(&band(top - deep, top, 0.0), -half, half, METAL);
                // A bracket under each tread, down to the beam.
                for i in 0..treads {
                    let (y, under) = (g * i as f32, z0 + r * (i + 1) as f32 - self.tread);
                    let bracket = [
                        v2(y + g * 0.08, under + 0.001),
                        v2(y + g, under + 0.001),
                        v2(y + g * 0.08, (under - r * 0.92 - 0.004).max(0.0005)),
                    ];
                    p.prism_x(&bracket, -half * 0.94, half * 0.94, METAL);
                    let plate = v(half * 2.2, g * 0.36, 0.0);
                    let at = v(0.0, y + g * 0.52, under);
                    p.cuboid(
                        at - plate - Vec3::Z * 0.006,
                        at + plate + Vec3::Z * 0.001,
                        METAL,
                    );
                }
            }
            Stringers::None => {}
        }
    }

    /// How many steps a turning stair's first flight has, how far it runs,
    /// and where the second one starts and how it is turned there.
    fn second_flight(&self, back: bool) -> (u32, f32, Vec3, f32) {
        let hand = if self.s.turn_right { 1.0 } else { -1.0 };
        let first = self.n.div_ceil(2);
        let y1 = self.g * (first - 1) as f32;
        let turn = if back {
            std::f32::consts::PI
        } else {
            std::f32::consts::FRAC_PI_2
        };
        let start = if back {
            v(hand * (self.s.width + WELL), y1, 0.0)
        } else {
            v(hand * self.w, y1 + self.w, 0.0)
        };
        (first, y1, start, -hand * turn)
    }

    /// The landing: as wide as both flights where the second comes back.
    /// From side to side, and how far it goes.
    fn landing_plan(&self, back: bool, y1: f32) -> ((f32, f32), f32) {
        let (w, wide) = (self.w, self.s.width);
        let hand = if self.s.turn_right { 1.0 } else { -1.0 };
        let far = if back { w + WELL + wide } else { w };
        let (a, b) = (-hand * w, hand * far);
        ((a.min(b), a.max(b)), y1 + wide)
    }

    /// Two flights and the landing between them.
    fn turning(&self, p: &mut Pieces, back: bool) {
        let (w, g) = (self.w, self.g);
        let hand = if self.s.turn_right { 1.0 } else { -1.0 };
        let (first, y1, start, turn) = self.second_flight(back);
        let second = self.n - first;
        let level = self.r * first as f32;
        self.flight(p, 0.0, first, false);

        let ((x0, x1), y2) = self.landing_plan(back, y1);
        let b = if hand > 0.0 { x1 } else { x0 };
        self.landing(p, (x0, x1), (y1, y2), level);
        if self.s.solid || self.s.stringers != Stringers::Sides {
            let front = y1 - self.board - self.nose;
            p.cuboid_along(
                v(-w, front, level - self.tread),
                v(w, y1, level),
                Vec3::X,
                TREAD,
            );
        }

        // The second flight, made where the first is and then put in its
        // place.
        let place = |q: Vec3| turned_about(q, Vec3::ZERO, turn) + start;
        let mark = p.mark();
        self.flight(p, level, second, true);
        p.place(mark, place);

        let e = w - self.rail_at();
        for side in self.sides() {
            let x = side * self.rail_at();
            let upper = |at: f32| place(self.pitch(level, x, at));
            let end = second as f32 - 0.5;
            // How high the floor is, wherever along the stair a post stands.
            let foot = |q: Vec3| {
                let here = turned_about(q - start, Vec3::ZERO, -turn);
                if q.y < y1 - 1e-3 && q.x.abs() <= w {
                    self.tread_at(0.0, first, q.y)
                } else if here.y > -self.nose - self.board && here.x.abs() <= w {
                    self.tread_at(level, second, here.y)
                } else {
                    level
                }
            };
            let begin = self.pitch(0.0, x, 0.5);
            if side == hand {
                // Round the inside: up to a newel in the corner, and from it
                // again, a step higher.
                let corner = v(x, y1 + e, level);
                let low = self.pitch(0.0, x, (y1 + e) / g);
                let start = if back {
                    v(start.x - hand * (w - e), y1 + e, level)
                } else {
                    corner
                };
                self.railing([true, false]).run(p, &[begin, low], &foot);
                let first = start.with_z(level + self.r * (1.0 - e / g).max(0.0));
                self.railing([false, true])
                    .run(p, &[first, upper(end)], &foot);
                let top = first.z + self.s.railing.height + 0.03;
                let post = self.railing([true, true]);
                post.post(p, start, top);
                if back {
                    post.post(p, corner, low.z + self.s.railing.height - 0.01);
                    let up = Vec3::Z * self.s.railing.height;
                    post.handrail(p, &[corner + up, start + up]);
                }
            } else {
                // Round the outside of the landing: level there, and rising
                // from one step before the next flight.
                let out = -hand * (w - e);
                let mut path = vec![begin, v(out, y1, level), v(out, y2 - e, level)];
                if back {
                    path.push(v(b - hand * e, y2 - e, level));
                }
                path.push(upper(-1.0));
                path.push(upper(end));
                self.railing([true, true]).run(p, &path, &foot);
            }
        }
    }

    /// A landing's boards, and what holds it up.
    fn landing(&self, p: &mut Pieces, (x0, x1): (f32, f32), (y0, y1): (f32, f32), z: f32) {
        let under = z - self.tread;
        p.cuboid_along(v(x0, y0, under), v(x1, y1, z), Vec3::X, TREAD);
        if self.s.solid {
            let bottom = self.waist.map_or(0.0, |waist| (z - waist).max(0.0));
            p.cuboid_along(v(x0, y0, bottom), v(x1, y1, under), Vec3::X, CONCRETE);
            return;
        }
        // Open treads come to a platform on legs.
        let deep = 0.12f32.min(under * 0.5);
        p.cuboid_along(v(x0, y0, under - deep), v(x1, y1, under), Vec3::X, METAL);
        let leg = 0.08f32.min((y1 - y0) * 0.1);
        for x in [x0 + 0.02, x1 - 0.02 - leg] {
            for y in [y0 + 0.02, y1 - 0.02 - leg] {
                let to = v(x + leg, y + leg, under - deep + 0.002);
                p.block(v(x, y, 0.0), to, 0.003, METAL);
            }
        }
    }

    /// How far round a step of a spiral goes: as deep as asked two thirds of
    /// the way out, where one walks.
    fn wedge(&self) -> f32 {
        let wide = self.s.width;
        (self.g / (0.06f32.max(wide * 0.06) + wide * 0.667)).min(1.0)
    }

    /// The pole's radius and the treads', and the place some steps along at a
    /// radius: from the −X side of a pole on the right, clockwise.
    fn round_the_pole(&self) -> (f32, f32, impl Fn(f32, f32) -> Vec3) {
        let hand = if self.s.turn_right { 1.0 } else { -1.0 };
        let wide = self.s.width;
        let pole = 0.06f32.max(wide * 0.06);
        let step = self.wedge();
        let centre = v(hand * (pole + wide * 0.5), 0.0, 0.0);
        (pole, pole + wide, move |radius: f32, turn: f32| {
            let (sin, cos) = (step * turn).sin_cos();
            centre + v(-hand * cos, sin, 0.0) * radius
        })
    }

    /// Wedges round a pole: at its foot it runs along +Y with its middle over
    /// the origin, as the others do.
    fn spiral(&self, p: &mut Pieces) {
        let (r, t) = (self.r, self.tread);
        let (pole, outer, at) = self.round_the_pole();
        let (step, centre) = (self.wedge(), at(0.0, 0.0));
        let nose = self.nose / outer / step;
        for i in 0..self.n {
            let top = r * (i + 1) as f32;
            let (from, to) = (i as f32 - nose, (i + 1) as f32);
            let bends = ((step * 8.0).ceil() as u32).clamp(2, 12);
            let mut plan: Vec<Vec2> = (0..=bends)
                .map(|k| {
                    let turn = from + (to - from) * k as f32 / bends as f32;
                    at(outer, turn).truncate()
                })
                .collect();
            plan.push(at(pole * 0.8, to).truncate());
            plan.push(at(pole * 0.8, from).truncate());
            p.prism_z(&plan, top - t, top, TREAD);
            // The arm it is welded to, and its sleeve on the pole.
            let arm = |radius: f32| at(radius, i as f32 + 0.5).with_z(top - t - 0.012);
            let bar = [
                v2(-0.02, -0.02),
                v2(0.013, -0.02),
                v2(0.013, 0.02),
                v2(-0.02, 0.02),
            ];
            p.bar(&[arm(pole * 0.8), arm(outer - 0.04)], &bar, 1, METAL);
        }
        let high = self.s.height + self.s.railing.height + 0.02;
        let cap = pole * 0.35;
        p.turned(
            &[
                (0.0, 0.0),
                (pole * 1.9, 0.0),
                (pole * 1.9, 0.008),
                (pole * 1.05, 0.012),
                (pole, 0.012),
                (pole, high),
                (pole * 0.85, high + cap * 0.6),
                (pole * 0.45, high + cap),
                (0.0, high + cap * 1.1),
            ],
            centre,
            Vec3::Z,
            32,
            METAL,
        );
        if self.s.rails == [false, false] {
            return;
        }
        let radius = outer - (self.w - self.rail_at());
        let steps = self.n as f32;
        let points = (self.n * 2).max(2);
        let path: Vec<Vec3> = (0..=points)
            .map(|k| {
                let turn = 0.5 + (steps - 1.0) * k as f32 / points as f32;
                at(radius, turn).with_z(r * (turn + 1.0))
            })
            .collect();
        let foot = |q: Vec3| {
            // Half a step under the noses' line at the middle of a tread:
            // the tread is the one the line has last passed.
            let turn = q.z / r - 1.0;
            r * (within((turn + nose + 1e-3).floor(), 0.0, steps - 1.0) + 1.0)
        };
        let rail = Along {
            past: 0.0,
            ..self.railing([true, true])
        };
        rail.run(p, &path, &foot);
    }
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::{closed_with_volume, part, reach};
    use super::super::railing::Infill;
    use super::*;

    const SHAPES: [StairShape; 4] = [
        StairShape::Straight,
        StairShape::L,
        StairShape::U,
        StairShape::Spiral,
    ];

    /// The stair on a plan is where the stair is: its ground is that of the
    /// treads and landings, and one walks up all of it.
    #[test]
    fn a_plan_of_a_stair_has_its_ground() {
        for shape in SHAPES {
            for turn_right in [true, false] {
                let s = Stairs {
                    shape,
                    turn_right,
                    nosing: 0.0,
                    rails: [false, false],
                    ..Default::default()
                };
                let plan = stair_plan(&s);
                let at = format!("{shape:?} {turn_right}");
                assert_eq!(plan.steps.len(), 15, "{at}");
                let (lo, hi) = plan
                    .flights
                    .iter()
                    .flat_map(|(o, _)| o)
                    .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| {
                        (lo.min(*p), hi.max(*p))
                    });
                let b = stairs(&s).bounds();
                // The mesh has its boards' thickness more; a spiral's pole
                // stands on a plate.
                assert!(
                    (lo - b.min.truncate()).abs().max_element() < 0.04,
                    "{at}: {lo} {b:?}"
                );
                assert!(
                    (hi - b.max.truncate()).abs().max_element() < 0.04,
                    "{at}: {hi} {b:?}"
                );
                let (first, last) = (plan.walk[0], plan.walk[plan.walk.len() - 1]);
                assert!(
                    first.z.abs() < 1e-6 && (last.z - s.height).abs() < 1e-4,
                    "{at}"
                );
                assert!(
                    plan.walk.windows(2).all(|w| w[1].z >= w[0].z - 1e-6),
                    "{at}"
                );
                // In steps of the stair's own, with no leap to elsewhere.
                let leap = |w: &[Vec3]| w[0].truncate().distance(w[1].truncate());
                let most = plan.walk.windows(2).map(leap).fold(0.0, f32::max);
                assert!(most <= s.length + 1e-3, "{at}: {most}");
            }
        }
    }

    /// The hole in the floor over a stair is one rectangle for a straight one
    /// and for one that turns back, two for one round a corner, and leaves
    /// the floor over its first steps.
    #[test]
    fn a_floor_is_opened_over_a_stair() {
        let at = |shape| Stairs {
            shape,
            nosing: 0.0,
            ..Default::default()
        };
        let wells = |shape, above| stairwell(&stairs(&at(shape)), above);
        let box_of = |p: &[Vec2]| {
            p.iter()
                .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), q| {
                    (lo.min(*q), hi.max(*q))
                })
        };
        let straight = wells(StairShape::Straight, 0.0);
        assert_eq!(straight.len(), 1, "{straight:?}");
        let (lo, hi) = box_of(&straight[0]);
        assert!((lo - v2(-0.5, 0.0)).abs().max_element() < 0.02, "{lo}");
        assert!((hi - v2(0.5, 3.6)).abs().max_element() < 0.02, "{hi}");
        // Those lower than 0.6 m, three steps of 18 cm, are under the floor.
        let part = wells(StairShape::Straight, 0.6);
        assert!((box_of(&part[0]).0.y - 0.72).abs() < 0.02, "{part:?}");
        assert_eq!(wells(StairShape::U, 0.0).len(), 1);
        assert_eq!(wells(StairShape::L, 0.0).len(), 2);
        let round = wells(StairShape::Spiral, 0.5);
        assert!(round.len() == 1 && round[0].len() > 12, "{round:?}");
        assert!(super::super::signed_area(&round[0]) > 2.0);
        assert!(wells(StairShape::Straight, 9.0).is_empty());
    }

    #[test]
    fn a_stair_of_any_kind_is_solid_and_climbs_as_high_as_asked() {
        for shape in SHAPES {
            for turn_right in [true, false] {
                for (solid, waist, stringers) in [
                    (true, 0.15, Stringers::Sides),
                    (true, 0.0, Stringers::Sides),
                    (false, 0.0, Stringers::Sides),
                    (false, 0.0, Stringers::Centre),
                    (false, 0.0, Stringers::None),
                ] {
                    for infill in [Infill::Balusters, Infill::Glass, Infill::Bars] {
                        let m = stairs(&Stairs {
                            shape,
                            turn_right,
                            solid,
                            waist,
                            stringers,
                            railing: Railing {
                                height: 0.9,
                                infill,
                                ..Railing::default()
                            },
                            ..Stairs::default()
                        });
                        closed_with_volume(&m);
                        let what = format!("{shape:?} {turn_right} {solid} {stringers:?}");
                        let (lo, hi) = reach(&part(&m, TREAD));
                        assert!((hi.z - 2.7).abs() < 1e-4, "{what}: {hi}");
                        assert!((lo.z - 0.14).abs() < 1e-4, "{what}: {lo}");
                        assert!(m.bounds().min.z > -0.003, "{what}: {}", m.bounds().min);
                    }
                }
            }
        }
    }

    /// A stack with no slope under it fills what its steps do, whatever part
    /// of that is boards.
    #[test]
    fn a_stair_solid_to_the_floor_fills_its_steps() {
        let s = Stairs {
            waist: 0.0,
            nosing: 0.0,
            rails: [false, false],
            ..Stairs::default()
        };
        // n steps fill (n + 1) / 2n of the box round them, and the boards in
        // front of the risers a little more.
        let vol = closed_with_volume(&stairs(&s));
        let full = 1.0 * 2.7 * 3.6 * 16.0 / 30.0 + 2.7 * f64::from(BOARD);
        assert!((vol - full).abs() < 2e-3, "{vol} is not {full}");
        // A slope under it takes most of that away, and doorsteps keep
        // theirs.
        let sloped = closed_with_volume(&stairs(&Stairs { waist: 0.15, ..s }));
        assert!(sloped < vol * 0.45, "{sloped}");
        let step = Stairs {
            height: 0.45,
            length: 0.9,
            steps: 3,
            ..s
        };
        let low = closed_with_volume(&stairs(&step));
        assert!(low > 0.45 * 0.9 * 0.6, "{low}");
    }

    /// The second flight goes the way it is said to turn, from a landing half
    /// way up, and nothing of it hangs in the first's way.
    #[test]
    fn a_stair_turns_the_way_it_is_told() {
        for (shape, turn_right) in [
            (StairShape::L, true),
            (StairShape::L, false),
            (StairShape::U, true),
            (StairShape::U, false),
            (StairShape::Spiral, true),
            (StairShape::Spiral, false),
        ] {
            let m = stairs(&Stairs {
                shape,
                turn_right,
                ..Stairs::default()
            });
            let top: Vec<Vec3> = part(&m, TREAD).into_iter().filter(|p| p.z > 2.69).collect();
            let (lo, hi) = reach(&top);
            let mid = (lo + hi) * 0.5;
            let right = if turn_right { 1.0 } else { -1.0 };
            assert!(mid.x * right > 0.4, "{shape:?}: {mid}");
            // The first tread is over the origin whichever it is.
            let foot: Vec<Vec3> = part(&m, TREAD).into_iter().filter(|p| p.z < 0.19).collect();
            let (lo, hi) = reach(&foot);
            assert!((lo.x + hi.x).abs() < 0.12, "{shape:?}: {lo} {hi}");
        }
    }

    #[test]
    fn railings_stand_where_they_are_asked_for() {
        let of = |rails| {
            let m = stairs(&Stairs {
                rails,
                ..Stairs::default()
            });
            part(&m, HANDRAIL)
        };
        assert!(of([false, false]).is_empty());
        assert!(of([true, false]).iter().all(|p| p.x < -0.3));
        assert!(of([false, true]).iter().all(|p| p.x > 0.3));
        let (lo, hi) = reach(&of([true, true]));
        assert!(lo.x < -0.4 && hi.x > 0.4);
        // Over the nose of each step by the height it was given.
        assert!((hi.z - (2.7 + 0.09 + 0.9)).abs() < 0.06, "{hi}");
    }

    #[test]
    fn sizes_that_leave_no_room_do_not_crash() {
        let nan = f32::NAN;
        for shape in SHAPES {
            for (width, height, length, steps, tread) in [
                (1.0, 0.0001, 3.6, 15, 1.0),
                (1.0, 2.7, 0.05, 200, 0.04),
                (nan, 2.7, 3.6, 15, 0.04),
                (1.0, nan, nan, 15, nan),
                (0.1, 10.0, 20.0, 1, 0.2),
                (5.0, 10.0, 0.05, 5, 0.2),
            ] {
                for solid in [true, false] {
                    let m = stairs(&Stairs {
                        shape,
                        width,
                        height,
                        length,
                        steps,
                        tread,
                        solid,
                        waist: 0.5,
                        nosing: 1.0,
                        ..Stairs::default()
                    });
                    assert!(m.positions().iter().all(|p| p.is_finite()));
                }
            }
        }
    }
}
