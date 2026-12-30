//! Sounds laid on the timeline: the voice a face is keyed to, the music a
//! walk goes along with, the film's own sound when it is written.
//!
//! The file is kept whole, as it was, and saved with the scene: an MP3 beside
//! a scene is lost with the next move of a folder. What it sounds like is not
//! this crate's to know — playing it and drawing it are the application's.

use std::sync::Arc;

/// One sound, and when it is heard.
#[derive(Clone, PartialEq)]
pub struct Sound {
    pub name: String,
    /// The bytes of the file.
    pub data: Arc<Vec<u8>>,
    /// What the file's name ended in, `wav` or `mp3`: what kind it is.
    pub ending: String,
    /// The scene frame it begins at.
    pub start: f64,
    /// How much of its beginning is left out, in seconds.
    pub skip: f64,
    /// How long it is heard for, in seconds; `None` for all there is.
    pub length: Option<f64>,
    /// How loud: 1 is as it was recorded.
    pub volume: f64,
    pub mute: bool,
}

impl std::fmt::Debug for Sound {
    /// What it is made of is as long as it is, and one sound is told from
    /// another by less.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.data.hash(&mut hash);
        f.debug_struct("Sound")
            .field("name", &self.name)
            .field("data", &(self.data.len(), hash.finish()))
            .field("ending", &self.ending)
            .field("start", &self.start)
            .field("skip", &self.skip)
            .field("length", &self.length)
            .field("volume", &self.volume)
            .field("mute", &self.mute)
            .finish()
    }
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            name: String::new(),
            data: Arc::new(Vec::new()),
            ending: String::new(),
            start: 1.0,
            skip: 0.0,
            length: None,
            volume: 1.0,
            mute: false,
        }
    }
}

impl Sound {
    /// The loudest it can be made.
    pub const LOUDEST: f64 = 4.0;

    /// Where in the file, in seconds, it is at scene frame `frame`: `None`
    /// before it begins or after what is heard of it is over. The file may
    /// be shorter than that.
    pub fn at(&self, frame: f64, fps: f64) -> Option<f64> {
        let on = (frame - self.start) / fps.max(1e-6);
        if on < 0.0 || self.length.is_some_and(|length| on >= length) {
            return None;
        }
        Some(self.skip.max(0.0) + on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_is_heard_from_its_frame_on() {
        let s = Sound {
            start: 25.0,
            skip: 2.0,
            length: Some(1.0),
            ..Sound::default()
        };
        assert_eq!(s.at(24.0, 24.0), None);
        assert_eq!(s.at(25.0, 24.0), Some(2.0));
        assert_eq!(s.at(37.0, 24.0), Some(2.5));
        assert_eq!(s.at(49.0, 24.0), None);
    }
}
