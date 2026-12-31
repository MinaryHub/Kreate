//! A sky as a picture: the air's light, and the clouds in it.
//!
//! The air is [`kreate_math::atmosphere`]'s; what is here is the marching
//! through clouds and the writing down, over all the threads there are.

use kreate_math::atmosphere::{mie_phase, to_sphere, Air, Atmosphere, GROUND};
use kreate_math::Vec3;

// --- clouds --------------------------------------------------------------------

/// Where the clouds are, in kilometres above the ground.
const CLOUDS_FROM: f32 = 1.5;
const CLOUDS_TO: f32 = 3.2;
/// What a kilometre of the thick of one takes.
const CLOUD_TAKES: f32 = 28.0;

fn hash(x: i32, y: i32, z: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (z as u32).wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xff_ffff) as f32 / 0xff_ffff as f32
}

fn noise(p: Vec3) -> f32 {
    let f = p.floor();
    let t = p - f;
    let t = t * t * (Vec3::splat(3.0) - 2.0 * t);
    let (x, y, z) = (f.x as i32, f.y as i32, f.z as i32);
    let edge = |y: i32, z: i32| {
        let a = hash(x, y, z);
        a + (hash(x + 1, y, z) - a) * t.x
    };
    let side = |z: i32| {
        let a = edge(y, z);
        a + (edge(y + 1, z) - a) * t.y
    };
    let a = side(z);
    a + (side(z + 1) - a) * t.z
}

fn layers(mut p: Vec3, count: u32) -> f32 {
    let (mut sum, mut part, mut all) = (0.0, 0.5, 0.0);
    for _ in 0..count {
        sum += noise(p) * part;
        all += part;
        part *= 0.5;
        // Turned a little each time, so the lattices do not line up.
        p = Vec3::new(p.x * 1.62 - p.y * 1.19, p.x * 1.19 + p.y * 1.62, p.z * 2.01)
            + Vec3::splat(17.3);
    }
    sum / all
}

/// How thick a cloud is at a place, from nothing to one.
fn cloud(at: Vec3, cover: f32, fine: u32) -> f32 {
    let high = (at.z - CLOUDS_FROM) / (CLOUDS_TO - CLOUDS_FROM);
    if !(0.0..1.0).contains(&high) {
        return 0.0;
    }
    // Flat below and rounded above, some taller than others.
    let tall = 0.35 + 0.65 * noise(Vec3::new(at.x * 0.13, at.y * 0.13, 3.7));
    let shape = (high / 0.12).min(1.0) * (1.0 - (high / tall).min(1.0)).sqrt();
    let field = layers(at * Vec3::new(0.42, 0.42, 0.7), fine);
    // The noise lies about its middle: the threshold runs over where it is.
    let least = 0.78 - 0.56 * cover;
    ((field * (0.55 + 0.45 * shape) - least * (1.15 - 0.3 * shape)) * 6.0).clamp(0.0, 1.0) * shape
}

/// The clouds seen in a direction: the light they add for each lux outside the
/// air, and what part of the sky behind them is still seen.
fn clouds(sky: &Atmosphere, dir: Vec3, sun: Vec3, above: Vec3) -> (Vec3, f32) {
    if dir.z < 0.015 || sky.air().clouds <= 0.0 {
        return (Vec3::ZERO, 1.0);
    }
    let from = GROUND + CLOUDS_FROM;
    let to = GROUND + CLOUDS_TO;
    if sky.eye() >= from {
        return (Vec3::ZERO, 1.0);
    }
    let (Some(near), Some(far)) = (
        to_sphere(sky.eye(), dir.z, from),
        to_sphere(sky.eye(), dir.z, to),
    ) else {
        return (Vec3::ZERO, 1.0);
    };
    const STEPS: usize = 28;
    let far = far.min(near + 12.0);
    let step = (far - near) / STEPS as f32;
    // A start of its own to each direction, or the steps show as shelves.
    let bits = |v: f32| (v * 8192.0) as i32;
    let start = hash(bits(dir.x), bits(dir.y), bits(dir.z));
    let cover = sky.air().clouds;
    let c = dir.dot(sun);
    let direct = sky.sun_at(from, sun.z);
    let high_of = |t: f32| (Vec3::Z * sky.eye() + dir * t).length() - GROUND;
    let (mut light, mut through) = (Vec3::ZERO, 1.0f32);
    for i in 0..STEPS {
        let t = near + (i as f32 + start) * step;
        // On a flat map of the ground, as high as the round Earth has it.
        let at = Vec3::new(dir.x * t, dir.y * t, high_of(t));
        let thick = cloud(at, cover, 5);
        if thick <= 0.0 {
            continue;
        }
        // How much cloud is between here and the sun.
        let mut before = 0.0;
        for k in 0..5 {
            let reach = 0.06 * 1.9f32.powi(k);
            before += cloud(at + sun * reach, cover, 3) * reach * 0.62;
        }
        let before = before * CLOUD_TAKES;
        // Light that has been round more than once goes on as if the cloud were
        // thinner and scattered it more evenly: three such, each half the last.
        let (mut lit, mut part) = (0.0, 1.0f32);
        for _ in 0..3 {
            let ahead = 0.7 * mie_phase(c, 0.8 * part) + 0.3 * mie_phase(c, -0.25 * part);
            lit += part * ahead * (-before * part).exp();
            part *= 0.5;
        }
        let high = (at.z - CLOUDS_FROM) / (CLOUDS_TO - CLOUDS_FROM);
        let round = above * (0.45 + 0.55 * high);
        let takes = thick * CLOUD_TAKES;
        let past = (-takes * step).exp();
        light += (direct * lit * 1.9 + round) * (1.0 - past) * through;
        through *= past;
        if through < 0.01 {
            through = 0.0;
            break;
        }
    }
    // The air between, and far ones lost in it.
    let (veil, seen) = sky.march(dir, sun, near, 12);
    let gone = 1.0 - through;
    let far_off = 1.0 - ((near - 45.0) / 90.0).clamp(0.0, 1.0);
    ((light * seen + veil * gone) * far_off, 1.0 - gone * far_off)
}

/// The whole of a sky as an equirectangular `Rgba16Float` picture, `width` by
/// half that, in thousands of nits: what
/// [`crate::viewport::Viewport::set_environment`] takes. The sun is toward
/// `sun` and gives `lux` outside the air; its disc is not in the picture, being
/// a light of its own.
pub fn picture(air: Air, sun: Vec3, lux: f32, width: u32) -> Vec<u8> {
    use rayon::prelude::*;
    let sky = Atmosphere::new(air);
    let sun = sun.normalize_or(Vec3::Z);
    let height = (width / 2).max(1);
    let scale = lux / 1000.0;
    // What lights a cloud from all round: the sky above it, and the ground's.
    let above = (sky.seen(Vec3::Z, sun)
        + sky.seen(Vec3::new(0.7, 0.0, 0.7), sun)
        + sky.seen(Vec3::new(-0.35, 0.6, 0.7), sun)
        + sky.seen(Vec3::new(-0.35, -0.6, 0.7), sun))
        / 4.0;
    // Under a closed cover the ground gets less, and sends back less.
    let shaded = 1.0 - 0.6 * sky.air().clouds * sky.air().clouds;
    let mut out = vec![0u8; (width * height * 8) as usize];
    out.par_chunks_mut(width as usize * 8)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, texel) in row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let dir = crate::studio::direction_of(
                    (x as f32 + 0.5) / width as f32,
                    (y as f32 + 0.5) / height as f32,
                );
                let mut c = sky.seen(dir, sun);
                if dir.z < 0.0 {
                    c *= shaded;
                }
                let (cloud, left) = clouds(&sky, dir, sun, above);
                c = (c * left + cloud) * scale;
                for (to, v) in (texel.as_chunks_mut::<2>().0.iter_mut()).zip([c.x, c.y, c.z, 1.0]) {
                    let v = if v.is_finite() {
                        v.clamp(0.0, 65_000.0)
                    } else {
                        0.0
                    };
                    *to = half::f16::from_f32(v).to_le_bytes();
                }
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_math::atmosphere::SUN_OUTSIDE;

    fn at(degrees: f32) -> Vec3 {
        let e = degrees.to_radians();
        Vec3::new(e.cos(), 0.0, e.sin())
    }

    fn lum(c: Vec3) -> f32 {
        c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
    }

    #[test]
    fn clouds_cover_what_they_are_asked_to() {
        let covered = |clouds: f32| {
            let sky = Atmosphere::new(Air {
                clouds,
                ..Air::default()
            });
            let sun = at(45.0);
            let above = sky.seen(Vec3::Z, sun);
            let mut hidden = 0.0;
            const N: usize = 40;
            for i in 0..N * N {
                let z = 0.35 + 0.65 * ((i / N) as f32 + 0.5) / N as f32;
                let turn = ((i % N) as f32 + 0.5) / N as f32 * std::f32::consts::TAU;
                let flat = (1.0 - z * z).sqrt();
                let dir = Vec3::new(flat * turn.cos(), flat * turn.sin(), z);
                hidden += 1.0 - clouds_left(&sky, dir, sun, above);
            }
            hidden / (N * N) as f32
        };
        let clouds_told: Vec<f32> = [0.0, 0.25, 0.5, 1.0].into_iter().map(covered).collect();
        assert_eq!(clouds_told[0], 0.0);
        assert!(
            (0.03..0.45).contains(&clouds_told[1]),
            "a few: {clouds_told:?}"
        );
        assert!((0.25..0.8).contains(&clouds_told[2]), "{clouds_told:?}");
        assert!(clouds_told[3] > 0.85, "all of it: {clouds_told:?}");
    }

    fn clouds_left(sky: &Atmosphere, dir: Vec3, sun: Vec3, above: Vec3) -> f32 {
        clouds(sky, dir, sun, above).1
    }

    /// Writes some skies to look at, as an eye used to each would see them.
    #[test]
    #[ignore = "writes pictures"]
    fn some_skies() {
        let to = std::env::var("SKIES").unwrap_or_else(|_| ".".into());
        for (name, degrees, clouds, haze) in [
            ("noon", 60.0, 0.0, 1.0),
            ("noon-clouds", 50.0, 0.4, 1.0),
            ("afternoon", 20.0, 0.25, 1.5),
            ("sunset", 1.5, 0.35, 1.5),
            ("dusk", -4.0, 0.0, 1.0),
            ("overcast", 45.0, 1.0, 2.0),
        ] {
            let e = f32::to_radians(degrees);
            let sun = Vec3::new(0.35 * e.cos(), 0.94 * e.cos(), e.sin());
            let air = Air {
                clouds,
                haze,
                ..Air::default()
            };
            let start = std::time::Instant::now();
            let bytes = picture(air, sun, SUN_OUTSIDE, 1024);
            println!("{name}: {:?}", start.elapsed());
            let texel = |i: usize| -> [f32; 3] {
                std::array::from_fn(|c| {
                    let at = i * 8 + c * 2;
                    half::f16::from_le_bytes([bytes[at], bytes[at + 1]]).to_f32()
                })
            };
            let mean = (0..1024 * 256)
                .map(|i| lum(Vec3::from(texel(i))))
                .sum::<f32>()
                / (1024.0 * 256.0);
            let show = kreate_math::DisplayTransform {
                exposure: (0.35 / mean).log2(),
                ..Default::default()
            };
            let mut text = String::from("P3\n1024 512\n255\n");
            for i in 0..1024 * 512 {
                let [r, g, b] = texel(i);
                let s = show.apply(kreate_math::SceneRgb::new(r, g, b)).encode();
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
                text += &format!("{} {} {}\n", byte(s.r), byte(s.g), byte(s.b));
            }
            std::fs::write(format!("{to}/sky-{name}.ppm"), text).expect("written");
        }
    }
}
