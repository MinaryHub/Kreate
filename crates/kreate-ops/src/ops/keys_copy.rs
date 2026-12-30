//! Keys copied off some curves and put on others: at another frame, on
//! another character whose bones have the same names, or on the other side.
//!
//! What was copied is text and goes along in the parameters, as a copied pose
//! does ([`super::pose_copy`]): the clipboard is not the document's, and a
//! line of the history that says "paste" has to say what.

use std::collections::HashSet;

use kreate_reflect::DatablockKind;
use kreate_scene::animation::{
    self, Action, Easing, Extrapolation, FCurve, Interpolation, Keyframe, SAME_FRAME,
};
use kreate_scene::armature::mirrored_name;
use kreate_scene::document::ObjectData;
use kreate_scene::{ActionId, DocMut, Document, ObjectId};

use super::anim::{shown_actions, BonesOnShow};
use super::bone_turns::{numbers_of, places_of, turn_property, turns_of, TurnKey};
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

/// The first line, so that other text is not taken for keys.
const HEADER: &str = "kreate keys 1";

/// The keys of one thing.
#[derive(Clone, Debug, PartialEq)]
struct Clip {
    kind: DatablockKind,
    name: String,
    curves: Vec<FCurve>,
}

/// The name of what plays `action`, for the keys to find it again.
fn player(doc: &Document, action: ActionId) -> String {
    let objects = doc.objects().find(|(_, o)| o.action == Some(action));
    let object = objects.map(|(_, o)| o.name.clone());
    let block = || {
        doc.selection.objects.iter().find_map(|id| {
            let o = doc.object(*id)?;
            match o.data {
                ObjectData::Light(l) => {
                    let l = doc.light(l).filter(|l| l.action == Some(action))?;
                    Some(l.name.clone())
                }
                ObjectData::Camera(c) => {
                    let c = doc.camera(c).filter(|c| c.action == Some(action))?;
                    Some(c.name.clone())
                }
                _ => (0..doc.drawn_slot_count(*id))
                    .filter_map(|slot| doc.material_at(*id, slot))
                    .find(|m| m.action == Some(action))
                    .map(|m| m.name.clone()),
            }
        })
    };
    object.or_else(block).unwrap_or_default()
}

/// The selected keys that the dope sheet shows as text, and how many: what
/// [`PasteKeys`] takes. `only` leaves out those of bones that are not
/// selected. `None` with no key selected.
pub fn copied(doc: &Document, only: bool) -> Option<(String, usize)> {
    let on_show = match only {
        true => BonesOnShow::of(doc),
        false => BonesOnShow::default(),
    };
    let mut text = HEADER.to_string();
    let mut count = 0;
    for id in shown_actions(doc) {
        let action = doc.action(id)?;
        let mut told = false;
        for curve in &action.curves {
            let selected = || curve.keys.iter().filter(|k| k.selected);
            if selected().next().is_none() || !on_show.has(id, &curve.path.property) {
                continue;
            }
            if !told {
                // The name last on its line: it may have spaces in it.
                let (kind, name) = (action.animates.id(), player(doc, id));
                text.push_str(&format!("\naction {kind} {name}"));
                told = true;
            }
            text.push_str(&format!(
                "\ncurve {} {} {}",
                curve.path.index.unwrap_or(0),
                curve.extrapolation.tag(),
                curve.path.property
            ));
            for k in selected() {
                let part = |v: Option<f64>| v.map_or("-".to_string(), |v| v.to_string());
                text.push_str(&format!(
                    "\n{} {} {} {} {} {} {} {}",
                    k.frame,
                    k.value,
                    k.interpolation.tag(),
                    k.easing.tag(),
                    part(k.slope),
                    part(k.slope_in),
                    part(k.reach),
                    part(k.reach_in),
                ));
                count += 1;
            }
        }
    }
    (count > 0).then_some((text, count))
}

/// Whether `text` is what [`copied`] makes: a clipboard may hold anything.
pub fn are_keys(text: &str) -> bool {
    text.lines().next() == Some(HEADER)
}

fn read_key(line: &str) -> Option<Keyframe> {
    let number = |text: &str| text.parse().ok().filter(|v: &f64| v.is_finite());
    let part = |text: &str| match text {
        "-" => Some(None),
        text => number(text).map(Some),
    };
    let parts: Vec<&str> = line.split(' ').collect();
    let [frame, value, how, easing, slope, slope_in, reach, reach_in] = parts[..] else {
        return None;
    };
    Some(Keyframe {
        easing: Easing::from_tag(easing)?,
        slope: part(slope)?,
        slope_in: part(slope_in)?,
        reach: part(reach)?,
        reach_in: part(reach_in)?,
        selected: true,
        ..Keyframe::new(
            number(frame)?,
            number(value)?,
            Interpolation::from_tag(how)?,
        )
    })
}

fn read(text: &str) -> Option<Vec<Clip>> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut clips: Vec<Clip> = Vec::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix("action ") {
            let (kind, name) = rest.split_once(' ')?;
            clips.push(Clip {
                kind: DatablockKind::from_id(kind)?,
                name: name.to_string(),
                curves: Vec::new(),
            });
        } else if let Some(rest) = line.strip_prefix("curve ") {
            let clip = clips.last_mut()?;
            let mut parts = rest.splitn(3, ' ');
            let index: u8 = parts.next()?.parse().ok()?;
            let on = Extrapolation::from_tag(parts.next()?)?;
            let mut curve = FCurve::owned(parts.next()?, index);
            curve.path.kind = clip.kind;
            curve.extrapolation = on;
            clip.curves.push(curve);
        } else {
            let curve = clips.last_mut()?.curves.last_mut()?;
            curve.keys.push(read_key(line)?);
        }
    }
    for curve in clips.iter_mut().flat_map(|c| &mut c.curves) {
        curve.normalise();
    }
    (!clips.is_empty()).then_some(clips)
}

/// What keys can be put on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Onto {
    Object(ObjectId),
    Material(kreate_scene::MaterialId),
    Light(kreate_scene::LightId),
    Camera(kreate_scene::document::CameraId),
}

/// Everything of `kind` that is selected, with its name.
fn selected(doc: &Document, kind: DatablockKind) -> Vec<(Onto, String)> {
    let mut out: Vec<(Onto, String)> = Vec::new();
    let mut add = |onto: Onto, name: &str| {
        if !out.iter().any(|(there, _)| *there == onto) {
            out.push((onto, name.to_string()));
        }
    };
    for id in &doc.selection.objects {
        let Some(o) = doc.object(*id) else { continue };
        match (kind, &o.data) {
            (DatablockKind::Object, _) => add(Onto::Object(*id), &o.name),
            (DatablockKind::Light, ObjectData::Light(l)) => {
                if let Some(light) = doc.light(*l) {
                    add(Onto::Light(*l), &light.name);
                }
            }
            (DatablockKind::Camera, ObjectData::Camera(c)) => {
                if let Some(camera) = doc.camera(*c) {
                    add(Onto::Camera(*c), &camera.name);
                }
            }
            (DatablockKind::Material, _) => {
                for slot in 0..doc.drawn_slot_count(*id) {
                    let material = doc.material_id_at(*id, slot);
                    if let Some(m) = material.and_then(|m| Some((m, doc.material(m)?))) {
                        add(Onto::Material(m.0), &m.1.name);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The action that is played there, made if there is none.
fn action_on(d: &mut Document, onto: Onto) -> Option<ActionId> {
    let (there, name, kind) = match onto {
        Onto::Object(id) => return super::anim::object_action(d, id),
        Onto::Camera(id) => return super::anim::camera_action(d, id),
        Onto::Material(id) => {
            let m = d.material(id)?;
            (m.action, m.name.clone(), DatablockKind::Material)
        }
        Onto::Light(id) => {
            let l = d.light(id)?;
            (l.action, l.name.clone(), DatablockKind::Light)
        }
    };
    if let Some(there) = there.filter(|a| d.action(*a).is_some()) {
        return Some(there);
    }
    let made = d.add_action(Action::for_kind(format!("{name}Action"), kind));
    match onto {
        Onto::Material(id) => d.material_mut(id)?.action = Some(made),
        Onto::Light(id) => d.light_mut(id)?.action = Some(made),
        Onto::Object(_) | Onto::Camera(_) => {}
    }
    Some(made)
}

/// `curves` as `object` can play them: those of bones and shape keys it has,
/// on the other side's where they are `mirrored`, and a turn in the kind that
/// bone is keyed in.
fn fitted(doc: &Document, object: ObjectId, curves: &[FCurve], mirrored: bool) -> Vec<FCurve> {
    let Some(o) = doc.object(object) else {
        return Vec::new();
    };
    let armature = doc.armature_of(object).map(|(_, a)| a);
    let mut out = Vec::new();
    let mut done: HashSet<&str> = HashSet::new();
    for curve in curves {
        let property: &str = &curve.path.property;
        let mut whole = curve.clone();
        if let Some(key) = animation::parse_shape_path(property) {
            let has = |name: &str| o.shape_keys.iter().any(|k| k.name == name);
            let other = mirrored_name(key).filter(|other| mirrored && has(other));
            let key = other.unwrap_or_else(|| key.to_string());
            if has(&key) {
                whole.path.property = animation::shape_path(&key).into();
                out.push(whole);
            }
            continue;
        }
        let Some((bone, what)) = animation::parse_bone_path(property) else {
            out.push(whole);
            continue;
        };
        let Some((armature, from)) = armature.and_then(|a| Some((a, a.bone_index(bone)?))) else {
            continue;
        };
        let to = match mirrored {
            true => mirrored_name(bone)
                .and_then(|other| armature.bone_index(&other))
                .unwrap_or(from),
            false => from,
        };
        let name = &armature.bones[to].name;
        let turn = what.starts_with("rotation_");
        let euler = what == "rotation_euler";
        let same_kind = !turn || o.pose.is_euler(name) == euler;
        // A number of its own needs no more than the other name.
        if (!mirrored || !(turn || what == "location")) && same_kind {
            whole.path.property = animation::bone_path(name, what).into();
            out.push(whole);
            continue;
        }
        // The rest is worked out for the property as a whole, once.
        if !done.insert(property) {
            continue;
        }
        let own: Vec<&FCurve> = curves
            .iter()
            .filter(|c| *c.path.property == *property)
            .collect();
        let made = |what: &str, index: usize, keys: Vec<Keyframe>| {
            let mut made = FCurve::owned(&animation::bone_path(name, what), index as u8);
            made.extrapolation = curve.extrapolation;
            made.keys = keys;
            made
        };
        let across = |t| super::pose_copy::mirrored(armature, from, to, t);
        if turn {
            let mut turns = turns_of(&own, euler);
            if mirrored {
                for key in &mut turns {
                    key.turn = across(kreate_math::DTransform {
                        rotation: key.turn,
                        ..kreate_math::DTransform::IDENTITY
                    })
                    .rotation;
                }
            }
            let to_euler = o.pose.is_euler(name);
            let rows = numbers_of(&turns, to_euler);
            for index in 0..if to_euler { 3 } else { 4 } {
                let key = |(key, row): (&TurnKey, &Vec<f64>)| Keyframe {
                    selected: true,
                    easing: key.easing,
                    ..Keyframe::new(key.frame, row[index], key.interpolation)
                };
                let keys = turns.iter().zip(&rows).map(key).collect();
                out.push(made(turn_property(to_euler), index, keys));
            }
        } else {
            let places = places_of(&own);
            for index in 0..3 {
                let key = |(key, place): &(Keyframe, kreate_math::DVec3)| Keyframe {
                    selected: true,
                    easing: key.easing,
                    ..Keyframe::new(
                        key.frame,
                        across(kreate_math::DTransform {
                            translation: *place,
                            ..kreate_math::DTransform::IDENTITY
                        })
                        .translation[index],
                        key.interpolation,
                    )
                };
                out.push(made(what, index, places.iter().map(key).collect()));
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct PasteKeysParams {
    /// What was copied.
    #[param(hidden)]
    pub data: String,
    /// Where the first of them goes. The application fills in the frame the
    /// timeline is on.
    pub frame: f64,
    /// Bones' keys on the other side's bones, left for right, as in a mirror.
    pub mirrored: bool,
    /// Take away the keys that are there between the first and the last.
    pub replace: bool,
}

impl Default for PasteKeysParams {
    fn default() -> Self {
        Self {
            data: String::new(),
            frame: 1.0,
            mirrored: false,
            replace: false,
        }
    }
}

/// Puts copied keys on what is selected: the keys of one thing on each of
/// them, those of several each on the one of its name.
pub struct PasteKeys;

impl Operator for PasteKeys {
    type Params = PasteKeysParams;
    fn id() -> &'static str {
        "anim.keys_paste"
    }
    fn label() -> &'static str {
        "Paste Keys"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.selection.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let clips = read(&params.data)
            .ok_or_else(|| OpError::Failed("those are not copied keys".into()))?;
        if !params.frame.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let all = || clips.iter().flat_map(|c| &c.curves).flat_map(|c| &c.keys);
        let first = all().map(|k| k.frame).fold(f64::INFINITY, f64::min);
        let last = all().map(|k| k.frame).fold(f64::NEG_INFINITY, f64::max);
        let by = params.frame - first;
        let d = doc.document();
        // Whose keys go on what.
        let mut pairs: Vec<(Onto, Vec<FCurve>)> = Vec::new();
        for kind in animation::ANIMATED {
            let of: Vec<&Clip> = clips.iter().filter(|c| c.kind == *kind).collect();
            if of.is_empty() {
                continue;
            }
            let onto = selected(d, *kind);
            let mut left: Vec<&Clip> = of.clone();
            let mut waiting = Vec::new();
            for (onto, name) in &onto {
                match (of.as_slice(), of.iter().find(|c| c.name == *name)) {
                    ([one], _) => pairs.push((*onto, one.curves.clone())),
                    (_, Some(clip)) => {
                        left.retain(|c| c.name != *name);
                        pairs.push((*onto, clip.curves.clone()));
                    }
                    _ => waiting.push(*onto),
                }
            }
            // The ones of other names, in the order they come.
            for (onto, clip) in waiting.into_iter().zip(left) {
                pairs.push((onto, clip.curves.clone()));
            }
        }
        for (onto, curves) in &mut pairs {
            if let Onto::Object(id) = onto {
                *curves = fitted(d, *id, curves, params.mirrored);
            }
        }
        pairs.retain(|(_, curves)| !curves.is_empty());
        if pairs.is_empty() {
            return Err(OpError::Failed(
                "nothing that is selected has what these keys are of".into(),
            ));
        }
        let shown = shown_actions(d);
        let d = doc.document_mut();
        for id in shown {
            if let Some(a) = d.action_mut(id) {
                a.select_all_with(|_| false);
            }
        }
        for (onto, curves) in pairs {
            let Some(id) = action_on(d, onto) else {
                continue;
            };
            let Some(action) = d.action_mut(id) else {
                continue;
            };
            let mut paths = Vec::new();
            for from in curves {
                let index = from.path.index.unwrap_or(0);
                let path = from.path.property.to_string();
                let new = !action
                    .curves
                    .iter()
                    .any(|c| *c.path.property == *path && c.path.index == Some(index));
                let curve = action.curve_mut(&path, index);
                if new {
                    curve.extrapolation = from.extrapolation;
                }
                if params.replace {
                    let within = (first + by - SAME_FRAME)..=(last + by + SAME_FRAME);
                    curve.keys.retain(|k| !within.contains(&k.frame));
                }
                for key in from.keys {
                    curve.put(Keyframe {
                        frame: key.frame + by,
                        selected: true,
                        ..key
                    });
                }
                paths.push(path);
            }
            if let Onto::Object(object) = onto {
                super::anim::show(d, object, &paths);
            }
        }
        Ok(OpResult::Finished)
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<PasteKeys>();
}
