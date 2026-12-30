//! References: a picture or a film stood in the scene to work from.
//!
//! Moved, hidden and deleted like any object: what is here is only making one
//! and what an object has no name for — how it is seen, and when a film runs.
//! The file goes into the scene whole; see [`kreate_scene::reference`].

use std::path::Path;
use std::sync::Arc;

use kreate_io::movie::Movie;
use kreate_math::DVec3;
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::reference::{Depth, Reference};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddReference>();
    registry.register::<SetReference>();
}

/// What the names of the files end in that can be stood in the scene.
pub const ENDINGS: &[&str] = &["png", "jpg", "jpeg", "webp", "mp4", "mov", "m4v"];

/// Those of them that are films.
pub const FILMS: &[&str] = &["mp4", "mov", "m4v"];

/// A scene is saved with it, again and again.
const LARGEST: u64 = 256 * 1024 * 1024;

/// `depth`'s number for one that is seen so.
fn number(depth: Depth) -> u32 {
    Depth::ALL.iter().position(|d| *d == depth).unwrap_or(0) as u32
}

/// What kind of file these bytes are, as its name ends, and how large its
/// picture is the right way up.
fn what_it_is(data: &[u8]) -> Result<(&'static str, [u32; 2]), String> {
    let ending = match data {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xff, 0xd8, 0xff, ..] => "jpg",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        _ => {
            let movie = Movie::read(data).map_err(|why| why.to_string())?;
            return Ok(("mp4", movie.upright()));
        }
    };
    let space = kreate_scene::image::ColorSpace::Srgb;
    let image = kreate_io::image_import::load_image(data, "", space);
    let image = image.map_err(|why| why.to_string())?;
    Ok((ending, [image.width(), image.height()]))
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddReferenceParams {
    /// The picture or the film: a .png, .jpg or .webp, or an .mp4 or .mov
    /// with H.264 in it.
    pub path: String,
    /// Where the middle of its lower edge stands.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How tall it stands.
    #[param(unit = "length", min = 0.0001, soft_max = 10.0)]
    pub height: f64,
    /// The frame a film begins at. The application fills in the one the
    /// timeline is on.
    pub frame: f64,
    /// Seen only through the scene's camera, and filling its picture.
    pub in_camera: bool,
    /// What it is called; empty for the file's name.
    pub name: String,
}

impl Default for AddReferenceParams {
    fn default() -> Self {
        let r = Reference::default();
        Self {
            path: String::new(),
            location: [0.0; 3],
            height: r.height,
            frame: r.start,
            in_camera: false,
            name: String::new(),
        }
    }
}

/// Stands a picture or a film in the scene to work from: a drawing to model
/// to, a walk that was filmed to key along. It is seen in the viewport and
/// never in a render, and is kept in the scene.
pub struct AddReference;

impl Operator for AddReference {
    type Params = AddReferenceParams;
    fn id() -> &'static str {
        "reference.add"
    }
    fn label() -> &'static str {
        "Add Reference"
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
            return failed("`path` says which picture or film".into());
        }
        let location = DVec3::from_array(params.location);
        if !location.is_finite() || !params.height.is_finite() || !params.frame.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let path = Path::new(path);
        let size = std::fs::metadata(path).map(|m| m.len());
        if size.is_ok_and(|size| size > LARGEST) {
            return failed(format!(
                "{} is larger than the {} MB a scene is saved with: cut it to what is worked from, or make its picture smaller",
                path.display(),
                LARGEST >> 20
            ));
        }
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(why) => return failed(format!("cannot read {}: {why}", path.display())),
        };
        let (ending, size) = match what_it_is(&data) {
            Ok(it) => it,
            Err(why) => return failed(format!("cannot use {}: {why}", path.display())),
        };
        let (low, high) = Reference::HEIGHTS.into_inner();
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = match params.name.trim() {
            "" => stem.trim(),
            name => name,
        };
        let name = match name {
            "" => "Reference",
            name => name,
        };
        let d = doc.document_mut();
        let mut object = Object::new(d.unique_object_name(name), ObjectData::Empty);
        object.transform.translation = location;
        object.reference = Some(Box::new(Reference {
            data: Arc::new(data),
            ending: ending.to_string(),
            size,
            height: params.height.clamp(low, high),
            in_camera: params.in_camera,
            start: params.frame,
            ..Reference::default()
        }));
        let id = d.add_object(object);
        // What was just added is what the user is about to move.
        d.selection.clear();
        d.selection.add(id);
        d.selection.active = Some(id);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetReferenceParams {
    /// How tall it stands.
    #[param(unit = "length", min = 0.0001, soft_max = 10.0)]
    pub height: f64,
    /// How much of it is seen: 1 hides what is behind it.
    #[param(min = 0.0, max = 1.0, unit = "factor")]
    pub opacity: f64,
    /// How it is seen among the surfaces of the scene: where it stands,
    /// behind everything or over everything.
    #[param(variants("in_scene", "behind", "in_front"))]
    pub depth: u32,
    /// Seen only through the scene's camera, and filling its picture.
    pub in_camera: bool,
    /// The frame a film begins at.
    pub start: f64,
    /// Seconds of a film's beginning that are left out.
    #[param(min = 0.0)]
    pub skip: f64,
    /// How fast a film runs: 1 is as it was filmed.
    #[param(min = 0.0, max = 100.0, soft_max = 2.0)]
    pub speed: f64,
}

impl Default for SetReferenceParams {
    fn default() -> Self {
        reference_params(&Reference::default())
    }
}

/// What the Reference panel shows, as the operator's parameters.
pub fn reference_params(r: &Reference) -> SetReferenceParams {
    SetReferenceParams {
        height: r.height,
        opacity: r.opacity,
        depth: number(r.depth),
        in_camera: r.in_camera,
        start: r.start,
        skip: r.skip,
        speed: r.speed,
    }
}

/// The reference the active object is.
fn active(doc: &Document) -> Option<&Reference> {
    doc.object(doc.selection.active?)?.reference.as_deref()
}

/// Changes how the active reference is seen, and when its film runs.
pub struct SetReference;

impl Operator for SetReference {
    type Params = SetReferenceParams;
    fn id() -> &'static str {
        "reference.set"
    }
    fn label() -> &'static str {
        "Set Reference"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        active(doc).map(reference_params)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let p = params;
        let numbers = [p.height, p.opacity, p.start, p.skip, p.speed];
        let (Some(was), true) = (
            active(doc.document()),
            numbers.iter().all(|v| v.is_finite()),
        ) else {
            return Ok(OpResult::Cancelled);
        };
        let (low, high) = Reference::HEIGHTS.into_inner();
        let wanted = Reference {
            height: p.height.clamp(low, high),
            opacity: p.opacity.clamp(0.0, 1.0),
            depth: Depth::ALL[(p.depth as usize).min(Depth::ALL.len() - 1)],
            in_camera: p.in_camera,
            start: p.start,
            skip: p.skip.max(0.0),
            speed: p.speed.clamp(0.0, Reference::FASTEST),
            ..was.clone()
        };
        if *was == wanted {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        let object = d.selection.active.and_then(|id| d.object_mut(id));
        if let Some(object) = object {
            object.reference = Some(Box::new(wanted));
        }
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::OperatorRegistry;
    use crate::property::{PropertyMap, PropertyValue as V};

    /// The smallest picture there is: one pixel, as PNG.
    const PIXEL: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, b'I', b'H', b'D', b'R', 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0d, b'I', b'D',
        b'A', b'T', 0x78, 0xda, 0x63, 0xfc, 0xcf, 0xc0, 0x50, 0x0f, 0, 0x04, 0x85, 0x01, 0x80,
        0x84, 0xa9, 0x8c, 0x21, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];

    fn registry() -> OperatorRegistry {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        registry
    }

    fn temporary(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let name = format!("kreate-reference-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_picture_is_stood_in_the_scene_and_set() {
        let path = temporary("front.png", PIXEL);
        let registry = registry();
        let (mut doc, mut history) = (Document::new(), History::new());
        let ctx = Context::default();
        let mut p = PropertyMap::new();
        p.set("path", V::Text(path.to_string_lossy().into_owned()));
        p.set("name", V::Text("Front".into()));
        p.set("frame", V::Float(12.0));
        history
            .dispatch(&registry, &mut doc, &ctx, "reference.add", &p)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let r = active(&doc).expect("made active").clone();
        assert_eq!((r.size, r.start, r.is_film()), ([1, 1], 12.0, false));

        // What is not said is left, as a script's line and the panel have it.
        let info = registry.get("reference.set").unwrap();
        let mut p = PropertyMap::new();
        p.set("opacity", V::Float(0.5));
        p.set("depth", V::Enum(1));
        info.fill_from_current(&ctx, &doc, &mut p);
        history
            .dispatch(&registry, &mut doc, &ctx, "reference.set", &p)
            .unwrap();
        let set = active(&doc).unwrap();
        assert_eq!((set.opacity, set.depth), (0.5, Depth::Behind));
        assert_eq!((set.start, set.height), (12.0, r.height));
        history.undo(&mut doc);
        assert_eq!(active(&doc), Some(&r));
    }

    #[test]
    fn what_is_no_picture_is_told_so() {
        let path = temporary("notes.png", b"these are notes");
        let registry = registry();
        let (mut doc, mut history) = (Document::new(), History::new());
        let mut p = PropertyMap::new();
        p.set("path", V::Text(path.to_string_lossy().into_owned()));
        let told = history.dispatch(
            &registry,
            &mut doc,
            &Context::default(),
            "reference.add",
            &p,
        );
        std::fs::remove_file(&path).unwrap();
        assert!(told.unwrap_err().to_string().contains("no MP4"));
        assert_eq!(doc.objects().count(), 0);
    }
}
