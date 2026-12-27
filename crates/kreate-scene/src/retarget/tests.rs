use super::*;
use crate::armature::{posed, Bone};

/// Names of the joints of a body, in the order of [`BODY`].
type Names = [&'static str; 19];

const OURS: Names = [
    "Hips",
    "Spine",
    "Chest",
    "Neck",
    "Head",
    "Shoulder.L",
    "UpperArm.L",
    "ForeArm.L",
    "Hand.L",
    "Shoulder.R",
    "UpperArm.R",
    "ForeArm.R",
    "Hand.R",
    "Thigh.L",
    "Shin.L",
    "Foot.L",
    "Thigh.R",
    "Shin.R",
    "Foot.R",
];
const MIXAMO: Names = [
    "mixamorig:Hips",
    "mixamorig:Spine",
    "mixamorig:Spine2",
    "mixamorig:Neck",
    "mixamorig:Head",
    "mixamorig:LeftShoulder",
    "mixamorig:LeftArm",
    "mixamorig:LeftForeArm",
    "mixamorig:LeftHand",
    "mixamorig:RightShoulder",
    "mixamorig:RightArm",
    "mixamorig:RightForeArm",
    "mixamorig:RightHand",
    "mixamorig:LeftUpLeg",
    "mixamorig:LeftLeg",
    "mixamorig:LeftFoot",
    "mixamorig:RightUpLeg",
    "mixamorig:RightLeg",
    "mixamorig:RightFoot",
];
const SOMA: Names = [
    "Hips",
    "Spine1",
    "Chest",
    "Neck1",
    "Head",
    "LeftShoulder",
    "LeftArm",
    "LeftForeArm",
    "LeftHand",
    "RightShoulder",
    "RightArm",
    "RightForeArm",
    "RightHand",
    "LeftLeg",
    "LeftShin",
    "LeftFoot",
    "RightLeg",
    "RightShin",
    "RightFoot",
];
const UNREAL: Names = [
    "pelvis",
    "spine_01",
    "spine_03",
    "neck_01",
    "head",
    "clavicle_l",
    "upperarm_l",
    "lowerarm_l",
    "hand_l",
    "clavicle_r",
    "upperarm_r",
    "lowerarm_r",
    "hand_r",
    "thigh_l",
    "calf_l",
    "foot_l",
    "thigh_r",
    "calf_r",
    "foot_r",
];
const SMPL: Names = [
    "Pelvis",
    "Spine1",
    "Spine3",
    "Neck",
    "Head",
    "L_Collar",
    "L_Shoulder",
    "L_Elbow",
    "L_Wrist",
    "R_Collar",
    "R_Shoulder",
    "R_Elbow",
    "R_Wrist",
    "L_Hip",
    "L_Knee",
    "L_Ankle",
    "R_Hip",
    "R_Knee",
    "R_Ankle",
];
const BIPED: Names = [
    "Bip01 Pelvis",
    "Bip01 Spine",
    "Bip01 Spine1",
    "Bip01 Neck",
    "Bip01 Head",
    "Bip01 L Clavicle",
    "Bip01 L UpperArm",
    "Bip01 L Forearm",
    "Bip01 L Hand",
    "Bip01 R Clavicle",
    "Bip01 R UpperArm",
    "Bip01 R Forearm",
    "Bip01 R Hand",
    "Bip01 L Thigh",
    "Bip01 L Calf",
    "Bip01 L Foot",
    "Bip01 R Thigh",
    "Bip01 R Calf",
    "Bip01 R Foot",
];

const PARENTS: [Option<usize>; 19] = [
    None,
    Some(0),
    Some(1),
    Some(2),
    Some(3),
    Some(2),
    Some(5),
    Some(6),
    Some(7),
    Some(2),
    Some(9),
    Some(10),
    Some(11),
    Some(0),
    Some(13),
    Some(14),
    Some(0),
    Some(16),
    Some(17),
];

/// Where they are, standing with the arms `down` from straight out, Z up and
/// looking to −Y, a leg `leg` long.
fn stance(leg: f64, down: f64) -> Vec<DVec3> {
    let mut at = vec![DVec3::ZERO; 19];
    let half = leg / 2.0;
    let hips = leg + 0.12;
    at[0] = DVec3::new(0.0, 0.0, hips + 0.03);
    at[1] = at[0] + DVec3::new(0.0, 0.0, 0.1);
    at[2] = at[1] + DVec3::new(0.0, 0.0, 0.2);
    at[3] = at[2] + DVec3::new(0.0, 0.02, 0.2);
    at[4] = at[3] + DVec3::new(0.0, -0.02, 0.1);
    for (from, thigh, x) in [(5, 13, 1.0), (9, 16, -1.0)] {
        let out = DVec3::new(x * down.cos(), 0.0, -down.sin());
        at[from] = at[2] + DVec3::new(0.03 * x, 0.0, 0.15);
        at[from + 1] = at[from] + DVec3::new(0.14 * x, 0.0, 0.0);
        at[from + 2] = at[from + 1] + out * 0.28;
        at[from + 3] = at[from + 2] + out * 0.25;
        at[thigh] = DVec3::new(0.09 * x, 0.0, hips);
        at[thigh + 1] = at[thigh] - DVec3::Z * half;
        at[thigh + 2] = at[thigh + 1] - DVec3::Z * half;
    }
    at
}

/// A turn for joint `joint` at `t`, of some size and about some axis.
fn wiggle(joint: usize, t: f64) -> DQuat {
    let j = joint as f64;
    let axis = DVec3::new((j * 1.3).sin(), (j * 2.1).cos(), (j * 0.7).sin() + 0.2).normalize();
    DQuat::from_axis_angle(axis, 0.5 * (t * 2.0 + j).sin())
}

/// A movement of a body whose legs are `leg` long, its arms straight out as
/// it is drawn, in centimetres and with Y up, as those files are.
fn a_movement(names: &Names, leg: f64, frames: usize) -> Motion {
    moved(names, leg, frames, wiggle)
}

/// The same, with every joint turned as `turns` says at a time.
fn moved(names: &Names, leg: f64, frames: usize, turns: fn(usize, f64) -> DQuat) -> Motion {
    let up = |p: DVec3| DVec3::new(p.x, p.z, -p.y) * 100.0;
    let drawn: Vec<DVec3> = stance(leg, 0.0).into_iter().map(up).collect();
    let mut motion = Motion {
        joints: (0..19)
            .map(|j| Joint {
                name: names[j].into(),
                parent: PARENTS[j],
                head: drawn[j],
                tip: None,
            })
            .collect(),
        fps: 30.0,
        ..Motion::default()
    };
    for frame in 0..frames {
        let t = frame as f64 / 30.0;
        let from = motion.turns.len();
        for joint in 0..19 {
            let turn = turns(joint, t);
            let (turn, head) = match PARENTS[joint] {
                Some(p) => {
                    let before = motion.turns[from + p];
                    let head = motion.heads[from + p] + before * (drawn[joint] - drawn[p]);
                    (before * turn, head)
                }
                // On its way, to the front and a little to its left.
                None => (turn, drawn[0] + DVec3::new(30.0, 0.0, 100.0) * t),
            };
            motion.turns.push(turn);
            motion.heads.push(head);
        }
    }
    motion
}

/// A skeleton to move: its arms hang, and its bones are rolled anyhow.
fn a_body(leg: f64) -> Armature {
    let mut armature = Armature::new("Body");
    armature.bones.clear();
    let at = stance(leg, 0.8);
    for joint in 0..19 {
        let child = PARENTS.iter().position(|p| *p == Some(joint));
        let tail = match child {
            Some(child) if joint != 0 && joint != 2 => at[child],
            _ if joint == 15 || joint == 18 => at[joint] + DVec3::new(0.0, -0.15, -0.05),
            _ if joint == 8 || joint == 12 => at[joint] + (at[joint] - at[joint - 1]) * 0.4,
            _ => at[joint] + DVec3::Z * 0.1,
        };
        armature.add_bone(Bone {
            name: OURS[joint].into(),
            parent: PARENTS[joint],
            head: at[joint],
            tail,
            roll: joint as f64 * 0.37,
            ..Bone::default()
        });
    }
    armature
}

/// The bones as `tracks` have them in `frame`.
fn stood(armature: &Armature, tracks: &[Track], frame: usize) -> Vec<DAffine3> {
    let mut pose = Pose::default();
    for track in tracks {
        let entry = pose.entry(&armature.bones[track.bone].name);
        entry.transform.rotation = track.turns[frame];
        if let Some(place) = track.places.get(frame) {
            entry.transform.translation = *place;
        }
    }
    posed(armature, &pose)
}

fn recorded_place() -> Wish {
    Wish {
        place: Place::Recorded,
        fps: 30.0,
        ..Wish::default()
    }
}

#[test]
fn a_joint_is_known_by_whatever_it_is_called() {
    for names in [OURS, MIXAMO, SOMA, UNREAL, SMPL, BIPED] {
        let heads = stance(0.8, 0.0);
        let skeleton = Skeleton {
            names: names.iter().map(|n| n.to_string()).collect(),
            parents: PARENTS.to_vec(),
            tips: vec![None; 19],
            heads,
        };
        let parts = parts(&skeleton);
        for (part, joint) in [
            (Part::Hips, 0),
            (Part::Head, 4),
            (Part::Shoulder(0), 5),
            (Part::UpperArm(0), 6),
            (Part::ForeArm(0), 7),
            (Part::Hand(0), 8),
            (Part::UpperArm(1), 10),
            (Part::Hand(1), 12),
            (Part::Thigh(0), 13),
            (Part::Shin(0), 14),
            (Part::Foot(0), 15),
            (Part::Foot(1), 18),
        ] {
            assert_eq!(parts.get(part), Some(joint), "{part:?} of {names:?}");
        }
        assert_eq!(parts.spine, [1, 2], "{names:?}");
        assert_eq!(parts.neck, [3], "{names:?}");
    }
    let said = |name| words(name);
    assert_eq!(said("LThumb"), ("thumb".into(), Some(0), None));
    assert_eq!(said("RightHandIndex2").2, Some(2));
    assert_eq!(said("upper_arm.R"), ("upperarm".into(), Some(1), None));
}

/// The bone in the palm, and the end after the last, are neither of them one
/// of a finger's three.
#[test]
fn a_finger_has_three_joints() {
    let hand = |fingers: &[&str], tip: bool| {
        let names: Vec<String> = ["LeftArm", "LeftForeArm", "LeftHand"]
            .iter()
            .chain(fingers)
            .map(|n| n.to_string())
            .collect();
        let n = names.len();
        let mut tips = vec![None; n];
        tips[n - 1] = tip.then_some(DVec3::X);
        let parts = parts(&Skeleton {
            names,
            parents: (0..n).map(|i| i.checked_sub(1)).collect(),
            heads: (0..n).map(|i| DVec3::X * i as f64).collect(),
            tips,
        });
        [0, 1, 2].map(|i| parts.get(Part::Finger(0, 1, i)))
    };
    let three = |from| [Some(from), Some(from + 1), Some(from + 2)];
    let four = ["Index1", "Index2", "Index3", "Index4"].map(|n| format!("LeftHand{n}"));
    let four: Vec<&str> = four.iter().map(String::as_str).collect();
    // As one maker has them, with an end nothing hangs from.
    assert_eq!(hand(&four, false), three(3));
    // As another, with the bone of the palm first.
    let ended: Vec<&str> = four.iter().copied().chain(["LeftHandIndexEnd"]).collect();
    assert_eq!(hand(&ended, false), three(4));
    assert_eq!(hand(&four, true), three(4));
    assert_eq!(hand(&four[..3], false), three(3));
}

/// Another body with longer legs, hanging arms and rolled bones points every
/// limb where the recorded one does.
#[test]
fn the_limbs_point_where_theirs_do() {
    let (motion, body) = (a_movement(&SOMA, 0.8, 40), a_body(1.0));
    let tracks = fit(&motion, &body, &Pose::default(), &recorded_place()).unwrap();
    assert_eq!(tracks.len(), 19);
    let ours = |p: DVec3| DVec3::new(p.x, -p.z, p.y);
    for frame in [0, 13, 39] {
        let frames = stood(&body, &tracks, frame);
        let theirs = &motion.heads[frame * 19..][..19];
        for (from, to) in [
            (6, 7),
            (7, 8),
            (10, 11),
            (11, 12),
            (13, 14),
            (14, 15),
            (17, 18),
        ] {
            let points = (frames[to].translation - frames[from].translation).normalize();
            let should = ours(theirs[to] - theirs[from]).normalize();
            assert!(
                points.dot(should) > 1.0 - 1e-9,
                "{} in {frame}: {points} and not {should}",
                OURS[from]
            );
        }
        // The head as theirs: it looked ahead when they stood.
        let rest = turn_of(&body.bones[4].rest());
        let turn = turn_of(&frames[4]) * rest.inverse();
        let (looks, should) = (turn * -DVec3::Y, motion.turns[frame * 19 + 4] * DVec3::Z);
        assert!(
            looks.dot(ours(should)) > 1.0 - 1e-9,
            "{looks} and not {should}"
        );
    }
}

#[test]
fn the_steps_are_as_long_as_the_legs() {
    let (motion, body) = (a_movement(&MIXAMO, 0.8, 31), a_body(1.0));
    let at = |place, frame| {
        let wish = Wish {
            place,
            ..recorded_place()
        };
        let tracks = fit(&motion, &body, &Pose::default(), &wish).unwrap();
        let frames = stood(&body, &tracks, frame);
        (frames[13].translation + frames[16].translation) / 2.0
    };
    let level = |v: DVec3| DVec3::new(v.x, v.y, 0.0);
    let legs = |frame: usize| {
        let heads = &motion.heads[frame * 19..][..19];
        let middle = (heads[13] + heads[16]) / 2.0;
        DVec3::new(middle.x, -middle.z, 0.0) / 100.0 * 1.25
    };
    let went = level(at(Place::Recorded, 30) - at(Place::Recorded, 0));
    assert!((went - (legs(30) - legs(0))).length() < 1e-6, "{went}");
    assert!((level(at(Place::Recorded, 0)) - legs(0)).length() < 1e-6);
    // From where it stands, as far; and on the spot, nowhere.
    let here = level(at(Place::Here, 30) - at(Place::Here, 0));
    assert!((here.length() - went.length()).abs() < 1e-6, "{here}");
    assert!(level(at(Place::Here, 0)).length() < 1e-6);
    for frame in [0, 11, 30] {
        assert!(level(at(Place::OnTheSpot, frame)).length() < 1e-6);
    }
}

/// Gives its head eyes, each drawn where `drawn` puts it from how it is over
/// the head's joint in a head that looks ahead, Y up.
fn with_eyes(motion: &mut Motion, drawn: impl Fn(DVec3) -> DVec3) {
    let eyes = [("LeftEye", 3.0), ("RightEye", -3.0)]
        .map(|(name, x)| (name, drawn(DVec3::new(x, 5.4, 7.6))));
    let head = motion.joints[4].head;
    motion.joints.extend(eyes.map(|(name, eye)| Joint {
        name: name.into(),
        parent: Some(4),
        head: head + eye,
        tip: None,
    }));
    let frames = motion.heads.as_chunks::<19>().0.iter();
    let frames = frames.zip(motion.turns.as_chunks::<19>().0);
    let (mut all_heads, mut all_turns) = (Vec::new(), Vec::new());
    for (heads, turns) in frames {
        all_heads.extend_from_slice(heads);
        all_heads.extend(eyes.map(|(_, eye)| heads[4] + turns[4] * eye));
        all_turns.extend_from_slice(turns);
        all_turns.extend([turns[4]; 2]);
    }
    (motion.heads, motion.turns) = (all_heads, all_turns);
}

/// A skeleton that is drawn with its limbs along its back, the right ones as
/// the left seen in a mirror or just like them, moves a body as the same one
/// drawn with its arms out does.
#[test]
fn a_skeleton_that_is_drawn_along_its_back_is_stood_up() {
    // Arms hang, elbows bend to the front and knees to the back.
    let lives = |joint: usize, t: f64| -> DQuat {
        let bend = 0.6 + 0.4 * (t * 3.0 + joint as f64).sin();
        match joint {
            6 => DQuat::from_rotation_z(-1.2) * wiggle(joint, t),
            10 => DQuat::from_rotation_z(1.2) * wiggle(joint, t),
            7 => DQuat::from_rotation_y(-bend),
            11 => DQuat::from_rotation_y(bend),
            14 | 17 => DQuat::from_rotation_x(bend),
            0 | 13 | 16 => wiggle(joint, t),
            _ => DQuat::from_rotation_y(0.1 * t.sin()),
        }
    };
    let straight = moved(&SOMA, 0.8, 60, lives);
    let body = a_body(0.8);
    let should = fit(&straight, &body, &Pose::default(), &recorded_place()).unwrap();
    // Where the axes of a joint go when it stands: along it, and across.
    let to = |x: DVec3, y: DVec3| DQuat::from_mat3(&DMat3::from_cols(x, y, x.cross(y)));
    let (left, up, front) = (DVec3::X, DVec3::Y, DVec3::Z);
    let neck = (straight.joints[4].head - straight.joints[3].head).normalize();
    for mirrored in [true, false] {
        let axes = |joint: usize| match (joint, mirrored) {
            (3, _) => DQuat::from_rotation_arc(up, neck) * to(up, front),
            (0..=4, _) => to(up, front),
            (5..=8, _) => to(left, front),
            (9..=12, true) => to(left, -front),
            (9..=12, false) => to(-left, front),
            (13..=15, _) | (_, false) => to(-up, -front),
            _ => to(up, front),
        };
        // The skull leans back over a head that looks ahead: its eyes say so.
        let leans = DQuat::from_rotation_x(-0.2);
        let axes = |joint: usize| match joint {
            4 => leans * axes(4),
            _ => axes(joint),
        };
        let mut motion = straight.clone();
        for turns in motion.turns.as_chunks_mut::<19>().0 {
            for (joint, turn) in turns.iter_mut().enumerate() {
                *turn *= axes(joint);
            }
        }
        for (joint, parent) in PARENTS.iter().enumerate() {
            if let Some(p) = *parent {
                let from = straight.joints[joint].head - straight.joints[p].head;
                motion.joints[joint].head = motion.joints[p].head + axes(p).inverse() * from;
            }
        }
        with_eyes(&mut motion, |eye| axes(4).inverse() * eye);
        let tracks = fit(&motion, &body, &Pose::default(), &recorded_place()).unwrap();
        for frame in [0, 20, 59] {
            let (is, should) = (stood(&body, &tracks, frame), stood(&body, &should, frame));
            for (bone, (is, should)) in is.iter().zip(&should).enumerate() {
                let far = turn_of(is).angle_between(turn_of(should));
                assert!(far < 0.02, "{} in {frame}: {far}", OURS[bone]);
                let far = is.translation.distance(should.translation);
                assert!(far < 0.01, "{} in {frame}: {far} m", OURS[bone]);
            }
        }
    }
}

/// One that is drawn every which way is known by how the body stands when it
/// begins.
#[test]
fn a_skeleton_that_is_drawn_as_no_body_stands() {
    let (straight, body) = (a_movement(&SOMA, 0.8, 30), a_body(0.8));
    // The same movement, from another drawing: what a joint is turned from
    // it is then not how far it is turned from a stance.
    let mut motion = straight.clone();
    let odd: Vec<DQuat> = (0..19)
        .map(|j| DQuat::from_rotation_z(j as f64) * DQuat::from_rotation_x(1.0 + j as f64))
        .collect();
    for frame in motion.turns.as_chunks_mut::<19>().0 {
        for (turn, odd) in frame.iter_mut().zip(&odd) {
            *turn *= *odd;
        }
    }
    for (joint, parent) in PARENTS.iter().enumerate().skip(1) {
        // The right leg goes the other way, as in one of them.
        let way = if joint < 16 { DVec3::X } else { -DVec3::X };
        let before = motion.joints[parent.unwrap()].head;
        motion.joints[joint].head = before + way * 10.0;
    }
    // In its first frame the body stands.
    let standing: Vec<DVec3> = straight.joints.iter().map(|j| j.head).collect();
    let mut still = motion;
    still.heads.splice(..19, standing);
    still.turns.splice(..19, odd);
    let tracks = fit(&still, &body, &Pose::default(), &recorded_place()).unwrap();
    let ours = |p: DVec3| DVec3::new(p.x, -p.z, p.y);
    for frame in [0, 9, 29] {
        let frames = stood(&body, &tracks, frame);
        let theirs = &still.heads[frame * 19..][..19];
        for (from, to) in [(6, 7), (7, 8), (10, 11), (13, 14), (14, 15)] {
            let points = (frames[to].translation - frames[from].translation).normalize();
            let should = ours(theirs[to] - theirs[from]).normalize();
            assert!(points.dot(should) > 1.0 - 1e-6, "{} in {frame}", OURS[from]);
        }
    }
}

#[test]
fn part_of_it_and_faster() {
    let (motion, body) = (a_movement(&OURS, 1.0, 61), a_body(1.0));
    let whole = fit(&motion, &body, &Pose::default(), &recorded_place()).unwrap();
    assert_eq!(whole[0].turns.len(), 61);
    let wish = Wish {
        from: 0.5,
        seconds: 1.0,
        speed: 2.0,
        ..recorded_place()
    };
    let part = fit(&motion, &body, &Pose::default(), &wish).unwrap();
    assert_eq!(part[0].turns.len(), 16);
    let same = |a: DQuat, b: DQuat| a.dot(b).abs() > 1.0 - 1e-9;
    assert!(same(part[7].turns[0], whole[7].turns[15]));
    assert!(same(part[7].turns[10], whole[7].turns[35]));
}

/// A skeleton's own movement, taken off it and put on it again.
#[test]
fn a_movement_goes_back_onto_the_skeleton_it_is_of() {
    let body = a_body(1.0);
    let mut poses: Vec<Vec<DAffine3>> = Vec::new();
    let motion = recorded(&body, 24.0, 1, 20, |frame| {
        let mut pose = Pose::default();
        for (joint, name) in OURS.iter().enumerate() {
            pose.entry(name).transform.rotation = wiggle(joint, frame / 24.0);
        }
        pose.entry("Hips").transform.translation = DVec3::new(0.0, 0.01, 0.02) * frame;
        poses.push(posed(&body, &pose));
        poses.last().cloned().unwrap()
    });
    let wish = Wish {
        place: Place::Recorded,
        ..Wish::default()
    };
    let tracks = fit(&motion, &body, &Pose::default(), &wish).unwrap();
    for frame in [0, 8, 19] {
        for (joint, frame) in stood(&body, &tracks, frame).iter().zip(&poses[frame]) {
            assert!(turn_of(joint).dot(turn_of(frame)).abs() > 1.0 - 1e-9);
            let level = (joint.translation - frame.translation).truncate();
            assert!(level.length() < 1e-6, "{level}");
        }
    }
}

#[test]
fn what_is_no_body_is_said() {
    let motion = a_movement(&SOMA, 0.8, 5);
    let post = Armature::new("Post");
    let said = fit(&motion, &post, &Pose::default(), &Wish::default()).unwrap_err();
    assert!(said.contains("this skeleton"), "{said}");
    let mut crane = motion.clone();
    for (i, joint) in crane.joints.iter_mut().enumerate() {
        joint.name = format!("Beam{i}");
    }
    let said = fit(&crane, &a_body(1.0), &Pose::default(), &Wish::default()).unwrap_err();
    assert!(
        said.contains("the movement") && said.contains("Beam3"),
        "{said}"
    );
    let none = Motion::default();
    assert!(fit(&none, &a_body(1.0), &Pose::default(), &Wish::default()).is_err());
}
