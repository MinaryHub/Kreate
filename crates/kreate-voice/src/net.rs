//! The network, run over a voice a second at a time.
//!
//! It hears one second and tells of sixty moments in it, of which the middle
//! thirty are good: so each second begins half a second after the last, from
//! one before the voice begins. What it remembers of the seconds before goes
//! with it.

use std::path::Path;

use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;

use crate::solve::SKIN;
use crate::sound::RATE;
use crate::{kit, MOODS, SPEAKERS};

/// The numbers it hears at a time, and by how many it goes on.
const WINDOW: usize = 16_000;
const STRIDE: usize = 8_000;
/// The moments it tells of, and which of them are kept.
const MOMENTS: usize = 60;
const FIRST: usize = 15;
const KEPT: usize = 30;
/// The numbers it says of a moment: the skin, the tongue, the jaw and, last,
/// the eyes.
const SAID: usize = 88_831;
const EYES: usize = 4;
/// What it remembers.
const LATENT: [usize; 4] = [2, 2, 1, 256];

/// What is said of one moment.
pub struct Moment<'a> {
    pub skin: &'a [f32],
    /// How the right and the left eye are turned, in degrees.
    pub eyes: [f32; EYES],
}

/// Runs it over `voice`. Every moment goes to `each`, with when it is and how
/// much of the voice is done then.
pub fn run(
    dir: &Path,
    voice: &[f32],
    speaker: usize,
    moods: &[f32; MOODS.len()],
    each: &mut dyn FnMut(f64, &Moment<'_>, f64),
) -> Result<(), String> {
    let failed = |what: &str, e: &dyn std::fmt::Display| format!("{what}: {e}");
    let environment = ort::init_from(kit::library(dir))
        .map_err(|e| failed("ONNX Runtime does not start", &e))?
        .with_telemetry(false)
        .build()
        .map_err(|e| failed("ONNX Runtime does not start", &e))?;
    let load = || -> ort::Result<Session> {
        Session::builder(&environment)?
            .with_optimization_level(GraphOptimizationLevel::All)?
            .commit_from_file(dir.join(kit::NETWORK))
    };
    let mut session = load().map_err(|e| failed("the network does not load", &e))?;

    let mut who = [0.0f32; SPEAKERS.len()];
    who[speaker] = 1.0;
    let mood: Vec<f32> = (0..KEPT).flat_map(|_| moods.iter().copied()).collect();
    let mut latent = vec![0.0f32; LATENT.iter().product()];
    let noise = noise(3 * MOMENTS * SAID);
    let mut heard = vec![0.0f32; WINDOW];
    let rate = f64::from(RATE);
    // Until the moments kept of one are all past the end.
    let count = (voice.len() + WINDOW - WINDOW / 4).div_ceil(STRIDE);
    for window in 0..count {
        let start = (window * STRIDE) as isize - WINDOW as isize;
        for (i, heard) in heard.iter_mut().enumerate() {
            let at = usize::try_from(start + i as isize).ok();
            *heard = at.and_then(|at| voice.get(at)).copied().unwrap_or(0.0);
        }
        let mut step = || -> ort::Result<Vec<f32>> {
            let said = session.run(ort::inputs![
                "window" => TensorRef::from_array_view(([1, WINDOW], &*heard))?,
                "identity" => TensorRef::from_array_view(([1, who.len()], &who[..]))?,
                "emotion" => TensorRef::from_array_view(([1, KEPT, moods.len()], &*mood))?,
                "input_latents" => TensorRef::from_array_view((LATENT, &*latent))?,
                "noise" => TensorRef::from_array_view(([1, 3, MOMENTS, SAID], &*noise))?,
            ])?;
            let (_, all) = said["prediction"].try_extract_tensor::<f32>()?;
            let all = all.to_vec();
            let (_, next) = said["output_latents"].try_extract_tensor::<f32>()?;
            if next.len() == latent.len() {
                latent.copy_from_slice(next);
            }
            Ok(all)
        };
        let said = step().map_err(|e| failed("the network fails", &e))?;
        if said.len() != MOMENTS * SAID {
            return Err("it is another network than the one this is made for".into());
        }
        let done = (window + 1) as f64 / count as f64;
        for (i, said) in said
            .as_chunks::<SAID>()
            .0
            .iter()
            .skip(FIRST)
            .take(KEPT)
            .enumerate()
        {
            let at = start as f64 + (WINDOW / 4) as f64 + (i * STRIDE) as f64 / KEPT as f64;
            if at < 0.0 || at >= voice.len() as f64 {
                continue;
            }
            let eyes = &said[SAID - EYES..];
            let moment = Moment {
                skin: &said[..SKIN],
                eyes: [eyes[0], eyes[1], eyes[2], eyes[3]],
            };
            each(at / rate, &moment, done);
        }
    }
    Ok(())
}

/// The noise a movement is made out of: the same for every voice and every
/// second of it, so that the same voice gives the same face, and a face does
/// not jump from one second to the next.
fn noise(count: usize) -> Vec<f32> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut chance = || {
        // SplitMix64.
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut all = Vec::with_capacity(count + 1);
    while all.len() < count {
        // Two at a time, evenly round a circle and as far out as they fall.
        let far = (-2.0 * (1.0 - chance()).ln()).sqrt();
        let (sin, cos) = (chance() * std::f64::consts::TAU).sin_cos();
        all.push((far * cos) as f32);
        all.push((far * sin) as f32);
    }
    all.truncate(count);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_falls_as_noise_does() {
        let noise = noise(200_001);
        assert_eq!(noise.len(), 200_001);
        let n = noise.len() as f64;
        let mean = noise.iter().map(|x| f64::from(*x)).sum::<f64>() / n;
        let square = noise.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / n;
        assert!(
            mean.abs() < 0.01 && (square - 1.0).abs() < 0.02,
            "{mean} {square}"
        );
        let near = noise.iter().filter(|x| x.abs() < 1.0).count() as f64 / n;
        assert!((near - 0.6827).abs() < 0.005, "{near}");
    }
}
