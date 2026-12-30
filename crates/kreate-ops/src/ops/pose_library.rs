//! Poses kept with a skeleton under a name: the fist, the smile, the four
//! poses of a walk. Put on again in part or whole, on either side.

use kreate_math::DTransform;
use kreate_scene::armature::{mirrored_name, LibraryPose};
use kreate_scene::{DocMut, Document};

use super::pose::posed_object;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddPose>();
    registry.register::<ApplyPose>();
    registry.register::<RenamePose>();
    registry.register::<RemovePose>();
}

fn posed(doc: &Document) -> bool {
    posed_object(doc).is_some()
}

/// Which of the skeleton's poses `name` is.
fn pose_asked(poses: &[LibraryPose], name: &str) -> Result<usize, OpError> {
    let name = name.trim();
    let is = |p: &LibraryPose| p.name == name;
    let like = |p: &LibraryPose| p.name.eq_ignore_ascii_case(name);
    let at = poses.iter().position(is);
    at.or_else(|| poses.iter().position(like)).ok_or_else(|| {
        let names = || poses.iter().map(|p| p.name.as_str());
        let near = crate::script::did_you_mean(name, names());
        OpError::Failed(match poses.is_empty() {
            true => "it has no poses kept yet: pose.library_add keeps this one".into(),
            false => format!(
                "no pose called {name:?}{near}; there are {}",
                names().collect::<Vec<_>>().join(", ")
            ),
        })
    })
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddPoseParams {
    /// What it is called; one of that name is replaced. Empty for a name of
    /// its own.
    pub name: String,
    /// Which bones it holds, by name, with a comma between them and `*` for
    /// any letters: "Hand.L, Finger*.L". Empty: those selected, or all of
    /// them with none selected.
    pub bones: String,
}

/// Keeps the pose as it stands, under a name.
pub struct AddPose;

impl Operator for AddPose {
    type Params = AddPoseParams;
    fn id() -> &'static str {
        "pose.library_add"
    }
    fn label() -> &'static str {
        "Add Pose to Library"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed(doc)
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
        let (Some((id, armature)), Some(o)) = (d.armature_of(object), d.object(object)) else {
            return Ok(OpResult::Cancelled);
        };
        let mut bones = match params.bones.trim() {
            "" => super::anim::selected_bones(d, object),
            named => super::anim::bones_named(d, object, named)?,
        };
        if bones.is_empty() {
            bones = armature.bones.iter().map(|b| b.name.clone()).collect();
        }
        let held = bones.into_iter().map(|b| {
            let t = o.pose.transform(&b);
            (b, t)
        });
        let taken = |name: &str| armature.poses.iter().any(|p| p.name == name);
        let name = match params.name.trim() {
            "" => (1..)
                // i18n-exempt: a datablock's name
                .map(|i| format!("Pose {i}"))
                .find(|name| !taken(name))
                .unwrap_or_default(),
            name => name.to_string(),
        };
        let pose = LibraryPose {
            name,
            bones: held.collect(),
        };
        if armature.poses.contains(&pose) {
            return Ok(OpResult::Cancelled);
        }
        let Some(a) = doc.document_mut().armature_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        match a.poses.iter_mut().find(|p| p.name == pose.name) {
            Some(there) => *there = pose,
            None => a.poses.push(pose),
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ApplyPoseParams {
    /// Which pose.
    pub name: String,
    /// How much of it: 0.5 is half the way there from how the bones are now.
    #[param(min = 0.0, max = 2.0, soft_max = 1.0)]
    pub blend: f64,
    /// On the other side's bones, left for right, as in a mirror.
    pub mirrored: bool,
    /// Only on those of its bones that are selected.
    pub only_selected_bones: bool,
    #[param(hidden)]
    pub autokey: bool,
    #[param(hidden)]
    pub key_frame: f64,
}

impl Default for ApplyPoseParams {
    fn default() -> Self {
        Self {
            name: String::new(),
            blend: 1.0,
            mirrored: false,
            only_selected_bones: false,
            autokey: false,
            key_frame: 1.0,
        }
    }
}

/// Puts a kept pose on its bones, whole or part of the way.
pub struct ApplyPose;

impl Operator for ApplyPose {
    type Params = ApplyPoseParams;
    fn id() -> &'static str {
        "pose.library_apply"
    }
    fn label() -> &'static str {
        "Apply Pose from Library"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed(doc)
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
        let (Some((_, armature)), Some(o)) = (d.armature_of(object), d.object(object)) else {
            return Ok(OpResult::Cancelled);
        };
        if !params.blend.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let pose = &armature.poses[pose_asked(&armature.poses, &params.name)?];
        let put: Vec<(String, DTransform)> = pose
            .bones
            .iter()
            .filter_map(|(name, t)| {
                let from = armature.bone_index(name)?;
                let (to, t) = match params.mirrored {
                    false => (from, *t),
                    true => {
                        let to = mirrored_name(name)
                            .and_then(|other| armature.bone_index(&other))
                            .unwrap_or(from);
                        (to, super::pose_copy::mirrored(armature, from, to, *t))
                    }
                };
                let name = armature.bones[to].name.clone();
                if params.only_selected_bones && !o.pose.is_selected(&name) {
                    return None;
                }
                let now = o.pose.transform(&name);
                let blend = params.blend;
                let to = match now.rotation.dot(t.rotation) < 0.0 {
                    true => -t.rotation,
                    false => t.rotation,
                };
                let way = (to * now.rotation.inverse()).to_scaled_axis() * blend;
                let turned = kreate_math::DQuat::from_scaled_axis(way) * now.rotation;
                let there = DTransform {
                    translation: now.translation.lerp(t.translation, blend),
                    rotation: turned.normalize(),
                    scale: now.scale.lerp(t.scale, blend),
                };
                // To the last digit, where it is all of it.
                Some((name, if blend == 1.0 { t } else { there }))
            })
            .collect();
        if put.is_empty() {
            return Err(OpError::Failed(match params.only_selected_bones {
                true => "none of the pose's bones is selected".into(),
                false => "the skeleton has none of the pose's bones".into(),
            }));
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
            super::anim::key_bones(
                d,
                object,
                &bones,
                params.key_frame,
                super::anim::BONE_KEYING_SETS[0],
            );
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RenamePoseParams {
    /// Which pose.
    pub name: String,
    pub new_name: String,
}

/// Gives a kept pose another name.
pub struct RenamePose;

impl Operator for RenamePose {
    type Params = RenamePoseParams;
    fn id() -> &'static str {
        "pose.library_rename"
    }
    fn label() -> &'static str {
        "Rename Pose in Library"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some((id, armature)) = posed_object(d).and_then(|o| d.armature_of(o)) else {
            return Ok(OpResult::Cancelled);
        };
        let at = pose_asked(&armature.poses, &params.name)?;
        let new = params.new_name.trim();
        if new.is_empty() || new == armature.poses[at].name {
            return Ok(OpResult::Cancelled);
        }
        if armature.poses.iter().any(|p| p.name == new) {
            return Err(OpError::Failed(format!("{new:?} is another pose already")));
        }
        if let Some(a) = doc.document_mut().armature_mut(id) {
            a.poses[at].name = new.to_string();
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RemovePoseParams {
    /// Which pose.
    pub name: String,
}

/// Takes a kept pose away.
pub struct RemovePose;

impl Operator for RemovePose {
    type Params = RemovePoseParams;
    fn id() -> &'static str {
        "pose.library_remove"
    }
    fn label() -> &'static str {
        "Remove Pose from Library"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        posed(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some((id, armature)) = posed_object(d).and_then(|o| d.armature_of(o)) else {
            return Ok(OpResult::Cancelled);
        };
        let at = pose_asked(&armature.poses, &params.name)?;
        if let Some(a) = doc.document_mut().armature_mut(id) {
            a.poses.remove(at);
        }
        Ok(OpResult::Finished)
    }
}
