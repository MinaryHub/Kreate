//! People: one figure whose age, sex, build, height and face are numbers.
//!
//! Every figure this makes has the same points and the same faces — what the
//! numbers move is where the points are. So a figure is changed after it is
//! made by moving its points, and whatever hangs on them (texture
//! coordinates, bone weights, expressions, a sculpted scar) stays on it.
//!
//! There are two models of one. [`Model::Drawn`]'s shapes are the MakeHuman
//! base mesh's, CC0, packed small by `tools/build_data.py`.
//! [`Model::Scanned`]'s are those of Google's GNM, Apache-2.0, a model of what
//! scans of grown people have in common and how they differ, packed by
//! `tools/build_scan.py`, which carries the first one's sliders over to it. The
//! two have the same sliders, expressions, materials and bones; `blob` reads
//! both. A figure of either is a mannequin in a suit: smoothed over where a
//! dressed figure does not show, and the suit is part of the mesh rather than
//! an option.
//!
//! A figure stands on the ground up Z, facing -Y, its left on +X, in metres.

mod blob;
mod eyes;
mod skin;

use std::sync::Arc;

use glam::{DVec3, Vec3};
use kreate_mesh::attribute::{names, AttrData, Domain};
use kreate_mesh::MeshData;

pub use skin::{eye_picture, lash_picture, skin_picture, Look, Picture};

/// What the figure is made of, in the order its faces' material indices say.
pub const SLOTS: [&str; 6] = ["Skin", "Suit", "Eyes", "Mouth", "Teeth", "Lashes"];

/// Which shapes a figure is made of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Model {
    /// Drawn by hand, from a baby to the old.
    #[default]
    Drawn,
    /// Measured from people, all of them grown: finer in the face and the
    /// hands, and no two alike where they are asked to differ.
    Scanned,
}

/// The whole of the body, in a few numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub model: Model,
    /// Which person of all those the scans say there could be; zero is the
    /// middle of them. [`Model::Scanned`] only.
    pub individual: u32,
    /// How far that person is from the middle: 1 is as far as people are.
    pub difference: f64,
    /// 0 is a woman's build and 1 a man's.
    pub gender: f64,
    /// Years, 1 to 90.
    pub age: f64,
    /// Metres from the ground to the crown; zero is as tall as people of its
    /// age are, see [`natural_height`].
    pub height: f64,
    /// Thin at 0, heavy at 1.
    pub weight: f64,
    pub muscle: f64,
    /// 0 is uncommon proportions, 1 a drawing's ideal.
    pub proportions: f64,
    /// How much of each ancestry's shapes: parts of a whole, whatever they
    /// add up to.
    pub african: f64,
    pub asian: f64,
    pub european: f64,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            model: Model::Drawn,
            individual: 0,
            difference: 1.0,
            gender: 0.5,
            age: 25.0,
            height: 0.0,
            weight: 0.5,
            muscle: 0.5,
            proportions: 0.5,
            african: 1.0,
            asian: 1.0,
            european: 1.0,
        }
    }
}

/// A slider: its name, and whether it goes below zero.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Slider {
    pub name: String,
    pub signed: bool,
}

/// The sliders there are for the parts of a figure.
pub fn sliders() -> &'static [Slider] {
    &blob::get(Model::Drawn).sliders
}

/// The faces a figure can pull, by their ARKit names (`jawOpen`,
/// `mouthSmileLeft`, ...), which face capture speaks.
pub fn expressions() -> &'static [String] {
    &blob::get(Model::Drawn).expressions
}

/// A bone of a figure's skeleton, where the figure has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    pub name: &'static str,
    pub parent: Option<&'static str>,
    pub head: DVec3,
    pub tail: DVec3,
}

/// A figure: its points and its skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    pub model: Model,
    pub points: Vec<Vec3>,
    pub bones: Vec<Joint>,
}

/// How many points every figure of a model has, its eyes with it.
pub fn point_count(model: Model) -> usize {
    blob::get(model).points + 2 * eyes::POINTS
}

/// How much of a person's scalp each point of its mesh is, 0 to 1: where
/// hair grows on it.
pub fn scalp(model: Model) -> Vec<f32> {
    let b = blob::get(model);
    let n = b.mask_size;
    let mask = b.mask_names.iter().position(|m| m == "scalp");
    let mask = &b.masks[mask.expect("the figure's data has its scalp") * n * n..][..n * n];
    let mut out = vec![0.0f32; point_count(model)];
    // The skin's faces alone: the others' pictures are others.
    let skin = (0..b.faces).filter(|f| b.part[*f] == 0);
    for c in skin.flat_map(|f| f * 4..f * 4 + 4) {
        let uv = b.corner_uvs[c];
        let pixel = |t: f32| ((t * n as f32) as usize).min(n - 1);
        let here = mask[pixel(1.0 - uv.y) * n + pixel(uv.x)] as f32 / 31.0;
        let point = &mut out[b.quads[c] as usize];
        *point = point.max(here);
    }
    out
}

/// A number kept to `lo..=hi`, and `lo` where it is not a number.
fn held(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() {
        lo
    } else {
        x.clamp(lo, hi)
    }
}

/// How much of each of `N` stops there is at `x`, the first being at 0 and
/// each next one further.
fn stops<const N: usize>(x: f64) -> [f64; N] {
    let mut out = [0.0; N];
    let i = (x.floor() as usize).min(N - 2);
    out[i + 1] = x - i as f64;
    out[i] = 1.0 - out[i + 1];
    out
}

/// A figure's age as its model has it: nobody who was scanned was a child.
fn years(body: &Body) -> f64 {
    let youngest = match body.model {
        Model::Drawn => 1.0,
        Model::Scanned => 18.0,
    };
    held(body.age, youngest, 90.0)
}

/// Years to the four ages the shapes are of: 1, 10, 25 and 90.
fn age_stops(years: f64) -> [f64; 4] {
    stops(match years {
        y if y < 10.0 => (y - 1.0) / 9.0,
        y if y < 25.0 => 1.0 + (y - 10.0) / 15.0,
        y => 2.0 + (y - 25.0) / 65.0,
    })
}

/// How tall people of an age are, a woman and a man, in metres: about the
/// middle of the World Health Organization's growth charts, and a little less
/// again when old. The shapes' own children are small for their years.
const TALL: [(f64, [f64; 2]); 10] = [
    (1.0, [0.74, 0.76]),
    (2.0, [0.86, 0.87]),
    (4.0, [1.03, 1.03]),
    (6.0, [1.15, 1.16]),
    (9.0, [1.33, 1.33]),
    (12.0, [1.51, 1.49]),
    (15.0, [1.62, 1.69]),
    (18.0, [1.63, 1.76]),
    (45.0, [1.63, 1.76]),
    (90.0, [1.56, 1.68]),
];

/// How tall a figure is that is not told.
pub fn natural_height(body: &Body) -> f64 {
    let years = years(body);
    let male = held(body.gender, 0.0, 1.0);
    let at = |i: usize| TALL[i].1[0] + (TALL[i].1[1] - TALL[i].1[0]) * male;
    let next = TALL.iter().position(|t| t.0 >= years);
    let next = next.unwrap_or(TALL.len() - 1).max(1);
    let (from, to) = (TALL[next - 1].0, TALL[next].0);
    at(next - 1) + (at(next) - at(next - 1)) * (years - from) / (to - from)
}

/// How much of each whole-body shape `body` is, with the height slider at
/// `tall` (0 to 1) rather than at its metres.
fn macro_weights(body: &Body, tall: f64) -> Vec<f64> {
    let unit = |x: f64| held(x, 0.0, 1.0);
    let male = unit(body.gender);
    let sex = [1.0 - male, male];
    let age = age_stops(years(body));
    let muscle: [f64; 3] = stops(unit(body.muscle) * 2.0);
    let weight: [f64; 3] = stops(unit(body.weight) * 2.0);
    let from = [body.african, body.asian, body.european].map(|x| held(x, 0.0, 1e6));
    let whole: f64 = from.iter().sum();
    let race = from.map(|x| if whole > 0.0 { x / whole } else { 1.0 / 3.0 });
    let tall: [f64; 3] = stops(unit(tall) * 2.0);
    let ideal: [f64; 3] = stops(unit(body.proportions) * 2.0);
    let of = [1.0, tall[0], tall[2], ideal[0], ideal[2]];
    blob::get(body.model)
        .keys
        .iter()
        .map(|k| match k[..] {
            [0, r, s, a] => race[r] * sex[s] * age[a],
            [kind, s, a, m, w] => of[kind - 1] * sex[s] * age[a] * muscle[m] * weight[w],
            _ => 0.0,
        })
        .collect()
}

/// Numbers spread as people's differences are, most near nothing and few far
/// from it: `individual`'s own, the same ones every time.
fn spread(individual: u32) -> impl Iterator<Item = f64> {
    // Far from the one before's: each step below adds the same again, and one
    // that began a step on would be the same numbers, one place along.
    let mut state = (individual as u64).wrapping_mul(0xD134_2543_DE82_EF95);
    let mut next = move || {
        // SplitMix64.
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    // The sum of twelve even numbers is as good as spread so, never goes past
    // six, and is the same on every machine.
    std::iter::repeat_with(move || {
        let sum: f64 = (0..12).map(|_| next()).sum();
        (sum - 6.0).clamp(-2.2, 2.2)
    })
}

/// Adds shapes, one after another in `shapes`, each by its amount: all the X
/// of its points, then the Y, then the Z.
fn add_shapes(points: &mut [Vec3], shapes: &[i16], amounts: impl Iterator<Item = f32>) {
    let n = points.len();
    for (shape, amount) in shapes.chunks_exact(n * 3).zip(amounts) {
        let (x, yz) = shape.split_at(n);
        let (y, z) = yz.split_at(n);
        for (((m, x), y), z) in points.iter_mut().zip(x).zip(y).zip(z) {
            *m += Vec3::new(*x as f32, *y as f32, *z as f32) * amount;
        }
    }
}

/// Every point of the data for `body`: the mesh's, then those that say where
/// its joints and its eyes are.
fn body_points(body: &Body, tall: f64) -> Vec<Vec3> {
    let b = blob::get(body.model);
    let weights = macro_weights(body, tall);
    let mut moved = vec![Vec3::ZERO; b.half.len()];
    let amounts = (0..b.components).map(|c| {
        let amount: f64 = weights
            .iter()
            .enumerate()
            .filter(|(_, w)| **w != 0.0)
            .map(|(k, w)| w * b.mix[k * b.components + c] as f64)
            .sum();
        (amount * b.step) as f32
    });
    add_shapes(&mut moved, &b.shapes, amounts);
    let far = held(body.difference, 0.0, 2.0);
    let differs = body.individual != 0 && far > 0.0;
    let mut own = spread(body.individual).map(|x| x * far);
    if differs {
        let amounts = own.by_ref().map(|x| (x * b.step) as f32);
        // Each shape takes one, so that the face's start where they end.
        let count = b.builds.len() / (b.half.len() * 3);
        add_shapes(&mut moved, &b.builds, amounts.take(count));
    }
    let mut points = b.base.clone();
    for (m, &i) in moved.iter().zip(&b.half) {
        let j = b.mirror[i as usize];
        points[i as usize] += *m;
        if j != i {
            points[j as usize] += *m * Vec3::new(-1.0, 1.0, 1.0);
        }
    }
    if differs && !b.face_points.is_empty() {
        let mut face = vec![Vec3::ZERO; b.face_points.len()];
        let amounts = own.map(|x| (x * b.detail_step) as f32);
        add_shapes(&mut face, &b.faces_differ, amounts);
        for (m, &i) in face.iter().zip(&b.face_points) {
            points[i as usize] += *m;
        }
    }
    points
}

/// The ground and the crown, of the mesh's own points.
fn ground_and_crown(points: &[Vec3], b: &blob::Blob) -> (f32, f32) {
    points[..b.points]
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p.z), hi.max(p.z))
        })
}

/// A figure of `body`, with each of `amounts` a slider's name and how far it
/// is moved: -1 to 1, or 0 to 1 for one that is not [`Slider::signed`].
pub fn figure(body: &Body, amounts: &[(&str, f64)]) -> Figure {
    let b = blob::get(body.model);
    let detailed = |tall: f64| {
        let mut points = body_points(body, tall);
        for (name, amount) in amounts {
            let Some(i) = b.sliders.iter().position(|s| s.name == *name) else {
                continue;
            };
            // Half as far again as the shapes were drawn, for a caricature;
            // past that they fold.
            let least = if b.sliders[i].signed { -1.5 } else { 0.0 };
            let amount = held(*amount, least, 1.5) as f32;
            if amount != 0.0 && amount.is_finite() {
                b.details[i * 2 + usize::from(amount > 0.0)].add(&mut points, amount.abs());
            }
        }
        points
    };
    let mut points = detailed(0.5);
    let tall = |p: &[Vec3]| {
        let (lo, hi) = ground_and_crown(p, b);
        (hi - lo) as f64
    };
    // As tall as such people are, and longer legs make it taller.
    let mut size = (natural_height(body) / tall(&body_points(body, 0.5))) as f32;
    if body.height > 0.0 && body.height.is_finite() {
        // As tall as the figure can be by its own proportions, and past that
        // it is only scaled.
        let want = body.height.clamp(0.2, 5.0);
        let natural = tall(&points);
        let end = if want < natural { 0.0 } else { 1.0 };
        let reach = tall(&detailed(end)) - natural;
        let share = if reach.abs() > 1e-6 {
            ((want - natural) / reach).clamp(0.0, 1.0)
        } else {
            0.0
        };
        points = detailed(0.5 + (end - 0.5) * share);
        size = (want / tall(&points)) as f32;
    }
    let (ground, _) = ground_and_crown(&points, b);
    let middle = points[b.points + b.bones[0].head].y;
    for p in &mut points {
        *p = (*p - Vec3::new(0.0, middle, ground)) * size;
    }
    let extra = points.split_off(b.points);
    let bones = b
        .bones
        .iter()
        .map(|bone| Joint {
            name: &bone.name,
            parent: bone.parent.as_deref(),
            head: extra[bone.head].as_dvec3(),
            tail: extra[bone.tail].as_dvec3(),
        })
        .collect();
    for eye in &b.eyes {
        eyes::points(extra[eye.front], extra[eye.back], &mut points);
    }
    Figure {
        model: body.model,
        points,
        bones,
    }
}

/// The mesh of `figure`: smooth, with its texture coordinates, its material
/// indices ([`SLOTS`]) and, in the layer `weight_layer` names for a bone, how
/// much each point follows it.
pub fn mesh(figure: &Figure, weight_layer: impl Fn(&str) -> String) -> MeshData {
    let b = blob::get(figure.model);
    let mut offsets: Vec<u32> = (0..=b.faces as u32).map(|i| i * 4).collect();
    let mut corners: Vec<u32> = b.quads.iter().map(|v| *v as u32).collect();
    let mut uvs = b.corner_uvs.clone();
    let mut slots: Vec<i32> = b
        .part
        .iter()
        .map(|p| [0, 1, 3, 4, 5][*p as usize])
        .collect();
    for eye in 0..2 {
        let first = (b.points + eye * eyes::POINTS) as u32;
        eyes::faces(first, &mut offsets, &mut corners, &mut uvs);
    }
    slots.resize(offsets.len() - 1, 2);
    let mut mesh = MeshData::from_flat_faces(figure.points.clone(), offsets, corners);
    let faces = mesh.num_faces() as usize;
    let layers = mesh.attributes_mut();
    layers.insert(
        names::MATERIAL_INDEX,
        Domain::Face,
        AttrData::I32(Arc::new(slots)),
    );
    for name in [names::SHADE_SMOOTH, names::SHADE_SOFT] {
        let all = AttrData::Bool(Arc::new(vec![true; faces]));
        layers.insert(name, Domain::Face, all);
    }
    layers.insert(names::UV, Domain::Corner, AttrData::F32x2(Arc::new(uvs)));
    for (i, bone) in b.bones.iter().enumerate() {
        let mut weights = vec![0.0f32; figure.points.len()];
        for (v, w) in weights[..b.points].iter_mut().enumerate() {
            *w = (0..4)
                .map(|k| k * b.points + v)
                .filter(|at| b.bone[*at] as usize == i)
                .map(|at| b.weight[at] as f32 / 255.0)
                .sum();
        }
        if bone.name == "Head" {
            weights[b.points..].fill(1.0);
        }
        layers.insert(
            &weight_layer(&bone.name),
            Domain::Point,
            AttrData::F32(Arc::new(weights)),
        );
    }
    mesh
}

/// How far each point of `figure` goes for each expression, in the order of
/// [`expressions`]. As large as the figure's face is: a child's smile is not
/// as wide as a man's.
pub fn expression_moves(figure: &Figure) -> Vec<Vec<Vec3>> {
    use rayon::prelude::*;
    let b = blob::get(figure.model);
    let first = |eye: usize| b.points + eye * eyes::POINTS;
    let centres = [0, 1].map(|eye| eyes::centre(&figure.points[first(eye)..]));
    // How far apart the eyes are, as against the base's own.
    let extra = &b.base[b.points..];
    let middle = |e: &blob::Eye| (extra[e.front] + extra[e.back]) * 0.5;
    let apart = (middle(&b.eyes[0]) - middle(&b.eyes[1])).length();
    let scale = ((centres[0] - centres[1]).length() / apart).clamp(0.2, 5.0);
    b.expressions
        .par_iter()
        .enumerate()
        .map(|(i, name)| {
            let mut moves = vec![Vec3::ZERO; figure.points.len()];
            b.details[b.sliders.len() * 2 + i].add(&mut moves, scale);
            for (eye, centre) in centres.iter().enumerate() {
                let Some(turn) = eyes::look(name, eye == 0) else {
                    continue;
                };
                let theirs = first(eye)..first(eye) + eyes::POINTS;
                for (to, point) in moves[theirs.clone()].iter_mut().zip(&figure.points[theirs]) {
                    let arm = *point - *centre;
                    *to = turn * arm - arm;
                }
            }
            moves
        })
        .collect()
}

#[cfg(test)]
mod tests;
