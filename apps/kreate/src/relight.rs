//! The light mixer: each lamp of a finished picture made brighter, darker or
//! of another colour, without the picture being made again.
//!
//! The path tracer keeps the light of a picture apart by where it is from
//! ([`crate::stills::Passes::channels`]). What is shown is the finished
//! picture times how much more or less of it there is with the lamps as they
//! were mixed: untouched it is the picture itself, to the last pixel.

use std::sync::{mpsc, Arc};

use kreate_render::oidn;
use rayon::prelude::*;

use crate::stills::Passes;

/// Where some of a picture's light is from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// What is round the scene.
    World,
    /// What glows in it by its material.
    Glow,
    /// Lamps, by the names `light.mix` knows them by: a group's one, or a uid
    /// for each.
    Lamps(Vec<String>),
}

/// One of the mixer's channels.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub source: Source,
    /// What the lamp or the group is called; empty for one that is no lamp's.
    pub name: String,
}

/// How one channel is mixed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub on: bool,
    /// Brighter by so many stops.
    pub stops: f32,
    /// The colour of the gel over it, as a picker has it.
    pub gel: [f32; 3],
}

impl Default for Level {
    fn default() -> Self {
        Self {
            on: true,
            stops: 0.0,
            gel: [1.0; 3],
        }
    }
}

/// The least a gel lets through of any colour: what it took off altogether
/// could not be given back to the lamp.
const THROUGH: f32 = 0.001;

impl Level {
    /// How much of its light there is of what there was.
    fn part(&self) -> [f32; 3] {
        match self.on {
            true => self.gel.map(|c| through(c) * self.stops.exp2()),
            false => [0.0; 3],
        }
    }
}

fn through(gel: f32) -> f32 {
    kreate_math::srgb_to_linear(gel).clamp(THROUGH, 1.0)
}

/// The light of each channel with its noise taken away.
type Clean = Arc<Vec<Vec<[f32; 3]>>>;

/// The mixer of one picture.
pub struct Mixer {
    pub levels: Vec<Level>,
    /// The only one that is heard, as it were.
    pub solo: Option<usize>,
    /// What the scene's own lamps were already told.
    told: Vec<Level>,
    /// Which of the picture's channels have any light.
    pub live: Vec<usize>,
    clean: Option<Clean>,
    work: Option<mpsc::Receiver<Vec<Vec<[f32; 3]>>>>,
}

impl Mixer {
    /// For a picture whose light was kept apart: its channels are made ready
    /// aside, and `wake` is called when they are.
    pub fn of(passes: &Arc<Passes>, wake: impl FnOnce() + Send + 'static) -> Option<Self> {
        if passes.layers.lights.is_empty() {
            return None;
        }
        let live = live(passes);
        let (send, work) = mpsc::channel();
        let of = passes.clone();
        let started = std::thread::Builder::new()
            .name("light mixer".into())
            .spawn(move || {
                let _ = send.send(cleaned(&of));
                wake();
            });
        Some(Self {
            levels: vec![Level::default(); passes.layers.lights.len()],
            told: vec![Level::default(); passes.layers.lights.len()],
            solo: None,
            live,
            clean: None,
            work: started.is_ok().then_some(work),
        })
    }

    /// Takes in what was made ready; whether that just came.
    pub fn poll(&mut self) -> bool {
        let Some(work) = &self.work else {
            return false;
        };
        match work.try_recv() {
            Ok(clean) => {
                self.clean = Some(Arc::new(clean));
                self.work = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.work = None;
                false
            }
        }
    }

    pub fn ready(&self) -> bool {
        self.clean.is_some()
    }

    /// Whether the picture is as it was made.
    pub fn untouched(&self) -> bool {
        self.solo.is_none() && self.levels.iter().all(|l| *l == Level::default())
    }

    pub fn reset(&mut self) {
        self.solo = None;
        self.levels.fill(Level::default());
    }

    fn parts(&self) -> Vec<[f32; 3]> {
        (self.levels.iter().enumerate())
            .map(|(i, level)| match self.solo {
                Some(only) if only != i => [0.0; 3],
                // Alone it is on, whatever its switch says.
                Some(_) => Level { on: true, ..*level }.part(),
                None => level.part(),
            })
            .collect()
    }

    /// The picture as it is mixed: as `combined` is, scene-linear.
    pub fn mixed(&self, passes: &Passes) -> Option<Vec<[f32; 4]>> {
        let clean = self.clean.as_ref()?;
        Some(mixed(&passes.layers.combined, clean, &self.parts()))
    }

    /// What `light.mix` is to do for the scene to be as it is mixed; none
    /// where it already is.
    pub fn script(&self, passes: &Passes) -> Option<String> {
        let mut out = Vec::new();
        let levels = self.levels.iter().zip(&self.told);
        for (channel, (level, told)) in passes.channels.iter().zip(levels) {
            if level == told || (!level.on && !told.on) {
                continue;
            }
            // By how much more than what it was told before.
            let was = Level { on: true, ..*told }.part();
            let is = level.part();
            let more: [f32; 3] = std::array::from_fn(|c| is[c] / was[c]);
            let times = more.into_iter().fold(0.0, f32::max);
            let gel = more.map(|m| match times > 0.0 {
                true => (kreate_math::linear_to_srgb(m / times) * 255.0).round() as u8,
                false => 255,
            });
            let gel = match gel {
                [255, 255, 255] => String::new(),
                [r, g, b] => format!(" #{r:02x}{g:02x}{b:02x}"),
            };
            let who = match &channel.source {
                Source::World => vec!["World"],
                Source::Glow => vec!["Glow"],
                Source::Lamps(lamps) => lamps.iter().map(String::as_str).collect(),
            };
            out.extend(who.iter().map(|who| format!("{who} = {times:.4}{gel}")));
        }
        (!out.is_empty()).then(|| out.join("; "))
    }

    /// The scene was told.
    pub fn applied(&mut self) {
        for (told, level) in self.told.iter_mut().zip(&self.levels) {
            *told = match level.on {
                true => *level,
                // Hidden, and as bright as it was if it is shown again.
                false => Level { on: false, ..*told },
            };
        }
    }
}

/// The channels with any light in them worth a row.
fn live(passes: &Passes) -> Vec<usize> {
    let lights = &passes.layers.lights;
    let sums: Vec<f64> = (lights.par_iter())
        .map(|l| l.iter().flatten().map(|v| f64::from(*v)).sum())
        .collect();
    let all: f64 = sums.iter().sum();
    (0..lights.len())
        .filter(|i| sums[*i] > all * 1e-6)
        .collect()
}

fn mixed(combined: &[[f32; 4]], clean: &[Vec<[f32; 3]>], parts: &[[f32; 3]]) -> Vec<[f32; 4]> {
    (combined.par_iter().enumerate())
        .map(|(i, seen)| {
            let (mut was, mut is) = ([0.0f32; 3], [0.0f32; 3]);
            for (light, part) in clean.iter().zip(parts) {
                let Some(light) = light.get(i) else {
                    continue;
                };
                for c in 0..3 {
                    was[c] += light[c];
                    is[c] += light[c] * part[c];
                }
            }
            let mut out = *seen;
            for c in 0..3 {
                // Black that was made of nothing stays so.
                out[c] *= match was[c] > 1e-9 {
                    true => is[c] / was[c],
                    false => 1.0,
                };
            }
            out
        })
        .collect()
}

/// Each channel with its noise taken away: by Open Image Denoise, and by a
/// filter of our own where that is not installed.
fn cleaned(passes: &Passes) -> Vec<Vec<[f32; 3]>> {
    let p = &passes.layers;
    let guide = Guide::of(passes);
    let mut out = Vec::with_capacity(p.lights.len());
    for light in &p.lights {
        if light.iter().flatten().all(|v| *v <= 0.0) {
            out.push(Vec::new());
            continue;
        }
        let noisy = oidn::Noisy {
            width: p.width as usize,
            height: p.height as usize,
            color: light,
            albedo: &p.albedo,
            normal: &p.normal,
        };
        let mut clean = vec![[0.0f32; 3]; light.len()];
        let done = oidn::available()
            && matches!(
                oidn::denoise_unless(None, &noisy, oidn::Care::Finished, &mut clean),
                Ok(true)
            );
        out.push(match done {
            true => clean,
            false => guide.smooth(light),
        });
    }
    out
}

/// What tells one surface of a picture from another, for a filter that is not
/// to run over an edge.
pub(crate) struct Guide<'a> {
    width: usize,
    height: usize,
    normal: &'a [[f32; 3]],
    depth: &'a [f32],
    albedo: &'a [[f32; 3]],
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

impl<'a> Guide<'a> {
    pub fn of(passes: &'a Passes) -> Self {
        let p = &passes.layers;
        Self {
            width: p.width as usize,
            height: p.height as usize,
            normal: &p.normal,
            depth: &p.depth,
            albedo: &p.albedo,
        }
    }

    /// How alike two pixels' surfaces are, from nought to one.
    fn alike(&self, a: usize, b: usize, apart: f32) -> f32 {
        let mut w = 1.0;
        if let (Some(m), Some(n)) = (self.normal.get(a), self.normal.get(b)) {
            let dot = m[0] * n[0] + m[1] * n[1] + m[2] * n[2];
            // Nothing has no normal: it is like nothing else.
            let none = |n: &[f32; 3]| *n == [0.0; 3];
            w *= match (none(m), none(n)) {
                (true, true) => 1.0,
                (false, false) => dot.max(0.0).powi(32),
                _ => return 0.0,
            };
        }
        if let (Some(y), Some(z)) = (self.depth.get(a), self.depth.get(b)) {
            w *= (-(y - z).abs() / (0.004 * y.abs() * apart + 1e-4)).exp();
        }
        if let (Some(m), Some(n)) = (self.albedo.get(a), self.albedo.get(b)) {
            let d: f32 = (0..3).map(|c| (m[c] - n[c]).powi(2)).sum();
            w *= (-d / 0.02).exp();
        }
        w
    }

    /// `light` with its noise smoothed over each surface, in steps that go
    /// twice as far every time.
    pub fn smooth(&self, light: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let (w, h) = (self.width, self.height);
        if w == 0 || light.len() != w * h {
            return light.to_vec();
        }
        let near = |i: usize, step: usize| {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            (-1..=1isize).flat_map(move |dy| {
                (-1..=1isize).filter_map(move |dx| {
                    let (x, y) = (x + dx * step as isize, y + dy * step as isize);
                    let inside = x >= 0 && y >= 0 && x < w as isize && y < h as isize;
                    let kernel = [1.0, 0.5, 0.25][(dx.abs() + dy.abs()) as usize];
                    inside.then(|| (y as usize * w + x as usize, kernel))
                })
            })
        };
        // A speck no neighbour is half as bright as is noise.
        let mut now: Vec<[f32; 3]> = (0..light.len())
            .into_par_iter()
            .map(|i| {
                let around = near(i, 1).filter(|(j, _)| *j != i);
                let most = around.map(|(j, _)| luminance(light[j])).fold(0.0, f32::max);
                let l = luminance(light[i]);
                let cut = if l > most * 2.0 { most * 2.0 / l } else { 1.0 };
                light[i].map(|c| c * cut)
            })
            .collect();
        // How far a pixel's brightness goes up and down by the noise alone:
        // more than that is an edge of a shadow.
        let spread: Vec<f32> = (0..now.len())
            .into_par_iter()
            .map(|i| {
                let (mut sum, mut square, mut weight) = (0.0f32, 0.0f32, 0.0f32);
                for (j, _) in near(i, 1).chain(near(i, 2)) {
                    let l = luminance(now[j]);
                    let k = self.alike(i, j, 2.0).max(1e-6);
                    sum += l * k;
                    square += l * l * k;
                    weight += k;
                }
                let mean = sum / weight;
                (square / weight - mean * mean).max(0.0).sqrt() + mean * 1e-3
            })
            .collect();
        for turn in 0..4u32 {
            let step = 1usize << turn;
            let loose = 3.0 / f32::from(1u8 << turn);
            now = (0..now.len())
                .into_par_iter()
                .map(|i| {
                    let here = luminance(now[i]);
                    let (mut sum, mut weight) = ([0.0f32; 3], 0.0f32);
                    for (j, kernel) in near(i, step) {
                        let off = (luminance(now[j]) - here).abs();
                        let edge = (-off / (spread[i] * loose + 1e-12)).exp();
                        let k = match i == j {
                            true => kernel,
                            false => kernel * edge * self.alike(i, j, step as f32),
                        };
                        for c in 0..3 {
                            sum[c] += now[j][c] * k;
                        }
                        weight += k;
                    }
                    sum.map(|v| v / weight)
                })
                .collect();
        }
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_render::viewport::RenderPasses;

    /// A floor in two lights, the second on its right half alone.
    fn picture() -> Passes {
        let (w, h) = (32usize, 16usize);
        let n = w * h;
        let first = vec![[0.2f32, 0.1, 0.05]; n];
        let second: Vec<[f32; 3]> = (0..n)
            .map(|i| {
                if i % w >= w / 2 {
                    [0.3, 0.3, 0.6]
                } else {
                    [0.0; 3]
                }
            })
            .collect();
        let combined = (first.iter().zip(&second))
            .map(|(a, b)| [a[0] + b[0], a[1] + b[1], a[2] + b[2], 1.0])
            .collect();
        let lamp = |name: &str, uid: &str| Channel {
            source: Source::Lamps(vec![uid.into()]),
            name: name.into(),
        };
        let none = |source| Channel {
            source,
            name: String::new(),
        };
        Passes {
            layers: RenderPasses {
                width: w as u32,
                height: h as u32,
                combined,
                normal: vec![[0.0, 0.0, 1.0]; n],
                depth: vec![5.0; n],
                albedo: vec![[0.5; 3]; n],
                diffuse: Vec::new(),
                specular: Vec::new(),
                emission: Vec::new(),
                material_ids: Vec::new(),
                mesh_ids: Vec::new(),
                lights: vec![Vec::new(), Vec::new(), first, second],
            },
            objects: Vec::new(),
            materials: Vec::new(),
            channels: vec![
                none(Source::World),
                none(Source::Glow),
                lamp("Key", "7"),
                lamp("Fill", "9"),
            ],
            gain: [1.0; 3],
        }
    }

    fn mixer(passes: Passes) -> (Arc<Passes>, Mixer) {
        let passes = Arc::new(passes);
        let mut mixer = Mixer::of(&passes, || ()).expect("its light was kept apart");
        let clean = Guide::of(&passes);
        mixer.clean = Some(Arc::new(
            (passes.layers.lights.iter())
                .map(|l| {
                    if l.is_empty() {
                        Vec::new()
                    } else {
                        clean.smooth(l)
                    }
                })
                .collect(),
        ));
        (passes, mixer)
    }

    #[test]
    fn an_untouched_mix_is_the_picture() {
        let (passes, mixer) = mixer(picture());
        assert_eq!(mixer.live, [2, 3], "what has no light has no row");
        assert!(mixer.untouched() && mixer.script(&passes).is_none());
        let mixed = mixer.mixed(&passes).expect("ready");
        for (a, b) in mixed.iter().zip(&passes.layers.combined) {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5));
        }
    }

    #[test]
    fn a_lamp_is_turned_up_and_another_off() {
        let (passes, mut mixer) = mixer(picture());
        mixer.levels[2].stops = 1.0;
        mixer.levels[3].on = false;
        let mixed = mixer.mixed(&passes).expect("ready");
        // Away from the edge between them, which a filter may soften.
        for (i, m) in mixed
            .iter()
            .enumerate()
            .filter(|(i, _)| (i % 32).abs_diff(16) > 10)
        {
            for (c, want) in [0.4, 0.2, 0.1].into_iter().enumerate() {
                assert!((m[c] - want).abs() < 0.01, "{i}: {m:?}");
            }
        }
        assert_eq!(
            mixer.script(&passes).as_deref(),
            Some("7 = 2.0000; 9 = 0.0000")
        );
        // The scene is as bright now, and what is said next goes on from there.
        mixer.applied();
        assert_eq!(mixer.script(&passes), None);
        mixer.levels[2].stops = 2.0;
        mixer.levels[3].on = true;
        assert_eq!(
            mixer.script(&passes).as_deref(),
            Some("7 = 2.0000; 9 = 1.0000")
        );
        mixer.solo = Some(3);
        let alone = mixer.mixed(&passes).expect("ready");
        assert!(alone[2][0] < 0.01 && (alone[29][2] - 0.6).abs() < 0.02);
    }

    #[test]
    fn a_gel_is_told_as_it_is_picked() {
        let (passes, mut mixer) = mixer(picture());
        mixer.levels[2].gel = [1.0, 0.5, 0.0];
        assert_eq!(mixer.script(&passes).as_deref(), Some("7 = 1.0000 #ff8003"));
    }

    #[test]
    fn noise_goes_and_an_edge_stays() {
        let mut passes = picture();
        let (w, n) = (32usize, 32 * 16);
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let noisy: Vec<[f32; 3]> = (0..n)
            .map(|i| {
                let lit = if i % w >= w / 2 { 1.0 } else { 0.1 };
                [lit * (0.5 + random()); 3]
            })
            .collect();
        // One surface beside another.
        passes.layers.normal = (0..n)
            .map(|i| {
                if i % w >= w / 2 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                }
            })
            .collect();
        let clean = Guide::of(&passes).smooth(&noisy);
        let off = |of: &[[f32; 3]]| {
            let sum: f32 = (0..n)
                .map(|i| {
                    let want = if i % w >= w / 2 { 1.0 } else { 0.1 };
                    ((of[i][0] - want) / want).powi(2)
                })
                .sum();
            (sum / n as f32).sqrt()
        };
        assert!(
            off(&clean) < off(&noisy) * 0.45,
            "{} of {}",
            off(&clean),
            off(&noisy)
        );
    }
}
