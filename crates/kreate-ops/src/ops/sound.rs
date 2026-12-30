//! Sounds on the timeline: laid, moved, turned down, taken away.
//!
//! The file is read here and goes into the scene whole. What is in it is the
//! application's to find out; this looks only whether it is a kind there is a
//! reader for, so that a wrong file is told at once and not at the first play.

use std::path::Path;
use std::sync::Arc;

use kreate_scene::sound::Sound;
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddSound>();
    registry.register::<SetSound>();
    registry.register::<RemoveSound>();
}

/// What the names of the files end in that can be laid on the timeline.
pub const ENDINGS: &[&str] = &["wav", "mp3", "flac", "ogg", "m4a", "mp4"];

/// A scene is no place for a day of recording.
const LARGEST: u64 = 512 * 1024 * 1024;

/// What kind of sound file these bytes begin, as its names end.
fn kind_of(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => Some("wav"),
        [b'f', b'L', b'a', b'C', ..] => Some("flac"),
        [b'O', b'g', b'g', b'S', ..] => Some("ogg"),
        [b'I', b'D', b'3', ..] => Some("mp3"),
        [0xff, b, ..] if b & 0xe0 == 0xe0 => Some("mp3"),
        // A phone's recording, or a video with its sound.
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some("m4a"),
        _ => None,
    }
}

/// `name`, or with a number after it where another sound has it.
fn unique(doc: &Document, name: &str) -> String {
    let taken = |name: &str| doc.sounds.iter().any(|s| s.name == name);
    if !taken(name) {
        return name.to_string();
    }
    (1..)
        .map(|i| format!("{name}.{i:03}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddSoundParams {
    /// The sound file: a .wav, .mp3, .flac, .ogg or .m4a, or an .mp4 video
    /// for the sound of it.
    pub path: String,
    /// The frame it begins at. The application fills in the one the timeline
    /// is on.
    pub frame: f64,
    /// What it is called; empty for the file's name.
    pub name: String,
}

impl Default for AddSoundParams {
    fn default() -> Self {
        Self {
            path: String::new(),
            frame: 1.0,
            name: String::new(),
        }
    }
}

/// Lays a sound on the timeline: heard as the scene plays, seen as a wave to
/// key to, and in the video that is rendered. It is kept in the scene.
pub struct AddSound;

impl Operator for AddSound {
    type Params = AddSoundParams;
    fn id() -> &'static str {
        "sound.add"
    }
    fn label() -> &'static str {
        "Add Sound"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let failed = |why: String| Err(OpError::Failed(why));
        let path = params.path.trim();
        if path.is_empty() {
            return failed("`path` says which sound file".into());
        }
        if !params.frame.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let path = Path::new(path);
        let size = std::fs::metadata(path).map(|m| m.len());
        if size.is_ok_and(|size| size > LARGEST) {
            return failed(format!("{} is too large for a scene", path.display()));
        }
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(why) => return failed(format!("cannot read {}: {why}", path.display())),
        };
        let Some(ending) = kind_of(&data) else {
            return failed(format!(
                "{} is no sound that can be played: save it as .wav, .mp3, .flac, .ogg or .m4a",
                path.display()
            ));
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = match params.name.trim() {
            "" => unique(doc.document(), &stem),
            name => unique(doc.document(), name),
        };
        doc.document_mut().sounds.push(Sound {
            name,
            data: Arc::new(data),
            ending: ending.to_string(),
            start: params.frame,
            ..Sound::default()
        });
        Ok(OpResult::Finished)
    }
}

/// Which sound: by its name, or the one at that place in the list.
fn asked(doc: &Document, name: &str, index: u32) -> Result<usize, OpError> {
    let name = name.trim();
    if name.is_empty() {
        let index = index as usize;
        return match index < doc.sounds.len() {
            true => Ok(index),
            false => Err(OpError::Failed("there is no such sound".into())),
        };
    }
    let names = || doc.sounds.iter().map(|s| s.name.as_str());
    names().position(|n| n == name).ok_or_else(|| {
        let near = crate::script::did_you_mean(name, names());
        OpError::Failed(format!("no sound called {name:?}{near}"))
    })
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetSoundParams {
    /// Which sound, by name; empty for the one at `index`.
    pub sound: String,
    /// Which of them, in their order, from 0.
    #[param(hidden, min = 0, max = 4096, unit = "count")]
    pub index: u32,
    /// Another name; empty to keep it.
    pub new_name: String,
    /// The frame it begins at.
    pub start: f64,
    /// Seconds of its beginning that are left out.
    #[param(min = 0.0)]
    pub skip: f64,
    /// How many seconds of it are heard; 0 is all there is.
    #[param(min = 0.0)]
    pub length: f64,
    /// How loud: 1 is as it was recorded.
    #[param(min = 0.0, max = 4.0, soft_max = 2.0)]
    pub volume: f64,
    pub mute: bool,
}

impl Default for SetSoundParams {
    fn default() -> Self {
        Self {
            sound: String::new(),
            index: 0,
            new_name: String::new(),
            start: 1.0,
            skip: 0.0,
            length: 0.0,
            volume: 1.0,
            mute: false,
        }
    }
}

/// What the Sound panel shows for one sound, as the operator's parameters.
pub fn sound_params(index: usize, s: &Sound) -> SetSoundParams {
    SetSoundParams {
        sound: String::new(),
        index: index as u32,
        new_name: String::new(),
        start: s.start,
        skip: s.skip,
        length: s.length.unwrap_or(0.0),
        volume: s.volume,
        mute: s.mute,
    }
}

/// Changes a sound: when it begins, what of it is heard, how loud.
pub struct SetSound;

impl Operator for SetSound {
    type Params = SetSoundParams;
    fn id() -> &'static str {
        "sound.set"
    }
    fn label() -> &'static str {
        "Set Sound"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.sounds.is_empty()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let name = given.get("sound").and_then(|v| v.as_text());
        let index = given.get("index").and_then(|v| v.as_int()).unwrap_or(0);
        let name = name.unwrap_or_default();
        let at = asked(doc, name, u32::try_from(index).ok()?).ok()?;
        Some(SetSoundParams {
            sound: name.to_string(),
            ..sound_params(at, &doc.sounds[at])
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sound, params.index)?;
        let numbers = [params.start, params.skip, params.length, params.volume];
        if !numbers.iter().all(|v| v.is_finite()) {
            return Ok(OpResult::Cancelled);
        }
        let was = &d.sounds[at];
        let name = match params.new_name.trim() {
            "" => was.name.clone(),
            name if name == was.name => was.name.clone(),
            name => unique(d, name),
        };
        let wanted = Sound {
            name,
            start: params.start,
            skip: params.skip.max(0.0),
            length: (params.length > 0.0).then_some(params.length),
            volume: params.volume.clamp(0.0, Sound::LOUDEST),
            mute: params.mute,
            ..was.clone()
        };
        if *was == wanted {
            return Ok(OpResult::Cancelled);
        }
        doc.document_mut().sounds[at] = wanted;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RemoveSoundParams {
    /// Which sound, by name; empty for the one at `index`.
    pub sound: String,
    #[param(hidden, min = 0, max = 4096, unit = "count")]
    pub index: u32,
}

/// Takes a sound off the timeline and out of the scene.
pub struct RemoveSound;

impl Operator for RemoveSound {
    type Params = RemoveSoundParams;
    fn id() -> &'static str {
        "sound.remove"
    }
    fn label() -> &'static str {
        "Remove Sound"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.sounds.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = asked(doc.document(), &params.sound, params.index)?;
        doc.document_mut().sounds.remove(at);
        Ok(OpResult::Finished)
    }
}
