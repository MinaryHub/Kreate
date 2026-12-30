//! What an animator does with keys and a rig, by the operators.

use kreate_math::DVec3;
use kreate_ops::{Context, History, Mode, OpResult, OperatorRegistry};
use kreate_scene::animation::{self, Interpolation};
use kreate_scene::armature::{Armature, Bone};
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{Camera, Document, ObjectId};

fn run_in(doc: &mut Document, mode: Mode, line: &str) -> Result<OpResult, String> {
    let mut r = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut r);
    let mut call = kreate_ops::script::parse_call(&r, line).map_err(|e| e.to_string())?;
    let ctx = Context { mode };
    // As the application does: what a line leaves out stays as it is.
    if let Some(info) = r.get(call.op_id).filter(|info| info.keeps) {
        info.fill_from_current(&ctx, doc, &mut call.params);
    }
    History::new()
        .dispatch(&r, doc, &ctx, call.op_id, &call.params)
        .map_err(|e| e.to_string())
}

/// Runs a line that is to change something.
fn run(doc: &mut Document, line: &str) {
    let done = run_in(doc, Mode::Pose, line).unwrap_or_else(|why| panic!("{line}: {why}"));
    assert_eq!(done, OpResult::Finished, "{line}");
}

/// A body with two arms of two bones, rolled each its own way, and a tail of
/// three.
fn body() -> (Document, ObjectId) {
    let mut a = Armature::new("Body");
    a.bones.clear();
    let mut add = |name: &str, parent, head: [f64; 3], tail: [f64; 3], roll| {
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
        let shoulder = [0.2 * x, 0.0, 1.0];
        let elbow = [0.6 * x, 0.0, 0.9];
        let arm = add(&format!("Arm{side}"), Some(spine), shoulder, elbow, roll);
        let hand = [1.0 * x, 0.1, 0.9];
        add(&format!("Fore{side}"), Some(arm), elbow, hand, roll * 2.0);
    }
    let mut last = spine;
    for i in 0..3 {
        let y = -0.3 * f64::from(i);
        let (head, tail) = ([0.0, y, 0.2], [0.0, y - 0.3, 0.2]);
        last = add(&format!("Tail{}", i + 1), Some(last), head, tail, 0.0);
    }
    let mut doc = Document::new();
    let data = doc.add_armature(a);
    let id = doc.add_object(Object::new("Body", ObjectData::Armature(data)));
    doc.selection.clear();
    doc.selection.add(id);
    (doc, id)
}

fn select(doc: &mut Document, id: ObjectId, bones: &[&str]) {
    let pose = &mut doc.object_mut(id).unwrap().pose;
    for bone in &mut pose.bones {
        bone.selected = false;
    }
    for bone in bones {
        pose.entry(bone).selected = true;
    }
    pose.active = bones.first().map(|b| b.to_string());
}

fn tip(doc: &Document, id: ObjectId, bone: &str) -> DVec3 {
    let (_, a) = doc.armature_of(id).unwrap();
    let i = a.bone_index(bone).unwrap();
    doc.posed_bones(id)[i].transform_point3(DVec3::Y * a.bones[i].length())
}

fn curves<'a>(doc: &'a Document, id: ObjectId, path: &str) -> Vec<&'a animation::FCurve> {
    let action = doc.object(id).and_then(|o| doc.action(o.action?));
    let curves = action.map(|a| a.curves.iter());
    curves
        .into_iter()
        .flatten()
        .filter(|c| *c.path.property == *path)
        .collect()
}

#[test]
fn a_lens_is_keyed_and_zooms() {
    let mut doc = Document::new();
    let camera = doc.add_camera(Camera::default());
    let id = doc.add_object(Object::new("Shot", ObjectData::Camera(camera)));
    doc.selection.clear();
    doc.selection.add(id);
    run(
        &mut doc,
        "anim.keys_set(target=\"Shot/focal_length_mm\", frames=[1, 25], values=[35, 85mm], interpolation=\"linear\")",
    );
    doc.animate(13.0);
    assert!((doc.camera(camera).unwrap().focal_length_mm - 60.0).abs() < 1e-9);
    // The diamond beside the field: one that is there goes, one that is not
    // comes.
    run(
        &mut doc,
        "anim.keyframe_insert_property(datablock=\"camera\", property=\"focus_distance\", frame=13)",
    );
    let action = doc.camera(camera).unwrap().action.unwrap();
    assert_eq!(doc.action(action).unwrap().curves.len(), 2);
    assert!(kreate_ops::ops::anim::shown_actions(&doc).contains(&action));
    run(
        &mut doc,
        "anim.keyframe_delete_property(datablock=\"camera\", property=\"focus_distance\", frame=13)",
    );
    assert_eq!(doc.action(action).unwrap().curves.len(), 1);
    // The dope sheet moves it as it does any key.
    run(&mut doc, "anim.keys_move(offset=10)");
    let keys = &doc.action(action).unwrap().curves[0].keys;
    assert_eq!((keys[0].frame, keys[1].frame), (11.0, 35.0));
}

#[test]
fn a_hand_lets_go_of_its_target_by_keys() {
    let (mut doc, id) = body();
    run(
        &mut doc,
        "pose.ik_add(bone=\"Fore.L\", target=\"Tail1\", chain=2)",
    );
    let held = tip(&doc, id, "Fore.L");
    run(
        &mut doc,
        "anim.keys_set(target=\"Body/Fore.L/ik/influence\", frames=[1, 21], values=[1, 0])",
    );
    doc.animate(21.0);
    let free = tip(&doc, id, "Fore.L");
    assert!(free.distance(DVec3::new(1.0, 0.1, 0.9)) < 1e-9, "{free}");
    doc.animate(1.0);
    assert!(tip(&doc, id, "Fore.L").distance(held) < 1e-9);
    // With the record button on, moving the slider keys it, and only it.
    run(
        &mut doc,
        "pose.ik_set(bone=\"Fore.L\", influence=0.5, autokey=True, key_frame=11)",
    );
    let path = animation::rig_path(
        "Fore.L",
        animation::parse_rig("ik.influence").unwrap().0,
        "influence",
    );
    assert_eq!(curves(&doc, id, &path)[0].keys.len(), 3);
    run(
        &mut doc,
        "pose.ik_set(bone=\"Fore.L\", enabled=False, autokey=True, key_frame=11)",
    );
    let path = path.replace("influence", "enabled");
    let key = curves(&doc, id, &path)[0].keys[0];
    assert_eq!(
        (key.value, key.interpolation),
        (0.0, Interpolation::Constant)
    );
    // Gone with what it was of.
    run(&mut doc, "pose.ik_remove(bone=\"Fore.L\")");
    let action = doc.action(doc.object(id).unwrap().action.unwrap()).unwrap();
    assert!(action.curves.is_empty(), "{:?}", action.curves);
}

#[test]
fn a_constraints_keys_stay_with_it_when_another_goes() {
    let (mut doc, id) = body();
    for kind in ["copy_location", "copy_rotation", "limit_rotation"] {
        run(
            &mut doc,
            &format!("pose.constraint_add(bone=\"Arm.L\", kind=\"{kind}\", target=\"Tail1\")"),
        );
    }
    for (what, value) in [
        ("copy_location", 0.1),
        ("copy_rotation", 0.2),
        ("constraints[2]", 0.3),
    ] {
        run(
            &mut doc,
            &format!(
                "anim.keys_set(target=\"Body/Arm.L/{what}/influence\", frames=[1], values=[{value}])"
            ),
        );
    }
    run(&mut doc, "pose.constraint_remove(index=1)");
    let paths = ["constraints[0].influence", "constraints[1].influence"];
    let values = paths.map(|what| {
        let path = animation::bone_path("Arm.L", what);
        curves(&doc, id, &path)[0].keys[0].value
    });
    assert_eq!(values, [0.1, 0.3]);
    let past = animation::bone_path("Arm.L", "constraints[2].influence");
    assert!(curves(&doc, id, &past).is_empty());
    let why = run_in(
        &mut doc,
        Mode::Object,
        "anim.keys_set(target=\"Body/Arm.L/ik/influence\", frames=[1], values=[1])",
    );
    let why = why.unwrap_err();
    assert!(why.contains("copy_location, limit_rotation"), "{why}");
}

#[test]
fn the_keys_of_bones_that_are_not_shown_are_left_alone() {
    let (mut doc, id) = body();
    run(&mut doc, "anim.keyframe_insert(frame=1, bones=\"*\")");
    run(&mut doc, "anim.keyframe_insert(frame=11, bones=\"*\")");
    select(&mut doc, id, &["Arm.L"]);
    run(&mut doc, "anim.keys_move(offset=5, only_selected=True)");
    let frames = |doc: &Document, bone: &str| -> Vec<f64> {
        let path = animation::bone_path(bone, "location");
        curves(doc, id, &path)[0]
            .keys
            .iter()
            .map(|k| k.frame)
            .collect()
    };
    assert_eq!(frames(&doc, "Arm.L"), [6.0, 16.0]);
    assert_eq!(frames(&doc, "Arm.R"), [1.0, 11.0]);
    // The curves are where they were among the others.
    let order: Vec<String> = {
        let action = doc.action(doc.object(id).unwrap().action.unwrap()).unwrap();
        action
            .curves
            .iter()
            .map(|c| c.path.property.to_string())
            .collect()
    };
    let of = |bone: &str| order.iter().position(|p| p.contains(bone)).unwrap();
    assert!(of("Spine") < of("Arm.L") && of("Arm.L") < of("Fore.L"));
    // Twice as slow about the first of them; the others stay as well.
    run(
        &mut doc,
        "anim.keys_scale(frame=6, time=2, only_selected=True)",
    );
    assert_eq!(frames(&doc, "Arm.L"), [6.0, 26.0]);
    assert_eq!(frames(&doc, "Arm.R"), [1.0, 11.0]);
    run(&mut doc, "anim.keys_delete(only_selected=True)");
    let gone = animation::bone_path("Arm.L", "location");
    assert!(curves(&doc, id, &gone).is_empty());
    assert_eq!(frames(&doc, "Arm.R"), [1.0, 11.0]);
}

/// An arm that swings, keyed at three frames.
fn swinging() -> (Document, ObjectId) {
    let (mut doc, id) = body();
    for (frame, angles, at) in [
        (1, "0.2, 0.1, -0.4", "0.0, 0.0, 0.0"),
        (9, "-0.5, 0.6, 0.3", "0.02, 0.01, 0.0"),
        (17, "0.9, -0.2, 0.5", "0.0, 0.03, -0.01"),
    ] {
        for bone in ["Arm.L", "Fore.L"] {
            run(
                &mut doc,
                &format!(
                    "pose.set_bone(bone=\"{bone}\", rotation=({angles}), location=({at}), autokey=True, key_frame={frame})"
                ),
            );
        }
    }
    (doc, id)
}

#[test]
fn copied_keys_go_where_the_timeline_is_and_on_the_other_side() {
    let (mut doc, id) = swinging();
    // A key just made is selected.
    let (text, count) = kreate_ops::ops::keys_copy::copied(&doc, false).unwrap();
    // Two bones, seven curves each, three keys; at the first neither was
    // moved from its place, which is not keyed then.
    assert_eq!(count, 2 * (7 * 3 - 3));
    let data = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    run(
        &mut doc,
        &format!("anim.keys_paste(data=\"{data}\", frame=101, mirrored=True)"),
    );
    // The other arm does at 101 what this one did at 1, as in a mirror; at
    // the keys, and near enough in between where the two are rolled each its
    // own way and their curves are not the same numbers.
    for (frame, off) in [
        (1.0, 1e-9),
        (9.0, 1e-9),
        (17.0, 1e-9),
        (5.0, 0.03),
        (13.0, 0.03),
    ] {
        doc.animate(frame);
        let was = ["Arm.L", "Fore.L"].map(|b| tip(&doc, id, b));
        doc.animate(frame + 100.0);
        let is = ["Arm.R", "Fore.R"].map(|b| tip(&doc, id, b));
        for (was, is) in was.iter().zip(&is) {
            let want = DVec3::new(-was.x, was.y, was.z);
            assert!(is.distance(want) < off, "{frame}: {is} for {want}");
        }
    }
    // Only what was pasted is selected: a place mirrored has all three.
    let (_, again) = kreate_ops::ops::keys_copy::copied(&doc, false).unwrap();
    assert_eq!(again, count);
    let why = run_in(
        &mut doc,
        Mode::Pose,
        "anim.keys_paste(data=\"hello\", frame=1)",
    );
    assert!(why.unwrap_err().contains("not copied keys"));
}

#[test]
fn keys_of_one_thing_go_on_every_thing_that_is_selected() {
    let mut doc = Document::new();
    let ids: Vec<ObjectId> = ["A", "B", "C"]
        .map(|n| doc.add_object(Object::new(n, ObjectData::Empty)))
        .to_vec();
    run(
        &mut doc,
        "anim.keys_set(target=\"A/location/z\", frames=[1, 5], values=[0, 2], interpolation=\"linear\", extrapolation=\"cyclic\")",
    );
    doc.selection.clear();
    doc.selection.add(ids[0]);
    run_in(
        &mut doc,
        Mode::Object,
        "anim.keys_select_all(action=\"select\")",
    )
    .unwrap();
    run_in(
        &mut doc,
        Mode::Object,
        "anim.keys_interpolation(interpolation=\"back\", easing=\"in_out\")",
    )
    .unwrap();
    let (data, _) = kreate_ops::ops::keys_copy::copied(&doc, true).unwrap();
    let data = data.replace('\n', "\\n");
    doc.selection.clear();
    doc.selection.add(ids[1]);
    doc.selection.add(ids[2]);
    run_in(
        &mut doc,
        Mode::Object,
        &format!("anim.keys_paste(data=\"{data}\", frame=11)"),
    )
    .unwrap();
    for id in &ids[1..] {
        let curve = curves(&doc, *id, "location")[0];
        assert_eq!(curve.extrapolation, animation::Extrapolation::Cyclic);
        assert_eq!((curve.keys[0].frame, curve.keys[1].frame), (11.0, 15.0));
        assert_eq!(curve.keys[0].interpolation, Interpolation::Back);
        assert_eq!(curve.keys[0].easing, animation::Easing::InOut);
    }
    // In place of what is there: at every other frame between.
    run(
        &mut doc,
        "anim.keys_set(target=\"B/location/z\", frames=[12, 30], values=[7, 7], keep=True)",
    );
    run_in(
        &mut doc,
        Mode::Object,
        &format!("anim.keys_paste(data=\"{data}\", frame=11, replace=True)"),
    )
    .unwrap();
    let frames: Vec<f64> = curves(&doc, ids[1], "location")[0]
        .keys
        .iter()
        .map(|k| k.frame)
        .collect();
    assert_eq!(frames, [11.0, 15.0, 30.0]);
}

#[test]
fn a_breakdown_favours_the_key_it_is_told_to() {
    let (mut doc, id) = swinging();
    let turn = |doc: &Document| doc.object(id).unwrap().pose.transform("Arm.L").rotation;
    doc.animate(9.0);
    let before = turn(&doc);
    doc.animate(17.0);
    let after = turn(&doc);
    doc.animate(13.0);
    let without = turn(&doc);
    select(&mut doc, id, &["Arm.L"]);
    run(&mut doc, "anim.tween(frame=13, factor=0.25)");
    let made = turn(&doc);
    let whole = before.angle_between(after);
    assert!((made.angle_between(before) - whole * 0.25).abs() < 1e-6);
    assert!((made.angle_between(after) - whole * 0.75).abs() < 1e-6);
    // Keyed there, and nothing of the arm below it.
    let keys = |bone: &str| {
        let path = animation::bone_path(bone, "rotation_quaternion");
        curves(&doc, id, &path)[0].keys.len()
    };
    assert_eq!((keys("Arm.L"), keys("Fore.L")), (4, 3));
    // Back to where it went by itself, half of the way, and away again.
    run(&mut doc, "anim.tween(frame=13, factor=1, mode=\"relax\")");
    assert!(turn(&doc).angle_between(without) < 0.02);
    run(&mut doc, "anim.tween(frame=13, factor=0.25)");
    let far = turn(&doc).angle_between(without);
    run(&mut doc, "anim.tween(frame=13, factor=0.5, mode=\"push\")");
    assert!(turn(&doc).angle_between(without) > far * 1.3);
    // Past the last key there is nothing between.
    let none = run_in(&mut doc, Mode::Pose, "anim.tween(frame=40)");
    assert_eq!(none.unwrap(), OpResult::Cancelled);
}

#[test]
fn a_kept_pose_goes_on_again_in_part_and_on_the_other_side() {
    let (mut doc, id) = swinging();
    doc.animate(9.0);
    let tips =
        |doc: &Document, side: &str| ["Arm", "Fore"].map(|b| tip(doc, id, &format!("{b}.{side}")));
    let kept = tips(&doc, "L");
    run(&mut doc, "pose.library_add(name=\"Swing\", bones=\"*.L\")");
    doc.animate(1.0);
    run(&mut doc, "pose.library_apply(name=\"swing\")");
    for (a, b) in kept.iter().zip(tips(&doc, "L")) {
        assert!(a.distance(b) < 1e-9);
    }
    run(
        &mut doc,
        "pose.library_apply(name=\"Swing\", mirrored=True, autokey=True, key_frame=1)",
    );
    for (a, b) in kept.iter().zip(tips(&doc, "R")) {
        assert!(DVec3::new(-a.x, a.y, a.z).distance(b) < 1e-9);
    }
    let path = animation::bone_path("Fore.R", "rotation_quaternion");
    assert_eq!(curves(&doc, id, &path).len(), 4);
    // Half of it is half the turn.
    doc.animate(17.0);
    let turn = |doc: &Document| doc.object(id).unwrap().pose.transform("Arm.L").rotation;
    let from = turn(&doc);
    select(&mut doc, id, &["Arm.L"]);
    run(
        &mut doc,
        "pose.library_apply(name=\"Swing\", blend=0.5, only_selected_bones=True)",
    );
    let half = turn(&doc).angle_between(from);
    run(&mut doc, "pose.library_apply(name=\"Swing\")");
    assert!((turn(&doc).angle_between(from) - 2.0 * half).abs() < 1e-6);
    run(
        &mut doc,
        "pose.library_rename(name=\"Swing\", new_name=\"Up\")",
    );
    let why = run_in(&mut doc, Mode::Pose, "pose.library_apply(name=\"Upp\")");
    assert!(why.unwrap_err().contains("Up"));
    run(&mut doc, "pose.library_remove(name=\"Up\")");
    let why = run_in(&mut doc, Mode::Pose, "pose.library_apply(name=\"Up\")");
    assert!(why.unwrap_err().contains("pose.library_add"));
}

#[test]
fn a_rigs_bones_have_groups_and_shapes() {
    let (mut doc, id) = body();
    run(&mut doc, "armature.group_add(name=\"Left\", bones=\"*.L\")");
    run(
        &mut doc,
        "armature.group_add(name=\"Tail\", bones=\"Tail*\", color=(1, 0, 0))",
    );
    let armature = |doc: &Document| doc.armature_of(id).unwrap().1.clone();
    let a = armature(&doc);
    assert_eq!(a.groups[1].color, [1.0, 0.0, 0.0]);
    assert_eq!(a.group_of(1).unwrap().name, "Left");
    assert!(a.group_of(0).is_none());
    run(&mut doc, "pose.select_group(name=\"Tail\")");
    let pose = &doc.object(id).unwrap().pose;
    assert!(pose.is_selected("Tail3") && !pose.is_selected("Arm.L"));
    run(&mut doc, "armature.bone_shape(shape=\"circle\", size=1.5)");
    let a = armature(&doc);
    let tail = &a.bones[a.bone_index("Tail2").unwrap()];
    assert_eq!((tail.shape.tag(), tail.shape_size), ("circle", 1.5));
    assert_eq!(a.bones[0].shape.tag(), "bone");
    // Only the size: the shape stays what it is.
    run(&mut doc, "armature.bone_shape(size=2)");
    let a = armature(&doc);
    assert_eq!(
        a.bones[a.bone_index("Tail2").unwrap()].shape.tag(),
        "circle"
    );
    // Out of the way, they are not selected either.
    run(&mut doc, "armature.group_set(name=\"Tail\", visible=False)");
    let a = armature(&doc);
    assert!(!a.is_shown(a.bone_index("Tail1").unwrap()) && a.is_shown(0));
    assert!(!doc.object(id).unwrap().pose.is_selected("Tail1"));
    run(
        &mut doc,
        "armature.group_set(name=\"Tail\", new_name=\"Rear\")",
    );
    let a = armature(&doc);
    assert_eq!(a.bones[a.bone_index("Tail1").unwrap()].group, "Rear");
    assert_eq!(a.groups[1].color, [1.0, 0.0, 0.0]);
    run(&mut doc, "armature.group_remove(name=\"Rear\")");
    let a = armature(&doc);
    assert!(a.bones.iter().all(|b| b.group != "Rear") && a.groups.len() == 1);
    run(
        &mut doc,
        "armature.group_assign(name=\"Left\", bones=\"Spine\")",
    );
    run(&mut doc, "armature.group_assign(bones=\"Arm.L\")");
    let a = armature(&doc);
    assert_eq!(
        (a.bones[0].group.as_str(), a.bones[1].group.as_str()),
        ("Left", "")
    );
}

#[test]
fn a_bone_is_keyed_as_angles_when_somebody_asks() {
    let (mut doc, id) = swinging();
    let frames = [1.0, 9.0, 17.0];
    let turns = |doc: &mut Document| {
        frames.map(|f| {
            doc.animate(f);
            doc.object(id).unwrap().pose.transform("Arm.L").rotation
        })
    };
    let before = turns(&mut doc);
    run(
        &mut doc,
        "pose.rotation_mode(bones=\"Arm.L\", mode=\"euler\")",
    );
    let euler = animation::bone_path("Arm.L", "rotation_euler");
    let quaternion = animation::bone_path("Arm.L", "rotation_quaternion");
    assert_eq!(curves(&doc, id, &euler).len(), 3);
    assert!(curves(&doc, id, &quaternion).is_empty());
    let after = turns(&mut doc);
    for (a, b) in before.iter().zip(&after) {
        assert!(a.angle_between(*b) < 1e-6);
    }
    // Two turns are two turns, by a field and by numbers.
    run(
        &mut doc,
        "pose.set_bone(bone=\"Arm.L\", rotation=(720deg, 0, 0), autokey=True, key_frame=30)",
    );
    let last = curves(&doc, id, &euler)[0].keys.last().unwrap().value;
    assert!((last - 4.0 * std::f64::consts::PI).abs() < 1e-9, "{last}");
    run(
        &mut doc,
        "anim.keys_set(target=\"Body/Arm.L/rotation/x\", frames=[1, 25], values=[0, 360deg], interpolation=\"linear\")",
    );
    assert!(curves(&doc, id, &quaternion).is_empty());
    doc.animate(13.0);
    let shown = doc.object(id).unwrap().pose.get("Arm.L").unwrap().angles();
    assert!((shown.x - std::f64::consts::PI).abs() < 1e-9, "{shown}");
    // `I` keys the angles as well.
    run(
        &mut doc,
        "anim.keyframe_insert(frame=13, what=\"rotation\", bones=\"Arm.L\")",
    );
    assert_eq!(curves(&doc, id, &euler)[0].keys.len(), 3);
    // And back again.
    let before = turns(&mut doc);
    run(
        &mut doc,
        "pose.rotation_mode(bones=\"Arm.L\", mode=\"quaternion\")",
    );
    assert!(curves(&doc, id, &euler).is_empty());
    assert_eq!(curves(&doc, id, &quaternion).len(), 4);
    let keyed = curves(&doc, id, &quaternion)[0].keys.len();
    // Wherever any of the three angles was keyed.
    assert_eq!(keyed, 6);
    assert!(turns(&mut doc)[0].angle_between(before[0]) < 1e-6);
}

/// The body runs to its front for a second and stands.
fn running() -> (Document, ObjectId) {
    let (mut doc, id) = body();
    run(
        &mut doc,
        "anim.keys_set(target=\"Body/location/y\", frames=[1, 25], values=[0, 3], interpolation=\"linear\")",
    );
    run(&mut doc, "scene.set_frame_range(end=120)");
    doc.animate(1.0);
    (doc, id)
}

#[test]
fn a_tail_comes_after_the_body_and_settles() {
    let (mut doc, id) = running();
    let at = |doc: &mut Document, frame: f64| {
        doc.animate(frame);
        // As seen from the hips it hangs from.
        let (tail, hips) = (tip(doc, id, "Tail3"), doc.object(id).unwrap());
        tail - hips.transform.translation
    };
    let rest = at(&mut doc, 1.0);
    // Sideways, to be seen: a tail straight behind has nowhere to go to.
    run(
        &mut doc,
        "anim.keys_set(target=\"Body/location/x\", frames=[1, 25], values=[0, 3], interpolation=\"linear\")",
    );
    run(
        &mut doc,
        "pose.bake_spring(bones=\"Tail*\", frequency=3, damping=0.3)",
    );
    // It stays behind while the body goes, swings past as it stops, and is
    // where it was in the end; no bone is longer or shorter for it.
    let going = at(&mut doc, 24.0);
    assert!(going.x < rest.x - 0.05, "{going} {rest}");
    let mut furthest = f64::NEG_INFINITY;
    for frame in 26..60 {
        furthest = furthest.max(at(&mut doc, f64::from(frame)).x);
    }
    assert!(furthest > rest.x + 0.02, "{furthest}");
    let end = at(&mut doc, 120.0);
    assert!(end.distance(rest) < 2e-3, "{end} {rest}");
    let action = doc.action(doc.object(id).unwrap().action.unwrap()).unwrap();
    assert!(action
        .curves
        .iter()
        .all(|c| !c.path.property.contains("Arm")));
    // Nothing moves, nothing swings.
    let (mut still, id) = body();
    run(&mut still, "pose.bake_spring(bones=\"Tail*\", end=40)");
    still.animate(20.0);
    for bone in ["Tail1", "Tail2", "Tail3"] {
        let turn = still.object(id).unwrap().pose.transform(bone).rotation;
        assert!(turn.angle_between(kreate_math::DQuat::IDENTITY) < 1e-9);
    }
    // Pulled down, it hangs.
    run(
        &mut still,
        "pose.bake_spring(bones=\"Tail*\", end=90, gravity=1, damping=0.8)",
    );
    still.animate(90.0);
    let hanging = tip(&still, id, "Tail3");
    assert!(hanging.z < 0.17, "{hanging}");
}

#[test]
fn a_swing_that_repeats_ends_as_it_begins() {
    let (mut doc, id) = body();
    run(
        &mut doc,
        "anim.keys_set(target=\"Body/Spine/rotation/z\", frames=[1, 9, 17, 25], values=[0, 0.5, -0.5, 0])",
    );
    run(
        &mut doc,
        "pose.bake_spring(bones=\"Tail*\", end=25, cyclic=True)",
    );
    doc.animate(1.0);
    let first = tip(&doc, id, "Tail3");
    doc.animate(25.0);
    assert!(first.distance(tip(&doc, id, "Tail3")) < 1e-9);
    // And goes on over the seam as it went before it.
    doc.animate(24.0);
    let before = tip(&doc, id, "Tail3");
    doc.animate(2.0);
    let after = tip(&doc, id, "Tail3");
    let (arrives, leaves) = (first - before, after - first);
    assert!(arrives.distance(leaves) < 0.6 * arrives.length().max(0.02));
    let why = run_in(
        &mut doc,
        Mode::Pose,
        "pose.bake_spring(bones=\"Tail*\", start=9, end=9)",
    );
    assert!(why.unwrap_err().contains("no stretch"));
}

#[test]
fn sounds_are_laid_on_the_timeline() {
    let place = std::env::temp_dir().join(format!("kreate-sounds-{}", std::process::id()));
    std::fs::create_dir_all(&place).unwrap();
    let (good, bad) = (place.join("steps.wav"), place.join("notes.txt"));
    std::fs::write(&good, b"RIFF\x24\0\0\0WAVEfmt ").unwrap();
    std::fs::write(&bad, b"no sound at all").unwrap();
    let line = |path: &std::path::Path, more: &str| {
        let path = path.to_string_lossy().replace('\\', "/");
        format!("sound.add(path=\"{path}\"{more})")
    };
    let mut doc = Document::new();
    run(&mut doc, &line(&good, ", frame=13"));
    run(&mut doc, &line(&good, ""));
    let why = run_in(&mut doc, Mode::Object, &line(&bad, "")).unwrap_err();
    assert!(why.contains(".mp3"), "{why}");
    let why = run_in(&mut doc, Mode::Object, &line(&place.join("none.wav"), ""));
    assert!(why.unwrap_err().contains("cannot read"));
    std::fs::remove_dir_all(&place).unwrap();
    let names: Vec<&str> = doc.sounds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["steps", "steps.001"]);
    assert_eq!(
        (doc.sounds[0].start, doc.sounds[0].ending.as_str()),
        (13.0, "wav")
    );
    run(&mut doc, "sound.set(sound=\"steps\", volume=0.5)");
    run(
        &mut doc,
        "sound.set(sound=\"steps\", length=2, new_name=\"Feet\")",
    );
    let sound = &doc.sounds[0];
    assert_eq!(
        (sound.start, sound.volume, sound.length),
        (13.0, 0.5, Some(2.0))
    );
    assert_eq!(sound.name, "Feet");
    run(&mut doc, "sound.remove(sound=\"steps.001\")");
    assert_eq!(doc.sounds.len(), 1);
}

#[test]
fn a_stretch_is_played_again_and_again() {
    let mut doc = Document::new();
    run(&mut doc, "scene.set_preview_range(start=30, end=10)");
    assert_eq!(doc.playback.range(), (10, 30));
    assert_eq!((doc.playback.start, doc.playback.end), (1, 250));
    run(&mut doc, "scene.set_preview_range(end=40)");
    assert_eq!(doc.playback.range(), (10, 40));
    run(&mut doc, "scene.set_preview_range(on=False)");
    assert_eq!(doc.playback.range(), (1, 250));
}
