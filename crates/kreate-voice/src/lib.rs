//! A face that talks, out of a voice.
//!
//! What a face does while it speaks is in the sound: NVIDIA's Audio2Face-3D
//! hears a second of it and says where every point of a face is, sixty times
//! in that second. Here the sound is read ([`sound`]), the network run over it
//! ([`net`]), and what comes of it told as how far each of the fifty-two
//! expressions phones know is up ([`solve`]) — which any face with those
//! expressions can do, Kreate's people among them.
//!
//! None of NVIDIA's is a part of Kreate. The network is three quarters of a
//! gigabyte and under a licence of its own, and is fetched, with the library
//! that runs it, by those who want it: [`kit`] says what there is to fetch and
//! where from, and whether it is there. Nothing here goes on the network, and
//! no voice leaves the computer.

pub mod kit;
#[cfg(not(target_os = "android"))]
mod net;
mod npz;
pub mod solve;
pub mod sound;

use std::path::Path;

/// The people the network has learnt from: whose way of speaking the face
/// has.
pub const SPEAKERS: [&str; 3] = ["Claire", "James", "Mark"];

/// The moods it knows, in the order it takes them.
pub const MOODS: [&str; 10] = [
    "amazement",
    "anger",
    "cheekiness",
    "disgust",
    "fear",
    "grief",
    "joy",
    "outofbreath",
    "pain",
    "sadness",
];

/// How a voice is to be made into a face.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    /// One of [`SPEAKERS`].
    pub speaker: String,
    /// One of [`MOODS`], or nothing for what is in the voice.
    pub mood: String,
    /// How much of the mood, to 1.
    pub much: f32,
    /// Whether the eyes blink now and then. The network leaves them open.
    pub blinks: bool,
}

impl Default for Wish {
    fn default() -> Self {
        Self {
            speaker: SPEAKERS[0].into(),
            mood: String::new(),
            much: 0.7,
            blinks: true,
        }
    }
}

/// A face's movement: how far each expression is up, moment by moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    pub names: Vec<String>,
    /// The moments, in seconds from where the voice begins.
    pub seconds: Vec<f64>,
    /// Expression by expression, moment after moment.
    pub values: Vec<f32>,
}

/// The longest voice taken: a quarter of an hour, some five minutes' work.
pub const LONGEST: f64 = 15.0 * 60.0;

/// The movement of the face that says what is in the sound file `voice`, with
/// what is installed in `kit`. How far it is goes to `progress`, to 1.
#[cfg(not(target_os = "android"))]
pub fn face_of(
    voice: &Path,
    kit: &Path,
    wish: &Wish,
    progress: &mut dyn FnMut(f64),
) -> Result<Face, String> {
    if let Some(missing) = kit::missing(kit).first() {
        return Err(format!("{} is not installed", missing.name));
    }
    let speaker = SPEAKERS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(wish.speaker.trim()))
        .ok_or_else(|| {
            format!(
                "nobody is called {:?}: {}",
                wish.speaker,
                SPEAKERS.join(", ")
            )
        })?;
    let mood = match wish.mood.trim() {
        "" => None,
        mood => Some(
            MOODS
                .iter()
                .position(|name| name.eq_ignore_ascii_case(mood))
                .ok_or_else(|| format!("{mood:?} is no mood: {}", MOODS.join(", ")))?,
        ),
    };
    let voice = sound::read(voice)?;
    let mut solver = solve::Solver::open(kit, SPEAKERS[speaker])?;
    let mut moods = [0.0; MOODS.len()];
    if let Some(mood) = mood {
        moods[mood] = wish.much.clamp(0.0, 1.0);
    }
    let mut face = Face {
        names: solver.names().to_vec(),
        ..Face::default()
    };
    let mut eyes: Vec<[f32; 4]> = Vec::new();
    net::run(kit, &voice, speaker, &moods, &mut |at, frame, done| {
        face.seconds.push(at);
        face.values.extend(solver.solve(frame.skin));
        eyes.push(frame.eyes);
        progress(done);
    })?;
    if face.seconds.is_empty() {
        return Err("there is nothing to hear in it".into());
    }
    solve::lips(&mut face);
    solve::look(&mut face, &eyes, solver.glances());
    if wish.blinks {
        solve::blink(&mut face);
    }
    Ok(face)
}

/// There is no library for it on Android.
#[cfg(target_os = "android")]
pub fn face_of(
    _voice: &Path,
    _kit: &Path,
    _wish: &Wish,
    _progress: &mut dyn FnMut(f64),
) -> Result<Face, String> {
    Err("a voice is made into a face on a computer, not on a tablet".into())
}
