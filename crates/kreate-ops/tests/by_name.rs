//! Lines that say what they are about by its name, as somebody who writes a
//! script knows it: an object, an image, a side, a choice — where the panels
//! and the history give a number that lasts through a renaming.

use kreate_ops::operator::Context;
use kreate_ops::{History, OperatorRegistry};
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{Document, ObjectId};

struct Scene {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    ctx: Context,
}

impl Scene {
    fn new() -> Self {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        Scene {
            registry,
            history: History::new(),
            doc: Document::new(),
            ctx: Context::default(),
        }
    }

    /// Runs lines that must all go through.
    fn run(&mut self, lines: &str) {
        for ran in self
            .history
            .run_script(&self.registry, &mut self.doc, None, &self.ctx, lines)
        {
            assert_eq!(
                ran.result,
                Ok(kreate_ops::operator::OpResult::Finished),
                "{}",
                ran.text
            );
        }
    }

    /// What a line that is wrong is told, and that it changed nothing.
    fn told(&mut self, line: &str) -> String {
        let steps = self.history.entries().len();
        let ran = self
            .history
            .run_script(&self.registry, &mut self.doc, None, &self.ctx, line);
        assert_eq!(self.history.entries().len(), steps, "{line} left a step");
        ran[0].result.as_ref().expect_err(line).to_string()
    }

    fn cube(&mut self, name: &str) -> ObjectId {
        let mesh = self.doc.add_mesh(kreate_mesh::primitives::cube(2.0));
        let id = self
            .doc
            .add_object(Object::new(name, ObjectData::Mesh(mesh)));
        self.doc.selection.clear();
        self.doc.selection.add(id);
        id
    }
}

#[test]
fn a_mate_names_its_two_parts() {
    let mut s = Scene::new();
    let base = s.cube("Base");
    let lid = s.cube("Lid");
    let mate = |target: &str| {
        format!(
            "kreate.ops.object.mate(uid=\"Lid\", target=\"{target}\", from=(0, 0, -1), \
             from_normal=(0, 0, -1), to=(0, 0, 1), to_normal=(0, 0, 1))"
        )
    };
    let told = s.told(&mate("Bace"));
    assert!(told.contains("Bace") && told.contains("Base"), "{told}");
    s.run(&mate("Base"));
    assert_eq!(s.doc.object(lid).unwrap().parent, Some(base));
    s.run("kreate.ops.object.mate_set(uid=\"Lid\", offset=0.5)");
    let lifted = s.doc.world_transform(lid).translation.z;
    assert!((lifted - 2.5).abs() < 1e-9, "{lifted}");
}

#[test]
fn a_joint_to_a_part_that_is_not_there_is_not_one_to_the_world() {
    let mut s = Scene::new();
    s.cube("Base");
    s.cube("Arm");
    let told = s.told("kreate.ops.assembly.joint(uid=\"Arm\", target=\"Baze\", kind=\"revolute\")");
    assert!(told.contains("Base"), "{told}");
    s.run("kreate.ops.assembly.joint(uid=\"Arm\", target=\"Base\", kind=\"revolute\")");
}

#[test]
fn a_material_takes_an_image_by_its_name() {
    let mut s = Scene::new();
    s.cube("Crate");
    let image = s.doc.add_image(kreate_scene::Image::new(
        "Planks",
        4,
        4,
        kreate_scene::PixelFormat::Rgba8,
    ));
    s.run(
        "kreate.ops.material.new()\n\
         kreate.ops.material.set_image(slot=0, uid=\"Planks\")",
    );
    let took = s
        .doc
        .materials()
        .any(|(_, m)| m.base_color_image == Some(image));
    assert!(took, "no material has it");
    let told = s.told("kreate.ops.material.set_image(slot=0, uid=\"Plank\")");
    assert!(told.contains("Planks"), "{told}");
}

/// A door that turns by what a handle does, said the way it is thought.
#[test]
fn a_driver_is_put_together_with_names() {
    let mut s = Scene::new();
    let handle = s.cube("Handle");
    let door = s.cube("Door");
    s.run(
        "kreate.ops.anim.driver_add(target=\"Door/rotation/z\")\n\
         kreate.ops.anim.driver_variable_add(target=\"Door/rotation/z\")\n\
         kreate.ops.anim.driver_variable_set(target=\"Door/rotation/z\", variable=0, name=\"h\", \
         object=\"Handle\", property=\"location\", index=0)\n\
         kreate.ops.anim.driver_expression(target=\"Door/rotation/z\", expression=\"h * 2\")",
    );
    let drivers = &s.doc.object(door).unwrap().drivers;
    assert_eq!(drivers.len(), 1);
    assert_eq!(
        (&*drivers[0].property, drivers[0].index),
        ("rotation_euler", 2)
    );
    let read = drivers[0].variables[0].target;
    assert_eq!(Some(read), s.doc.object_uid(handle));
    // What is wrong with one that says neither.
    let told = s.told("kreate.ops.anim.driver_add(target=\"Door/colour/0\")");
    assert!(told.contains("Door/rotation/z"), "{told}");
}

/// The tools leave which regions to a click; a script that names none means
/// the drawing, holes and all.
#[test]
fn a_drawing_is_extruded_whole_when_no_region_is_picked() {
    let mut s = Scene::new();
    s.run(
        "kreate.ops.sketch.new(plane=\"xy\")\n\
         kreate.ops.sketch.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))\n\
         kreate.ops.sketch.circle(centre=(0.02, 0.01, 0), radius=0.005)\n\
         kreate.ops.feature.extrude(distance=0.01)",
    );
    let (body, _) = s
        .doc
        .objects()
        .find(|(_, o)| !o.features.is_empty())
        .expect("a body");
    let mut cache = kreate_scene::modifier::ModifierCache::new();
    let mesh = cache
        .evaluated(&s.doc, body, &kreate_scene::modifier::EvalCtx::still())
        .expect("its mesh");
    let volume = kreate_mesh::measure::mass_properties(&mesh, |p| p).volume;
    let wanted = (0.04 * 0.02 - std::f64::consts::PI * 0.005f64.powi(2)) * 0.01;
    assert!((volume - wanted).abs() < wanted * 0.01, "{volume} {wanted}");
}

/// `sphere` where the panel says UV Sphere, `subtract` for a difference: what
/// other programs call a thing is taken for it.
#[test]
fn a_choice_is_known_by_its_other_names_too() {
    let s = Scene::new();
    for (line, name, wanted) in [
        (
            "object.add_primitive(shape=\"sphere\")",
            "shape",
            "uv_sphere",
        ),
        ("object.add_primitive(shape=\"box\")", "shape", "cube"),
        (
            "object.boolean(operation=\"subtract\")",
            "operation",
            "difference",
        ),
        ("scene.units_set(length=\"mm\")", "length", "millimetres"),
        ("pose.select_all(action=\"all\")", "action", "select"),
    ] {
        let call = kreate_ops::script::parse_call(&s.registry, &format!("kreate.ops.{line}"))
            .unwrap_or_else(|e| panic!("{line}: {e}"));
        let info = s.registry.get(call.op_id).unwrap();
        let written = info.script_call(&call.params);
        assert!(
            written.contains(&format!("{name}=\"{wanted}\"")),
            "{line}: {written}"
        );
    }
}

/// Where a bone of the active rig begins and ends in the world, as it is
/// posed.
fn ends(doc: &Document, bone: &str) -> (kreate_math::DVec3, kreate_math::DVec3) {
    let rig = doc.selection.active.expect("a rig");
    let (_, armature) = doc.armature_of(rig).expect("a rig");
    let i = armature.bone_index(bone).expect("the bone");
    let frame = doc.posed_bones(rig)[i];
    let along = kreate_math::DVec3::new(0.0, armature.bones[i].length(), 0.0);
    (frame.translation, frame.transform_point3(along))
}

/// A rig in as many lines as it has bones, each named, and a pose said by
/// where things are to be.
#[test]
fn a_rig_is_built_posed_and_keyed_by_the_names_of_its_bones() {
    use kreate_math::DVec3;
    let mut s = Scene::new();
    s.run("kreate.ops.object.add_armature(location=(1, 0, 0), bone=\"Mast\", tail=(0, 0, 3))");
    s.ctx.mode = kreate_ops::Mode::from_tag("edit_armature").expect("a mode");
    // Places are the world's, wherever the rig stands.
    s.run(
        "kreate.ops.armature.bone_add(name=\"Arm\", parent=\"mast\", connected=True, tail=(3, 0, 3))\n\
         kreate.ops.armature.bone_add(name=\"Hook\", parent=\"Arm\", tail=(3, 0, 2))\n\
         kreate.ops.armature.bone_add(name=\"Weight\", parent=\"Mast\", head=(0, 0, 4), tail=(0, 0, 2.5))\n\
         kreate.ops.armature.bone_set(bone=\"weight\", head=(0, 0, 3))",
    );
    let rig = s.doc.selection.active.expect("the rig");
    let (_, armature) = s.doc.armature_of(rig).expect("the rig");
    let bones: Vec<_> = armature
        .bones
        .iter()
        .map(|b| (b.name.as_str(), b.parent, b.connected, b.head.to_array()))
        .collect();
    assert_eq!(
        bones,
        [
            ("Mast", None, false, [0.0, 0.0, 0.0]),
            ("Arm", Some(0), true, [0.0, 0.0, 3.0]),
            ("Hook", Some(1), false, [2.0, 0.0, 3.0]),
            ("Weight", Some(0), false, [-1.0, 0.0, 3.0]),
        ]
    );
    let said =
        s.told("kreate.ops.armature.bone_add(name=\"Jib\", parent=\"Mats\", tail=(0, 0, 9))");
    assert!(said.contains("did you mean Mast"), "{said}");
    assert!(
        said.contains("the bones are Mast, Arm, Hook, Weight"),
        "{said}"
    );
    let said = s.told("kreate.ops.armature.bone_add(name=\"Arm\", tail=(0, 0, 9))");
    assert!(said.contains("already"), "{said}");

    // Posed in any mode, in the world's terms: a parent first, and its child
    // goes along with it.
    s.ctx.mode = kreate_ops::Mode::RESTING;
    s.run("kreate.ops.pose.point_at(bone=\"Arm\", at=(1, 5, 3))");
    let near = |a: DVec3, b: DVec3| assert!(a.distance(b) < 1e-9, "{a} for {b}");
    let (head, tail) = ends(&s.doc, "Arm");
    near(head, DVec3::new(1.0, 0.0, 3.0));
    near(tail, DVec3::new(1.0, 2.0, 3.0));
    s.run("kreate.ops.pose.point_at(bone=\"Hook\", direction=(0, 0, -2))");
    let (head, tail) = ends(&s.doc, "Hook");
    near(head, DVec3::new(1.0, 2.0, 3.0));
    near(tail, DVec3::new(1.0, 2.0, 2.0));
    // Turned about itself, it points where it did.
    s.run("kreate.ops.pose.point_at(bone=\"Hook\", twist=1)");
    let (head, tail) = ends(&s.doc, "Hook");
    near(head, DVec3::new(1.0, 2.0, 3.0));
    near(tail, DVec3::new(1.0, 2.0, 2.0));
    let said = s.told("kreate.ops.pose.point_at(bone=\"Hook\", at=(1, 2, 3))");
    assert!(said.contains("nowhere to point"), "{said}");
    let said = s.told("kreate.ops.pose.set_bone(bone=\"Hok\", rotation=(1, 0, 0))");
    assert!(said.contains("did you mean Hook"), "{said}");

    // Put back by name, and set again.
    s.ctx.mode = kreate_ops::Mode::Pose;
    s.run("kreate.ops.pose.clear_transform(bones=\"arm\")");
    let (_, tail) = ends(&s.doc, "Arm");
    near(tail, DVec3::new(3.0, 0.0, 3.0));
    s.run("kreate.ops.pose.point_at(bone=\"Arm\", at=(1, 5, 3))");

    // And keyed: some, or all.
    let keyed = |s: &Scene| {
        let action = s.doc.object(rig).and_then(|o| o.action);
        let action = action.and_then(|a| s.doc.action(a)).expect("keys");
        let curves = action.curves.iter().map(|c| c.path.property.to_string());
        let mut bones: Vec<_> = curves
            .filter_map(|p| Some(p.split('"').nth(1)?.to_string()))
            .collect();
        bones.dedup();
        bones
    };
    s.run("kreate.ops.anim.keyframe_insert(frame=1, what=\"rotation\", bones=\"H*, arm\")");
    assert_eq!(keyed(&s), ["Arm", "Hook"]);
    s.run("kreate.ops.anim.keyframe_insert(frame=1, what=\"rotation\", bones=\"*\")");
    assert_eq!(keyed(&s), ["Arm", "Hook", "Mast", "Weight"]);
    let said = s.told("kreate.ops.anim.keyframe_insert(frame=1, bones=\"Leg*\")");
    assert!(said.contains("no bone called"), "{said}");
}

/// A tool is put in a hand by the hand's name, and goes where it goes.
#[test]
fn a_thing_is_hung_on_a_bone_by_its_name() {
    use kreate_math::DVec3;
    let mut s = Scene::new();
    let tool = s.cube("Tool");
    s.run(
        "kreate.ops.object.add_armature(bone=\"Arm\", tail=(0, 0, 2))\n\
         kreate.ops.object.rename(name=\"Rig\")\n\
         kreate.ops.object.parent_one(child=\"Tool\", parent=\"Rig\", bone=\"arm\")",
    );
    let o = s.doc.object(tool).unwrap();
    assert_eq!(o.parent_bone.as_deref(), Some("Arm"));
    s.run(
        "kreate.ops.object.select(name=\"Tool\")\n\
         kreate.ops.object.set_transform(location=(0, 0, 2))\n\
         kreate.ops.object.select(name=\"Rig\")\n\
         kreate.ops.pose.point_at(bone=\"Arm\", direction=(1, 0, 0))",
    );
    let at = s.doc.world_transform(tool).translation;
    assert!(at.distance(DVec3::new(2.0, 0.0, 0.0)) < 1e-9, "{at}");
    let said = s.told("kreate.ops.object.parent_one(child=\"Rig\", parent=\"Tool\", bone=\"Arm\")");
    assert!(said.contains("Tool has no bones"), "{said}");
    s.run("kreate.ops.object.parent_one(child=\"Tool\", parent=\"Rig\")");
    assert_eq!(s.doc.object(tool).unwrap().parent_bone, None);
}

/// Whichever of the two is named last, the mesh is bound to the rig.
#[test]
fn a_mesh_and_its_rig_are_named_in_either_order() {
    for order in ["\"Body\", \"Rig\"", "\"Rig\", \"Body\""] {
        let mut s = Scene::new();
        let body = s.cube("Body");
        s.run("kreate.ops.object.add_armature()\nkreate.ops.object.rename(name=\"Rig\")");
        let rig = s.doc.selection.active.expect("the rig");
        let names: Vec<_> = order.split(", ").map(|n| n.trim_matches('"')).collect();
        s.run(&format!(
            "kreate.ops.object.select(name=\"{}\")\n\
             kreate.ops.object.select(name=\"{}\", extend=True)\n\
             kreate.ops.object.bind_armature()",
            names[0], names[1]
        ));
        let o = s.doc.object(body).expect("the body");
        assert_eq!(o.skin, s.doc.object_uid(rig), "{order}");
        assert_eq!(o.parent, Some(rig), "{order}");
    }
}
