//! What an object has besides its shape and its place, as the AI connection
//! tells it: a rig's bones and where they are, shape keys, what drives it,
//! what its keyframes move, what it does in a simulation.
//!
//! Said by the names a script's lines take it by, so that what is read here
//! can be written back. An assistant that is not told what a bone is called
//! can only guess it.

use kreate_math::DVec3;
use kreate_ops::history::in_short;
use kreate_ops::ops::{anim, arch, curve, driver, human, paint, physics, pose};
use kreate_ops::OperatorRegistry;
use kreate_reflect::{OpParams, PropertyMap, PropertyValue, Uid};
use kreate_scene::animation::{parse_bone_path, parse_shape_path};
use kreate_scene::document::Object;
use kreate_scene::robot::RobotPart;
use kreate_scene::{Document, ObjectId};
use serde_json::{json, Map, Value};

/// All that there is of it, each by its own name: nothing for a plain part.
pub fn described(registry: &OperatorRegistry, doc: &Document, id: ObjectId) -> Map<String, Value> {
    let mut all = Map::new();
    let Some(o) = doc.object(id) else {
        return all;
    };
    let mut put = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            all.insert(name.to_string(), value);
        }
    };
    put("bones", bones(doc, id, o));
    put("bone_groups", bone_groups(doc, id));
    put("poses", kept_poses(doc, id));
    put("ik", ik(registry, o));
    put("constraints", constraints(registry, doc, o));
    put("rig", o.skin.and_then(|rig| name_of(doc, rig)));
    put("parent_bone", o.parent_bone.as_ref().map(|b| json!(b)));
    put("vertex_groups", groups(doc, o));
    let keys: Map<_, _> = o
        .shape_keys
        .iter()
        .map(|k| (k.name.clone(), json!(k.value)))
        .collect();
    put("shape_keys", (!keys.is_empty()).then(|| keys.into()));
    put("animation", animation(doc, o));
    put("drivers", drivers(registry, doc, id, o));
    put("follow_path", follow_path(registry, doc, o));
    put("physics", simulated(registry, doc, o));
    put("joint", joint(o));
    put("made_by", made_by(registry, o));
    put("curve", o.curve.as_ref().and_then(|c| curved(registry, c)));
    all
}

fn name_of(doc: &Document, uid: Uid) -> Option<Value> {
    let o = doc.object(doc.object_by_uid(uid)?)?;
    Some(json!(o.name))
}

/// The operator's line for `params`, less what is as it is anyway (and that it
/// is there at all), without the part every line begins with:
/// `rigid_body_set(mass=2)`.
fn line(registry: &OperatorRegistry, id: &str, params: PropertyMap) -> Option<String> {
    let info = registry.get(id)?;
    let mut plain = info.defaults();
    if plain.get("enabled").is_some() {
        plain.set("enabled", PropertyValue::Bool(true));
    }
    let mut said = PropertyMap::new();
    for desc in info.schema.iter().filter(|d| !d.hidden) {
        match params.get(desc.name).map(in_short) {
            Some(value) if plain.get(desc.name) != Some(&value) => {
                said.set(desc.name, value);
            }
            _ => {}
        }
    }
    let call = info.script_call(&said);
    Some(call.split_once("kreate.ops.")?.1.split_once('.')?.1.into())
}

fn lines(all: Vec<Option<String>>) -> Option<Value> {
    let all: Vec<String> = all.into_iter().flatten().collect();
    (!all.is_empty()).then(|| json!(all))
}

/// Every bone with its two ends in the world: at rest, and where the pose has
/// put them when that is somewhere else.
fn bones(doc: &Document, id: ObjectId, o: &Object) -> Option<Value> {
    let (_, armature) = doc.armature_of(id)?;
    let world = doc.world_transform(id);
    let posed = doc.posed_bones(id);
    let all = armature.bones.iter().zip(&posed).map(|(bone, posed)| {
        let rest = [bone.head, bone.tail].map(|p| world.transform_point3(p));
        let mut said = json!({
            "name": bone.name,
            "head": rest[0].to_array(),
            "tail": rest[1].to_array(),
        });
        if let Some(parent) = bone.parent.and_then(|p| armature.bones.get(p)) {
            said["parent"] = json!(parent.name);
            if bone.connected {
                said["connected"] = json!(true);
            }
        }
        if !bone.deform {
            said["deform"] = json!(false);
        }
        if !bone.group.is_empty() {
            said["group"] = json!(bone.group);
        }
        let now = [DVec3::ZERO, DVec3::Y * bone.length()].map(|p| posed.transform_point3(p));
        let moved = |i: usize| now[i].distance(rest[i]) > bone.length() * 1e-6;
        if moved(0) || moved(1) {
            said["posed_head"] = json!(now[0].to_array());
            said["posed_tail"] = json!(now[1].to_array());
        }
        let own = o.pose.transform(&bone.name);
        let turned = kreate_scene::animation::to_euler(own.rotation);
        if turned.length() > 1e-9 {
            said["rotation_degrees"] = json!(turned.to_array().map(f64::to_degrees));
        }
        if own.translation != DVec3::ZERO {
            said["location"] = json!(own.translation.to_array());
        }
        if own.scale != DVec3::ONE {
            said["scale"] = json!(own.scale.to_array());
        }
        said
    });
    Some(all.collect::<Vec<_>>().into())
}

/// The groups its bones are in: `armature.group_set` and
/// `pose.select_group` take their names.
fn bone_groups(doc: &Document, id: ObjectId) -> Option<Value> {
    let (_, armature) = doc.armature_of(id)?;
    let of =
        |g: &kreate_scene::armature::BoneGroup| json!({ "name": g.name, "visible": g.visible });
    let all: Vec<Value> = armature.groups.iter().map(of).collect();
    (!all.is_empty()).then(|| json!(all))
}

/// The poses kept for it, by the names `pose.library_apply` takes.
fn kept_poses(doc: &Document, id: ObjectId) -> Option<Value> {
    let (_, armature) = doc.armature_of(id)?;
    let all: Vec<&str> = armature.poses.iter().map(|p| p.name.as_str()).collect();
    (!all.is_empty()).then(|| json!(all))
}

/// The IK of its pose, each as the line that adds it.
fn ik(registry: &OperatorRegistry, o: &Object) -> Option<Value> {
    let one = |ik: &kreate_scene::armature::IkConstraint| {
        let params = pose::IkParams {
            bone: ik.bone.clone(),
            target: ik.target.clone(),
            chain: ik.chain,
            enabled: ik.enabled,
            pole: ik.pole.clone(),
            influence: ik.influence,
            ..Default::default()
        };
        line(registry, "pose.ik_add", params.to_map())
    };
    lines(o.pose.ik.iter().map(one).collect())
}

/// Its bones' constraints, each as the line that adds it.
fn constraints(registry: &OperatorRegistry, doc: &Document, o: &Object) -> Option<Value> {
    let one = |(i, c): (usize, &kreate_scene::armature::BoneConstraint)| {
        let mut params = pose::constraint_params(i, c);
        // By the name a person knows it by.
        if let Some(target) = c.target_object.and_then(|t| doc.object_by_uid(t)) {
            params.target_object = doc.object(target)?.name.clone();
        }
        line(registry, "pose.constraint_add", params.to_map())
    };
    lines(o.pose.constraints.iter().enumerate().map(one).collect())
}

/// The vertex groups that are not the bones' of its own rig: those everybody
/// expects.
fn groups(doc: &Document, o: &Object) -> Option<Value> {
    let rig = o.skin.and_then(|rig| doc.object_by_uid(rig));
    let rig = rig.and_then(|rig| doc.armature_of(rig));
    let is_bone = |name: &str| rig.is_some_and(|(_, a)| a.bone_index(name).is_some());
    let mut names = paint::groups(doc, o.mesh()?);
    names.retain(|name| !is_bone(name));
    (!names.is_empty()).then(|| json!(names))
}

/// From when to when it is animated, and what of it.
fn animation(doc: &Document, o: &Object) -> Option<Value> {
    let action = o.action.and_then(|a| doc.action(a));
    if action.is_none() && o.nla.is_empty() {
        return None;
    }
    let mut said = Map::new();
    if let Some(action) = action {
        let keys = action.curves.iter().flat_map(|c| &c.keys).map(|k| k.frame);
        let (from, to) = keys.fold((f64::MAX, f64::MIN), |(a, b), f| (a.min(f), b.max(f)));
        if from <= to {
            said.insert("from".into(), json!(from));
            said.insert("to".into(), json!(to));
        }
        let (mut own, mut bones, mut shapes) = (Vec::new(), Vec::new(), Vec::new());
        for curve in &action.curves {
            let path = curve.path.property.as_ref();
            let (list, name) = match (parse_bone_path(path), parse_shape_path(path)) {
                (Some((bone, _)), _) => (&mut bones, bone),
                (_, Some(shape)) => (&mut shapes, shape),
                _ => (&mut own, path),
            };
            if !list.contains(&name) {
                list.push(name);
            }
        }
        for (what, names) in [("keyed", own), ("bones", bones), ("shape_keys", shapes)] {
            if !names.is_empty() {
                said.insert(what.into(), json!(names));
            }
        }
    }
    if !o.nla.is_empty() {
        let strips: Vec<_> = o.nla.iter().map(|s| &s.name).collect();
        said.insert("nla_strips".into(), json!(strips));
    }
    Some(said.into())
}

/// What is worked out from something else, each as the line of `anim.driver_add`
/// that makes it so, and why it gives nothing when it does not.
fn drivers(registry: &OperatorRegistry, doc: &Document, id: ObjectId, o: &Object) -> Option<Value> {
    let place = |of: &str, property: &str, index: u8| {
        let of = anim::target_name(of);
        let property = property.strip_suffix("_euler").unwrap_or(property);
        if property.starts_with("shape:") {
            return format!("{of}/{property}");
        }
        let axis = ["x", "y", "z"].get(usize::from(index)).unwrap_or(&"0");
        // A bone's is kept as `bone:Arm.rotation_euler`.
        let bone = property.strip_prefix("bone:");
        match bone.and_then(|b| b.rsplit_once('.')) {
            Some((bone, property)) => {
                format!("{of}/{}/{property}/{axis}", anim::target_name(bone))
            }
            None => format!("{of}/{property}/{axis}"),
        }
    };
    let name = |uid: Uid| {
        let o = doc.object_by_uid(uid).and_then(|id| doc.object(id));
        o.map_or("?", |o| o.name.as_str())
    };
    let all = o.drivers.iter().enumerate().map(|(i, d)| {
        let reads = d.variables.iter().map(|v| {
            let from = place(name(v.target), &v.property, v.index);
            format!("{} = {from}", v.name)
        });
        let params = driver::AddDriverParams {
            target: place(&o.name, &d.property, d.index),
            expression: d.expression.clone(),
            variables: reads.collect::<Vec<_>>().join(", "),
        };
        let said = line(registry, "anim.driver_add", params.to_map())?;
        Some(match doc.evaluate_driver(id, i) {
            Ok(_) => said,
            Err(why) => format!("{said} - gives nothing: {why}"),
        })
    });
    lines(all.collect())
}

fn follow_path(registry: &OperatorRegistry, doc: &Document, o: &Object) -> Option<Value> {
    let params = curve::follow_params(doc, o.path.as_ref()?);
    line(registry, "object.follow_path_set", params.to_map()).map(|l| json!(l))
}

/// What it is in a simulation, each as the line that makes it that.
fn simulated(registry: &OperatorRegistry, doc: &Document, o: &Object) -> Option<Value> {
    let p = &o.physics;
    let mut all = Vec::new();
    if let Some(body) = &p.rigid {
        let params = physics::rigid_params(Some(body)).to_map();
        all.push(line(registry, "physics.rigid_body_set", params));
    }
    if let Some(c) = &p.collision {
        let params = physics::collision_params(Some(c)).to_map();
        all.push(line(registry, "physics.collision_set", params));
    }
    if let Some(soft) = &p.soft {
        let params = physics::soft_params(Some(soft)).to_map();
        all.push(line(registry, "physics.soft_set", params));
    }
    if let Some(fluid) = &p.fluid {
        let params = physics::fluid_params(Some(fluid)).to_map();
        all.push(line(registry, "physics.fluid_set", params));
    }
    if let Some(robot) = &p.robot {
        let params = physics::robot_params(Some(robot)).to_map();
        all.push(line(registry, "physics.robot_set", params));
    }
    for (i, particles) in p.particles.iter().enumerate() {
        let params = physics::particle_params(doc, i as u32, particles).to_map();
        all.push(line(registry, "physics.particles_set", params));
    }
    lines(all)
}

/// A curve's settings as the line that sets them, and what it runs through.
fn curved(registry: &OperatorRegistry, c: &kreate_scene::curve::Curve) -> Option<Value> {
    let set = line(registry, "curve.set", curve::curve_params(c).to_map())?;
    let runs = c.splines.iter().map(|s| {
        let (kind, points) = (format!("{:?}", s.kind).to_lowercase(), s.points.len());
        let closed = if s.closed { ", closed" } else { "" };
        format!("{kind} of {points} points{closed}")
    });
    let runs: Vec<String> = runs.collect();
    Some(json!(format!("curve.{set}: {}", runs.join("; "))))
}

/// How a joint moves, and where it stands: what `robot.set_joint` and
/// `robot.joint_properties` set.
fn joint(o: &Object) -> Option<Value> {
    let Some(RobotPart::Joint(j)) = &o.robot else {
        return None;
    };
    let mut said = json!({ "kind": j.kind.tag() });
    if j.kind.moves() {
        said["position"] = json!(j.position_of(&o.transform));
    }
    if j.kind.limited() {
        said["lower"] = json!(j.lower);
        said["upper"] = json!(j.upper);
    }
    if let Some(m) = &j.mimic {
        said["follows"] = json!(m.joint);
    }
    for (name, value) in [
        ("effort", j.effort),
        ("velocity", j.velocity),
        ("damping", j.damping),
        ("friction", j.friction),
    ] {
        if value != 0.0 {
            said[name] = json!(value);
        }
    }
    if j.loose {
        said["loose"] = json!(true);
    }
    Some(said)
}

/// The line that made a wall, a door or a stair, for `object.arch_set` to
/// make it again from, changed; or a person, for `object.human_set`.
fn made_by(registry: &OperatorRegistry, o: &Object) -> Option<Value> {
    let made = o.generator.as_deref()?;
    let (op_id, params) = match arch::read_line(made) {
        Ok(call) => (call.op_id, call.params),
        Err(_) => ("object.add_human", human::read_line(made).ok()?.to_map()),
    };
    let line = line(registry, op_id, params)?;
    Some(json!(format!("object.{line}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_ops::{Context, History, Mode, OpResult};

    struct Scene {
        registry: OperatorRegistry,
        history: History,
        doc: Document,
    }

    impl Scene {
        fn new() -> Self {
            let mut registry = OperatorRegistry::new();
            kreate_ops::register_builtin(&mut registry);
            Scene {
                registry,
                history: History::new(),
                doc: Document::new(),
            }
        }

        fn run(&mut self, mode: &str, lines: &str) {
            let ctx = Context {
                mode: Mode::from_tag(mode).expect("a mode"),
            };
            let (r, d) = (&self.registry, &mut self.doc);
            for ran in self.history.run_script(r, d, None, &ctx, lines) {
                assert_eq!(ran.result, Ok(OpResult::Finished), "{}", ran.text);
            }
        }

        fn of(&self, name: &str) -> Value {
            let (id, _) = self.doc.objects().find(|(_, o)| o.name == name).unwrap();
            described(&self.registry, &self.doc, id).into()
        }
    }

    /// A rig says what its bones are called and where they are, at rest and
    /// posed, so that the next line can be about one of them.
    #[test]
    fn a_rig_tells_its_bones_and_how_they_are_posed() {
        let mut s = Scene::new();
        s.run(
            "object",
            "kreate.ops.object.add_primitive()
kreate.ops.object.add_armature(location=(1, 0, 0), bone=\"Mast\", tail=(0, 0, 3))
kreate.ops.object.rename(name=\"Crane\")",
        );
        assert_eq!(s.of("Cube"), json!({}), "a plain part has none of it");
        s.run(
            "edit_armature",
            "kreate.ops.armature.bone_add(name=\"Arm\", parent=\"Mast\", connected=True, tail=(3, 0, 3))
kreate.ops.armature.bone_add(name=\"Goal\", head=(0, 2, 3), tail=(0, 3, 3))",
        );
        let at_rest = s.of("Crane")["bones"].clone();
        assert_eq!(
            at_rest[1],
            json!({ "name": "Arm", "parent": "Mast", "connected": true,
                "head": [1.0, 0.0, 3.0], "tail": [3.0, 0.0, 3.0] })
        );
        s.run(
            "pose",
            "kreate.ops.pose.point_at(bone=\"Arm\", direction=(0, 1, 0))",
        );
        let posed = &s.of("Crane")["bones"];
        assert_eq!(posed[0], at_rest[0], "not touched");
        assert_eq!(posed[1]["head"], at_rest[1]["head"], "its rest is kept");
        let tail: Vec<f64> = serde_json::from_value(posed[1]["posed_tail"].clone()).unwrap();
        assert!(DVec3::from_slice(&tail).distance(DVec3::new(1.0, 2.0, 3.0)) < 1e-9);
        assert!(posed[1]["rotation_degrees"].is_array());
        s.run(
            "pose",
            "kreate.ops.pose.clear_transform(bones=\"*\")
kreate.ops.pose.ik_add(bone=\"Arm\", target=\"Goal\", chain=1)
kreate.ops.pose.constraint_add(bone=\"Mast\", kind=\"limit_rotation\", min=(0, -90, 0), max=(0, 90, 0))",
        );
        let rig = s.of("Crane");
        assert_eq!(
            rig["ik"],
            json!(["ik_add(bone=\"Arm\", target=\"Goal\", chain=1)"])
        );
        assert!(rig.get("poses").is_none() && rig.get("bone_groups").is_none());
        s.run(
            "pose",
            "kreate.ops.pose.library_add(name=\"Stand\")
kreate.ops.armature.group_add(name=\"Reach\", bones=\"Arm\")",
        );
        let kept = s.of("Crane");
        assert_eq!(kept["poses"], json!(["Stand"]));
        let groups = json!([{ "name": "Reach", "visible": true }]);
        assert_eq!(kept["bone_groups"], groups);
        assert_eq!(kept["bones"][1]["group"], "Reach");
        let limit = rig["constraints"][0].as_str().unwrap();
        assert!(limit.starts_with("constraint_add(bone=\"Mast\", kind=\"limit_rotation\""));
    }

    /// A curve is told as one, with what sets how it is shown.
    #[test]
    fn a_curve_tells_what_it_runs_through() {
        let mut s = Scene::new();
        s.run(
            "object",
            "kreate.ops.object.add_curve(points=[0, 0, 0, 1, 0, 0, 1, 1, 0], closed=True)
kreate.ops.object.rename(name=\"Rail\")
kreate.ops.curve.set(bevel_depth=0.02)",
        );
        assert_eq!(
            s.of("Rail"),
            json!({ "curve": "curve.set(bevel_depth=0.02): bezier of 3 points, closed" })
        );
    }

    /// Shape keys, groups, keyframes, drivers, a path and a simulation, each
    /// in the words a line sets it with.
    #[test]
    fn what_moves_a_thing_is_told_in_the_words_that_set_it() {
        let mut s = Scene::new();
        s.run(
            "object",
            "kreate.ops.object.add_primitive()
kreate.ops.object.rename(name=\"Dial\")
kreate.ops.object.add_primitive()
kreate.ops.object.rename(name=\"Face\")
kreate.ops.object.shape_key_add(name=\"Basis\")
kreate.ops.object.shape_key_add(name=\"Smile\")
kreate.ops.object.shape_key_set(name=\"Smile\", value=0.25)
kreate.ops.object.vertex_group_add(name=\"Pinned\")
kreate.ops.anim.keyframe_insert(frame=1, what=\"location\")
kreate.ops.anim.keyframe_insert(frame=24, what=\"location\")
kreate.ops.anim.driver_add(target=\"Face/rotation/z\", expression=\"turn * 2\", variables=\"turn = Dial/rotation/y\")
kreate.ops.anim.driver_add(target=\"Face/shape:Smile\", expression=\"grin\")
kreate.ops.physics.rigid_body_set(mass=2.5)",
        );
        let face = s.of("Face");
        assert_eq!(face["shape_keys"]["Smile"], 0.25);
        assert_eq!(face["vertex_groups"], json!(["Pinned"]));
        assert_eq!(
            face["animation"],
            json!({ "from": 1.0, "to": 24.0, "keyed": ["location"] })
        );
        let drivers = face["drivers"].as_array().unwrap();
        assert_eq!(
            drivers[0],
            "driver_add(target=\"Face/rotation/z\", expression=\"turn * 2\", \
             variables=\"turn = Dial/rotation/y\")"
        );
        let told = drivers[1].as_str().unwrap();
        let of_the_smile = "driver_add(target=\"Face/shape:Smile\", expression=\"grin\") - ";
        assert!(told.starts_with(of_the_smile), "{told}");
        assert_eq!(face["physics"], json!(["rigid_body_set(mass=2.5)"]));
        assert!(face.get("rig").is_none());
    }

    /// What a wall or a door was made with is a line for `arch_set`: only
    /// what it does not have anyway, and it makes the same thing again.
    #[test]
    fn an_element_tells_the_line_that_made_it() {
        let mut s = Scene::new();
        s.run(
            "object",
            "kreate.ops.object.add_door(width=1.1, location=(3, 0, 0))",
        );
        let name = {
            let id = s.doc.selection.active.unwrap();
            s.doc.object(id).unwrap().name.clone()
        };
        let made_by = s.of(&name)["made_by"].as_str().unwrap().to_string();
        assert_eq!(made_by, "object.add_door(width=1.1)");
        let call = json!(made_by.replace("1.1", "0.8"));
        s.run(
            "object",
            &format!("kreate.ops.object.arch_set(call={call})"),
        );
        assert_eq!(s.of(&name)["made_by"], "object.add_door(width=0.8)");

        s.run(
            "object",
            "kreate.ops.object.add_human(age=60, location=(6, 0, 0))",
        );
        assert_eq!(s.of("Person")["made_by"], "object.add_human(age=60.0)");
        s.run(
            "object",
            "kreate.ops.object.human_set(\
             call=\"object.add_human(age=8, nose_width=0.5)\")",
        );
        let made_by = s.of("Person")["made_by"].as_str().unwrap().to_string();
        assert_eq!(made_by, "object.add_human(age=8.0, nose_width=0.5)");
    }
}
