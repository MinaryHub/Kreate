//! Movements out of files, put on a skeleton or a face as keys.
//!
//! What a studio recorded, what a library gives away, what a program made
//! out of a sentence or a voice: the numbers are somebody else's, on somebody
//! else's body, and what lands here is ordinary keyframes on the skeleton
//! that is active — to be edited, sped up, blended and undone like any.
//! Fitting one body's movement to another is [`kreate_scene::retarget`]'s.
//!
//! A file's path rides in the parameters and not what is in it, as with an
//! import.

use std::path::Path;

use kreate_io::motion::{motion_of, parse_face_motion, read_motion, FaceMotion};
use kreate_ops_derive::OpParams;
use kreate_scene::animation::{self, FCurve, Interpolation, Keyframe};
use kreate_scene::armature::Pose;
use kreate_scene::retarget::{fit, Place, Track, Wish};
use kreate_scene::{DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<ApplyMotion>();
    registry.register::<ApplyFaceMotion>();
}

fn failed(why: impl Into<String>) -> OpError {
    OpError::Failed(why.into())
}

/// The skeleton that is active, or the one the active mesh follows; for a
/// person without one, the one it could have.
fn rig_meant(d: &Document) -> Option<ObjectId> {
    let active = d.selection.active?;
    if d.armature_of(active).is_some() {
        return Some(active);
    }
    let rig = d.object_by_uid(d.object(active)?.skin?)?;
    d.armature_of(rig).map(|_| rig)
}

/// Whether there is a body for a movement: a skeleton, or a person, who is
/// given one.
pub fn moves(d: &Document) -> bool {
    let person = |id| super::human::person(d, id).is_some();
    rig_meant(d).is_some() || d.selection.active.is_some_and(person)
}

/// The mesh whose face it is: with shape keys, or a person, who is given
/// them. A skeleton's is the mesh that follows it.
fn face_meant(d: &Document) -> Option<ObjectId> {
    let active = d.selection.active?;
    if let Some((person, _)) = super::human::person(d, active) {
        return Some(person);
    }
    let has = |id: ObjectId| d.object(id).is_some_and(|o| !o.shape_keys.is_empty());
    if has(active) {
        return Some(active);
    }
    d.armature_of(active)?;
    let rig = d.object_uid(active)?;
    let skinned = d.objects().filter(|(_, o)| o.skin == Some(rig));
    skinned.map(|(id, _)| id).find(|id| has(*id))
}

/// Whether there is a face for a movement.
pub fn has_face(d: &Document) -> bool {
    face_meant(d).is_some()
}

/// Puts `values` on a curve from frame `start` on, one a frame, in place of
/// what it had there. A value that is as the ones round it is left out: the
/// line between them passes through it.
fn write(curve: &mut FCurve, start: f64, values: &[f64]) {
    curve
        .keys
        .retain(|k| k.frame < start - animation::SAME_FRAME);
    let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
    for (i, &value) in values.iter().enumerate() {
        let alike = i > 0
            && same(values[i - 1], value)
            && values.get(i + 1).is_some_and(|next| same(*next, value));
        if !alike {
            curve.keys.push(Keyframe {
                selected: true,
                ..Keyframe::new(start + i as f64, value, Interpolation::Linear)
            });
        }
    }
}

/// The timeline is made long enough to show all of it.
fn lengthen(d: &mut Document, last: f64) {
    let last = last.ceil() as i32;
    if last > d.playback.end {
        d.playback.end = last;
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct MotionParams {
    /// The file with the movement: a .bvh, or an .fbx, .glb, .dae, .usd or
    /// .kreate in which a skeleton moves.
    pub path: String,
    /// In place of a file: the name of another skeleton in the scene, whose
    /// movement is taken.
    pub copy_from: String,
    /// The frame it begins in. What the bones did from there on is replaced.
    pub start: f64,
    /// "here" goes on from where the body stands and the way it looks,
    /// "recorded" is where the file has it, "on_the_spot" takes the steps and
    /// gets nowhere, as a walk that is to repeat does.
    #[param(variants("here", "recorded", "on_the_spot"))]
    pub place: u32,
    /// Seconds of the movement to leave out at its beginning.
    #[param(min = 0.0)]
    pub skip: f64,
    /// How many seconds of it to take; 0 is all of them.
    #[param(min = 0.0)]
    pub seconds: f64,
    /// 2 is twice as fast.
    #[param(min = 0.05, max = 20.0)]
    pub speed: f64,
    /// Frames in which the body goes over from how it stood to the movement.
    #[param(min = 0.0, max = 1000.0)]
    pub blend: f64,
}

impl Default for MotionParams {
    fn default() -> Self {
        Self {
            path: String::new(),
            copy_from: String::new(),
            start: 1.0,
            place: 0,
            skip: 0.0,
            seconds: 0.0,
            speed: 1.0,
            blend: 0.0,
        }
    }
}

/// Moves the active skeleton, or the active person, as a recorded body moved:
/// motion capture, an animation library's file, another skeleton in the
/// scene. The joints are matched by their names, whoever gave them, and the
/// steps are as long as the legs here. Keys land on the bones.
pub struct ApplyMotion;

impl Operator for ApplyMotion {
    type Params = MotionParams;
    fn id() -> &'static str {
        "anim.motion"
    }
    fn label() -> &'static str {
        "Motion from File"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        moves(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let start = params.start.round();
        if !start.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let (path, from) = (params.path.trim(), params.copy_from.trim());
        let motion = match (path, from) {
            ("", "") => return Err(failed("`path` says which file the movement is in")),
            ("", from) => {
                let d = doc.document();
                let id = super::object_asked(d, from)?;
                // Its skin was named, or a person: what moves is under it.
                let rig = match d.armature_of(id) {
                    Some(_) => Some(id),
                    None => d
                        .object(id)
                        .and_then(|o| o.skin)
                        .and_then(|u| d.object_by_uid(u)),
                };
                rig.and_then(|rig| motion_of(d, rig))
                    .ok_or_else(|| failed(format!("{from:?} is no skeleton that moves")))?
            }
            (path, _) => read_motion(Path::new(path))
                .map_err(|why| failed(format!("no movement from {path}: {why}")))?,
        };
        let d = doc.document_mut();
        let rig = match rig_meant(d) {
            Some(rig) => rig,
            None => super::human::give(d, |person| person.skeleton = true)?
                .and_then(|person| super::human::skeleton_of(d, person))
                .ok_or_else(|| failed("select a person or a skeleton"))?,
        };
        let (_, armature) = d.armature_of(rig).ok_or_else(|| failed("it is gone"))?;
        let armature = armature.clone();
        // How it stands in the frame the movement begins in.
        let mut pose: Pose = d.object(rig).map(|o| o.pose.clone()).unwrap_or_default();
        let action = d.object(rig).and_then(|o| o.action);
        if let Some(action) = action.and_then(|a| d.action(a)) {
            animation::apply_to_pose(action, start, &mut pose);
        }
        let fps = d.playback.fps;
        let wish = Wish {
            place: match params.place {
                1 => Place::Recorded,
                2 => Place::OnTheSpot,
                _ => Place::Here,
            },
            from: params.skip,
            seconds: params.seconds,
            speed: params.speed,
            fps,
        };
        let mut tracks = fit(&motion, &armature, &pose, &wish).map_err(failed)?;
        let frames = tracks.first().map_or(0, |t| t.turns.len());
        if frames == 0 {
            return Err(failed("none of its joints is one of this skeleton's bones"));
        }
        for track in &mut tracks {
            let was = pose.transform(&armature.bones[track.bone].name);
            go_over(track, was.translation, was.rotation, params.blend);
        }
        let action = super::anim::object_action(d, rig)
            .and_then(|a| d.action_mut(a))
            .ok_or_else(|| failed("it cannot be animated"))?;
        for track in &tracks {
            let bone = &armature.bones[track.bone].name;
            // In the kind the bone is keyed in.
            let euler = pose.is_euler(bone);
            let path = animation::bone_path(bone, super::bone_turns::turn_property(euler));
            let mut angles = pose.get(bone).map(|b| b.angles()).unwrap_or_default();
            let rows: Vec<Vec<f64>> = track
                .turns
                .iter()
                .map(|q| {
                    if !euler {
                        return vec![q.w, q.x, q.y, q.z];
                    }
                    angles = animation::nearest_euler(*q, angles);
                    angles.to_array().to_vec()
                })
                .collect();
            for i in 0..rows[0].len() {
                let values: Vec<f64> = rows.iter().map(|row| row[i]).collect();
                write(action.curve_mut(&path, i as u8), start, &values);
            }
            if track.places.is_empty() {
                continue;
            }
            let path = animation::bone_path(bone, "location");
            for i in 0..3u8 {
                let values: Vec<f64> = track.places.iter().map(|p| p[usize::from(i)]).collect();
                write(action.curve_mut(&path, i), start, &values);
            }
        }
        let last = start + (frames - 1) as f64;
        lengthen(d, last);
        // Seen at once, wherever the timeline is.
        let now = d.playback.frame;
        d.animate(now);
        crate::report::say(format!(
            "{} of {} bones move from frame {start} to {last}, {:.1} seconds",
            tracks.len(),
            armature.bones.len(),
            (frames - 1) as f64 / fps.max(1.0),
        ));
        Ok(OpResult::Finished)
    }
}

/// Begins a track where the bone was, and is wholly the track after `blend`
/// frames.
fn go_over(track: &mut Track, place: kreate_math::DVec3, turn: kreate_math::DQuat, blend: f64) {
    if !(blend.is_finite() && blend > 0.0) {
        return;
    }
    let much = |frame: usize| {
        let t = (frame as f64 / blend).min(1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // Of the two numbers for one turn, those nearer the track's.
    let turn = match track.turns.first() {
        Some(first) if first.dot(turn) < 0.0 => -turn,
        _ => turn,
    };
    let going = blend.ceil() as usize;
    for (frame, to) in track.turns.iter_mut().enumerate().take(going) {
        *to = turn.slerp(*to, much(frame)).normalize();
    }
    for (frame, to) in track.places.iter_mut().enumerate().take(going) {
        *to = place.lerp(*to, much(frame));
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct FaceMotionParams {
    /// The table with the face's movement, a .csv: a column for each
    /// expression (jawOpen, eyeBlinkLeft...) and a line for each moment, as
    /// face capture on a phone writes it.
    pub path: String,
    /// The frame it begins in. What these expressions did from there on is
    /// replaced.
    pub start: f64,
    /// How strongly: 1 as it was recorded.
    #[param(min = 0.0, max = 3.0)]
    pub strength: f64,
    /// 2 is twice as fast.
    #[param(min = 0.05, max = 20.0)]
    pub speed: f64,
}

impl Default for FaceMotionParams {
    fn default() -> Self {
        Self {
            path: String::new(),
            start: 1.0,
            strength: 1.0,
            speed: 1.0,
        }
    }
}

/// Moves the face of the active person, or the shape keys of the active mesh,
/// as a recorded face moved. The columns go to the shape keys of the same
/// names, and keys land on them.
pub struct ApplyFaceMotion;

/// `eyeBlink_L`, `EyeBlinkLeft`: one name.
fn plain(name: &str) -> String {
    let small = |name: &str| -> String {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    match (name.strip_suffix("_L"), name.strip_suffix("_R")) {
        (Some(stem), _) => small(stem) + "left",
        (_, Some(stem)) => small(stem) + "right",
        _ => small(name),
    }
}

impl Operator for ApplyFaceMotion {
    type Params = FaceMotionParams;
    fn id() -> &'static str {
        "anim.face_motion"
    }
    fn label() -> &'static str {
        "Face Motion from File"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        has_face(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let start = params.start.round();
        if !(start.is_finite() && params.strength.is_finite()) {
            return Ok(OpResult::Cancelled);
        }
        let path = params.path.trim();
        let read = |path: &str| -> Result<FaceMotion, String> {
            let bytes = std::fs::read(path).map_err(|e| format!("cannot read: {e}"))?;
            parse_face_motion(&String::from_utf8_lossy(&bytes))
        };
        let face = read(path).map_err(|why| failed(format!("no movement from {path}: {why}")))?;
        let d = doc.document_mut();
        let id =
            face_meant(d).ok_or_else(|| failed("select a person, or a mesh with shape keys"))?;
        if super::human::person(d, id).is_some() {
            super::human::give(d, |person| person.expressions = true)?;
        }
        let keys: Vec<String> = d
            .object(id)
            .map(|o| o.shape_keys.iter().map(|k| k.name.clone()).collect())
            .unwrap_or_default();
        // Which column is whose.
        let columns: Vec<String> = face.names.iter().map(|name| plain(name)).collect();
        let matched: Vec<(usize, &String)> = keys
            .iter()
            .filter_map(|key| Some((columns.iter().position(|c| *c == plain(key))?, key)))
            .collect();
        if matched.is_empty() {
            return Err(failed(format!(
                "none of its columns is a shape key here: it has {}",
                face.names[..face.names.len().min(8)].join(", ")
            )));
        }
        let speed = match params.speed {
            speed if speed.is_finite() && speed > 0.0 => speed,
            _ => 1.0,
        };
        let fps = d.playback.fps;
        let seconds = face.seconds.last().copied().unwrap_or(0.0);
        let frames = (seconds / speed * fps + 0.01).floor();
        if frames > 1e5 {
            return Err(failed("it is over an hour long: cut it into parts"));
        }
        let action = super::anim::object_action(d, id)
            .and_then(|a| d.action_mut(a))
            .ok_or_else(|| failed("it cannot be animated"))?;
        let mut moving = 0;
        for (column, key) in &matched {
            let values: Vec<f64> = (0..=frames as usize)
                .map(|frame| {
                    let up = face.at(*column, frame as f64 / fps * speed) * params.strength;
                    // To a ten-thousandth: what is under it is not seen, and
                    // a face that is still has no keys.
                    (up.clamp(0.0, 1.0) * 1e4).round() / 1e4
                })
                .collect();
            let path = animation::shape_path(key);
            let there = action
                .curves
                .iter()
                .any(|c| c.path.property.as_ref() == path);
            let still = values.iter().all(|v| *v < 0.005);
            if still && !there {
                continue;
            }
            moving += usize::from(!still);
            write(action.curve_mut(&path, 0), start, &values);
        }
        let last = start + frames;
        lengthen(d, last);
        let now = d.playback.frame;
        d.animate(now);
        crate::report::say(format!(
            "{moving} expressions move from frame {start} to {last}, {:.1} seconds",
            frames / fps.max(1.0)
        ));
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::OperatorRegistry;
    use kreate_math::{DMat3, DQuat, DVec3};
    use kreate_scene::armature::posed;

    fn run(doc: &mut Document, line: &str) -> Result<OpResult, String> {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let ctx = Context { mode: Mode::Object };
        let call = crate::script::parse_call(&r, line).map_err(|e| e.to_string())?;
        History::new()
            .dispatch(&r, doc, &ctx, call.op_id, &call.params)
            .map_err(|e| e.to_string())
    }

    fn turn_of(q: DQuat) -> String {
        // Z, X and Y inside one another, as a BVH's channels here are.
        let m = DMat3::from_quat(q);
        let x = m.y_axis.z.clamp(-1.0, 1.0).asin();
        let y = (-m.x_axis.z).atan2(m.z_axis.z);
        let z = (-m.y_axis.x).atan2(m.y_axis.y);
        format!(" {} {} {}", z.to_degrees(), x.to_degrees(), y.to_degrees())
    }

    /// A file with a body that walks to its front for two seconds, swinging
    /// its arms: straight out as it is drawn, in centimetres, Y up.
    fn a_walk(name: &str) -> std::path::PathBuf {
        let joints: [(&str, usize, [f64; 3]); 15] = [
            ("Hips", 0, [0.0, 95.0, 0.0]),
            ("Spine", 1, [0.0, 12.0, 0.0]),
            ("Head", 2, [0.0, 50.0, 0.0]),
            ("LeftArm", 2, [16.0, 40.0, 0.0]),
            ("LeftForeArm", 3, [27.0, 0.0, 0.0]),
            ("LeftHand", 4, [25.0, 0.0, 0.0]),
            ("RightArm", 2, [-16.0, 40.0, 0.0]),
            ("RightForeArm", 3, [-27.0, 0.0, 0.0]),
            ("RightHand", 4, [-25.0, 0.0, 0.0]),
            ("LeftUpLeg", 1, [9.0, -3.0, 0.0]),
            ("LeftLeg", 2, [0.0, -42.0, 0.0]),
            ("LeftFoot", 3, [0.0, -42.0, 0.0]),
            ("RightUpLeg", 1, [-9.0, -3.0, 0.0]),
            ("RightLeg", 2, [0.0, -42.0, 0.0]),
            ("RightFoot", 3, [0.0, -42.0, 0.0]),
        ];
        let mut text = String::from("HIERARCHY\n");
        for (i, (joint, depth, [x, y, z])) in joints.iter().enumerate() {
            let (word, places) = match depth {
                0 => ("ROOT", "6 Xposition Yposition Zposition"),
                _ => ("JOINT", "3"),
            };
            text += &format!(
                "{word} {joint}\n{{\nOFFSET {x} {y} {z}\n\
                 CHANNELS {places} Zrotation Xrotation Yrotation\n"
            );
            let next = joints.get(i + 1).map_or(0, |(_, depth, _)| *depth);
            text += &"}\n".repeat((depth + 1).saturating_sub(next));
        }
        text += "MOTION\nFrames: 61\nFrame Time: 0.0333333\n";
        for frame in 0..61 {
            let t = f64::from(frame) / 30.0;
            text += &format!("0 95 {}", 120.0 * t);
            let swing = 0.5 * (t * std::f64::consts::TAU).sin();
            for (joint, ..) in joints {
                text += &turn_of(match joint {
                    "LeftArm" => DQuat::from_rotation_x(swing) * DQuat::from_rotation_z(-1.4),
                    "RightArm" => DQuat::from_rotation_x(-swing) * DQuat::from_rotation_z(1.4),
                    "LeftUpLeg" => DQuat::from_rotation_x(-swing),
                    "RightUpLeg" => DQuat::from_rotation_x(swing),
                    _ => DQuat::IDENTITY,
                });
            }
            text += "\n";
        }
        file(name, &text)
    }

    fn file(name: &str, text: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("kreate-motion-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn said(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    /// Where a bone's head is in a frame.
    fn bone_at(doc: &mut Document, bone: &str, frame: f64) -> DVec3 {
        doc.animate(frame);
        let rig = rig_meant(doc).unwrap();
        let (_, armature) = doc.armature_of(rig).unwrap();
        let index = armature.bone_index(bone).unwrap();
        posed(armature, &doc.object(rig).unwrap().pose)[index].translation
    }

    #[test]
    fn a_person_walks_as_a_file_says() {
        let walk = said(&a_walk("walk.bvh"));
        let mut doc = Document::new();
        // Neither has a skeleton: they are given one.
        run(&mut doc, "kreate.ops.object.add_human()").unwrap();
        let line = |more: &str| format!("kreate.ops.anim.motion(path=\"{walk}\", {more})");
        run(&mut doc, &line("start=11")).unwrap();
        let (first, last) = (
            bone_at(&mut doc, "Hips", 11.0),
            bone_at(&mut doc, "Hips", 59.0),
        );
        // To the front, some two metres and a half, and not into the ground.
        assert!((-2.8..-2.0).contains(&(last - first).y), "{first} {last}");
        assert!((last - first).x.abs() < 1e-6);
        let hand = bone_at(&mut doc, "Hand.L", 17.0);
        let foot = bone_at(&mut doc, "Foot.L", 17.0);
        assert!(
            hand.z < first.z + 0.1 && hand.x > 0.1,
            "the arm hangs: {hand}"
        );
        assert!((0.0..0.2).contains(&foot.z), "{foot}");
        // It ends in the frame it says, and the next goes on from there.
        let rig = rig_meant(&doc).unwrap();
        let action = doc.object(rig).unwrap().action.unwrap();
        let keys = doc.action(action).unwrap().key_frames();
        assert_eq!((keys[0], *keys.last().unwrap()), (11.0, 59.0));
        run(&mut doc, &line("start=59, blend=6")).unwrap();
        let again = bone_at(&mut doc, "Hips", 59.0);
        assert!((again - last).length() < 1e-6, "{again} {last}");
        assert!(bone_at(&mut doc, "Hips", 107.0).y < last.y - 2.0);
        assert!((bone_at(&mut doc, "Hips", 11.0) - first).length() < 1e-9);
        // The timeline shows a long one to its end.
        run(&mut doc, &line("start=240")).unwrap();
        assert_eq!(doc.playback.end, 288);
        // On the spot it gets nowhere.
        run(&mut doc, &line("start=11, place=\"on_the_spot\"")).unwrap();
        let (a, b) = (
            bone_at(&mut doc, "Hips", 11.0),
            bone_at(&mut doc, "Hips", 59.0),
        );
        assert!((a - b).truncate().length() < 1e-6);
    }

    #[test]
    fn one_skeleton_moves_as_another_does() {
        let walk = said(&a_walk("copied.bvh"));
        let mut doc = Document::new();
        run(&mut doc, "kreate.ops.object.add_human(skeleton=True)").unwrap();
        run(
            &mut doc,
            &format!("kreate.ops.anim.motion(path=\"{walk}\")"),
        )
        .unwrap();
        let one = bone_at(&mut doc, "Hand.R", 20.0);
        run(
            &mut doc,
            "kreate.ops.object.add_human(skeleton=True, height=1.2, age=7)",
        )
        .unwrap();
        run(&mut doc, "kreate.ops.anim.motion(copy_from=\"Person\")").unwrap();
        let other = bone_at(&mut doc, "Hand.R", 20.0);
        assert!(other.z < one.z * 0.8 && other.y > one.y, "{one} {other}");
        let nobody = "kreate.ops.anim.motion(copy_from=\"Nobody\")";
        assert!(run(&mut doc, nobody).is_err());
        assert!(run(&mut doc, "kreate.ops.anim.motion()").is_err());
    }

    #[test]
    fn a_face_talks_as_a_table_says() {
        let table = "Timecode,BlendShapeCount,JawOpen,EyeBlinkLeft,MouthSmile_R,HeadYaw\n\
                     00:00:01:00.0,61,0,0,0.5,0.3\n\
                     00:00:01:30.0,61,1,0,0.5,0.3\n\
                     00:00:02:00.0,61,0,0,0.5,0.3\n";
        let path = said(&file("face.csv", table));
        let mut doc = Document::new();
        run(&mut doc, "kreate.ops.object.add_human()").unwrap();
        run(
            &mut doc,
            &format!("kreate.ops.anim.face_motion(path=\"{path}\", start=5, strength=0.8)"),
        )
        .unwrap();
        let mut up = |key: &str, frame: f64| -> f32 {
            doc.animate(frame);
            let o = doc.object(face_meant(&doc).unwrap()).unwrap();
            o.shape_keys.iter().find(|k| k.name == key).unwrap().value
        };
        assert!((up("jawOpen", 17.0) - 0.8).abs() < 1e-3);
        assert!((up("jawOpen", 11.0) - 0.4).abs() < 1e-3);
        assert!(up("jawOpen", 29.0) < 1e-3);
        assert!((up("mouthSmileRight", 20.0) - 0.4).abs() < 1e-3);
        // What does not move has no curve, and what stays has two keys.
        let action = doc.object(face_meant(&doc).unwrap()).unwrap().action;
        let curves = &doc.action(action.unwrap()).unwrap().curves;
        assert_eq!(curves.len(), 2);
        assert_eq!(curves.iter().map(|c| c.keys.len()).min(), Some(2));
        // A table of something else is refused, and changes nothing.
        let other = said(&file("other.csv", "seconds,price\n0,1\n1,2\n"));
        let why = run(
            &mut doc,
            &format!("kreate.ops.anim.face_motion(path=\"{other}\")"),
        );
        assert!(why.unwrap_err().contains("price"));
    }
}
