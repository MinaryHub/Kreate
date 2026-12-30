//! More of the parts that are bought and not made: pins, retaining rings,
//! O-rings, set screws, countersunk and button head screws, and the aluminium
//! profiles machines are framed with. The rest of them are in [`crate::mech`].
//!
//! Sizes are the standards' own, in millimetres.

use std::f64::consts::{PI, TAU};

use kreate_math::DVec2;

use crate::mech::{hexagon, metric_thread, round, together, METRIC};
use crate::mesh_data::MeshData;
use crate::recipe::{Recipe, Section, Step};

const MM: f64 = 0.001;

/// The points of an arc about `centre` from one angle to another, both in it,
/// and the one half way.
fn arc(centre: DVec2, r: f64, from: f64, to: f64, step: f64) -> Vec<DVec2> {
    let half = ((to - from).abs() / step * 0.5).ceil().max(2.0) as usize;
    let at = |i: usize| from + (to - from) * i as f64 / (2 * half) as f64;
    (0..=2 * half)
        .map(|i| centre + DVec2::from_angle(at(i)) * r)
        .collect()
}

// --- pins -------------------------------------------------------------------------

/// Parallel pins, ISO 2338 and ISO 8734: the diameters there are, and how long
/// the chamfer at either end of each is.
pub const PINS: [(f64, f64); 14] = [
    (1.0, 0.2),
    (1.2, 0.25),
    (1.5, 0.3),
    (2.0, 0.35),
    (2.5, 0.4),
    (3.0, 0.5),
    (4.0, 0.63),
    (5.0, 0.8),
    (6.0, 1.2),
    (8.0, 1.6),
    (10.0, 2.0),
    (12.0, 2.5),
    (16.0, 3.0),
    (20.0, 3.5),
];

/// The pin of [`PINS`] at `size`, `length` metres long, standing on z = 0.
pub fn pin(size: usize, length: f64) -> Recipe {
    let (d, chamfer) = PINS[size.min(PINS.len() - 1)];
    let (r, c) = (d * 0.5 * MM, (chamfer * MM).min(length * 0.4));
    let end = r - c * 15f64.to_radians().tan();
    let section = [
        (0.0, 0.0),
        (end, 0.0),
        (r, c),
        (r, length - c),
        (end, length),
        (0.0, length),
    ];
    let section = section.iter().map(|p| DVec2::from(*p)).collect();
    Recipe::of(vec![Step::Turned(section)])
}

// --- retaining rings ----------------------------------------------------------------

/// A retaining ring, in mm: the shaft or the bore it is for, how far its lugs
/// stand from its groove's floor at most, how wide it is opposite its gap, the
/// holes for the pliers, how thick it is, and its groove's diameter and width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RetainingRing {
    pub of: f64,
    pub lug: f64,
    pub rim: f64,
    pub hole: f64,
    pub thick: f64,
    pub groove: f64,
    pub width: f64,
}

const fn rr(
    of: f64,
    [lug, rim, hole]: [f64; 3],
    [thick, groove, width]: [f64; 3],
) -> RetainingRing {
    RetainingRing {
        of,
        lug,
        rim,
        hole,
        thick,
        groove,
        width,
    }
}

/// DIN 471, for shafts.
pub const SHAFT_RINGS: [RetainingRing; 35] = [
    rr(3.0, [1.9, 0.8, 1.0], [0.4, 2.8, 0.5]),
    rr(4.0, [2.2, 0.9, 1.0], [0.4, 3.8, 0.5]),
    rr(5.0, [2.5, 1.1, 1.0], [0.6, 4.8, 0.7]),
    rr(6.0, [2.7, 1.3, 1.2], [0.7, 5.7, 0.8]),
    rr(7.0, [3.1, 1.4, 1.2], [0.8, 6.7, 0.9]),
    rr(8.0, [3.2, 1.5, 1.2], [0.8, 7.6, 0.9]),
    rr(9.0, [3.3, 1.7, 1.2], [1.0, 8.6, 1.1]),
    rr(10.0, [3.3, 1.8, 1.5], [1.0, 9.6, 1.1]),
    rr(12.0, [3.3, 1.8, 1.7], [1.0, 11.5, 1.1]),
    rr(14.0, [3.5, 2.1, 1.7], [1.0, 13.4, 1.1]),
    rr(15.0, [3.6, 2.2, 1.7], [1.0, 14.3, 1.1]),
    rr(16.0, [3.7, 2.2, 1.7], [1.0, 15.2, 1.1]),
    rr(17.0, [3.8, 2.3, 1.7], [1.0, 16.2, 1.1]),
    rr(18.0, [3.9, 2.4, 2.0], [1.2, 17.0, 1.3]),
    rr(20.0, [4.0, 2.6, 2.0], [1.2, 19.0, 1.3]),
    rr(22.0, [4.2, 2.8, 2.0], [1.2, 21.0, 1.3]),
    rr(24.0, [4.4, 3.0, 2.0], [1.2, 22.9, 1.3]),
    rr(25.0, [4.4, 3.0, 2.0], [1.2, 23.9, 1.3]),
    rr(28.0, [4.7, 3.2, 2.0], [1.5, 26.6, 1.6]),
    rr(30.0, [5.0, 3.5, 2.0], [1.5, 28.6, 1.6]),
    rr(32.0, [5.2, 3.6, 2.5], [1.5, 30.3, 1.6]),
    rr(35.0, [5.6, 3.9, 2.5], [1.5, 33.0, 1.6]),
    rr(38.0, [5.8, 4.2, 2.5], [1.75, 36.0, 1.85]),
    rr(40.0, [6.0, 4.4, 2.5], [1.75, 37.5, 1.85]),
    rr(45.0, [6.7, 4.7, 2.5], [1.75, 42.5, 1.85]),
    rr(50.0, [6.9, 5.1, 2.5], [2.0, 47.0, 2.15]),
    rr(55.0, [7.2, 5.4, 2.5], [2.0, 52.0, 2.15]),
    rr(60.0, [7.4, 5.8, 2.5], [2.0, 57.0, 2.15]),
    rr(65.0, [7.8, 6.3, 3.0], [2.5, 62.0, 2.65]),
    rr(70.0, [8.1, 6.6, 3.0], [2.5, 67.0, 2.65]),
    rr(75.0, [8.4, 7.0, 3.0], [2.5, 72.0, 2.65]),
    rr(80.0, [8.6, 7.4, 3.0], [2.5, 76.5, 2.65]),
    rr(85.0, [8.7, 7.8, 3.5], [3.0, 81.5, 3.15]),
    rr(90.0, [8.8, 8.2, 3.5], [3.0, 86.5, 3.15]),
    rr(100.0, [9.6, 9.0, 3.5], [3.0, 96.5, 3.15]),
];

/// DIN 472, for bores.
pub const BORE_RINGS: [RetainingRing; 32] = [
    rr(8.0, [2.4, 1.1, 1.0], [0.8, 8.4, 0.9]),
    rr(10.0, [3.2, 1.4, 1.2], [1.0, 10.4, 1.1]),
    rr(12.0, [3.4, 1.7, 1.5], [1.0, 12.5, 1.1]),
    rr(14.0, [3.7, 1.9, 1.7], [1.0, 14.6, 1.1]),
    rr(15.0, [3.7, 2.0, 1.7], [1.0, 15.7, 1.1]),
    rr(16.0, [3.8, 2.0, 1.7], [1.0, 16.8, 1.1]),
    rr(18.0, [4.1, 2.2, 2.0], [1.0, 19.0, 1.1]),
    rr(19.0, [4.1, 2.2, 2.0], [1.0, 20.0, 1.1]),
    rr(20.0, [4.2, 2.3, 2.0], [1.0, 21.0, 1.1]),
    rr(22.0, [4.2, 2.5, 2.0], [1.0, 23.0, 1.1]),
    rr(24.0, [4.4, 2.6, 2.0], [1.2, 25.2, 1.3]),
    rr(25.0, [4.5, 2.7, 2.0], [1.2, 26.2, 1.3]),
    rr(26.0, [4.7, 2.8, 2.0], [1.2, 27.2, 1.3]),
    rr(28.0, [4.8, 2.9, 2.0], [1.2, 29.4, 1.3]),
    rr(30.0, [4.8, 3.0, 2.0], [1.2, 31.4, 1.3]),
    rr(32.0, [5.4, 3.2, 2.5], [1.2, 33.7, 1.3]),
    rr(35.0, [5.4, 3.4, 2.5], [1.5, 37.0, 1.6]),
    rr(37.0, [5.5, 3.7, 2.5], [1.5, 39.0, 1.6]),
    rr(40.0, [5.8, 3.9, 2.5], [1.75, 42.5, 1.85]),
    rr(42.0, [5.9, 4.1, 2.5], [1.75, 44.5, 1.85]),
    rr(47.0, [6.4, 4.4, 2.5], [1.75, 49.5, 1.85]),
    rr(50.0, [6.5, 4.6, 2.5], [2.0, 53.0, 2.15]),
    rr(52.0, [6.7, 4.7, 2.5], [2.0, 55.0, 2.15]),
    rr(55.0, [6.8, 5.0, 2.5], [2.0, 58.0, 2.15]),
    rr(62.0, [7.3, 5.5, 2.5], [2.0, 65.0, 2.15]),
    rr(68.0, [7.8, 6.1, 3.0], [2.5, 71.0, 2.65]),
    rr(72.0, [7.8, 6.4, 3.0], [2.5, 75.0, 2.65]),
    rr(75.0, [7.8, 6.6, 3.0], [2.5, 78.0, 2.65]),
    rr(80.0, [8.5, 7.0, 3.0], [2.5, 83.5, 2.65]),
    rr(85.0, [8.6, 7.2, 3.5], [3.0, 88.5, 3.15]),
    rr(90.0, [8.6, 7.6, 3.5], [3.0, 93.5, 3.15]),
    rr(100.0, [9.2, 8.4, 3.5], [3.0, 103.5, 3.15]),
];

/// A retaining ring lying on z = 0 with its gap toward +X, as it sits in its
/// groove: round the groove's floor, and narrower toward the gap than opposite
/// it, so that it presses evenly.
pub fn retaining_ring(ring: &RetainingRing, bore: bool) -> Recipe {
    let step = 5f64.to_radians();
    // From the groove's floor out, for a shaft; for a bore, from it in.
    let floor = ring.groove * 0.5 * MM;
    let out = if bore { -1.0 } else { 1.0 };
    let (lug, rim) = (ring.lug * MM, ring.rim * MM);
    let far = floor + out * lug;
    // Half the gap, and how much of the way round a lug takes.
    let gap = ((0.09 * floor + 0.35 * MM) / floor.min(far)).min(0.5);
    let wide = (ring.hole * 2.0 * MM).max(lug * 0.9) / ((floor + far) * 0.5);
    let (from, to) = (gap, gap + wide);
    // The other edge is a circle too, off the middle: the rim's width from the
    // floor opposite the gap, half that at it.
    let edge = floor + out * rim * 0.75;
    let shift = DVec2::new(-out * rim * 0.25, 0.0);
    // How far round that circle the ray at an angle from the middle meets it.
    let meets = |angle: f64| {
        let ray = DVec2::from_angle(angle);
        let b = ray.dot(shift);
        let along = b + (b * b - shift.length_squared() + edge * edge).sqrt();
        let p = ray * along - shift;
        p.y.atan2(p.x).rem_euclid(TAU)
    };
    let o = DVec2::ZERO;
    // Over one lug, round the edge, over the other and back round the floor.
    let mut outline = arc(o, far, from, to, step);
    outline.extend(arc(shift, edge, meets(to), meets(TAU - to), step));
    outline.extend(arc(o, far, TAU - to, TAU - from, step));
    outline.extend(arc(o, floor, TAU - from, from, step));
    if bore {
        outline.reverse();
    }
    let hole = |side: f64| -> Vec<DVec2> {
        let reach = far - out * ring.hole * 0.95 * MM;
        let at = DVec2::from_angle(side * (from + to) * 0.5) * reach;
        let circle = round(ring.hole * 0.5 * MM, 24);
        circle.into_iter().map(|p| p + at).collect()
    };
    let of = Section {
        outline,
        holes: vec![hole(1.0), hole(-1.0)],
    };
    Recipe::of(vec![Step::Prism {
        of,
        from: 0.0,
        to: ring.thick * MM,
    }])
}

// --- O-rings ------------------------------------------------------------------------

/// An O-ring lying on z = 0, by what it is ordered by: its inside diameter and
/// how thick it is, in metres.
pub fn o_ring(inside: f64, thick: f64) -> Recipe {
    let r = thick * 0.5;
    let at = DVec2::new(inside * 0.5 + r, r);
    let section = round(r, 24).into_iter().map(|p| p + at).collect();
    Recipe::of(vec![Step::Ring(section)])
}

// --- screws -------------------------------------------------------------------------

/// The screws [`crate::mech::fastener`] has not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screw {
    /// ISO 10642: a head that goes into a countersink, with a hex socket.
    Countersunk,
    /// ISO 7380-1: a low domed head with a hex socket.
    Button,
    /// ISO 4026: a set screw, its point flat.
    SetFlat,
    /// ISO 4027: pointed.
    SetCone,
    /// ISO 4028: with a dog that goes into a hole.
    SetDog,
    /// ISO 4029: hollow, its rim digging in.
    SetCup,
}

/// A head with a hex socket: its size, across, how high, the socket across its
/// flats and how deep.
struct Head(&'static str, f64, f64, f64, f64);

/// ISO 10642. Across is to the sharp edge its cone would have.
const COUNTERSUNK: [Head; 11] = [
    Head("M2", 4.7, 1.35, 1.3, 0.75),
    Head("M2.5", 5.88, 1.69, 1.5, 1.0),
    Head("M3", 6.72, 1.86, 2.0, 1.1),
    Head("M4", 8.96, 2.48, 2.5, 1.5),
    Head("M5", 11.2, 3.1, 3.0, 1.9),
    Head("M6", 13.44, 3.72, 4.0, 2.2),
    Head("M8", 17.92, 4.96, 5.0, 3.0),
    Head("M10", 22.4, 6.2, 6.0, 3.6),
    Head("M12", 26.88, 7.44, 8.0, 4.3),
    Head("M16", 33.6, 8.8, 10.0, 4.8),
    Head("M20", 40.32, 10.16, 12.0, 5.6),
];

/// ISO 7380-1.
const BUTTON: [Head; 8] = [
    Head("M3", 5.7, 1.65, 2.0, 1.04),
    Head("M4", 7.6, 2.2, 2.5, 1.3),
    Head("M5", 9.5, 2.75, 3.0, 1.56),
    Head("M6", 10.5, 3.3, 4.0, 2.08),
    Head("M8", 14.0, 4.4, 5.0, 2.6),
    Head("M10", 17.5, 5.5, 6.0, 3.12),
    Head("M12", 21.0, 6.6, 8.0, 4.16),
    Head("M16", 28.0, 8.8, 10.0, 5.2),
];

/// A set screw: its socket across the flats, and how deep that is in a short
/// one and in a long one.
struct SetSize {
    name: &'static str,
    socket: f64,
    deep: [f64; 2],
    /// Across its flat point, which is its dog too; across its cup; and across
    /// the tip of its cone.
    flat: f64,
    cup: f64,
    cone: f64,
    /// How far its dog stands out.
    dog: f64,
}

const fn set(
    name: &'static str,
    socket: f64,
    deep: [f64; 2],
    [flat, cup, cone, dog]: [f64; 4],
) -> SetSize {
    SetSize {
        name,
        socket,
        deep,
        flat,
        cup,
        cone,
        dog,
    }
}

/// ISO 4026 to ISO 4029.
const SET_SCREWS: [SetSize; 12] = [
    set("M2", 0.9, [0.8, 1.7], [1.0, 1.0, 0.5, 1.0]),
    set("M2.5", 1.3, [1.2, 2.0], [1.5, 1.2, 0.65, 1.25]),
    set("M3", 1.5, [1.2, 2.0], [2.0, 1.4, 0.75, 1.5]),
    set("M4", 2.0, [1.5, 2.5], [2.5, 2.0, 1.0, 2.0]),
    set("M5", 2.5, [2.0, 3.0], [3.5, 2.5, 1.25, 2.5]),
    set("M6", 3.0, [2.0, 3.5], [4.0, 3.0, 1.5, 3.0]),
    set("M8", 4.0, [3.0, 5.0], [5.5, 5.0, 2.0, 4.0]),
    set("M10", 5.0, [4.0, 6.0], [7.0, 6.0, 2.5, 5.0]),
    set("M12", 6.0, [4.8, 8.0], [8.5, 8.0, 3.0, 6.0]),
    set("M16", 8.0, [6.4, 10.0], [12.0, 10.0, 4.0, 8.0]),
    set("M20", 10.0, [8.0, 12.0], [15.0, 14.0, 5.0, 10.0]),
    set("M24", 12.0, [10.0, 15.0], [18.0, 16.0, 6.0, 12.0]),
];

impl Screw {
    /// The standard it is made to.
    pub fn standard(self) -> &'static str {
        match self {
            Screw::Countersunk => "ISO 10642",
            Screw::Button => "ISO 7380-1",
            Screw::SetFlat => "ISO 4026",
            Screw::SetCone => "ISO 4027",
            Screw::SetDog => "ISO 4028",
            Screw::SetCup => "ISO 4029",
        }
    }
}

/// A screw as it is made: turned, its hex socket sunk, its thread cut.
pub struct ScrewParts {
    /// All of it turned at once, the shank plain; as [`Step::Turned`] has it.
    whole: Vec<DVec2>,
    /// The head or the point alone.
    end: Vec<DVec2>,
    /// The heights between which the thread is.
    shank: [f64; 2],
    /// The socket across its flats, and the heights it is between.
    socket: f64,
    sunk: [f64; 2],
    d: f64,
    pitch: f64,
}

impl ScrewParts {
    fn socket(&self) -> Step {
        Step::Prism {
            of: Section::whole(hexagon(self.socket)),
            from: self.sunk[0],
            to: self.sunk[1],
        }
    }

    /// The screw with a plain shank.
    pub fn plain(&self) -> Recipe {
        Recipe::of(vec![Step::Turned(self.whole.clone())]).without(self.socket())
    }

    pub fn mesh(&self, thread: bool) -> MeshData {
        if !thread {
            return self.plain().mesh(48);
        }
        let reached = |low: f64, high: f64| self.sunk[0] < high && self.sunk[1] > low;
        let [low, high] = self.shank;
        let mut shank = metric_thread(self.d, self.pitch, high - low);
        for p in shank.positions_mut() {
            p.z += low as f32;
        }
        if reached(low, high) {
            use crate::modifiers::{boolean::boolean, BooleanOp};
            let socket = Recipe::of(vec![self.socket()]).mesh(48);
            shank = boolean(&shank, &socket, BooleanOp::Difference);
        }
        let mut end = Recipe::of(vec![Step::Turned(self.end.clone())]);
        let heights = self.end.iter().map(|p| p.y);
        let bottom = heights.clone().fold(f64::MAX, f64::min);
        if reached(bottom, heights.fold(f64::MIN, f64::max)) {
            end = end.without(self.socket());
        }
        together(&[end.mesh(48), shank])
    }
}

/// A screw of `size` (an index into [`METRIC`]) and `length` metres, as it
/// sits in a surface at z = 0: a button head on it, a countersunk one flush
/// with it and a set screw all in it. `Err` says what there is not.
pub fn screw(kind: Screw, size: usize, length: f64) -> Result<ScrewParts, String> {
    let size = &METRIC[size.min(METRIC.len() - 1)];
    let what = format!("{} {}", kind.standard(), size.name);
    let none = || format!("there is no {what}");
    let long = |least: f64| match length < least {
        true => Err(format!(
            "an {what} is at least {} mm long",
            (least / MM).ceil()
        )),
        false => Ok(()),
    };
    let (d, r) = (size.d * MM, size.d * 0.5 * MM);
    let v = DVec2::new;
    // Out past the face it opens in, for the cut and that not to be one.
    let over = 0.2 * d;
    let (whole, end, shank, socket, sunk);
    match kind {
        Screw::Countersunk => {
            let sizes = COUNTERSUNK.iter().find(|h| h.0 == size.name);
            let Head(_, across, high, flats, deep) = sizes.ok_or_else(none)?;
            long(high * MM + 0.5 * d)?;
            // Its cone's edge is never sharp: it ends in a short rim.
            let sharp = across * 0.5 * MM;
            let rim = r + (sharp - r) * 0.72;
            let neck = r - sharp;
            end = vec![
                v(0.0, neck),
                v(r, neck),
                v(rim, rim - sharp),
                v(rim, 0.0),
                v(0.0, 0.0),
            ];
            whole = [&[v(0.0, -length), v(r, -length)], &end[1..]].concat();
            shank = [-length, neck];
            socket = flats * MM;
            sunk = [-deep * MM, over];
        }
        Screw::Button => {
            let sizes = BUTTON.iter().find(|h| h.0 == size.name);
            let Head(_, across, high, flats, deep) = sizes.ok_or_else(none)?;
            long(0.5 * d)?;
            // A dome from a low rim up to a flat round its socket.
            let (big, high) = (across * 0.5 * MM, high * MM);
            let (low, flat) = (high * 0.12, flats * MM * 0.61);
            let middle =
                (flat.powi(2) + high.powi(2) - big.powi(2) - low.powi(2)) / (2.0 * (high - low));
            let ball = flat.hypot(high - middle);
            let at = |r: f64, z: f64| (z - middle).atan2(r);
            let (rim, top) = (at(big, low), at(flat, high));
            let dome = arc(v(0.0, middle), ball, rim, top, 4f64.to_radians());
            let mut head = vec![v(0.0, 0.0), v(big, 0.0)];
            head.extend(dome);
            head.push(v(0.0, high));
            whole = [&[v(0.0, -length), v(r, -length), v(r, 0.0)], &head[1..]].concat();
            end = head;
            shank = [-length, 0.0];
            socket = flats * MM;
            sunk = [high - deep * MM, high + over];
        }
        Screw::SetFlat | Screw::SetCone | Screw::SetDog | Screw::SetCup => {
            let of = SET_SCREWS.iter().find(|h| h.name == size.name);
            let of = of.ok_or_else(none)?;
            // Its point, from the tip up to where the shank starts: 45° from
            // the one to the other.
            let tip = 0.5
                * MM
                * match kind {
                    Screw::SetCone => of.cone,
                    Screw::SetCup => of.cup,
                    _ => of.flat,
                };
            let mut point = vec![v(0.0, 0.0), v(tip, 0.0)];
            if kind == Screw::SetCup {
                point[0].y = tip * 30f64.to_radians().tan();
            }
            if kind == Screw::SetDog {
                point.push(v(tip, of.dog * MM));
            }
            let tall = point[point.len() - 1].y + r - tip;
            let least = of.deep[0] * MM * 0.8;
            long(tall + least)?;
            point.iter_mut().for_each(|p| p.y -= length);
            let neck = tall - length;
            whole = [&point[..], &[v(r, neck), v(r, 0.0), v(0.0, 0.0)]].concat();
            // Below a thread it goes no further out than the thread's root:
            // its rim would stand out between the flanks.
            let root = r - 0.6134 * size.pitch * MM;
            let far = root.max(tip);
            let at = point[point.len() - 1].y + far - tip;
            point.push(v(far, at));
            if neck - at > 1e-7 {
                point.push(v(far, neck));
            }
            point.push(v(0.0, neck));
            end = point;
            shank = [neck, 0.0];
            socket = of.socket * MM;
            sunk = [-(of.deep[1] * MM).min(length * 0.5).max(least), over];
        }
    }
    Ok(ScrewParts {
        whole,
        end,
        shank,
        socket,
        sunk,
        d,
        pitch: size.pitch * MM,
    })
}

// --- aluminium profiles ---------------------------------------------------------------

/// An aluminium profile for framing machines, in mm: how wide its square is and
/// how many of them it has, its slot's opening, how thick the lips beside that
/// are, how wide the room behind them is, how deep that goes and how wide it is
/// at its floor, the bore down the middle, and how round its corners are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSize {
    pub name: &'static str,
    pub wide: f64,
    pub squares: u32,
    pub slot: f64,
    lip: f64,
    room: f64,
    deep: f64,
    floor: f64,
    bore: f64,
    corner: f64,
}

const fn frame(
    name: &'static str,
    (wide, squares): (f64, u32),
    [slot, lip, room, deep, floor]: [f64; 5],
    [bore, corner]: [f64; 2],
) -> FrameSize {
    FrameSize {
        name,
        wide,
        squares,
        slot,
        lip,
        room,
        deep,
        floor,
        bore,
        corner,
    }
}

const SLOT_6: [f64; 5] = [6.2, 1.8, 11.5, 6.3, 5.8];
const SLOT_8: [f64; 5] = [8.2, 2.0, 16.5, 9.0, 8.6];
const SLOT_8_DEEP: [f64; 5] = [8.2, 4.5, 20.0, 12.25, 11.0];
const SLOT_10: [f64; 5] = [10.2, 4.5, 20.2, 14.0, 11.0];

/// The usual ones. No standard says what they are inside: the slot, which nuts
/// and brackets go into, is as the makers have it, and the rest is near.
pub const FRAMES: [FrameSize; 8] = [
    frame("20x20 slot 6", (20.0, 1), SLOT_6, [4.2, 1.5]),
    frame("20x40 slot 6", (20.0, 2), SLOT_6, [4.2, 1.5]),
    frame("30x30 slot 8", (30.0, 1), SLOT_8, [6.8, 2.0]),
    frame("30x60 slot 8", (30.0, 2), SLOT_8, [6.8, 2.0]),
    frame("40x40 slot 8", (40.0, 1), SLOT_8_DEEP, [6.8, 4.0]),
    frame("40x80 slot 8", (40.0, 2), SLOT_8_DEEP, [6.8, 4.0]),
    frame("45x45 slot 10", (45.0, 1), SLOT_10, [10.0, 3.0]),
    frame("45x90 slot 10", (45.0, 2), SLOT_10, [10.0, 3.0]),
];

/// A profile `length` metres long, standing on z = 0; one of two squares has
/// them one above the other along Y.
pub fn frame_profile(size: &FrameSize, length: f64) -> Recipe {
    let half = size.wide * 0.5;
    let tall = half * f64::from(size.squares);
    // Where the middles of the squares are, up the profile.
    let middles: Vec<f64> = (0..size.squares)
        .map(|i| (f64::from(i) * 2.0 + 1.0) * half - tall)
        .collect();
    // A slot as it is met going anticlockwise: how far along the side from its
    // middle, and how far in.
    let straight = size.lip + (size.deep - size.lip) * 0.3;
    let (o, c, f) = (size.slot * 0.5, size.room * 0.5, size.floor * 0.5);
    let slot = [
        (-o, 0.0),
        (-o, size.lip),
        (-c, size.lip),
        (-c, straight),
        (-f, size.deep),
        (f, size.deep),
        (c, straight),
        (c, size.lip),
        (o, size.lip),
        (o, 0.0),
    ];
    let v = DVec2::new;
    let round_off = size.corner;
    let (x, y) = (half - round_off, tall - round_off);
    // Each side: the way along it, the way out of it, how far out it is, the
    // middles of its slots, and the corner after it.
    let up: Vec<DVec2> = middles.iter().map(|m| v(0.0, *m)).collect();
    let down: Vec<DVec2> = up.iter().rev().copied().collect();
    let one = vec![DVec2::ZERO];
    let sides = [
        (DVec2::Y, DVec2::X, half, up, v(x, y)),
        (-DVec2::X, DVec2::Y, tall, one.clone(), v(-x, y)),
        (-DVec2::Y, -DVec2::X, half, down, v(-x, -y)),
        (DVec2::X, -DVec2::Y, tall, one, v(x, -y)),
    ];
    let mut outline: Vec<DVec2> = Vec::new();
    for (i, (along, out, far, slots, corner)) in sides.into_iter().enumerate() {
        for middle in slots {
            let point = |(u, deep): &(f64, f64)| middle + along * *u + out * (far - deep);
            outline.extend(slot.iter().map(point));
        }
        let from = i as f64 * PI * 0.5;
        let step = 15f64.to_radians();
        outline.extend(arc(corner, round_off, from, from + PI * 0.5, step));
    }
    let mut holes: Vec<Vec<DVec2>> = Vec::new();
    for middle in &middles {
        let bore = round(size.bore * 0.5, 32);
        holes.push(bore.into_iter().map(|p| p + v(0.0, *middle)).collect());
    }
    // A chamber where two squares meet.
    for pair in middles.windows(2) {
        let y = (pair[0] + pair[1]) * 0.5;
        let wall = size.lip.min(2.5) * 0.8;
        let (w, h) = (half - size.lip, half - c - wall);
        holes.push(vec![v(-w, y - h), v(w, y - h), v(w, y + h), v(-w, y + h)]);
    }
    // And one in each corner that has the room for it.
    let (near, far) = (c + 2.0, half - 2.5);
    if far - near > 4.0 {
        for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
            let (x, y) = (
                sx * (near + far) * 0.5,
                sy * (tall - half + (near + far) * 0.5),
            );
            let h = (far - near) * 0.5;
            let corners = [(-h, -h), (h, -h), (h, h), (-h, h)];
            holes.push(corners.map(|(a, b)| v(x + a, y + b)).to_vec());
        }
    }
    let mut of = Section { outline, holes };
    let every = std::iter::once(&mut of.outline).chain(&mut of.holes);
    every.flatten().for_each(|p| *p *= MM);
    Recipe::of(vec![Step::Prism {
        of,
        from: 0.0,
        to: length,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::{is_closed, mass_properties};

    fn volume(m: &MeshData) -> f64 {
        assert!(m.validate().is_empty(), "{:?}", m.validate());
        assert!(is_closed(m), "not closed");
        mass_properties(m, |q| q).volume
    }

    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by * b.abs(), "{a:e} is not {b:e}");
    }

    #[test]
    fn a_pin_is_as_long_and_as_thick_as_it_says() {
        for (i, (d, _)) in PINS.iter().enumerate() {
            let m = pin(i, 0.03).mesh(64);
            let b = m.bounds();
            near(f64::from(b.size().z), 0.03, 1e-5);
            near(f64::from(b.size().x), d * MM, 1e-3);
            near(volume(&m), PI * (d * 0.5 * MM).powi(2) * 0.03, 0.04);
        }
    }

    #[test]
    fn a_retaining_ring_lies_in_its_groove() {
        for (rings, bore) in [(&SHAFT_RINGS[..], false), (&BORE_RINGS[..], true)] {
            for ring in rings {
                let m = retaining_ring(ring, bore).mesh(64);
                assert!(volume(&m) > 0.0);
                let floor = ring.groove * 0.5 * MM;
                let radii = m.positions().iter().map(|p| p.truncate().length());
                let radii: Vec<f64> = radii.map(f64::from).collect();
                let least = radii.iter().copied().fold(f64::MAX, f64::min);
                let most = radii.iter().copied().fold(0.0, f64::max);
                let lug = ring.lug * MM;
                let (inside, outside) = match bore {
                    false => (floor, floor + lug),
                    true => (floor - lug, floor),
                };
                near(least, inside, 1e-3);
                near(most, outside, 1e-3);
                assert!(ring.thick < ring.width, "{} in its groove", ring.of);
                // Opposite the gap it is as wide as its rim.
                let there = |p: &&kreate_math::Vec3| p.x < 0.0 && p.y.abs() < 1e-6;
                let across = m.positions().iter().filter(there);
                let across: Vec<f64> = across.map(|p| -f64::from(p.x)).collect();
                let least = across.iter().copied().fold(f64::MAX, f64::min);
                let most = across.iter().copied().fold(0.0, f64::max);
                near(most - least, ring.rim * MM, 0.02);
            }
        }
    }

    #[test]
    fn an_o_ring_is_a_torus() {
        let m = o_ring(0.02, 0.002).mesh(96);
        near(volume(&m), PI * 0.001f64.powi(2) * PI * 0.022, 0.02);
        assert!(f64::from(m.bounds().min.z).abs() < 1e-6);
    }

    #[test]
    fn every_screw_is_whole_with_a_thread_and_without() {
        use Screw::*;
        let mut made = 0;
        for kind in [Countersunk, Button, SetFlat, SetCone, SetDog, SetCup] {
            for (size, metric) in METRIC.iter().enumerate() {
                let d = metric.d * MM;
                let parts = match screw(kind, size, 3.0 * d) {
                    Ok(parts) => parts,
                    Err(why) => {
                        assert!(why.contains("there is no"), "{why}");
                        continue;
                    }
                };
                made += 1;
                let plain = parts.mesh(false);
                let v = volume(&plain);
                let shank = PI * (d * 0.5).powi(2) * d;
                assert!(v > shank * 1.8 && v < shank * 6.0, "{kind:?} {v:e}");
                let threaded = parts.mesh(true);
                let t = volume(&threaded);
                assert!(t < v && t > v * 0.7, "{kind:?} {size}: {t:e} of {v:e}");
                let (a, b) = (plain.bounds().size(), threaded.bounds().size());
                near(f64::from(b.z), f64::from(a.z), 1e-3);
                assert!(b.x < a.x * 1.001);
            }
        }
        assert_eq!(made, 11 + 8 + 4 * 12);
        let short = screw(SetDog, 6, 0.003).err().expect("too short");
        assert!(short.contains("at least"), "{short}");
    }

    #[test]
    fn a_profile_has_its_slots_open() {
        for size in &FRAMES {
            let m = frame_profile(size, 0.1).mesh(48);
            let v = volume(&m);
            let b = m.bounds().size().as_dvec3();
            let squares = f64::from(size.squares);
            near(b.x, size.wide * MM, 1e-4);
            near(b.y, size.wide * MM * squares, 1e-4);
            // Of the block it would be, what the makers' weights come to.
            let of = v / (b.x * b.y * 0.1);
            assert!(of > 0.3 && of < 0.5, "{}: {of}", size.name);
            // Nothing stands in the slot's mouth.
            let mouth = (size.wide - size.lip) * 0.5 * MM;
            let middle = (squares - 1.0) * size.wide * 0.5 * MM;
            let in_it = |p: &&kreate_math::Vec3| {
                let off = (f64::from(p.y).abs() - middle).abs();
                f64::from(p.x) > mouth && off < size.slot * 0.49 * MM
            };
            assert_eq!(m.positions().iter().filter(in_it).count(), 0);
        }
    }
}
