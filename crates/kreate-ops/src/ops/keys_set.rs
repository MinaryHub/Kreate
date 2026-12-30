//! All the keys of one property, in one line.
//!
//! `I` writes down what a thing *is* at a frame, which is how a hand animates:
//! pose it, key it, move on. A script knows its numbers beforehand, and to say
//! them that way it had to pose the thing once for each — three lines a key,
//! and a whole turn that looks like none. This takes the frames and the
//! numbers as they are.

use kreate_math::{DQuat, DVec3, Srgb};
use kreate_ops_derive::OpParams;
use kreate_reflect::AnimatableDesc;
use kreate_scene::animation::{self, Extrapolation, Interpolation};
use kreate_scene::armature::{ConstraintKind, Pose, RigPart};
use kreate_scene::document::{CameraId, ObjectData};
use kreate_scene::{DatablockKind, DocMut, Document, LightId, MaterialId, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<KeysSet>();
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct KeysSetParams {
    /// What to key: "Ball/location/z" is one number, "Ball/location" all three
    /// of them. An object has location, rotation and scale, and its shape keys,
    /// "Face/shape:Smile"; a bone the same three, "Rig/Hand.L/rotation", about
    /// its own axes, and how much it takes of its IK or a constraint,
    /// "Rig/Hand.L/ik/influence"; a light color, intensity and exposure; a
    /// camera focal_length_mm, focus_distance and f_stop; a material, by its
    /// own name, base_color, metallic, roughness, alpha and normal_strength.
    pub target: String,
    /// When: one frame after another.
    pub frames: Vec<f64>,
    /// What it is at each of them: one number a frame, or three for each where
    /// all three are keyed. A turn may go on past 360deg.
    #[param(unit = "measure")]
    pub values: Vec<f64>,
    /// How it goes from each key to the next.
    #[param(variants("bezier", "linear", "constant"))]
    pub interpolation: u32,
    /// What it does before its first key and after its last: "linear" goes
    /// on, "cyclic" begins again.
    #[param(variants("constant", "linear", "cyclic"))]
    pub extrapolation: u32,
    /// Keep the keys it has at other frames. Without it these are all it has.
    pub keep: bool,
}

const HOW: &str =
    "`target` says what to key: \"Ball/location/z\" for one number, \"Ball/rotation\" \
                   for three, \"Rig/Hand.L/rotation\", \"Rig/Hand.L/ik/influence\", \
                   \"Face/shape:Smile\", \"Lamp/intensity\", \"Camera/focal_length_mm\", \
                   \"Oak/base_color\"";

/// Whose action the curves are on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Whose {
    Object(ObjectId),
    Material(MaterialId),
    Light(LightId),
    Camera(CameraId),
}

/// What a line's numbers are, that a curve holds in its own way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Said {
    /// As the curve has them.
    AsHeld,
    /// A colour as it looks, held as light.
    Swatch,
    /// Angles about a bone's own axes, held as a quaternion.
    Turn,
    /// A lens, in millimetres: with its unit said, `35mm`, it comes in metres.
    Lens,
}

/// The curves a target names.
#[derive(Debug)]
struct Keyed {
    whose: Whose,
    path: String,
    /// The one component that is keyed, or all there are.
    axis: Option<u8>,
    /// How many there are.
    parts: usize,
    said: Said,
}

fn failed(why: impl Into<String>) -> OpError {
    OpError::Failed(why.into())
}

fn axis_of(what: &str, axis: Option<&String>, parts: usize) -> Result<Option<u8>, OpError> {
    let Some(axis) = axis else { return Ok(None) };
    match (super::anim::axis(axis), parts) {
        (Some(axis @ 0..=2), 3) => Ok(Some(axis)),
        (Some(0), _) => Ok(None),
        (_, 3) => Err(failed(format!("{what} has x, y and z, and no {axis:?}"))),
        _ => Err(failed(format!("{what} is one number: leave /{axis} out"))),
    }
}

/// `location`, `rotation` or `scale`, by the name its curves have.
fn transform_of(what: &str) -> Option<&'static str> {
    match what.to_lowercase().as_str() {
        "location" => Some("location"),
        "rotation" | "rotation_euler" => Some("rotation_euler"),
        "scale" => Some("scale"),
        _ => None,
    }
}

/// A property of a material or a light, if `what` is one of `kind`'s.
fn plain(kind: DatablockKind, what: &str) -> Option<&'static AnimatableDesc> {
    let kind = animation::animatable(kind).iter();
    kind.into_iter().find(|p| p.name.eq_ignore_ascii_case(what))
}

fn of_block(
    whose: Whose,
    property: &AnimatableDesc,
    axis: Option<&String>,
) -> Result<Keyed, OpError> {
    let colour = property.components == 3;
    if let (true, Some(axis)) = (colour, axis) {
        let why = format!("a colour is keyed whole: leave /{axis} out and give red, green, blue");
        return Err(failed(why));
    }
    Ok(Keyed {
        whose,
        path: property.name.to_string(),
        axis: axis_of(property.name, axis, property.components as usize)?,
        parts: property.components as usize,
        said: if colour { Said::Swatch } else { Said::AsHeld },
    })
}

/// What of a bone's rig `what` names: its IK, or one of its own constraints
/// by the name of its kind or by its number from 0.
fn rig_part(pose: &Pose, bone: &str, what: &str) -> Result<RigPart, OpError> {
    let own: Vec<&'static str> = pose
        .constraints
        .iter()
        .filter(|c| c.bone == bone)
        .map(|c| ConstraintKind::NAMES[c.kind.index() as usize])
        .collect();
    let numbered = what
        .strip_prefix("constraints[")
        .and_then(|rest| rest.strip_suffix(']'))
        .and_then(|k| k.parse::<usize>().ok());
    let ik = pose.ik.iter().any(|c| c.bone == bone);
    if what == "ik" && ik {
        return Ok(RigPart::Ik);
    }
    let at = numbered.or_else(|| own.iter().position(|kind| *kind == what));
    if let Some(at) = at.filter(|at| *at < own.len()) {
        return Ok(RigPart::Constraint(at));
    }
    let mut there: Vec<&str> = own;
    if ik {
        there.insert(0, "ik");
    }
    Err(failed(match there.is_empty() {
        true => format!("{bone} has no IK and no constraint to key"),
        false => format!("{bone} has {} to key, and no {what:?}", there.join(", ")),
    }))
}

fn asked(doc: &Document, target: &str) -> Result<Keyed, OpError> {
    let parts: Vec<String> = target
        .split('/')
        .map(|part| super::anim::unescape(part.trim()))
        .collect();
    let [name, property, rest @ ..] = parts.as_slice() else {
        return Err(failed(HOW));
    };
    if name.is_empty() || property.is_empty() || rest.len() > 2 {
        return Err(failed(HOW));
    }
    let object = match super::object_asked(doc, name) {
        Ok(object) => object,
        Err(nobody) => {
            // Not a thing in the scene: a material goes by its own name.
            let Some(material) = super::object::material_named(doc, name) else {
                return Err(nobody);
            };
            let Some(property) = plain(DatablockKind::Material, property) else {
                return Err(failed(format!(
                    "a material has {} to key, and no {property:?}",
                    names(DatablockKind::Material)
                )));
            };
            return of_block(Whose::Material(material), property, rest.first());
        }
    };
    let whose = Whose::Object(object);
    if let Some(path) = transform_of(property) {
        return Ok(Keyed {
            whose,
            path: path.to_string(),
            axis: axis_of(property, rest.first(), 3)?,
            parts: 3,
            said: Said::AsHeld,
        });
    }
    let o = doc.object(object).ok_or_else(|| failed("it is gone"))?;
    // A shape key, by the name a driver has for it or by its own.
    let shape = property.strip_prefix("shape:").unwrap_or(property);
    if let Some(key) = o.shape_keys.iter().find(|k| k.name == shape) {
        return Ok(Keyed {
            whose,
            path: animation::shape_path(&key.name),
            axis: axis_of(property, rest.first(), 1)?.or(Some(0)),
            parts: 1,
            said: Said::AsHeld,
        });
    }
    if let (Some((_, armature)), [channel, axis @ ..]) = (doc.armature_of(object), rest) {
        let bone = &armature.bones[super::bone_asked(armature, property)?].name;
        let what = axis.first().map(String::as_str);
        if let Some(what @ ("influence" | "enabled")) = what {
            let part = rig_part(&o.pose, bone, channel)?;
            return Ok(Keyed {
                whose,
                path: animation::rig_path(bone, part, what),
                axis: Some(0),
                parts: 1,
                said: Said::AsHeld,
            });
        }
        let Some(path) = transform_of(channel) else {
            return Err(failed(format!(
                "a bone has location, rotation and scale to key, and influence and enabled of \
                 its ik or a constraint, \"ik/influence\"; no {channel:?}"
            )));
        };
        // One keyed as angles holds them as they are said.
        let turn = path == "rotation_euler" && !o.pose.is_euler(bone);
        return Ok(Keyed {
            whose,
            path: animation::bone_path(bone, if turn { "rotation_quaternion" } else { path }),
            axis: axis_of(channel, axis.first(), 3)?,
            parts: 3,
            said: if turn { Said::Turn } else { Said::AsHeld },
        });
    }
    if let ObjectData::Light(light) = o.data {
        if let Some(property) = plain(DatablockKind::Light, property) {
            return of_block(Whose::Light(light), property, rest.first());
        }
    }
    if let ObjectData::Camera(camera) = o.data {
        let lens = matches!(property.as_str(), "focal_length" | "lens");
        let name = if lens { "focal_length_mm" } else { property };
        if let Some(property) = plain(DatablockKind::Camera, name) {
            let mut keyed = of_block(Whose::Camera(camera), property, rest.first())?;
            if property.name == "focal_length_mm" {
                keyed.said = Said::Lens;
            }
            return Ok(keyed);
        }
    }
    if let Some(property) = plain(DatablockKind::Material, property) {
        let mut worn: Vec<MaterialId> = (0..doc.drawn_slot_count(object))
            .filter_map(|slot| doc.material_id_at(object, slot))
            .collect();
        worn.dedup();
        return match worn.as_slice() {
            [one] => of_block(Whose::Material(*one), property, rest.first()),
            [] => Err(failed(format!(
                "{name:?} has no material yet: give it one of its own first"
            ))),
            several => {
                let called: Vec<String> = several
                    .iter()
                    .filter_map(|m| {
                        Some(format!("\"{}/{}\"", doc.material(*m)?.name, property.name))
                    })
                    .collect();
                Err(failed(format!(
                    "{name:?} has several materials: say which one, {}",
                    called.join(" or ")
                )))
            }
        };
    }
    let mut there = vec!["location, rotation and scale".to_string()];
    there.extend(o.shape_keys.iter().map(|k| format!("shape:{}", k.name)));
    if doc.armature_of(object).is_some() {
        there.push("its bones, \"Hand.L/rotation\"".into());
    }
    if matches!(o.data, ObjectData::Light(_)) {
        there.push(names(DatablockKind::Light));
    }
    if matches!(o.data, ObjectData::Camera(_)) {
        there.push(names(DatablockKind::Camera));
    }
    if o.mesh().is_some() {
        there.push(names(DatablockKind::Material));
    }
    Err(failed(format!(
        "{name:?} has no {property:?} to key. There are {}",
        there.join("; ")
    )))
}

fn names(kind: DatablockKind) -> String {
    let all: Vec<&str> = animation::animatable(kind).iter().map(|p| p.name).collect();
    all.join(", ")
}

/// `rows` as the curves hold them: a list of numbers for each frame, one for
/// each curve from the first.
fn held(keyed: &Keyed, rows: &[&[f64]], from: Option<DQuat>) -> Result<Vec<Vec<f64>>, OpError> {
    match keyed.said {
        Said::AsHeld => Ok(rows.iter().map(|row| row.to_vec()).collect()),
        // No lens is under a millimetre, and none is a metre long.
        Said::Lens => Ok(rows
            .iter()
            .map(|row| match row[0].abs() < 1.0 {
                true => vec![row[0] * 1000.0],
                false => row.to_vec(),
            })
            .collect()),
        Said::Swatch => rows
            .iter()
            .map(|row| {
                if row.iter().any(|v| !(0.0..=1.0).contains(v)) {
                    return Err(failed("red, green and blue go from 0 to 1"));
                }
                let [r, g, b] = [row[0] as f32, row[1] as f32, row[2] as f32];
                let light = Srgb::new(r, g, b).as_reflectance().to_array();
                Ok(light.iter().map(|v| f64::from(*v)).collect())
            })
            .collect(),
        Said::Turn => {
            let mut last = from;
            Ok(rows
                .iter()
                .map(|row| {
                    let mut angles = DVec3::ZERO;
                    match keyed.axis {
                        Some(axis) => angles[axis as usize] = row[0],
                        None => angles = DVec3::from_slice(row),
                    }
                    let mut turn = animation::from_euler(angles).normalize();
                    // The same turn has two quaternions, and a curve goes
                    // straight from number to number: on the last one's side.
                    if last.is_some_and(|last| last.dot(turn) < 0.0) {
                        turn = -turn;
                    }
                    last = Some(turn);
                    vec![turn.w, turn.x, turn.y, turn.z]
                })
                .collect())
        }
    }
}

/// The action the curves go on, made if there is none.
fn action_of(d: &mut Document, whose: Whose) -> Option<kreate_scene::ActionId> {
    let made = |name: &str, kind| animation::Action::for_kind(format!("{name}Action"), kind);
    let there = match whose {
        Whose::Object(id) => return super::anim::object_action(d, id),
        Whose::Camera(id) => return super::anim::camera_action(d, id),
        Whose::Material(id) => d.material(id)?.action,
        Whose::Light(id) => d.light(id)?.action,
    };
    if let Some(there) = there.filter(|a| d.action(*a).is_some()) {
        return Some(there);
    }
    match whose {
        Whose::Object(_) | Whose::Camera(_) => None,
        Whose::Material(id) => {
            let action = made(&d.material(id)?.name, DatablockKind::Material);
            let action = d.add_action(action);
            d.material_mut(id)?.action = Some(action);
            Some(action)
        }
        Whose::Light(id) => {
            let action = made(&d.light(id)?.name, DatablockKind::Light);
            let action = d.add_action(action);
            d.light_mut(id)?.action = Some(action);
            Some(action)
        }
    }
}

/// Sets the keys of one property: all of them, in one step.
pub struct KeysSet;

impl Operator for KeysSet {
    type Params = KeysSetParams;
    fn id() -> &'static str {
        "anim.keys_set"
    }
    fn label() -> &'static str {
        "Set Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.objects().next().is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        if params.target.trim().is_empty() {
            return Err(failed(HOW));
        }
        let keyed = asked(d, &params.target)?;
        let each = match keyed.axis {
            Some(_) => 1,
            None => keyed.parts,
        };
        let (frames, values) = (&params.frames, &params.values);
        if frames.is_empty() {
            return Err(failed(
                "`frames` says when and `values` what it is then: frames=[1, 25], values=[0, 1]",
            ));
        }
        if !frames.iter().chain(values).all(|v| v.is_finite()) {
            return Err(failed("a frame or a value is no number"));
        }
        if values.len() != frames.len() * each {
            return Err(failed(format!(
                "`values` wants {} numbers here, {each} for each frame, and has {}",
                frames.len() * each,
                values.len()
            )));
        }
        let mut sorted = frames.clone();
        sorted.sort_by(f64::total_cmp);
        if let Some(twice) = sorted
            .windows(2)
            .find(|two| two[1] - two[0] < animation::SAME_FRAME)
        {
            return Err(failed(format!("frame {} is there twice", twice[0])));
        }

        // What will not show, though it is done as asked.
        if let Whose::Object(id) = keyed.whose {
            let driven = d.object(id).is_some_and(|o| {
                let mut drivers = o.drivers.iter();
                drivers.any(|driver| {
                    let shape = driver.property.strip_prefix("shape:");
                    let path = shape.map(animation::shape_path);
                    path.as_deref().unwrap_or(&driver.property) == keyed.path
                        && keyed.axis.is_none_or(|axis| axis == driver.index)
                })
            });
            if driven {
                crate::report::say(
                    "a driver moves this and wins over its keys: anim.driver_remove takes it off",
                );
            }
        }
        let last = sorted[sorted.len() - 1];
        // One past the end is a loop's: its last key is its first again.
        if last > f64::from(d.playback.end) + 1.0 {
            crate::report::say(format!(
                "the scene plays to frame {}: scene.set_frame_range(end={}) for all of it",
                d.playback.end,
                last.ceil()
            ));
        }

        let switch = animation::parse_bone_path(&keyed.path)
            .and_then(|(_, what)| animation::parse_rig(what))
            .is_some_and(|(_, what)| what == "enabled");
        let interpolation = match params.interpolation {
            // On or off, and nothing between.
            _ if switch => Interpolation::Constant,
            1 => Interpolation::Linear,
            2 => Interpolation::Constant,
            _ => Interpolation::Bezier,
        };
        let extrapolation = Extrapolation::ALL
            .get(params.extrapolation as usize)
            .copied()
            .unwrap_or_default();
        let now = d.playback.frame;
        let d = doc.document_mut();
        let action = action_of(d, keyed.whose).ok_or_else(|| failed("it is gone"))?;
        let Some(action) = d.action_mut(action) else {
            return Ok(OpResult::Cancelled);
        };
        let rows: Vec<&[f64]> = values.chunks_exact(each).collect();
        // Among keys that stay, a turn begins on the side the curves are on.
        let from = (params.keep && keyed.said == Said::Turn).then(|| {
            let there = |i: u8| {
                let curves = &mut action.curves.iter();
                curves
                    .find(|c| *c.path.property == *keyed.path && c.path.index == Some(i))
                    .and_then(|c| c.evaluate(frames[0]))
            };
            Some(DQuat::from_xyzw(there(1)?, there(2)?, there(3)?, there(0)?))
        });
        let rows = held(&keyed, &rows, from.flatten())?;
        for part in 0..rows[0].len() {
            let index = match (keyed.said, keyed.axis) {
                (Said::Turn, _) | (_, None) => part as u8,
                (_, Some(axis)) => axis,
            };
            let curve = action.curve_mut(&keyed.path, index);
            if !params.keep {
                curve.keys.clear();
            }
            for (frame, row) in frames.iter().zip(&rows) {
                curve.insert(*frame, row[part], interpolation);
            }
            if !params.keep || params.extrapolation != 0 {
                curve.extrapolation = extrapolation;
            }
        }
        // The scene as it is at its frame now, by the new keys.
        d.animate(now);
        Ok(OpResult::Finished)
    }
}
