//! References: a picture or a film stood in the scene to work from. A front
//! and a side to model to, a walk that was filmed to key along.
//!
//! It is an object with no geometry of its own — moved, turned, scaled and
//! hidden like any other — and is seen in the viewport and never in a render.
//! Like a sound's, its file is kept whole and saved with the scene. What is
//! on it is not this crate's to know: reading it and drawing it are the
//! application's.

use std::sync::Arc;

use kreate_math::DVec3;

/// How it is seen among the surfaces of the scene.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Depth {
    /// Where it stands: what is nearer hides it, and it hides nothing.
    #[default]
    InScene,
    /// Behind everything there is.
    Behind,
    /// Over everything there is.
    InFront,
}

impl Depth {
    pub const ALL: [Depth; 3] = [Depth::InScene, Depth::Behind, Depth::InFront];

    pub fn tag(self) -> &'static str {
        match self {
            Depth::InScene => "in_scene",
            Depth::Behind => "behind",
            Depth::InFront => "in_front",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.tag() == tag)
    }
}

#[derive(Clone, PartialEq)]
pub struct Reference {
    /// The bytes of the file.
    pub data: Arc<Vec<u8>>,
    /// What kind it is, as names of files end: `png`, `jpg`, `webp`, `mp4`.
    pub ending: String,
    /// Its size in pixels, the right way up.
    pub size: [u32; 2],
    /// How tall it stands, in metres. Its lower edge is on the object's
    /// origin.
    pub height: f64,
    /// How much of it is seen: 1 hides what is behind it.
    pub opacity: f64,
    pub depth: Depth,
    /// Seen only through the scene's camera, and filling its picture: what
    /// was filmed, to match.
    pub in_camera: bool,
    /// The scene frame a film begins at.
    pub start: f64,
    /// How much of a film's beginning is left out, in seconds.
    pub skip: f64,
    /// How fast a film runs: 1 is as it was filmed, 0.5 half as fast.
    pub speed: f64,
}

impl std::fmt::Debug for Reference {
    /// Its file is as long as a film is, and one is told from another by its
    /// two ends.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::hash::{Hash, Hasher};
        const END: usize = 1 << 16;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let len = self.data.len();
        self.data[..len.min(END)].hash(&mut hash);
        self.data[len.saturating_sub(END)..].hash(&mut hash);
        f.debug_struct("Reference")
            .field("data", &(len, hash.finish()))
            .field("ending", &self.ending)
            .field("size", &self.size)
            .field("height", &self.height)
            .field("opacity", &self.opacity)
            .field("depth", &self.depth)
            .field("in_camera", &self.in_camera)
            .field("start", &self.start)
            .field("skip", &self.skip)
            .field("speed", &self.speed)
            .finish()
    }
}

impl Default for Reference {
    fn default() -> Self {
        Self {
            data: Arc::new(Vec::new()),
            ending: String::new(),
            size: [1, 1],
            height: 2.0,
            opacity: 1.0,
            depth: Depth::InScene,
            in_camera: false,
            start: 1.0,
            skip: 0.0,
            speed: 1.0,
        }
    }
}

impl Reference {
    /// The fastest a film can be made to run, and the slowest is 0: held.
    pub const FASTEST: f64 = 100.0;
    /// What it can be made as tall as, in metres.
    pub const HEIGHTS: std::ops::RangeInclusive<f64> = 1e-4..=1e5;

    /// Whether it is a film, and not one picture.
    pub fn is_film(&self) -> bool {
        self.ending == "mp4"
    }

    /// How wide it is for its height.
    pub fn aspect(&self) -> f64 {
        f64::from(self.size[0].max(1)) / f64::from(self.size[1].max(1))
    }

    /// Where in a film, in seconds, it is at scene frame `frame`. Before it
    /// begins that is its first picture.
    pub fn at(&self, frame: f64, fps: f64) -> f64 {
        let on = (frame - self.start).max(0.0) / fps.max(1e-6);
        self.skip.max(0.0) + on * self.speed.max(0.0)
    }

    /// Its corners in the object's own space, from the top left on clockwise:
    /// it stands on X and is looked at along Y.
    pub fn corners(&self) -> [DVec3; 4] {
        let (half, up) = (self.height * self.aspect() / 2.0, self.height);
        [(-half, up), (half, up), (half, 0.0), (-half, 0.0)].map(|(x, z)| DVec3::new(x, 0.0, z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_runs_from_its_frame_on() {
        let r = Reference {
            start: 25.0,
            skip: 2.0,
            speed: 0.5,
            ..Reference::default()
        };
        assert_eq!(r.at(1.0, 24.0), 2.0);
        assert_eq!(r.at(25.0, 24.0), 2.0);
        assert_eq!(r.at(49.0, 24.0), 2.5);
    }

    #[test]
    fn it_stands_on_its_origin() {
        let r = Reference {
            size: [1920, 1080],
            height: 1.8,
            ..Reference::default()
        };
        let [a, _, c, _] = r.corners();
        assert!((a - DVec3::new(-1.6, 0.0, 1.8)).length() < 1e-12);
        assert!((c - DVec3::new(1.6, 0.0, 0.0)).length() < 1e-12);
    }

    #[test]
    fn one_file_is_told_from_another() {
        let r = Reference::default();
        let mut other = r.clone();
        assert_eq!(format!("{r:?}"), format!("{other:?}"));
        other.data = Arc::new(vec![1, 2, 3]);
        assert_ne!(format!("{r:?}"), format!("{other:?}"));
    }
}
