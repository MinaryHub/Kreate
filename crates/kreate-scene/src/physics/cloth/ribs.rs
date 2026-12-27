//! What makes a stiff cloth stiff: leather, felt, card.
//!
//! The bending table (see [`super`]) says how much each vertex wants to be
//! level with those beside it. In a step as short as these are that can move
//! a vertex by no more than what it weighs allows, and on a fine mesh of a
//! stiff cloth that is a small part of what it asks for: the finer it is the
//! floppier it would hang. The same stiffness measured over a longer stretch
//! asks for much less of each vertex, by the length to the fourth power. So a
//! stiff cloth has ribs: a vertex between two others some way off to either
//! side of it, that is kept as far off the line between them as it was at
//! rest. They are as long as they have to be for the stiffness there is, and
//! a cloth that is not stiff has none.

use rayon::prelude::*;

use kreate_math::DVec3;

use super::reach::{Sheet, Ways};
use super::{Weave, EARTH};

/// The shortest part of a step that they are made for, seconds, more or less.
pub const PART: f64 = 1.0 / 720.0;

/// How many edges long half of one is at the most.
const LONGEST: f64 = 16.0;

/// A vertex between two others.
#[derive(Clone, Copy, Debug)]
pub struct Rib {
    /// One, the one between, the other.
    pub ends: [u32; 3],
    /// How far along the line from the one to the other it is.
    pub along: f64,
    /// How far off that line it is at rest, the way the cloth faces there.
    pub bent: f64,
    /// Metres a newton.
    pub give: f64,
}

/// How far to either side of a vertex its ribs go, for a cloth that sticks
/// out as far as `overhang` says.
///
/// To unbend a rib of halves this long takes a pull of so much a metre: four
/// times the rigidity and the area a vertex stands for, over the length to
/// the fourth power. A part of a step can do no more than about the vertex's
/// mass over the part's length squared, and this is where the one is a small
/// part of the other.
fn reach(overhang: f64) -> f64 {
    (100.0 * EARTH * overhang.powi(3) * PART * PART).powf(0.25)
}

/// The ribs of a cloth with its vertices at `sheet`'s, each weighing `mass`,
/// that weighs `weight` newtons a square metre and sticks out by `overhang`.
/// `already` is how much of its stiffness it has without.
pub fn ribs(
    sheet: &Sheet,
    mass: &[f64],
    facing: &[DVec3],
    weight: f64,
    overhang: f64,
    already: f64,
) -> Vec<Rib> {
    let n = sheet.x.len();
    let near = |i: usize| sheet.near.row(i).iter().map(move |j| *j as usize);
    let edges = (0..n).flat_map(|i| near(i).map(move |j| sheet.x[i].distance(sheet.x[j])));
    let edge = edges.sum::<f64>() / sheet.near.items.len().max(1) as f64;
    let mut half = (reach(overhang) / edge.max(1e-12)).min(LONGEST);
    // Two that cross squarely, whichever way they lie, feel three quarters of
    // a bend on average.
    let rigidity = weight * overhang.powi(3) * (1.0 - already).max(0.0) * 4.0 / 3.0;
    // As long as they are to be, or as fit on it.
    while half > 1.5 {
        let steps = half.ceil().max(2.0);
        let found = of_length(sheet, facing, edge * steps, steps as usize);
        if found.len() * 2 >= n || steps <= 2.0 {
            return found
                .into_iter()
                .map(|(mut rib, sides)| {
                    // It is off the line by half the curvature times the two
                    // sides, and stands for what of the cloth is round it.
                    let area = mass[rib.ends[1] as usize] * EARTH / weight;
                    let per = 2.0 / sides;
                    rib.give = 1.0 / (rigidity * area * per * per).max(1e-300);
                    rib
                })
                .collect();
        }
        half *= 0.6;
    }
    Vec::new()
}

/// Two ribs across each vertex, crossing one another as squarely as there
/// are any, whose halves are about `half` long, and the two halves' lengths
/// multiplied.
fn of_length(sheet: &Sheet, facing: &[DVec3], half: f64, steps: usize) -> Vec<(Rib, f64)> {
    let n = sheet.x.len();
    let found: Vec<Vec<(Rib, f64)>> = (0..n.div_ceil(256))
        .into_par_iter()
        .map_init(
            || (Ways::new(n), Vec::<(u32, f64, DVec3)>::new()),
            |(ways, round), run| {
                let mut out = Vec::new();
                for (i, up) in facing.iter().enumerate().skip(run * 256).take(256) {
                    let from = sheet.x[i];
                    let mut left = steps * steps * 8;
                    round.clear();
                    ways.out(sheet, i as u32, |j, far| {
                        let way = (sheet.x[j as usize] - from).normalize_or_zero();
                        round.push((j, far, way));
                        left -= 1;
                        far < half * 1.1 && left > 0
                    });
                    // Nearest first, and itself before them.
                    let ring = round.partition_point(|r| r.1 < half * 0.75).max(1);
                    let (all, ring) = (&round[1..], &round[ring..]);
                    let Some(first) = ring.get((i * 7919) % ring.len().max(1)) else {
                        continue;
                    };
                    let square = |r: &&(u32, f64, DVec3)| r.2.dot(first.2).abs();
                    let second = ring.iter().min_by(|a, b| square(a).total_cmp(&square(b)));
                    for one in [Some(first), second].into_iter().flatten() {
                        // As far to the other side, or near its border as far
                        // as there is any.
                        let other = all.iter().rev().filter(|o| o.2.dot(one.2) < -0.97);
                        let Some(other) = other.max_by(|a, b| a.1.total_cmp(&b.1)) else {
                            continue;
                        };
                        let (a, b) = (sheet.x[one.0 as usize], sheet.x[other.0 as usize]);
                        let along = (from - a).dot(b - a) / (b - a).length_squared();
                        let rib = Rib {
                            ends: [one.0, i as u32, other.0],
                            along,
                            bent: (from - a.lerp(b, along)).dot(*up),
                            give: 0.0,
                        };
                        out.push((rib, one.1 * other.1));
                    }
                }
                out
            },
        )
        .collect();
    found.concat()
}

/// The way vertex `i` of a cloth faces with its vertices `at`.
pub fn facing(weave: &Weave, i: usize, at: impl Fn(u32) -> DVec3) -> DVec3 {
    let faces = weave.faces.row(i).iter().map(|f| {
        let [a, b, c] = weave.tris[*f as usize].map(&at);
        (b - a).cross(c - a)
    });
    faces.sum::<DVec3>().normalize_or_zero()
}
