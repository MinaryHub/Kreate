//! An animation written as one MP4 file: each rendered frame encoded as
//! H.264 by Cisco's OpenH264, built from its source, and the stream put in an
//! MP4 container — what every player and every site takes.
//!
//! The frames arrive as the display's RGBA, one at a time, as the render job
//! finishes each; the file is complete when [`Video::finish`] writes its
//! index. A render stopped part way still finishes what it has.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode,
};
use openh264::formats::{RgbaSliceU8, YUVBuffer};
use openh264::OpenH264API;

use crate::sounds::{Reel, FILM_RATE};

/// The units the file counts time in: a common multiple of the usual rates,
/// so 24, 25, 30 and 60 frames a second are whole ticks.
const TIMESCALE: u32 = 6000;

/// Bits a second of the sound, for the two channels.
const SOUND_BITS: u32 = 192_000;

/// What is heard along the video, as AAC.
struct Track {
    reel: Reel,
    encoder: ruaac::AacEncoder,
    /// Two channels of one packet, the left before the right.
    pcm: Vec<f32>,
    /// Those made and not written yet, the encoder being ahead of itself.
    made: VecDeque<Vec<u8>>,
    /// How many packets are only the encoder getting under way. They are left
    /// out, so that what is heard is at its frame in a player that does not
    /// know of them.
    lead: usize,
    written: u64,
}

impl Track {
    fn new(reel: Reel) -> Result<Self, String> {
        let options = ruaac::EncoderOptions::new(FILM_RATE, 2).bitrate(SOUND_BITS);
        let encoder = ruaac::AacEncoder::new(&options)
            .map_err(|e| format!("the sound encoder would not start: {e}"))?;
        let packet = encoder.frame_length();
        Ok(Self {
            reel,
            pcm: vec![0.0; 2 * packet],
            made: VecDeque::new(),
            lead: encoder.priming().div_ceil(packet),
            written: 0,
            encoder,
        })
    }

    /// How many numbers of a channel are in a packet.
    fn packet(&self) -> usize {
        self.pcm.len() / 2
    }

    /// The next packet.
    fn next(&mut self) -> Result<Vec<u8>, String> {
        loop {
            if let Some(packet) = self.made.pop_front() {
                if self.lead == 0 {
                    return Ok(packet);
                }
                self.lead -= 1;
                continue;
            }
            let packet = self.packet();
            let (left, right) = self.pcm.split_at_mut(packet);
            self.reel.fill(left, right);
            let mut packet = Vec::new();
            let made = self.encoder.encode(&self.pcm, &mut packet);
            if made.map_err(|e| format!("the sound would not encode: {e}"))? {
                self.made.push_back(packet);
            }
        }
    }
}

/// An MP4 being written.
pub struct Video {
    path: PathBuf,
    encoder: Encoder,
    /// The container, opened once the first frame gives the stream's
    /// parameter sets.
    writer: Option<mp4::Mp4Writer<BufWriter<File>>>,
    /// The size frames are encoded at: the picture's, made even, as 4:2:0
    /// chroma needs.
    width: u32,
    height: u32,
    /// Ticks a frame lasts.
    duration: u32,
    frames: u64,
    sound: Option<Track>,
}

impl Video {
    /// Starts a video of `width` by `height` frames at `fps`, to be written
    /// at `path`.
    /// `quality` is 0 for a small file, 1 balanced, 2 high.
    pub fn new(
        path: &Path,
        width: u32,
        height: u32,
        fps: f64,
        quality: u32,
    ) -> Result<Self, String> {
        let (width, height) = (width & !1, height & !1);
        if width < 16 || height < 16 {
            return Err(format!("{width} by {height} is too small for a video"));
        }
        let fps = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            24.0
        };
        // Bits per pixel per frame: a sixth of one keeps a render's detail,
        // which is a high-quality H.264 rate; a twentieth is a small file.
        let per_pixel = match quality {
            0 => 0.05,
            1 => 0.1,
            _ => 0.18,
        };
        let bits = (width as f64 * height as f64 * fps * per_pixel).clamp(0.5e6, 80.0e6) as u32;
        let config = EncoderConfig::new()
            .rate_control_mode(RateControlMode::Quality)
            .bitrate(BitRate::from_bps(bits))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            // A key frame each two seconds, so a player can seek.
            .intra_frame_period(IntraFramePeriod::from_num_frames((fps * 2.0).round() as u32))
            .skip_frames(false);
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|e| format!("the H.264 encoder would not start: {e}"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        Ok(Self {
            path: path.to_path_buf(),
            encoder,
            writer: None,
            width,
            height,
            duration: (TIMESCALE as f64 / fps).round().max(1.0) as u32,
            frames: 0,
            sound: None,
        })
    }

    /// Gives it what is heard along it. Before its first frame.
    pub fn hear(&mut self, reel: Reel) -> Result<(), String> {
        self.sound = Some(Track::new(reel)?);
        Ok(())
    }

    /// Where the video is written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How many frames are in it so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Adds one frame, `rgba` of `width` by `height` pixels: cropped to the
    /// video's even size if it is a pixel larger.
    pub fn push(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
        if width < self.width || height < self.height || rgba.len() < (width * height * 4) as usize
        {
            return Err(format!(
                "a frame of {width} by {height} does not fill a {} by {} video",
                self.width, self.height
            ));
        }
        let cropped;
        let pixels = if width == self.width && height == self.height {
            rgba
        } else {
            let row = (width * 4) as usize;
            let keep = (self.width * 4) as usize;
            cropped = (0..self.height as usize)
                .flat_map(|y| rgba[y * row..y * row + keep].iter().copied())
                .collect::<Vec<u8>>();
            &cropped
        };
        let yuv = YUVBuffer::from_rgb_source(RgbaSliceU8::new(
            pixels,
            (self.width as usize, self.height as usize),
        ));
        let stream = self
            .encoder
            .encode(&yuv)
            .map_err(|e| format!("a frame would not encode: {e}"))?;
        let key = matches!(stream.frame_type(), FrameType::IDR | FrameType::I);
        // The NAL units, split from their start codes: the parameter sets go
        // in the container's header, the rest in the frame's sample with a
        // length before each, as MP4 keeps them.
        let mut sps = None;
        let mut pps = None;
        let mut sample = Vec::new();
        for l in 0..stream.num_layers() {
            let Some(layer) = stream.layer(l) else {
                continue;
            };
            for n in 0..layer.nal_count() {
                let Some(unit) = layer.nal_unit(n) else {
                    continue;
                };
                let body = strip_start_code(unit);
                let Some(&head) = body.first() else {
                    continue;
                };
                match head & 0x1f {
                    7 => sps = Some(body.to_vec()),
                    8 => pps = Some(body.to_vec()),
                    _ => {
                        sample.extend_from_slice(&(body.len() as u32).to_be_bytes());
                        sample.extend_from_slice(body);
                    }
                }
            }
        }
        if self.writer.is_none() {
            let (Some(sps), Some(pps)) = (sps, pps) else {
                return Err("the encoder's first frame had no parameter sets".into());
            };
            self.writer = Some(self.open(sps, pps)?);
        }
        if sample.is_empty() {
            // A skipped frame: nothing to write, and the time it would have
            // held goes to the frame before.
            return Ok(());
        }
        let writer = self.writer.as_mut().expect("opened above");
        writer
            .write_sample(
                1,
                &mp4::Mp4Sample {
                    start_time: self.frames * self.duration as u64,
                    duration: self.duration,
                    rendering_offset: 0,
                    is_sync: key,
                    bytes: bytes::Bytes::from(sample),
                },
            )
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.frames += 1;
        self.sound_up_to_here()
    }

    /// Writes what is heard until the end of the last frame, beside it in the
    /// file: a player reads the two together.
    fn sound_up_to_here(&mut self) -> Result<(), String> {
        let (Some(sound), Some(writer)) = (&mut self.sound, &mut self.writer) else {
            return Ok(());
        };
        let here = self.frames * u64::from(self.duration) * u64::from(FILM_RATE);
        let here = here / u64::from(TIMESCALE);
        let packet = sound.packet() as u64;
        while sound.written * packet < here {
            let sample = mp4::Mp4Sample {
                start_time: sound.written * packet,
                duration: packet as u32,
                rendering_offset: 0,
                is_sync: true,
                bytes: bytes::Bytes::from(sound.next()?),
            };
            writer
                .write_sample(2, &sample)
                .map_err(|e| format!("{}: {e}", self.path.display()))?;
            sound.written += 1;
        }
        Ok(())
    }

    fn open(&self, sps: Vec<u8>, pps: Vec<u8>) -> Result<mp4::Mp4Writer<BufWriter<File>>, String> {
        let mut how = File::options();
        how.read(true).write(true).create(true).truncate(true);
        let file = how
            .open(&self.path)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        let config = mp4::Mp4Config {
            major_brand: str::parse("isom").expect("a four-character code"),
            minor_version: 512,
            compatible_brands: ["isom", "iso2", "avc1", "mp41"]
                .iter()
                .map(|b| str::parse(b).expect("a four-character code"))
                .collect(),
            timescale: TIMESCALE,
        };
        let mut writer = mp4::Mp4Writer::write_start(BufWriter::new(file), &config)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        writer
            .add_track(&mp4::TrackConfig {
                track_type: mp4::TrackType::Video,
                timescale: TIMESCALE,
                language: "und".to_string(),
                media_conf: mp4::MediaConfig::AvcConfig(mp4::AvcConfig {
                    width: self.width as u16,
                    height: self.height as u16,
                    seq_param_set: sps,
                    pic_param_set: pps,
                }),
            })
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        if self.sound.is_some() {
            writer
                .add_track(&mp4::TrackConfig {
                    track_type: mp4::TrackType::Audio,
                    timescale: FILM_RATE,
                    language: "und".to_string(),
                    media_conf: mp4::MediaConfig::AacConfig(mp4::AacConfig {
                        bitrate: SOUND_BITS,
                        profile: mp4::AudioObjectType::AacLowComplexity,
                        freq_index: mp4::SampleFreqIndex::Freq48000,
                        chan_conf: mp4::ChannelConfig::Stereo,
                    }),
                })
                .map_err(|e| format!("{}: {e}", self.path.display()))?;
        }
        Ok(writer)
    }

    /// Writes the file's index, which is what makes it playable. Returns how
    /// many frames it holds.
    pub fn finish(mut self) -> Result<u64, String> {
        let Some(mut writer) = self.writer.take() else {
            return Ok(0);
        };
        writer
            .write_end()
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        if self.sound.is_some() {
            let mut file = writer.into_writer();
            file.flush()
                .and_then(|()| mend_sound_header(file.get_mut()))
                .map_err(|e| format!("{}: {e}", self.path.display()))?;
        }
        Ok(self.frames)
    }
}

/// Puts right what the container's writer gets wrong of the sound's header:
/// its last part says that it is nothing long, and is a byte long, and the
/// byte is not the one an MP4 has. Some players look no further.
fn mend_sound_header(file: &mut (impl Read + Write + Seek)) -> std::io::Result<()> {
    // The parts of the file, one after the other, until its index.
    let mut at = 0;
    loop {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 16];
        file.read_exact(&mut head[..8])?;
        let short = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let long = match short {
            1 => {
                file.read_exact(&mut head[8..])?;
                u64::from_be_bytes(std::array::from_fn(|i| head[8 + i]))
            }
            short => u64::from(short),
        };
        if &head[4..8] == b"moov" {
            break;
        }
        at += long.max(8);
    }
    file.seek(SeekFrom::Start(at))?;
    let mut index = Vec::new();
    file.read_to_end(&mut index)?;
    // After the two bytes that say what the sound is: AAC, at 48 000, stereo.
    const WRONG: [u8; 7] = [0x05, 0x02, 0x11, 0x90, 0x06, 0x00, 0x00];
    if let Some(found) = index.windows(WRONG.len()).position(|w| w == WRONG) {
        file.seek(SeekFrom::Start(at + found as u64 + 5))?;
        file.write_all(&[0x01, 0x02])?;
        file.flush()?;
    }
    Ok(())
}

/// A NAL unit without the Annex B start code the encoder puts before it.
fn strip_start_code(unit: &[u8]) -> &[u8] {
    if unit.starts_with(&[0, 0, 0, 1]) {
        &unit[4..]
    } else if unit.starts_with(&[0, 0, 1]) {
        &unit[3..]
    } else {
        unit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_frames_make_a_playable_mp4() {
        let dir = std::env::temp_dir().join(format!("kreate-video-{}", std::process::id()));
        let path = dir.join("test.mp4");
        let (w, h) = (64u32, 48u32);
        let mut video = Video::new(&path, w, h, 24.0, 2).expect("starts");
        for f in 0..12u32 {
            let rgba: Vec<u8> = (0..w * h)
                .flat_map(|i| {
                    let x = i % w;
                    [((x * 4 + f * 8) % 256) as u8, 80, 160, 255]
                })
                .collect();
            video.push(&rgba, w, h).expect("encodes");
        }
        assert_eq!(video.finish().expect("finishes"), 12);
        // Read back: one video track of twelve samples, half a second long.
        let file = File::open(&path).unwrap();
        let size = file.metadata().unwrap().len();
        let reader = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size).unwrap();
        let track = reader.tracks().values().next().expect("a track");
        assert_eq!(track.sample_count(), 12);
        assert_eq!(track.width(), w as u16);
        assert!((reader.duration().as_secs_f64() - 0.5).abs() < 0.05);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_heard_is_in_it_at_its_frame() {
        use kreate_scene::sound::Sound;
        // A tone that begins half a second into the scene, one second in.
        let rate = 48_000u32;
        let tone = |i: u32| (f64::from(i) / 48_000.0 * 440.0 * std::f64::consts::TAU).sin();
        let samples = (0..rate).flat_map(|i| ((tone(i) * 16_000.0) as i16).to_le_bytes());
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + rate * 2).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend([16, 0, 0, 0, 1, 0, 1, 0]);
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * 2).to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend((rate * 2).to_le_bytes());
        wav.extend(samples);
        let mut doc = kreate_scene::Document::new();
        doc.sounds.push(Sound {
            data: std::sync::Arc::new(wav),
            ending: "wav".into(),
            start: 13.0,
            ..Sound::default()
        });
        let tracks = crate::sounds::tracks_of(&doc).expect("it can be read");
        let dir = std::env::temp_dir().join(format!("kreate-video-heard-{}", std::process::id()));
        let path = dir.join("heard.mp4");
        let mut video = Video::new(&path, 64, 48, 24.0, 0).expect("starts");
        video.hear(Reel::new(tracks, 1.0, 24.0)).expect("is heard");
        let rgba = vec![128u8; 64 * 48 * 4];
        for _ in 0..48 {
            video.push(&rgba, 64, 48).expect("encodes");
        }
        assert_eq!(video.finish().expect("finishes"), 48);
        let film = std::fs::read(&path).unwrap();
        // Read again by another's decoder.
        let heard = kreate_voice::sound::open(std::sync::Arc::new(film), "mp4").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(heard.rate, rate);
        let seconds = heard.samples.len() as f64 / 48_000.0;
        assert!((seconds - 2.0).abs() < 0.03, "{seconds}");
        let loud = |from: usize| {
            let part = &heard.samples[from..from + 480];
            part.iter().map(|s| s[0].unsigned_abs()).max().unwrap()
        };
        assert!(loud(22_000) < 700, "{}", loud(22_000));
        assert!((15_000..17_000).contains(&loud(24_300)), "{}", loud(24_300));
        assert!(loud(73_500) < 700, "{}", loud(73_500));
        for i in 30_000..60_000u32 {
            let should = tone(i - 24_000) * 16_000.0;
            let is = f64::from(heard.samples[i as usize][1]);
            assert!((should - is).abs() < 700.0, "{i}: {is} is not {should}");
        }
    }

    #[test]
    fn an_odd_size_is_cropped_to_even() {
        let dir = std::env::temp_dir().join(format!("kreate-video-odd-{}", std::process::id()));
        let path = dir.join("odd.mp4");
        let mut video = Video::new(&path, 65, 49, 30.0, 0).expect("starts");
        let rgba = vec![128u8; 65 * 49 * 4];
        video.push(&rgba, 65, 49).expect("encodes");
        assert_eq!(video.finish().expect("finishes"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
