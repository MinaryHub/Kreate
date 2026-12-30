//! The scene's sounds, heard: read out of their files on a thread of their
//! own, shown as a wave on the timeline, played with its clock, and written
//! into the video.
//!
//! The clock is the application's: it steps the scene by the wall's time, and
//! the sound goes where it is. The loudspeaker's own clock runs a little
//! faster or slower than that one, and a slow picture lets the scene's fall
//! behind, so what is played is measured against the scene's frame each time
//! the device asks for more, and jumps to it when it is out by more than is
//! heard as the same moment.

use std::sync::mpsc::{self, TryRecvError};
use std::sync::Arc;

use kreate_scene::sound::Sound;
use kreate_scene::Document;
use kreate_ui::timeline::TimelineSound;

/// How many times a second the wave is measured.
const WAVE: f64 = 100.0;

/// A sound that is cut into, or off, comes and goes over this long, in
/// seconds: a wave that starts away from nought is heard as a click.
const EDGE: f64 = 0.003;

/// The rate the sound of a video is written at.
pub const FILM_RATE: u32 = 48_000;

/// A sound read out of its file.
pub struct Heard {
    rate: u32,
    samples: Vec<[i16; 2]>,
    /// How loud it is, [`WAVE`] times a second.
    loud: Vec<f32>,
}

impl Heard {
    pub fn read(sound: &Sound) -> Result<Self, String> {
        let read = kreate_voice::sound::open(sound.data.clone(), &sound.ending)?;
        Ok(Self::new(read.rate, read.samples))
    }

    fn new(rate: u32, samples: Vec<[i16; 2]>) -> Self {
        let every = (f64::from(rate) / WAVE).max(1.0);
        let count = (samples.len() as f64 / every).ceil() as usize;
        let loud = (0..count)
            .map(|i| {
                let from = (i as f64 * every) as usize;
                let to = ((i + 1) as f64 * every) as usize;
                let part = &samples[from.min(samples.len())..to.min(samples.len())];
                let most = part.iter().flatten().map(|v| v.unsigned_abs()).max();
                f32::from(most.unwrap_or(0)) / 32_768.0
            })
            .collect();
        Self {
            rate,
            samples,
            loud,
        }
    }

    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate)
    }

    /// The two channels `seconds` in, along a smooth curve through the four
    /// numbers round it: the device's rate is hardly ever the file's.
    fn at(&self, seconds: f64) -> [f32; 2] {
        let on = seconds * f64::from(self.rate);
        let first = on.floor();
        let t = (on - first) as f32;
        let read = |i: i64| -> [f32; 2] {
            let i = usize::try_from(first as i64 + i).ok();
            let one = i.and_then(|i| self.samples.get(i)).copied();
            one.unwrap_or_default().map(|v| f32::from(v) / 32_768.0)
        };
        let (a, b, c, d) = (read(-1), read(0), read(1), read(2));
        std::array::from_fn(|k| {
            let slope = 0.5 * (c[k] - a[k]);
            let next = 0.5 * (d[k] - b[k]);
            let rise = c[k] - b[k];
            let curve = 3.0 * rise - 2.0 * slope - next;
            let bend = slope + next - 2.0 * rise;
            b[k] + t * (slope + t * (curve + t * bend))
        })
    }

    /// How loud it is from one second of it to another.
    fn wave(&self, from: f64, to: f64) -> Vec<f32> {
        let last = self.loud.len();
        let from = ((from * WAVE).max(0.0) as usize).min(last);
        let to = ((to * WAVE).ceil().max(0.0) as usize).clamp(from, last);
        self.loud[from..to].to_vec()
    }
}

/// A sound where the scene has it.
#[derive(Clone)]
pub struct Track {
    heard: Arc<Heard>,
    sound: Sound,
}

impl Track {
    fn at(&self, frame: f64, fps: f64) -> [f32; 2] {
        let Some(at) = self.sound.at(frame, fps) else {
            return [0.0; 2];
        };
        let on = at - self.sound.skip.max(0.0);
        let mut much = self.sound.volume as f32;
        if self.sound.skip > 0.0 && on < EDGE {
            much *= (on / EDGE) as f32;
        }
        if let Some(left) = self.sound.length.map(|length| length - on) {
            much *= (left / EDGE).clamp(0.0, 1.0) as f32;
        }
        self.heard.at(at).map(|v| v * much)
    }
}

/// All that is heard at a frame, together.
fn together(tracks: &[Track], frame: f64, fps: f64) -> [f32; 2] {
    let mut out = [0.0; 2];
    for track in tracks {
        let one = track.at(frame, fps);
        out = [out[0] + one[0], out[1] + one[1]];
    }
    out
}

/// The document's sounds, read for a video. One that cannot be is told, by
/// name: a film that has gone silent is found out too late.
pub fn tracks_of(doc: &Document) -> Result<Vec<Track>, String> {
    let on = doc.sounds.iter().filter(|s| !s.mute && s.volume > 0.0);
    on.map(|sound| {
        let heard = Heard::read(sound).map_err(|why| {
            format!(
                "the sound \"{}\" cannot be read: {why}. Mute it or remove it to go on without it",
                sound.name
            )
        })?;
        Ok(Track {
            heard: Arc::new(heard),
            sound: sound.clone(),
        })
    })
    .collect()
}

/// What is heard along a video, handed out as it is asked for.
pub struct Reel {
    tracks: Vec<Track>,
    /// The scene's frame it starts at.
    first: f64,
    fps: f64,
    /// How many numbers a channel have been handed out.
    done: u64,
}

impl Reel {
    pub fn new(tracks: Vec<Track>, first: f64, fps: f64) -> Self {
        Self {
            tracks,
            first,
            fps,
            done: 0,
        }
    }

    /// The next of it, at [`FILM_RATE`].
    pub fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (left, right) in left.iter_mut().zip(right) {
            let seconds = self.done as f64 / f64::from(FILM_RATE);
            let heard = together(&self.tracks, self.first + seconds * self.fps, self.fps);
            [*left, *right] = heard.map(|v| v.clamp(-1.0, 1.0));
            self.done += 1;
        }
    }
}

enum State {
    Reading(mpsc::Receiver<Result<Heard, String>>),
    Heard(Arc<Heard>),
    /// It cannot be, and that has been said.
    Silent,
}

/// A file of the scene's, being read or read.
struct Read {
    data: Arc<Vec<u8>>,
    state: State,
}

/// The wave of one sound as the timeline has it, kept while it is the same.
struct Cut {
    data: Arc<Vec<u8>>,
    from: f64,
    to: f64,
    wave: Arc<Vec<f32>>,
}

/// What the application has of the scene's sounds.
#[derive(Default)]
pub struct Sounds {
    read: Vec<Read>,
    cuts: Vec<Cut>,
    #[cfg(not(target_os = "android"))]
    speaker: speaker::Speaker,
}

impl Sounds {
    /// Whether a file is being read still, and its wave is to come.
    pub fn reading(&self) -> bool {
        let mut all = self.read.iter();
        all.any(|r| matches!(r.state, State::Reading(_)))
    }

    /// Takes in what `doc` has, reading what is new, and gives what the
    /// timeline shows of it. What could not be read is put in `said`.
    pub fn follow(&mut self, doc: &Document, said: &mut Vec<String>) -> Vec<TimelineSound> {
        self.read
            .retain(|r| doc.sounds.iter().any(|s| Arc::ptr_eq(&s.data, &r.data)));
        for sound in &doc.sounds {
            if !self.read.iter().any(|r| Arc::ptr_eq(&r.data, &sound.data)) {
                self.read.push(Read {
                    data: sound.data.clone(),
                    state: read_aside(sound.clone()),
                });
            }
        }
        for read in &mut self.read {
            let State::Reading(news) = &read.state else {
                continue;
            };
            let news = match news.try_recv() {
                Ok(news) => news,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err("it was not read to the end".into()),
            };
            read.state = match news {
                Ok(heard) => State::Heard(Arc::new(heard)),
                Err(why) => {
                    let of = doc.sounds.iter().find(|s| Arc::ptr_eq(&s.data, &read.data));
                    let name = of.map_or("", |s| s.name.as_str());
                    said.push(format!("the sound \"{name}\" cannot be read: {why}"));
                    State::Silent
                }
            };
        }
        let before = std::mem::take(&mut self.cuts);
        let fps = doc.playback.fps;
        let mut out = Vec::with_capacity(doc.sounds.len());
        for sound in &doc.sounds {
            let skip = sound.skip.max(0.0);
            let heard = self.heard(sound);
            let most = heard.map_or(0.0, |h| (h.seconds() - skip).max(0.0));
            let length = match sound.length {
                Some(length) if heard.is_some() => length.min(most),
                Some(length) => length,
                None => most,
            };
            let wave = heard.map(|heard| {
                let same = |c: &&Cut| {
                    Arc::ptr_eq(&c.data, &sound.data) && c.from == skip && c.to == skip + length
                };
                match before.iter().find(same) {
                    Some(cut) => cut.wave.clone(),
                    None => Arc::new(heard.wave(skip, skip + length)),
                }
            });
            if let Some(wave) = &wave {
                self.cuts.push(Cut {
                    data: sound.data.clone(),
                    from: skip,
                    to: skip + length,
                    wave: wave.clone(),
                });
            }
            out.push(TimelineSound {
                name: sound.name.clone(),
                start: sound.start,
                end: sound.start + length * fps,
                wave: wave.unwrap_or_default(),
                mute: sound.mute,
            });
        }
        out
    }

    fn heard(&self, sound: &Sound) -> Option<&Arc<Heard>> {
        let read = self
            .read
            .iter()
            .find(|r| Arc::ptr_eq(&r.data, &sound.data))?;
        match &read.state {
            State::Heard(heard) => Some(heard),
            _ => None,
        }
    }

    /// Those that are read and not muted.
    fn tracks(&self, doc: &Document) -> Vec<Track> {
        let on = doc.sounds.iter().filter(|s| !s.mute && s.volume > 0.0);
        on.filter_map(|sound| {
            Some(Track {
                heard: self.heard(sound)?.clone(),
                sound: sound.clone(),
            })
        })
        .collect()
    }

    /// Has the loudspeaker go with the clock: `since` is when the frame it is
    /// on was reached, while the scene plays.
    pub fn play(&mut self, doc: &Document, since: Option<std::time::Instant>) {
        #[cfg(not(target_os = "android"))]
        {
            let tracks = self.tracks(doc);
            self.speaker.follow(tracks, doc.playback, since);
        }
        #[cfg(target_os = "android")]
        let _ = (self.tracks(doc), since);
    }

    /// Lets a frame's worth be heard: the clock was put there by hand.
    pub fn touch(&mut self, doc: &Document) {
        #[cfg(not(target_os = "android"))]
        {
            let tracks = self.tracks(doc);
            self.speaker.touch(tracks, doc.playback);
        }
        #[cfg(target_os = "android")]
        let _ = self.tracks(doc);
    }
}

fn read_aside(sound: Sound) -> State {
    let (tell, news) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("sound".into())
        .spawn(move || {
            let _ = tell.send(Heard::read(&sound));
        });
    match started {
        Ok(_) => State::Reading(news),
        Err(_) => State::Silent,
    }
}

/// Where the loudspeaker is in the scene.
#[cfg_attr(target_os = "android", allow(dead_code))]
mod hand {
    use super::{together, Track};
    use kreate_scene::animation::Playback;

    /// Out by more than this, in seconds, is not the same moment any more: a
    /// voice twice as far from its lips is seen to be.
    const APART: f64 = 0.045;

    /// How long it comes and goes over, in seconds, where it is stopped or
    /// jumps.
    const EASE: f64 = 0.005;

    /// What it is to play.
    #[derive(Clone, Default)]
    pub struct Order {
        pub tracks: Vec<Track>,
        pub playback: Playback,
        pub playing: bool,
        /// Counts the times the clock was put somewhere by hand.
        pub touched: u64,
    }

    #[derive(Default)]
    pub struct Hand {
        frame: f64,
        gain: f32,
        touched: u64,
        /// How many numbers are left of what is heard of a touch.
        left: usize,
    }

    impl Hand {
        /// The next of what is heard, at `rate`: the scene's clock will be at
        /// `meant` as the first of it sounds.
        pub fn fill(&mut self, order: &Order, meant: f64, rate: f64, out: &mut [[f32; 2]]) {
            let p = &order.playback;
            let fps = p.fps.max(1e-3);
            let (start, end) = p.range();
            let (start, end) = (f64::from(start), f64::from(end) + 1.0);
            if order.playing {
                self.touched = order.touched;
                self.left = 0;
                // Round the loop's end, a little after is a little before.
                let apart = (self.frame - meant).abs();
                let apart = apart.min((end - start - apart).abs());
                if apart > APART * fps {
                    (self.frame, self.gain) = (meant, 0.0);
                }
            } else if self.touched != order.touched {
                self.touched = order.touched;
                (self.frame, self.gain) = (p.frame, 0.0);
                self.left = (rate * (1.0 / fps).max(0.08)) as usize;
            }
            let step = (1.0 / (EASE * rate)) as f32;
            for out in out {
                let on = order.playing || self.left > 0;
                self.left = self.left.saturating_sub(1);
                self.gain = match on {
                    true => (self.gain + step).min(1.0),
                    false => (self.gain - step).max(0.0),
                };
                if self.gain <= 0.0 {
                    *out = [0.0; 2];
                    continue;
                }
                let heard = together(&order.tracks, self.frame, fps);
                *out = heard.map(|v| (v * self.gain).clamp(-1.0, 1.0));
                self.frame += fps / rate;
                if order.playing && self.frame >= end {
                    self.frame -= end - start;
                }
            }
        }
    }
}

/// The device itself.
#[cfg(not(target_os = "android"))]
mod speaker {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use kreate_scene::animation::Playback;

    use super::hand::{Hand, Order};
    use super::Track;

    /// With nothing to play for this long the device is given back.
    const IDLE: Duration = Duration::from_secs(10);
    /// And one that would not open is not asked again for this long.
    const AGAIN: Duration = Duration::from_secs(5);

    #[derive(Default)]
    struct Shared {
        order: Order,
        /// When the scene's clock was on the order's frame.
        at: Option<Instant>,
    }

    struct Open {
        _stream: cpal::Stream,
        /// Set when the device has gone, unplugged or taken.
        lost: Arc<AtomicBool>,
    }

    #[derive(Default)]
    pub struct Speaker {
        shared: Arc<Mutex<Shared>>,
        open: Option<Open>,
        used: Option<Instant>,
        refused: Option<Instant>,
    }

    impl Speaker {
        pub fn follow(&mut self, tracks: Vec<Track>, playback: Playback, since: Option<Instant>) {
            let playing = since.is_some() && !tracks.is_empty();
            if !playing && self.open.is_none() {
                return;
            }
            self.put(|shared| {
                shared.order.playing = playing;
                shared.order.playback = playback;
                shared.order.tracks = tracks;
                shared.at = since;
            });
            self.keep(playing);
        }

        pub fn touch(&mut self, tracks: Vec<Track>, playback: Playback) {
            if tracks.is_empty() {
                return;
            }
            self.put(|shared| {
                shared.order.playback = playback;
                shared.order.tracks = tracks;
                shared.order.touched += 1;
            });
            self.keep(true);
        }

        fn put(&self, change: impl FnOnce(&mut Shared)) {
            let shared = self.shared.lock();
            change(&mut shared.unwrap_or_else(PoisonError::into_inner));
        }

        /// Opens the device when it is `wanted`, and lets it go when it has
        /// not been for a while.
        fn keep(&mut self, wanted: bool) {
            let now = Instant::now();
            if wanted {
                self.used = Some(now);
            }
            let lost = |open: &Open| open.lost.load(Ordering::Relaxed);
            let idle = self.used.is_none_or(|at| now.duration_since(at) > IDLE);
            if idle || self.open.as_ref().is_some_and(lost) {
                self.open = None;
            }
            let waits = |at: Instant| now.duration_since(at) < AGAIN;
            if !wanted || self.open.is_some() || self.refused.is_some_and(waits) {
                return;
            }
            match open(&self.shared) {
                Ok(open) => (self.open, self.refused) = (Some(open), None),
                Err(why) => {
                    tracing::warn!("no sound: {why}");
                    self.refused = Some(now);
                }
            }
        }
    }

    fn open(shared: &Arc<Mutex<Shared>>) -> Result<Open, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("there is nothing to play it on")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let format = config.sample_format();
        let config: cpal::StreamConfig = config.into();
        let lost = Arc::new(AtomicBool::new(false));
        let with = (shared.clone(), lost.clone());
        let stream = match format {
            SampleFormat::F32 => stream::<f32>(&device, config, with),
            SampleFormat::F64 => stream::<f64>(&device, config, with),
            SampleFormat::I16 => stream::<i16>(&device, config, with),
            SampleFormat::I24 => stream::<cpal::I24>(&device, config, with),
            SampleFormat::I32 => stream::<i32>(&device, config, with),
            SampleFormat::U8 => stream::<u8>(&device, config, with),
            SampleFormat::U16 => stream::<u16>(&device, config, with),
            other => return Err(format!("the device wants {other}")),
        };
        let stream = stream.map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Open {
            _stream: stream,
            lost,
        })
    }

    fn stream<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        (shared, lost): (Arc<Mutex<Shared>>, Arc<AtomicBool>),
    ) -> Result<cpal::Stream, cpal::Error> {
        let rate = f64::from(config.sample_rate);
        let channels = usize::from(config.channels).max(1);
        let mut hand = Hand::default();
        let mut heard: Vec<[f32; 2]> = Vec::new();
        let play = move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            heard.resize(data.len() / channels, [0.0; 2]);
            let time = info.timestamp();
            // Not later than anybody would believe: some devices do not know.
            let wait = time.playback.duration_since(time.callback);
            let wait = wait.as_secs_f64().min(0.5);
            {
                let shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
                let p = &shared.order.playback;
                let gone = shared.at.map_or(0.0, |at| at.elapsed().as_secs_f64());
                hand.fill(&shared.order, p.advanced(gone + wait), rate, &mut heard);
            }
            for (out, heard) in data.chunks_mut(channels).zip(&heard) {
                match out {
                    [one] => *one = T::from_sample(0.5 * (heard[0] + heard[1])),
                    [left, right, rest @ ..] => {
                        *left = T::from_sample(heard[0]);
                        *right = T::from_sample(heard[1]);
                        rest.fill(T::EQUILIBRIUM);
                    }
                    [] => {}
                }
            }
        };
        let trouble = move |e: cpal::Error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            if !matches!(e.kind(), DeviceChanged | RealtimeDenied | Xrun) {
                lost.store(true, Ordering::Relaxed);
            }
        };
        device.build_output_stream(config, play, trouble, None)
    }
}

#[cfg(test)]
mod tests {
    use super::hand::{Hand, Order};
    use super::*;
    use kreate_scene::animation::Playback;

    /// A sound whose number says how far into it one is: a rising line.
    fn ramp(seconds: f64) -> Arc<Heard> {
        let count = (seconds * 8_000.0) as usize;
        let one = |i: usize| (i as f64 / 8_000.0 * 3_276.8) as i16;
        let samples = (0..count).map(|i| [one(i), -one(i)]).collect();
        Arc::new(Heard::new(8_000, samples))
    }

    fn track(sound: Sound) -> Track {
        Track {
            heard: ramp(5.0),
            sound,
        }
    }

    fn close(heard: f32, seconds: f64) {
        let should = seconds as f32 * 0.1;
        assert!((heard - should).abs() < 2e-3, "{heard} is not {should}");
    }

    #[test]
    fn a_sound_is_heard_where_the_scene_has_it() {
        let sound = Sound {
            start: 25.0,
            skip: 1.0,
            length: Some(2.0),
            ..Sound::default()
        };
        let tracks = [track(sound)];
        let at = |frame: f64| together(&tracks, frame, 24.0);
        assert_eq!(at(24.0), [0.0; 2]);
        close(at(37.0)[0], 1.5);
        close(-at(37.0)[1], 1.5);
        close(at(49.0)[0], 2.0);
        assert_eq!(at(73.5), [0.0; 2]);
        // Two are heard together.
        let two = [tracks[0].clone(), tracks[0].clone()];
        close(together(&two, 37.0, 24.0)[0], 3.0);
    }

    #[test]
    fn the_film_is_heard_from_its_first_frame() {
        let tracks = vec![track(Sound::default())];
        let mut reel = Reel::new(tracks, 25.0, 24.0);
        let (mut left, mut right) = (vec![0.0; 48_000], vec![0.0; 48_000]);
        reel.fill(&mut left, &mut right);
        close(left[0], 1.0);
        close(left[24_000], 1.5);
        reel.fill(&mut left, &mut right);
        close(left[0], 2.0);
        close(-right[24_000], 2.5);
    }

    #[test]
    fn the_loudspeaker_goes_with_the_clock() {
        let mut order = Order {
            tracks: vec![track(Sound::default())],
            playback: Playback {
                end: 48,
                ..Playback::default()
            },
            playing: true,
            touched: 0,
        };
        let mut hand = Hand::default();
        let mut out = vec![[0.0; 2]; 4_800];
        // A tenth of a second at 48 000 a second; it comes up from nothing.
        hand.fill(&order, 13.0, 48_000.0, &mut out);
        assert!(out[0][0] < 1e-3);
        close(out[2_400][0], 0.55);
        // A little out is let be, and goes on without a step.
        let last = out[4_799][0];
        hand.fill(&order, 15.4 + 0.5, 48_000.0, &mut out);
        assert!((out[0][0] - last).abs() < 1e-3);
        close(out[0][0], 0.6);
        // Far out, it goes where the clock is.
        hand.fill(&order, 40.0, 48_000.0, &mut out);
        close(out[2_400][0], 39.0 / 24.0 + 0.05);
        // Over the end it begins again, and is where the clock is.
        hand.fill(&order, 48.5, 48_000.0, &mut out);
        assert!(out[900][0] > 0.19 && out[4_700][0] < 0.02);
        // Stopped, it dies away and is silent.
        order.playing = false;
        hand.fill(&order, 1.0, 48_000.0, &mut out);
        assert_eq!(out[4_000], [0.0; 2]);
        // Touched, a moment of it is heard where the clock was put.
        order.touched = 1;
        order.playback.frame = 25.0;
        hand.fill(&order, 25.0, 48_000.0, &mut out);
        close(out[2_400][0], 1.05);
        hand.fill(&order, 25.0, 48_000.0, &mut out);
        assert_eq!(out[4_000], [0.0; 2]);
    }

    #[test]
    fn the_timeline_shows_what_is_heard_of_a_sound() {
        let sound = Sound {
            name: "Voice".into(),
            data: Arc::new(vec![1, 2, 3]),
            start: 10.0,
            skip: 1.0,
            ..Sound::default()
        };
        let mut doc = Document::new();
        doc.sounds.push(sound.clone());
        let mut sounds = Sounds::default();
        sounds.read.push(Read {
            data: sound.data.clone(),
            state: State::Heard(ramp(5.0)),
        });
        let shown = sounds.follow(&doc, &mut Vec::new());
        assert_eq!((shown[0].start, shown[0].end), (10.0, 10.0 + 4.0 * 24.0));
        assert_eq!(shown[0].wave.len(), 400);
        assert!((shown[0].wave[0] - 0.1).abs() < 2e-3);
        // The same wave is not measured again.
        let again = sounds.follow(&doc, &mut Vec::new());
        assert!(Arc::ptr_eq(&shown[0].wave, &again[0].wave));
        doc.sounds[0].length = Some(2.0);
        let cut = sounds.follow(&doc, &mut Vec::new());
        assert_eq!((cut[0].end, cut[0].wave.len()), (58.0, 200));
        // What is no sound is said, once.
        doc.sounds[0].data = Arc::new(vec![9; 100]);
        let mut said = Vec::new();
        while said.is_empty() {
            sounds.follow(&doc, &mut said);
            std::thread::yield_now();
        }
        assert!(said[0].contains("Voice"), "{said:?}");
        sounds.follow(&doc, &mut said);
        assert_eq!((said.len(), sounds.reading()), (1, false));
        assert!(tracks_of(&doc).is_err_and(|why| why.contains("Voice")));
    }
}
