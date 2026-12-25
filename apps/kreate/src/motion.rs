//! The path a moving thing takes: where the active object, or the active
//! bone's tip in pose mode, is at every frame. An animator reads the arc and
//! the spacing off it — dots close together are slow — without playing it.

use std::time::{Duration, Instant};

use kreate_math::DVec3;
use kreate_render::{palette, MarkerShape, OverlayLine, OverlayPoint};
use kreate_scene::{Document, ObjectId};

/// More frames than this are stepped over: a path is drawn, not measured.
const MOST: usize = 1000;

/// What a path is of.
#[derive(Clone, Debug, PartialEq)]
pub struct Follow {
    pub object: ObjectId,
    /// A bone of it, followed by its tip: a bone turned about its head moves
    /// only there.
    pub bone: Option<String>,
}

/// One followed thing's places, a frame at a time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    /// The frame and where it is then.
    pub at: Vec<(f64, DVec3)>,
    /// The frames it is keyed on.
    pub keys: Vec<f64>,
}

fn place(doc: &Document, of: &Follow) -> Option<DVec3> {
    let world = doc.world_transform(of.object);
    let Some(bone) = &of.bone else {
        return Some(world.translation);
    };
    let (_, armature) = doc.armature_of(of.object)?;
    let length = armature.bones[armature.bone_index(bone)?].length();
    let frame = doc.bone_frame(of.object, bone)?;
    Some(world.transform_point3(frame.transform_point3(DVec3::Y * length)))
}

/// Plays a copy of the document from its first frame to its last and notes
/// where the thing is. `None` when it stays where it is.
pub fn trace(doc: &Document, of: &Follow) -> Option<Path> {
    let moves = doc
        .objects()
        .any(|(_, o)| o.action.is_some() || !o.nla.is_empty() || o.path.is_some());
    let (start, end) = (doc.playback.start, doc.playback.end);
    if !moves || end <= start {
        return None;
    }
    let count = (end - start) as usize + 1;
    let step = count.div_ceil(MOST).max(1);
    // Objects, meshes and actions are shared with the original until written.
    let mut copy = doc.clone();
    let mut path = Path::default();
    for i in (0..count).step_by(step) {
        let frame = start as f64 + i as f64;
        copy.animate(frame);
        copy.follow_paths();
        copy.drive();
        path.at.push((frame, place(&copy, of)?));
    }
    let first = path.at.first()?.1;
    if path.at.iter().all(|(_, p)| (*p - first).length() < 1e-6) {
        return None;
    }
    let object = doc.object(of.object)?;
    if let Some(action) = object.action.and_then(|a| doc.action(a)) {
        for curve in &action.curves {
            let bone = kreate_scene::animation::parse_bone_path(curve.path.property.as_ref());
            if bone.map(|(bone, _)| bone) == of.bone.as_deref() {
                path.keys.extend(curve.keys.iter().map(|k| k.frame));
            }
        }
        path.keys.sort_by(f64::total_cmp);
        path.keys.dedup();
    }
    Some(path)
}

/// The path shown, and what it was made from.
#[derive(Default)]
pub struct Shown {
    of: Option<Follow>,
    /// The document's version and frame when it was last looked at.
    seen: (u64, f64),
    range: (i32, i32),
    path: Option<Path>,
    /// How long it took, and when: a heavy scene's is not made again at
    /// every step of a drag.
    took: Duration,
    made: Option<Instant>,
}

impl Shown {
    /// Brings the path up to date. A change of frame alone changes nothing
    /// in it. Returns whether it still has to be made again, for a caller to
    /// come back and ask.
    pub fn follow(&mut self, doc: &Document, of: Option<Follow>, playing: bool) -> bool {
        let Some(of) = of else {
            *self = Self::default();
            return false;
        };
        let now = (doc.version(), doc.playback.frame);
        let range = (doc.playback.start, doc.playback.end);
        let same = self.of.as_ref() == Some(&of) && self.range == range;
        if same && (playing || now.1 != self.seen.1 || now.0 == self.seen.0) {
            self.seen = now;
            return false;
        }
        let rested = self.made.is_none_or(|at| at.elapsed() >= self.took * 8);
        if same && !rested {
            return true;
        }
        let began = Instant::now();
        self.path = trace(doc, &of);
        self.took = began.elapsed();
        self.made = Some(Instant::now());
        self.of = Some(of);
        self.range = range;
        self.seen = now;
        false
    }

    /// The path as lines, a dot at each frame and a ring at each key.
    pub fn draw(&self, frame: f64, lines: &mut Vec<OverlayLine>, points: &mut Vec<OverlayPoint>) {
        let Some(path) = &self.path else { return };
        let ahead = palette::display_rgba(palette::ACCENT);
        let mut behind = palette::display_rgba(palette::HANDLE);
        behind[3] = 0.6;
        for pair in path.at.windows(2) {
            let [(_, a), (to, b)] = [pair[0], pair[1]];
            lines.push(OverlayLine {
                a,
                b,
                color: if to <= frame { behind } else { ahead },
                width_px: 1.5,
                dashed: false,
                on_top: true,
            });
        }
        let mut mark = |position, color, radius_px, dot| {
            points.push(OverlayPoint {
                position,
                color,
                radius_px,
                shape: MarkerShape::Ring,
                dot,
                on_top: true,
            });
        };
        // A dot a frame, while there is room to tell them apart.
        let every = path.at.len().div_ceil(250);
        for (f, p) in path.at.iter().step_by(every) {
            mark(*p, if *f <= frame { behind } else { ahead }, 1.5, true);
        }
        for key in &path.keys {
            if let Some((_, p)) = path.at.iter().find(|(f, _)| (f - key).abs() < 0.5) {
                mark(*p, palette::display_rgba(palette::ACCENT), 4.5, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_ops::{History, OperatorRegistry};
    use kreate_scene::document::{Object, ObjectData};

    fn moving() -> (Document, ObjectId) {
        let mut r = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut r);
        let mut doc = Document::new();
        let id = doc.add_object(Object::new("Ball", ObjectData::Empty));
        doc.selection.add(id);
        doc.selection.active = Some(id);
        doc.playback.start = 1;
        doc.playback.end = 21;
        let mut history = History::new();
        let ctx = kreate_ops::operator::Context {
            mode: kreate_ops::operator::Mode::Object,
        };
        for (frame, x) in [(1.0, 0.0), (21.0, 10.0)] {
            doc.object_mut(id).unwrap().transform.translation = DVec3::new(x, 0.0, 0.0);
            let call = kreate_ops::script::parse_call(
                &r,
                &format!("kreate.ops.anim.keyframe_insert(frame={frame})"),
            )
            .unwrap();
            history
                .dispatch(&r, &mut doc, &ctx, call.op_id, &call.params)
                .unwrap();
        }
        (doc, id)
    }

    #[test]
    fn a_path_has_every_frame_and_its_keys_and_leaves_the_document_alone() {
        let (mut doc, id) = moving();
        doc.animate(8.0);
        let version = doc.version();
        let of = Follow {
            object: id,
            bone: None,
        };
        let path = trace(&doc, &of).unwrap();
        assert_eq!(path.at.len(), 21);
        assert_eq!(path.keys, vec![1.0, 21.0]);
        assert!((path.at[20].1.x - 10.0).abs() < 1e-9);
        assert!(path.at.windows(2).all(|p| p[1].1.x >= p[0].1.x));
        assert_eq!((doc.version(), doc.playback.frame), (version, 8.0));
        // What follows it goes the same way; what does not stays put.
        let mut child = Object::new("Tail", ObjectData::Empty);
        child.parent = Some(id);
        child.transform.translation.y = 1.0;
        let child = doc.add_object(child);
        let still = doc.add_object(Object::new("Post", ObjectData::Empty));
        let of = |object| Follow { object, bone: None };
        let path = trace(&doc, &of(child)).unwrap();
        assert!((path.at[20].1 - DVec3::new(10.0, 1.0, 0.0)).length() < 1e-9);
        assert!(trace(&doc, &of(still)).is_none());
    }

    #[test]
    fn stepping_through_frames_does_not_make_the_path_again() {
        let (mut doc, id) = moving();
        let of = Follow {
            object: id,
            bone: None,
        };
        let mut shown = Shown::default();
        shown.follow(&doc, Some(of.clone()), false);
        let made = shown.made;
        assert!(made.is_some());
        doc.animate(5.0);
        shown.follow(&doc, Some(of.clone()), false);
        assert_eq!(shown.made, made);
        // An edit does.
        shown.took = Duration::ZERO;
        let action = doc.object(id).unwrap().action.unwrap();
        doc.action_mut(action).unwrap().curves[0].insert(
            11.0,
            20.0,
            kreate_scene::animation::Interpolation::Linear,
        );
        shown.follow(&doc, Some(of), false);
        assert_ne!(shown.made, made);
        let middle = shown.path.as_ref().unwrap().at[10].1;
        assert!((middle.x - 20.0).abs() < 1e-9, "{middle}");
        shown.follow(&doc, None, false);
        assert!(shown.path.is_none());
    }
}
