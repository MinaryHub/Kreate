//! What a rig looks like to the one who poses it: the shapes of its controls,
//! and the groups its bones are put in to be told apart, picked together and
//! put out of the way.

use kreate_scene::armature::{BoneGroup, BoneShape};
use kreate_scene::{ArmatureId, DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<SetShape>();
    registry.register::<AddGroup>();
    registry.register::<SetGroup>();
    registry.register::<RemoveGroup>();
    registry.register::<AssignGroup>();
    registry.register::<SelectGroup>();
}

fn active(doc: &Document) -> Option<(ObjectId, ArmatureId)> {
    let object = doc.selection.active?;
    doc.armature_of(object).map(|(id, _)| (object, id))
}

/// The bones an operator is about: those named, or those selected in the mode
/// it is run in.
fn bones_meant(doc: &Document, ctx: &Context, named: &str) -> Result<Vec<usize>, OpError> {
    let Some((object, id)) = active(doc) else {
        return Ok(Vec::new());
    };
    let Some(armature) = doc.armature(id) else {
        return Ok(Vec::new());
    };
    let editing = ctx.mode.acts_on() == crate::mode::ActsOn::BoneJoints;
    if named.trim().is_empty() && editing {
        let all = 0..armature.bones.len();
        let bones: Vec<usize> = all.filter(|i| armature.bone_selected(*i)).collect();
        return match bones.is_empty() {
            true => Err(super::anim::no_bones()),
            false => Ok(bones),
        };
    }
    let names = super::anim::bones_meant(doc, object, named)?;
    let index = |name: &String| armature.bone_index(name);
    Ok(names.iter().filter_map(index).collect())
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetShapeParams {
    /// Which bones, by name, with a comma between them and `*` for any
    /// letters. Empty: those selected.
    pub bones: String,
    /// What stands for the bone where it is posed: "bone" draws it as it is,
    /// a circle suits what is turned, a cube a hand's or a foot's target,
    /// arrows the root.
    #[param(variants("bone", "circle", "square", "cube", "sphere", "cross", "arrows"))]
    pub shape: u32,
    /// How large, in the bone's own lengths.
    #[param(min = 0.01, max = 100.0, soft_max = 5.0)]
    pub size: f64,
}

impl Default for SetShapeParams {
    fn default() -> Self {
        Self {
            bones: String::new(),
            shape: 0,
            size: 1.0,
        }
    }
}

/// Gives bones a shape to be picked and told apart by.
pub struct SetShape;

impl Operator for SetShape {
    type Params = SetShapeParams;
    fn id() -> &'static str {
        "armature.bone_shape"
    }
    fn label() -> &'static str {
        "Bone Shape"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let bones = given.get("bones").and_then(|v| v.as_text());
        let bones = bones.unwrap_or_default().to_string();
        let first = *bones_meant(doc, ctx, &bones).ok()?.first()?;
        let bone = &doc.armature(active(doc)?.1)?.bones[first];
        Some(SetShapeParams {
            bones,
            shape: bone.shape.index(),
            size: bone.shape_size,
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some((_, id)) = active(d) else {
            return Ok(OpResult::Cancelled);
        };
        let bones = bones_meant(d, ctx, &params.bones)?;
        let shape = BoneShape::ALL.get(params.shape as usize);
        let shape = shape.copied().unwrap_or_default();
        let size = match params.size.is_finite() {
            true => params.size.clamp(0.01, 100.0),
            false => 1.0,
        };
        let Some(mut a) = d.armature(id).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        let mut changed = false;
        for i in bones {
            let bone = &mut a.bones[i];
            changed |= (bone.shape, bone.shape_size) != (shape, size);
            (bone.shape, bone.shape_size) = (shape, size);
        }
        put(doc, id, a, changed)
    }
}

/// `changed`, as the armature.
fn put(
    doc: &mut DocMut<'_>,
    id: ArmatureId,
    a: kreate_scene::armature::Armature,
    changed: bool,
) -> Result<OpResult, OpError> {
    if !changed {
        return Ok(OpResult::Cancelled);
    }
    if let Some(there) = doc.document_mut().armature_mut(id) {
        *there = a;
    }
    Ok(OpResult::Finished)
}

fn group_asked(groups: &[BoneGroup], name: &str) -> Result<usize, OpError> {
    let name = name.trim();
    let is = |g: &BoneGroup| g.name == name;
    let like = |g: &BoneGroup| g.name.eq_ignore_ascii_case(name);
    let at = groups.iter().position(is);
    at.or_else(|| groups.iter().position(like)).ok_or_else(|| {
        let names = || groups.iter().map(|g| g.name.as_str());
        let near = crate::script::did_you_mean(name, names());
        OpError::Failed(match groups.is_empty() {
            true => "it has no bone groups yet: armature.group_add makes one".into(),
            false => format!(
                "no bone group called {name:?}{near}; there are {}",
                names().collect::<Vec<_>>().join(", ")
            ),
        })
    })
}

/// The colours groups are given in turn, so that two are never alike by
/// themselves.
const COLORS: [[f64; 3]; 8] = [
    [0.95, 0.35, 0.30],
    [0.30, 0.60, 0.95],
    [0.95, 0.80, 0.25],
    [0.40, 0.80, 0.40],
    [0.75, 0.45, 0.90],
    [0.95, 0.55, 0.20],
    [0.30, 0.80, 0.80],
    [0.95, 0.50, 0.70],
];

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddGroupParams {
    /// What it is called. Empty for a name of its own.
    pub name: String,
    /// Which bones go in it, by name, with a comma between them and `*` for
    /// any letters: "*.L". Empty: those selected.
    pub bones: String,
    /// Its bones' colour. Black for the next one that is free.
    #[param(color)]
    pub color: [f64; 3],
}

/// Makes a group of bones, with a colour of its own.
pub struct AddGroup;

impl Operator for AddGroup {
    type Params = AddGroupParams;
    fn id() -> &'static str {
        "armature.group_add"
    }
    fn label() -> &'static str {
        "Add Bone Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some((_, id)) = active(d) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(mut a) = d.armature(id).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        // An empty group is one to put bones in later.
        let bones = match (params.bones.trim(), bones_meant(d, ctx, &params.bones)) {
            ("", Err(_)) => Vec::new(),
            (_, bones) => bones?,
        };
        let taken = |name: &str| a.groups.iter().any(|g| g.name == name);
        let name = match params.name.trim() {
            "" => (1..)
                // i18n-exempt: a datablock's name
                .map(|i| format!("Group {i}"))
                .find(|name| !taken(name))
                .unwrap_or_default(),
            name if taken(name) => {
                let why = format!("{name:?} is a group already: armature.group_assign adds to it");
                return Err(OpError::Failed(why));
            }
            name => name.to_string(),
        };
        let color = match params.color {
            [0.0, 0.0, 0.0] => {
                let used = |c: &[f64; 3]| a.groups.iter().any(|g| g.color == c.map(|v| v as f32));
                let free = COLORS.iter().find(|c| !used(c));
                *free.unwrap_or(&COLORS[a.groups.len() % COLORS.len()])
            }
            color => color,
        };
        a.groups.push(BoneGroup {
            name: name.clone(),
            color: color.map(|v| v.clamp(0.0, 1.0) as f32),
            visible: true,
        });
        for i in bones {
            a.bones[i].group = name.clone();
        }
        put(doc, id, a, true)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetGroupParams {
    /// Which group, by the name it has now.
    pub name: String,
    /// Another name; empty to keep it.
    pub new_name: String,
    #[param(color)]
    pub color: [f64; 3],
    /// Off, its bones are neither drawn nor picked.
    pub visible: bool,
}

impl Default for SetGroupParams {
    fn default() -> Self {
        Self {
            name: String::new(),
            new_name: String::new(),
            color: [1.0; 3],
            visible: true,
        }
    }
}

/// Changes a group of bones: its name, its colour, whether it is seen.
pub struct SetGroup;

impl Operator for SetGroup {
    type Params = SetGroupParams;
    fn id() -> &'static str {
        "armature.group_set"
    }
    fn label() -> &'static str {
        "Set Bone Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let groups = &doc.armature(active(doc)?.1)?.groups;
        let g = &groups[group_asked(groups, given.get("name")?.as_text()?).ok()?];
        Some(SetGroupParams {
            name: g.name.clone(),
            new_name: String::new(),
            color: g.color.map(f64::from),
            visible: g.visible,
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((object, id)) = active(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(mut a) = doc.document().armature(id).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        let at = group_asked(&a.groups, &params.name)?;
        let was = a.groups[at].clone();
        let new = params.new_name.trim();
        if !new.is_empty() && new != was.name {
            if a.groups.iter().any(|g| g.name == new) {
                return Err(OpError::Failed(format!("{new:?} is another group already")));
            }
            for bone in a.bones.iter_mut().filter(|b| b.group == was.name) {
                bone.group = new.to_string();
            }
            a.groups[at].name = new.to_string();
        }
        let color = params.color.map(|v| v.clamp(0.0, 1.0) as f32);
        a.groups[at].color = color;
        a.groups[at].visible = params.visible;
        if a.groups[at] == was {
            return Ok(OpResult::Cancelled);
        }
        // What is not seen is not moved along unseen either.
        let hidden: Vec<String> = (0..a.bones.len())
            .filter(|i| !a.is_shown(*i))
            .map(|i| a.bones[i].name.clone())
            .collect();
        if let Some(o) = doc.document_mut().object_mut(object) {
            for name in hidden {
                if o.pose.is_selected(&name) {
                    o.pose.entry(&name).selected = false;
                }
                if o.pose.active.as_ref() == Some(&name) {
                    o.pose.active = None;
                }
            }
        }
        put(doc, id, a, true)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct GroupParams {
    /// Which group.
    pub name: String,
}

/// Takes a group away. Its bones stay, in none.
pub struct RemoveGroup;

impl Operator for RemoveGroup {
    type Params = GroupParams;
    fn id() -> &'static str {
        "armature.group_remove"
    }
    fn label() -> &'static str {
        "Remove Bone Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((_, id)) = active(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(mut a) = doc.document().armature(id).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        let gone = a.groups.remove(group_asked(&a.groups, &params.name)?);
        for bone in a.bones.iter_mut().filter(|b| b.group == gone.name) {
            bone.group.clear();
        }
        put(doc, id, a, true)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AssignGroupParams {
    /// Which group; empty takes them out of the one they are in.
    pub name: String,
    /// Which bones, by name, with a comma between them and `*` for any
    /// letters. Empty: those selected.
    pub bones: String,
}

/// Puts bones in a group, out of the one they were in.
pub struct AssignGroup;

impl Operator for AssignGroup {
    type Params = AssignGroupParams;
    fn id() -> &'static str {
        "armature.group_assign"
    }
    fn label() -> &'static str {
        "Assign to Bone Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some((_, id)) = active(d) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(mut a) = d.armature(id).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        let name = match params.name.trim() {
            "" => String::new(),
            name => a.groups[group_asked(&a.groups, name)?].name.clone(),
        };
        let mut changed = false;
        for i in bones_meant(d, ctx, &params.bones)? {
            changed |= a.bones[i].group != name;
            a.bones[i].group = name.clone();
        }
        put(doc, id, a, changed)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SelectGroupParams {
    /// Which group.
    pub name: String,
    /// Add to the selection rather than replacing it.
    pub extend: bool,
}

/// Selects the bones of a group, to be posed.
pub struct SelectGroup;

impl Operator for SelectGroup {
    type Params = SelectGroupParams;
    fn id() -> &'static str {
        "pose.select_group"
    }
    fn label() -> &'static str {
        "Select Bone Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let Some((object, id)) = active(d) else {
            return Ok(OpResult::Cancelled);
        };
        let (Some(a), Some(o)) = (d.armature(id), d.object(object)) else {
            return Ok(OpResult::Cancelled);
        };
        let name = &a.groups[group_asked(&a.groups, &params.name)?].name;
        let mut pose = o.pose.clone();
        let mut first = None;
        for bone in &a.bones {
            let of = bone.group == *name;
            if of {
                first.get_or_insert_with(|| bone.name.clone());
            }
            let wanted = of || (params.extend && pose.is_selected(&bone.name));
            if wanted != pose.is_selected(&bone.name) {
                pose.entry(&bone.name).selected = wanted;
            }
        }
        if !params.extend || pose.active.is_none() {
            pose.active = first;
        }
        if pose == o.pose {
            return Ok(OpResult::Cancelled);
        }
        if let Some(o) = doc.document_mut().object_mut(object) {
            o.pose = pose;
        }
        Ok(OpResult::Finished)
    }
}
