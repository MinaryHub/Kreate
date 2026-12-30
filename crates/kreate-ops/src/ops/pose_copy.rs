//! A pose copied off some bones and put on them again — at another frame, on
//! another character of the same names, or on the other side: the second
//! half of a walk is the first half mirrored.

use kreate_math::{DMat3, DQuat, DTransform, DVec3};
use kreate_scene::armature::{mirrored_name, Armature};
use kreate_scene::{DocMut, Document};

use super::pose::posed_object;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

/// The first line, so that other text is not taken for a pose.
const HEADER: &str = "kreate pose 1";

/// The selected bones' poses as text, or every bone's with none selected:
/// what [`PastePose`] takes. `None` with no armature active.
pub fn copied(doc: &Document) -> Option<(String, usize)> {
    let object = posed_object(doc)?;
    let (_, armature) = doc.armature_of(object)?;
    let pose = &doc.object(object)?.pose;
    let any = armature.bones.iter().any(|b| pose.is_selected(&b.name));
    let mut text = HEADER.to_string();
    let mut count = 0;
    for bone in &armature.bones {
        if any && !pose.is_selected(&bone.name) {
            continue;
        }
        let t = pose.transform(&bone.name);
        let (l, r, s) = (t.translation, t.rotation, t.scale);
        // The name last: it may have spaces in it.
        text.push_str(&format!(
            "\n{} {} {} {} {} {} {} {} {} {} {}",
            l.x, l.y, l.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z, bone.name
        ));
        count += 1;
    }
    (count > 0).then_some((text, count))
}

fn read(text: &str) -> Option<Vec<(String, DTransform)>> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    lines
        .map(|line| {
            let mut parts = line.splitn(11, ' ');
            let mut n = [0.0f64; 10];
            for slot in &mut n {
                *slot = parts.next()?.parse().ok().filter(|v: &f64| v.is_finite())?;
            }
            let rotation = DQuat::from_xyzw(n[3], n[4], n[5], n[6]);
            (rotation.length_squared() > 1e-12).then_some(())?;
            Some((
                parts.next()?.to_string(),
                DTransform {
                    translation: DVec3::new(n[0], n[1], n[2]),
                    rotation: rotation.normalize(),
                    scale: DVec3::new(n[7], n[8], n[9]),
                },
            ))
        })
        .collect()
}

/// What `from`'s pose is on `to`, seen in a mirror across the armature's
/// middle: the turn and the shift taken to the armature's axes, mirrored in
/// X, and brought back into `to`'s own — so it does not matter how either
/// bone is rolled.
pub(super) fn mirrored(armature: &Armature, from: usize, to: usize, t: DTransform) -> DTransform {
    let axes = |i: usize| armature.bones[i].rest().to_scale_rotation_translation().1;
    let (from, back) = (axes(from), axes(to).inverse());
    let mirror = DMat3::from_diagonal(DVec3::new(-1.0, 1.0, 1.0));
    let turn = DMat3::from_quat(from * t.rotation * from.inverse());
    let turn = DQuat::from_mat3(&(mirror * turn * mirror));
    DTransform {
        translation: back * (mirror * (from * t.translation)),
        rotation: (back * turn * back.inverse()).normalize(),
        scale: t.scale,
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct PastePoseParams {
    /// What was copied.
    #[param(hidden)]
    pub data: String,
    /// On the other side's bones, left for right, as in a mirror.
    pub mirrored: bool,
    #[param(hidden)]
    pub autokey: bool,
    #[param(hidden)]
    pub key_frame: f64,
}

impl Default for PastePoseParams {
    fn default() -> Self {
        Self {
            data: String::new(),
            mirrored: false,
            autokey: false,
            key_frame: 1.0,
        }
    }
}

/// Puts a copied pose on the bones of the same names, or mirrored on the
/// ones across.
pub struct PastePose;

impl Operator for PastePose {
    type Params = PastePoseParams;
    fn id() -> &'static str {
        "pose.paste"
    }
    fn label() -> &'static str {
        "Paste Pose"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed_object(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let poses = read(&params.data)
            .ok_or_else(|| OpError::Failed("that is not a copied pose".into()))?;
        let Some(object) = posed_object(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let Some((_, armature)) = doc.document().armature_of(object) else {
            return Ok(OpResult::Cancelled);
        };
        let put: Vec<(String, DTransform)> = poses
            .into_iter()
            .filter_map(|(name, t)| {
                let from = armature.bone_index(&name)?;
                if !params.mirrored {
                    return Some((name, t));
                }
                // A bone of no side, a spine, is its own mirror; so is one
                // whose other side is not there.
                let to = mirrored_name(&name)
                    .and_then(|other| armature.bone_index(&other))
                    .unwrap_or(from);
                let name = armature.bones[to].name.clone();
                Some((name, mirrored(armature, from, to, t)))
            })
            .collect();
        if put.is_empty() {
            return Err(OpError::Failed(
                "this armature has none of the copied bones".into(),
            ));
        }
        let d = doc.document_mut();
        let Some(o) = d.object_mut(object) else {
            return Ok(OpResult::Cancelled);
        };
        for (name, t) in &put {
            o.pose.entry(name).transform = *t;
        }
        if params.autokey && params.key_frame.is_finite() {
            let bones: Vec<String> = put.into_iter().map(|(name, _)| name).collect();
            crate::ops::anim::key_bones(
                d,
                object,
                &bones,
                params.key_frame,
                &["location", "rotation_quaternion", "scale"],
            );
        }
        Ok(OpResult::Finished)
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<PastePose>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::{OperatorRegistry, PropertyMap, PropertyValue};
    use kreate_scene::armature::{posed, Bone};
    use kreate_scene::document::{Object, ObjectData, ObjectId};

    /// A body with two arms of two bones, the right one rolled another way.
    fn body() -> (Document, ObjectId) {
        let mut a = Armature::new("Body");
        let mut add = |name: &str, parent, head, tail, roll| {
            a.add_bone(Bone {
                name: name.into(),
                parent,
                head: DVec3::from_array(head),
                tail: DVec3::from_array(tail),
                roll,
                ..Bone::default()
            })
        };
        let spine = add("Spine", None, [0.0; 3], [0.0, 0.0, 1.0], 0.0);
        for (side, x, roll) in [(".L", 1.0, 0.3), (".R", -1.0, 1.1)] {
            let arm = add(
                &format!("Upper Arm{side}"),
                Some(spine),
                [0.2 * x, 0.0, 1.0],
                [0.6 * x, 0.0, 0.9],
                roll,
            );
            add(
                &format!("Fore{side}"),
                Some(arm),
                [0.6 * x, 0.0, 0.9],
                [1.0 * x, 0.1, 0.9],
                roll * 2.0,
            );
        }
        let mut doc = Document::new();
        let data = doc.add_armature(a);
        let id = doc.add_object(Object::new("Body", ObjectData::Armature(data)));
        doc.selection.clear();
        doc.selection.add(id);
        doc.selection.active = Some(id);
        (doc, id)
    }

    fn pose(doc: &mut Document, id: ObjectId, bone: &str, axis: DVec3, angle: f64) {
        let entry = doc.object_mut(id).unwrap().pose.entry(bone);
        entry.transform.rotation = DQuat::from_axis_angle(axis.normalize(), angle);
        entry.transform.translation = DVec3::new(0.05, 0.02, -0.03);
        entry.selected = true;
    }

    fn paste(doc: &mut Document, data: String, more: &[(&'static str, PropertyValue)]) {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut p = PropertyMap::new();
        p.set("data", PropertyValue::Text(data));
        for (name, value) in more {
            p.set(name, value.clone());
        }
        let ctx = Context { mode: Mode::Object };
        History::new()
            .dispatch(&r, doc, &ctx, "pose.paste", &p)
            .unwrap();
    }

    fn tips(doc: &Document, id: ObjectId) -> Vec<(String, DVec3)> {
        let (_, a) = doc.armature_of(id).unwrap();
        posed(a, &doc.object(id).unwrap().pose)
            .iter()
            .zip(&a.bones)
            .map(|(f, b)| (b.name.clone(), f.transform_point3(DVec3::Y * b.length())))
            .collect()
    }

    #[test]
    fn a_pose_goes_back_on_the_bones_it_was_copied_from() {
        let (mut doc, id) = body();
        pose(&mut doc, id, "Upper Arm.L", DVec3::new(1.0, 2.0, 3.0), 0.7);
        let want = doc.object(id).unwrap().pose.clone();
        let (text, count) = copied(&doc).unwrap();
        assert_eq!(count, 1, "only the selected bone");
        let entry = doc.object_mut(id).unwrap().pose.entry("Upper Arm.L");
        entry.transform = DTransform::IDENTITY;
        let key = [
            ("autokey", PropertyValue::Bool(true)),
            ("key_frame", PropertyValue::Float(12.0)),
        ];
        paste(&mut doc, text, &key);
        let o = doc.object(id).unwrap();
        let (a, b) = (
            o.pose.transform("Upper Arm.L"),
            want.transform("Upper Arm.L"),
        );
        assert!(a.rotation.angle_between(b.rotation) < 1e-9);
        assert!((a.translation - b.translation).length() < 1e-12);
        // Keyed where it was put.
        let action = doc.action(o.action.unwrap()).unwrap();
        assert_eq!(action.curves.len(), 10);
        assert!(action.curves.iter().all(|c| c.keys[0].frame == 12.0));
    }

    #[test]
    fn a_mirrored_pose_is_the_mirror_image_whatever_the_bones_rolls() {
        let (mut doc, id) = body();
        pose(&mut doc, id, "Spine", DVec3::new(0.3, 1.0, 0.2), 0.4);
        pose(&mut doc, id, "Upper Arm.L", DVec3::new(1.0, 2.0, 3.0), 0.7);
        pose(&mut doc, id, "Fore.L", DVec3::new(-1.0, 0.2, 0.5), 1.2);
        let before = tips(&doc, id);
        let (text, _) = copied(&doc).unwrap();
        paste(&mut doc, text, &[("mirrored", PropertyValue::Bool(true))]);
        let after = tips(&doc, id);
        for (name, tip) in before.iter().filter(|(n, _)| !n.ends_with(".R")) {
            let other = mirrored_name(name).unwrap_or(name.clone());
            let there = after.iter().find(|(n, _)| *n == other).unwrap().1;
            let want = DVec3::new(-tip.x, tip.y, tip.z);
            assert!((there - want).length() < 1e-9, "{other}: {there} {want}");
        }
    }

    #[test]
    fn text_that_is_no_pose_is_refused() {
        assert!(read("hello").is_none());
        assert!(read(&format!("{HEADER}\n1 2 3")).is_none());
        assert!(read(&format!("{HEADER}\n0 0 0 0 0 0 0 1 1 1 Bone")).is_none());
        assert!(read(&format!("{HEADER}\n0 0 0 0 0 0 NaN 1 1 1 Bone")).is_none());
    }
}
