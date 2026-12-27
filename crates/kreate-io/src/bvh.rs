//! BVH: a movement as motion capture has written it for thirty years, and as
//! what makes movement out of words writes it now.
//!
//! A file is a skeleton, each joint where it is from the one before it, and
//! after it a line of numbers a frame: where the hips are and how every joint
//! is turned. It says neither which way is up nor what its lengths are in,
//! and [`kreate_scene::retarget`] needs neither.
//!
//! A joint's turns are made one inside the other in the order its channels
//! are named. Its position channels, where it has them, are where it is from
//! the joint before it, in place of the offset and not on top of it: what
//! every program that writes them for more than the hips means by them.

use kreate_math::{DQuat, DVec3};
use kreate_scene::retarget::{Joint, Motion};

/// More joints than a body with all its fingers and a tail has.
const MOST_JOINTS: usize = 2_000;
/// Joints times frames: an hour of a body with its fingers.
const MOST_POSES: usize = 20_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Channel {
    Position(usize),
    Rotation(DVec3),
}

impl Channel {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "xposition" => Self::Position(0),
            "yposition" => Self::Position(1),
            "zposition" => Self::Position(2),
            "xrotation" => Self::Rotation(DVec3::X),
            "yrotation" => Self::Rotation(DVec3::Y),
            "zrotation" => Self::Rotation(DVec3::Z),
            _ => return None,
        })
    }
}

/// Reads a BVH file. What it cannot read it says, with the line.
pub fn parse_bvh(text: &str) -> Result<Motion, String> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty());
    let mut joints: Vec<Joint> = Vec::new();
    // Each from the joint before it.
    let mut offsets: Vec<DVec3> = Vec::new();
    let mut channels: Vec<Vec<Channel>> = Vec::new();
    // The joints whose braces are open; `None` is an end site.
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut coming: Option<Option<usize>> = None;
    let begins = lines
        .next()
        .map(|(_, line)| line.trim_start_matches('\u{feff}'));
    if !begins.is_some_and(|line| line.eq_ignore_ascii_case("HIERARCHY")) {
        return Err("it is no BVH file: it does not begin with HIERARCHY".into());
    }
    let mut moves = false;
    for (at, line) in lines.by_ref() {
        let wrong = |why: &str| format!("line {at}: {why}");
        // A brace may be on the line of what it opens.
        let (line, brace) = match line.strip_suffix('{') {
            Some(before) => (before.trim(), true),
            None => (line, false),
        };
        let (word, rest) = match line.split_once(char::is_whitespace) {
            Some((word, rest)) => (word, rest.trim()),
            None => (line, ""),
        };
        match word.to_ascii_uppercase().as_str() {
            "ROOT" | "JOINT" => {
                if joints.len() == MOST_JOINTS {
                    return Err(wrong("more joints than any body has"));
                }
                let parent = open.last().copied().flatten();
                coming = Some(Some(joints.len()));
                joints.push(Joint {
                    name: rest.to_string(),
                    parent,
                    head: DVec3::ZERO,
                    tip: None,
                });
                offsets.push(DVec3::ZERO);
                channels.push(Vec::new());
            }
            "END" => coming = Some(None),
            "OFFSET" => {
                let numbers: Vec<f64> = rest
                    .split_whitespace()
                    .filter_map(|n| n.parse().ok())
                    .filter(|n: &f64| n.is_finite())
                    .collect();
                let [x, y, z] = numbers[..] else {
                    return Err(wrong("an OFFSET is three numbers"));
                };
                let offset = DVec3::new(x, y, z);
                match open.last() {
                    Some(Some(joint)) => {
                        let joint = *joint;
                        let from = joints[joint].parent.map_or(DVec3::ZERO, |p| joints[p].head);
                        joints[joint].head = from + offset;
                        offsets[joint] = offset;
                    }
                    Some(None) => {
                        let before = open.iter().rev().find_map(|j| *j);
                        if let Some(joint) = before.map(|j| &mut joints[j]) {
                            // Of no length, it says nothing.
                            joint.tip = (offset != DVec3::ZERO).then_some(joint.head + offset);
                        }
                    }
                    None => return Err(wrong("an OFFSET of no joint")),
                }
            }
            "CHANNELS" => {
                let Some(Some(joint)) = open.last() else {
                    return Err(wrong("CHANNELS of no joint"));
                };
                let mut said = rest.split_whitespace();
                let count: Option<usize> = said.next().and_then(|n| n.parse().ok());
                let said: Option<Vec<Channel>> = said.map(Channel::from_name).collect();
                match (count, said) {
                    (Some(count), Some(said)) if said.len() == count => channels[*joint] = said,
                    _ => return Err(wrong("CHANNELS that cannot be read")),
                }
            }
            "}" => {
                open.pop().ok_or_else(|| wrong("a } too many"))?;
            }
            "MOTION" => {
                moves = true;
                break;
            }
            "" | "{" => {}
            _ => return Err(wrong(&format!("{word:?} is no part of a skeleton"))),
        }
        if brace || word == "{" {
            open.push(coming.take().ok_or_else(|| wrong("a { of nothing"))?);
        }
    }
    if !moves || joints.is_empty() {
        return Err("it has no skeleton, or no movement after it".into());
    }

    let mut frame_time = None;
    let mut first = None;
    for (at, line) in lines.by_ref() {
        match line.split_once(':') {
            Some((what, much)) if what.trim().eq_ignore_ascii_case("frame time") => {
                frame_time = much.trim().parse::<f64>().ok();
            }
            Some(_) => {}
            None => {
                first = Some((at, line));
                break;
            }
        }
    }
    let frame_time = frame_time
        .filter(|t| t.is_finite() && *t > 1e-6)
        .ok_or("it does not say how long a frame is")?;
    let mut motion = Motion {
        fps: 1.0 / frame_time,
        ..Motion::default()
    };
    let wide: usize = channels.iter().map(Vec::len).sum();
    let mut numbers: Vec<f64> = Vec::with_capacity(wide);
    for (at, line) in first.into_iter().chain(lines) {
        for number in line.split_whitespace() {
            let number = number.parse().ok().filter(|n: &f64| n.is_finite());
            numbers.push(number.ok_or_else(|| format!("line {at}: not all of it is numbers"))?);
        }
        // A frame is a line, but some programs break long lines.
        if numbers.len() < wide || wide == 0 {
            continue;
        }
        if motion.turns.len() + joints.len() > MOST_POSES {
            return Err("it is longer than an hour: cut it into parts".into());
        }
        let mut next = numbers.iter().copied();
        let from = motion.turns.len();
        for ((joint, channels), offset) in joints.iter().zip(&channels).zip(&offsets) {
            let mut place = *offset;
            let mut turn = DQuat::IDENTITY;
            for channel in channels {
                let number = next.next().unwrap_or(0.0);
                match channel {
                    Channel::Position(axis) => place[*axis] = number,
                    Channel::Rotation(axis) => {
                        turn *= DQuat::from_axis_angle(*axis, number.to_radians());
                    }
                }
            }
            let (head, turn) = match joint.parent {
                Some(p) => {
                    let (before, head) = (motion.turns[from + p], motion.heads[from + p]);
                    (head + before * place, before * turn)
                }
                None => (place, turn),
            };
            motion.turns.push(turn.normalize());
            motion.heads.push(head);
        }
        numbers.clear();
    }
    if begins_apart(&motion.turns, joints.len()) {
        motion.turns.drain(..joints.len());
        motion.heads.drain(..joints.len());
    }
    motion.joints = joints;
    if motion.frames() == 0 {
        return Err("it has a skeleton and no frames".into());
    }
    Ok(motion)
}

/// Whether the first frame is no part of the movement. Many files begin with
/// one that shows the skeleton with its arms out, and in the next it is in
/// the middle of a step: further on than any joint gets in a frame, and
/// nothing like what the frame after that adds.
fn begins_apart(turns: &[DQuat], joints: usize) -> bool {
    let mut frames = turns.chunks_exact(joints);
    let (Some(first), Some(second), Some(third)) = (frames.next(), frames.next(), frames.next())
    else {
        return false;
    };
    let turned = |a: &[DQuat], b: &[DQuat]| -> f64 {
        a.iter().zip(b).map(|(a, b)| a.angle_between(*b)).sum()
    };
    let jump = turned(first, second);
    let far = first
        .iter()
        .zip(second)
        .any(|(a, b)| a.angle_between(*b) > 0.5);
    far && jump > 8.0 * turned(second, third)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two joints and an end, the brace of one on its own line and of the
    /// other not, the second with places of its own.
    const SMALL: &str = "HIERARCHY
ROOT Hips
{
  OFFSET 1 2 3
  CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
  JOINT Left Leg {
    OFFSET 0 -10 0
    CHANNELS 3 Zrotation Xrotation Yrotation
    End Site
    {
      OFFSET 0 -5 0
    }
  }
}
MOTION
Frames: 2
Frame Time: 0.04
5 6 7 90 0 0 0 0 0
5 6 8 90 0 0 0 90
0
";

    #[test]
    fn a_joint_is_where_its_channels_put_it() {
        let motion = parse_bvh(SMALL).unwrap();
        assert_eq!(motion.joints[1].name, "Left Leg");
        assert_eq!(motion.joints[0].head, DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(motion.joints[1].head, DVec3::new(1.0, -8.0, 3.0));
        assert_eq!(motion.joints[1].tip, Some(DVec3::new(1.0, -13.0, 3.0)));
        assert!((motion.fps - 25.0).abs() < 1e-9);
        // The second frame is on two lines.
        assert_eq!(motion.frames(), 2);
        // The place in place of the offset, and the leg swung to +X.
        assert_eq!(motion.heads[2], DVec3::new(5.0, 6.0, 8.0));
        assert!((motion.heads[1] - DVec3::new(15.0, 6.0, 7.0)).length() < 1e-9);
        // Z, and X inside it: the leg's own X is the body's Y.
        let turned = motion.turns[3] * DVec3::Y;
        assert!((turned - DVec3::Z).length() < 1e-9, "{turned}");
    }

    #[test]
    fn a_frame_that_only_shows_the_skeleton_is_left_out() {
        let frames = |turns: &[f64]| -> String {
            let (head, _) = SMALL.split_once("5 6 7").unwrap();
            let line = |turn: &f64| format!("0 0 0 {turn} 0 0 {turn} 0 0\n");
            head.to_string() + &turns.iter().map(line).collect::<String>()
        };
        let count = |turns: &[f64]| parse_bvh(&frames(turns)).unwrap().frames();
        assert_eq!(count(&[0.0, 40.0, 41.0, 42.0]), 3);
        // One that begins fast is all there.
        assert_eq!(count(&[0.0, 40.0, 80.0, 90.0]), 4);
        assert_eq!(count(&[0.0, 1.0, 2.0]), 3);
        assert_eq!(count(&[0.0, 40.0]), 2);
    }

    #[test]
    fn what_cannot_be_read_is_said_with_its_line() {
        for (was, is, why) in [
            ("HIERARCHY", "SKELETON", "HIERARCHY"),
            ("OFFSET 0 -10 0", "OFFSET 0 -10", "line 7"),
            ("CHANNELS 3 Z", "CHANNELS 4 Z", "line 8"),
            ("0 0 0 90", "0 0 wide 90", "line 19"),
            ("Frame Time: 0.04", "Frame Time: soon", "how long"),
            ("MOTION", "}", "too many"),
        ] {
            let text = SMALL.replacen(was, is, 1);
            assert_ne!(text, SMALL, "{was}");
            let said = parse_bvh(&text).unwrap_err();
            assert!(said.contains(why), "{was}: {said}");
        }
        // No more than half a frame, and nothing at all.
        assert!(parse_bvh(SMALL.split_once("0 0 0\n5").unwrap().0).is_err());
        assert!(parse_bvh("").is_err());
        assert!(parse_bvh("HIERARCHY\nROOT a\nROOT b\n{\n{").is_err());
    }
}
