//! Sound files, as one row of numbers.

use std::path::Path;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::TrackType;
use symphonia::core::io::MediaSourceStream;

/// How many numbers a second the network hears.
pub const RATE: u32 = 16_000;

/// The sound in the file at `path`, all of its channels as one, [`RATE`]
/// numbers a second from −1 to 1.
pub fn read(path: &Path) -> Result<Vec<f32>, String> {
    let (sound, rate) = decode(path)?;
    let sound = resample(&sound, rate, RATE);
    if sound.iter().all(|s| s.abs() < 1e-4) {
        return Err("there is nothing to hear in it".into());
    }
    Ok(sound)
}

fn decode(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read it: {e}"))?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    hint.with_extension(&ending);
    let unknown = |e: Error| -> String {
        format!("it is no sound file that can be read ({e}): save it as .wav, .mp3, .flac or .ogg")
    };
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, Default::default(), Default::default())
        .map_err(unknown)?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("there is no sound in it")?;
    let id = track.id;
    let codec = track.codec_params.as_ref().and_then(|c| c.audio());
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(
            codec.ok_or("there is no sound in it")?,
            &AudioDecoderOptions::default(),
        )
        .map_err(unknown)?;
    let (mut sound, mut rate): (Vec<f32>, u32) = (Vec::new(), 0);
    let mut heard: Vec<f32> = Vec::new();
    // A file that breaks off is as long as what can be read of it.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        let buffer = match decoder.decode(&packet) {
            Ok(buffer) => buffer,
            Err(Error::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let channels = buffer.num_planes().max(1);
        rate = buffer.spec().rate();
        buffer.copy_to_vec_interleaved(&mut heard);
        let one = |all: &[f32]| all.iter().sum::<f32>() / channels as f32;
        sound.extend(heard.chunks_exact(channels).map(one));
        if rate > 0 && sound.len() as f64 / f64::from(rate) > crate::LONGEST {
            return Err(format!(
                "it is over {:.0} minutes long: cut it into parts",
                crate::LONGEST / 60.0
            ));
        }
    }
    if sound.is_empty() || rate == 0 {
        return Err("there is no sound in it".into());
    }
    Ok((sound, rate))
}

/// The same sound with `to` numbers a second for `from`: each new one out of
/// the old round it, and nothing left that is too high for it.
fn resample(sound: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return sound.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    let cut = (1.0 / step).min(1.0);
    // Thirty-two waves of the highest tone to either side.
    let reach = 32.0 / cut;
    let count = (sound.len() as f64 / step).floor() as usize;
    (0..count)
        .map(|i| {
            let at = i as f64 * step;
            let first = (at - reach).ceil().max(0.0) as usize;
            let last = ((at + reach).floor() as usize).min(sound.len() - 1);
            let sum: f64 = (first..=last)
                .map(|j| {
                    let d = at - j as f64;
                    let x = std::f64::consts::PI * d * cut;
                    let wave = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    let fade = 0.5 + 0.5 * (std::f64::consts::PI * d / reach).cos();
                    f64::from(sound[j]) * wave * cut * fade
                })
                .sum();
            sum as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hertz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        let count = (seconds * f64::from(rate)) as usize;
        let wave = |i: usize| i as f64 / f64::from(rate) * hertz * std::f64::consts::TAU;
        (0..count).map(|i| wave(i).sin() as f32 * 0.5).collect()
    }

    /// A WAV of whole numbers, as every recorder writes.
    fn wav(channels: &[&[f32]], rate: u32) -> Vec<u8> {
        let count = channels.len() as u16;
        let mut data = Vec::new();
        for i in 0..channels[0].len() {
            for channel in channels {
                data.extend(((channel[i] * 32767.0) as i16).to_le_bytes());
            }
        }
        let mut out = b"RIFF".to_vec();
        out.extend((36 + data.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * u32::from(count) * 2).to_le_bytes());
        out.extend((count * 2).to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("kreate-voice-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_recording_is_heard_as_one_row() {
        let (left, none) = (tone(440.0, 44_100, 0.5), vec![0.0; 22_050]);
        let path = file("two.wav", &wav(&[&left, &none], 44_100));
        let heard = read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!((7_990..=8_000).contains(&heard.len()), "{}", heard.len());
        // Half of it, the other channel being silent; the ends are faded.
        let should = tone(440.0, RATE, 0.5);
        for (i, heard) in heard.iter().enumerate().take(7_900).skip(100) {
            assert!((heard - should[i] * 0.5).abs() < 2e-3, "{i}");
        }
    }

    #[test]
    fn what_is_too_high_is_not_heard_as_something_else() {
        let heard = resample(&tone(11_000.0, 48_000, 0.2), 48_000, RATE);
        let loud = heard[200..3_000].iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(loud < 1e-2, "{loud}");
    }

    #[test]
    fn what_is_no_sound_is_said() {
        let path = file("text.wav", b"nothing of the kind");
        let why = read(&path).unwrap_err();
        assert!(why.contains(".mp3"), "{why}");
        std::fs::remove_file(&path).unwrap();
        let quiet = file("quiet.wav", &wav(&[&[0.0; 4_000]], 8_000));
        assert!(read(&quiet).unwrap_err().contains("nothing to hear"));
        std::fs::remove_file(&quiet).unwrap();
        assert!(read(Path::new("no/such.wav")).is_err());
    }
}
