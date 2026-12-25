//! Nonlinear animation: actions laid on a timeline as strips.
//!
//! Blender's NLA, its first useful part. An object plays its strips, bottom
//! to top, each one an action moved to where it starts, slowed or sped up,
//! repeated, and mixed in by an influence; then its active action on top, as
//! Blender does. A walk keyed once becomes a walk for as long as the shot by
//! repeating its strip; two takes become one by laying them end to end.
//!
//! A strip replaces what is under it by its influence — a straight line from
//! below to its own, the turn by the shorter arc — or adds its values to it,
//! takes them away, or multiplies by them: Blender's Add, Subtract and
//! Multiply, channel by channel, for an object's place and its shape keys.
//! On a pose's bones a turn is made on from the one under it, and a size
//! multiplied, as Blender's Combine has it: see [`NlaBlend::mix_bone`].

use crate::document::ActionId;
use kreate_math::{DQuat, DTransform, DVec3};

/// What a strip does outside its own stretch of the timeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NlaExtend {
    /// Nothing: the strip plays only between its ends.
    Nothing,
    /// Holds its last frame after it ends: Blender's default for a strip
    /// above another.
    #[default]
    HoldForward,
    /// Holds its first frame before and its last after: Blender's default
    /// for the bottom strip.
    Hold,
}

impl NlaExtend {
    pub const ALL: [Self; 3] = [Self::Nothing, Self::HoldForward, Self::Hold];

    pub fn tag(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::HoldForward => "hold_forward",
            Self::Hold => "hold",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.tag() == tag)
    }

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|e| *e == self).unwrap_or(0) as u32
    }
}

/// How a strip's values meet what is under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NlaBlend {
    /// From what is under towards the strip's, by the influence.
    #[default]
    Replace,
    /// What is under, plus the strip's times the influence: a sway laid on
    /// a walk.
    Add,
    /// What is under, less the strip's times the influence.
    Subtract,
    /// What is under, times the strip's — scaled toward one by the
    /// influence.
    Multiply,
}

impl NlaBlend {
    pub const ALL: [Self; 4] = [Self::Replace, Self::Add, Self::Subtract, Self::Multiply];

    pub fn tag(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::Multiply => "multiply",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.tag() == tag)
    }

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|e| *e == self).unwrap_or(0) as u32
    }

    /// `under` and a strip's `value` met by this blend at influence `t`.
    pub fn mix(self, under: f64, value: f64, t: f64) -> f64 {
        match self {
            Self::Replace => under + (value - under) * t,
            Self::Add => under + value * t,
            Self::Subtract => under - value * t,
            Self::Multiply => under * (1.0 + (value - 1.0) * t),
        }
    }

    /// A bone that this blend, met by it, leaves as it was: what a strip's
    /// curves are read onto, so that what they do not key changes nothing.
    pub fn nothing(self) -> DTransform {
        DTransform {
            translation: match self {
                Self::Multiply => DVec3::ONE,
                _ => DVec3::ZERO,
            },
            ..DTransform::IDENTITY
        }
    }

    /// A bone posed as `under`, met by what a strip gives it, at influence `t`.
    ///
    /// A breath or a sway laid on a walk is its own small move from rest, with
    /// every channel keyed. Added number by number, as an object's are, the
    /// ones of its scale would double the character, and the four numbers of a
    /// turn come to no turn. So the turn is made on from where the bone is
    /// turned already, and the size multiplied; Subtract takes both back.
    pub fn mix_bone(self, under: DTransform, own: DTransform, t: f64) -> DTransform {
        let to = match own.rotation.w < 0.0 {
            true => -own.rotation,
            false => own.rotation,
        };
        let turn = DQuat::IDENTITY.slerp(to, t);
        let size = DVec3::ONE.lerp(own.scale, t);
        let (translation, rotation, scale) = match self {
            Self::Replace => return mix_transform(under, own, t),
            Self::Add => (
                under.translation + own.translation * t,
                under.rotation * turn,
                under.scale * size,
            ),
            Self::Subtract => (
                under.translation - own.translation * t,
                under.rotation * turn.inverse(),
                // A size of nothing cannot be taken back.
                under.scale / DVec3::select(size.cmpeq(DVec3::ZERO), DVec3::ONE, size),
            ),
            Self::Multiply => (
                under.translation * DVec3::ONE.lerp(own.translation, t),
                under.rotation * turn,
                under.scale * size,
            ),
        };
        DTransform {
            translation,
            rotation: rotation.normalize(),
            scale,
        }
    }
}

/// One action, placed on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct NlaStrip {
    pub name: String,
    pub action: ActionId,
    /// The scene frame it starts at.
    pub start: f64,
    /// The stretch of the action it plays — its keys' range when it is made.
    pub action_start: f64,
    pub action_end: f64,
    /// How many scene frames one of the action's takes; above one is slower.
    pub scale: f64,
    /// How many times it plays, end to end.
    pub repeat: f64,
    /// How much of it shows, 0 to 1.
    pub influence: f64,
    pub extend: NlaExtend,
    pub mute: bool,
    /// How its values meet what is under it.
    pub blend: NlaBlend,
    /// Frames over which the strip's influence ramps in from 0 at `start`.
    pub blend_in: f64,
    /// Frames over which the strip's influence ramps out to 0 before `end`.
    pub blend_out: f64,
}

impl NlaStrip {
    pub fn new(name: impl Into<String>, action: ActionId, start: f64, range: (f64, f64)) -> Self {
        Self {
            name: name.into(),
            action,
            start,
            action_start: range.0,
            action_end: range.1,
            scale: 1.0,
            repeat: 1.0,
            influence: 1.0,
            extend: NlaExtend::HoldForward,
            mute: false,
            blend: NlaBlend::Replace,
            blend_in: 0.0,
            blend_out: 0.0,
        }
    }

    /// The scene frame it ends at.
    pub fn end(&self) -> f64 {
        self.start + self.length() * self.scale.max(1e-6) * self.repeat.max(1e-6)
    }

    fn length(&self) -> f64 {
        (self.action_end - self.action_start).max(0.0)
    }

    /// Strip influence at `frame` after applying `blend_in` and `blend_out`
    /// fade ramps.
    pub fn effective_influence(&self, frame: f64) -> f64 {
        let base = self.influence.clamp(0.0, 1.0);
        if base <= 0.0 {
            return 0.0;
        }
        let end = self.end();
        // Held before or after itself, a strip is held as strong as it was
        // at that end: one that has faded out does not come back.
        let frame = frame.max(self.start).min(end);
        let mut ramp = 1.0;
        if self.blend_in > 1e-6 && frame >= self.start && frame < self.start + self.blend_in {
            ramp *= ((frame - self.start) / self.blend_in).clamp(0.0, 1.0);
        }
        if self.blend_out > 1e-6 && frame <= end && frame > end - self.blend_out {
            ramp *= ((end - frame) / self.blend_out).clamp(0.0, 1.0);
        }
        base * ramp
    }

    /// The action's own frame at scene frame `frame`, or `None` where the
    /// strip shows nothing.
    pub fn action_frame(&self, frame: f64) -> Option<f64> {
        if self.mute {
            return None;
        }
        let (start, end) = (self.start, self.end());
        let frame = if frame < start {
            match self.extend {
                NlaExtend::Hold => start,
                _ => return None,
            }
        } else if frame > end {
            match self.extend {
                NlaExtend::Nothing => return None,
                _ => end,
            }
        } else {
            frame
        };
        let length = self.length();
        if length <= 0.0 {
            return Some(self.action_start);
        }
        let along = (frame - start) / self.scale.max(1e-6);
        // Repeats wrap; the very end is the last frame, not the first again.
        let total = length * self.repeat.max(1e-6);
        let within = if along >= total {
            length
        } else {
            along.rem_euclid(length)
        };
        Some(self.action_start + within)
    }
}

/// `a` towards `b` by `t`: positions and scales in straight lines, the turn
/// by the shorter arc.
pub fn mix_transform(a: DTransform, b: DTransform, t: f64) -> DTransform {
    if t >= 1.0 {
        return b;
    }
    let to = if a.rotation.dot(b.rotation) < 0.0 {
        -b.rotation
    } else {
        b.rotation
    };
    DTransform {
        translation: a.translation.lerp(b.translation, t),
        rotation: DQuat::slerp(a.rotation, to, t).normalize(),
        scale: a.scale.lerp(b.scale, t),
    }
}

#[cfg(test)]
mod tests {
    /// An Add strip lays its values on what is under it; Subtract takes them
    /// off; Multiply scales; channels it does not key are left alone.
    #[test]
    fn add_subtract_and_multiply_strips_meet_what_is_under_them() {
        use crate::animation::{Action, FCurve, Interpolation};
        use kreate_math::DVec3;
        let mut doc = crate::Document::new();
        let id = doc.add_mesh_object("Box", kreate_mesh::primitives::cube(1.0));
        let key = |prop: &str, i: u8, v: f64| {
            let mut c = FCurve::new(kreate_reflect::PropertyPath {
                kind: kreate_reflect::DatablockKind::Object,
                target: kreate_reflect::Uid::NONE,
                property: prop.into(),
                index: Some(i),
                hint: None,
            });
            c.insert(1.0, v, Interpolation::Constant);
            c.insert(100.0, v, Interpolation::Constant);
            c
        };
        let mut base = Action::new("Base");
        base.curves.push(key("location", 0, 2.0));
        base.curves.push(key("scale", 2, 2.0));
        let mut sway = Action::new("Sway");
        sway.curves.push(key("location", 0, 0.5));
        sway.curves.push(key("scale", 2, 3.0));
        let (b, s) = (doc.add_action(base), doc.add_action(sway));
        let o = doc.object_mut(id).unwrap();
        o.nla.push(NlaStrip::new("Base", b, 1.0, (1.0, 100.0)));
        let mut over = NlaStrip::new("Sway", s, 1.0, (1.0, 100.0));
        over.influence = 0.5;
        for (blend, x, z) in [
            (NlaBlend::Add, 2.25, 3.5),
            (NlaBlend::Subtract, 1.75, 0.5),
            (NlaBlend::Multiply, 2.0 * 0.75, 2.0 * 2.0),
            (NlaBlend::Replace, 1.25, 2.5),
        ] {
            over.blend = blend;
            let o = doc.object_mut(id).unwrap();
            o.nla.truncate(1);
            o.nla.push(over.clone());
            o.transform.translation = DVec3::ZERO;
            o.transform.scale = DVec3::ONE;
            doc.animate(10.0);
            let t = doc.object(id).unwrap().transform;
            assert!(
                (t.translation.x - x).abs() < 1e-9,
                "{blend:?}: x {}",
                t.translation.x
            );
            assert!((t.scale.z - z).abs() < 1e-9, "{blend:?}: z {}", t.scale.z);
            // Not keyed by either: left as it was.
            assert!((t.scale.x - 1.0).abs() < 1e-12);
            // And the same again however often the frame is asked for, and
            // from wherever the object was left: a frame is one pose.
            let o = doc.object_mut(id).unwrap();
            o.transform.translation.x = 40.0;
            doc.animate(10.0);
            doc.animate(11.0);
            doc.animate(10.0);
            let again = doc.object(id).unwrap().transform;
            assert!(
                (again.translation.x - x).abs() < 1e-9 && (again.scale.z - z).abs() < 1e-9,
                "{blend:?}: played again {again:?}"
            );
        }
        // An Add strip with nothing under it adds to rest, each frame anew:
        // it had added to the last frame's answer, and the object flew off.
        let o = doc.object_mut(id).unwrap();
        o.nla.clear();
        over.blend = NlaBlend::Add;
        over.influence = 1.0;
        o.nla.push(over);
        for frame in [10.0, 11.0, 12.0, 10.0] {
            doc.animate(frame);
            let x = doc.object(id).unwrap().transform.translation.x;
            assert!((x - 0.5).abs() < 1e-9, "frame {frame}: x {x}");
        }
    }

    use super::*;

    /// A strip laid on a character's bones and face, over a walk.
    #[test]
    fn a_strip_that_adds_is_laid_on_the_pose_and_the_face_under_it() {
        use crate::animation::{bone_path, shape_path, Action, Interpolation};
        use crate::document::{Object, ObjectData};
        let mut doc = crate::Document::new();
        let mut key = |name: &str, keys: &[(&str, &[f64])]| {
            let mut action = Action::new(name);
            for (path, values) in keys {
                for (i, v) in values.iter().enumerate() {
                    let curve = action.curve_mut(path, i as u8);
                    curve.insert(1.0, *v, Interpolation::Constant);
                    curve.insert(100.0, *v, Interpolation::Constant);
                }
            }
            doc.add_action(action)
        };
        // A quarter turn about Z, as W, X, Y, Z.
        let (h, one) = (std::f64::consts::FRAC_1_SQRT_2, [1.0; 3]);
        let [place, turn, size] =
            ["location", "rotation_quaternion", "scale"].map(|p| bone_path("Bone", p));
        let smile = shape_path("Smile");
        let walk = key(
            "Walk",
            &[
                (&place, &[2.0, 1.0, 0.0]),
                (&turn, &[h, 0.0, 0.0, h]),
                (&size, &[1.0, 1.0, 3.0]),
                (&bone_path("Hand", "location"), &[0.0, 0.0, 7.0]),
                (&smile, &[0.25]),
            ],
        );
        let sway = key(
            "Sway",
            &[
                (&place, &[0.5]),
                (&turn, &[h, 0.0, 0.0, h]),
                (&size, &one),
                (&smile, &[0.25]),
            ],
        );
        let rig = doc.add_armature(crate::armature::Armature::new("Rig"));
        let id = doc.add_object(Object::new("Rig", ObjectData::Armature(rig)));
        let o = doc.object_mut(id).unwrap();
        o.shape_keys.push(crate::shape::ShapeKey {
            name: "Smile".into(),
            value: 0.0,
        });
        o.nla.push(NlaStrip::new("Walk", walk, 1.0, (1.0, 100.0)));
        o.nla.push(NlaStrip::new("Sway", sway, 1.0, (1.0, 100.0)));
        // Where the bone is along X, how far it is turned, and the smile.
        for (blend, t, x, degrees, face) in [
            (NlaBlend::Add, 1.0, 2.5, 180.0, 0.5),
            (NlaBlend::Add, 0.5, 2.25, 135.0, 0.375),
            (NlaBlend::Subtract, 1.0, 1.5, 0.0, 0.0),
            (NlaBlend::Multiply, 1.0, 1.0, 180.0, 0.0625),
            (NlaBlend::Replace, 1.0, 0.5, 90.0, 0.25),
        ] {
            let over = &mut doc.object_mut(id).unwrap().nla[1];
            (over.blend, over.influence) = (blend, t);
            // The same however often it is asked for.
            for frame in [10.0, 11.0, 10.0] {
                doc.animate(frame);
                let o = doc.object(id).unwrap();
                let bone = o.pose.transform("Bone");
                let at = DVec3::new(x, 1.0, 0.0);
                assert!(
                    bone.translation.abs_diff_eq(at, 1e-9),
                    "{blend:?}: {bone:?}"
                );
                let turned = DQuat::from_rotation_z(f64::to_radians(degrees));
                assert!(
                    bone.rotation.dot(turned).abs() > 1.0 - 1e-9,
                    "{blend:?}: {bone:?}"
                );
                // Keyed at its own size, it changes none.
                let thick = if blend == NlaBlend::Replace { 1.0 } else { 3.0 };
                assert!((bone.scale.z - thick).abs() < 1e-9, "{blend:?}: {bone:?}");
                assert_eq!(o.pose.transform("Hand").translation.z, 7.0, "{blend:?}");
                let smile = o.shape_keys[0].value;
                assert!((smile - face).abs() < 1e-6, "{blend:?}: a smile of {smile}");
            }
        }
    }

    fn strip() -> NlaStrip {
        let action = crate::Document::new().add_action(crate::animation::Action::new("Walk"));
        NlaStrip::new("Walk", action, 10.0, (1.0, 21.0))
    }

    #[test]
    fn a_strip_plays_its_action_from_where_it_starts() {
        let s = strip();
        assert_eq!(s.end(), 30.0);
        assert_eq!(s.action_frame(10.0), Some(1.0));
        assert_eq!(s.action_frame(20.0), Some(11.0));
        // Held after, nothing before — the default.
        assert_eq!(s.action_frame(40.0), Some(21.0));
        assert_eq!(s.action_frame(5.0), None);
    }

    #[test]
    fn scale_and_repeat_stretch_and_loop_it() {
        let mut s = strip();
        s.scale = 2.0;
        s.repeat = 3.0;
        assert_eq!(s.end(), 10.0 + 20.0 * 2.0 * 3.0);
        assert_eq!(s.action_frame(30.0), Some(11.0));
        // The second time round starts again from the beginning.
        assert_eq!(s.action_frame(50.0), Some(1.0));
        assert_eq!(s.action_frame(60.0), Some(6.0));
        assert_eq!(s.action_frame(s.end()), Some(21.0));
    }

    #[test]
    fn a_strip_held_past_its_end_keeps_the_strength_it_ended_with() {
        let mut s = strip();
        s.extend = NlaExtend::Hold;
        s.influence = 0.8;
        assert_eq!(s.effective_influence(40.0), 0.8, "held whole without fades");
        (s.blend_in, s.blend_out) = (5.0, 10.0);
        assert!((s.effective_influence(25.0) - 0.4).abs() < 1e-12);
        assert_eq!(s.effective_influence(30.0), 0.0);
        assert_eq!(s.effective_influence(31.0), 0.0, "it came back");
        assert_eq!(s.effective_influence(9.0), 0.0, "shown before it faded in");
    }

    #[test]
    fn hold_holds_both_ways_and_nothing_neither_and_mute_silences() {
        let mut s = strip();
        s.extend = NlaExtend::Hold;
        assert_eq!(s.action_frame(0.0), Some(1.0));
        s.extend = NlaExtend::Nothing;
        assert_eq!(s.action_frame(31.0), None);
        s.extend = NlaExtend::Hold;
        s.mute = true;
        assert_eq!(s.action_frame(20.0), None);
    }

    /// An object whose X runs 0 to 10 over frames 1 to 11 in one action and
    /// sits at 100 in another.
    fn scene() -> (
        crate::Document,
        crate::document::ObjectId,
        ActionId,
        ActionId,
    ) {
        use crate::animation::{Action, Interpolation};
        use crate::document::{Object, ObjectData};
        let mut doc = crate::Document::new();
        let mut run = Action::new("Run");
        let c = run.curve_mut("location", 0);
        c.insert(1.0, 0.0, Interpolation::Linear);
        c.insert(11.0, 10.0, Interpolation::Linear);
        let run = doc.add_action(run);
        let mut stand = Action::new("Stand");
        stand
            .curve_mut("location", 0)
            .insert(1.0, 100.0, Interpolation::Linear);
        let stand = doc.add_action(stand);
        let id = doc.add_object(Object::new("Mover", ObjectData::Empty));
        (doc, id, run, stand)
    }

    fn x(doc: &mut crate::Document, id: crate::document::ObjectId, frame: f64) -> f64 {
        doc.animate(frame);
        doc.object(id).unwrap().transform.translation.x
    }

    #[test]
    fn strips_play_where_they_are_placed_repeat_and_mix_by_influence() {
        let (mut doc, id, run, stand) = scene();
        let mut walk = NlaStrip::new("Run", run, 21.0, (1.0, 11.0));
        walk.repeat = 2.0;
        walk.extend = NlaExtend::Hold;
        doc.object_mut(id).unwrap().nla.push(walk);
        // Held before it starts, then played from frame 21, twice.
        assert!((x(&mut doc, id, 5.0) - 0.0).abs() < 1e-9);
        assert!((x(&mut doc, id, 26.0) - 5.0).abs() < 1e-9);
        assert!((x(&mut doc, id, 36.0) - 5.0).abs() < 1e-9);
        // A strip above, at half influence, from frame 30 on: halfway to 100.
        let mut over = NlaStrip::new("Stand", stand, 30.0, (1.0, 1.0));
        over.influence = 0.5;
        doc.object_mut(id).unwrap().nla.push(over);
        assert!((x(&mut doc, id, 36.0) - (5.0 + (100.0 - 5.0) * 0.5)).abs() < 1e-9);
        assert!(
            (x(&mut doc, id, 26.0) - 5.0).abs() < 1e-9,
            "not before it starts"
        );
        // Muted, it is gone.
        doc.object_mut(id).unwrap().nla[1].mute = true;
        assert!((x(&mut doc, id, 36.0) - 5.0).abs() < 1e-9);
        // The active action plays on top of every strip.
        doc.object_mut(id).unwrap().action = Some(stand);
        assert!((x(&mut doc, id, 26.0) - 100.0).abs() < 1e-9);
    }
}
