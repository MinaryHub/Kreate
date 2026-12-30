//! A key between two keys: the breakdown.
//!
//! An animator blocks a movement in poses and then says, for the frame
//! between two of them, which one it favours: nearly there already, still
//! hanging back. That is one number, and this is the tool that takes it.

use std::collections::BTreeMap;

use kreate_math::DQuat;
use kreate_scene::animation::{self, FCurve, Interpolation, SAME_FRAME};
use kreate_scene::{DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct TweenParams {
    /// Which frame is keyed. The application fills in the one the timeline is
    /// on.
    pub frame: f64,
    /// How far: for "between", 0 is the key before, 1 the key after, and
    /// 0.5 half of each; more than 1 goes past it and less than 0 back
    /// behind. For the others, how much of the way.
    #[param(min = -2.0, max = 3.0, soft_min = 0.0, soft_max = 1.0)]
    pub factor: f64,
    /// "between" mixes the keys before and after. "relax" goes from what it
    /// is now towards what it would be with no key there, "push" away from
    /// that.
    #[param(variants("between", "relax", "push"))]
    pub mode: u32,
}

impl Default for TweenParams {
    fn default() -> Self {
        Self {
            frame: 1.0,
            factor: 0.5,
            mode: 0,
        }
    }
}

/// `a` to `b` by `t`, which may be more than all of the way.
fn mix(a: &[f64], b: &[f64], t: f64, quaternion: bool) -> Vec<f64> {
    if !quaternion {
        return a.iter().zip(b).map(|(a, b)| a + (b - a) * t).collect();
    }
    let turn = |v: &[f64]| {
        let q = DQuat::from_xyzw(v[1], v[2], v[3], v[0]);
        match q.length_squared() > 1e-24 {
            true => q.normalize(),
            false => DQuat::IDENTITY,
        }
    };
    let (from, mut to) = (turn(a), turn(b));
    if from.dot(to) < 0.0 {
        to = -to;
    }
    // About the axis between them, so that past the end it goes on turning.
    let way = (to * from.inverse()).to_scaled_axis() * t;
    let mixed = DQuat::from_scaled_axis(way) * from;
    vec![mixed.w, mixed.x, mixed.y, mixed.z]
}

/// What a property's curves are at a frame.
fn values(curves: &[&FCurve], frame: f64) -> Option<Vec<f64>> {
    curves.iter().map(|c| c.evaluate(frame)).collect()
}

/// What `object` has of the property at `path` as it stands.
fn stands(doc: &Document, object: ObjectId, path: &str) -> Option<Vec<f64>> {
    let o = doc.object(object)?;
    if let Some(key) = animation::parse_shape_path(path) {
        let key = o.shape_keys.iter().find(|k| k.name == key)?;
        return Some(vec![f64::from(key.value)]);
    }
    if let Some((bone, what)) = animation::parse_bone_path(path) {
        return super::anim::read_pose(&o.pose, bone, what);
    }
    Some(o.channel(path)?.to_array().to_vec())
}

/// Keys a frame between two keys, nearer the one or the other: on the
/// selected bones while posing, every bone with none selected, and on the
/// selected objects otherwise.
pub struct Tween;

impl Operator for Tween {
    type Params = TweenParams;
    fn id() -> &'static str {
        "anim.tween"
    }
    fn label() -> &'static str {
        "Breakdown"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        let mut selected = doc.selection.objects.iter();
        selected.any(|id| doc.object(*id).is_some_and(|o| o.action.is_some()))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let (frame, factor) = (params.frame, params.factor);
        if !frame.is_finite() || !factor.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let posing = ctx.mode.acts_on() == crate::mode::ActsOn::Bones;
        let objects = match posing {
            true => super::pose::posed_object(doc.document())
                .into_iter()
                .collect(),
            false => doc.document().selection.objects.clone(),
        };
        let mut keyed = false;
        for object in objects {
            let d = doc.document();
            let Some(id) = d.object(object).and_then(|o| o.action) else {
                continue;
            };
            let Some(action) = d.action(id) else { continue };
            let bones = match posing {
                true => super::anim::selected_bones(d, object),
                false => Vec::new(),
            };
            let mut properties: BTreeMap<&str, Vec<&FCurve>> = BTreeMap::new();
            for curve in &action.curves {
                let path: &str = &curve.path.property;
                let bone = animation::parse_bone_path(path);
                let meant = match (posing, bone) {
                    // On or off has no between.
                    _ if path.ends_with("].enabled") || path.ends_with(".ik.enabled") => false,
                    (true, Some((bone, _))) => bones.is_empty() || bones.iter().any(|b| b == bone),
                    (true, None) => false,
                    (false, _) => true,
                };
                if meant {
                    properties.entry(path).or_default().push(curve);
                }
            }
            let mut put: Vec<(String, u8, f64, Interpolation)> = Vec::new();
            for (path, mut curves) in properties {
                curves.sort_by_key(|c| c.path.index);
                let keys = || curves.iter().flat_map(|c| &c.keys);
                let before = keys().filter(|k| k.frame < frame - SAME_FRAME);
                let before = before.max_by(|a, b| a.frame.total_cmp(&b.frame));
                let after = keys().filter(|k| k.frame > frame + SAME_FRAME);
                let after = after.min_by(|a, b| a.frame.total_cmp(&b.frame));
                let (Some(before), Some(after)) = (before, after) else {
                    continue;
                };
                let ends = (values(&curves, before.frame), values(&curves, after.frame));
                let (Some(from), Some(to)) = ends else {
                    continue;
                };
                let quaternion = path.ends_with(".rotation_quaternion") && curves.len() == 4;
                let value = match params.mode {
                    0 => mix(&from, &to, factor, quaternion),
                    mode => {
                        // As it would go with no key here, and as it is.
                        let without = curves.iter().map(|c| {
                            let mut c = (*c).clone();
                            c.remove(frame);
                            c.evaluate(frame)
                        });
                        let Some(without) = without.collect::<Option<Vec<f64>>>() else {
                            continue;
                        };
                        let now = match (d.playback.frame - frame).abs() < SAME_FRAME {
                            true => stands(d, object, path).filter(|v| v.len() == curves.len()),
                            false => None,
                        };
                        let Some(now) = now.or_else(|| values(&curves, frame)) else {
                            continue;
                        };
                        let way = if mode == 1 { factor } else { -factor };
                        mix(&now, &without, way, quaternion)
                    }
                };
                // On the curves' side of the sphere, as every key of a turn.
                let there = values(&curves, frame).unwrap_or_default();
                let across: f64 = there.iter().zip(&value).map(|(a, b)| a * b).sum();
                let side = if quaternion && across < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                let how = match before.interpolation {
                    // Each half would ease by itself, and stop in between.
                    eased if eased.is_easing() => Interpolation::Bezier,
                    how => how,
                };
                for (curve, value) in curves.iter().zip(value) {
                    let index = curve.path.index.unwrap_or(0);
                    put.push((path.to_string(), index, value * side, how));
                }
            }
            if put.is_empty() {
                continue;
            }
            let d = doc.document_mut();
            let Some(action) = d.action_mut(id) else {
                continue;
            };
            for (path, index, value, how) in &put {
                action.curve_mut(path, *index).insert(frame, *value, *how);
            }
            if (d.playback.frame - frame).abs() < SAME_FRAME {
                let paths: Vec<String> = put.into_iter().map(|(path, ..)| path).collect();
                super::anim::show(d, object, &paths);
            }
            keyed = true;
        }
        if !keyed {
            crate::report::say(
                "nothing here has a key before this frame and one after it: there is no between",
            );
        }
        Ok(match keyed {
            true => OpResult::Finished,
            false => OpResult::Cancelled,
        })
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<Tween>();
}
