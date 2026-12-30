//! Keyframes: putting the scene's values into its curves.
//!
//! Blender's `I` and `Alt+I`. Inserting a key reads what the selected objects
//! are now and writes it into their actions at a frame; deleting one takes
//! the keys at a frame away. Both are edits — they undo, they replay — and
//! both carry the frame as a parameter, because the frame the timeline is on
//! is not something a replay can know: a script that says "key at frame 12"
//! has to mean frame 12 whatever the clock says when it runs.

use kreate_math::DVec3;
use kreate_ops_derive::OpParams;
use kreate_scene::animation::{self, Action, Interpolation};
use kreate_scene::armature::{Pose, RigPart};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<InsertKeyframe>();
    registry.register::<DeleteKeyframe>();
    registry.register::<SelectKeysBox>();
    registry.register::<SelectAllKeys>();
    registry.register::<MoveKeys>();
    registry.register::<ScaleKeys>();
    registry.register::<DuplicateKeys>();
    registry.register::<DeleteKeys>();
    registry.register::<SetKeyInterpolation>();
    registry.register::<SetExtrapolation>();
    registry.register::<SmoothKeys>();
    registry.register::<BakeKeys>();
    registry.register::<NlaPushDown>();
    registry.register::<NlaStripSet>();
    registry.register::<NlaStripRemove>();
    registry.register::<KeyProperty>();
    registry.register::<UnkeyProperty>();
    registry.register::<SelectKeysRegion>();
    registry.register::<SetHandleType>();
    registry.register::<SetKeySlope>();
}

/// Which properties a key is inserted for.
///
/// Blender's keying sets, the four a person reaches for: everything, or one of
/// the three. The order is the `what` parameter's.
pub const KEYING_SETS: [&[&str]; 4] = [
    &["location", "rotation_euler", "scale"],
    &["location"],
    &["rotation_euler"],
    &["scale"],
];

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct InsertKeyframeParams {
    /// Which frame. The application fills in the one the timeline is on.
    pub frame: f64,
    /// What to key.
    #[param(variants("loc_rot_scale", "location", "rotation", "scale"))]
    pub what: u32,
    /// Bones of the active armature to key in place of the objects, in any
    /// mode: their names with commas between them, "Arm*" for all that begin
    /// so, "*" for every one.
    pub bones: String,
}

impl Default for InsertKeyframeParams {
    fn default() -> Self {
        Self {
            frame: 1.0,
            what: 0,
            bones: String::new(),
        }
    }
}

/// Keys the selected objects' transforms at a frame.
///
/// An object with no action gets one, named after it, which is what Blender
/// does and what makes the first `I` on a fresh scene work.
pub struct InsertKeyframe;

impl Operator for InsertKeyframe {
    type Params = InsertKeyframeParams;
    fn id() -> &'static str {
        "anim.keyframe_insert"
    }
    fn label() -> &'static str {
        "Insert Keyframe"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.selection.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !params.frame.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        // In pose mode `I` keys the selected bones, as Blender's does — the
        // same key and the same keying sets, with a bone's rotation its
        // quaternion.
        let named = params.bones.trim();
        if posing(ctx) || !named.is_empty() {
            let properties = BONE_KEYING_SETS
                .get(params.what as usize)
                .copied()
                .unwrap_or(BONE_KEYING_SETS[0]);
            let Some(object) = crate::ops::pose::posed_object(doc.document()) else {
                return Ok(OpResult::Cancelled);
            };
            let bones = match named {
                "" => selected_bones(doc.document(), object),
                named => bones_named(doc.document(), object, named)?,
            };
            if bones.is_empty() {
                crate::report::say("no bone is selected: bones=\"*\" keys every one");
            }
            let keyed = key_bones(doc.document_mut(), object, &bones, params.frame, properties);
            return Ok(if keyed {
                OpResult::Finished
            } else {
                OpResult::Cancelled
            });
        }
        let properties = KEYING_SETS
            .get(params.what as usize)
            .copied()
            .unwrap_or(KEYING_SETS[0]);
        let targets = doc.document().selection.objects.clone();
        let keyed = key_objects(doc.document_mut(), &targets, params.frame, properties);
        Ok(if keyed {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

/// The bone keying sets, in [`KEYING_SETS`]' order.
pub const BONE_KEYING_SETS: [&[&str]; 4] = [
    &["location", "rotation_quaternion", "scale"],
    &["location"],
    &["rotation_quaternion"],
    &["scale"],
];

fn posing(ctx: &Context) -> bool {
    ctx.mode.acts_on() == crate::mode::ActsOn::Bones
}

/// The names of the posed armature's selected bones, in bone order.
pub fn selected_bones(doc: &Document, object: kreate_scene::ObjectId) -> Vec<String> {
    let (Some((_, armature)), Some(o)) = (doc.armature_of(object), doc.object(object)) else {
        return Vec::new();
    };
    armature
        .bones
        .iter()
        .filter(|b| o.pose.is_selected(&b.name))
        .map(|b| b.name.clone())
        .collect()
}

/// The bones of the posed armature that `named` names, each once, in bone
/// order.
pub(super) fn bones_named(
    doc: &Document,
    object: kreate_scene::ObjectId,
    named: &str,
) -> Result<Vec<String>, OpError> {
    let Some((_, armature)) = doc.armature_of(object) else {
        return Ok(Vec::new());
    };
    let mut wanted = vec![false; armature.bones.len()];
    for name in named.split([',', '\n']).map(str::trim) {
        if name.is_empty() {
            continue;
        }
        if name.contains(['*', '?']) {
            let mut any = false;
            for (bone, wanted) in armature.bones.iter().zip(&mut wanted) {
                if crate::script::fits(name, &bone.name) {
                    (*wanted, any) = (true, true);
                }
            }
            if any {
                continue;
            }
        }
        wanted[super::bone_asked(armature, name)?] = true;
    }
    let all = armature.bones.iter().zip(wanted);
    let all = all.filter(|(_, wanted)| *wanted);
    Ok(all.map(|(bone, _)| bone.name.clone()).collect())
}

/// What to say to somebody who asked for bones and has none.
pub(super) fn no_bones() -> OpError {
    OpError::Failed("no bone is selected: name them, bones=\"Arm*\" or \"*\" for all".into())
}

/// The bones that `named` names, or with none named those selected: one at
/// least.
pub(super) fn bones_meant(
    doc: &Document,
    object: kreate_scene::ObjectId,
    named: &str,
) -> Result<Vec<String>, OpError> {
    let bones = match named.trim() {
        "" => selected_bones(doc, object),
        named => bones_named(doc, object, named)?,
    };
    match bones.is_empty() {
        true => Err(no_bones()),
        false => Ok(bones),
    }
}

/// The action `object` plays, made and named after it if it has none.
pub(super) fn object_action(
    d: &mut Document,
    object: kreate_scene::ObjectId,
) -> Option<kreate_scene::ActionId> {
    let o = d.object(object)?;
    if let Some(there) = o.action.filter(|a| d.action(*a).is_some()) {
        return Some(there);
    }
    let made = Action::new(format!("{}Action", o.name));
    let made = d.add_action(made);
    d.object_mut(object)?.action = Some(made);
    Some(made)
}

/// Keys `properties` of each of `bones` of `object`'s pose at `frame`, on the
/// object's action — made, named after it, if it has none.
///
/// A quaternion is keyed on the side of the sphere nearest the curve's value
/// there: `q` and `-q` are one rotation, and the curves draw a straight line
/// between their numbers — so keying the far one turns the bone the long way
/// round between two keys that look a degree apart. A bone that is keyed as
/// angles has those instead, for either name of a turn, and they go on from
/// the curves' the same way.
pub fn key_bones(
    d: &mut Document,
    object: kreate_scene::ObjectId,
    bones: &[String],
    frame: f64,
    properties: &[&str],
) -> bool {
    let Some(o) = d.object(object) else {
        return false;
    };
    if bones.is_empty() {
        return false;
    }
    let pose = o.pose.clone();
    let action = object_action(d, object);
    let Some(action) = action.and_then(|a| d.action_mut(a)) else {
        return false;
    };
    for bone in bones {
        let transform = pose.transform(bone);
        for property in properties {
            let turn = property.starts_with("rotation_");
            let property = match (turn, pose.is_euler(bone)) {
                (true, true) => "rotation_euler",
                (true, false) => "rotation_quaternion",
                _ => *property,
            };
            let Some(mut values) = animation::read_bone(&transform, property) else {
                continue;
            };
            let path = animation::bone_path(bone, property);
            if turn {
                let there: Vec<Option<f64>> = (0..values.len() as u8)
                    .map(|i| {
                        action
                            .curves
                            .iter()
                            .find(|c| c.path.property.as_ref() == path && c.path.index == Some(i))
                            .and_then(|c| c.evaluate(frame))
                    })
                    .collect();
                if property == "rotation_euler" {
                    // The bone's own angles, where they are more than a turn
                    // away from the curves' on purpose, are what was asked.
                    let own = pose.get(bone).map(|b| b.angles());
                    let own = own.unwrap_or_default();
                    let near = match pose.get(bone).and_then(|b| b.euler) {
                        Some(said) if said == own => own,
                        _ => DVec3::new(
                            there[0].unwrap_or(own.x),
                            there[1].unwrap_or(own.y),
                            there[2].unwrap_or(own.z),
                        ),
                    };
                    let angles = animation::nearest_euler(transform.rotation, near);
                    values = angles.to_array().to_vec();
                } else if there.iter().all(Option::is_some) {
                    let dot: f64 = there
                        .iter()
                        .zip(&values)
                        .map(|(a, b)| a.unwrap_or(0.0) * b)
                        .sum();
                    if dot < 0.0 {
                        values.iter_mut().for_each(|v| *v = -*v);
                    }
                }
            }
            for (index, value) in values.into_iter().enumerate() {
                action
                    .curve_mut(&path, index as u8)
                    .insert(frame, value, Interpolation::default());
            }
        }
    }
    true
}

/// Keys how much `bone` takes of what holds it there, or whether it is on, at
/// `frame`: `None` with no such part. A switch is held until the next key; it
/// is on or off and nothing between.
pub fn key_rig(
    d: &mut Document,
    object: kreate_scene::ObjectId,
    bone: &str,
    part: RigPart,
    property: &str,
    frame: f64,
) -> Option<()> {
    let value = d.object(object)?.pose.rig_value(bone, part, property)?;
    let action = object_action(d, object)?;
    let how = match property {
        "enabled" => Interpolation::Constant,
        _ => Interpolation::default(),
    };
    let path = animation::rig_path(bone, part, property);
    let curve = d.action_mut(action)?.curve_mut(&path, 0);
    curve.insert(frame, value, how);
    Some(())
}

/// Keys how far `object`'s shape key `name` is turned up, at `frame`; `None`
/// with no such key.
pub fn key_shape(
    d: &mut Document,
    object: kreate_scene::ObjectId,
    name: &str,
    frame: f64,
) -> Option<()> {
    let keys = &d.object(object)?.shape_keys;
    let value = keys.iter().find(|k| k.name == name)?.value;
    let action = object_action(d, object)?;
    let path = animation::shape_path(name);
    let curve = d.action_mut(action)?.curve_mut(&path, 0);
    curve.insert(frame, f64::from(value), Interpolation::default());
    Some(())
}

/// Takes away the curves of what held `bone` there, off everything `object`
/// plays: its action, and those of its strips.
pub(super) fn forget_rig(
    d: &mut Document,
    object: kreate_scene::ObjectId,
    bone: &str,
    part: RigPart,
) {
    let Some(o) = d.object(object) else { return };
    let mut actions: Vec<_> = o.action.into_iter().collect();
    for strip in &o.nla {
        if !actions.contains(&strip.action) {
            actions.push(strip.action);
        }
    }
    for id in actions {
        let Some(mut action) = d.action(id).cloned() else {
            continue;
        };
        if action.forget_rig(bone, part) {
            if let Some(a) = d.action_mut(id) {
                *a = action;
            }
        }
    }
}

/// Puts `object` where the curves with these paths have it at the frame the
/// timeline is on, and leaves everything else about it as it stands: what was
/// moved and not keyed yet is not lost with an edit of other curves.
pub(super) fn show(d: &mut Document, object: kreate_scene::ObjectId, paths: &[String]) {
    let frame = d.playback.frame;
    let Some(action) = d.object(object).and_then(|o| d.action(o.action?)) else {
        return;
    };
    let of = |c: &&animation::FCurve| paths.iter().any(|p| **p == *c.path.property);
    let part = Action {
        curves: action.curves.iter().filter(of).cloned().collect(),
        ..Action::default()
    };
    if let Some(o) = d.object_mut(object) {
        let mut angles = o.angles();
        animation::apply_to_object(&part, frame, &mut o.transform, &mut angles);
        o.euler = angles;
        animation::apply_to_pose(&part, frame, &mut o.pose);
        animation::apply_to_shapes(&part, frame, &mut o.shape_keys);
    }
}

/// What of a pose a property's curves hold, as it stands: `None` where there
/// is no such bone property or part.
pub(super) fn read_pose(pose: &Pose, bone: &str, property: &str) -> Option<Vec<f64>> {
    match (animation::parse_rig(property), property) {
        (Some((part, what)), _) => Some(vec![pose.rig_value(bone, part, what)?]),
        (None, "rotation_euler") => {
            let angles = pose.get(bone).map(|b| b.angles()).unwrap_or_default();
            Some(angles.to_array().to_vec())
        }
        (None, _) => animation::read_bone(&pose.transform(bone), property),
    }
}

/// Keys `properties` of each of `objects` at `frame`, as they stand.
///
/// The one place a key is written from an object's transform: `I` calls it,
/// and so does every object transform when auto-keying is on — so a key put
/// down by a move and a key put down by `I` are the same key. An object with
/// no action gets one named after it.
pub fn key_objects(
    d: &mut Document,
    objects: &[kreate_scene::ObjectId],
    frame: f64,
    properties: &[&str],
) -> bool {
    let mut keyed = false;
    for id in objects {
        let Some(object) = d.object(*id) else {
            continue;
        };
        let is: Vec<Option<DVec3>> = properties.iter().map(|p| object.channel(p)).collect();
        let action = object_action(d, *id);
        let Some(action) = action.and_then(|a| d.action_mut(a)) else {
            continue;
        };
        for (property, value) in properties.iter().zip(is) {
            let Some(value) = value else {
                continue;
            };
            for index in 0..3u8 {
                action.curve_mut(property, index).insert(
                    frame,
                    value[index as usize],
                    Interpolation::default(),
                );
            }
        }
        keyed = true;
    }
    keyed
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DeleteKeyframeParams {
    pub frame: f64,
}

impl Default for DeleteKeyframeParams {
    fn default() -> Self {
        Self { frame: 1.0 }
    }
}

/// Takes away every key the selected objects have at a frame.
///
/// A curve left with no keys is removed too, so the property it drove stops
/// being animated rather than being held at a value nobody keyed.
pub struct DeleteKeyframe;

impl Operator for DeleteKeyframe {
    type Params = DeleteKeyframeParams;
    fn id() -> &'static str {
        "anim.keyframe_delete"
    }
    fn label() -> &'static str {
        "Delete Keyframe"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .objects
            .iter()
            .any(|id| doc.object(*id).is_some_and(|o| o.action.is_some()))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        // In pose mode, the selected bones' keys and nothing else — Alt+I on
        // a hand must not take the character's placement key with it.
        if posing(ctx) {
            let Some(object) = crate::ops::pose::posed_object(doc.document()) else {
                return Ok(OpResult::Cancelled);
            };
            let bones = selected_bones(doc.document(), object);
            let Some(action) = doc.document().object(object).and_then(|o| o.action) else {
                return Ok(OpResult::Cancelled);
            };
            let ours = |c: &animation::FCurve| {
                animation::parse_bone_path(&c.path.property)
                    .is_some_and(|(b, _)| bones.iter().any(|n| n == b))
            };
            let any = doc.document().action(action).is_some_and(|a| {
                a.curves.iter().filter(|c| ours(c)).any(|c| {
                    c.keys
                        .iter()
                        .any(|k| (k.frame - params.frame).abs() < animation::SAME_FRAME)
                })
            });
            if !any {
                return Ok(OpResult::Cancelled);
            }
            if let Some(a) = doc.document_mut().action_mut(action) {
                for curve in a.curves.iter_mut().filter(|c| ours(c)) {
                    curve.remove(params.frame);
                }
                a.curves.retain(|c| !c.keys.is_empty());
            }
            return Ok(OpResult::Finished);
        }
        let actions: Vec<_> = {
            let d = doc.document();
            // Two selected objects sharing one action delete once.
            let mut seen = std::collections::HashSet::new();
            d.selection
                .objects
                .iter()
                .filter_map(|id| d.object(*id).and_then(|o| o.action))
                .filter(|a| seen.insert(*a))
                .collect()
        };
        // Asked before anything is borrowed mutably, so a frame with nothing
        // on it is a cancel with no step to undo.
        let any = actions.iter().any(|a| {
            doc.document().action(*a).is_some_and(|a| {
                a.curves.iter().any(|c| {
                    c.keys
                        .iter()
                        .any(|k| (k.frame - params.frame).abs() < animation::SAME_FRAME)
                })
            })
        });
        if !any {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        for action in actions {
            if let Some(action) = d.action_mut(action) {
                for curve in &mut action.curves {
                    curve.remove(params.frame);
                }
                action.curves.retain(|c| !c.keys.is_empty());
            }
        }
        Ok(OpResult::Finished)
    }
}

// --- the dope sheet's edits -------------------------------------------------
//
// These act on "the keys the dope sheet shows": the actions of the selected
// objects, which is what Blender's dope sheet shows with Only Show Selected —
// its default. So they need no list of which actions, and a replay acts on the
// same keys whenever the same objects are selected.

/// The actions the dope sheet shows, once each, in the selection's order:
/// each selected object's own, then its materials' and its light's or
/// camera's.
pub fn shown_actions(doc: &Document) -> Vec<kreate_scene::ActionId> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for id in &doc.selection.objects {
        let Some(object) = doc.object(*id) else {
            continue;
        };
        let mut push = |a: Option<kreate_scene::ActionId>| {
            if let Some(a) = a.filter(|a| doc.action(*a).is_some() && seen.insert(*a)) {
                out.push(a);
            }
        };
        push(object.action);
        if let kreate_scene::document::ObjectData::Mesh(mesh) = object.data {
            for slot in 0..doc.mesh_slots(mesh).len() {
                push(doc.material_at(*id, slot).and_then(|m| m.action));
            }
        }
        if let kreate_scene::document::ObjectData::Light(light) = object.data {
            push(doc.light(light).and_then(|l| l.action));
        }
        if let kreate_scene::document::ObjectData::Camera(camera) = object.data {
            push(doc.camera(camera).and_then(|c| c.action));
        }
    }
    out
}

fn any_shown(doc: &Document) -> bool {
    !shown_actions(doc).is_empty()
}

/// The bones whose keys are the ones to show while bones are posed: the
/// selected ones, by the action they are keyed in. An action that is not
/// there shows all of its own, as does one of a skeleton with no bone
/// selected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BonesOnShow(Vec<(kreate_scene::ActionId, Vec<String>)>);

impl BonesOnShow {
    pub fn of(doc: &Document) -> Self {
        let mut out: Vec<(kreate_scene::ActionId, Vec<String>)> = Vec::new();
        for id in &doc.selection.objects {
            let bones = selected_bones(doc, *id);
            let action = doc.object(*id).and_then(|o| o.action);
            let Some(action) = action.filter(|_| !bones.is_empty()) else {
                continue;
            };
            match out.iter_mut().find(|(a, _)| *a == action) {
                Some((_, there)) => there.extend(bones),
                None => out.push((action, bones)),
            }
        }
        Self(out)
    }

    /// Whether the curves of `property` are among them.
    pub fn has(&self, action: kreate_scene::ActionId, property: &str) -> bool {
        let Some((_, bones)) = self.0.iter().find(|(a, _)| *a == action) else {
            return true;
        };
        animation::parse_bone_path(property).is_none_or(|(bone, _)| bones.iter().any(|b| b == bone))
    }
}

/// Edits each of the actions on show, whole or — `only` — the curves of the
/// selected bones in them. An action that `edit` says it left as it was is not
/// touched.
fn edit_shown(
    doc: &mut DocMut<'_>,
    only: bool,
    mut edit: impl FnMut(&mut Action) -> bool,
) -> OpResult {
    let on_show = match only {
        true => BonesOnShow::of(doc.document()),
        false => BonesOnShow::default(),
    };
    let mut changed = false;
    for id in shown_actions(doc.document()) {
        let Some(mut action) = doc.document().action(id).cloned() else {
            continue;
        };
        // The rest put aside, each with the one it came after.
        let mut aside = Vec::new();
        let mut at = 0;
        action.curves.retain(|c| {
            let shown = on_show.has(id, &c.path.property);
            if !shown {
                aside.push((at, c.clone()));
            }
            at += 1;
            shown
        });
        if !edit(&mut action) {
            continue;
        }
        for (at, curve) in aside {
            let at = at.min(action.curves.len());
            action.curves.insert(at, curve);
        }
        if let Some(a) = doc.document_mut().action_mut(id) {
            *a = action;
            changed = true;
        }
    }
    match changed {
        true => OpResult::Finished,
        false => OpResult::Cancelled,
    }
}

/// One dope-sheet row, as text: an action's identity, a slash, and the
/// property the row is for — empty for the row that stands for them all.
pub fn row_target(action_uid: u64, property: Option<&str>) -> String {
    format!("{action_uid}/{}", escape(property.unwrap_or("")))
}

/// A property as a target writes it: a bone's name can hold a space, which
/// separates targets, or a slash, which separates a target's parts.
fn escape(property: &str) -> String {
    property
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('/', "%2F")
}

/// An object's name as the first part of a target, `Door/rotation/z`: with
/// nothing in it that would end it.
pub fn target_name(name: &str) -> String {
    name.replace('%', "%25").replace('/', "%2F")
}

pub(super) fn unescape(property: &str) -> String {
    property
        .replace("%2F", "/")
        .replace("%20", " ")
        .replace("%25", "%")
}

fn parse_targets(text: &str) -> Vec<(u64, Option<String>)> {
    text.split_whitespace()
        .filter_map(|t| {
            let (uid, property) = t.split_once('/')?;
            let uid = uid.parse().ok()?;
            Some((uid, (!property.is_empty()).then(|| unescape(property))))
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SelectKeysBoxParams {
    /// Which rows, as `row_target` writes them, separated by spaces.
    ///
    /// Text rather than a list of numbers because a row is an action *and* a
    /// property, and because a script line should say what it selects: `12/location`.
    pub targets: String,
    pub frame_min: f64,
    pub frame_max: f64,
    /// Add to the selection rather than replacing it.
    pub extend: bool,
}

/// Selects the keys in some rows between two frames: a click is a box one
/// frame wide on one row.
pub struct SelectKeysBox;

impl Operator for SelectKeysBox {
    type Params = SelectKeysBoxParams;
    fn id() -> &'static str {
        "anim.keys_select_box"
    }
    fn label() -> &'static str {
        "Select Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let shown = shown_actions(doc.document());
        let targets = parse_targets(&params.targets);
        let d = doc.document_mut();
        let mut changed = false;
        if !params.extend {
            for id in &shown {
                if let Some(a) = d.action_mut(*id) {
                    changed |= a.select_all_with(|_| false);
                }
            }
        }
        for (uid, property) in targets {
            // Only the actions on show: a target naming another is a stale
            // script line, and selecting keys nobody can see is a surprise.
            let Some(id) = d
                .action_by_uid(kreate_scene::Uid::from_raw(uid))
                .filter(|a| shown.contains(a))
            else {
                continue;
            };
            if let Some(a) = d.action_mut(id) {
                changed |= a.select_range(
                    property.as_deref(),
                    params.frame_min,
                    params.frame_max,
                    true,
                );
            }
        }
        Ok(if changed {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SelectAllKeysParams {
    #[param(variants("select", "deselect", "invert"))]
    pub action: u32,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Selects, deselects or inverts every key the dope sheet shows.
pub struct SelectAllKeys;

impl Operator for SelectAllKeys {
    type Params = SelectAllKeysParams;
    fn id() -> &'static str {
        "anim.keys_select_all"
    }
    fn label() -> &'static str {
        "Select All Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        // None selected is none anywhere, on show or not.
        let only = params.only_selected && params.action != 1;
        Ok(edit_shown(doc, only, |a| match params.action {
            0 => a.select_all_with(|_| true),
            1 => a.select_all_with(|_| false),
            _ => a.select_all_with(|s| !s),
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MoveKeysParams {
    /// How many frames. Whole in practice — the dope sheet rounds — but a
    /// script may say otherwise.
    pub offset: f64,
    /// How much to add to their values: the graph editor's vertical drag.
    pub value: f64,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Moves the selected keys along time.
pub struct MoveKeys;

impl Operator for MoveKeys {
    type Params = MoveKeysParams;
    fn id() -> &'static str {
        "anim.keys_move"
    }
    fn label() -> &'static str {
        "Move Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if (params.offset == 0.0 && params.value == 0.0)
            || !params.offset.is_finite()
            || !params.value.is_finite()
        {
            return Ok(OpResult::Cancelled);
        }
        Ok(edit_shown(doc, params.only_selected, |a| {
            let mut moved = false;
            if params.offset != 0.0 {
                moved |= a.move_selected(params.offset);
            }
            if params.value != 0.0 {
                moved |= a.offset_selected_values(params.value);
            }
            moved
        }))
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ScaleKeysParams {
    /// The frame they are stretched about, which stays where it is. The
    /// application fills in the one the timeline is on.
    pub frame: f64,
    /// How much longer it takes: 2 is half as fast, 0.5 twice as fast.
    #[param(min = 0.01, max = 100.0, soft_min = 0.1, soft_max = 4.0)]
    pub time: f64,
    /// How much further it goes: 0.5 is half the movement, 0 none of it, and
    /// -1 as far the other way.
    #[param(min = -100.0, max = 100.0, soft_min = -2.0, soft_max = 2.0)]
    pub size: f64,
    /// The value that stays what it is as the others go further from it.
    pub about: f64,
    /// Each key on a whole frame again.
    pub whole: bool,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

impl Default for ScaleKeysParams {
    fn default() -> Self {
        Self {
            frame: 1.0,
            time: 1.0,
            size: 1.0,
            about: 0.0,
            whole: true,
            only_selected: false,
        }
    }
}

/// Stretches the selected keys in time, in size or both: Blender's `S` over
/// the dope sheet and the graph editor.
pub struct ScaleKeys;

impl Operator for ScaleKeys {
    type Params = ScaleKeysParams;
    fn id() -> &'static str {
        "anim.keys_scale"
    }
    fn label() -> &'static str {
        "Scale Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let about = (params.frame, params.about);
        if !about.0.is_finite() || !about.1.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        Ok(edit_shown(doc, params.only_selected, |a| {
            a.scale_selected(about, params.time, params.size, params.whole)
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DuplicateKeysParams {
    pub offset: f64,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Duplicates the selected keys (`Shift+D`), leaving the copies selected.
pub struct DuplicateKeys;

impl Operator for DuplicateKeys {
    type Params = DuplicateKeysParams;
    fn id() -> &'static str {
        "anim.keys_duplicate"
    }
    fn label() -> &'static str {
        "Duplicate Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !params.offset.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        Ok(edit_shown(doc, params.only_selected, |a| {
            a.duplicate_selected(params.offset)
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DeleteKeysParams {
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Deletes the selected keys.
pub struct DeleteKeys;

impl Operator for DeleteKeys {
    type Params = DeleteKeysParams;
    fn id() -> &'static str {
        "anim.keys_delete"
    }
    fn label() -> &'static str {
        "Delete Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        Ok(edit_shown(
            doc,
            params.only_selected,
            Action::delete_selected,
        ))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetKeyInterpolationParams {
    /// Held, straight, by its handles, or along an easing: from "sine", the
    /// gentlest, to "expo", with "back" that goes too far and comes back,
    /// "bounce" and "elastic".
    #[param(variants(
        "constant", "linear", "bezier", "sine", "quad", "cubic", "quart", "quint", "expo", "circ",
        "back", "bounce", "elastic"
    ))]
    pub interpolation: u32,
    /// Which end an easing is at: slow out of the key, slow into the next, or
    /// both. "auto" is into the next for back, bounce and elastic, and out of
    /// the key for the others.
    #[param(variants("auto", "in", "out", "in_out"))]
    pub easing: u32,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Sets how the selected keys travel to the next: Blender's `T`.
pub struct SetKeyInterpolation;

impl Operator for SetKeyInterpolation {
    type Params = SetKeyInterpolationParams;
    fn id() -> &'static str {
        "anim.keys_interpolation"
    }
    fn label() -> &'static str {
        "Set Interpolation"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(kind) = Interpolation::ALL
            .get(params.interpolation as usize)
            .copied()
        else {
            return Ok(OpResult::Cancelled);
        };
        let easing = animation::Easing::ALL.get(params.easing as usize);
        let easing = easing.copied().unwrap_or_default();
        Ok(edit_shown(doc, params.only_selected, |a| {
            a.set_selected_interpolation(kind, easing)
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetExtrapolationParams {
    #[param(variants("constant", "linear", "cyclic"))]
    pub extrapolation: u32,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Sets how the curves with a selected key carry on past their ends:
/// Blender's Shift+E.
pub struct SetExtrapolation;

impl Operator for SetExtrapolation {
    type Params = SetExtrapolationParams;
    fn id() -> &'static str {
        "anim.keys_extrapolation"
    }
    fn label() -> &'static str {
        "Set Extrapolation"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(mode) = kreate_scene::animation::Extrapolation::ALL
            .get(params.extrapolation as usize)
            .copied()
        else {
            return Ok(OpResult::Cancelled);
        };
        Ok(edit_shown(doc, params.only_selected, |a| {
            a.set_selected_extrapolation(mode)
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct CurveToolParams {
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Smooths the selected keys: Blender's Smooth Keys (Alt+O).
pub struct SmoothKeys;

impl Operator for SmoothKeys {
    type Params = CurveToolParams;
    fn id() -> &'static str {
        "anim.keys_smooth"
    }
    fn label() -> &'static str {
        "Smooth Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        Ok(edit_shown(
            doc,
            params.only_selected,
            Action::smooth_selected,
        ))
    }
}

/// A key on every frame of the selected stretch of each curve: Blender's
/// Sample Keyframes (Shift+Alt+O).
pub struct BakeKeys;

impl Operator for BakeKeys {
    type Params = CurveToolParams;
    fn id() -> &'static str {
        "anim.keys_bake"
    }
    fn label() -> &'static str {
        "Bake Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        Ok(edit_shown(doc, params.only_selected, Action::bake_selected))
    }
}

// --- the NLA ----------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct NlaPushParams {}

/// Blender's Push Down: the active object's action becomes a strip at the
/// bottom of nothing — on top of its others — where its keys are, and the
/// object has no active action, ready for the next take.
pub struct NlaPushDown;

impl Operator for NlaPushDown {
    type Params = NlaPushParams;
    fn id() -> &'static str {
        "anim.nla_push_down"
    }
    fn label() -> &'static str {
        "Push Down"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .active
            .and_then(|id| doc.object(id))
            .is_some_and(|o| o.action.is_some())
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let Some(id) = d.selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let Some(action_id) = d.object(id).and_then(|o| o.action) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(action) = d.action(action_id) else {
            return Ok(OpResult::Cancelled);
        };
        let frames = action.key_frames();
        let range = match (frames.first(), frames.last()) {
            (Some(a), Some(b)) => (*a, *b),
            _ => (d.playback.start as f64, d.playback.end as f64),
        };
        let name = action.name.clone();
        let Some(o) = d.object_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        let mut strip = kreate_scene::nla::NlaStrip::new(name, action_id, range.0, range);
        if o.nla.is_empty() {
            strip.extend = kreate_scene::nla::NlaExtend::Hold;
        }
        o.nla.push(strip);
        o.action = None;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct NlaStripParams {
    /// Which strip, bottom first.
    #[param(hidden, min = 0, max = 4096, unit = "count")]
    pub index: u32,
    /// The scene frame it starts at.
    pub start: f64,
    /// Scene frames per action frame; above one is slower.
    #[param(min = 0.001, max = 1000.0)]
    pub scale: f64,
    /// How many times it plays.
    #[param(min = 0.001, max = 1000.0)]
    pub repeat: f64,
    #[param(min = 0.0, max = 1.0)]
    pub influence: f64,
    #[param(variants("nothing", "hold_forward", "hold"))]
    pub extend: u32,
    pub mute: bool,
    /// How its values meet what is under it: in its place, or laid on it. A
    /// sway that is to go along with a walk is added.
    #[param(variants("replace", "add", "subtract", "multiply"))]
    pub blend: u32,
    /// Frames to ramp influence in from the strip's start.
    #[param(min = 0.0, max = 10000.0)]
    pub blend_in: f64,
    /// Frames to ramp influence out before the strip's end.
    #[param(min = 0.0, max = 10000.0)]
    pub blend_out: f64,
}

impl Default for NlaStripParams {
    fn default() -> Self {
        Self {
            index: 0,
            start: 1.0,
            scale: 1.0,
            repeat: 1.0,
            influence: 1.0,
            extend: 1,
            mute: false,
            blend: 0,
            blend_in: 0.0,
            blend_out: 0.0,
        }
    }
}

/// What the NLA panel shows for one strip, as the operator's parameters.
pub fn nla_strip_params(index: usize, s: &kreate_scene::nla::NlaStrip) -> NlaStripParams {
    NlaStripParams {
        index: index as u32,
        start: s.start,
        scale: s.scale,
        repeat: s.repeat,
        influence: s.influence,
        extend: s.extend.index(),
        mute: s.mute,
        blend: s.blend.index(),
        blend_in: s.blend_in,
        blend_out: s.blend_out,
    }
}

/// Changes one of the active object's strips.
pub struct NlaStripSet;

impl Operator for NlaStripSet {
    type Params = NlaStripParams;
    fn id() -> &'static str {
        "anim.nla_strip_set"
    }
    fn label() -> &'static str {
        "Set NLA Strip"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .active
            .and_then(|id| doc.object(id))
            .is_some_and(|o| !o.nla.is_empty())
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let index = given.get("index").and_then(|v| v.as_int()).unwrap_or(0) as usize;
        let o = doc.object(doc.selection.active?)?;
        o.nla.get(index).map(|s| nla_strip_params(index, s))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let Some(o) = d.selection.active.and_then(|id| d.object_mut(id)) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(s) = o.nla.get_mut(params.index as usize) else {
            return Ok(OpResult::Cancelled);
        };
        let wanted = kreate_scene::nla::NlaStrip {
            start: params.start,
            scale: params.scale.max(0.001),
            repeat: params.repeat.max(0.001),
            influence: params.influence.clamp(0.0, 1.0),
            extend: kreate_scene::nla::NlaExtend::ALL
                .get(params.extend as usize)
                .copied()
                .unwrap_or_default(),
            mute: params.mute,
            blend: kreate_scene::nla::NlaBlend::ALL
                .get(params.blend as usize)
                .copied()
                .unwrap_or_default(),
            blend_in: params.blend_in.max(0.0),
            blend_out: params.blend_out.max(0.0),
            ..s.clone()
        };
        if *s == wanted {
            return Ok(OpResult::Cancelled);
        }
        *s = wanted;
        Ok(OpResult::Finished)
    }
}

/// Takes one strip off the active object. The action stays in the file.
pub struct NlaStripRemove;

impl Operator for NlaStripRemove {
    type Params = NlaStripParams;
    fn id() -> &'static str {
        "anim.nla_strip_remove"
    }
    fn label() -> &'static str {
        "Remove NLA Strip"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        NlaStripSet::poll(_ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let Some(o) = d.selection.active.and_then(|id| d.object_mut(id)) else {
            return Ok(OpResult::Cancelled);
        };
        if (params.index as usize) >= o.nla.len() {
            return Ok(OpResult::Cancelled);
        }
        o.nla.remove(params.index as usize);
        Ok(OpResult::Finished)
    }
}

// --- keying one property of a material or a light ---------------------------

/// Which datablock a property key is for, in `KeyProperty::datablock`'s order.
fn datablock_of(which: u32) -> kreate_scene::DatablockKind {
    match which {
        0 => kreate_scene::DatablockKind::Material,
        2 => kreate_scene::DatablockKind::Object,
        3 => kreate_scene::DatablockKind::Camera,
        _ => kreate_scene::DatablockKind::Light,
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct KeyPropertyParams {
    pub frame: f64,
    /// A material of the active object, its light, its camera, or itself.
    #[param(variants("material", "light", "object", "camera"))]
    pub datablock: u32,
    /// Which of the active object's material slots, for a material.
    #[param(min = 0.0)]
    pub slot: u32,
    /// The property, by the name `animation::animatable` lists.
    pub property: String,
}

impl Default for KeyPropertyParams {
    fn default() -> Self {
        Self {
            frame: 1.0,
            datablock: 0,
            slot: 0,
            property: String::new(),
        }
    }
}

/// Keys one property of the active object's material, light or camera, as it
/// stands — the diamond beside a value in the properties editor, Blender's `I`
/// over a field.
pub struct KeyProperty;

/// Reads the value and makes sure an action is there to take it: the
/// datablock's own, made and linked if it has none. `None` when there is no
/// such datablock or no such property.
fn property_action(
    d: &mut Document,
    params_datablock: u32,
    slot: u32,
    property: &str,
) -> Option<(kreate_scene::ActionId, Vec<f64>)> {
    let kind = datablock_of(params_datablock);
    let object = d.selection.active?;
    match kind {
        // The active object's own transform: a diamond in the Object tab.
        kreate_scene::DatablockKind::Object => {
            let value = d.object(object)?.channel(property)?.to_array().to_vec();
            Some((object_action(d, object)?, value))
        }
        kreate_scene::DatablockKind::Material => {
            let id = d.material_id_at(object, slot as usize)?;
            let m = d.material(id)?;
            let value = animation::read_material(m, property)?;
            let action = match m.action.filter(|a| d.action(*a).is_some()) {
                Some(a) => a,
                None => {
                    let a = d.add_action(Action::for_kind(format!("{}Action", m.name), kind));
                    d.material_mut(id)?.action = Some(a);
                    a
                }
            };
            Some((action, value))
        }
        kreate_scene::DatablockKind::Camera => {
            let kreate_scene::document::ObjectData::Camera(id) = d.object(object)?.data else {
                return None;
            };
            let value = animation::read_camera(d.camera(id)?, property)?;
            Some((camera_action(d, id)?, value))
        }
        _ => {
            let kreate_scene::document::ObjectData::Light(id) = d.object(object)?.data else {
                return None;
            };
            let l = d.light(id)?;
            let value = animation::read_light(l, property)?;
            let action = match l.action.filter(|a| d.action(*a).is_some()) {
                Some(a) => a,
                None => {
                    let a = d.add_action(Action::for_kind(format!("{}Action", l.name), kind));
                    d.light_mut(id)?.action = Some(a);
                    a
                }
            };
            Some((action, value))
        }
    }
}

/// The action a camera plays, made and named after it if it has none.
pub(super) fn camera_action(
    d: &mut Document,
    id: kreate_scene::document::CameraId,
) -> Option<kreate_scene::ActionId> {
    let c = d.camera(id)?;
    if let Some(there) = c.action.filter(|a| d.action(*a).is_some()) {
        return Some(there);
    }
    let made = Action::for_kind(
        format!("{}Action", c.name),
        kreate_scene::DatablockKind::Camera,
    );
    let made = d.add_action(made);
    d.camera_mut(id)?.action = Some(made);
    Some(made)
}

impl Operator for KeyProperty {
    type Params = KeyPropertyParams;
    fn id() -> &'static str {
        "anim.keyframe_insert_property"
    }
    fn label() -> &'static str {
        "Insert Keyframe on Property"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection.active.is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let kind = datablock_of(params.datablock);
        if !params.frame.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        // A bone's property of the active object's pose — the Bone tab's
        // diamond — goes through the one place bone keys are written, which
        // keeps a quaternion on the curve's side of the sphere.
        if kind == kreate_scene::DatablockKind::Object {
            if let Some((bone, property)) = animation::parse_bone_path(&params.property) {
                let d = doc.document();
                let Some(object) = d.selection.active.filter(|o| {
                    d.armature_of(*o)
                        .is_some_and(|(_, a)| a.bone_index(bone).is_some())
                }) else {
                    return Ok(OpResult::Cancelled);
                };
                if let Some((part, what)) = animation::parse_rig(property) {
                    let (bone, what) = (bone.to_string(), what.to_string());
                    let d = doc.document_mut();
                    let keyed = key_rig(d, object, &bone, part, &what, params.frame);
                    return Ok(match keyed {
                        Some(()) => OpResult::Finished,
                        None => OpResult::Cancelled,
                    });
                }
                if !animation::BONE_ANIMATABLE
                    .iter()
                    .any(|b| b.name == property)
                {
                    return Ok(OpResult::Cancelled);
                }
                let (bone, property) = (bone.to_string(), property.to_string());
                let keyed = key_bones(
                    doc.document_mut(),
                    object,
                    &[bone],
                    params.frame,
                    &[property.as_str()],
                );
                return Ok(if keyed {
                    OpResult::Finished
                } else {
                    OpResult::Cancelled
                });
            }
        }
        // A shape key's value: on the object's action, under Blender's path.
        if kind == kreate_scene::DatablockKind::Object {
            if let Some(name) = animation::parse_shape_path(&params.property) {
                let d = doc.document_mut();
                let active = d.selection.active;
                let keyed = active.and_then(|id| key_shape(d, id, name, params.frame));
                return Ok(match keyed {
                    Some(()) => OpResult::Finished,
                    None => OpResult::Cancelled,
                });
            }
        }
        // Checked against what the kind declares before anything is made: a
        // misspelt property must not leave an empty action behind.
        if !animation::animatable(kind)
            .iter()
            .any(|d| d.name == params.property)
        {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        let Some((action, value)) =
            property_action(d, params.datablock, params.slot, &params.property)
        else {
            return Ok(OpResult::Cancelled);
        };
        let Some(action) = d.action_mut(action) else {
            return Ok(OpResult::Cancelled);
        };
        for (index, v) in value.iter().enumerate() {
            action.curve_mut(&params.property, index as u8).insert(
                params.frame,
                *v,
                Interpolation::default(),
            );
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct UnkeyPropertyParams {
    pub frame: f64,
    #[param(variants("material", "light", "object", "camera"))]
    pub datablock: u32,
    #[param(min = 0.0)]
    pub slot: u32,
    pub property: String,
}

impl Default for UnkeyPropertyParams {
    fn default() -> Self {
        Self {
            frame: 1.0,
            datablock: 0,
            slot: 0,
            property: String::new(),
        }
    }
}

/// Takes away one property's key at a frame: the diamond, clicked on a
/// property that is keyed here.
pub struct UnkeyProperty;

impl Operator for UnkeyProperty {
    type Params = UnkeyPropertyParams;
    fn id() -> &'static str {
        "anim.keyframe_delete_property"
    }
    fn label() -> &'static str {
        "Delete Keyframe on Property"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection.active.is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some(object) = d.selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let action = match datablock_of(params.datablock) {
            kreate_scene::DatablockKind::Material => d
                .material_at(object, params.slot as usize)
                .and_then(|m| m.action),
            kreate_scene::DatablockKind::Object => d.object(object).and_then(|o| o.action),
            _ => match d.object(object).map(|o| &o.data) {
                Some(kreate_scene::document::ObjectData::Light(l)) => {
                    d.light(*l).and_then(|l| l.action)
                }
                Some(kreate_scene::document::ObjectData::Camera(c)) => {
                    d.camera(*c).and_then(|c| c.action)
                }
                _ => None,
            },
        };
        let Some(action) = action else {
            return Ok(OpResult::Cancelled);
        };
        let has = d.action(action).is_some_and(|a| {
            a.curves.iter().any(|c| {
                c.path.property.as_ref() == params.property
                    && c.keys
                        .iter()
                        .any(|k| (k.frame - params.frame).abs() < animation::SAME_FRAME)
            })
        });
        if !has {
            return Ok(OpResult::Cancelled);
        }
        if let Some(a) = doc.document_mut().action_mut(action) {
            for curve in a
                .curves
                .iter_mut()
                .filter(|c| c.path.property.as_ref() == params.property)
            {
                curve.remove(params.frame);
            }
            a.curves.retain(|c| !c.keys.is_empty());
        }
        Ok(OpResult::Finished)
    }
}

// --- the graph editor's edits -------------------------------------------------

/// One curve, as text: an action's identity, the property and the component —
/// `12/location/0`.
pub fn curve_target(action_uid: u64, property: &str, index: u8) -> String {
    format!("{action_uid}/{}/{index}", escape(property))
}

pub(crate) fn parse_curve(text: &str) -> Option<(u64, String, u8)> {
    let (uid, property, index) = parse_target(text)?;
    Some((uid.parse().ok()?, property, index))
}

/// The same, with whose it is as it is written.
pub(crate) fn parse_target(text: &str) -> Option<(String, String, u8)> {
    let mut parts = text.split('/');
    let whose = unescape(parts.next()?);
    let property = unescape(parts.next()?);
    let index = match parts.next() {
        Some(component) => axis(component)?,
        // A shape key has one value and no axes.
        None if property.starts_with("shape:") => 0,
        None => return None,
    };
    Some((whose, property, index))
}

/// Which component a letter or a number names.
pub(super) fn axis(text: &str) -> Option<u8> {
    match text.to_lowercase().as_str() {
        "x" => Some(0),
        "y" => Some(1),
        "z" => Some(2),
        index => index.parse().ok().filter(|i| *i < 4),
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SelectKeysRegionParams {
    /// Which curves, as `curve_target` writes them, separated by spaces.
    pub targets: String,
    pub frame_min: f64,
    pub frame_max: f64,
    pub value_min: f64,
    pub value_max: f64,
    pub extend: bool,
}

/// Selects the keys inside a box on the graph: a frame range and a value
/// range, on some curves. A click is a small box around one key.
pub struct SelectKeysRegion;

impl Operator for SelectKeysRegion {
    type Params = SelectKeysRegionParams;
    fn id() -> &'static str {
        "anim.keys_select_region"
    }
    fn label() -> &'static str {
        "Select Keys in Region"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let shown = shown_actions(doc.document());
        let d = doc.document_mut();
        let mut changed = false;
        if !params.extend {
            for id in &shown {
                if let Some(a) = d.action_mut(*id) {
                    changed |= a.select_all_with(|_| false);
                }
            }
        }
        for (uid, property, index) in params.targets.split_whitespace().filter_map(parse_curve) {
            let Some(id) = d
                .action_by_uid(kreate_scene::Uid::from_raw(uid))
                .filter(|a| shown.contains(a))
            else {
                continue;
            };
            if let Some(a) = d.action_mut(id) {
                changed |= a.select_region(
                    &property,
                    index,
                    (params.frame_min, params.frame_max),
                    (params.value_min, params.value_max),
                );
            }
        }
        Ok(if changed {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetHandleTypeParams {
    /// Auto-clamped, or flat — Blender's `V` menu, the two a person reaches for.
    #[param(variants("auto", "flat"))]
    pub kind: u32,
    /// Leave the keys of bones that are not selected alone, as the dope sheet
    /// does while it shows those of the selected ones.
    #[param(hidden)]
    pub only_selected: bool,
}

/// Sets how the selected keys' handles are made.
pub struct SetHandleType;

impl Operator for SetHandleType {
    type Params = SetHandleTypeParams;
    fn id() -> &'static str {
        "anim.keys_handle_type"
    }
    fn label() -> &'static str {
        "Set Handle Type"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let slope = if params.kind == 1 { Some(0.0) } else { None };
        Ok(edit_shown(doc, params.only_selected, |a| {
            a.set_selected_slope(slope)
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetKeySlopeParams {
    /// The curve, as `curve_target` writes it.
    pub target: String,
    /// Which key on it.
    pub frame: f64,
    /// Value per frame.
    pub slope: f64,
    /// Which handle side to set: both (aligned), out (right), or in (left / broken).
    #[param(variants("both", "out", "in"))]
    pub side: u32,
    /// How far the handle goes, as a share of the way to the key beside it: a
    /// longer one holds on to its slope for longer. 0 leaves that as it is;
    /// by itself it is a third.
    #[param(min = 0.0, max = 1.0)]
    pub reach: f64,
}

/// Sets one key's slope: what dragging its handle in the graph editor means.
pub struct SetKeySlope;

impl Operator for SetKeySlope {
    type Params = SetKeySlopeParams;
    fn id() -> &'static str {
        "anim.key_set_slope"
    }
    fn label() -> &'static str {
        "Set Key Slope"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_shown(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((uid, property, index)) = parse_curve(&params.target) else {
            return Ok(OpResult::Cancelled);
        };
        if !params.slope.is_finite() || !params.reach.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let shown = shown_actions(doc.document());
        let Some(id) = doc
            .document()
            .action_by_uid(kreate_scene::Uid::from_raw(uid))
            .filter(|a| shown.contains(a))
        else {
            return Ok(OpResult::Cancelled);
        };
        let Some(a) = doc.document_mut().action_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(key) = a
            .curves
            .iter_mut()
            .filter(|c| c.path.property.as_ref() == property && c.path.index == Some(index))
            .flat_map(|c| c.keys.iter_mut())
            .find(|k| (k.frame - params.frame).abs() < animation::SAME_FRAME)
        else {
            return Ok(OpResult::Cancelled);
        };
        let before = *key;
        let reach = (params.reach > 0.0).then(|| params.reach.min(1.0));
        match params.side {
            1 => {
                if key.slope_in.is_none() && key.slope != Some(params.slope) {
                    key.slope_in = key.slope;
                }
                key.slope = Some(params.slope);
                key.reach = reach.or(key.reach);
            }
            2 => {
                key.slope_in = Some(params.slope);
                key.reach_in = reach.or(key.reach_in);
            }
            _ => {
                key.slope = Some(params.slope);
                key.slope_in = None;
                key.reach = reach.or(key.reach);
                key.reach_in = reach.or(key.reach_in);
            }
        }
        Ok(match *key == before {
            true => OpResult::Cancelled,
            false => OpResult::Finished,
        })
    }
}
