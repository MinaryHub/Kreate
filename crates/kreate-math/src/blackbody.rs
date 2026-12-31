//! The colour of a glowing body, by how hot it is.
//!
//! What a lamp's box says in kelvin. Planck's law weighed by the eye's three
//! responses, which Wyman, Sloan and Shirley ("Simple Analytic Approximations
//! to the CIE XYZ Color Matching Functions", 2013) give as sums of bells.

use crate::SceneRgb;

/// The coolest and the hottest told apart: a candle's wick and below, and the
/// bluest of skies and above, look the same.
pub const KELVIN: std::ops::RangeInclusive<f32> = 1000.0..=20_000.0;

/// A bell about `middle`, as wide as `left` before it and `right` after it.
fn bell(x: f64, middle: f64, left: f64, right: f64) -> f64 {
    let wide = if x < middle { left } else { right };
    let t = (x - middle) / wide;
    (-0.5 * t * t).exp()
}

/// The eye's responses to light of `nm` nanometres: CIE 1931's X, Y and Z.
fn responses(nm: f64) -> [f64; 3] {
    [
        1.056 * bell(nm, 599.8, 37.9, 31.0) + 0.362 * bell(nm, 442.0, 16.0, 26.7)
            - 0.065 * bell(nm, 501.1, 20.4, 26.2),
        0.821 * bell(nm, 568.8, 46.9, 40.5) + 0.286 * bell(nm, 530.9, 16.3, 31.1),
        1.217 * bell(nm, 437.0, 11.8, 36.0) + 0.681 * bell(nm, 459.0, 26.0, 13.8),
    ]
}

/// The tint of a body `kelvin` hot, of luminance one: a lamp of so many candela
/// is of as many whatever its colour is.
///
/// A hot red is outside what the working space's primaries can make; what it
/// lacks of blue is left out and the luminance made up.
pub fn blackbody(kelvin: f32) -> SceneRgb {
    let kelvin = if kelvin.is_finite() { kelvin } else { 6500.0 };
    let t = f64::from(kelvin.clamp(*KELVIN.start(), *KELVIN.end()));
    let mut xyz = [0.0f64; 3];
    let mut nm = 380.0;
    while nm <= 780.0 {
        // Planck's law, its constants before the bracket left out: h·c/k is
        // 14 387 769 nanometre kelvin.
        let glow = (nm / 560.0f64).powi(-5) / ((14_387_769.0 / (nm * t)).exp() - 1.0);
        for (sum, r) in xyz.iter_mut().zip(responses(nm)) {
            *sum += glow * r;
        }
        nm += 5.0;
    }
    let all = xyz[0] + xyz[1] + xyz[2];
    let c = SceneRgb::from_xyy((xyz[0] / all) as f32, (xyz[1] / all) as f32, 1.0);
    c.scaled(1.0 / c.luminance().max(1e-6))
}

/// The light a camera leaves as it is, in kelvin.
pub const DAYLIGHT: f32 = 6500.0;

/// What a camera's white balance goes by: below this a lamp has next to no blue
/// to be brought up to white.
const BALANCED: std::ops::RangeInclusive<f32> = 2000.0..=15_000.0;

/// What each channel is times for light `kelvin` warm to look white, and as
/// bright as it was.
pub fn white_balance(kelvin: f32) -> [f32; 3] {
    let kelvin = if kelvin.is_finite() { kelvin } else { DAYLIGHT };
    if kelvin == DAYLIGHT {
        return [1.0; 3];
    }
    let is = blackbody(kelvin.clamp(*BALANCED.start(), *BALANCED.end())).to_array();
    let white = blackbody(DAYLIGHT).to_array();
    std::array::from_fn(|c| white[c] / is[c].max(0.03))
}

/// How warm light of a colour is: the glowing body that is as blue beside its
/// red, whatever there is of green.
pub fn kelvin_of(light: SceneRgb) -> f32 {
    let [r, _, b] = light.to_array();
    if !(r.is_finite() && b.is_finite()) || r.max(b) <= 0.0 {
        return DAYLIGHT;
    }
    // Between the ends by one over the kelvin, which the eye sees in even
    // steps.
    let (mut warm, mut cold) = (1.0 / BALANCED.start(), 1.0 / BALANCED.end());
    for _ in 0..14 {
        let middle = (warm + cold) * 0.5;
        let body = blackbody(1.0 / middle);
        match b * body.r > r * body.b {
            true => warm = middle,
            false => cold = middle,
        }
    }
    2.0 / (warm + cold)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daylight_is_white_a_bulb_is_warm_and_a_clear_sky_is_blue() {
        let day = blackbody(6500.0);
        for c in [day.r, day.g, day.b] {
            assert!((c - 1.0).abs() < 0.06, "{day:?}");
        }
        let bulb = blackbody(2700.0);
        assert!(
            bulb.r > 1.5 && bulb.g < 1.0 && bulb.b < 0.35 && bulb.b > 0.05,
            "{bulb:?}"
        );
        let sky = blackbody(12_000.0);
        assert!(sky.b > 1.5 && sky.r < 0.85, "{sky:?}");
    }

    #[test]
    fn a_white_wall_is_white_in_any_light_it_is_balanced_for() {
        assert_eq!(white_balance(DAYLIGHT), [1.0; 3]);
        for kelvin in [2200.0, 2700.0, 3000.0, 4000.0, 5600.0, 9000.0] {
            let light = blackbody(kelvin);
            assert!((kelvin_of(light) / kelvin - 1.0).abs() < 0.005, "{kelvin}");
            let by = white_balance(kelvin);
            let wall = SceneRgb::new(light.r * by[0], light.g * by[1], light.b * by[2]);
            assert!((wall.luminance() - 1.0).abs() < 0.01, "{kelvin}: {wall:?}");
            for c in wall.to_array() {
                assert!((c - 1.0).abs() < 0.06, "{kelvin}: {wall:?}");
            }
        }
        // What is no lamp's colour at all is balanced for something still.
        for odd in [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [f32::NAN; 3]] {
            let kelvin = kelvin_of(SceneRgb::new(odd[0], odd[1], odd[2]));
            assert!((1999.0..=15_001.0).contains(&kelvin), "{odd:?}: {kelvin}");
            assert!(white_balance(kelvin).iter().all(|g| *g > 0.0 && *g < 40.0));
        }
    }

    #[test]
    fn whatever_its_colour_a_lamp_is_as_bright() {
        for kelvin in [500.0, 1000.0, 1900.0, 3200.0, 5600.0, 9000.0, 50_000.0] {
            let c = blackbody(kelvin);
            assert!((c.luminance() - 1.0).abs() < 1e-3, "{kelvin}: {c:?}");
            assert!(c.r >= 0.0 && c.g >= 0.0 && c.b >= 0.0);
        }
    }

    #[test]
    fn hotter_is_bluer_all_the_way() {
        let blue = |k: f32| {
            let c = blackbody(k);
            c.b / c.r
        };
        let mut held = blue(1800.0);
        for k in (20..200).map(|k| k as f32 * 100.0) {
            let now = blue(k);
            assert!(now >= held, "{k}: {now} after {held}");
            held = now;
        }
    }
}
