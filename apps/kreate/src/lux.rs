//! How much light falls on what is in a picture, in lux: the map a lighting
//! designer lays over a room to see where it is too dark to read.
//!
//! What a matt surface sends back is its colour's part of what falls on it,
//! so the picture's diffuse light over the surface's colour is the light that
//! fell there, however dark the paint.

use rayon::prelude::*;

use crate::relight::Guide;
use crate::stills::Passes;

/// The lux on each pixel's surface, and what the colours reach from and to.
pub struct LuxMap {
    /// Not a number where that cannot be told: the sky, a mirror, what is
    /// black.
    pub lux: Vec<f32>,
    pub from: f32,
    pub to: f32,
}

/// What is under a gloss of the usual kind is so much darker than the
/// surface's colour is said to be.
const GLOSS: f32 = 0.04;

/// Of the light that falls there, what a surface has to send back for it to
/// be known how much that was.
const DARKEST: f32 = 0.02;

/// The colours, from dark to bright, evenly apart by times as much light.
const COLORS: [[u8; 3]; 7] = [
    [24, 20, 84],
    [32, 84, 200],
    [24, 170, 190],
    [60, 180, 75],
    [240, 220, 50],
    [235, 95, 35],
    [255, 235, 235],
];

/// The next of 1, 2, 5, 10 … at or over `v`, or at or under it.
fn round(v: f32, up: bool) -> f32 {
    let v = v.clamp(1e-3, 1e7);
    let ten = 10f32.powf(v.log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0].map(|s| s * ten);
    match up {
        true => steps.into_iter().find(|s| *s >= v * 0.999),
        false => steps.into_iter().rfind(|s| *s <= v * 1.001),
    }
    .unwrap_or(v)
}

impl LuxMap {
    /// Of a picture with its passes; none for one that was not traced.
    pub fn of(passes: &Passes) -> Option<Self> {
        let p = &passes.layers;
        let n = p.combined.len();
        if n == 0 || p.diffuse.len() != n || p.albedo.len() != n {
            return None;
        }
        let known = |i: usize| p.mesh_ids.get(i).is_none_or(|id| *id > 0);
        let clean = Guide::of(passes).smooth(&p.diffuse);
        // What the light was before the camera made a picture of it.
        let undone = passes.gain.map(|g| std::f32::consts::PI / g.max(1e-30));
        let lux: Vec<f32> = (0..n)
            .into_par_iter()
            .map(|i| {
                // By all three together: a red wall says little of the blue in
                // the light, and the eye asks for the green.
                let weigh = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                let paint = weigh(p.albedo[i]) - GLOSS;
                let back = weigh(std::array::from_fn(|c| clean[i][c] * undone[c]));
                match known(i) && paint > DARKEST && back > 0.0 {
                    true => back / paint,
                    false => f32::NAN,
                }
            })
            .collect();
        let mut sorted: Vec<f32> = lux.iter().copied().filter(|l| l.is_finite()).collect();
        if sorted.is_empty() {
            return None;
        }
        sorted.par_sort_unstable_by(f32::total_cmp);
        let at = |part: f32| sorted[((sorted.len() - 1) as f32 * part) as usize];
        let to = round(at(0.99), true);
        // At least ten times from end to end, and no more than ten thousand.
        let from = round(at(0.02), false).clamp(to * 1e-4, to * 0.1);
        Some(Self {
            lux,
            from: round(from, false),
            to,
        })
    }

    /// The colour of so many lux.
    pub fn color(&self, lux: f32) -> [u8; 3] {
        if !lux.is_finite() {
            return [40, 40, 40];
        }
        let t = (lux.max(1e-6) / self.from).ln() / (self.to / self.from).ln();
        let at = t.clamp(0.0, 1.0) * (COLORS.len() - 1) as f32;
        let i = (at as usize).min(COLORS.len() - 2);
        let part = at - i as f32;
        std::array::from_fn(|c| {
            let (a, b) = (f32::from(COLORS[i][c]), f32::from(COLORS[i + 1][c]));
            (a + (b - a) * part).round() as u8
        })
    }

    /// The amounts to write beside the colours, from the least.
    pub fn marks(&self) -> Vec<f32> {
        let mut out = vec![self.from];
        while let Some(last) = out.last().copied().filter(|l| *l < self.to * 0.999) {
            out.push(round(last * 1.01, true).min(self.to));
        }
        // Not so many that they stand on one another.
        let most = 9;
        while out.len() > most {
            let ends = out.len() - 1;
            out = (out.into_iter().enumerate())
                .filter(|(i, _)| i % 2 == 0 || *i == ends)
                .map(|(_, v)| v)
                .collect();
        }
        out
    }

    /// The mean over all of the picture that can be told.
    pub fn mean(&self) -> f32 {
        let (sum, count) = (self.lux.iter().filter(|l| l.is_finite()))
            .fold((0.0f64, 0u64), |(s, n), l| (s + f64::from(*l), n + 1));
        (sum / count.max(1) as f64) as f32
    }
}

/// So many lux as they are written.
pub fn written(lux: f32) -> String {
    match lux {
        l if l < 1.0 => format!("{l:.2} lx"),
        l if l < 10.0 => format!("{l:.1} lx"),
        l => format!("{l:.0} lx"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_rounded_as_people_count() {
        assert_eq!(round(430.0, true), 500.0);
        assert_eq!(round(430.0, false), 200.0);
        assert_eq!(round(1000.0, true), 1000.0);
        assert!((round(0.03, true) - 0.05).abs() < 1e-6);
    }

    #[test]
    fn the_colours_go_from_end_to_end() {
        let map = LuxMap {
            lux: vec![100.0, 300.0, f32::NAN],
            from: 10.0,
            to: 1000.0,
        };
        assert_eq!(map.color(1.0), COLORS[0]);
        assert_eq!(map.color(5000.0), COLORS[6]);
        assert_eq!(map.color(100.0), COLORS[3], "ten times each way");
        assert_eq!(map.marks(), [10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0]);
        assert!((map.mean() - 200.0).abs() < 1e-3);
    }
}
