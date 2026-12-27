//! From where the points of a face are to how far its expressions are up.
//!
//! The network moves a face of its own, point by point. That face comes with
//! the fifty-two expressions as shapes, and what is looked for is how much of
//! each makes, together, what the network has it do: a sum of squares, each
//! amount from nought to one, with as few of them as will do and none far from
//! what it was a moment ago. It is solved one amount at a time, round and
//! round, from where the last moment left them.

use std::path::Path;

use serde_json::Value;

use crate::npz::Npz;
use crate::Face;

/// The numbers for a face's skin: 24,002 points.
pub const SKIN: usize = 72_006;
/// The moments in a second.
pub const PER_SECOND: f64 = 60.0;

/// The settings its makers give for a speaker, as the original reads them.
struct Tuning {
    values: Value,
    of: &'static str,
}

impl Tuning {
    fn open(kit: &Path, file: &str, of: &'static str) -> Result<Self, String> {
        let text = std::fs::read_to_string(kit.join(file));
        let text = text.map_err(|e| format!("cannot read the model's {file}: {e}"))?;
        let values: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
        Ok(Self { values, of })
    }

    fn number(&self, name: &str) -> Result<f64, String> {
        let number = self.values[self.of][name].as_f64();
        number.ok_or_else(|| format!("the model's settings have no {name}"))
    }

    fn row(&self, name: &str, count: usize) -> Result<Vec<f64>, String> {
        let row = self.values[self.of][name].as_array();
        let row: Option<Vec<f64>> = row.and_then(|r| r.iter().map(Value::as_f64).collect());
        row.filter(|r| r.len() == count)
            .ok_or_else(|| format!("the model's settings have no {count} of {name}"))
    }
}

/// A number that follows another with some delay, twice over.
struct Smooth {
    much: f32,
    states: Option<[Vec<f32>; 2]>,
}

impl Smooth {
    /// `half`: the seconds in which half of the way is made.
    fn new(half: f64) -> Self {
        let much = match half > 0.0 {
            true => 1.0 - 0.5f64.powf(1.0 / PER_SECOND / half),
            false => 1.0,
        };
        Self {
            much: much as f32,
            states: None,
        }
    }

    fn next(&mut self, to: &[f32]) -> &[f32] {
        let much = self.much;
        let [first, second] = self
            .states
            .get_or_insert_with(|| [to.to_vec(), to.to_vec()]);
        for ((a, b), to) in first.iter_mut().zip(second.iter_mut()).zip(to) {
            *a += (to - *a) * much;
            *b += (*a - *b) * much;
        }
        second
    }
}

pub struct Solver {
    names: Vec<String>,
    /// The numbers of the skin that are looked at: the front of the face.
    seen: Vec<usize>,
    /// How much of each is the lower face's.
    lower: Vec<f32>,
    /// What is added to each before anything else, and at the end.
    before: Vec<f32>,
    after: Vec<f32>,
    skin: f32,
    strength: [f32; 2],
    smooth: [Smooth; 2],
    sum: Sum,
    times: Vec<f64>,
    plus: Vec<f64>,
    glances: Vec<[f32; 2]>,
}

/// The sum of squares.
struct Sum {
    /// Which expressions are in it, of how many.
    active: Vec<usize>,
    count: usize,
    /// How far each moves each number.
    shapes: Vec<Vec<f32>>,
    /// Row after row.
    square: Vec<f64>,
    /// How much an amount holds to what it was.
    hold: f64,
    was: Vec<f64>,
}

impl Solver {
    /// For `speaker`, with the model's tables in `kit`.
    pub fn open(kit: &Path, speaker: &str) -> Result<Self, String> {
        let tuning = Tuning::open(kit, &format!("model_config_{speaker}.json"), "config")?;
        let solving = Tuning::open(
            kit,
            &format!("bs_skin_config_{speaker}.json"),
            "blendshape_params",
        )?;
        let mut data = Npz::open(&kit.join(format!("model_data_{speaker}.npz")))?;
        let mut shapes = Npz::open(&kit.join(format!("bs_skin_{speaker}.npz")))?;
        let points = [SKIN / 3, 3];
        let rest = data.numbers("neutral_skin", &points)?;
        let lips = data.numbers("lip_open_pose_delta", &points)?;
        let lids = data.numbers("eye_close_pose_delta", &points)?;
        let glances = data.numbers("saccade_rot_matrix", &[5000, 2])?;
        let neutral = shapes.numbers("neutral", &points)?;
        let mut names = shapes.array("poseNames")?.words()?;
        names.retain(|name| name != "neutral");
        let front = shapes.array("frontalMask")?.wholes()?;
        if front.iter().any(|point| *point >= SKIN / 3) {
            return Err("a damaged table: frontalMask".into());
        }
        let seen: Vec<usize> = front
            .iter()
            .flat_map(|p| [p * 3, p * 3 + 1, p * 3 + 2])
            .collect();
        let pick = |all: &[f32]| -> Vec<f32> { seen.iter().map(|i| all[*i]).collect() };

        // The lower face ends softly at a height, of the whole.
        let height = |i: usize| f64::from(rest[i / 3 * 3 + 1]);
        let heights = || (0..SKIN).step_by(3).map(height);
        let low = heights().fold(f64::INFINITY, f64::min);
        let high = heights().fold(f64::NEG_INFINITY, f64::max);
        let (level, soft) = (
            tuning.number("face_mask_level")?,
            tuning.number("face_mask_softness")?.max(1e-6),
        );
        let lower = |i: &usize| {
            let at = (height(*i) - low) / (high - low);
            (1.0 / (1.0 + (-(level - at) / soft).exp())) as f32
        };
        let (open_lids, open_lips) = (
            tuning.number("eyelid_open_offset")? as f32,
            tuning.number("lip_open_offset")? as f32,
        );
        let glance = tuning.number("saccade_strength")? as f32;

        let count = names.len();
        let on = solving.row("bsSolveActivePoses", count)?;
        let active: Vec<usize> = (0..count).filter(|i| on[*i] != 0.0).collect();
        let shapes = active
            .iter()
            .map(|i| Ok(pick(&shapes.numbers(&names[*i], &points)?)))
            .collect::<Result<Vec<Vec<f32>>, String>>()?;
        // The weights are for a face of one size.
        let axes = [0, 1, 2].map(|axis| {
            let along = || neutral.iter().skip(axis).step_by(3);
            let low = along().copied().fold(f32::INFINITY, f32::min);
            let high = along().copied().fold(f32::NEG_INFINITY, f32::max);
            f64::from(high - low).powi(2)
        });
        let size = solving.number("templateBBSize")?;
        let scale = axes.iter().sum::<f64>() / (size * size);
        let few = solving.number("strengthL1regularization")?.powi(2) * 0.25 * scale;
        let small = solving.number("strengthL2regularization")? * 10.0 * scale;
        let hold = solving.number("strengthTemporalSmoothing")? * 100.0 * scale;
        let even = solving.number("strengthSymmetry")? * 10.0 * scale;
        // The left and the right of a pair have the same number.
        let pairs = solving.row("bsSolveSymmetryPoses", count)?;
        let sum = Sum::new(
            shapes,
            active,
            count,
            |i, j| {
                let paired = pairs[i] >= 0.0 && pairs[i] == pairs[j];
                let even = if paired { even } else { 0.0 };
                match i == j {
                    true => few + small + hold + even * pair_of(&pairs, &on, i),
                    false => few - even,
                }
            },
            hold,
        );
        Ok(Self {
            lower: seen.iter().map(lower).collect(),
            before: seen
                .iter()
                .map(|i| lips[*i] * open_lips - lids[*i] * open_lids)
                .collect(),
            after: seen.iter().map(|i| rest[*i] - neutral[*i]).collect(),
            skin: tuning.number("skin_strength")? as f32,
            strength: [
                tuning.number("lower_face_strength")? as f32,
                tuning.number("upper_face_strength")? as f32,
            ],
            smooth: [
                Smooth::new(tuning.number("lower_face_smoothing")?),
                Smooth::new(tuning.number("upper_face_smoothing")?),
            ],
            sum,
            times: solving.row("bsWeightMultipliers", count)?,
            plus: solving.row("bsWeightOffsets", count)?,
            glances: glances
                .as_chunks()
                .0
                .iter()
                .map(|[x, y]| [x * glance, y * glance])
                .collect(),
            names,
            seen,
        })
    }

    /// The expressions, in the order [`Solver::solve`] gives them.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Small turns of the eyes, moment by moment, which are never still.
    pub fn glances(&self) -> &[[f32; 2]] {
        &self.glances
    }

    /// How far each expression is up in the next moment, in which the network
    /// has moved the points of the skin by `moved`.
    pub fn solve(&mut self, moved: &[f32]) -> Vec<f32> {
        let raw: Vec<f32> = self
            .seen
            .iter()
            .zip(&self.before)
            .map(|(i, before)| moved[*i] * self.skin + before)
            .collect();
        let [low, up] = &mut self.smooth;
        let (low, up) = (low.next(&raw), up.next(&raw));
        let [strong_low, strong_up] = self.strength;
        let target: Vec<f32> = (0..raw.len())
            .map(|i| {
                let much = self.lower[i];
                low[i] * strong_low * much + up[i] * strong_up * (1.0 - much) + self.after[i]
            })
            .collect();
        let amounts = self.sum.solve(&target);
        let last = self.times.iter().zip(&self.plus);
        amounts
            .iter()
            .zip(last)
            .map(|(much, (times, plus))| (much * times + plus).clamp(0.0, 1.0) as f32)
            .collect()
    }
}

/// One, where both of the pair `i` is of are solved for.
fn pair_of(pairs: &[f64], on: &[f64], i: usize) -> f64 {
    let other = |j: usize| j != i && on[j] != 0.0 && pairs[j] >= 0.0 && pairs[j] == pairs[i];
    f64::from(u8::from((0..pairs.len()).any(other)))
}

impl Sum {
    /// `more`: what is added to the square for two expressions besides how
    /// alike they are.
    fn new(
        shapes: Vec<Vec<f32>>,
        active: Vec<usize>,
        count: usize,
        more: impl Fn(usize, usize) -> f64,
        hold: f64,
    ) -> Self {
        let n = active.len();
        let mut square = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..n {
                let alike: f64 = dot(&shapes[i], &shapes[j]);
                square[i * n + j] = alike + more(active[i], active[j]);
            }
        }
        Self {
            was: vec![0.0; n],
            active,
            count,
            shapes,
            square,
            hold,
        }
    }

    fn solve(&mut self, target: &[f32]) -> Vec<f64> {
        let n = self.active.len();
        let wanted: Vec<f64> = (0..n)
            .map(|i| dot(&self.shapes[i], target) + self.hold * self.was[i])
            .collect();
        for _ in 0..200 {
            let mut most = 0.0f64;
            for i in 0..n {
                let row = &self.square[i * n..][..n];
                if row[i] <= 0.0 {
                    continue;
                }
                let pull: f64 = row.iter().zip(&self.was).map(|(h, x)| h * x).sum();
                let next = (self.was[i] + (wanted[i] - pull) / row[i]).clamp(0.0, 1.0);
                most = most.max((next - self.was[i]).abs());
                self.was[i] = next;
            }
            if most < 1e-5 {
                break;
            }
        }
        let mut all = vec![0.0; self.count];
        for (i, much) in self.active.iter().zip(&self.was) {
            all[*i] = *much;
        }
        all
    }
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(a, b)| f64::from(a * b)).sum()
}

/// Lets the lips close as far as the jaw is open, and no further. The
/// network's own face has them a little apart where every other has them
/// closed, and is always closing them.
pub fn lips(face: &mut Face) {
    let find = |name: &str| face.names.iter().position(|known| known == name);
    let (Some(jaw), Some(close)) = (find("jawOpen"), find("mouthClose")) else {
        return;
    };
    for moment in face.values.chunks_exact_mut(face.names.len()) {
        moment[close] = moment[close].min(moment[jaw]);
    }
}

/// How far the eyes go, in degrees, with each of their expressions wholly up:
/// up, down, and to either side.
const FAR: [f32; 3] = [25.0, 30.0, 32.0];

/// Turns the eyes, by the expressions for it. `eyes` has how each is turned
/// in a moment, in degrees: the right one down and to its body's left, and
/// then the left one. Where they look on the whole is straight ahead: the
/// network's face looks a little past whoever it speaks to, and with one eye.
pub fn look(face: &mut Face, eyes: &[[f32; 4]], glances: &[[f32; 2]]) {
    let count = eyes.len().max(1) as f32;
    let middle = [0, 1, 2, 3].map(|i| eyes.iter().map(|e| e[i]).sum::<f32>() / count);
    let n = face.names.len();
    let mut set = |name: &str, moment: usize, much: f32| {
        if let Some(i) = face.names.iter().position(|known| known == name) {
            face.values[moment * n + i] = much.clamp(0.0, 1.0);
        }
    };
    for (moment, eye) in eyes.iter().enumerate() {
        let glance = match glances {
            [] => [0.0; 2],
            all => all[moment % all.len()],
        };
        for (at, side) in [(0, "Right"), (2, "Left")] {
            let down = eye[at] - middle[at] + glance[0];
            let left = eye[at + 1] - middle[at + 1] + glance[1];
            // Out is away from the nose.
            let out = if side == "Left" { left } else { -left };
            set(&format!("eyeLookUp{side}"), moment, -down / FAR[0]);
            set(&format!("eyeLookDown{side}"), moment, down / FAR[1]);
            set(&format!("eyeLookOut{side}"), moment, out / FAR[2]);
            set(&format!("eyeLookIn{side}"), moment, -out / FAR[2]);
        }
    }
}

/// Lets the eyes blink, every two to six seconds: shut in a fifteenth of a
/// second, and open again in twice that.
pub fn blink(face: &mut Face) {
    const SHUTS: f64 = 0.07;
    const OPENS: f64 = 0.16;
    let eyes: Vec<usize> = ["eyeBlinkLeft", "eyeBlinkRight"]
        .iter()
        .filter_map(|name| face.names.iter().position(|known| known == name))
        .collect();
    let n = face.names.len();
    let (mut at, mut turn) = (1.1, 0u32);
    for (moment, seconds) in face.seconds.iter().enumerate() {
        if *seconds > at + OPENS {
            // As if by chance, and the same every time.
            turn += 1;
            at += 2.2 + (f64::from(turn) * 0.618_034).fract() * 3.6;
        }
        let shut = match seconds - at {
            before if before < 0.0 => 1.0 + before / SHUTS,
            after => 1.0 - after / OPENS,
        };
        let shut = shut.clamp(0.0, 1.0);
        let shut = (shut * shut * (3.0 - 2.0 * shut)) as f32;
        for eye in &eyes {
            let lid = &mut face.values[moment * n + eye];
            *lid = lid.max(shut);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three shapes, two of them alike, and a target made of known amounts.
    #[test]
    fn the_amounts_are_found_again() {
        let shapes = vec![
            vec![1.0, 0.0, 0.0, 0.5],
            vec![0.0, 1.0, 0.2, 0.0],
            vec![0.0, 0.8, 1.0, 0.0],
        ];
        let made = |much: [f32; 3]| -> Vec<f32> {
            (0..4)
                .map(|i| (0..3).map(|s| shapes[s][i] * much[s]).sum())
                .collect()
        };
        let mut sum = Sum::new(shapes.clone(), vec![0, 1, 3], 4, |_, _| 0.0, 0.0);
        let found = sum.solve(&made([0.3, 0.9, 0.1]));
        for (found, should) in found.iter().zip([0.3, 0.9, 0.0, 0.1]) {
            assert!((found - should).abs() < 1e-3, "{found} {should}");
        }
        // Never more than all of one, nor less than none.
        let found = sum.solve(&made([1.7, -0.5, 0.0]));
        assert!((found[0] - 1.0).abs() < 1e-6 && found[1] == 0.0);
    }

    #[test]
    fn what_holds_gets_there_later() {
        let mut held = Sum::new(vec![vec![1.0]], vec![0], 1, |_, _| 1.0, 1.0);
        let first = held.solve(&[1.0])[0];
        let mut last = first;
        for _ in 0..30 {
            last = held.solve(&[1.0])[0];
        }
        assert!((first - 0.5).abs() < 1e-6 && last > 0.999, "{first} {last}");
        let mut smooth = Smooth::new(1.0 / PER_SECOND);
        assert_eq!(smooth.next(&[0.0]), [0.0]);
        assert_eq!(smooth.next(&[1.0]), [0.25]);
        assert_eq!(Smooth::new(0.0).next(&[3.0]), [3.0]);
    }

    fn still(names: &[&str], moments: usize) -> Face {
        Face {
            names: names.iter().map(|n| n.to_string()).collect(),
            seconds: (0..moments).map(|i| i as f64 / PER_SECOND).collect(),
            values: vec![0.0; names.len() * moments],
        }
    }

    #[test]
    fn both_eyes_look_the_same_way() {
        let mut face = still(&["eyeLookInRight", "eyeLookOutLeft", "eyeLookUpLeft"], 2);
        // From side to side round where they look on the whole.
        look(
            &mut face,
            &[[0.0, -10.0, 1.0, 0.0], [0.0, 6.0, -1.0, 16.0]],
            &[],
        );
        assert_eq!(face.values[..3], [0.0, 0.0, 0.0]);
        assert_eq!(face.values[3..], [0.25, 0.25, 0.04]);
    }

    #[test]
    fn lips_close_no_further_than_they_are_apart() {
        let mut face = still(&["mouthClose", "cheekPuff", "jawOpen"], 2);
        face.values = vec![0.6, 0.5, 0.2, 0.1, 0.5, 0.2];
        lips(&mut face);
        assert_eq!(face.values, [0.2, 0.5, 0.2, 0.1, 0.5, 0.2]);
    }

    #[test]
    fn eyes_blink_now_and_then() {
        let mut face = still(&["jawOpen", "eyeBlinkLeft", "eyeBlinkRight"], 1_800);
        blink(&mut face);
        let lids: Vec<f32> = face.values.iter().skip(1).step_by(3).copied().collect();
        let shut = |w: &[f32]| w[1] > 0.6 && w[1] >= w[0] && w[1] > w[2];
        let blinks = lids.windows(3).filter(|w| shut(w)).count();
        assert!((6..=12).contains(&blinks), "{blinks} in half a minute");
        assert!(lids.iter().filter(|l| **l > 0.0).count() < 200);
        assert!(face.values.iter().step_by(3).all(|jaw| *jaw == 0.0));
    }
}
