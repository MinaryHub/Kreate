//! Roofs: a deck in one of four shapes, what covers it course by course, the
//! boards at its edges, its gutters, and the walls that fill its ends.

use std::f32::consts::PI;

use kreate_math::{Vec2, Vec3};

use super::pieces::{exceeds, turned_about, v, v2, within, Pieces};
use crate::mesh_data::MeshData;

/// Slots of a roof: 0 what covers it, 1 the boards at its edges, 2 the
/// gutters, 3 the deck, 4 the walls of its ends.
pub const ROOF_SLOTS: [&str; 5] = ["Roof Tiles", "Roof Trim", "Roof Metal", "Roof Deck", "Wall"];
const COVER: i32 = 0;
const BOARDS: i32 = 1;
const METAL: i32 = 2;
const DECK: i32 = 3;
const WALL: i32 = 4;

/// What shape of roof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoofKind {
    /// Two slopes to a ridge along Y, gable ends.
    Gable,
    /// Four slopes, a short ridge (or a point over a square plan).
    Hip,
    /// One slope, rising across X.
    Shed,
    /// Level.
    Flat,
}

/// What is laid on it. A flat one has a sheet, whichever of them it is but
/// `Plain`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Covering {
    /// Clay tiles with a roll at one edge.
    Tiles,
    /// Slates or shingles, each course breaking the joints of the last.
    Slates,
    /// Sheet metal with standing seams.
    Metal,
    /// Nothing: the deck by itself.
    Plain,
}

/// A roof, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct Roof {
    pub kind: RoofKind,
    pub covering: Covering,
    /// The plan across the slopes (X) and along the ridge (Y).
    pub width: f32,
    pub length: f32,
    /// From the eaves line up to the ridge.
    pub rise: f32,
    /// The deck's thickness, straight down.
    pub thickness: f32,
    /// How far it reaches past the walls.
    pub overhang: f32,
    /// Boards along its eaves and up its ends.
    pub fascia: bool,
    pub gutters: bool,
    /// How far down from the eaves line the pipes from the gutters go; zero
    /// for none.
    pub downpipes: f32,
    /// The walls under a gable's or a shed's ends, by thickness; zero for
    /// none.
    pub end_walls: f32,
    /// How high the wall round a flat one stands over it; zero for none.
    pub parapet: f32,
}

impl Default for Roof {
    fn default() -> Self {
        Self {
            kind: RoofKind::Gable,
            covering: Covering::Tiles,
            width: 6.0,
            length: 8.0,
            rise: 2.0,
            thickness: 0.15,
            overhang: 0.4,
            fascia: true,
            gutters: true,
            downpipes: 0.0,
            end_walls: 0.2,
            parapet: 0.3,
        }
    }
}

/// How thick the boards at the edges are, and how far they reach over the
/// deck and under it.
const BOARD: f32 = 0.024;
const OVER: f32 = 0.05;
const UNDER: f32 = 0.03;
/// How far the covering hangs past the eaves' boards, over the gutter.
const DRIP: f32 = 0.05;
const GUTTER: f32 = 0.06;

/// One slope: a point `a` along its eaves and `s` up it, and the line where
/// it ends on each side.
struct Slope {
    /// The eaves' left end, seen from in front of it.
    corner: Vec3,
    along: Vec3,
    up: Vec3,
    out: Vec3,
    /// How long the eaves are, and how far up the ridge is.
    wide: f32,
    high: f32,
    /// How much each side draws in for each unit up.
    draw: f32,
}

impl Slope {
    fn new(corner: Vec3, end: Vec3, ridge: Vec3, draw: f32) -> Self {
        let along = (end - corner).normalize_or(Vec3::X);
        let to = ridge - corner;
        let rise = to - along * to.dot(along);
        let up = rise.normalize_or(Vec3::Z);
        Self {
            corner,
            along,
            up,
            out: along.cross(up),
            wide: corner.distance(end),
            high: rise.length(),
            draw,
        }
    }

    fn at(&self, a: f32, s: f32, h: f32) -> Vec3 {
        self.corner + self.along * a + self.up * s + self.out * h
    }

    /// Where it starts and ends at a height up it.
    fn sides(&self, s: f32) -> (f32, f32) {
        let in_ = self.draw * s.max(0.0);
        let mid = self.wide * 0.5;
        (in_.min(mid), (self.wide - in_).max(mid))
    }
}

/// A roof over a `width` (X) × `length` (Y) plan, its eaves line — where
/// the slopes cross the walls — at the origin's z.
pub fn roof(r: &Roof) -> MeshData {
    let mut p = Pieces::default();
    let plan = r.width.min(r.length);
    if !exceeds(plan, 0.0) || !(r.width + r.length + r.rise).is_finite() {
        return p.finish();
    }
    let r = &Roof {
        overhang: within(r.overhang, 0.0, 100.0),
        thickness: within(r.thickness, 0.001, 100.0),
        rise: r.rise.max(0.001),
        ..*r
    };
    match r.kind {
        RoofKind::Gable => gable(&mut p, r),
        RoofKind::Hip if r.length < r.width => {
            // Its ridge runs along the longer side.
            let across = Roof {
                width: r.length,
                length: r.width,
                ..*r
            };
            hip(&mut p, &across);
            let turn = PI * 0.5;
            p.place(0, |q| turned_about(q, Vec3::ZERO, turn));
        }
        RoofKind::Hip => hip(&mut p, r),
        RoofKind::Shed => shed(&mut p, r),
        RoofKind::Flat => flat(&mut p, r),
    }
    p.finish()
}

/// The slot of the deck: the covering's own, where there is none.
fn deck(r: &Roof) -> i32 {
    if r.covering == Covering::Plain {
        COVER
    } else {
        DECK
    }
}

fn gable(p: &mut Pieces, r: &Roof) {
    let half = r.width * 0.5;
    let (oh, t) = (r.overhang, r.thickness);
    let (y0, y1) = (-r.length * 0.5 - oh, r.length * 0.5 + oh);
    let slope = r.rise / half;
    let (x, ze) = (half + oh, -oh * slope);
    let ridge = v2(0.0, r.rise);
    let down = v2(0.0, t);
    for s in [-1.0f32, 1.0] {
        let eave = v2(s * x, ze);
        p.prism_y(&[eave - down, ridge - down, ridge, eave], y0, y1, deck(r));
    }
    let slopes = [
        Slope::new(v(x, y0, ze), v(x, y1, ze), v(0.0, y0, r.rise), 0.0),
        Slope::new(v(-x, y1, ze), v(-x, y0, ze), v(0.0, y1, r.rise), 0.0),
    ];
    if r.fascia {
        // Up both ends in one piece each, and along the eaves.
        let band = [
            v2(-x - BOARD, ze - t - UNDER - BOARD * slope),
            v2(0.0, r.rise - t - UNDER),
            v2(x + BOARD, ze - t - UNDER - BOARD * slope),
            v2(x + BOARD, ze + OVER - BOARD * slope),
            v2(0.0, r.rise + OVER),
            v2(-x - BOARD, ze + OVER - BOARD * slope),
        ];
        p.prism_y(&band, y0 - BOARD, y0, BOARDS);
        p.prism_y(&band, y1, y1 + BOARD, BOARDS);
    }
    for s in &slopes {
        eaves(p, r, s);
        cover(p, r, s);
    }
    crest(
        p,
        r,
        v(0.0, y0, r.rise),
        v(0.0, y1, r.rise),
        [&slopes[0], &slopes[1]],
    );
    if exceeds(r.end_walls, 0.001) {
        // Up to the deck, and a little into it.
        let into = t * 0.4;
        let edge = half - ((t - into) / slope).min(half * 0.9);
        let wall = [
            v2(-half, 0.0),
            v2(half, 0.0),
            v2(edge.max(0.0), 0.0),
            v2(0.0, r.rise - t + into),
            v2(-edge.max(0.0), 0.0),
        ];
        ends(p, r, &wall[2..]);
    }
    let wall = half + 0.02;
    for s in [-1.0f32, 1.0] {
        let y = -s * (r.length * 0.5 - 0.15).max(0.0);
        pipe(p, r, v(s * x, y, ze), Vec3::X * s, x - wall);
    }
}

/// The walls under a roof's two ends, a polygon across X.
fn ends(p: &mut Pieces, r: &Roof, wall: &[Vec2]) {
    let thick = r.end_walls.min(r.length * 0.4);
    let y = r.length * 0.5;
    for (a, b) in [(-y, -y + thick), (y - thick, y)] {
        p.run(wall, |q| v(q.x, a, q.y), Vec3::Y * (b - a), Vec3::X, WALL);
    }
}

fn hip(p: &mut Pieces, r: &Roof) {
    let half = r.width * 0.5;
    let (oh, t) = (r.overhang, r.thickness);
    let slope = r.rise / half;
    let (x, y) = (half + oh, r.length * 0.5 + oh);
    let ze = -oh * slope;
    let ridge = (y - x).max(0.0);
    // The deck, the same thickness everywhere: one shell, open to the room
    // under it.
    let mut points = Vec::with_capacity(12);
    for down in [0.0, t] {
        points.extend([
            v(-x, -y, ze - down),
            v(x, -y, ze - down),
            v(x, y, ze - down),
            v(-x, y, ze - down),
            v(0.0, -ridge, r.rise - down),
        ]);
        if ridge > 1e-6 {
            points.push(v(0.0, ridge, r.rise - down));
        }
    }
    let m = points.len() as u32 / 2;
    // Over a square both ends of the ridge are one point.
    let (r0, r1) = (4, m - 1);
    let outer = if r0 == r1 {
        vec![
            vec![0, 1, r0],
            vec![1, 2, r0],
            vec![2, 3, r0],
            vec![3, 0, r0],
        ]
    } else {
        vec![
            vec![0, 1, r0],
            vec![1, 2, r1, r0],
            vec![2, 3, r1],
            vec![3, 0, r0, r1],
        ]
    };
    let mut faces = Vec::with_capacity(12);
    for (i, f) in outer.iter().enumerate() {
        faces.push(f.iter().rev().map(|c| c + m).collect());
        let (a, b) = (i as u32, (i as u32 + 1) % 4);
        faces.push(vec![a + m, b + m, b, a]);
    }
    faces.extend(outer);
    p.solid(&points, faces, Vec3::X, deck(r));

    let top = [v(0.0, -ridge, r.rise), v(0.0, ridge, r.rise)];
    let corners = [v(-x, -y, ze), v(x, -y, ze), v(x, y, ze), v(-x, y, ze)];
    // How much a slope's sides draw in as it rises: the plan's corners are
    // square and all four slopes one pitch.
    let draw = 1.0 / (1.0 + slope * slope).sqrt();
    let slopes: Vec<Slope> = (0..4)
        .map(|i| Slope::new(corners[i], corners[(i + 1) % 4], top[i / 2], draw))
        .collect();
    let round = |out: f32, z: f32| {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(sx, sy)| v(sx * (x + out), sy * (y + out), z))
    };
    if r.fascia {
        let board = [
            v2(0.0, -t - UNDER),
            v2(BOARD, -t - UNDER),
            v2(BOARD, 0.0),
            v2(0.0, BOARD * slope),
        ];
        p.moulding(&round(0.0, ze), Vec3::Z, &board, true, BOARDS);
    }
    if r.gutters {
        let at = round(if r.fascia { BOARD } else { 0.0 }, ze - 0.02);
        p.moulding(&at, Vec3::Z, &trough(GUTTER, 0.002), true, METAL);
    }
    for s in &slopes {
        cover(p, r, s);
    }
    if ridge > 1e-3 {
        crest(p, r, top[0], top[1], [&slopes[1], &slopes[3]]);
    }
    for i in 0..4 {
        let before = &slopes[(i + 3) % 4];
        let to = if i == 0 || i == 1 { top[0] } else { top[1] };
        crest(p, r, corners[i], to, [&slopes[i], before]);
    }
    for (s, along) in [(-1.0f32, 1.0f32), (1.0, -1.0)] {
        let at = v(s * x, along * (r.length * 0.5 - 0.15).max(0.0), ze);
        pipe(p, r, at, Vec3::X * s, oh - 0.02);
    }
}

fn shed(p: &mut Pieces, r: &Roof) {
    // Rising from the eaves at −X to `rise` at +X.
    let half = r.width * 0.5;
    let (oh, t) = (r.overhang, r.thickness);
    let (y0, y1) = (-r.length * 0.5 - oh, r.length * 0.5 + oh);
    let slope = r.rise / r.width;
    let z = |x: f32| (x + half) * slope;
    let (a, b) = (-half - oh, half + oh);
    p.prism_y(
        &[v2(a, z(a) - t), v2(b, z(b) - t), v2(b, z(b)), v2(a, z(a))],
        y0,
        y1,
        deck(r),
    );
    let s = Slope::new(v(a, y1, z(a)), v(a, y0, z(a)), v(b, y1, z(b)), 0.0);
    if r.fascia {
        let (a, b) = (a - BOARD, b + BOARD);
        let band = [
            v2(a, z(a) - t - UNDER),
            v2(b, z(b) - t - UNDER),
            v2(b, z(b) + OVER),
            v2(a, z(a) + OVER),
        ];
        p.prism_y(&band, y0 - BOARD, y0, BOARDS);
        p.prism_y(&band, y1, y1 + BOARD, BOARDS);
        // Along the top, over the covering's upper edge.
        let e = b - BOARD;
        p.prism_y(
            &[
                v2(e, z(e) - t - UNDER),
                v2(b, z(e) - t - UNDER),
                v2(b, z(e) + OVER + 0.01),
                v2(e - 0.06, z(e - 0.06) + OVER + 0.01),
                v2(e - 0.06, z(e - 0.06) + OVER - 0.004),
                v2(e, z(e) + OVER - 0.004),
            ],
            y0,
            y1,
            BOARDS,
        );
    }
    eaves(p, r, &s);
    cover(p, r, &s);
    if exceeds(r.end_walls, 0.001) {
        let into = t * 0.4;
        let start = (-half + (t - into) / slope).min(half * 0.9);
        let top = z(half) - t + into;
        if top > 0.0 {
            ends(p, r, &[v2(start, 0.0), v2(half, 0.0), v2(half, top)]);
            // And the high side between them.
            let thick = r.end_walls.min(r.width * 0.4).min(half - start);
            let y = r.length * 0.5 - r.end_walls.min(r.length * 0.4);
            p.run(
                &[
                    v2(half - thick, 0.0),
                    v2(half, 0.0),
                    v2(half, top),
                    v2(half - thick, top - thick * slope),
                ],
                |q| v(q.x, -y, q.y),
                Vec3::Y * (y * 2.0),
                Vec3::Y,
                WALL,
            );
        }
    }
    let at = v(a, (r.length * 0.5 - 0.15).max(0.0), z(a));
    pipe(p, r, at, -Vec3::X, oh - 0.02);
}

fn flat(p: &mut Pieces, r: &Roof) {
    let (oh, t) = (r.overhang, r.thickness);
    let (x, y) = (r.width * 0.5 + oh, r.length * 0.5 + oh);
    p.cuboid(v(-x, -y, 0.0), v(x, y, t), deck(r));
    let round = |z: f32| [v(-x, -y, z), v(x, -y, z), v(x, y, z), v(-x, y, z)];
    let thick = 0.15f32.min(x.min(y) * 0.3);
    let wall = exceeds(r.parapet, 0.02);
    if wall {
        let h = r.parapet;
        let section = [v2(-thick, 0.0), v2(0.0, 0.0), v2(0.0, h), v2(-thick, h)];
        let slots = [WALL; 4];
        p.moulding_of(&round(t), Vec3::Z, &section, true, &slots, true);
        // The coping: over both faces, falling inward, a drip under each
        // edge.
        let (a, b) = (-thick - 0.035, 0.035);
        let coping = [
            v2(a, h + 0.006),
            v2(a + 0.012, h),
            v2(b - 0.012, h),
            v2(b, h + 0.006),
            v2(b, h + 0.05),
            v2(a, h + 0.035),
        ];
        p.moulding(&round(t), Vec3::Z, &coping, true, BOARDS);
    }
    if r.covering == Covering::Plain {
        return;
    }
    // The sheet that keeps the rain out, turned up against the wall or down
    // over the edge.
    let edge = if wall { thick } else { -0.02 };
    p.cuboid(
        v(-x + edge, -y + edge, t),
        v(x - edge, y - edge, t + 0.01),
        COVER,
    );
    if wall {
        let up = 0.15f32.min(r.parapet * 0.6);
        let flashing = [
            v2(-thick, 0.009),
            v2(-thick, up),
            v2(-thick - 0.004, up - 0.006),
            v2(-thick - 0.012, 0.06f32.min(up * 0.5)),
            v2(-thick - 0.05, 0.009),
        ];
        p.moulding(&round(t), Vec3::Z, &flashing, true, COVER);
    } else {
        let lip = [
            v2(0.0, -0.06),
            v2(0.02, -0.06),
            v2(0.02, 0.012),
            v2(0.0, 0.012),
        ];
        p.moulding(&round(t), Vec3::Z, &lip, true, BOARDS);
    }
}

/// A half-round gutter's section, hung by its back edge: x out from what it
/// hangs on, y up from its rim.
fn trough(r: f32, thick: f32) -> Vec<Vec2> {
    const ROUND: usize = 12;
    let arc = |r: f32, i: usize| {
        let (sin, cos) = (PI * i as f32 / ROUND as f32).sin_cos();
        v2(GUTTER + 0.004 - r * cos, -r * sin)
    };
    let mut points: Vec<Vec2> = (0..=ROUND).map(|i| arc(r, i)).collect();
    points.extend((0..=ROUND).rev().map(|i| arc(r - thick, i)));
    points
}

/// The board along a slope's eaves and the gutter on it.
fn eaves(p: &mut Pieces, r: &Roof, s: &Slope) {
    let flat = s.up.truncate().length().max(1e-3);
    let slope = s.up.z / flat;
    let path = [s.corner, s.at(s.wide, 0.0, 0.0)];
    if r.fascia {
        let board = [
            v2(0.0, -r.thickness - UNDER),
            v2(BOARD, -r.thickness - UNDER),
            v2(BOARD, -0.002),
            v2(0.0, BOARD * slope),
        ];
        p.moulding(&path, Vec3::Z, &board, false, BOARDS);
    }
    if !r.gutters {
        return;
    }
    let out = s.along.cross(Vec3::Z);
    let hang = |q: Vec3| q + out * if r.fascia { BOARD } else { 0.0 } - Vec3::Z * 0.02;
    let (a, b) = (hang(path[0]), hang(path[1]));
    p.moulding(&[a, b], Vec3::Z, &trough(GUTTER, 0.002), false, METAL);
    // Its two ends stopped, and a strap round it every metre or so.
    let disc: Vec<Vec2> = trough(GUTTER + 0.001, 0.002)[..13].to_vec();
    for (at, way) in [(a, -1.0), (b, 1.0)] {
        let cap = |q: Vec2| at + out * q.x + Vec3::Z * (q.y + 0.0005);
        p.run(&disc, cap, s.along * way * 0.003, Vec3::Z, METAL);
    }
    let n = ((s.wide / 0.9).round() as u32).clamp(1, 200);
    let strap = trough(GUTTER + 0.003, 0.0028);
    for i in 0..n {
        let at = a + s.along * (s.wide * (i as f32 + 0.5) / n as f32 - 0.01);
        let to = at + s.along * 0.02;
        p.moulding(&[at, to], Vec3::Z, &strap, false, METAL);
    }
}

/// A pipe from a gutter's underside back to the wall and down it. `at` is the
/// deck's edge over it, `out` away from the wall and `reach` how far off that
/// is.
fn pipe(p: &mut Pieces, r: &Roof, at: Vec3, out: Vec3, reach: f32) {
    if !r.gutters || !exceeds(r.downpipes, 0.4) || r.kind == RoofKind::Flat {
        return;
    }
    let radius = 0.038;
    let from = at + out * (GUTTER + 0.004 + if r.fascia { BOARD } else { 0.0 });
    let from = from - Vec3::Z * (0.02 + GUTTER - 0.004);
    let back = (from.dot(out) - at.dot(out) + reach - radius - 0.03).max(0.0);
    let wall = from - out * back;
    // Down past the eaves' board and the deck before it goes back.
    let turn = from.z - 0.06 - r.thickness;
    let foot = -r.downpipes + 0.12;
    if turn - back < foot + 0.1 {
        return;
    }
    let down = |q: Vec3, z: f32| q.with_z(z);
    p.tube(
        &[
            from,
            down(from, turn),
            down(wall, turn - back * 0.8),
            down(wall, foot),
            down(wall + out * 0.09, foot - 0.06),
        ],
        radius,
        1,
        METAL,
    );
    // Clips on the wall.
    let tall = turn - back - foot;
    let n = ((tall / 1.2).ceil() as u32).clamp(1, 40);
    for i in 0..n {
        let z = foot + 0.15 + (tall - 0.3).max(0.0) * i as f32 / n.max(2) as f32;
        p.rod(
            down(wall, z - 0.015),
            down(wall, z + 0.015),
            radius + 0.004,
            METAL,
        );
        p.rod(
            down(wall, z),
            down(wall - out * (radius + 0.035), z),
            0.006,
            METAL,
        );
    }
}

/// How high what covers a roof stands off its deck.
fn stands(r: &Roof) -> f32 {
    match r.covering {
        Covering::Tiles => 0.04,
        Covering::Slates => 0.022,
        Covering::Metal => 0.012,
        Covering::Plain => 0.0,
    }
}

/// How much larger than life the tiles are laid on a roof of this many
/// square metres: those of a hangar would be a million faces.
fn coarse(area: f32, each: f32, faces: f32) -> f32 {
    const MOST: f32 = 60_000.0;
    (area / each * faces / MOST).sqrt().max(1.0)
}

fn cover(p: &mut Pieces, r: &Roof, s: &Slope) {
    if !exceeds(s.wide.min(s.high), 0.02) {
        return;
    }
    let area = s.wide * s.high;
    // Tiles stop a little short of the ridge, under what caps it.
    let top = s.high - 0.004;
    match r.covering {
        Covering::Plain => {}
        Covering::Tiles => {
            let k = coarse(area, 0.3 * 0.34, 28.0);
            let (wide, gauge, thick) = (0.3 * k, 0.34 * k, 0.014);
            let n = ((s.wide / wide).round() as u32).clamp(1, 2000);
            let wide = s.wide / n as f32;
            // A roll at one side of each tile and a pan across the rest.
            let roll = [
                (0.0, 0.0),
                (0.06, 0.45),
                (0.13, 0.85),
                (0.21, 1.0),
                (0.29, 0.85),
                (0.36, 0.45),
                (0.42, 0.0),
            ];
            let mut across: Vec<(f32, f32)> = (0..n)
                .flat_map(|i| roll.map(|(u, h)| ((i as f32 + u) * wide, h * 0.034)))
                .collect();
            across.push((s.wide, 0.0));
            let courses = (((top + DRIP) / gauge).ceil() as u32).clamp(1, 2000);
            for c in 0..courses {
                let from = c as f32 * gauge - DRIP;
                let to = (from + gauge * 1.2).min(top);
                course(p, s, &across, (from, to), (thick * 2.2, thick * 1.1), thick);
            }
        }
        Covering::Slates => {
            let k = coarse(area, 0.25 * 0.2, 6.0);
            let (wide, gauge, thick) = (0.25 * k, 0.2 * k, 0.007);
            let courses = (((top + DRIP) / gauge).ceil() as u32).clamp(1, 4000);
            for c in 0..courses {
                let from = c as f32 * gauge - DRIP;
                let to = (from + gauge * 1.9).min(top);
                let shift = if c % 2 == 0 { 0.0 } else { wide * 0.5 };
                let n = ((s.wide / wide).ceil() as u32 + 1).min(4000);
                for i in 0..n {
                    let a = i as f32 * wide - shift;
                    let b = (a + wide - 0.003).min(s.wide);
                    // No two split alike.
                    let odd = ((c * 7 + i * 13) % 5) as f32 * 0.0006;
                    let across = [(a.max(0.0), odd), (b, odd)];
                    if b - a.max(0.0) > 0.004 {
                        course(p, s, &across, (from, to), (thick * 2.6, thick * 0.9), thick);
                    }
                }
            }
        }
        Covering::Metal => {
            let sheet = [(0.0, 0.0), (s.wide, 0.0)];
            course(p, s, &sheet, (-DRIP * 0.8, top), (0.006, 0.006), 0.005);
            let n = ((s.wide / 0.45).round() as u32).clamp(1, 2000);
            for i in 0..=n {
                let half = 0.006;
                let a = within(s.wide * i as f32 / n as f32, half, s.wide - half);
                // Up to where the slope ends over it.
                let reach = if s.draw > 1e-4 {
                    (a.min(s.wide - a) / s.draw).min(top)
                } else {
                    top
                };
                if reach < 0.05 {
                    continue;
                }
                let section = [
                    (a - half, 0.004),
                    (a + half, 0.004),
                    (a + half, 0.03),
                    (a + half * 0.4, 0.034),
                    (a - half * 0.4, 0.034),
                    (a - half, 0.03),
                ];
                let ring = |up: f32| section.map(|(a, h)| s.at(a, up, h)).to_vec();
                p.loft(&[ring(-DRIP * 0.8), ring(reach)], COVER);
            }
        }
    }
}

/// One course of tiles, or one of them: a strip `thick`, its foot `lift.0`
/// off the deck — on the course under it — and its head `lift.1`. `across`
/// is its shape from side to side, as how far along the eaves and how high;
/// what is past the slope's sides is cut off along them.
fn course(
    p: &mut Pieces,
    s: &Slope,
    across: &[(f32, f32)],
    (from, to): (f32, f32),
    lift: (f32, f32),
    thick: f32,
) {
    if to - from < 0.01 {
        return;
    }
    let (low, high) = (s.sides(from), s.sides(to));
    // Between the two sides at its foot, which is the wider end.
    let inside: Vec<(f32, f32)> = across
        .iter()
        .enumerate()
        .filter(|(i, (a, _))| {
            let next = across.get(i + 1).map_or(*a, |n| n.0);
            let last = if *i > 0 { across[i - 1].0 } else { *a };
            next > low.0 && last < low.1
        })
        .map(|(_, q)| *q)
        .collect();
    let m = inside.len();
    if m < 2 {
        return;
    }
    let mut rows: [Vec<Vec3>; 4] = std::array::from_fn(|_| Vec::with_capacity(m));
    for (a, h) in &inside {
        let (foot, head) = (within(*a, low.0, low.1), within(*a, high.0, high.1));
        rows[0].push(s.at(foot, from, lift.0 + h + thick));
        rows[1].push(s.at(head, to, lift.1 + h + thick));
        rows[2].push(s.at(head, to, lift.1 + h));
        rows[3].push(s.at(foot, from, lift.0 + h));
    }
    let points: Vec<Vec3> = rows.concat();
    let at = |row: usize, i: usize| (row * m + i) as u32;
    let mut faces = Vec::with_capacity(m * 4);
    for i in 0..m - 1 {
        for row in 0..4 {
            let next = (row + 1) % 4;
            faces.push(vec![
                at(row, i),
                at(row, i + 1),
                at(next, i + 1),
                at(next, i),
            ]);
        }
    }
    faces.push((0..4).map(|row| at(row, 0)).collect());
    faces.push((0..4).rev().map(|row| at(row, m - 1)).collect());
    p.solid(&points, faces, s.along, COVER);
}

/// What covers the line two slopes meet along, from `a` to `b`: half-round
/// tiles end over end, or a folded strip.
fn crest(p: &mut Pieces, r: &Roof, a: Vec3, b: Vec3, slopes: [&Slope; 2]) {
    let (long, way) = (a.distance(b), (b - a).normalize_or(Vec3::Y));
    if r.covering == Covering::Plain || !exceeds(long, 0.05) {
        return;
    }
    let up = (slopes[0].out + slopes[1].out).normalize_or(Vec3::Z);
    let side = way.cross(up).normalize_or(Vec3::X);
    if r.covering == Covering::Tiles {
        const ROUND: usize = 10;
        let n = ((long / 0.36).ceil() as u32).clamp(1, 1000);
        let step = long / n as f32;
        let ring = |at: Vec3, radius: f32| -> Vec<Vec3> {
            let arc = |radius: f32, i: usize| {
                let (sin, cos) = (PI * i as f32 / ROUND as f32).sin_cos();
                at + side * radius * cos + up * radius * sin
            };
            let mut points: Vec<Vec3> = (0..=ROUND).map(|i| arc(radius, i)).collect();
            points.extend((0..=ROUND).rev().map(|i| arc(radius - 0.014, i)));
            points
        };
        // Low enough on the two slopes that no gap shows under its edges.
        let sink = up * (stands(r) * 0.2 - 0.012);
        for i in 0..n {
            let from = a + way * step * i as f32 + sink;
            // Each laps the one before it, and is a little wider there.
            let lap = if i > 0 { 0.035 } else { 0.0 };
            let (wide, narrow) = (0.118, 0.106);
            p.loft(
                &[
                    ring(from - way * lap, wide),
                    ring(from + way * 0.03, wide),
                    ring(from + way * 0.034, wide - 0.006),
                    ring(from + way * step, narrow),
                ],
                COVER,
            );
        }
        return;
    }
    // A strip folded along the line, lying on what covers the slopes.
    let (reach, lie, thick) = if r.covering == Covering::Metal {
        (0.13, 0.034, 0.003)
    } else {
        (0.14, stands(r) + 0.004, 0.006)
    };
    let fold = |h: f32| {
        let k = up.dot(slopes[0].out).max(0.2);
        up * (h / k)
    };
    let wing = |s: &Slope, h: f32| {
        let down = way.cross(s.out);
        let down = if down.dot(s.up) > 0.0 { -down } else { down };
        down.normalize_or(Vec3::X) * reach + s.out * h
    };
    let ring = |at: Vec3| {
        vec![
            at + wing(slopes[0], lie + thick),
            at + fold(lie + thick),
            at + wing(slopes[1], lie + thick),
            at + wing(slopes[1], lie),
            at + fold(lie),
            at + wing(slopes[0], lie),
        ]
    };
    p.loft(&[ring(a), ring(b)], COVER);
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::{closed_with_volume, part, reach};
    use super::*;

    const KINDS: [RoofKind; 4] = [
        RoofKind::Gable,
        RoofKind::Hip,
        RoofKind::Shed,
        RoofKind::Flat,
    ];
    const COVERINGS: [Covering; 4] = [
        Covering::Tiles,
        Covering::Slates,
        Covering::Metal,
        Covering::Plain,
    ];

    #[test]
    fn every_roof_is_solid_and_as_high_as_its_ridge() {
        for kind in KINDS {
            for covering in COVERINGS {
                for (width, length) in [(6.0, 8.0), (6.0, 6.0), (8.0, 5.0)] {
                    let m = roof(&Roof {
                        kind,
                        covering,
                        width,
                        length,
                        downpipes: 2.7,
                        ..Roof::default()
                    });
                    closed_with_volume(&m);
                    // A flat one's sheet stops at the wall round it.
                    let (lo, hi) = if kind == RoofKind::Flat {
                        (m.bounds().min, m.bounds().max - Vec3::Z * 0.35)
                    } else {
                        reach(&part(&m, COVER))
                    };
                    let what = format!("{kind:?} {covering:?} {width}x{length}: {lo} {hi}");
                    let want = match kind {
                        RoofKind::Flat => 0.15,
                        // Its slope goes on over the overhang.
                        RoofKind::Shed => 2.0 + 0.4 * 2.0 / width,
                        _ => 2.0,
                    };
                    assert!(hi.z > want - 0.03 && hi.z < want + 0.2, "{what}");
                    // It reaches past the walls, and not much past its edge.
                    let (x, y) = (width * 0.5 + 0.4, length * 0.5 + 0.4);
                    assert!((hi.x - x).abs() < 0.12 && (lo.x + x).abs() < 0.12, "{what}");
                    assert!((hi.y - y).abs() < 0.12 && (lo.y + y).abs() < 0.12, "{what}");
                }
            }
        }
    }

    /// Bare, a roof is its deck: the shapes others are built on.
    #[test]
    fn a_bare_roof_is_its_deck() {
        let bare = |kind| {
            roof(&Roof {
                kind,
                covering: Covering::Plain,
                fascia: false,
                gutters: false,
                end_walls: 0.0,
                parapet: 0.0,
                overhang: 0.3,
                ..Roof::default()
            })
        };
        assert_eq!(bare(RoofKind::Gable).num_faces(), 12);
        assert_eq!(bare(RoofKind::Hip).num_faces(), 12);
        assert_eq!(bare(RoofKind::Shed).num_faces(), 6);
        assert_eq!(bare(RoofKind::Flat).num_faces(), 6);
        // Each is as thick as asked straight down, all over its plan.
        for kind in KINDS {
            let vol = closed_with_volume(&bare(kind));
            assert!((vol - 6.6 * 8.6 * 0.15).abs() < 1e-3, "{kind:?}: {vol}");
        }
    }

    /// Tiles lie on the slope they are for: none under the deck, none in the
    /// air, none past a hip.
    #[test]
    fn tiles_lie_on_their_slopes() {
        for covering in [Covering::Tiles, Covering::Slates, Covering::Metal] {
            let m = roof(&Roof {
                kind: RoofKind::Hip,
                covering,
                ..Roof::default()
            });
            let slope = 2.0 / 3.0f32;
            for q in part(&m, COVER) {
                let up = (3.0 - q.x.abs()).min(4.0 - q.y.abs()) * slope;
                let off = q.z - up;
                assert!(off > -0.06 && off < 0.19, "{covering:?}: {off} at {q}");
            }
        }
    }

    /// A roof the size of a hangar does not come to a million faces.
    #[test]
    fn a_large_roof_is_laid_with_larger_tiles() {
        for covering in COVERINGS {
            let m = roof(&Roof {
                width: 50.0,
                length: 50.0,
                rise: 10.0,
                covering,
                ..Roof::default()
            });
            assert!(m.num_faces() < 250_000, "{covering:?}: {}", m.num_faces());
        }
    }

    #[test]
    fn sizes_that_leave_no_room_do_not_crash() {
        let nan = f32::NAN;
        for kind in KINDS {
            for covering in COVERINGS {
                for (width, length, rise, thickness, overhang) in [
                    (nan, 8.0, nan, 0.15, 0.4),
                    (0.1, 0.1, 10.0, 1.0, 2.0),
                    (6.0, 8.0, 0.01, 1.0, 0.0),
                    (6.0, 8.0, 2.0, nan, nan),
                    (0.1, 50.0, 0.01, 0.01, 2.0),
                ] {
                    let m = roof(&Roof {
                        kind,
                        covering,
                        width,
                        length,
                        rise,
                        thickness,
                        overhang,
                        downpipes: 1.0,
                        ..Roof::default()
                    });
                    assert!(m.positions().iter().all(|p| p.is_finite()));
                }
            }
        }
    }
}
