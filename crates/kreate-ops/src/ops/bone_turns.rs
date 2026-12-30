//! A bone's turn, keyed as a quaternion or as angles, and taken from one to
//! the other.
//!
//! A quaternion goes the short way and never locks, and its four curves say
//! nothing to anybody who looks at them. Three angles say how far the hip
//! swings in one curve that can be shaped by hand. So a bone is keyed in one
//! or the other, and what it has of the other kind is worked over when that
//! is changed.

use kreate_math::{DQuat, DVec3};
use kreate_scene::animation::{self, Action, Easing, FCurve, Interpolation, Keyframe};
use kreate_scene::{DocMut, Document};

use super::pose::posed_object;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

/// Where a bone's turn is keyed, and how it goes on from there.
#[derive(Clone, Copy, Debug)]
pub(super) struct TurnKey {
    pub frame: f64,
    pub turn: DQuat,
    pub interpolation: Interpolation,
    pub easing: Easing,
    pub selected: bool,
}

/// The name a turn's curves have for a bone keyed as angles, or not.
pub(super) fn turn_property(euler: bool) -> &'static str {
    match euler {
        true => "rotation_euler",
        false => "rotation_quaternion",
    }
}

/// Where one of `curves`, which are those of one property, has a key, once
/// each: with the key itself.
fn frames_of<'a>(curves: &[&'a FCurve]) -> Vec<&'a Keyframe> {
    let mut keys: Vec<&Keyframe> = curves.iter().flat_map(|c| &c.keys).collect();
    keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
    keys.dedup_by(|b, a| (b.frame - a.frame).abs() < animation::SAME_FRAME);
    keys
}

/// The turns that `curves` go through, all of them of one bone's
/// `rotation_euler` or `rotation_quaternion`.
pub(super) fn turns_of(curves: &[&FCurve], euler: bool) -> Vec<TurnKey> {
    let at = |frame: f64, index: u8, none: f64| {
        let curve = curves.iter().find(|c| c.path.index == Some(index));
        curve.and_then(|c| c.evaluate(frame)).unwrap_or(none)
    };
    let turn = |frame: f64| match euler {
        true => animation::from_euler(DVec3::new(
            at(frame, 0, 0.0),
            at(frame, 1, 0.0),
            at(frame, 2, 0.0),
        )),
        false => {
            let q = DQuat::from_xyzw(
                at(frame, 1, 0.0),
                at(frame, 2, 0.0),
                at(frame, 3, 0.0),
                at(frame, 0, 1.0),
            );
            match q.length_squared() > 1e-24 {
                true => q.normalize(),
                false => DQuat::IDENTITY,
            }
        }
    };
    let keys = frames_of(curves).into_iter();
    keys.map(|k| TurnKey {
        frame: k.frame,
        turn: turn(k.frame),
        interpolation: k.interpolation,
        easing: k.easing,
        selected: k.selected,
    })
    .collect()
}

/// The places that `curves` go through, all of them of one `location`.
pub(super) fn places_of(curves: &[&FCurve]) -> Vec<(Keyframe, DVec3)> {
    let at = |frame: f64, index: u8| {
        let curve = curves.iter().find(|c| c.path.index == Some(index));
        curve.and_then(|c| c.evaluate(frame)).unwrap_or(0.0)
    };
    let keys = frames_of(curves).into_iter();
    keys.map(|k| {
        let place = DVec3::new(at(k.frame, 0), at(k.frame, 1), at(k.frame, 2));
        (*k, place)
    })
    .collect()
}

/// `turns` as the numbers of the curves that hold them, each going on from
/// the one before: the same side of a quaternion's two, the nearest angles.
pub(super) fn numbers_of(turns: &[TurnKey], euler: bool) -> Vec<Vec<f64>> {
    let (mut last, mut angles) = (None::<DQuat>, DVec3::ZERO);
    let numbers = |key: &TurnKey| {
        if euler {
            angles = animation::nearest_euler(key.turn, angles);
            return angles.to_array().to_vec();
        }
        let turn = match last {
            Some(last) if last.dot(key.turn) < 0.0 => -key.turn,
            _ => key.turn,
        };
        last = Some(turn);
        vec![turn.w, turn.x, turn.y, turn.z]
    };
    turns.iter().map(numbers).collect()
}

/// Keys `turns` on `bone`'s curves of that kind.
pub(super) fn write_turns(action: &mut Action, bone: &str, euler: bool, turns: &[TurnKey]) {
    let path = animation::bone_path(bone, turn_property(euler));
    for (key, row) in turns.iter().zip(numbers_of(turns, euler)) {
        for (index, value) in row.into_iter().enumerate() {
            action.curve_mut(&path, index as u8).put(Keyframe {
                selected: key.selected,
                easing: key.easing,
                ..Keyframe::new(key.frame, value, key.interpolation)
            });
        }
    }
}

/// Has the keys of `bone`'s turn in `action` be of the other kind. The keys
/// are where they were and go on as they did; handles set by hand are not
/// what they were on other numbers, and are left to themselves again.
fn convert(action: &mut Action, bone: &str, to_euler: bool) -> bool {
    let from = animation::bone_path(bone, turn_property(!to_euler));
    let curves: Vec<&FCurve> = action.curves.iter().collect();
    let curves: Vec<&FCurve> = curves
        .into_iter()
        .filter(|c| *c.path.property == *from)
        .collect();
    let Some(first) = curves.first() else {
        return false;
    };
    let on = first.extrapolation;
    let turns = turns_of(&curves, !to_euler);
    let to = animation::bone_path(bone, turn_property(to_euler));
    action
        .curves
        .retain(|c| *c.path.property != *from && *c.path.property != *to);
    write_turns(action, bone, to_euler, &turns);
    for curve in &mut action.curves {
        if *curve.path.property == *to {
            curve.extrapolation = on;
        }
    }
    true
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RotationModeParams {
    /// Which bones, by name, with a comma between them and `*` for any
    /// letters: "Hips, Spine*". Empty: those selected.
    pub bones: String,
    /// "euler" keys a turn as angles about X, then Y, then Z, one curve for
    /// each: easy to read and to shape. "quaternion" goes the short way and
    /// never locks up.
    #[param(variants("quaternion", "euler"))]
    pub mode: u32,
}

/// Has bones keyed as angles or as quaternions, the keys they have with them.
pub struct RotationMode;

impl Operator for RotationMode {
    type Params = RotationModeParams;
    fn id() -> &'static str {
        "pose.rotation_mode"
    }
    fn label() -> &'static str {
        "Rotation Mode"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed_object(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some(object) = posed_object(d) else {
            return Ok(OpResult::Cancelled);
        };
        let bones = super::anim::bones_meant(d, object, &params.bones)?;
        let euler = params.mode == 1;
        let Some(o) = d.object(object) else {
            return Ok(OpResult::Cancelled);
        };
        let bones: Vec<String> = bones
            .into_iter()
            .filter(|b| o.pose.is_euler(b) != euler)
            .collect();
        if bones.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        // What its strips play as well as what it has in hand.
        let mut actions: Vec<_> = o.action.into_iter().collect();
        for strip in &o.nla {
            if !actions.contains(&strip.action) {
                actions.push(strip.action);
            }
        }
        let d = doc.document_mut();
        for id in actions {
            let Some(mut action) = d.action(id).cloned() else {
                continue;
            };
            let mut changed = false;
            for bone in &bones {
                changed |= convert(&mut action, bone, euler);
            }
            if let (true, Some(a)) = (changed, d.action_mut(id)) {
                *a = action;
            }
        }
        if let Some(o) = d.object_mut(object) {
            for bone in &bones {
                let entry = o.pose.entry(bone);
                entry.euler = euler.then(|| animation::to_euler(entry.transform.rotation));
            }
        }
        Ok(OpResult::Finished)
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<RotationMode>();
}
