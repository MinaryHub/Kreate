//! Reads `human.bin` and `scan.bin`: each a header of JSON and the arrays it
//! names, deflated. `tools/build_data.py` and `tools/build_scan.py` say what is
//! in them and write them.

use std::io::Read;
use std::sync::OnceLock;

use glam::{Vec2, Vec3};
use serde::Deserialize;

use crate::{Model, Slider};

#[derive(Deserialize)]
struct Array {
    name: String,
    kind: String,
    count: usize,
}

#[derive(Deserialize)]
struct Masks {
    size: usize,
    names: Vec<String>,
}

#[derive(Deserialize)]
struct Header {
    points: usize,
    faces: usize,
    components: usize,
    step: f64,
    detail_step: f64,
    keys: Vec<Vec<usize>>,
    sliders: Vec<Slider>,
    expressions: Vec<String>,
    bones: Vec<Bone>,
    eyes: Vec<Eye>,
    masks: Masks,
    arrays: Vec<Array>,
    /// The face stands upright in the skin's picture rather than on its side.
    #[serde(default)]
    upright: bool,
}

/// A bone, its ends places among the points after the mesh's.
#[derive(Deserialize)]
pub struct Bone {
    pub name: String,
    pub parent: Option<String>,
    pub head: usize,
    pub tail: usize,
}

/// An eye: the middles of a ring at its front and of one at its back, places
/// among the points after the mesh's.
#[derive(Deserialize)]
pub struct Eye {
    pub front: usize,
    pub back: usize,
}

/// A move of some of the points.
pub struct Move {
    /// Where each run of points starts, and how many it has.
    runs: Vec<(u32, u32)>,
    moves: Vec<Vec3>,
}

impl Move {
    pub fn add(&self, points: &mut [Vec3], amount: f32) {
        let mut moves = self.moves.iter();
        for &(start, len) in &self.runs {
            let run = &mut points[start as usize..(start + len) as usize];
            for (p, m) in run.iter_mut().zip(moves.by_ref().take(len as usize)) {
                *p += *m * amount;
            }
        }
    }
}

pub struct Blob {
    /// The mesh's points, less the eyes'. `base` has more after them.
    pub points: usize,
    pub faces: usize,
    pub components: usize,
    pub step: f64,
    /// Which whole-body shape each row of `mix` is: its kind, then which sex,
    /// age, muscle and weight it is of (or which ancestry, sex and age).
    pub keys: Vec<Vec<usize>>,
    pub sliders: Vec<Slider>,
    pub expressions: Vec<String>,
    pub bones: Vec<Bone>,
    pub eyes: Vec<Eye>,
    pub base: Vec<Vec3>,
    /// The point across the middle from each.
    pub mirror: Vec<u16>,
    /// The points `shapes` are of; the others mirror them.
    pub half: Vec<u16>,
    /// Shape by component: what of each component a whole-body shape is.
    pub mix: Vec<f32>,
    /// Component by axis by half point.
    pub shapes: Vec<i16>,
    /// Each slider's way down and its way up, then the expressions.
    pub details: Vec<Move>,
    pub quads: Vec<u16>,
    /// Up the picture from its foot, as the program's coordinates go.
    pub corner_uvs: Vec<Vec2>,
    /// Skin, suit, mouth, teeth or lashes, a face.
    pub part: Vec<u8>,
    /// Four bones a point, the heaviest first: all the firsts, then all the
    /// seconds.
    pub bone: Vec<u8>,
    pub weight: Vec<u8>,
    pub mask_size: usize,
    pub mask_names: Vec<String>,
    /// 0 to 31, one mask after another.
    pub masks: Vec<u8>,
    /// Whether the face stands upright in the skin's picture. In `human.bin`'s
    /// it lies on its side.
    pub upright: bool,
    /// How people differ in build: shapes as `shapes` are, each as far as one
    /// person in three goes.
    pub builds: Vec<i16>,
    /// How they differ in the face: of `face_points` alone, both sides of
    /// them, for no face is even. In steps of `detail_step`.
    pub faces_differ: Vec<i16>,
    pub face_points: Vec<u16>,
    pub detail_step: f64,
}

/// The arrays, taken out by name.
struct Arrays<'a> {
    body: &'a [u8],
    at: Vec<(Array, usize)>,
}

impl Arrays<'_> {
    /// One array's values, their bytes put back beside one another.
    fn take<const N: usize, T>(&self, name: &str, kind: &str, of: fn([u8; N]) -> T) -> Vec<T> {
        let (array, start) = self
            .at
            .iter()
            .find(|(a, _)| a.name == name)
            .unwrap_or_else(|| panic!("the figure's data has no `{name}`"));
        assert_eq!(array.kind, kind, "{name}");
        let n = array.count;
        let raw = &self.body[*start..start + n * N];
        (0..n)
            .map(|i| of(std::array::from_fn(|byte| raw[byte * n + i])))
            .collect()
    }
    /// One array's values, or none where the file has no such array.
    fn i16_if_any(&self, name: &str) -> Vec<i16> {
        if self.at.iter().any(|(a, _)| a.name == name) {
            self.i16(name)
        } else {
            Vec::new()
        }
    }
    fn u8(&self, name: &str) -> Vec<u8> {
        self.take(name, "u8", |[b]| b)
    }
    fn u16(&self, name: &str) -> Vec<u16> {
        self.take(name, "u16", u16::from_le_bytes)
    }
    fn i16(&self, name: &str) -> Vec<i16> {
        self.take(name, "i16", i16::from_le_bytes)
    }
    fn f32(&self, name: &str) -> Vec<f32> {
        self.take(name, "f32", f32::from_le_bytes)
    }
}

/// The data, unpacked the first time it is asked for.
///
/// It is part of the program, not a file from anywhere: what does not read is
/// a build gone wrong, and every test here reads it.
pub fn get(model: Model) -> &'static Blob {
    static DRAWN: OnceLock<Blob> = OnceLock::new();
    static SCANNED: OnceLock<Blob> = OnceLock::new();
    match model {
        Model::Drawn => DRAWN.get_or_init(|| unpack(include_bytes!("human.bin"))),
        Model::Scanned => SCANNED.get_or_init(|| unpack(include_bytes!("scan.bin"))),
    }
}

fn unpack(packed: &[u8]) -> Blob {
    let packed = packed.strip_prefix(b"KHUMAN1\n").expect("a figure's data");
    let (size, packed) = packed.split_first_chunk::<4>().expect("its size");
    let mut body = Vec::with_capacity(u32::from_le_bytes(*size) as usize);
    flate2::read::ZlibDecoder::new(packed)
        .read_to_end(&mut body)
        .expect("a figure's data unpacks");
    read(&body)
}

fn read(body: &[u8]) -> Blob {
    let (size, rest) = body.split_first_chunk::<4>().expect("the header's size");
    let (header, body) = rest.split_at(u32::from_le_bytes(*size) as usize);
    let h: Header = serde_json::from_slice(header).expect("the header");
    let mut start = 0;
    let at = h
        .arrays
        .into_iter()
        .map(|a| {
            let here = start;
            let size = match a.kind.as_str() {
                "f32" => 4,
                "i16" | "u16" => 2,
                _ => 1,
            };
            start += a.count * size;
            (a, here)
        })
        .collect();
    let arrays = Arrays { body, at };

    let base: Vec<f32> = arrays
        .i16("base_hi")
        .iter()
        .zip(&arrays.u8("base_lo"))
        .map(|(hi, lo)| (((*hi as i32) << 8) | *lo as i32) as f32 * 1e-5)
        .collect();

    let uv = arrays.u16("uv");
    let mut corner_uvs: Vec<Vec2> = arrays
        .u16("corner_uv")
        .iter()
        .map(|i| {
            let i = *i as usize * 2;
            Vec2::new(uv[i] as f32, uv[i + 1] as f32) / 65535.0
        })
        .collect();
    let part = arrays.u8("part");
    if !h.upright {
        spread_lashes(&mut corner_uvs, &part);
    }

    Blob {
        points: h.points,
        faces: h.faces,
        components: h.components,
        step: h.step,
        keys: h.keys,
        sliders: h.sliders,
        expressions: h.expressions,
        bones: h.bones,
        eyes: h.eyes,
        base: base.as_chunks::<3>().0.iter().map(|&p| p.into()).collect(),
        mirror: arrays.u16("mirror"),
        half: arrays.u16("half"),
        mix: arrays.f32("mix"),
        shapes: arrays.i16("shapes"),
        details: moves(&arrays, h.detail_step as f32),
        quads: arrays.u16("quads"),
        corner_uvs,
        part,
        bone: arrays.u8("bone"),
        weight: arrays.u8("weight"),
        mask_size: h.masks.size,
        mask_names: h.masks.names,
        masks: arrays.u8("masks"),
        upright: h.upright,
        builds: arrays.i16_if_any("modes_body"),
        faces_differ: arrays.i16_if_any("modes_face"),
        face_points: if h.upright {
            arrays.u16("mode_points")
        } else {
            Vec::new()
        },
        detail_step: h.detail_step,
    }
}

/// The lashes have a picture of their own, and all of it: in the base's one
/// they have a corner the size of a stamp.
fn spread_lashes(uvs: &mut [Vec2], part: &[u8]) {
    let mut theirs: Vec<&mut Vec2> = uvs
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(part)
        .filter(|(_, part)| **part == 4)
        .flat_map(|(face, _)| face)
        .collect();
    let lo = theirs.iter().fold(Vec2::MAX, |lo, uv| lo.min(**uv));
    let hi = theirs.iter().fold(Vec2::MIN, |hi, uv| hi.max(**uv));
    for uv in &mut theirs {
        **uv = (**uv - lo) / (hi - lo) * 0.96 + 0.02;
    }
}

/// The sliders' and the expressions' moves: `sparse` is how many runs each
/// has, `runs` how many points each run skips and how many it moves, and
/// `moves` how far, all the X first.
fn moves(arrays: &Arrays, step: f32) -> Vec<Move> {
    let runs = arrays.u16("runs");
    let mut runs = runs.as_chunks::<2>().0.iter();
    let far = arrays.i16("moves");
    let n = far.len() / 3;
    let mut done = 0;
    arrays
        .u16("sparse")
        .iter()
        .map(|&count| {
            let mut next = 0;
            let runs: Vec<(u32, u32)> = runs
                .by_ref()
                .take(count as usize)
                .map(|r| {
                    let start = next + r[0] as u32;
                    next = start + r[1] as u32;
                    (start, r[1] as u32)
                })
                .collect();
            let first = done;
            done += runs.iter().map(|r| r.1 as usize).sum::<usize>();
            let moves = (first..done)
                .map(|i| [i, n + i, 2 * n + i].map(|at| far[at] as f32 * step))
                .map(Vec3::from_array)
                .collect();
            Move { runs, moves }
        })
        .collect()
}
