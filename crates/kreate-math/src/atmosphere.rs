//! The sky, worked out from the air.
//!
//! What sunlight does on its way through sixty kilometres of air: scattered by
//! its molecules, most from the blue; by haze, forward, which is the glow round
//! the sun; and taken out of the green and the red by ozone, which is what
//! keeps a twilight zenith blue. Every number is a measured one, so the sun and
//! its sky are in the right proportion at every hour: ten to one at noon, one
//! to one a few degrees above the horizon, and nothing but sky after it is
//! under.
//!
//! The way it is worked out is Hillaire's ("A Scalable and Production Ready Sky
//! and Atmosphere Rendering Technique", 2020): a table of how much of the sun
//! gets to each height, one of the light that has been scattered more than
//! once, and a march along each direction that reads both.
//!
//! Kilometres and one lux of sunlight outside the air, in here; what comes out
//! is luminance for each of those lux.

use glam::Vec3;

/// The sun's illuminance above the air, in lux.
pub const SUN_OUTSIDE: f32 = 128_000.0;

/// How far the ground is from the Earth's middle, and where the air ends.
pub const GROUND: f32 = 6360.0;
const TOP: f32 = 6460.0;
/// Scattering by molecules at sea level, per kilometre, at the red, the green
/// and the blue; and how high it takes to fall to a third.
const RAYLEIGH: Vec3 = Vec3::new(5.802e-3, 13.558e-3, 33.1e-3);
const RAYLEIGH_HIGH: f32 = 8.0;
/// Scattering by haze, what it takes altogether, and its height: one sees some
/// seventy kilometres through it, as on a clear day in the country.
const MIE: f32 = 3.996e-2;
const MIE_TAKES: f32 = 4.44e-2;
const MIE_HIGH: f32 = 1.2;
/// How far forward haze scatters.
const MIE_AHEAD: f32 = 0.8;
/// What ozone takes where it is thickest, twenty-five kilometres up.
const OZONE: Vec3 = Vec3::new(0.650e-3, 1.881e-3, 0.085e-3);

const SUN_ACROSS: usize = 256;
const SUN_DOWN: usize = 64;
const MORE: usize = 32;
const SKY: usize = 33;

/// The air there is, and what is under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Air {
    /// How much haze, one being clear country air.
    pub haze: f32,
    /// How much ozone, one being the Earth's.
    pub ozone: f32,
    /// How high it is seen from, in metres above the sea.
    pub altitude: f32,
    /// What part of the light the ground sends back.
    pub ground: [f32; 3],
    /// What part of the sky has clouds.
    pub clouds: f32,
}

impl Default for Air {
    fn default() -> Self {
        Self {
            haze: 1.0,
            ozone: 1.0,
            altitude: 0.0,
            ground: [0.2, 0.19, 0.17],
            clouds: 0.0,
        }
    }
}

/// What a point of the air scatters and takes.
struct Medium {
    rayleigh: Vec3,
    mie: f32,
    takes: Vec3,
}

/// The tables of one air.
pub struct Atmosphere {
    air: Air,
    /// What part of the sun gets to a height, by the sun's height there.
    sun: Vec<Vec3>,
    /// The light there that has been scattered more than once.
    more: Vec<Vec3>,
    /// The light the whole sky gives the ground, by the sun's height.
    sky: Vec<Vec3>,
    /// Where it is seen from, from the Earth's middle.
    eye: f32,
}

fn rayleigh_phase(c: f32) -> f32 {
    3.0 / (16.0 * std::f32::consts::PI) * (1.0 + c * c)
}

/// Henyey and Greenstein's, with Cornette and Shanks's correction.
pub fn mie_phase(c: f32, g: f32) -> f32 {
    let g2 = g * g;
    let k = 3.0 / (8.0 * std::f32::consts::PI) * (1.0 - g2) / (2.0 + g2);
    k * (1.0 + c * c) / (1.0 + g2 - 2.0 * g * c).max(1e-5).powf(1.5)
}

/// How far a ray from height `r` whose way up has cosine `c` goes to a sphere
/// about the Earth's middle; none where it misses it or leaves it behind.
pub fn to_sphere(r: f32, c: f32, sphere: f32) -> Option<f32> {
    // Written so that two numbers of forty million do not come off each other.
    let b = r * c;
    let gap = (sphere - r) * (sphere + r);
    let d = b * b + gap;
    if d < 0.0 {
        return None;
    }
    let root = d.sqrt();
    let near = -b - root;
    let far = -b + root;
    if near > 0.0 {
        Some(near)
    } else {
        (far > 0.0).then_some(far)
    }
}

fn mix3(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t
}

fn between(table: &[Vec3], across: usize, down: usize, u: f32, v: f32) -> Vec3 {
    let x = (u.clamp(0.0, 1.0) * (across - 1) as f32).max(0.0);
    let y = (v.clamp(0.0, 1.0) * (down - 1) as f32).max(0.0);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(across - 1), (y0 + 1).min(down - 1));
    let at = |x: usize, y: usize| table[y * across + x];
    mix3(
        mix3(at(x0, y0), at(x1, y0), x.fract()),
        mix3(at(x0, y1), at(x1, y1), x.fract()),
        y.fract(),
    )
}

/// A sun's height as the tables have it: finest about the horizon.
fn sun_place(c: f32) -> f32 {
    0.5 + 0.5 * c.signum() * c.abs().sqrt()
}

fn sun_height(u: f32) -> f32 {
    let t = u * 2.0 - 1.0;
    t.signum() * t * t
}

impl Atmosphere {
    /// The air, held to what there can be.
    pub fn air(&self) -> &Air {
        &self.air
    }

    /// Where it is seen from, from the Earth's middle, in kilometres.
    pub fn eye(&self) -> f32 {
        self.eye
    }

    fn bare(air: Air) -> Self {
        let held = |v: f32, least: f32, most: f32| match v.is_finite() {
            true => v.clamp(least, most),
            false => 1.0,
        };
        let air = Air {
            haze: held(air.haze, 0.0, 20.0),
            ozone: held(air.ozone, 0.0, 5.0),
            altitude: match air.altitude.is_finite() {
                true => air.altitude.clamp(0.0, 20_000.0),
                false => 0.0,
            },
            ground: air.ground.map(|v| held(v, 0.0, 1.0)),
            clouds: held(air.clouds, 0.0, 1.0),
        };
        Self {
            air,
            sun: Vec::new(),
            more: Vec::new(),
            sky: Vec::new(),
            eye: GROUND + (air.altitude / 1000.0).max(0.002),
        }
    }

    pub fn new(air: Air) -> Self {
        let mut out = Self::bare(air);
        out.sun = (0..SUN_ACROSS * SUN_DOWN)
            .map(|i| {
                let c = sun_height((i % SUN_ACROSS) as f32 / (SUN_ACROSS - 1) as f32);
                let v = (i / SUN_ACROSS) as f32 / (SUN_DOWN - 1) as f32;
                out.along_to_space(GROUND + v * v * (TOP - GROUND), c)
            })
            .collect();
        out.more = (0..MORE * MORE)
            .map(|i| {
                let c = sun_height((i % MORE) as f32 / (MORE - 1) as f32);
                let v = (i / MORE) as f32 / (MORE - 1) as f32;
                out.scattered_again(GROUND + v * v * (TOP - GROUND), c)
            })
            .collect();
        out.sky = (0..SKY)
            .map(|i| out.sky_on_ground(sun_height(i as f32 / (SKY - 1) as f32)))
            .collect();
        out
    }

    fn medium(&self, r: f32) -> Medium {
        let high = (r - GROUND).max(0.0);
        let rayleigh = RAYLEIGH * (-high / RAYLEIGH_HIGH).exp();
        let haze = self.air.haze * (-high / MIE_HIGH).exp();
        let ozone = OZONE * self.air.ozone * (1.0 - (high - 25.0).abs() / 15.0).max(0.0);
        Medium {
            rayleigh,
            mie: MIE * haze,
            takes: rayleigh + Vec3::splat(MIE_TAKES * haze) + ozone,
        }
    }

    /// What gets through from height `r` to space along a way up of cosine `c`.
    fn along_to_space(&self, r: f32, c: f32) -> Vec3 {
        if c < 0.0 && to_sphere(r, c, GROUND).is_some() && r > GROUND {
            return Vec3::ZERO;
        }
        let Some(far) = to_sphere(r, c, TOP) else {
            return Vec3::ONE;
        };
        const STEPS: usize = 40;
        let mut depth = Vec3::ZERO;
        for i in 0..STEPS {
            // Finer where the air is thicker, which is near.
            let (a, b) = (i as f32 / STEPS as f32, (i + 1) as f32 / STEPS as f32);
            let (a, b) = (a * a * far, b * b * far);
            let t = 0.5 * (a + b);
            let at = (r * r + t * t + 2.0 * r * c * t).sqrt();
            depth += self.medium(at).takes * (b - a);
        }
        (-depth).exp()
    }

    /// What part of the sun gets to height `r`, the sun's height there being of
    /// sine `c`.
    pub fn sun_at(&self, r: f32, c: f32) -> Vec3 {
        let v = ((r - GROUND) / (TOP - GROUND)).max(0.0).sqrt();
        between(&self.sun, SUN_ACROSS, SUN_DOWN, sun_place(c), v)
    }

    fn more_at(&self, r: f32, c: f32) -> Vec3 {
        let v = ((r - GROUND) / (TOP - GROUND)).max(0.0).sqrt();
        between(&self.more, MORE, MORE, sun_place(c), v)
    }

    /// The light at a height that was scattered twice and more often: each
    /// time a like part of it is again, which sums to one over what is not.
    fn scattered_again(&self, r: f32, c: f32) -> Vec3 {
        const WAYS: usize = 8;
        let sun = Vec3::new((1.0 - c * c).max(0.0).sqrt(), 0.0, c);
        let even = 1.0 / (4.0 * std::f32::consts::PI);
        let (mut twice, mut kept) = (Vec3::ZERO, Vec3::ZERO);
        for i in 0..WAYS * WAYS {
            let z = 1.0 - 2.0 * ((i / WAYS) as f32 + 0.5) / WAYS as f32;
            let turn = ((i % WAYS) as f32 + 0.5) / WAYS as f32 * std::f32::consts::TAU;
            let flat = (1.0 - z * z).sqrt();
            let dir = Vec3::new(flat * turn.cos(), flat * turn.sin(), z);
            let floor = to_sphere(r, z, GROUND).filter(|_| z < 0.0);
            let far = floor.or_else(|| to_sphere(r, z, TOP)).unwrap_or(0.0);
            const STEPS: usize = 20;
            let step = far / STEPS as f32;
            let mut through = Vec3::ONE;
            for s in 0..STEPS {
                let t = (s as f32 + 0.5) * step;
                let here = Vec3::Z * r + dir * t;
                let high = here.length();
                let m = self.medium(high);
                let past = (-m.takes * step).exp();
                let scatters = m.rayleigh + Vec3::splat(m.mie);
                // What the step scatters, over the way through it.
                let part = (Vec3::ONE - past) / m.takes.max(Vec3::splat(1e-9)) * through;
                kept += scatters * part;
                let lit = self.sun_at(high, here.dot(sun) / high);
                twice += scatters * lit * even * part;
                through *= past;
            }
            if floor.is_some() {
                let here = Vec3::Z * r + dir * far;
                let up = (here.dot(sun) / here.length()).max(0.0);
                let ground = Vec3::from(self.air.ground) / std::f32::consts::PI;
                twice += ground * self.sun_at(GROUND, up) * up * through;
            }
        }
        let each = 1.0 / (WAYS * WAYS) as f32;
        twice * each / (Vec3::ONE - kept * each).max(Vec3::splat(0.05))
    }

    /// What part of the sun's light is left where it is seen from, of each
    /// colour; nothing once it is under the horizon.
    pub fn sunlight(&self, toward: Vec3) -> Vec3 {
        let toward = toward.normalize_or(Vec3::Z);
        self.along_to_space(self.eye, toward.z)
    }

    /// [`Atmosphere::sunlight`] without the tables, which it has no use for.
    pub fn through(air: Air, toward: Vec3) -> Vec3 {
        Self::bare(air).sunlight(toward)
    }

    /// The luminance seen in direction `dir`, the sun's own disc left out, for
    /// each lux of sunlight outside the air.
    pub fn seen(&self, dir: Vec3, sun: Vec3) -> Vec3 {
        let dir = dir.normalize_or(Vec3::Z);
        let sun = sun.normalize_or(Vec3::Z);
        let floor = to_sphere(self.eye, dir.z, GROUND).filter(|_| dir.z < 0.0);
        let Some(far) = floor.or_else(|| to_sphere(self.eye, dir.z, TOP)) else {
            return Vec3::ZERO;
        };
        let (light, through) = self.march(dir, sun, far, 32);
        match floor {
            Some(_) => {
                let here = Vec3::Z * self.eye + dir * far;
                let up = here.normalize();
                light + through * self.ground_light(up.dot(sun))
            }
            None => light,
        }
    }

    /// What the ground sends back, the sun being so high over it: lit by the
    /// sun and by all the sky.
    fn ground_light(&self, c: f32) -> Vec3 {
        let sun = self.sun_at(GROUND, c) * c.max(0.0);
        let sky = self.sky_lux(c);
        Vec3::from(self.air.ground) / std::f32::consts::PI * (sun + sky)
    }

    /// How much light the whole sky gives level ground, the sun's height there
    /// being of sine `c`.
    pub fn sky_lux(&self, c: f32) -> Vec3 {
        between(&self.sky, SKY, 1, sun_place(c), 0.0)
    }

    /// That, added up: a few directions, each by its share of the hemisphere
    /// as level ground sees it.
    fn sky_on_ground(&self, c: f32) -> Vec3 {
        const RINGS: usize = 8;
        const ROUND: usize = 8;
        let sun = Vec3::new((1.0 - c * c).max(0.0).sqrt(), 0.0, c);
        let mut sum = Vec3::ZERO;
        for i in 0..RINGS * ROUND {
            let r = ((i / ROUND) as f32 + 0.5) / RINGS as f32;
            // From the sun's side round to the far one: both sides are alike.
            let turn = ((i % ROUND) as f32 + 0.5) / ROUND as f32 * std::f32::consts::PI;
            let flat = r.sqrt();
            let dir = Vec3::new(flat * turn.cos(), flat * turn.sin(), (1.0 - r).sqrt());
            let far = to_sphere(self.eye, dir.z, TOP).unwrap_or(0.0);
            sum += self.march(dir, sun, far, 16).0;
        }
        sum * std::f32::consts::PI / (RINGS * ROUND) as f32
    }

    /// The light the air adds along `far` kilometres of `dir`, and what part of
    /// what is behind gets through it.
    pub fn march(&self, dir: Vec3, sun: Vec3, far: f32, steps: usize) -> (Vec3, Vec3) {
        let c = dir.dot(sun).clamp(-1.0, 1.0);
        let (by_air, by_haze) = (rayleigh_phase(c), mie_phase(c, MIE_AHEAD));
        let (mut light, mut through) = (Vec3::ZERO, Vec3::ONE);
        for i in 0..steps {
            let (a, b) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
            let (a, b) = (a * a * far, b * b * far);
            let here = Vec3::Z * self.eye + dir * (0.5 * (a + b));
            let high = here.length();
            let m = self.medium(high);
            let past = (-m.takes * (b - a)).exp();
            let up = here.dot(sun) / high;
            let lit = self.sun_at(high, up);
            let once = (m.rayleigh * by_air + Vec3::splat(m.mie * by_haze)) * lit;
            let again = (m.rayleigh + Vec3::splat(m.mie)) * self.more_at(high, up);
            light += (once + again) * (Vec3::ONE - past) / m.takes.max(Vec3::splat(1e-9)) * through;
            through *= past;
        }
        (light, through)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(degrees: f32) -> Vec3 {
        let e = degrees.to_radians();
        Vec3::new(e.cos(), 0.0, e.sin())
    }

    fn lum(c: Vec3) -> f32 {
        c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
    }

    /// What the sky gives level ground, added up.
    fn sky_on_ground(sky: &Atmosphere, sun: Vec3) -> Vec3 {
        let mut sum = Vec3::ZERO;
        const N: usize = 48;
        for i in 0..N * N {
            let r = ((i / N) as f32 + 0.5) / N as f32;
            let turn = ((i % N) as f32 + 0.5) / N as f32 * std::f32::consts::TAU;
            let flat = r.sqrt();
            let dir = Vec3::new(flat * turn.cos(), flat * turn.sin(), (1.0 - r).sqrt());
            sum += sky.seen(dir, sun);
        }
        sum * std::f32::consts::PI / (N * N) as f32
    }

    #[test]
    fn a_clear_noon_has_the_light_a_meter_reads() {
        // A clear sky with the sun at sixty degrees: near a hundred thousand
        // lux square to the sun, and between ten and twenty from the sky.
        let sky = Atmosphere::new(Air::default());
        let sun = at(60.0);
        let direct = lum(sky.sunlight(sun)) * SUN_OUTSIDE;
        assert!((85_000.0..115_000.0).contains(&direct), "sun {direct}");
        let round = lum(sky_on_ground(&sky, sun)) * SUN_OUTSIDE;
        assert!((8_000.0..20_000.0).contains(&round), "sky {round}");
        let zenith = lum(sky.seen(Vec3::Z, at(40.0))) * SUN_OUTSIDE;
        assert!((1_500.0..6_000.0).contains(&zenith), "zenith {zenith}");
    }

    #[test]
    fn the_sky_is_blue_and_a_low_sun_red() {
        let sky = Atmosphere::new(Air::default());
        let up = sky.seen(Vec3::Z, at(50.0));
        assert!(up.z > 2.0 * up.x, "{up}");
        let (high, low) = (sky.sunlight(at(70.0)), sky.sunlight(at(3.0)));
        assert!(high.z / high.x > 0.7, "{high}");
        assert!(low.z / low.x < 0.2, "{low}");
        assert!(lum(low) < 0.35 * lum(high));
        assert_eq!(sky.sunlight(at(-5.0)), Vec3::ZERO, "it has set");
        // The rim toward a setting sun is warm, and the zenith still blue.
        let rim = sky.seen(at(2.0), at(1.0));
        let top = sky.seen(Vec3::Z, at(1.0));
        assert!(rim.x > rim.z, "{rim}");
        assert!(top.z > top.x, "{top}");
    }

    #[test]
    fn dusk_goes_over_into_night() {
        let sky = Atmosphere::new(Air::default());
        let mut held = f32::INFINITY;
        for degrees in [20.0, 5.0, 0.0, -4.0, -8.0, -12.0] {
            let now = lum(sky_on_ground(&sky, at(degrees)));
            assert!(now >= 0.0 && now < held, "{degrees}: {now} after {held}");
            held = now;
        }
        assert!(held * SUN_OUTSIDE < 1.0, "{}", held * SUN_OUTSIDE);
    }

    #[test]
    fn haze_whitens_the_rim_and_dims_the_sun() {
        let clear = Atmosphere::new(Air {
            haze: 0.3,
            ..Air::default()
        });
        let thick = Atmosphere::new(Air {
            haze: 6.0,
            ..Air::default()
        });
        let sun = at(40.0);
        assert!(lum(thick.sunlight(sun)) < 0.8 * lum(clear.sunlight(sun)));
        let grey = |c: Vec3| c.z / c.x;
        let aside = Vec3::new(0.0, 0.98, 0.2);
        assert!(grey(thick.seen(aside, sun)) < grey(clear.seen(aside, sun)));
    }

    #[test]
    fn what_the_ground_is_lit_by_is_what_the_sky_adds_up_to() {
        for (haze, off) in [(1.0, 0.15), (0.0, 0.1), (6.0, 0.2)] {
            let sky = Atmosphere::new(Air {
                haze,
                ..Air::default()
            });
            for degrees in [2.0f32, 10.0, 30.0, 60.0, 85.0] {
                let summed = lum(sky_on_ground(&sky, at(degrees)));
                let told = lum(sky.sky_lux(degrees.to_radians().sin()));
                assert!(
                    (told / summed - 1.0).abs() < off,
                    "haze {haze}, {degrees}: {told} for {summed}"
                );
            }
        }
    }
}
