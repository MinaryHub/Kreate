//! Adding, editing and removing drivers.
//!
//! Every change to a driver is one of these, so a driver undoes and replays as
//! a key does. A driver is named by its object's identity and the component it
//! drives — `12/location/2` — the text [`driver_target`] writes, because an
//! arena id means nothing to a replay and a name changes when somebody renames.

use kreate_ops_derive::OpParams;
use kreate_scene::driver::{Driver, DriverVariable};
use kreate_scene::{DocMut, Document, Uid};

use crate::operator::{Context, OpError, OpResult, Operator};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddDriver>();
    registry.register::<RemoveDriver>();
    registry.register::<SetDriverExpression>();
    registry.register::<AddDriverVariable>();
    registry.register::<SetDriverVariable>();
    registry.register::<RemoveDriverVariable>();
}

/// The properties a driver can drive, and a variable read.
pub const DRIVABLE: [&str; 3] = ["location", "rotation_euler", "scale"];

/// One driven component, as text.
pub fn driver_target(object_uid: u64, property: &str, index: u8) -> String {
    super::anim::curve_target(object_uid, property, index)
}

/// Where a target's driver is: the object, and the driver's place on it —
/// `None` for a component nothing drives yet. A script may name the object in
/// it instead: `Door/rotation/z`.
fn find(
    doc: &Document,
    target: &str,
) -> Option<(kreate_scene::ObjectId, String, u8, Option<usize>)> {
    let (object, property, index) = super::anim::parse_target(target)?;
    let property = match property.as_str() {
        "rotation" => "rotation_euler".to_string(),
        _ => property,
    };
    let is_shape = property
        .strip_prefix("shape:")
        .is_some_and(|n| !n.is_empty());
    if is_shape {
        if index != 0 {
            return None;
        }
    } else if !DRIVABLE.contains(&property.as_str()) || index > 2 {
        return None;
    }
    let object = super::object_asked(doc, &object).ok()?;
    let at = doc
        .object(object)?
        .drivers
        .iter()
        .position(|d| d.property.as_ref() == property && d.index == index);
    Some((object, property, index, at))
}

/// What a variable reads, as a line says it: `Dial/rotation/y` like a driver's
/// own target, `Face/shape:Smile`, or a bone of a rig, `Rig/Arm/rotation/x`.
fn read_from(doc: &Document, from: &str) -> Result<(Uid, String, u8), OpError> {
    let how = || {
        OpError::Failed(format!(
            "a variable reads an object, \"Dial/rotation/z\" (location, rotation or scale), a \
             shape key, \"Face/shape:Smile\", or a bone, \"Rig/Arm/rotation/x\": not {from:?}"
        ))
    };
    let parts: Vec<String> = from
        .split('/')
        .map(|part| super::anim::unescape(part.trim()))
        .collect();
    let (name, rest) = parts.split_first().ok_or_else(how)?;
    let object = super::object_asked(doc, name)?;
    let uid = doc.object_uid(object).unwrap_or(Uid::NONE);
    let transform = |property: &str| {
        let property = match property {
            "rotation" => "rotation_euler",
            property => property,
        };
        DRIVABLE.into_iter().find(|p| *p == property)
    };
    let of_bone = |bone: &str, property: &str| -> Result<String, OpError> {
        let (_, armature) = doc.armature_of(object).ok_or_else(how)?;
        let bone = &armature.bones[super::bone_asked(armature, bone)?].name;
        let property = transform(property).ok_or_else(how)?;
        Ok(format!("bone:{bone}.{property}"))
    };
    if let [shape, ..] = rest {
        let keys = doc.object(object).map(|o| o.shape_keys.as_slice());
        let shape = shape.strip_prefix("shape:").unwrap_or(shape);
        if let Some(key) = keys.unwrap_or(&[]).iter().find(|k| k.name == shape) {
            return Ok((uid, format!("shape:{}", key.name), 0));
        }
    }
    let (property, axis) = match rest {
        [bone, property, axis] => (of_bone(bone, property)?, axis),
        [property, axis] => {
            let bone = property.strip_prefix("bone:");
            match bone.and_then(|b| b.rsplit_once('.')) {
                Some((bone, property)) => (of_bone(bone, property)?, axis),
                None => (transform(property).ok_or_else(how)?.to_string(), axis),
            }
        }
        _ => return Err(how()),
    };
    let axis = super::anim::axis(axis).ok_or_else(how)?;
    Ok((uid, property, axis))
}

/// A driver's variables as one text: `turn = Dial/rotation/y, up = Lift/location/z`.
fn variables(doc: &Document, text: &str) -> Result<Vec<DriverVariable>, OpError> {
    // A piece that names none belongs to the one before it: there are commas in
    // the names of things too.
    let mut each: Vec<String> = Vec::new();
    for part in text.split([',', ';', '\n']) {
        match each.last_mut() {
            Some(before) if !part.contains('=') && !part.trim().is_empty() => {
                before.push(',');
                before.push_str(part);
            }
            _ => each.push(part.to_string()),
        }
    }
    each.iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, from) = part.split_once('=').ok_or_else(|| {
                OpError::Failed(format!(
                    "`variables` names each and says what it reads, \"turn = Dial/rotation/z\": \
                     not {part:?}"
                ))
            })?;
            let name = name.trim();
            if !kreate_scene::driver::is_name(name) || name == "frame" {
                return Err(OpError::Failed(format!(
                    "{name:?} cannot be a variable's name: letters, digits and _, and no \
                     function's name nor `frame`"
                )));
            }
            let (target, property, index) = read_from(doc, from.trim())?;
            Ok(DriverVariable {
                name: name.to_string(),
                target,
                property: property.into(),
                index,
            })
        })
        .collect()
}

/// Says why a driver gives nothing, when it does.
fn say_what_is_wrong(doc: &Document, target: &str) {
    if let Some((object, _, _, Some(at))) = find(doc, target) {
        if let Err(why) = doc.evaluate_driver(object, at) {
            crate::report::say(format!("it gives no value yet: {why}"));
        }
    }
}

/// The driver a target names, to change.
fn driver_mut<'a>(doc: &'a mut DocMut<'_>, target: &str) -> Option<&'a mut Driver> {
    let (object, _, _, at) = find(doc.document(), target)?;
    let at = at?;
    doc.document_mut().object_mut(object)?.drivers.get_mut(at)
}

fn any_object(doc: &Document) -> bool {
    doc.objects().next().is_some()
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct TargetParams {
    /// The driven component, as [`driver_target`] writes it.
    pub target: String,
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddDriverParams {
    pub target: String,
    /// Empty for the property's value now, so adding a driver moves nothing.
    pub expression: String,
    /// What the names in the expression read: "turn = Dial/rotation/z,
    /// up = Lift/location/z", or of a rig's bone "bend = Rig/Arm/rotation/x".
    pub variables: String,
}

/// Puts a driver on one component of an object's transform or a shape key. One
/// that is there already gives way to what the line says.
pub struct AddDriver;

impl Operator for AddDriver {
    type Params = AddDriverParams;
    fn id() -> &'static str {
        "anim.driver_add"
    }
    fn label() -> &'static str {
        "Add Driver"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_object(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let said = !params.expression.trim().is_empty();
        let (object, property, index, there) = match find(doc.document(), &params.target) {
            Some((_, _, _, Some(_))) if !said => {
                crate::report::say("it has a driver: `expression` says what it is to do instead");
                return Ok(OpResult::Cancelled);
            }
            Some(found) => found,
            None => {
                return Err(OpError::Failed(format!(
                    "`target` is an object, a property and an axis, \"Door/rotation/z\" (location, \
                     rotation or scale), or a shape key, \"Face/shape:Smile\": not {:?}",
                    params.target
                )))
            }
        };
        let expression = if !said {
            // The value now, written so that it reads back as the same number:
            // `{}` on an f64 is the shortest text that parses to it exactly.
            let now = if let Some(shape_name) = property.strip_prefix("shape:") {
                doc.document()
                    .object(object)
                    .and_then(|o| o.shape_keys.iter().find(|k| k.name == shape_name))
                    .map(|k| k.value as f64)
                    .unwrap_or(0.0)
            } else {
                doc.document()
                    .object(object)
                    .and_then(|o| o.channel(&property))
                    .map(|v| v[index as usize])
                    .unwrap_or(0.0)
            };
            format!("{now}")
        } else {
            params.expression.clone()
        };
        let mut driver = Driver::new(&property, index, expression);
        driver.variables = variables(doc.document(), &params.variables)?;
        let Some(o) = doc.document_mut().object_mut(object) else {
            return Ok(OpResult::Cancelled);
        };
        match there.and_then(|at| o.drivers.get_mut(at)) {
            Some(before) => *before = driver,
            None => o.drivers.push(driver),
        }
        say_what_is_wrong(doc.document(), &params.target);
        Ok(OpResult::Finished)
    }
}

/// Takes a driver off. The property keeps the value the driver last gave it.
pub struct RemoveDriver;

impl Operator for RemoveDriver {
    type Params = TargetParams;
    fn id() -> &'static str {
        "anim.driver_remove"
    }
    fn label() -> &'static str {
        "Remove Driver"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_object(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((object, _, _, Some(at))) = find(doc.document(), &params.target) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(o) = doc.document_mut().object_mut(object) else {
            return Ok(OpResult::Cancelled);
        };
        o.drivers.remove(at);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ExpressionParams {
    pub target: String,
    pub expression: String,
}

/// Rewrites a driver's expression.
///
/// Stored whether or not it parses: a half-written expression is where
/// somebody is, and the panel says what is wrong with it rather than refusing
/// to keep it.
pub struct SetDriverExpression;

impl Operator for SetDriverExpression {
    type Params = ExpressionParams;
    fn id() -> &'static str {
        "anim.driver_expression"
    }
    fn label() -> &'static str {
        "Set Driver Expression"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_object(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let unchanged = find(doc.document(), &params.target).and_then(|(o, _, _, at)| {
            Some(doc.document().object(o)?.drivers.get(at?)?.expression == params.expression)
        });
        if unchanged != Some(false) {
            return Ok(OpResult::Cancelled);
        }
        let Some(d) = driver_mut(doc, &params.target) else {
            return Ok(OpResult::Cancelled);
        };
        d.expression = params.expression.clone();
        say_what_is_wrong(doc.document(), &params.target);
        Ok(OpResult::Finished)
    }
}

/// Gives a driver a new variable, named `var`, then `var_1` and on.
pub struct AddDriverVariable;

impl Operator for AddDriverVariable {
    type Params = TargetParams;
    fn id() -> &'static str {
        "anim.driver_variable_add"
    }
    fn label() -> &'static str {
        "Add Driver Variable"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_object(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(d) = driver_mut(doc, &params.target) else {
            return Ok(OpResult::Cancelled);
        };
        let taken = |n: &str| d.variables.iter().any(|v| v.name == n);
        let name = std::iter::once("var".to_string())
            .chain((1..).map(|i| format!("var_{i}")))
            .find(|n| !taken(n))
            .expect("the names run out after the integers do");
        d.variables.push(DriverVariable::new(name));
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct VariableParams {
    pub target: String,
    /// Which of the driver's variables, counting from zero.
    #[param(min = 0, unit = "count")]
    pub variable: u32,
    pub name: String,
    /// The object it reads, by its name or its uid; empty for none.
    pub object: String,
    #[param(variants("location", "rotation_euler", "scale"))]
    pub property: u32,
    /// Optional explicit property path (e.g. `bone:Forearm.rotation_euler` or
    /// `shape:Smile`); overrides `property` when non-empty.
    pub path: String,
    #[param(min = 0, max = 2, unit = "count")]
    pub index: u32,
}

/// Sets everything about one variable at once.
///
/// One operator for the four fields rather than four, because the panel shows
/// them as one row and a person changes one at a time: each change is one
/// step either way, and one operator is one line in a script.
pub struct SetDriverVariable;

impl Operator for SetDriverVariable {
    type Params = VariableParams;
    fn id() -> &'static str {
        "anim.driver_variable_set"
    }
    fn label() -> &'static str {
        "Set Driver Variable"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_object(doc)
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let target = given.get("target")?.as_text()?;
        let variable = given.get("variable").and_then(|v| v.as_int()).unwrap_or(0) as u32;
        let (object, _, _, at) = find(doc, target)?;
        let v = doc
            .object(object)?
            .drivers
            .get(at?)?
            .variables
            .get(variable as usize)?;
        let listed = DRIVABLE.iter().position(|p| **p == *v.property);
        // A line that names one of the listed properties means it, and not
        // the path the variable has now.
        let path = match listed.is_some() || given.get("property").is_some() {
            true => String::new(),
            false => v.property.to_string(),
        };
        Some(VariableParams {
            target: target.to_string(),
            variable,
            name: v.name.clone(),
            object: match v.target {
                Uid::NONE => String::new(),
                uid => uid.raw().to_string(),
            },
            property: listed.unwrap_or(0) as u32,
            path,
            index: v.index as u32,
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let target = match params.object.trim() {
            "" => Uid::NONE,
            object => {
                let object = super::object_asked(doc.document(), object)?;
                doc.document().object_uid(object).unwrap_or(Uid::NONE)
            }
        };
        let property = if !params.path.trim().is_empty() {
            params.path.trim().into()
        } else {
            DRIVABLE[(params.property as usize).min(2)].into()
        };
        let value = DriverVariable {
            name: params.name.clone(),
            target,
            property,
            index: params.index.min(2) as u8,
        };
        let Some(d) = driver_mut(doc, &params.target) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(v) = d.variables.get_mut(params.variable as usize) else {
            return Ok(OpResult::Cancelled);
        };
        if *v == value {
            return Ok(OpResult::Cancelled);
        }
        *v = value;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct VariableIndexParams {
    pub target: String,
    #[param(min = 0, unit = "count")]
    pub variable: u32,
}

/// Takes one variable off a driver.
pub struct RemoveDriverVariable;

impl Operator for RemoveDriverVariable {
    type Params = VariableIndexParams;
    fn id() -> &'static str {
        "anim.driver_variable_remove"
    }
    fn label() -> &'static str {
        "Remove Driver Variable"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_object(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(d) = driver_mut(doc, &params.target) else {
            return Ok(OpResult::Cancelled);
        };
        if (params.variable as usize) >= d.variables.len() {
            return Ok(OpResult::Cancelled);
        }
        d.variables.remove(params.variable as usize);
        Ok(OpResult::Finished)
    }
}
