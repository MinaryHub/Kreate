//! A movement recorded on one body, played by another.
//!
//! Motion comes on a skeleton of its own: a studio's, a game library's, or
//! the one a program that makes movement out of words has. Its joints have
//! other names, it stands otherwise at rest, and its legs are longer or
//! shorter. [`fit`] works out which of its joints is which, and turns the
//! bones of a skeleton here as those joints turn.
//!
//! # Which joint is which
//!
//! By name first, a hand and a foot being called that nearly everywhere, and
//! by what hangs from what after: one skeleton's `LeftLeg` is another's
//! shin, but the joint above the foot is the shin in both.
//!
//! # How a bone turns
//!
//! In the axes of the whole body and from a stance both can take. A turn is
//! that of a joint since the stance its recording has with the arms straight
//! out, say; and `align` is what brings the bone here to that stance from
//! its own rest, with the arms hanging a little. So a bone's turn is
//! `turn * align`, and neither the joints' own axes nor their names for them
//! matter.
//!
//! # Where the body goes
//!
//! The hips go where the recorded ones go, in legs' lengths: a short person
//! takes short steps, and the feet stay where they are put.

use kreate_math::{DAffine3, DMat3, DQuat, DVec3};

use crate::armature::{Armature, Pose};

/// One joint of a recorded skeleton, as it stands before it moves.
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    pub name: String,
    /// An earlier joint.
    pub parent: Option<usize>,
    pub head: DVec3,
    /// Where the last of a chain ends, if the recording says.
    pub tip: Option<DVec3>,
}

/// A recorded movement: a skeleton, and how it stands in every frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// Parents before children.
    pub joints: Vec<Joint>,
    /// Frames a second.
    pub fps: f64,
    /// How every joint is turned from how it stands before it moves, in the
    /// axes of the recording: joint by joint, frame after frame.
    pub turns: Vec<DQuat>,
    /// Where every joint is, in the same order.
    pub heads: Vec<DVec3>,
}

impl Motion {
    pub fn frames(&self) -> usize {
        match self.joints.len() {
            0 => 0,
            n => self.turns.len().min(self.heads.len()) / n,
        }
    }

    /// How long it lasts, in seconds.
    pub fn seconds(&self) -> f64 {
        self.frames().saturating_sub(1) as f64 / self.fps
    }

    /// The two frames `seconds` is between, and how far it is to the second.
    fn at(&self, seconds: f64) -> (usize, usize, f64) {
        let last = self.frames().saturating_sub(1);
        let frame = (seconds * self.fps).clamp(0.0, last as f64);
        let before = frame.floor() as usize;
        (before, (before + 1).min(last), frame - frame.floor())
    }

    fn turn(&self, joint: usize, seconds: f64) -> DQuat {
        let (a, b, t) = self.at(seconds);
        let n = self.joints.len();
        let (a, b) = (self.turns[a * n + joint], self.turns[b * n + joint]);
        a.slerp(b, t)
    }

    fn head(&self, joint: usize, seconds: f64) -> DVec3 {
        let (a, b, t) = self.at(seconds);
        let n = self.joints.len();
        self.heads[a * n + joint].lerp(self.heads[b * n + joint], t)
    }
}

/// Where the body is put, and which way it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// It goes on from where it stands, the way it looks.
    #[default]
    Here,
    /// Where the recording has it.
    Recorded,
    /// It stays on its spot, stepping without getting anywhere.
    OnTheSpot,
}

/// Which part of a movement is wanted, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wish {
    pub place: Place,
    /// Seconds into it that it begins.
    pub from: f64,
    /// How many of its seconds; all that are left at 0.
    pub seconds: f64,
    /// Twice as fast at 2.
    pub speed: f64,
    /// Frames a second it is to have here.
    pub fps: f64,
}

impl Default for Wish {
    fn default() -> Self {
        Self {
            place: Place::Here,
            from: 0.0,
            seconds: 0.0,
            speed: 1.0,
            fps: 24.0,
        }
    }
}

/// What one bone does, frame after frame, from its own rest and in its own
/// axes: what a pose holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub bone: usize,
    pub turns: Vec<DQuat>,
    /// Where it is moved to: the hips only.
    pub places: Vec<DVec3>,
}

/// The most frames a movement is given here: over an hour of film.
const MOST_FRAMES: f64 = 100_000.0;

// --- which joint is which -------------------------------------------------

/// The part of a body a joint moves. Of a pair, the left is `0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Hips,
    Head,
    Shoulder(usize),
    UpperArm(usize),
    ForeArm(usize),
    Hand(usize),
    Thigh(usize),
    Shin(usize),
    Foot(usize),
    Toe(usize),
    /// The side, the finger from the thumb, and the joint from the knuckle.
    Finger(usize, usize, usize),
}

/// A skeleton, for telling its parts: a recorded one or one of the scene.
struct Skeleton {
    names: Vec<String>,
    parents: Vec<Option<usize>>,
    heads: Vec<DVec3>,
    /// Where a joint with nothing after it points to.
    tips: Vec<Option<DVec3>>,
}

struct Parts {
    found: Vec<(Part, usize)>,
    /// From above the hips up to the joint the arms hang from.
    spine: Vec<usize>,
    /// From above that up to under the head.
    neck: Vec<usize>,
}

impl Parts {
    fn get(&self, part: Part) -> Option<usize> {
        self.found.iter().find(|(p, _)| *p == part).map(|(_, j)| *j)
    }

    /// The joint the arms hang from, or the last there is of a back.
    fn chest(&self) -> Option<usize> {
        self.spine.last().copied().or_else(|| self.get(Part::Hips))
    }
}

/// A name taken apart: its words in small letters, without what only says
/// that it is a joint; the side it is on, the left being `0`; and the last
/// number in it.
fn words(name: &str) -> (String, Option<usize>, Option<u32>) {
    // `mixamorig:LeftArm`, `Armature|Hips`.
    let name = name.rsplit([':', '|']).next().unwrap_or(name);
    let letters: Vec<char> = name.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut part = String::new();
    for (i, &c) in letters.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| letters[i]);
        let after = letters.get(i + 1);
        let new_word = before.is_some_and(|b| {
            (c.is_uppercase() && b.is_lowercase())
                // The second letter of `LThumb` begins a word.
                || (c.is_uppercase() && b.is_uppercase() && after.is_some_and(|a| a.is_lowercase()))
                || c.is_ascii_digit() != b.is_ascii_digit()
        });
        if (new_word || !c.is_alphanumeric()) && !part.is_empty() {
            parts.push(std::mem::take(&mut part));
        }
        if c.is_alphanumeric() {
            part.extend(c.to_lowercase());
        }
    }
    if !part.is_empty() {
        parts.push(part);
    }
    let (mut word, mut side, mut number) = (String::new(), None, None);
    for part in &parts {
        match part.as_str() {
            "l" | "left" => side = Some(0),
            "r" | "right" => side = Some(1),
            "bip" | "j" | "jnt" | "joint" | "bone" | "def" | "skel" | "b" | "c" | "bend" => {}
            p if p.bytes().all(|b| b.is_ascii_digit()) => number = p.parse().ok(),
            p => word.push_str(p),
        }
    }
    (word, side, number)
}

const FINGERS: [&[&str]; 5] = [
    &["thumb"],
    &["index"],
    &["middle", "mid"],
    &["ring"],
    &["pinky", "little", "pink"],
];

/// Whether a joint is only there to say where the one before it ends.
fn is_end(word: &str) -> bool {
    ["end", "nub", "tip", "site", "top"]
        .iter()
        .any(|end| word.ends_with(end))
}

/// Whether a joint only spreads the twist of the one it hangs from.
fn is_twist(word: &str) -> bool {
    word.contains("twist") || word.contains("roll")
}

fn parts(skeleton: &Skeleton) -> Parts {
    let n = skeleton.names.len();
    let said: Vec<_> = skeleton.names.iter().map(|name| words(name)).collect();
    let depth = {
        let mut depth = vec![0usize; n];
        for i in 0..n {
            depth[i] = skeleton.parents[i].map_or(0, |p| depth[p] + 1);
        }
        depth
    };
    // The one nearest the root that is called one of these.
    let called = |side: Option<usize>, names: &[&str]| {
        (0..n)
            .filter(|&i| said[i].1 == side && names.contains(&said[i].0.as_str()))
            .min_by_key(|&i| depth[i])
    };
    let above = |mut joint: usize| {
        std::iter::from_fn(move || {
            joint = skeleton.parents[joint]?;
            Some(joint)
        })
    };
    let mut found: Vec<(Part, usize)> = Vec::new();
    let hips = called(None, &["hips", "hip", "pelvis"]);
    let head = called(None, &["head"]);
    found.extend(hips.map(|j| (Part::Hips, j)));
    found.extend(head.map(|j| (Part::Head, j)));
    for side in 0..2 {
        let one = |names: &[&str]| called(Some(side), names);
        // An ankle turns the foot, and what is called a foot is then the
        // toes; a wrist turns the hand.
        let ankle = one(&["ankle"]);
        let foot = ankle.or_else(|| one(&["foot"]));
        let toe = one(&["toebase", "toe", "toes", "ball"]).or_else(|| {
            let foot = ankle.and(one(&["foot"]))?;
            above(foot).any(|j| Some(j) == ankle).then_some(foot)
        });
        let hand = one(&["wrist"]).or_else(|| one(&["hand"]));
        // Up the limb from its end, past what only twists, while it is still
        // of this side.
        let limb = |end: usize| {
            above(end)
                .filter(|&j| !is_twist(&said[j].0))
                .take_while(|&j| said[j].1 == Some(side))
        };
        if let Some(foot) = foot {
            let mut up = limb(foot);
            if let (Some(shin), Some(thigh)) = (up.next(), up.next()) {
                found.push((Part::Thigh(side), thigh));
                found.push((Part::Shin(side), shin));
                found.push((Part::Foot(side), foot));
                found.extend(toe.map(|j| (Part::Toe(side), j)));
            }
        }
        let Some(hand) = hand else { continue };
        let mut up = limb(hand);
        if let (Some(fore), Some(upper)) = (up.next(), up.next()) {
            found.extend(up.next().map(|j| (Part::Shoulder(side), j)));
            found.push((Part::UpperArm(side), upper));
            found.push((Part::ForeArm(side), fore));
            found.push((Part::Hand(side), hand));
        }
        for (finger, names) in FINGERS.iter().enumerate() {
            let mut joints: Vec<usize> = (0..n)
                .filter(|&j| said[j].1 == Some(side) && !is_end(&said[j].0))
                .filter(|&j| names.iter().any(|name| said[j].0.contains(name)))
                .filter(|&j| above(j).any(|a| a == hand))
                .collect();
            joints.sort_by_key(|&j| depth[j]);
            // Four of them are either the bone in the palm before the
            // finger's three, or an end after them that nothing hangs from.
            if joints.len() == 4 {
                let last = joints[3];
                let ends = !skeleton.parents.contains(&Some(last)) && skeleton.tips[last].is_none();
                joints.remove(if ends { 3 } else { 0 });
            }
            let joints = joints.into_iter().take(3).enumerate();
            found.extend(joints.map(|(i, j)| (Part::Finger(side, finger, i), j)));
        }
    }
    let at = |part: Part| found.iter().find(|(p, _)| *p == part).map(|(_, j)| *j);
    let root_of_arm = |side| at(Part::Shoulder(side)).or_else(|| at(Part::UpperArm(side)));
    // The first joint that all of these hang from.
    let ends: Vec<usize> = [root_of_arm(0), root_of_arm(1), head]
        .into_iter()
        .flatten()
        .collect();
    let chest = ends.first().and_then(|&first| {
        above(first).find(|&j| ends.iter().all(|&end| above(end).any(|a| a == j)))
    });
    // What there is between two of them, from the lower up.
    let between = |low: Option<usize>, high: Option<usize>| -> Vec<usize> {
        let (Some(low), Some(high)) = (low, high) else {
            return Vec::new();
        };
        if !above(high).any(|j| j == low) {
            return Vec::new();
        }
        let mut path: Vec<usize> = above(high).take_while(|&j| j != low).collect();
        path.retain(|&j| !is_twist(&said[j].0));
        path.reverse();
        path
    };
    let mut spine = between(hips, chest);
    spine.extend(chest.filter(|&j| Some(j) != hips && above(j).any(|a| Some(a) == hips)));
    let neck = between(chest, head);
    Parts { found, spine, neck }
}

// --- how a body stands ----------------------------------------------------

/// A body's own directions, as columns: its left, its front to back, its up.
/// Turned so, a body at rest here looks to −Y.
fn stands(parts: &Parts, heads: &[DVec3]) -> Option<DMat3> {
    let hips = heads[parts.get(Part::Hips)?];
    let top = parts.get(Part::Head).or_else(|| parts.chest())?;
    let feet = [0, 1].map(|side| parts.get(Part::Foot(side)).map(|j| heads[j]));
    let thighs = [0, 1].map(|side| parts.get(Part::Thigh(side)).map(|j| heads[j]));
    let ([Some(left_foot), Some(right_foot)], [Some(left), Some(right)]) = (feet, thighs) else {
        return None;
    };
    let up = (heads[top] - hips).try_normalize()?;
    let legs = (hips - (left_foot + right_foot) / 2.0).try_normalize()?;
    // Lying down bent, or with every joint drawn along one line, a leg each
    // way: no stance to begin from.
    let under = |foot: DVec3| (hips - foot).normalize_or_zero().dot(up) > 0.75;
    if !(under(left_foot) && under(right_foot)) {
        return None;
    }
    // A body stands along the axes of its file. One that leans a little, or
    // whose head is before its hips, does too.
    let snapped = |v: DVec3, much: f64| {
        let axis = [DVec3::X, DVec3::Y, DVec3::Z]
            .into_iter()
            .max_by(|a, b| v.dot(*a).abs().total_cmp(&v.dot(*b).abs()))
            .expect("three");
        let axis = axis * v.dot(axis).signum();
        if v.dot(axis) > much {
            axis
        } else {
            v
        }
    };
    let up = snapped((up + legs).normalize(), 0.8);
    let left = (left - right).reject_from_normalized(up).try_normalize()?;
    let left = snapped(left, 0.97);
    let left = left.reject_from_normalized(up).try_normalize()?;
    Some(DMat3::from_cols(left, up.cross(left), up))
}

/// How a recorded body stands, for its turns to be told from.
struct Stance {
    /// Which way is what, as [`stands`] says.
    way: DMat3,
    heads: Vec<DVec3>,
    tips: Vec<Option<DVec3>>,
    /// How far every joint is turned in it from how it is drawn.
    turns: Vec<DQuat>,
    /// Whether it is one of rest, upright and with the soles on the ground,
    /// or only one the body happened to be in.
    rest: bool,
    /// Whether it says how the thumbs are.
    thumbs: bool,
}

/// What is not told by a skeleton that is drawn along a line, and is taken to
/// be as in ours: which way its neck goes, and the bones at the top of its
/// chest, left and right, for a body that looks to −Y.
struct Like {
    neck: Option<DVec3>,
    collars: [Option<DVec3>; 2],
}

/// The stance of a recording: how its skeleton is drawn; or that made upright
/// where it is drawn along a line; or else the first frame in which it
/// stands.
fn stance(motion: &Motion, theirs: &Skeleton, parts: &Parts, like: &Like) -> Option<Stance> {
    let n = motion.joints.len();
    if let Some(way) = stands(parts, &theirs.heads) {
        return Some(Stance {
            way,
            heads: theirs.heads.clone(),
            tips: theirs.tips.clone(),
            turns: vec![DQuat::IDENTITY; n],
            rest: true,
            thumbs: true,
        });
    }
    let mut frames = motion.heads.chunks_exact(n).enumerate();
    let (at, way) = frames.find_map(|(i, heads)| Some((i, stands(parts, heads)?)))?;
    let turns = &motion.turns[at * n..][..n];
    if let Some(stance) = drawn_out(motion, theirs, parts, like, (way, turns)) {
        return Some(stance);
    }
    Some(Stance {
        way,
        heads: motion.heads[at * n..][..n].to_vec(),
        tips: vec![None; n],
        turns: turns.to_vec(),
        rest: false,
        thumbs: true,
    })
}

/// The stance of a skeleton that is drawn with its limbs along its back, up
/// or down, as studios' programs like them: each joint's own axes are then
/// those of the back, and stay so when the limbs are swung out from it, arms
/// to the sides, legs down and feet to the front. `None` when it is drawn
/// some other way, by what it has and by how it stands in a frame.
///
/// How a limb is turned about itself the drawing does not say: some have both
/// arms alike, and some the right as the left seen in a mirror. How it moves
/// does: elbows bend to the front, knees to the back, and arms hang.
fn drawn_out(
    motion: &Motion,
    theirs: &Skeleton,
    parts: &Parts,
    like: &Like,
    (way, turns): (DMat3, &[DQuat]),
) -> Option<Stance> {
    let at = |part| parts.get(part).map(|j| theirs.heads[j]);
    let (hips, chest) = (parts.get(Part::Hips)?, parts.chest()?);
    let head = parts.get(Part::Head)?;
    // The back is one straight piece, in the drawing and when it stands.
    let up = (theirs.heads[chest] - theirs.heads[hips]).try_normalize()?;
    let on = (theirs.heads[head] - theirs.heads[chest]).try_normalize()?;
    let bent = |a: usize, b: usize| turns[a].angle_between(turns[b]) > 1.0;
    if up.dot(on) < 0.9 || bent(hips, chest) || bent(chest, head) {
        return None;
    }
    let left = (at(Part::Thigh(0))? - at(Part::Thigh(1))?)
        .reject_from_normalized(up)
        .try_normalize()?;
    let arms = (at(Part::UpperArm(0))? - at(Part::UpperArm(1))?).reject_from_normalized(up);
    if arms.normalize_or_zero().dot(left) < 0.7 {
        return None;
    }
    let back = DQuat::from_mat3(&(way * DMat3::from_cols(left, up.cross(left), up).transpose()));
    let back = back.normalize();
    let [left, front, up] = [way.x_axis, -way.y_axis, way.z_axis];
    let part_of = |joint: usize| {
        parts
            .found
            .iter()
            .find(|(_, j)| *j == joint)
            .map(|(p, _)| *p)
    };
    let mut stance = Stance {
        way,
        heads: theirs.heads.clone(),
        tips: theirs.tips.clone(),
        turns: vec![back; theirs.names.len()],
        rest: true,
        thumbs: false,
    };
    for joint in 0..theirs.names.len() {
        let Some(parent) = theirs.parents[joint] else {
            continue;
        };
        let drawn =
            |to: Option<usize>| Some((theirs.heads[to?] - theirs.heads[joint]).normalize_or_zero());
        let part = part_of(joint);
        let points = drawn(match part {
            Some(Part::Shoulder(side)) => parts.get(Part::UpperArm(side)),
            part => part.and_then(next).and_then(|part| parts.get(part)),
        });
        // From how it is carried, by the shortest way to where it goes.
        let swung = |carried: DQuat, to: DVec3| match points {
            Some(points) if points != DVec3::ZERO => {
                (DQuat::from_rotation_arc((carried * points).normalize(), to) * carried).normalize()
            }
            _ => carried,
        };
        let out = |side: usize| if side == 0 { left } else { -left };
        // Turned about itself by quarters, until what comes after it, from
        // one part to another, goes mostly to `side`.
        let rolled = |turn: DQuat, from: Part, to: Part, side: DVec3| -> DQuat {
            let (Some(points), Some(from), Some(to)) = (points, parts.get(from), parts.get(to))
            else {
                return turn;
            };
            let goes = |(heads, turns): (&[DVec3], &[DQuat])| {
                turns[joint].inverse() * (heads[to] - heads[from]).normalize_or_zero()
            };
            let n = theirs.names.len();
            let frames = motion
                .heads
                .chunks_exact(n)
                .zip(motion.turns.chunks_exact(n));
            let sum: DVec3 = frames.map(goes).sum();
            let points = turn * points;
            let bends = (turn * sum / motion.frames() as f64).reject_from(points);
            // Not enough to say.
            if bends.length() < 0.15 || points == DVec3::ZERO {
                return turn;
            }
            let much = bends.cross(side).dot(points).atan2(bends.dot(side));
            let quarter = std::f64::consts::FRAC_PI_2;
            let much = (much / quarter).round() * quarter;
            (DQuat::from_axis_angle(points.normalize(), much) * turn).normalize()
        };
        let carried = stance.turns[parent];
        stance.turns[joint] = match part {
            Some(Part::Hips) => back,
            Some(Part::Head) => {
                // What is called a head goes up along the skull, which leans
                // back a little when the eyes look ahead.
                let higher = eyes(theirs, joint).map(|eyes| {
                    let eyes = back * (eyes - theirs.heads[joint]);
                    EYES_OVER - eyes.dot(up).atan2(eyes.dot(front))
                });
                match higher.filter(|much| much.abs() < 0.4) {
                    Some(much) => (DQuat::from_axis_angle(left, -much) * back).normalize(),
                    None => back,
                }
            }
            Some(Part::Shoulder(side)) => {
                let arm = points?;
                let to = like.collars[side].map_or(out(side), |collar| way * collar);
                let turn = DQuat::from_rotation_arc((back * arm).normalize(), to) * back;
                let (from, to) = (Part::UpperArm(side), Part::ForeArm(side));
                rolled(turn.normalize(), from, to, -up)
            }
            Some(Part::UpperArm(side)) => {
                let turn = swung(back, out(side));
                rolled(turn, Part::ForeArm(side), Part::Hand(side), front)
            }
            Some(Part::ForeArm(side)) => swung(carried, out(side)),
            Some(Part::Thigh(side)) => {
                // One that is drawn up goes down by the front or the back,
                // and not by the side.
                let down = (back * points?).dot(up) < 0.0;
                let half = DQuat::from_axis_angle(left, std::f64::consts::PI);
                let turn = swung(if down { back } else { half * back }, -up);
                rolled(turn, Part::Shin(side), Part::Foot(side), -front)
            }
            Some(Part::Shin(_)) => swung(carried, -up),
            Some(Part::Foot(_)) if points.is_some_and(|p| (carried * p).dot(front) < 0.5) => {
                // The toes are some twenty degrees under the ankle.
                swung(carried, front * 0.94 - up * 0.34)
            }
            _ => carried,
        };
        if parts.spine.contains(&joint) {
            stance.turns[joint] = back;
        } else if parts.neck.contains(&joint) {
            let to = like.neck.map_or(up, |neck| way * neck);
            stance.turns[joint] = (DQuat::from_rotation_arc(up, to) * back).normalize();
        }
    }
    for joint in 0..theirs.names.len() {
        if let Some(parent) = theirs.parents[joint] {
            let from = theirs.heads[joint] - theirs.heads[parent];
            stance.heads[joint] = stance.heads[parent] + stance.turns[parent] * from;
        }
        let (head, turn) = (stance.heads[joint], stance.turns[joint]);
        stance.tips[joint] =
            theirs.tips[joint].map(|tip| head + turn * (tip - theirs.heads[joint]));
    }
    // What came out of it stands as a body does, or it was drawn otherwise.
    stands(parts, &stance.heads).map(|_| stance)
}

/// How far the eyes are over the joint of a head that looks ahead, seen from
/// there.
const EYES_OVER: f64 = 0.62;

/// The middle between the eyes that hang from a head, if it has both.
fn eyes(skeleton: &Skeleton, head: usize) -> Option<DVec3> {
    let eye = |side| {
        let is = |j: &usize| {
            let (word, its, _) = words(&skeleton.names[*j]);
            its == Some(side) && ["eye", "eyeball"].contains(&word.as_str())
        };
        let mut below = (0..skeleton.names.len()).filter(|&j| skeleton.parents[j] == Some(head));
        below.find(is).map(|j| skeleton.heads[j])
    };
    Some((eye(0)? + eye(1)?) / 2.0)
}

/// The way a bone points: to the joint after it, or to its tip.
fn along(skeleton: &Skeleton, heads: &[DVec3], from: usize, to: Option<usize>) -> Option<DVec3> {
    let end = match to {
        Some(to) => heads[to],
        None => {
            let child = skeleton.parents.iter().position(|p| *p == Some(from));
            child.map(|c| heads[c]).or(skeleton.tips[from])?
        }
    };
    (end - heads[from]).try_normalize()
}

/// What `part` points at.
fn next(part: Part) -> Option<Part> {
    Some(match part {
        Part::UpperArm(s) => Part::ForeArm(s),
        Part::ForeArm(s) => Part::Hand(s),
        Part::Hand(s) => Part::Finger(s, 2, 0),
        Part::Thigh(s) => Part::Shin(s),
        Part::Shin(s) => Part::Foot(s),
        Part::Foot(s) => Part::Toe(s),
        Part::Finger(s, f, i) if i < 2 => Part::Finger(s, f, i + 1),
        _ => return None,
    })
}

/// What a bone of `part` is turned after: how that one is brought to the
/// other's stance is how this one is, before it has any turn of its own.
fn before(part: Part) -> Option<Part> {
    Some(match part {
        Part::ForeArm(s) => Part::UpperArm(s),
        Part::Hand(s) => Part::ForeArm(s),
        Part::Shin(s) => Part::Thigh(s),
        Part::Toe(s) => Part::Foot(s),
        Part::Finger(s, _, 0) => Part::Hand(s),
        Part::Finger(s, f, i) => Part::Finger(s, f, i - 1),
        _ => return None,
    })
}

/// A palm: the way the hand points and the way across its knuckles.
fn palm(parts: &Parts, heads: &[DVec3], side: usize) -> Option<DMat3> {
    let knuckle = |finger| parts.get(Part::Finger(side, finger, 0)).map(|j| heads[j]);
    let hand = heads[parts.get(Part::Hand(side))?];
    let (first, last) = (knuckle(1)?, knuckle(4)?);
    let along = (knuckle(2).unwrap_or((first + last) / 2.0) - hand).try_normalize()?;
    let across = (first - last)
        .reject_from_normalized(along)
        .try_normalize()?;
    Some(DMat3::from_cols(along, across, along.cross(across)))
}

/// Two bodies, the one that moved and the one that is to, each standing.
struct Pair<'a> {
    theirs: &'a Skeleton,
    their: &'a Parts,
    /// Where their joints are as they stand, in our axes.
    heads: &'a [DVec3],
    ours: &'a Skeleton,
    our: &'a Parts,
    up: DVec3,
    /// Whether their stance is one of rest, and not only the first in the
    /// recording.
    rest: bool,
}

impl Pair<'_> {
    /// The turn that brings our bone for `part`, at rest, to how theirs
    /// stands.
    fn align(&self, part: Part) -> DQuat {
        let (Some(ours), Some(theirs)) = (self.our.get(part), self.their.get(part)) else {
            return before(part).map_or(DQuat::IDENTITY, |part| self.align(part));
        };
        if let Part::Hand(side) = part {
            let our = palm(self.our, &self.ours.heads, side);
            let their = palm(self.their, self.heads, side);
            if let (Some(our), Some(their)) = (our, their) {
                return DQuat::from_mat3(&(their * our.transpose())).normalize();
            }
        }
        let carried = before(part).map_or(DQuat::IDENTITY, |part| self.align(part));
        // Both point at the same part, or both at whatever comes next.
        let after = next(part).filter(|&part| {
            let there = |parts: &Parts| parts.get(part).is_some();
            there(self.our) && there(self.their)
        });
        let ours = along(
            self.ours,
            &self.ours.heads,
            ours,
            after.and_then(|part| self.our.get(part)),
        );
        let theirs = along(
            self.theirs,
            self.heads,
            theirs,
            after.and_then(|part| self.their.get(part)),
        );
        let (Some(ours), Some(theirs)) = (ours, theirs) else {
            return carried;
        };
        match part {
            // The soles are flat on the ground in both, whatever the height
            // of the ankles over them: only where the toes point is another.
            Part::Foot(_) if self.rest => {
                let flat = |v: DVec3| v.reject_from_normalized(self.up).try_normalize();
                match (flat(ours), flat(theirs)) {
                    (Some(a), Some(b)) => DQuat::from_rotation_arc(a, b),
                    _ => DQuat::IDENTITY,
                }
            }
            Part::Hips | Part::Head | Part::Shoulder(_) | Part::Toe(_) => carried,
            _ => (DQuat::from_rotation_arc((carried * ours).normalize(), theirs) * carried)
                .normalize(),
        }
    }

    /// The same for the back, which stands upright in both.
    fn back(&self, chest: bool) -> DQuat {
        if self.rest {
            return DQuat::IDENTITY;
        }
        let of = |parts: &Parts, heads: &[DVec3]| -> Option<DMat3> {
            let at = |part| parts.get(part).map(|j| heads[j]);
            let hips = at(Part::Hips)?;
            let up = (heads[parts.chest()?] - hips).try_normalize().or_else(|| {
                let head = at(Part::Head)?;
                (head - hips).try_normalize()
            })?;
            let (left, right) = match chest {
                true => (at(Part::UpperArm(0))?, at(Part::UpperArm(1))?),
                false => (at(Part::Thigh(0))?, at(Part::Thigh(1))?),
            };
            let left = (left - right).reject_from_normalized(up).try_normalize()?;
            Some(DMat3::from_cols(left, up.cross(left), up))
        };
        match (of(self.our, &self.ours.heads), of(self.their, self.heads)) {
            (Some(ours), Some(theirs)) => {
                DQuat::from_mat3(&(theirs * ours.transpose())).normalize()
            }
            _ => DQuat::IDENTITY,
        }
    }
}

// --- the fitting ----------------------------------------------------------

/// Which joint a bone is turned by: one, or somewhere between two.
#[derive(Clone, Copy, Debug)]
struct By {
    joints: [usize; 2],
    between: f64,
    align: DQuat,
}

/// The joints that turn `count` bones in a row, out of a row of theirs that
/// comes after `foot`. `whole`: the last of ours is the last of theirs; a
/// neck has the head after it, and stops short of that.
fn shared(foot: usize, row: &[usize], count: usize, whole: bool) -> Vec<([usize; 2], f64)> {
    let joint = |i: usize| match i.checked_sub(1) {
        None => foot,
        Some(i) => row[i.min(row.len() - 1)],
    };
    (1..=count)
        .map(|k| {
            let at = match whole {
                true => row.len() as f64 * k as f64 / count as f64,
                false => (row.len() + 1) as f64 * k as f64 / (count + 1) as f64,
            };
            let low = at.floor() as usize;
            match row.is_empty() {
                true => ([foot, foot], 0.0),
                false => ([joint(low), joint(low + 1)], at - at.floor()),
            }
        })
        .collect()
}

fn some_names(names: &[String]) -> String {
    let mut some: Vec<&str> = names.iter().take(12).map(String::as_str).collect();
    if names.len() > some.len() {
        some.push("...");
    }
    some.join(", ")
}

/// How the bones of `armature` move, as `motion` does. The bones it has no
/// joint for stay as `pose` has them, and are in no track.
pub fn fit(
    motion: &Motion,
    armature: &Armature,
    pose: &Pose,
    wish: &Wish,
) -> Result<Vec<Track>, String> {
    if motion.frames() == 0 || !(motion.fps.is_finite() && motion.fps > 0.0) {
        return Err("there is no movement in it".into());
    }
    let rests: Vec<DAffine3> = armature.bones.iter().map(|b| b.rest()).collect();
    let ours = Skeleton {
        names: armature.bones.iter().map(|b| b.name.clone()).collect(),
        parents: armature.bones.iter().map(|b| b.parent).collect(),
        heads: armature.bones.iter().map(|b| b.head).collect(),
        tips: armature.bones.iter().map(|b| Some(b.tail)).collect(),
    };
    let mut theirs = Skeleton {
        names: motion.joints.iter().map(|j| j.name.clone()).collect(),
        parents: motion.joints.iter().map(|j| j.parent).collect(),
        heads: motion.joints.iter().map(|j| j.head).collect(),
        tips: motion.joints.iter().map(|j| j.tip).collect(),
    };
    let (our, their) = (parts(&ours), parts(&theirs));
    let our_way = stands(&our, &ours.heads).ok_or_else(|| {
        format!(
            "this skeleton is not told to be a person's: hips, feet and hands are looked for \
             by name, and it has {}",
            some_names(&ours.names)
        )
    })?;
    let n = motion.joints.len();
    // Which way a bone of ours goes, for a body that looks to −Y.
    let goes = |from: Option<usize>, to: Option<usize>| -> Option<DVec3> {
        let points = (ours.heads[to?] - ours.heads[from?]).try_normalize()?;
        Some(our_way.transpose() * points)
    };
    let like = Like {
        neck: goes(our.neck.first().copied(), our.get(Part::Head)),
        collars: [0, 1].map(|side| {
            let part = |part| our.get(part);
            goes(part(Part::Shoulder(side)), part(Part::UpperArm(side)))
        }),
    };
    let stance = stance(motion, &theirs, &their, &like).ok_or_else(|| {
        format!(
            "the movement is not told to be a person's: hips, feet and hands are looked for \
             by name, and it has {}",
            some_names(&theirs.names)
        )
    })?;
    let their_way = stance.way;
    let up = our_way.z_axis;
    // From their axes to ours.
    let over = our_way * their_way.transpose();
    let over_turn = DQuat::from_mat3(&over).normalize();
    let stood: Vec<DVec3> = stance.heads.iter().map(|p| over * *p).collect();
    theirs.tips = stance.tips.iter().map(|tip| Some(over * (*tip)?)).collect();
    let pair = Pair {
        theirs: &theirs,
        their: &their,
        heads: &stood,
        ours: &ours,
        our: &our,
        up,
        rest: stance.rest,
    };

    // What turns what.
    let mut by: Vec<Option<By>> = vec![None; ours.names.len()];
    for &(part, bone) in &our.found {
        let told = stance.thumbs || !matches!(part, Part::Finger(_, 0, _));
        let Some(joint) = their.get(part).filter(|_| told) else {
            continue;
        };
        by[bone] = Some(By {
            joints: [joint, joint],
            between: 0.0,
            align: match part {
                Part::Hips => pair.back(false),
                Part::Head | Part::Shoulder(_) => pair.back(true),
                part => pair.align(part),
            },
        });
    }
    let hips = our.get(Part::Hips).expect("it stands");
    let their_hips = their.get(Part::Hips).expect("it stands");
    let rows = [
        (&our.spine, their_hips, &their.spine, true),
        (
            &our.neck,
            their.chest().unwrap_or(their_hips),
            &their.neck,
            false,
        ),
    ];
    for (bones, foot, row, whole) in rows {
        for (&bone, (joints, between)) in bones.iter().zip(shared(foot, row, bones.len(), whole)) {
            by[bone] = Some(By {
                joints,
                between,
                align: pair.back(true),
            });
        }
    }

    // Where it goes: the middle between the legs' joints, in legs' lengths.
    let leg = |parts: &Parts, heads: &[DVec3]| -> f64 {
        let at = |part| parts.get(part).map(|j| heads[j]);
        let one = |side| {
            let (a, b, c) = (
                at(Part::Thigh(side))?,
                at(Part::Shin(side))?,
                at(Part::Foot(side))?,
            );
            Some(a.distance(b) + b.distance(c))
        };
        (one(0).unwrap_or(0.0) + one(1).unwrap_or(0.0)) / 2.0
    };
    let scale = leg(&our, &ours.heads) / leg(&their, &stance.heads);
    if !(scale.is_finite() && scale > 0.0) {
        return Err("its legs have no length".into());
    }
    let both = |parts: &Parts, part: fn(usize) -> Part| {
        [0, 1].map(|side| parts.get(part(side)).expect("it stands"))
    };
    let their_thighs = both(&their, Part::Thigh);
    let their_feet = both(&their, Part::Foot);
    let middle = |heads: [DVec3; 2]| (heads[0] + heads[1]) / 2.0;
    let our_thighs = middle(both(&our, Part::Thigh).map(|j| ours.heads[j]));
    let our_ankles = both(&our, Part::Foot)
        .map(|j| ours.heads[j].dot(up))
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    let steps = [0, 1].map(|side| flat_steps(motion, &their, side, their_way.z_axis));
    // The ground they were on: where an ankle is when its sole is on it.
    let mut low: Vec<f64> = steps.iter().flatten().map(|step| step.ankle).collect();
    if low.is_empty() {
        low = motion
            .heads
            .chunks_exact(n)
            .map(|heads| {
                let ankles = their_feet.map(|j| heads[j].dot(their_way.z_axis));
                ankles[0].min(ankles[1])
            })
            .collect();
        low.sort_by(f64::total_cmp);
        low.truncate(low.len() / 10 + 1);
    }
    let ground = middle_one(low).unwrap_or(0.0);
    let toes_ground = middle_one(steps.iter().flatten().map(|step| step.toes).collect());
    // A sole is flat on the ground here when theirs is, however their
    // skeleton is drawn: many have their toes hang a little.
    for (side, steps) in steps.iter().enumerate() {
        let (Some(bone), Some(foot)) = (our.get(Part::Foot(side)), their.get(Part::Foot(side)))
        else {
            continue;
        };
        let toe = their.get(Part::Toe(side));
        let (Some(points), Some(by)) = (along(&theirs, &stood, foot, toe), by[bone].as_mut())
        else {
            continue;
        };
        let falls = steps.iter().map(|step| step.falls).collect();
        let Some(falls) = middle_one(falls) else {
            continue;
        };
        let Some(ahead) = points.reject_from_normalized(up).try_normalize() else {
            continue;
        };
        // How much lower the toes are than when they stand on them: as theirs
        // are drawn, when ours are flat then, and else as ours are, which
        // point where theirs do.
        let toes = our.get(Part::Toe(side));
        let has = match stance.rest {
            true => points.dot(up).asin(),
            false => along(&ours, &ours.heads, bone, toes).map_or(falls, |p| p.dot(up).asin()),
        };
        let much = (falls - has).clamp(-0.6, 0.6);
        by.align = (DQuat::from_axis_angle(up.cross(ahead), much) * by.align).normalize();
    }

    let speed = match wish.speed {
        speed if speed.is_finite() && speed > 0.0 => speed,
        _ => 1.0,
    };
    let from = wish.from.clamp(0.0, motion.seconds());
    let left = motion.seconds() - from;
    let seconds = match wish.seconds {
        seconds if seconds > 0.0 => seconds.min(left),
        _ => left,
    };
    // Files round how long a frame is: a hundredth of one is not missed.
    let frames = (seconds / speed * wish.fps + 0.01).floor().max(0.0);
    if frames > MOST_FRAMES {
        return Err(format!(
            "it is {:.0} minutes long, which is too long: say how many `seconds` of it",
            seconds / 60.0
        ));
    }

    // Which way they look: across their hips, on the ground.
    let looks = |turn: DQuat| -> Option<DVec3> {
        (turn * our_way.x_axis)
            .reject_from_normalized(up)
            .try_normalize()
    };
    let turned = |by: &By, at: f64| -> DQuat {
        let one = |joint: usize| {
            let since = motion.turn(joint, at) * stance.turns[joint].inverse();
            over_turn * since * over_turn.inverse()
        };
        let turn = match by.joints {
            [a, b] if a == b || by.between <= 0.0 => one(a),
            [a, b] => one(a).slerp(one(b), by.between),
        };
        (turn * by.align).normalize()
    };
    let hips_by = by[hips].expect("both have hips");
    let legs_at = |at: f64| over * middle(their_thighs.map(|j| motion.head(j, at)));
    // How ours stand now.
    let now = crate::armature::posed_fk(armature, pose);
    let now_turn = turn_of(&now[hips]) * turn_of(&rests[hips]).inverse();
    let now_legs = now[hips].transform_point3(rests[hips].inverse().transform_point3(our_thighs));
    let (heading, start) = match wish.place {
        Place::Recorded => (DQuat::IDENTITY, DVec3::ZERO),
        _ => {
            let theirs = looks(turned(&hips_by, from));
            let heading = match (theirs, looks(now_turn)) {
                (Some(theirs), Some(ours)) => about(up, theirs, ours),
                _ => DQuat::IDENTITY,
            };
            let first = heading * legs_at(from) * scale;
            (heading, (now_legs - first).reject_from_normalized(up))
        }
    };

    let mut tracks: Vec<Track> = Vec::new();
    for (bone, by) in by.iter().enumerate() {
        if by.is_some() {
            tracks.push(Track {
                bone,
                turns: Vec::with_capacity(frames as usize + 1),
                places: Vec::new(),
            });
        }
    }
    // What of the feet comes near the ground: their joint and how high it is
    // when it stands, and ours.
    let mut soles: Vec<Sole> = Vec::new();
    for side in 0..2 {
        for (part, low) in [
            (Part::Foot(side), Some(ground)),
            (Part::Toe(side), toes_ground),
        ] {
            if let (Some(bone), Some(joint), Some(low)) = (our.get(part), their.get(part), low) {
                soles.push([(joint, low), (bone, ours.heads[bone].dot(up))]);
            }
        }
    }
    let hips_track = tracks.iter().position(|track| track.bone == hips);
    let hips_track = hips_track.expect("both have hips");
    let mut posed = rests.clone();
    for frame in 0..=frames as usize {
        let mut hips_base = DAffine3::IDENTITY;
        let at = from + frame as f64 / wish.fps * speed;
        let mut track = tracks.iter_mut();
        for (bone, by) in by.iter().enumerate() {
            let parent = ours.parents[bone];
            let base = match parent {
                Some(p) => posed[p] * rests[p].inverse() * rests[bone],
                None => rests[bone],
            };
            let mut local = pose.transform(&armature.bones[bone].name);
            if let Some(by) = by {
                let track = track.next().expect("one for each");
                let turn = heading * turned(by, at);
                let full = turn * turn_of(&rests[bone]);
                let mut turn = (turn_of(&base).inverse() * full).normalize();
                if track.turns.last().is_some_and(|last| last.dot(turn) < 0.0) {
                    turn = -turn;
                }
                local.rotation = turn;
                track.turns.push(turn);
                if bone == hips {
                    hips_base = base;
                    let mut legs = heading * legs_at(at) * scale + start;
                    legs += up * (our_ankles - ground * scale);
                    if wish.place == Place::OnTheSpot {
                        legs = now_legs.reject_from_normalized(up) + up * legs.dot(up);
                    }
                    let whole = full * turn_of(&rests[bone]).inverse();
                    let head = legs - whole * (our_thighs - ours.heads[bone]);
                    local.translation = base.inverse().transform_point3(head);
                    track.places.push(local.translation);
                }
            }
            posed[bone] = base * local.to_affine();
        }
        // The lowest of the feet is as far over the ground as theirs is: on
        // the tips of longer toes a body stands higher.
        let lowest =
            |high: &dyn Fn(&Sole) -> f64| soles.iter().map(high).fold(f64::INFINITY, f64::min);
        let theirs =
            lowest(&|[(joint, low), _]| motion.head(*joint, at).dot(their_way.z_axis) - low);
        let ours = lowest(&|[_, (bone, low)]| posed[*bone].translation.dot(up) - low);
        let higher = theirs * scale - ours;
        if higher.is_finite() {
            let place = &mut tracks[hips_track].places[frame];
            *place += hips_base.inverse().transform_vector3(up * higher);
        }
    }
    Ok(tracks)
}

/// A sole: their joint over it and our bone, each with how high it is at rest.
type Sole = [(usize, f64); 2];

/// A moment in which a sole is on the ground.
struct Step {
    /// How high the ankle is, and where the toes begin.
    ankle: f64,
    toes: f64,
    /// The angle at which the foot points down from it to the toes, up being
    /// more.
    falls: f64,
}

/// The moments in which the foot of `side` stands: neither its ankle nor its
/// toes go anywhere, and the ankle is about as low as it gets.
fn flat_steps(motion: &Motion, parts: &Parts, side: usize, up: DVec3) -> Vec<Step> {
    let at = |part| parts.get(part);
    let (Some(foot), Some(toe), Some(shin), Some(thigh)) = (
        at(Part::Foot(side)),
        at(Part::Toe(side)),
        at(Part::Shin(side)),
        at(Part::Thigh(side)),
    ) else {
        return Vec::new();
    };
    let n = motion.joints.len();
    let frames: Vec<&[DVec3]> = motion.heads.chunks_exact(n).collect();
    let Some(first) = frames.first() else {
        return Vec::new();
    };
    let leg = first[thigh].distance(first[shin]) + first[shin].distance(first[foot]);
    let mut heights: Vec<f64> = frames.iter().map(|heads| heads[foot].dot(up)).collect();
    heights.sort_by(f64::total_cmp);
    let lowest = heights[heights.len() / 20];
    // Of a leg's length: a hand's breadth a second, and a finger's.
    let (slow, near) = (0.15 * leg / motion.fps, 0.06 * leg);
    frames
        .windows(2)
        .filter(|pair| {
            let still = |joint: usize| pair[0][joint].distance(pair[1][joint]) < slow;
            still(foot) && still(toe) && pair[1][foot].dot(up) < lowest + near
        })
        .filter_map(|pair| {
            let points = (pair[1][toe] - pair[1][foot]).try_normalize()?;
            Some(Step {
                ankle: pair[1][foot].dot(up),
                toes: pair[1][toe].dot(up),
                falls: points.dot(up).clamp(-1.0, 1.0).asin(),
            })
        })
        .collect()
}

fn middle_one(mut numbers: Vec<f64>) -> Option<f64> {
    numbers.sort_by(f64::total_cmp);
    numbers.get(numbers.len() / 2).copied()
}

fn turn_of(frame: &DAffine3) -> DQuat {
    frame.to_scale_rotation_translation().1.normalize()
}

/// The turn about `up` that takes `from` to `to`, both across it.
fn about(up: DVec3, from: DVec3, to: DVec3) -> DQuat {
    let angle = from.cross(to).dot(up).atan2(from.dot(to));
    DQuat::from_axis_angle(up, angle)
}

/// The movement a skeleton here makes, frame by frame from `start` to `end`,
/// to be fitted to another. `at` gives how it is posed in a frame.
pub fn recorded(
    armature: &Armature,
    fps: f64,
    start: i32,
    end: i32,
    mut at: impl FnMut(f64) -> Vec<DAffine3>,
) -> Motion {
    let rests: Vec<DQuat> = armature.bones.iter().map(|b| turn_of(&b.rest())).collect();
    let mut motion = Motion {
        joints: armature
            .bones
            .iter()
            .map(|b| Joint {
                name: b.name.clone(),
                parent: b.parent,
                head: b.head,
                tip: Some(b.tail),
            })
            .collect(),
        fps,
        turns: Vec::new(),
        heads: Vec::new(),
    };
    for frame in start..=end.max(start) {
        for (posed, rest) in at(f64::from(frame)).iter().zip(&rests) {
            motion.turns.push(turn_of(posed) * rest.inverse());
            motion.heads.push(posed.translation);
        }
    }
    motion
}

#[cfg(test)]
mod tests;
