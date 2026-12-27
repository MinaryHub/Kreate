//! Sculpting as a hand does it: the pointer over the view, the mode entered
//! and left, a picture chosen for the brush.

use crate::tests::app;
use crate::{App, SculptStroke};
use kreate_math::{DMat3, DQuat, DVec3, Vec3};
use kreate_ops::operator::Mode as OpMode;
use kreate_scene::stance::Stance;
use kreate_scene::ObjectId;

/// Looks square at a place of the surface from `distance` away, the pointer
/// in the middle of the view and so on it.
fn aim(app: &mut App, at: DVec3, normal: DVec3, distance: f64) {
    let back = normal.normalize();
    let up = if back.z.abs() < 0.9 {
        DVec3::Z
    } else {
        DVec3::Y
    };
    let right = up.cross(back).normalize();
    app.camera.pivot = at;
    app.camera.distance = distance;
    app.camera.rotation = DQuat::from_mat3(&DMat3::from_cols(right, back.cross(right), back));
    app.viewport_px = Some((0.0, 0.0, 800.0, 600.0));
    app.input.cursor = Some((400.0, 300.0));
}

/// A press and a release: one dab.
fn dab(app: &mut App) {
    app.evaluate_scene();
    app.begin_sculpt_stroke();
    let stroke = app.sculpt_stroke.take().expect("the pointer is on it");
    let SculptStroke { session, .. } = stroke;
    app.history.commit_modal(session.expect("it did something"));
}

fn stored(app: &App, id: ObjectId) -> Vec<Vec3> {
    let mesh = app.doc.object(id).and_then(|o| o.mesh()).unwrap();
    app.doc.mesh(mesh).unwrap().positions().to_vec()
}

fn moved(before: &[Vec3], after: &[Vec3]) -> Vec<usize> {
    let all = before.iter().zip(after).enumerate();
    all.filter(|(_, (a, b))| a.distance(**b) > 1e-6)
        .map(|(i, _)| i)
        .collect()
}

fn sculpting() -> OpMode {
    OpMode::from_tag("sculpt").unwrap()
}

/// A person with an arm raised: the brush over the raised forearm shapes it
/// there, and with symmetry the other, hanging where it hangs.
#[test]
fn a_raised_arm_is_shaped_where_it_is_seen() {
    let mut app = app();
    app.run_script("kreate.ops.object.add_human(skeleton=True)");
    let (id, rig) = {
        let mut all = app.doc.objects();
        let (id, person) = all.find(|(_, o)| o.skin.is_some()).expect("a person");
        (id, app.doc.object_by_uid(person.skin.unwrap()).unwrap())
    };
    let turned = DQuat::from_rotation_x(1.1) * DQuat::from_rotation_z(0.4);
    let pose = &mut app.doc.object_mut(rig).unwrap().pose;
    pose.entry("UpperArm.L").transform.rotation = turned;
    app.doc.selection.clear();
    app.doc.selection.add(id);
    app.doc.selection.active = Some(id);

    let stance = Stance::of(&app.doc, id).expect("it is posed");
    let rest = stored(&app, id);
    let seen = stance.mesh();
    let weights = seen.attributes().get_f32("weight:ForeArm.L").unwrap();
    let whole: Vec<usize> = (0..rest.len()).filter(|v| weights[*v] > 0.999).collect();
    // The forearm's middle, on the side toward the body's front.
    let middle = whole.iter().map(|v| rest[*v]).sum::<Vec3>() / whole.len() as f32;
    let near = |v: &usize| (rest[*v] - middle - Vec3::Y * -0.05).length();
    let v = *whole
        .iter()
        .min_by(|a, b| near(a).total_cmp(&near(b)))
        .unwrap();
    let normals = seen.compute_vertex_normals();
    let world = app.doc.world_transform(id);
    let at = world.transform_point3(seen.positions()[v].as_dvec3());
    assert!(
        seen.positions()[v].distance(rest[v]) > 0.2,
        "the arm is raised"
    );
    aim(&mut app, at, normals[v].as_dvec3(), 1.0);
    app.set_mode(sculpting());
    app.ui.sculpt.radius = 20.0;
    app.ui.sculpt.strength = 1.0;
    app.ui.sculpt.mirror_x = true;
    let was = seen.positions().to_vec();
    dab(&mut app);

    let now = Stance::of(&app.doc, id).unwrap();
    let changed = moved(&was, now.mesh().positions());
    let after = stored(&app, id);
    assert!(changed.contains(&v), "the brush missed what it was over");
    let (here, there): (Vec<usize>, Vec<usize>) = changed
        .iter()
        .partition(|i| was[**i].distance(was[v]) < 0.05);
    assert!(!there.is_empty(), "and the other arm nothing");
    let twin = Vec3::new(-rest[v].x, rest[v].y, rest[v].z);
    for i in &there {
        assert!(rest[*i].distance(twin) < 0.06, "{} is no arm", rest[*i]);
        assert_eq!(was[*i], rest[*i], "the other arm hangs as it did");
    }
    // As much on the one as on the other.
    let most = |of: &[usize]| {
        let all = of.iter().map(|i| after[*i].distance(rest[*i]));
        all.fold(0.0f32, f32::max)
    };
    let (a, b) = (most(&here), most(&there));
    assert!(a > 0.001 && (a - b).abs() < a * 0.1, "{a} and {b}");

    // The marks the view draws are where the stroke went.
    let local = world.inverse().transform_point3(at).as_vec3();
    let marks = kreate_ops::ops::sculpt::mirrored_places(&app.doc, local, [true, false, false], 1);
    assert_eq!(marks.len(), 1);
    assert!(marks[0].distance(twin) < 0.02, "{} for {twin}", marks[0]);
}

/// The places an assistant is given of a posed body are the ones a line that
/// shapes it is said in; where edit mode finds them is told beside.
#[test]
fn an_assistant_is_told_where_a_posed_body_is_seen() {
    let mut app = app();
    app.run_script("kreate.ops.object.add_human(skeleton=True)");
    let mut all = app.doc.objects();
    let (id, person) = all.find(|(_, o)| o.skin.is_some()).expect("a person");
    let (name, rig) = (person.name.clone(), person.skin.unwrap());
    drop(all);
    app.doc.selection.clear();
    let ask = |app: &App| app.mesh_json(&name, true, false, true, 20_000).unwrap();
    let at_rest = ask(&app);
    assert!(
        at_rest.get("note").is_none(),
        "nothing to say of one at rest"
    );
    assert!(at_rest["vertices"][0].get("rest").is_none());

    let rig = app.doc.object_by_uid(rig).unwrap();
    let pose = &mut app.doc.object_mut(rig).unwrap().pose;
    pose.entry("UpperArm.L").transform.rotation = DQuat::from_rotation_x(1.1);
    let posed = ask(&app);
    assert!(posed["note"].as_str().unwrap().contains("sculpt.*"));
    let place = |v: &serde_json::Value| {
        let of: Vec<f64> = serde_json::from_value(v.clone()).unwrap();
        DVec3::from_slice(&of)
    };
    let stance = Stance::of(&app.doc, id).unwrap();
    let world = app.doc.world_transform(id);
    let mut furthest = 0.0f64;
    let vertices = posed["vertices"].as_array().unwrap();
    for (v, was) in vertices.iter().zip(at_rest["vertices"].as_array().unwrap()) {
        let i = v["index"].as_u64().unwrap() as usize;
        let seen = world.transform_point3(stance.mesh().positions()[i].as_dvec3());
        assert!(place(&v["position"]).distance(seen) < 1e-4);
        assert_eq!(v["rest"], was["position"]);
        furthest = furthest.max(place(&v["position"]).distance(place(&v["rest"])));
    }
    assert!(furthest > 0.2, "{furthest}");
    let face = &posed["faces"][0];
    assert_eq!(face["rest_center"], at_rest["faces"][0]["center"]);

    // Edit mode works on the body at rest, and is told it so.
    app.doc.selection.add(id);
    app.doc.selection.active = Some(id);
    app.set_mode(OpMode::from_tag("edit_mesh").unwrap());
    assert_eq!(ask(&app)["vertices"][0], at_rest["vertices"][0]);
}

/// Into sculpt mode with a shape key active, a dab, and out: the key has it,
/// and the face without the key is the face it was.
#[test]
fn an_expression_is_sculpted_without_touching_the_face() {
    let mut app = app();
    let ball = kreate_mesh::primitives::uv_sphere(1.0, 64, 32);
    let id = app.doc.add_mesh_object("Face", ball);
    app.doc.selection.add(id);
    app.doc.selection.active = Some(id);
    app.run_script("kreate.ops.object.shape_key_add(name=\"Smile\")");
    let face = stored(&app, id);
    let shown = |app: &mut App| {
        app.evaluate_scene();
        let all = app.evaluated.iter().find(|(i, _)| *i == id).unwrap();
        all.1.positions().to_vec()
    };
    app.set_mode(sculpting());
    assert!(app.ui.status.as_deref().unwrap_or("").contains("Smile"));
    // Dynamic topology on, which a key cannot follow: said, and held back.
    app.ui.sculpt.dyntopo = kreate::shell::DYNTOPO_ON;
    aim(&mut app, -DVec3::Y, -DVec3::Y, 4.0);
    dab(&mut app);
    assert!(app.ui.status.as_deref().unwrap().contains("Smile"));
    // Seen all the way on while it is sculpted, though it is turned down; and
    // the mesh, which is what a save writes, is the face the whole time.
    let smile = shown(&mut app);
    assert!(!moved(&face, &smile).is_empty());
    assert_eq!(stored(&app, id), face);
    // By way of edit mode it is the same key, and the same shape.
    app.set_mode(OpMode::from_tag("edit_mesh").unwrap());
    assert!(moved(&smile, &shown(&mut app)).is_empty());
    app.set_mode(sculpting());
    assert!(moved(&smile, &shown(&mut app)).is_empty());
    assert_eq!(stored(&app, id), face);
    app.set_mode(OpMode::RESTING);
    assert_eq!(shown(&mut app), face);
    app.run_script("kreate.ops.object.shape_key_set(name=\"Smile\", value=1)");
    assert!(moved(&smile, &shown(&mut app)).is_empty());

    // Undone back to where edit mode had the key in the mesh, and gone on
    // from there: it does not stay there.
    app.run_script("kreate.ops.object.shape_key_set(name=\"Smile\", value=0)");
    app.set_mode(OpMode::from_tag("edit_mesh").unwrap());
    app.set_mode(OpMode::RESTING);
    app.undo();
    let held = |app: &App| app.doc.object(id).unwrap().editing_shape.is_some();
    assert!(held(&app));
    app.set_mode(sculpting());
    assert!(!held(&app));
    assert_eq!(stored(&app, id), face);
    app.set_mode(OpMode::RESTING);

    // The basis chosen while sculpting is what is shaped then.
    app.set_mode(sculpting());
    app.run_script("kreate.ops.object.shape_key_set_active(name=\"\")");
    assert_eq!(app.op_ctx.mode, sculpting());
    app.ui.sculpt.dyntopo = kreate::shell::DYNTOPO_OFF;
    dab(&mut app);
    assert!(!moved(&face, &stored(&app, id)).is_empty());
}

/// A face set hidden while sculpting is out of sight, and out of the
/// pointer's way; out of the mode it is there again.
#[test]
fn a_hidden_face_set_is_out_of_sight_while_sculpting() {
    let mut app = app();
    let ball = kreate_mesh::primitives::uv_sphere(1.0, 32, 16);
    let id = app.doc.add_mesh_object("Ball", ball);
    app.doc.selection.add(id);
    app.doc.selection.active = Some(id);
    app.set_mode(sculpting());
    app.run_script("kreate.ops.sculpt.stroke(brush=\"face_set\", dabs=[0, -1, 0, 0.5])");
    let mesh = app.doc.object(id).and_then(|o| o.mesh()).unwrap();
    let sets = kreate_mesh::sculpt::face_sets_of(app.doc.mesh(mesh).unwrap());
    let face = sets.iter().position(|s| *s == 1).expect("painted");
    let line = format!("kreate.ops.sculpt.face_set_visibility(action=\"hide\", face={face})");
    app.run_script(&line);
    aim(&mut app, -DVec3::Y, -DVec3::Y, 4.0);
    app.evaluate_scene();
    let hidden = |app: &App| {
        let shown = app.evaluated.iter().find(|(i, _)| *i == id).unwrap();
        kreate_mesh::selection::any_hidden(&shown.1)
    };
    assert!(hidden(&app));
    let hit = app.sculpt_hit().expect("the far side, through the hole");
    assert!(hit.y > 0.5, "{hit}");
    app.set_mode(OpMode::RESTING);
    app.evaluate_scene();
    assert!(!hidden(&app));
}

/// A picture from a file is what the brush stamps, and by its own name; in
/// another document, where it is not, the brush goes on without it.
#[test]
fn a_picture_of_the_users_own_goes_through_the_brush() {
    let folder = std::env::temp_dir().join(format!("kreate-brush-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("wrinkle.png");
    // White on its left half: as seen, the brush works on its left.
    let picture =
        image::GrayImage::from_fn(64, 64, |x, _| image::Luma([if x < 32 { 255 } else { 0 }]));
    picture.save(&path).unwrap();

    let sheet = |app: &mut App| {
        let sheet = kreate_mesh::primitives::grid(2.0, 64, 64);
        let id = app.doc.add_mesh_object("Sheet", sheet);
        app.doc.selection.add(id);
        app.doc.selection.active = Some(id);
        app.set_mode(sculpting());
        app.ui.sculpt.dyntopo = kreate::shell::DYNTOPO_OFF;
        aim(app, DVec3::ZERO, DVec3::Z, 3.0);
        id
    };
    let mut app = app();
    let id = sheet(&mut app);
    app.set_brush_image_from(&path);
    std::fs::remove_dir_all(&folder).unwrap();
    let alpha = app.ui.sculpt.alpha.clone();
    let named = kreate::shell::brush_picture(&app.doc, &alpha);
    assert!(named.unwrap().contains("wrinkle"), "{alpha}");
    dab(&mut app);
    let raised = |app: &App, id, side: f32| {
        let all = stored(app, id);
        let on = all.iter().filter(|p| p.x * side > 0.05);
        on.map(|p| p.z).fold(0.0f32, f32::max)
    };
    let (left, right) = (raised(&app, id, -1.0), raised(&app, id, 1.0));
    assert!(left > 0.01 && right < left * 0.01, "{left} and {right}");

    // Undone past where the picture was chosen, the brush still has it.
    let steps = app.history.cursor();
    app.run_script("kreate.ops.object.add_primitive(shape=\"cube\")");
    app.run_script("kreate.ops.object.delete()");
    while app.history.cursor() > 0 {
        app.undo();
    }
    let still = kreate::shell::brush_picture(&app.doc, &app.ui.sculpt.alpha);
    assert!(still.unwrap().contains("wrinkle"), "after {steps} steps");

    app.adopt(kreate_scene::Document::new());
    assert!(app.ui.sculpt.alpha.is_empty());
    // One that was taken out of the document is not a brush that does
    // nothing.
    app.ui.sculpt.alpha = alpha.clone();
    let id = sheet(&mut app);
    assert!(kreate::shell::brush_picture(&app.doc, &alpha).is_none());
    dab(&mut app);
    assert!(app.ui.sculpt.alpha.is_empty());
    assert!(raised(&app, id, 1.0) > 0.01);
}

/// What a frame of a stroke costs on a posed body, beside the same body at
/// rest: `cargo test -p kreate --bin kreate -- --ignored posed_frame_cost
/// --nocapture`.
#[test]
#[ignore]
fn posed_frame_cost() {
    for posed in [false, true] {
        let mut app = app();
        app.run_script("kreate.ops.object.add_human(skeleton=True)");
        let mut all = app.doc.objects();
        let (id, person) = all.find(|(_, o)| o.skin.is_some()).expect("a person");
        let rig = app.doc.object_by_uid(person.skin.unwrap()).unwrap();
        drop(all);
        if posed {
            let pose = &mut app.doc.object_mut(rig).unwrap().pose;
            pose.entry("UpperArm.L").transform.rotation = DQuat::from_rotation_x(1.1);
        }
        app.doc.selection.clear();
        app.doc.selection.add(id);
        app.doc.selection.active = Some(id);
        app.set_mode(sculpting());
        app.ui.sculpt.mirror_x = true;
        app.evaluate_scene();
        let chest = app.doc.world_transform(id).translation + DVec3::new(0.05, 0.0, 1.2);
        aim(&mut app, chest, -DVec3::Y, 1.5);
        app.begin_sculpt_stroke();
        let (mut most, mut whole) = (0.0f64, 0.0);
        let frames = 60;
        for i in 0..frames {
            app.input.cursor = Some((370.0 + i as f64 * 0.7, 300.0));
            let start = std::time::Instant::now();
            let at = app.sculpt_hit().expect("on the chest");
            app.add_sculpt_dab(at);
            app.drive_sculpt_stroke();
            app.evaluate_scene();
            let took = start.elapsed().as_secs_f64() * 1e3;
            most = most.max(took);
            whole += took;
        }
        let vertices = stored(&app, id).len();
        let mean = whole / frames as f64;
        println!("{vertices} vertices, posed {posed}: {mean:.2} ms a frame, {most:.2} at most");
    }
}
