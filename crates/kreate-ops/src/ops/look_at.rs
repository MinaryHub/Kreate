//! Turning things to face something: a camera and a lamp by where they look
//! and shine, everything else by its front.
//!
//! A camera was aimed by typing three angles worked out by hand, and by
//! trying again. What a person knows is what it should show.

use kreate_math::{DMat4, DQuat, DVec3};
use kreate_scene::camera::Projection;
use kreate_scene::document::ObjectData;
use kreate_scene::{DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::program::Value;
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<LookAt>();
}

/// The picture a camera is fitted for, width over height.
const PICTURE: f64 = 16.0 / 9.0;

/// How much wider than its subject a fitted picture is: a little air round it.
const AIR: f64 = 1.12;

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct LookAtParams {
    /// What to face, by name: the middle of it and of all that hangs from it.
    /// Several with commas between them, `*` standing for any letters: the
    /// middle of all that is to be seen of them, `*` alone of everything.
    /// `$active` is the active object, which the others selected turn to;
    /// `$cursor` is the 3D cursor. Empty for `point`.
    pub target: String,
    /// The place to face, in the world, when no target is named.
    #[param(unit = "length")]
    pub point: [f64; 3],
    /// Move a camera along its line of sight, too, until the whole target
    /// just fits a picture 16 wide and 9 high.
    pub fit: bool,
    #[param(hidden)]
    pub autokey: bool,
    #[param(hidden)]
    pub key_frame: f64,
}

/// Turns the selected objects to face a target or a place.
///
/// A camera and a lamp look along their own −Z, and keep level. Anything else
/// has its front at −Y — a door, a chair, a figure as they are made here — and
/// only turns round the upright: a chair that faces a low table does not
/// bow to it.
///
/// A camera with an f-number focuses on what it faces as well.
pub struct LookAt;

/// How a camera at `eye` is turned to look at `to`, level where that means
/// anything.
pub(super) fn aimed(eye: DVec3, to: DVec3) -> DQuat {
    let way = (to - eye).normalize_or(DVec3::Y);
    let up = if way.dot(DVec3::Z).abs() > 0.999 {
        DVec3::Y
    } else {
        DVec3::Z
    };
    DQuat::from_mat4(&DMat4::look_at_rh(DVec3::ZERO, way, up).inverse()).normalize()
}

/// What `names` calls: one thing, or several with commas between them and with
/// `*` for any letters.
pub(crate) fn meant(doc: &Document, names: &str) -> Result<Vec<ObjectId>, String> {
    let one = crate::script::object_called(doc, &Value::Text(names.to_string()));
    if one.is_ok() || !names.contains([',', '*', '?']) {
        return one.map(|id| vec![id]);
    }
    let each = names.split(',').map(|n| Value::Text(n.trim().to_string()));
    crate::script::objects_called(doc, &each.collect::<Vec<_>>())
}

/// The same, to be faced: of several those that show, without what is to be
/// turned to them.
fn faced(doc: &Document, names: &str) -> Result<Vec<ObjectId>, String> {
    let mut found = meant(doc, names)?;
    if found.len() == 1 && !names.contains([',', '*', '?']) {
        return Ok(found);
    }
    let turned = doc.selection.lookup();
    found.retain(|id| doc.is_shown(*id) && !turned.contains(id));
    match found.is_empty() {
        true => Err(format!("there is nothing to see that is called {names:?}")),
        false => Ok(found),
    }
}

/// The box in the world round an object and all that hangs from it; none, for
/// one with no surface anywhere.
pub(super) fn whole_box(doc: &Document, id: ObjectId) -> Option<(DVec3, DVec3)> {
    let all = doc.hierarchy();
    let from = all.iter().position(|(at, _)| *at == id);
    let depth = from.map_or(0, |i| all[i].1);
    let under = from.map_or(&[][..], |i| &all[i + 1..]);
    let under = under.iter().take_while(|(_, d)| *d > depth);
    std::iter::once(id)
        .chain(under.map(|(id, _)| *id))
        .filter_map(|id| doc.object_world_bounds(id))
        .reduce(both)
}

/// The box round two boxes.
pub(super) fn both((lo, hi): (DVec3, DVec3), (l, h): (DVec3, DVec3)) -> (DVec3, DVec3) {
    (lo.min(l), hi.max(h))
}

/// How far from `middle` a camera that looks along `turn`'s −Z has to be for
/// the box to fit its picture, or for one without a vanishing point how wide
/// that has to be.
fn fitted(
    camera: &kreate_scene::Camera,
    turn: DQuat,
    middle: DVec3,
    (lo, hi): (DVec3, DVec3),
) -> f64 {
    let (right, up, way) = (turn * DVec3::X, turn * DVec3::Y, turn * DVec3::NEG_Z);
    let corners = (0..8).map(|i| {
        let of = |bit: usize, axis: usize| {
            if i >> bit & 1 == 0 {
                lo[axis]
            } else {
                hi[axis]
            }
        };
        DVec3::new(of(0, 0), of(1, 1), of(2, 2)) - middle
    });
    let (wide, high) = (
        (camera.fov_x(PICTURE) * 0.5).tan(),
        (camera.fov_y(PICTURE) * 0.5).tan(),
    );
    let needs = corners.map(|c| {
        let (x, y) = (c.dot(right).abs() * AIR, c.dot(up).abs() * AIR);
        match camera.projection {
            Projection::Orthographic => 2.0 * x.max(y * PICTURE),
            _ => (x / wide).max(y / high) - c.dot(way),
        }
    });
    needs.fold(0.0, f64::max)
}

impl Operator for LookAt {
    type Params = LookAtParams;

    fn id() -> &'static str {
        "object.look_at"
    }
    fn label() -> &'static str {
        "Look At"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.selection.is_empty()
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let place = match params.target.trim() {
            "$cursor" => d.cursor,
            _ => DVec3::from_array(params.point),
        };
        let targets = match params.target.trim() {
            "" | "$cursor" => Vec::new(),
            "$active" => d.selection.active.into_iter().collect(),
            names => faced(d, names).map_err(OpError::Failed)?,
        };
        if params.fit && targets.is_empty() {
            return Err(OpError::Failed(
                "`fit` fits the picture to a target: name one".into(),
            ));
        }
        let surfaces = targets.iter().filter_map(|id| whole_box(d, *id));
        // One with no surface is a point: a lamp, an empty.
        let round = surfaces.reduce(both).or_else(|| {
            let at = d.world_transform(*targets.first()?).translation;
            Some((at, at))
        });
        let to = match round {
            Some((lo, hi)) => (lo + hi) * 0.5,
            None => place,
        };
        if !to.is_finite() {
            return Err(OpError::Failed("that is no place to look at".into()));
        }
        // What something hangs from first: turned after it, it would carry
        // the other round again.
        let mut turning = super::object::parents_first(d, &d.selection.objects);
        turning.retain(|id| !targets.contains(id));
        let mut turned = Vec::new();
        for id in turning {
            let d = doc.document();
            let Some(object) = d.object(id) else {
                continue;
            };
            let world = d.world_transform(id);
            let mut eye = world.translation;
            let above = d.above(id);
            let (_, frame, _) = above.to_scale_rotation_translation();
            let way = to - eye;
            let looks = matches!(object.data, ObjectData::Camera(_) | ObjectData::Light(_));
            let mut place = object.transform;
            if looks {
                if way.length() < 1e-9 {
                    continue;
                }
                place.rotation = (frame.inverse() * aimed(eye, to)).normalize();
            } else {
                if way.truncate().length() < 1e-9 {
                    continue;
                }
                let (_, now, _) = world.to_scale_rotation_translation();
                let mut angles = kreate_scene::animation::to_euler(now);
                angles.z = way.x.atan2(-way.y);
                let turn = kreate_scene::animation::from_euler(angles);
                place.rotation = (frame.inverse() * turn).normalize();
            }
            let camera = match object.data {
                ObjectData::Camera(camera) => Some(camera),
                _ => None,
            };
            let mut lens = camera.and_then(|c| d.camera(c)).cloned();
            if let Some(lens) = &mut lens {
                let turn = aimed(eye, to);
                if let (true, Some(round)) = (params.fit, round) {
                    let needs = fitted(lens, turn, to, round);
                    match lens.projection {
                        Projection::Orthographic if needs > 0.0 => lens.ortho_scale = needs,
                        Projection::Orthographic => {}
                        _ => {
                            eye = to - turn * DVec3::NEG_Z * needs.max(2.0 * lens.clip_near);
                            place.translation = above.inverse().transform_point3(eye);
                        }
                    }
                }
                if lens.f_stop.is_some() {
                    lens.focus_distance = (to - eye).length();
                }
            }
            let same =
                place == object.transform && camera.and_then(|c| d.camera(c)) == lens.as_ref();
            if same {
                continue;
            }
            let d = doc.document_mut();
            if let (Some(camera), Some(lens)) = (camera, lens) {
                if let Some(c) = d.camera_mut(camera) {
                    if *c != lens {
                        *c = lens;
                    }
                }
            }
            if let Some(o) = d.object_mut(id) {
                o.transform = place;
                o.keep_angles();
            }
            turned.push(id);
        }
        if turned.is_empty() {
            crate::report::say("nothing to turn: it faces that way, or stands there itself");
            return Ok(OpResult::Cancelled);
        }
        if params.autokey {
            super::anim::key_objects(
                doc.document_mut(),
                &turned,
                params.key_frame,
                super::anim::KEYING_SETS[0],
            );
        }
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::OperatorRegistry;

    fn ran(script: &str) -> Document {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut doc = Document::new();
        let mut h = History::new();
        let done = h.run_script(&r, &mut doc, None, &Context::default(), script);
        for o in &done {
            assert_eq!(o.result, Ok(OpResult::Finished), "{}", o.text);
        }
        doc
    }

    fn called(doc: &Document, name: &str) -> ObjectId {
        doc.objects().find(|(_, o)| o.name == name).unwrap().0
    }

    /// Where the object looks, in the world.
    fn along(doc: &Document, name: &str, axis: DVec3) -> DVec3 {
        let world = doc.world_transform(called(doc, name));
        world.transform_vector3(axis).normalize()
    }

    #[test]
    fn a_camera_faces_its_target_level_and_fits_it() {
        let doc = ran(
            "object.add_primitive(shape=\"cube\", size=2.0, location=(5, 0, 1))\n\
             object.rename(name=\"Box\")\n\
             object.add_camera(location=(5, -40, 9))\n\
             object.look_at(target=\"Box\", fit=True)\n",
        );
        let camera = called(&doc, "Camera");
        let way = along(&doc, "Camera", DVec3::NEG_Z);
        let eye = doc.world_transform(camera).translation;
        let to = DVec3::new(5.0, 0.0, 1.0);
        assert!((to - eye).normalize().dot(way) > 1.0 - 1e-9, "{way}");
        assert!(along(&doc, "Camera", DVec3::X).z.abs() < 1e-9, "level");
        let ObjectData::Camera(id) = doc.object(camera).unwrap().data else {
            panic!("a camera");
        };
        let lens = doc.camera(id).unwrap();
        // Every corner is in the picture, and one is near its edge.
        let turn = doc.object(camera).unwrap().transform.rotation;
        let mut most: f64 = 0.0;
        for i in 0..8 {
            let side = |bit: i32| if i >> bit & 1 == 0 { -1.0 } else { 1.0 };
            let c = to + DVec3::new(side(0), side(1), side(2)) - eye;
            let c = turn.inverse() * c;
            let across = (c.x / -c.z).abs() / (lens.fov_x(PICTURE) * 0.5).tan();
            let up = (c.y / -c.z).abs() / (lens.fov_y(PICTURE) * 0.5).tan();
            most = most.max(across).max(up);
        }
        assert!((0.8..1.0).contains(&most), "{most}");
    }

    /// A picture of several things, or of all there is: what does not show and
    /// what has no surface does not count, nor the camera itself.
    #[test]
    fn a_camera_fits_several_things_and_everything() {
        let scene = "object.add_primitive(shape=\"cube\", size=2.0, location=(-5, 0, 1))\n\
             object.rename(name=\"Left\")\n\
             object.add_primitive(shape=\"cube\", size=2.0, location=(5, 0, 1))\n\
             object.rename(name=\"Right\")\n\
             object.add_primitive(shape=\"cube\", size=2.0, location=(0, 0, 41))\n\
             object.rename(name=\"Far\")\n\
             object.hide()\n\
             object.add_light(kind=\"sun\", location=(0, 0, 90))\n\
             object.add_empty(location=(70, 0, 0))\n\
             object.add_camera(location=(0, -40, 1))\n";
        for (target, middle) in [
            ("Left", -5.0),
            ("Left, Right", 0.0),
            ("*", 0.0),
            ("R*", 5.0),
        ] {
            let doc = ran(&format!(
                "{scene}object.look_at(target=\"{target}\", fit=True)\n"
            ));
            let world = doc.world_transform(called(&doc, "Camera"));
            let way = world.transform_vector3(DVec3::NEG_Z).normalize();
            let to = DVec3::new(middle, 0.0, 1.0);
            let eye = world.translation;
            assert!((to - eye).normalize().dot(way) > 1.0 - 1e-9, "{target}");
            assert!(eye.distance(to) < 40.0, "{target}: {eye}");
        }
        let doc = ran(scene);
        assert!(faced(&doc, "Nobody*").is_err());
        assert!(faced(&doc, "Far*").is_err_and(|e| e.contains("nothing to see")));
    }

    #[test]
    fn a_chair_turns_its_front_and_stays_upright() {
        let doc = ran(
            "object.add_primitive(shape=\"cube\", location=(0, 0, 0.4))\n\
             object.rename(name=\"Table\")\n\
             object.add_primitive(shape=\"cube\", location=(2, 0, 1.0))\n\
             object.rename(name=\"Chair\")\n\
             object.look_at(target=\"Table\")\n",
        );
        let front = along(&doc, "Chair", DVec3::NEG_Y);
        assert!((front - DVec3::NEG_X).length() < 1e-9, "{front}");
        assert!((along(&doc, "Chair", DVec3::Z) - DVec3::Z).length() < 1e-9);
    }

    #[test]
    fn a_lamp_under_a_turned_parent_shines_where_it_is_told() {
        let doc = ran("object.add_empty(location=(1, 2, 0))\n\
             object.rename(name=\"Stand\")\n\
             object.set_transform(rotation=(0.3, 0.2, 1.1))\n\
             object.add_light(kind=\"spot\", location=(3, 1, 4))\n\
             object.parent_one(child=\"Spot\", parent=\"Stand\")\n\
             object.look_at(point=(0, 0, 0))\n");
        let eye = doc.world_transform(called(&doc, "Spot")).translation;
        let way = along(&doc, "Spot", DVec3::NEG_Z);
        assert!((-eye.normalize() - way).length() < 1e-9, "{way}");
    }

    #[test]
    fn those_selected_face_the_active_one_or_the_cursor() {
        let doc = ran("object.add_primitive(shape=\"cube\", location=(4, 0, 0))\n\
             object.rename(name=\"Stage\")\n\
             object.add_primitive(shape=\"cube\", location=(0, 0, 0))\n\
             object.rename(name=\"Chair\")\n\
             object.select(name=\"Stage\", extend=True)\n\
             object.look_at(target=\"$active\")\n");
        assert!((along(&doc, "Chair", DVec3::NEG_Y) - DVec3::X).length() < 1e-9);
        assert!((along(&doc, "Stage", DVec3::NEG_Y) - DVec3::NEG_Y).length() < 1e-9);
        let doc = ran("object.add_primitive(shape=\"cube\", location=(0, 5, 0))\n\
             object.rename(name=\"Chair\")\n\
             object.set_transform(rotation=(0, 0, 1))\n\
             object.look_at(target=\"$cursor\")\n");
        assert!((along(&doc, "Chair", DVec3::NEG_Y) - DVec3::NEG_Y).length() < 1e-9);
    }

    #[test]
    fn it_asks_for_a_target_it_can_find() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut doc = Document::new();
        let script =
            "object.add_camera()\nobject.look_at(target=\"Tabel\")\nobject.look_at(fit=True)";
        let done = History::new().run_script(&r, &mut doc, None, &Context::default(), script);
        let why = |i: usize| done[i].result.clone().unwrap_err().to_string();
        assert!(why(1).contains("no object called \"Tabel\""), "{}", why(1));
        assert!(why(2).contains("name one"), "{}", why(2));
    }
}
