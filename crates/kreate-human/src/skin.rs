//! The pictures a figure wears: its skin, with lips, brows, a beard and
//! cropped hair painted on it, its eyes and its lashes.

use glam::{Vec2, Vec3};
use kreate_math::linear_to_srgb;
use rayon::prelude::*;

use crate::{blob, eyes, Model};

/// A picture, sRGB, four bytes a pixel, from its top row down.
pub struct Picture {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// What a figure's skin and eyes are painted from. Colours are linear.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// Whose picture it is: the two models' lie differently on them.
    pub model: Model,
    pub skin: [f64; 3],
    pub lips: [f64; 3],
    pub hair: [f64; 3],
    pub iris: [f64; 3],
    /// How much of the scalp is under cropped hair, of the brows under
    /// theirs, and of the chin and the cheeks under a beard: 0 to 1.
    pub scalp: f64,
    pub brows: f64,
    pub beard: f64,
    /// How red the cheeks, the nose and the ears are, 0 to 1.
    pub blush: f64,
}

const EYE: usize = 512;
const LASHES: usize = 512;

fn colour(c: [f64; 3]) -> Vec3 {
    Vec3::from_array(c.map(|x| crate::held(x, 0.0, 1.0) as f32))
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// 0 at `a`, 1 at `b`, smoothly.
fn fade(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth noise, 0 to 1, a lump to every whole step.
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (fade(0.0, 1.0, x - ix), fade(0.0, 1.0, y - iy));
    let at = |dx: i32, dy: i32| hash(ix as i32 + dx, iy as i32 + dy, seed);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
    top + (bottom - top) * fy
}

/// A picture of `size`, each pixel the linear colour and the opacity `at`
/// says for its column and row.
fn paint(size: usize, at: impl Fn(usize, usize) -> (Vec3, f32) + Sync) -> Picture {
    // Encoding is a power a channel; asked of a table it is a look-up.
    let table: Vec<u8> = (0..=8192)
        .map(|i| (linear_to_srgb(i as f32 / 8192.0) * 255.0).round() as u8)
        .collect();
    let byte = |x: f32| table[(x.clamp(0.0, 1.0) * 8192.0) as usize];
    let mut rgba = vec![0; size * size * 4];
    rgba.par_chunks_exact_mut(size * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (c, a) = at(x, y);
                let a = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
                *pixel = [byte(c.x), byte(c.y), byte(c.z), a];
            }
        });
    Picture {
        size: size as u32,
        rgba,
    }
}

pub fn skin_picture(look: &Look) -> Picture {
    let b = blob::get(look.model);
    let n = b.mask_size;
    // The scans have as many points in a face as the other has in all, and a
    // picture to go with them.
    let fine = match look.model {
        Model::Drawn => 1,
        Model::Scanned => 2,
    };
    let size = 1024 * fine;
    let masks: Vec<&[u8]> = b.masks.chunks_exact(n * n).collect();
    let [lips, lids, nails, mouth, blush, brows, scalp, beard] = [
        "lips", "eyelids", "nails", "mouth", "blush", "brows", "scalp", "beard",
    ]
    .map(|name| {
        let i = b.mask_names.iter().position(|m| m == name);
        masks[i.unwrap_or_else(|| panic!("the figure's data has no mask `{name}`"))]
    });
    let (skin, lip, hair) = (colour(look.skin), colour(look.lips), colour(look.hair));
    let unit = |x: f64| crate::held(x, 0.0, 1.0) as f32;
    let (on_scalp, on_brows, on_chin) = (unit(look.scalp), unit(look.brows), unit(look.beard));
    let red = unit(look.blush);
    // Blood under the skin: it takes the green and the blue.
    let warm = |c: Vec3, by: f32| c * (Vec3::ONE - Vec3::new(0.04, 0.50, 0.45) * by);
    let pink = if b.upright { 0.45 } else { 0.3 };
    let nail = skin.lerp(Vec3::new(0.75, 0.42, 0.36), pink) * 1.08;
    let gum = Vec3::new(0.28, 0.05, 0.045).lerp(skin * Vec3::new(0.8, 0.25, 0.22), 0.3);
    // Where in the masks, which are smaller, a pixel's middle is.
    let place = |p: usize| {
        let at = (p as f32 + 0.5) * n as f32 / size as f32 - 0.5;
        let at = at.clamp(0.0, (n - 1) as f32);
        let i = (at as usize).min(n - 2);
        (i, at - i as f32)
    };
    paint(size, |x, y| {
        let ((ix, fx), (iy, fy)) = (place(x), place(y));
        let ask = |m: &[u8]| {
            let row = |i: usize| m[i] as f32 * (1.0 - fx) + m[i + 1] as f32 * fx;
            let i = iy * n + ix;
            (row(i) * (1.0 - fy) + row(i + n) * fy) / 31.0
        };
        // Along the picture's rows is down the face: turned, where the face
        // stands upright in it.
        let (px, py) = if b.upright { (y, x) } else { (x, y) };
        let (px, py) = (px as f32 / fine as f32, py as f32 / fine as f32);
        // Skin is not one colour: darker and redder here and there.
        let lump = noise(px / 41.0, py / 41.0, 1) * 0.6 + noise(px / 13.0, py / 13.0, 2) * 0.4;
        let grain = noise(px / 2.3, py / 2.3, 3) - 0.5;
        let mut c = warm(
            skin * (1.0 + 0.05 * (lump - 0.5) + 0.05 * grain),
            0.12 * lump,
        );
        c = warm(c, ask(blush) * red);
        c = warm(c * (1.0 - 0.12 * ask(lids)), 0.35 * ask(lids));
        let on = ask(nails);
        c = c.lerp(nail, on);
        if b.upright {
            // The fold of skin round a nail, which no point of the mesh is fine
            // enough to be.
            c *= 1.0 - 1.4 * on * (1.0 - on);
        }
        let creased = 0.9 + 0.2 * noise(px / 9.0, py / 1.6, 4);
        c = c.lerp(lip * creased, ask(lips) * 0.85);
        c = c.lerp(gum, ask(mouth));
        // The face lies on its side in the picture, and hair grows down it:
        // along the picture's rows.
        let m = ask(beard) * on_chin;
        if m > 0.0 {
            let strands = noise(px / 5.0, py / 1.5, 5);
            c = c.lerp(hair, (m * (0.45 + 0.9 * strands * on_chin)).min(0.92));
        }
        let m = ask(scalp) * on_scalp;
        if m > 0.0 {
            // Its edge is of hairs, not of paint.
            let strands = noise(px / 6.0, py / 1.5, 6);
            let thick = (m * 1.9 - strands * 0.9).clamp(0.0, 1.0) * (0.86 + 0.1 * strands);
            c = c.lerp(hair * (0.75 + 0.5 * strands), thick);
        }
        let m = ask(brows) * on_brows;
        if m > 0.0 {
            // These lie across it.
            let strands = noise(px / 1.7 + py / 7.0, py / 5.0, 7);
            c = c.lerp(hair * 0.8, (m * 1.7 - strands * 0.7).clamp(0.0, 1.0) * 0.88);
        }
        (c, 1.0)
    })
}

pub fn eye_picture(look: &Look) -> Picture {
    let iris = colour(look.iris);
    paint(EYE, |x, y| {
        let from_middle = |p: usize| (p as f32 + 0.5) / EYE as f32 - 0.5;
        let at = Vec2::new(from_middle(x), from_middle(y));
        let degrees = eyes::picture_degrees(at.length());
        let out = degrees / eyes::IRIS;
        // Threads from the pupil out. The noise is read along a circle, so
        // that it goes round without a seam.
        let round = at.normalize_or(Vec2::X);
        let threads = |fine: f32, seed: u32| {
            let p = round * fine + Vec2::splat(fine * 2.0);
            noise(p.x, p.y + out * 1.5, seed)
        };
        let thread = threads(26.0, 8) * 0.6 + threads(60.0, 9) * 0.4;
        // Paler near the pupil, with a dark rim.
        let ring = 1.0 + 0.55 * (1.0 - fade(0.38, 0.62, out));
        let rim = fade(0.80, 1.0, out + 0.05 * thread);
        let coloured = iris * ring * (0.55 + 0.9 * thread) * (1.0 - 0.8 * rim);
        let pupil = Vec3::splat(0.004);
        let c = pupil.lerp(coloured, fade(0.36, 0.41, out + 0.02 * thread));
        // The white is not white, and reddens to its corners.
        let red = fade(30.0, 75.0, degrees) * (0.5 + 0.5 * threads(9.0, 10));
        let white = Vec3::new(0.78, 0.74, 0.70) * (Vec3::ONE - Vec3::new(0.05, 0.22, 0.24) * red);
        (c.lerp(white, fade(0.97, 1.09, out)), 1.0)
    })
}

/// The lashes, where the strips they are on have them in the picture: dark
/// hairs standing on the lid's edge, clear between.
pub fn lash_picture(model: Model) -> Picture {
    let b = blob::get(model);
    // How far out along its lash each pixel is, one more than that, and zero
    // where there is no lash.
    let mut out = vec![0.0f32; LASHES * LASHES];
    if b.upright {
        // Out from the middle: the upper lid's above it, the lower's below.
        for (y, row) in out.as_chunks_mut::<LASHES>().0.iter_mut().enumerate() {
            let middle = LASHES as f32 / 2.0;
            row.fill(1.0 + ((y as f32 + 0.5 - middle).abs() / middle / 0.98).min(1.0));
        }
    }
    let strips = (0..b.faces).filter(|f| !b.upright && b.part[*f] == 4);
    for f in strips {
        let uv = &b.corner_uvs[f * 4..f * 4 + 4];
        let far: [f32; 4] = std::array::from_fn(|k| reach(b, b.base[b.quads[f * 4 + k] as usize]));
        for t in [[0, 1, 2], [0, 2, 3]] {
            let p = t.map(|k| Vec2::new(uv[k].x, 1.0 - uv[k].y) * LASHES as f32);
            let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let lo = p[0].min(p[1]).min(p[2]).floor().max(Vec2::ZERO);
            let hi = p[0]
                .max(p[1])
                .max(p[2])
                .ceil()
                .min(Vec2::splat(LASHES as f32));
            for y in lo.y as usize..hi.y as usize {
                for x in lo.x as usize..hi.x as usize {
                    let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - p[0];
                    let w1 = q.perp_dot(p[2] - p[0]) / area;
                    let w2 = (p[1] - p[0]).perp_dot(q) / area;
                    if w1 < -0.05 || w2 < -0.05 || w1 + w2 > 1.05 {
                        continue;
                    }
                    let r = far.map(|r| r + 1.0);
                    out[y * LASHES + x] = r[t[0]] * (1.0 - w1 - w2) + r[t[1]] * w1 + r[t[2]] * w2;
                }
            }
        }
    }
    let dark = Vec3::splat(0.012);
    paint(LASHES, |x, y| {
        let out = out[y * LASHES + x] - 1.0;
        if out <= -1.0 {
            return (dark, 0.0);
        }
        let out = out.clamp(0.0, 1.0);
        // A hair to every few columns, each with a place, a length and a lean
        // of its own, and thinner towards its end.
        const APART: f32 = 5.0;
        let cell = (x as f32 / APART).floor() as i32;
        let hairs = (cell - 1..=cell + 1).map(|c| {
            let own = |seed: u32| hash(c, (y > LASHES / 2) as i32, seed);
            let lean = (own(11) - 0.5) * 6.0 * out;
            let middle = (c as f32 + 0.2 + 0.6 * own(12)) * APART + lean;
            let half = 1.7 * (1.0 - out / (0.55 + 0.45 * own(13)));
            (half + 0.5 - (x as f32 + 0.5 - middle).abs()).clamp(0.0, 1.0)
        });
        let hairs = hairs.fold(0.0, f32::max);
        // Together at the lid.
        (dark, hairs.max(0.7 - out * 7.0))
    })
}

/// How far out along a lash `p` is: 0 at the lid, 1 at its end.
fn reach(b: &blob::Blob, p: Vec3) -> f32 {
    let extra = &b.base[b.points..];
    let from = |e: &blob::Eye| {
        let radius = (extra[e.front] - extra[e.back]).length() * 0.5;
        ((extra[e.front] + extra[e.back]) * 0.5 - p).length() / radius
    };
    let radii = b.eyes.iter().map(from).fold(f32::MAX, f32::min);
    ((radii - 1.02) / 0.45).clamp(0.0, 1.0)
}
