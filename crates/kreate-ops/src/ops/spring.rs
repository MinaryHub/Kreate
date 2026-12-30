//! Tails, hair, ears, coats: bones that come after what they hang from.
//!
//! What an animator keys last and by hand, a chain at a time: the tail goes
//! where the hips went a moment ago, swings past and settles. Each bone's tip
//! is a weight on a spring that pulls it to where the keys have it; what
//! comes of that is written as keys, to be looked at, shaped or undone. Run
//! again, it starts from the keys that are there, so other numbers are tried
//! by changing the last step and not by a second one on top.

use kreate_math::{DAffine3, DQuat, DVec3};
use kreate_scene::animation::{self, Easing, Interpolation, SAME_FRAME};
use kreate_scene::armature;
use kreate_scene::{DocMut, Document};

use super::bone_turns::{turn_property, write_turns, TurnKey};
use super::pose::posed_object;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

/// Longer than this is no shot, and a mistyped number.
const MOST_FRAMES: i64 = 20_000;

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SpringParams {
    /// Which bones swing, by name, with a comma between them and `*` for any
    /// letters: "Tail*". Empty: those selected. A bone and the ones below it
    /// make a chain.
    pub bones: String,
    /// The first frame and the last. Left out, the ones that play.
    pub start: i64,
    pub end: i64,
    /// How many times a second it would swing to and fro: 1 is long and
    /// heavy, 5 short and stiff.
    #[param(min = 0.1, max = 30.0, soft_max = 10.0)]
    pub frequency: f64,
    /// How soon it comes to rest: 0 swings on and on, 1 comes after without
    /// swinging past.
    #[param(min = 0.0, max = 2.0, soft_max = 1.0)]
    pub damping: f64,
    /// How much it is pulled down, 1 as by the earth. The pose hangs already,
    /// so by itself there is none.
    #[param(min = -10.0, max = 10.0, soft_min = 0.0, soft_max = 1.0)]
    pub gravity: f64,
    /// How much of the swing is taken: 0.5 is half of it.
    #[param(min = 0.0, max = 2.0, soft_max = 1.0)]
    pub amount: f64,
    /// The furthest it goes from where its keys have it.
    #[param(unit = "angle", min = 0.0, max = 3.1)]
    pub limit: f64,
    /// For a walk that repeats: the last frame goes over into the first.
    pub cyclic: bool,
}

impl Default for SpringParams {
    fn default() -> Self {
        Self {
            bones: String::new(),
            start: 1,
            end: 250,
            frequency: 2.5,
            damping: 0.25,
            gravity: 0.0,
            amount: 1.0,
            limit: 1.2,
            cyclic: false,
        }
    }
}

/// A frame of a bone taken apart, to be somewhere between two of them.
#[derive(Clone, Copy)]
struct Apart {
    scale: DVec3,
    turn: DQuat,
    place: DVec3,
}

impl Apart {
    fn of(frame: &DAffine3) -> Self {
        let (scale, turn, place) = frame.to_scale_rotation_translation();
        Self { scale, turn, place }
    }

    fn towards(&self, other: &Self, t: f64) -> DAffine3 {
        DAffine3::from_scale_rotation_translation(
            self.scale.lerp(other.scale, t),
            self.turn.slerp(other.turn, t),
            self.place.lerp(other.place, t),
        )
    }
}

/// One bone's tip as it swings.
struct Tip {
    bone: usize,
    parent: Option<usize>,
    /// Which of the tips its parent's is, where that swings too.
    above: Option<usize>,
    length: f64,
    at: DVec3,
    going: DVec3,
    /// Where its head was a moment ago.
    head: DVec3,
}

/// Has bones come after what they hang from, as on a spring: tails, hair,
/// ears, a coat. The movement is written as keys.
pub struct BakeSpring;

impl Operator for BakeSpring {
    type Params = SpringParams;
    fn id() -> &'static str {
        "pose.bake_spring"
    }
    fn label() -> &'static str {
        "Spring Bones"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed_object(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let (start, end) = doc.playback.range();
        Some(SpringParams {
            start: i64::from(start),
            end: i64::from(end),
            ..Default::default()
        })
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
        let names = super::anim::bones_meant(d, object, &params.bones)?;
        let (start, end) = (params.start, params.end);
        if end <= start || end - start > MOST_FRAMES {
            return Err(OpError::Failed(format!(
                "from frame {start} to {end} is no stretch to swing in"
            )));
        }
        let numbers = [
            params.frequency,
            params.damping,
            params.gravity,
            params.amount,
            params.limit,
        ];
        if !numbers.iter().all(|v| v.is_finite()) || params.frequency <= 0.0 {
            return Ok(OpResult::Cancelled);
        }
        let Some((_, armature)) = d.armature_of(object) else {
            return Ok(OpResult::Cancelled);
        };
        let armature = armature.clone();
        let mut bones: Vec<usize> = names
            .iter()
            .filter_map(|name| armature.bone_index(name))
            .collect();
        bones.sort_unstable();

        // Where the keys have every bone, frame by frame.
        let mut played = d.clone();
        let mut frames: Vec<Vec<Apart>> = Vec::new();
        let mut worlds: Vec<DAffine3> = Vec::new();
        for frame in start..=end {
            played.animate(frame as f64);
            let posed = played.posed_bones(object);
            frames.push(posed.iter().map(Apart::of).collect());
            worlds.push(played.world_transform(object));
        }
        let mut tips: Vec<Tip> = Vec::new();
        for &bone in &bones {
            let first = &frames[0][bone];
            let along = first.turn * (DVec3::Y * first.scale) * armature.bones[bone].length();
            let second = &frames[1][bone];
            let then = second.turn * (DVec3::Y * second.scale) * armature.bones[bone].length();
            let fps = d.playback.fps.max(1.0);
            let parent = armature.bones[bone].parent;
            tips.push(Tip {
                bone,
                parent,
                above: parent.and_then(|p| tips.iter().position(|t| t.bone == p)),
                length: along.length(),
                at: first.place + along,
                going: (second.place + then - first.place - along) * fps,
                head: first.place,
            });
        }

        let fps = d.playback.fps.max(1.0);
        let pull = std::f64::consts::TAU * params.frequency;
        // Short enough for the spring to be followed: a tenth of a radian.
        let steps = (pull / fps / 0.1).ceil().clamp(1.0, 64.0) as usize;
        let dt = 1.0 / fps / steps as f64;
        let down = DVec3::Z * -9.81 * params.gravity;
        let last = frames.len() - 1;
        // Where each comes out, at every frame.
        let mut out: Vec<Vec<DAffine3>> = vec![Vec::new(); frames.len()];
        let still: Vec<DAffine3> = bones
            .iter()
            .map(|&b| frames[0][b].towards(&frames[0][b], 0.0))
            .collect();
        out[0] = still;
        // Round and round until the beginning is what the end goes over into.
        let rounds = if params.cyclic { 4 } else { 1 };
        for _ in 0..rounds {
            for to in 1..=last {
                let (from, to_frame) = (&frames[to - 1], &frames[to]);
                let mut now: Vec<DAffine3> = Vec::new();
                for step in 1..=steps {
                    let t = step as f64 / steps as f64;
                    let keyed = |b: usize| from[b].towards(&to_frame[b], t);
                    now.clear();
                    for tip in &mut tips {
                        // Where its keys have it on its parent as that is.
                        let own = keyed(tip.bone);
                        let goal = match (tip.parent, tip.above) {
                            (Some(p), Some(above)) => now[above] * keyed(p).inverse() * own,
                            _ => own,
                        };
                        let head = goal.translation;
                        let along = goal
                            .transform_point3(DVec3::Y * armature.bones[tip.bone].length())
                            - head;
                        let force = (head + along - tip.at) * pull * pull
                            - tip.going * 2.0 * params.damping * pull
                            + down;
                        tip.going += force * dt;
                        let mut to_tip = tip.at + tip.going * dt - head;
                        // No longer than the bone, and no further than it may.
                        let straight = along.normalize_or(DVec3::Y);
                        let away = to_tip.normalize_or(straight);
                        let angle = straight.angle_between(away);
                        let away = match angle > params.limit {
                            true => {
                                let arc = DQuat::from_rotation_arc(straight, away);
                                DQuat::IDENTITY.slerp(arc, params.limit / angle) * straight
                            }
                            false => away,
                        };
                        to_tip = away * tip.length;
                        let head_going = (head - tip.head) / dt;
                        let going = tip.going - head_going;
                        tip.going = going - away * going.dot(away) + head_going;
                        (tip.at, tip.head) = (head + to_tip, head);
                        let arc = DQuat::from_rotation_arc(straight, away);
                        let (axis, angle) = arc.to_axis_angle();
                        let turn = DQuat::from_axis_angle(axis, angle * params.amount);
                        now.push(
                            DAffine3::from_translation(head)
                                * DAffine3::from_quat(turn)
                                * DAffine3::from_translation(-head)
                                * goal,
                        );
                    }
                }
                out[to] = now;
            }
            if params.cyclic {
                out[0] = out[last].clone();
            }
        }

        // As what each is turned by on the bone above it.
        let turns: Vec<Vec<TurnKey>> = tips
            .iter()
            .enumerate()
            .map(|(i, tip)| {
                (0..=last)
                    .map(|f| {
                        let into = worlds[f].inverse();
                        let mut posed: Vec<DAffine3> =
                            frames[f].iter().map(|b| into * b.towards(b, 0.0)).collect();
                        for (tip, there) in tips.iter().zip(&out[f]) {
                            posed[tip.bone] = into * *there;
                        }
                        let frame = into * out[f][i];
                        let pose = armature::pose_for_frame(&armature, &posed, tip.bone, frame);
                        TurnKey {
                            frame: (start + f as i64) as f64,
                            turn: pose.rotation.normalize(),
                            interpolation: Interpolation::Linear,
                            easing: Easing::Auto,
                            selected: true,
                        }
                    })
                    .collect()
            })
            .collect();
        let Some(pose) = d.object(object).map(|o| o.pose.clone()) else {
            return Ok(OpResult::Cancelled);
        };
        let held = |name: &str| {
            pose.ik.iter().any(|c| c.bone == name && c.enabled)
                || pose.constraints.iter().any(|c| c.bone == name && c.enabled)
        };
        if tips.iter().any(|t| held(&armature.bones[t.bone].name)) {
            crate::report::say(
                "some of these bones have IK or a constraint, which goes over what is keyed here",
            );
        }
        let d = doc.document_mut();
        let action = super::anim::object_action(d, object);
        let Some(action) = action.and_then(|a| d.action_mut(a)) else {
            return Ok(OpResult::Cancelled);
        };
        let within = (start as f64 - SAME_FRAME)..=(end as f64 + SAME_FRAME);
        let mut paths = Vec::new();
        for (tip, turns) in tips.iter().zip(&turns) {
            let name = &armature.bones[tip.bone].name;
            let euler = pose.is_euler(name);
            let path = animation::bone_path(name, turn_property(euler));
            for curve in &mut action.curves {
                if *curve.path.property == *path {
                    curve.keys.retain(|k| !within.contains(&k.frame));
                }
            }
            write_turns(action, name, euler, turns);
            paths.push(path);
        }
        super::anim::show(d, object, &paths);
        crate::report::say(format!(
            "{} bones swing from frame {start} to {end}",
            tips.len()
        ));
        Ok(OpResult::Finished)
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<BakeSpring>();
}
