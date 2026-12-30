use super::*;
use crate::tests::app;
use std::path::PathBuf;

/// A folder of a test's own, gone when the test is over.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = format!("kreate-approval-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        std::fs::create_dir_all(&dir).expect("made");
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One step in the history: a name of its own would be another.
const ADD_A_CUBE: &str = "kreate.ops.object.add_primitive(shape=\"cube\")";

/// A material with a picture: files that go beside an export.
const PAINT_IT: &str = r#"
kreate.ops.material.new(name="Paint", object="Cube")
grain = kreate.ops.image.generate(kind="noise", size=16, name="Grain")
kreate.ops.material.set_image(map="base_color", uid=grain, object="Cube")"#;

/// What the connector asks for, answered as it is over the bridge.
fn ask(app: &mut App, method: &str, params: Value) -> Result<Value, String> {
    match app.held_for_approval(method, &params) {
        Some(held) => held,
        None => app.bridge_call(method, &params),
    }
}

/// The same, of a call that has to wait for the person.
fn held(app: &mut App, method: &str, params: Value) {
    let out = ask(app, method, params).unwrap_or_else(|e| panic!("{method}: {e}"));
    assert!(out["pending_approval"].is_string(), "{method}: {out}");
}

fn waiting(app: &App) -> Vec<String> {
    let lines = app.ui.ai_pending.iter().flat_map(|p| p.lines());
    lines.map(str::to_string).collect()
}

/// What there is, in the document or in the proposal on show in its place.
fn names(app: &App) -> Vec<&str> {
    app.doc.objects().map(|(_, o)| o.name.as_str()).collect()
}

fn preview(app: &mut App, on: bool) {
    app.ui.ai_pending.as_mut().expect("it waits").previewing = on;
    app.settle_ai_pending();
    assert_eq!(app.ai_preview_shown(), on);
}

fn decide(app: &mut App, apply: bool) {
    app.ui.answer_ai(apply);
    app.settle_ai_pending();
    assert!(app.ui.ai_pending.is_none());
}

/// A yes to lines that come to something else by now: they are not done, and
/// wait again as they are now. Nobody has decided about them yet.
fn shown_again(app: &mut App) -> Vec<String> {
    app.ui.answer_ai(true);
    app.settle_ai_pending();
    let note = &app.ui.chat_log.last().expect("a note").text;
    assert!(note.starts_with("Not applied yet"), "{note}");
    assert_eq!(app.ui.status.as_ref(), Some(note));
    let news = app.news_for_assistant();
    let news = news.map(|news| news.to_string()).unwrap_or_default();
    assert!(!news.contains("your_proposal"), "{news}");
    waiting(app)
}

/// The same with a yes to what cannot be done any more: what the person is
/// told of it. The assistant is told that it failed.
fn too_late(app: &mut App) -> String {
    decide(app, true);
    let news = app.news_for_assistant().expect("a decision").to_string();
    assert!(news.contains("but it failed"), "{news}");
    app.ui.chat_log.last().expect("a note").text.clone()
}

/// An application with one cube in it, whose person wants to be asked.
fn asking() -> App {
    let mut app = app();
    app.run_script_reporting(ADD_A_CUBE);
    app.ui.chat_approve = true;
    app
}

fn a_model(folder: &Folder) -> PathBuf {
    let path = folder.join("chair.obj");
    let mesh = kreate_mesh::primitives::cube(1.0);
    let text = kreate_io::write_obj(&[("Chair".to_string(), &mesh)], Default::default());
    std::fs::write(&path, text).expect("written");
    path
}

/// A picture of one colour.
fn a_picture(path: &Path, color: [u8; 3]) {
    let picture = image::RgbImage::from_pixel(4, 4, image::Rgb(color));
    picture.save(path).expect("written");
}

/// What the person does meanwhile.
fn go_on(app: &mut App, line: &str) {
    let done = app.run_script_reporting(line);
    assert!(done.iter().all(|l| l.result.is_ok()), "{line}");
}

/// Where everything stands that a script may write to, but the document.
fn standing(
    app: &App,
) -> (
    HistoryState,
    usize,
    Vec<u64>,
    OpMode,
    Vec<kreate_scene::MeshId>,
) {
    let (history, steps) = (&app.history, app.history.entries().iter());
    let steps = steps.map(|step| step.serial()).collect();
    let open = app.edit.meshes().collect();
    let mode = app.op_ctx.mode;
    (history.state(), history.cursor(), steps, mode, open)
}

/// A file an assistant adds is not read before the person says yes, and is
/// there when they did; the assistant hears of both.
#[test]
fn a_file_an_assistant_adds_waits_for_the_person() {
    let folder = Folder::new("import");
    let chair = a_model(&folder);
    let mut app = asking();
    // What cannot be done is told at once: there is nothing to ask about.
    let nothing = json!({ "path": folder.join("nothing.obj") });
    assert!(ask(&mut app, "import", nothing).is_err());
    assert!(waiting(&app).is_empty());

    held(&mut app, "import", json!({ "path": chair }));
    assert!(
        waiting(&app)[0].contains("chair.obj"),
        "{:?}",
        waiting(&app)
    );
    decide(&mut app, false);
    assert!(app.importing.is_empty(), "discarded, and read all the same");
    let news = app.news_for_assistant().expect("a decision").to_string();
    assert!(news.contains("discarded"), "{news}");

    held(&mut app, "import", json!({ "path": chair, "name": "Seat" }));
    assert!(app.importing.is_empty(), "read before they said yes");
    decide(&mut app, true);
    let start = Instant::now();
    while app.doc.object_count() < 2 && start.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.serve_imports();
    }
    assert!(app.doc.objects().any(|(_, o)| o.name == "Seat"));
    let news = app.news_for_assistant().expect("it came").to_string();
    assert!(news.contains("applied") && news.contains("Seat"), "{news}");
}

/// An asset is looked for and fetched only then; one that is not there is said
/// to the person who pressed Apply.
#[test]
fn an_asset_waits_and_one_that_is_not_there_is_told() {
    let folder = Folder::new("asset");
    let chair = a_model(&folder);
    let mut app = asking();
    app.assets = Some(kreate::assets::Library::new(|| {}));
    app.ui.asset_folders = vec![folder.0.clone()];
    let of = |id: &Path| json!({ "kind": "model", "source": "local", "id": id });
    let serve = |app: &mut App, done: &dyn Fn(&App) -> bool| {
        let start = Instant::now();
        while !done(app) && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.serve_resolved_assets();
            app.serve_assets();
            app.serve_imports();
        }
        assert!(done(app), "nothing came of it");
    };
    held(&mut app, "add_asset", of(&chair));
    assert!(waiting(&app)[0].contains("chair.obj"));
    decide(&mut app, true);
    serve(&mut app, &|app| app.doc.object_count() == 2);

    held(&mut app, "add_asset", of(Path::new("nope")));
    decide(&mut app, true);
    let notes = app.ui.chat_log.len();
    serve(&mut app, &|app| app.ui.chat_log.len() > notes);
    assert_eq!(app.doc.object_count(), 2);
}

/// Steps back and forward are the person's to say yes to, unless there are
/// none to take.
#[test]
fn undo_and_redo_wait_when_there_is_something_to_undo() {
    let mut app = asking();
    app.run_script_reporting(ADD_A_CUBE);
    held(&mut app, "undo", json!({ "steps": 2 }));
    assert_eq!(app.doc.object_count(), 2, "undone before they said yes");
    let undo = "Undo, steps: 2 (Add Primitive, Add Primitive)";
    assert_eq!(waiting(&app), [undo]);
    decide(&mut app, true);
    assert_eq!(app.doc.object_count(), 0);
    let out = ask(&mut app, "undo", json!({})).expect("answered");
    assert!(out.get("pending_approval").is_none(), "{out}");

    held(&mut app, "redo", json!({}));
    decide(&mut app, false);
    assert_eq!(app.doc.object_count(), 0);
    held(&mut app, "redo", json!({}));
    decide(&mut app, true);
    assert_eq!(app.doc.object_count(), 1);
}

/// An undo that waits takes back what it was shown to, and nothing that the
/// person has done since: their own last step would have gone in its place, and
/// for good with a script's steps after it.
#[test]
fn an_undo_does_not_take_what_was_done_since() {
    let mut app = asking();
    held(&mut app, "undo", json!({}));
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\")");
    let told = too_late(&mut app);
    assert!(told.starts_with("Nothing was done"), "{told}");
    assert_eq!(names(&app), ["Cube", "Cone"], "neither undone nor added to");

    // Nor are lines tried after steps back that will not be taken.
    held(&mut app, "undo", json!({}));
    app.run_script_reporting(ADD_A_CUBE);
    let why = ask(&mut app, "run", json!({ "script": ADD_A_CUBE })).unwrap_err();
    assert!(why.contains("wait until they have decided"), "{why}");
    assert_eq!(names(&app), ["Cube", "Cone", "Cube.001"]);
    app.undo();
    app.ui.ai_pending = None;

    // One done and undone again is no step, and neither is a script that was
    // tried.
    held(&mut app, "undo", json!({}));
    app.run_script_reporting(ADD_A_CUBE);
    app.undo();
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    assert_eq!(waiting(&app)[0], "Undo, steps: 1 (Add Primitive)");
    // One more would come after both, and take back what they made.
    let why = ask(&mut app, "undo", json!({})).unwrap_err();
    assert!(why.contains("wait until they have decided"), "{why}");
    assert_eq!(waiting(&app).len(), 2);
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cube.001"]);

    // Nor does a redo that waits do another step than it was shown to.
    app.undo();
    held(&mut app, "redo", json!({}));
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\")");
    too_late(&mut app);
    assert_eq!(names(&app), ["Cube", "Cone"]);

    // One of the same kind in its place is another step all the same.
    held(&mut app, "undo", json!({}));
    let line = waiting(&app);
    app.undo();
    let mine = "kreate.ops.object.add_primitive(shape=\"cone\", location=(5, 0, 0))";
    app.run_script_reporting(mine);
    too_late(&mut app);
    let (_, last) = app.doc.objects().last().expect("the cone");
    assert_eq!(
        (names(&app), last.transform.translation.x),
        (vec!["Cube", "Cone"], 5.0)
    );
    held(&mut app, "undo", json!({}));
    assert_eq!(waiting(&app), line, "nothing in its words tells them apart");
}

/// Lines are run again when the person says yes, and they have gone on working
/// meanwhile. What comes of it is what they were shown, or they are shown what
/// it is now.
#[test]
fn a_script_does_what_was_shown_or_is_shown_again() {
    let folder = Folder::new("again");
    let mut app = asking();
    app.run_script_reporting(PAINT_IT);
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\")");
    let select = |app: &mut App, name: &str| {
        let line = format!("kreate.ops.object.select(name=\"{name}\")");
        assert!(app.run_script_reporting(&line)[0].result.is_ok());
    };
    // What is selected: another object by then.
    select(&mut app, "Cone");
    let delete = json!({ "script": "kreate.ops.object.delete()" });
    held(
        &mut app,
        "export",
        json!({ "path": folder.join("one.usda") }),
    );
    held(&mut app, "run", delete);
    held(
        &mut app,
        "export",
        json!({ "path": folder.join("two.usda") }),
    );
    assert_eq!(waiting(&app)[1], "removed Cone · steps: Delete Objects");
    select(&mut app, "Cube");
    app.run_script_reporting(ADD_A_CUBE);
    select(&mut app, "Cube.001");
    let line = shown_again(&mut app);
    assert_eq!(
        names(&app),
        ["Cube", "Cone", "Cube.001"],
        "done all the same"
    );
    assert_eq!(line[0], "removed Cube.001 · steps: Delete Objects");
    // What came before it is done, and what comes after it waits with it, with
    // the files that are there by now.
    assert!(folder.join("one.usda").is_file() && !folder.join("two.usda").exists());
    let over = "two.usda, over files that are there: Grain.png";
    assert!(line.len() == 2 && line[1].ends_with(over), "{line:?}");
    preview(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cone"]);
    preview(&mut app, false);
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cone"]);
    assert!(folder.join("two.usda").is_file());

    // What has nothing to do with it does not hold it up.
    let up = "kreate.ops.object.set_transform(object=\"Cube\", location=(0, 0, 2))";
    held(&mut app, "run", json!({ "script": up }));
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\", name=\"Mine\")");
    decide(&mut app, true);
    let (_, cube) = app.doc.objects().next().expect("the cube");
    assert_eq!(cube.transform.translation.z, 2.0);

    // A line that does not work any more: nothing is left of those before it.
    let ball = "kreate.ops.object.add_primitive(shape=\"uv_sphere\", name=\"Ball\")";
    let lines = format!("{ball}\nkreate.ops.object.delete(object=\"Mine\")");
    held(&mut app, "run", json!({ "script": lines }));
    app.run_script_reporting("kreate.ops.object.delete(object=\"Mine\")");
    let told = too_late(&mut app);
    assert!(
        told.starts_with("Nothing of the assistant's script"),
        "{told}"
    );
    assert!(told.contains("Mine"), "{told}");
    assert_eq!(names(&app), ["Cube", "Cone"]);
}

/// The same in words need not be the same: a thing moved by as much is
/// somewhere else when the person has moved it too. They are shown that, and
/// it is done as it was shown.
#[test]
fn a_script_that_comes_to_other_values_is_shown_again() {
    let mut app = asking();
    let up = "kreate.ops.object.translate(object=\"Cube\", translation=(0, 0, 1))";
    let at = |app: &App| {
        let (_, cube) = app.doc.objects().next().expect("the cube");
        cube.transform.translation.to_array()
    };
    held(&mut app, "run", json!({ "script": up }));
    let line = waiting(&app);
    go_on(
        &mut app,
        "kreate.ops.object.set_transform(object=\"Cube\", location=(5, 0, 0))",
    );
    assert_eq!(shown_again(&mut app), line, "nothing in its words tells");
    assert_eq!(at(&app), [5.0, 0.0, 0.0], "done all the same");
    decide(&mut app, true);
    assert_eq!(at(&app), [5.0, 0.0, 1.0]);

    // Lines with nothing left to do by now are done.
    let cone = "kreate.ops.object.add_primitive(shape=\"cone\")";
    let lines = format!("if not exists(\"Cone\"):\n    {cone}");
    held(&mut app, "run", json!({ "script": lines }));
    go_on(&mut app, cone);
    app.news_for_assistant();
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cone"]);
    let news = app.news_for_assistant().expect("a decision").to_string();
    assert!(!news.contains("but it failed"), "{news}");
}

/// A picture that is read, by itself or with others as a material, is in no
/// step. Lines that did only that were taken for lines that look: nobody was
/// asked, and it stayed.
#[test]
fn a_picture_a_script_reads_waits_for_the_person() {
    let folder = Folder::new("pictures");
    let oak = folder.join("oak");
    std::fs::create_dir_all(&oak).expect("made");
    for name in ["oak_color.png", "oak_roughness.png"] {
        a_picture(&oak.join(name), [180, 120, 60]);
    }
    let one = json!(oak.join("oak_color.png"));
    let one = format!("kreate.ops.image.open(path={one})");
    let set = format!("kreate.ops.material.open(path={})", json!(oak));
    let all = |app: &App| (app.doc.materials().count(), app.doc.images().count());
    let mut app = asking();
    let mut there = all(&app);
    for (script, says, (materials, images)) in [
        (one, "added oak_color", (0, 1)),
        (set, "added oak, oak_color, oak_roughness (packed)", (1, 2)),
    ] {
        let was = app.doc.clone();
        let with = (there.0 + materials, there.1 + images);
        held(&mut app, "run", json!({ "script": script }));
        assert_eq!(waiting(&app), [says]);
        assert!(app.doc.unchanged_since(&was), "{says}: there before a yes");
        preview(&mut app, true);
        assert_eq!(all(&app), with);
        preview(&mut app, false);
        decide(&mut app, false);
        // Nor does it stay when it is only tried.
        let dry = json!({ "script": script, "dry_run": true });
        let out = ask(&mut app, "run", dry).expect("run");
        assert!(out.get("pending_approval").is_none(), "{out}");
        assert!(app.doc.unchanged_since(&was), "{says}: there without one");

        held(&mut app, "run", json!({ "script": script }));
        decide(&mut app, true);
        assert_eq!(all(&app), with);
        there = with;
    }
}

/// What the person was shown is what they get, though the file it came from
/// is another by now. If they have gone on working, so that it has to be read
/// again, another picture is not what they said yes to.
#[test]
fn a_file_changed_while_it_waits_is_not_let_in() {
    const OAK: [u8; 3] = [180, 120, 60];
    const RED: [u8; 3] = [255, 0, 0];
    let folder = Folder::new("changed");
    let file = folder.join("oak.png");
    let read = format!("kreate.ops.image.open(path={})", json!(file));
    let read = json!({ "script": read });
    let colors = |app: &App| -> Vec<[u8; 3]> {
        let pictures = app.doc.images().map(|(_, picture)| picture);
        let first = |picture: &kreate_scene::Image| -> [u8; 3] {
            let tile = picture.tile(0, 0).expect("its pixels");
            tile.bytes()[..3].try_into().expect("a colour")
        };
        pictures.map(first).collect()
    };
    let mut app = asking();
    a_picture(&file, OAK);
    held(&mut app, "run", read.clone());
    a_picture(&file, RED);
    decide(&mut app, true);
    assert_eq!(colors(&app), [OAK]);
    app.news_for_assistant();

    a_picture(&file, OAK);
    held(&mut app, "run", read);
    let line = waiting(&app);
    a_picture(&file, RED);
    go_on(
        &mut app,
        "kreate.ops.object.set_transform(object=\"Cube\", location=(5, 0, 0))",
    );
    assert_eq!(shown_again(&mut app), line, "nothing in its words tells");
    assert_eq!(colors(&app), [OAK], "let in all the same");
    // Which it is now is seen, and stays so.
    a_picture(&file, OAK);
    preview(&mut app, true);
    assert_eq!(colors(&app), [OAK, RED]);
    decide(&mut app, true);
    assert_eq!(colors(&app), [OAK, RED]);
}

/// Trying a script and looking at what it comes to leaves the person where
/// they were, in the middle of a mesh with a step undone. A yes takes them
/// where the script ends.
#[test]
fn a_script_is_tried_without_a_trace() {
    let mut app = asking();
    go_on(&mut app, "kreate.ops.mesh.select_where(object=\"Cube\", mode=\"face\", normal=(0, 0, 1))\nkreate.ops.mesh.extrude_region(offset=0.5)");
    app.undo();
    assert!(app.op_ctx.mode.edits_elements());
    let (was, stood) = (app.doc.clone(), standing(&app));
    let as_it_was = |app: &App| {
        assert!(app.doc.unchanged_since(&was));
        assert_eq!(standing(app), stood);
    };
    let cone = "kreate.ops.object.mode_set(mode=\"object\")\nkreate.ops.object.add_primitive(shape=\"cone\")";
    let cone = json!({ "script": cone });
    held(&mut app, "run", cone.clone());
    let line = ["added Cone · steps: Add Primitive, Object Mode"];
    assert_eq!(waiting(&app), line);
    as_it_was(&app);
    // The pictures that are drawn meanwhile are nothing done to it.
    app.run_drivers();
    app.evaluate_scene();
    let tried = app.ai_tried.as_ref().expect("tried");
    assert!(tried.is_still(&app));
    preview(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cone"]);
    preview(&mut app, false);
    as_it_was(&app);
    decide(&mut app, false);
    as_it_was(&app);
    // What is open of the mesh is as good as it was, too.
    let open_well = |app: &App| {
        let open = app.edit.meshes().next().expect("open to edit");
        let session = app.edit.get(open).expect("a session");
        session.matches(&app.doc, open)
    };
    go_on(&mut app, "kreate.ops.mesh.select(action=\"none\")");
    assert!(open_well(&app));
    held(&mut app, "run", cone.clone());
    assert!(open_well(&app));
    preview(&mut app, true);
    preview(&mut app, false);
    assert!(open_well(&app));
    decide(&mut app, false);

    held(&mut app, "run", cone);
    decide(&mut app, true);
    assert_eq!(app.op_ctx.mode, OpMode::RESTING);
    assert!(app.edit.is_empty() && !app.history.can_redo());
    assert_eq!(names(&app), ["Cube", "Cone"]);
    // Its steps are the person's to take back, one by one.
    let steps = app.history.cursor();
    let Some(label) = app.history.last().map(|step| step.label.clone()) else {
        panic!("no step")
    };
    assert_eq!(label, "Add Primitive");
    app.undo();
    assert_eq!(
        (names(&app), app.history.cursor()),
        (vec!["Cube"], steps - 1)
    );

    // And into a mode, with what it edits open.
    let line = "kreate.ops.mesh.subdivide(object=\"Cube\")";
    held(&mut app, "run", json!({ "script": line }));
    assert_eq!(
        waiting(&app),
        ["changed Cube · steps: Subdivide, Edit Mode"]
    );
    assert!(app.edit.is_empty() && app.op_ctx.mode == OpMode::RESTING);
    decide(&mut app, true);
    assert!(app.op_ctx.mode.edits_elements() && open_well(&app));
}

/// What the person is drawing is theirs. A script that leaves the sketch had
/// the stroke for a step of its own, and a point set since was lost.
#[test]
fn a_stroke_under_way_is_not_the_scripts() {
    use kreate::sketching::Tool;
    let mut app = asking();
    app.run_op_with("draft.new", &[]);
    app.set_mode(OpMode::Sketch);
    assert_eq!(app.op_ctx.mode, OpMode::Sketch);
    app.sketching.take(Tool::Line);
    let at = glam::DVec2::new;
    app.sketching.clicks = vec![(at(0.0, 0.0), 0), (at(1.0, 0.0), 0)];
    let drawn = |app: &App| {
        let drawings = app.doc.objects().filter_map(|(_, o)| o.drawing.as_ref());
        drawings.map(|d| d.entities.len()).sum::<usize>()
    };
    let grain = "kreate.ops.image.generate(kind=\"noise\", size=16)";
    held(&mut app, "run", json!({ "script": grain }));
    decide(&mut app, true);
    assert_eq!(app.doc.images().count(), 1);
    assert_eq!((app.sketching.clicks.len(), drawn(&app)), (2, 0), "goes on");

    let out = format!("kreate.ops.object.mode_set(mode=\"object\")\n{ADD_A_CUBE}");
    held(&mut app, "run", json!({ "script": out }));
    let line = ["added Cube.001 · steps: Add Primitive, Object Mode"];
    assert_eq!(waiting(&app), line);
    assert_eq!((app.op_ctx.mode, drawn(&app)), (OpMode::Sketch, 0));
    app.sketching.clicks.push((at(1.0, 1.0), 0));
    decide(&mut app, true);
    assert_eq!(app.op_ctx.mode, OpMode::RESTING);
    assert!(app.sketching.clicks.is_empty() && drawn(&app) >= 2);
    assert!(names(&app).contains(&"Cube.001"));
}

/// A gesture puts the document back as it began on every move, and would take
/// with it what was applied under it.
#[test]
fn a_yes_waits_for_a_gesture_to_end() {
    let mut app = asking();
    app.run_op_with("sketch.new", &[]);
    let points = PropertyValue::Floats(vec![1.0, 1.0, 2.0, 1.0]);
    app.run_op_with("sketch.line", &[("points", points)]);
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    app.sketching.drag = Some(kreate::sketching::SketchDrag {
        points: vec![1, 2],
        anchor: glam::DVec2::new(1.5, 1.0),
        ..Default::default()
    });
    app.drive_sketch_drag(glam::DVec2::new(1.5, 2.0));
    assert!(app.mid_gesture());
    app.ui.answer_ai(true);
    app.settle_ai_pending();
    assert!(app.ui.ai_pending.is_some() && !names(&app).contains(&"Cube.001"));
    app.drive_sketch_drag(glam::DVec2::new(1.5, 3.0));
    assert!(app.cancel_sketch_drag());
    app.settle_ai_pending();
    assert!(app.ui.ai_pending.is_none() && names(&app).contains(&"Cube.001"));
}

/// A yes is to what was on the card when it was given. One that a gesture held
/// up was followed for whatever the assistant had put there by then.
#[test]
fn a_yes_is_to_what_was_on_the_card() {
    let folder = Folder::new("card");
    let path = folder.join("gone.kreate");
    let mut app = asking();
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    app.ui.answer_ai(true);
    let gone = "kreate.ops.object.delete(object=\"Cube\")";
    held(&mut app, "run", json!({ "script": gone }));
    app.settle_ai_pending();
    assert_eq!(names(&app), ["Cube"]);
    assert_eq!(waiting(&app), ["removed Cube · steps: Delete Objects"]);
    assert!(app.ui.ai_pending_decision.is_none());

    // Nor is it one to what was added to it.
    app.ui.answer_ai(true);
    held(&mut app, "save", json!({ "path": path }));
    app.settle_ai_pending();
    assert_eq!((names(&app), waiting(&app).len()), (vec!["Cube"], 2));
    assert!(!path.exists());

    // What is decided is done before anything else is asked.
    app.ui.answer_ai(true);
    app.serve_arrivals();
    assert!(app.ui.ai_pending.is_none() && path.exists());
    assert_eq!(app.doc.object_count(), 0);
}

/// A joint that is played through its travel is only shown there. It goes back
/// before a yes is followed or anything else is done: a step had it half way,
/// and played again on its way it stayed where it was then.
#[test]
fn a_joint_on_its_way_is_put_back_first() {
    let mut app = asking();
    let slide = [
        ("kind", PropertyValue::Enum(3)),
        ("lower", PropertyValue::Float(-0.1)),
        ("upper", PropertyValue::Float(0.1)),
    ];
    app.run_op_with("object.add_joint", &slide);
    let joint = app.doc.selection.active.expect("the joint");
    let place = |app: &App| app.doc.object(joint).expect("it is there").transform;
    let was = place(&app);
    let play = |app: &mut App| {
        let name = app.doc.object(joint).expect("it is there").name.clone();
        let mut action = Action::new("app.joint_animate");
        action.params.set("joint", PropertyValue::Text(name));
        app.dispatch(&action);
        let (_, began, _) = app.joint_anim.as_mut().expect("on its way");
        let earlier = began.checked_sub(std::time::Duration::from_millis(500));
        *began = earlier.expect("this computer is on for longer");
        app.advance_joint_animation();
        assert_ne!(place(app), was);
    };
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    let things = app.doc.object_count();
    play(&mut app);
    decide(&mut app, true);
    assert_eq!((app.doc.object_count(), place(&app)), (things + 1, was));
    app.undo();
    assert_eq!((app.doc.object_count(), place(&app)), (things, was));

    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    play(&mut app);
    preview(&mut app, true);
    assert_eq!((app.doc.object_count(), place(&app)), (things + 1, was));
    preview(&mut app, false);

    play(&mut app);
    play(&mut app);
    app.run_op_with("object.add_empty", &[]);
    assert_eq!((app.doc.object_count(), place(&app)), (things + 1, was));
    assert!(app.joint_anim.is_none());
}

/// Nothing that was only tried has an identity in a shared session, where one
/// that is handed out is for good: the same script comes to the same still,
/// and is done at once.
#[test]
fn a_script_tried_in_a_shared_session_is_done_as_it_was_shown() {
    let mut app = asking();
    app.doc.set_uid_site(3);
    let last = |app: &App| app.doc.last_uid(DatablockKind::Object);
    let was = last(&app);
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    preview(&mut app, true);
    let shown = last(&app);
    preview(&mut app, false);
    assert!(shown != was && last(&app) == was);
    go_on(
        &mut app,
        "kreate.ops.object.set_transform(object=\"Cube\", location=(5, 0, 0))",
    );
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    assert_eq!(last(&app), shown);
}

/// Nobody goes into an object that somebody else is inside of. Nor is what a
/// script did there put in, though it was tried before they went in.
#[test]
fn a_script_does_not_go_where_somebody_else_is() {
    use kreate_collab::{Peer, Relay, RelayConfig, Role, Session};
    let relay = Relay::start("127.0.0.1:0", RelayConfig::default()).expect("a relay");
    let session = Session::join(&relay.addr().to_string(), "Me", "").expect("joined");
    let mut app = asking();
    app.session = Some(session);
    let (cube, _) = app.doc.objects().next().expect("the cube");
    let uid = app.doc.object_uid(cube).expect("its uid").raw();
    let line = "kreate.ops.mesh.subdivide(object=\"Cube\")";
    held(&mut app, "run", json!({ "script": line }));
    let session = app.session.as_mut().expect("the session");
    let other = Peer {
        site: 9,
        name: "Somebody".into(),
        color: [0; 3],
        role: Role::Editor,
    };
    session.peers.insert(9, other);
    session.locks.insert(uid, 9);
    let was = app.doc.clone();
    let told = too_late(&mut app);
    assert!(told.contains("Somebody is editing Cube"), "{told}");
    assert!(app.doc.unchanged_since(&was) && app.op_ctx.mode == OpMode::RESTING);
}

/// With the clock running, what goes by it is something else with every
/// picture, and nobody could ever say yes to it. The clock is stopped when it
/// is shown again; what does not go by it is done with the clock going on.
#[test]
fn the_clock_stops_for_a_script_that_goes_by_it() {
    let mut app = asking();
    let keys = r#"
kreate.ops.anim.keyframe_insert(object="Cube", frame=1)
kreate.ops.object.set_transform(object="Cube", location=(20, 0, 0))
kreate.ops.anim.keyframe_insert(object="Cube", frame=21)"#;
    go_on(&mut app, keys);
    app.playing = Some(std::time::Instant::now());
    app.set_frame(5.0);
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    app.set_frame(10.0);
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    assert!(app.playing.is_some());
    app.news_for_assistant();

    let there = "kreate.ops.object.add_primitive(shape=\"cone\", location=pos(\"Cube\"))";
    held(&mut app, "run", json!({ "script": there }));
    app.set_frame(15.0);
    let line = waiting(&app);
    assert_eq!(shown_again(&mut app), line);
    assert!(app.playing.is_none());
    decide(&mut app, true);
    let at = |name: &str| {
        let (_, it) = app.doc.objects().find(|(_, o)| o.name == name).expect(name);
        it.transform.translation
    };
    assert!(at("Cone") == at("Cube") && at("Cone").x > 1.0);
}

/// A saved document is one until the person says yes, whatever is tried on
/// it and looked at.
#[test]
fn a_saved_document_stays_saved_until_the_yes() {
    let folder = Folder::new("saved");
    let mut app = asking();
    app.save_to(folder.join("mine.kreate")).expect("saved");
    let saved = |app: &App| !app.file.is_modified(&app.doc);
    for script in [ADD_A_CUBE, "print(bbox(\"Cube\").max.z)"] {
        ask(&mut app, "run", json!({ "script": script })).expect("tried");
        assert!(saved(&app), "{script}");
    }
    preview(&mut app, true);
    app.tick_document();
    assert!(!app.shown_title.contains('*'), "{}", app.shown_title);
    preview(&mut app, false);
    assert!(saved(&app));
    decide(&mut app, false);
    assert!(saved(&app));
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    decide(&mut app, true);
    assert!(!saved(&app));

    // What is asked before it is closed is about the document, and not about
    // the proposal over it. One to delete everything had nothing to lose, and
    // the work under it went unasked.
    let nothing = "kreate.ops.object.delete(objects=[\"Cube*\"])";
    held(&mut app, "run", json!({ "script": nothing }));
    preview(&mut app, true);
    assert_eq!(app.doc.object_count(), 0);
    // A question is open already: nobody is here to answer another.
    app.asking = true;
    assert!(!app.confirm_discarding_changes("unsaved-what-quit"));
    assert!(!app.ai_preview_shown() && app.doc.object_count() == 2);
}

/// What arrives while a proposal is on show goes into the document, and not
/// into the picture of one, where it was gone with it.
#[test]
fn what_arrives_while_a_proposal_is_shown_is_kept() {
    let folder = Folder::new("arrives");
    let brick = folder.join("Red_brick");
    std::fs::create_dir_all(&brick).expect("made");
    a_picture(&brick.join("brick_color.png"), [150, 40, 30]);
    let mut app = asking();
    app.assets = Some(kreate::assets::Library::new(|| {}));
    app.ui.asset_folders = vec![folder.0.clone()];
    let brick = json!({ "kind": "material", "source": "local", "id": brick, "objects": ["Cube"] });
    app.bridge_call("add_asset", &brick).expect("asked for");
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    preview(&mut app, true);
    let start = std::time::Instant::now();
    while app.ai_arrived.is_empty() && start.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        app.serve_assets();
    }
    let told = app.ai_arrived.pop().expect("arrived");
    assert!(told.get("failed").is_none(), "{told}");
    assert!(!app.ai_preview_shown());
    let painted = |app: &App| {
        let (cube, _) = app.doc.objects().next().expect("the cube");
        let on = app.doc.material_id_at(cube, 0);
        on.and_then(|on| app.doc.material(on))
            .map(|m| m.name.clone())
    };
    assert_eq!(painted(&app).as_deref(), Some("Red brick"), "{told}");
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    assert_eq!(painted(&app).as_deref(), Some("Red brick"));
}

/// A picture is of what a yes would do now, whatever has been selected since.
#[test]
fn what_is_shown_in_the_view_is_what_is_said() {
    let mut app = asking();
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\")");
    held(
        &mut app,
        "run",
        json!({ "script": "kreate.ops.object.delete()" }),
    );
    assert_eq!(waiting(&app), ["removed Cone · steps: Delete Objects"]);
    let (cube, _) = app.doc.objects().next().expect("the cube");
    app.doc.selection.objects = vec![cube];
    app.doc.selection.active = Some(cube);
    preview(&mut app, true);
    assert_eq!(names(&app), ["Cone"]);
    assert_eq!(waiting(&app), ["removed Cube · steps: Delete Objects"]);
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cone"]);

    // One that cannot be done any more is not shown.
    held(
        &mut app,
        "run",
        json!({ "script": "kreate.ops.object.delete(object=\"Cone\")" }),
    );
    app.undo();
    app.run_script_reporting("kreate.ops.object.delete(object=\"Cone\")");
    app.ui.ai_pending.as_mut().expect("it waits").previewing = true;
    app.settle_ai_pending();
    assert!(!app.ai_preview_shown() && !app.ui.ai_pending.as_ref().expect("still").previewing);
    assert_eq!(names(&app), ["Cube"]);
}

/// A colour, a lamp and a key are in no object's place or shape. It was said of
/// them that nothing would change.
#[test]
fn what_is_in_no_shape_is_named_too() {
    let mut app = asking();
    app.run_script_reporting(PAINT_IT);
    let setup = r#"
kreate.ops.object.add_primitive(shape="cone")
kreate.ops.material.link(objects=["Cube", "Cone"], uid=UID)
kreate.ops.object.add_primitive(shape="uv_sphere", name="Bare")
kreate.ops.object.add_light(kind="point", name="Lamp", location=(0, 0, 3))"#;
    let (paint, _) = app.doc.materials().next().expect("Paint");
    let uid = app.doc.material_uid(paint).expect("its uid").raw();
    let done = app.run_script_reporting(&setup.replace("UID", &format!("\"{uid}\"")));
    assert!(done.iter().all(|l| l.result.is_ok()));
    let was = names(&app).len();
    for (line, says) in [
        (
            "kreate.ops.material.set_properties(object=\"Cube\", color=\"#3B2416\")",
            "changed Cube, Cone · steps: Set Material",
        ),
        (
            "kreate.ops.light.set_properties(object=\"Lamp\", intensity=600)",
            "changed Lamp · steps: Set Light",
        ),
        (
            "kreate.ops.anim.keyframe_insert(object=\"Bare\")",
            "changed Bare · steps: Insert Keyframe",
        ),
        (
            "kreate.ops.object.select(name=\"Cone\")",
            "steps: Select Object",
        ),
    ] {
        app.ui.ai_pending = None;
        held(&mut app, "run", json!({ "script": line }));
        assert_eq!(waiting(&app), [says]);
    }
    assert_eq!(names(&app).len(), was);
    // Whatever things are called, it is a line to read.
    app.ui.ai_pending = None;
    let long = format!("a\\n\\nb{}", "c".repeat(5000));
    let line = format!("kreate.ops.object.add_primitive(shape=\"cube\", name=\"{long}\")");
    held(&mut app, "run", json!({ "script": line }));
    let line = &waiting(&app)[0];
    assert!(line.chars().count() < 300 && !line.contains('\n'), "{line}");
}

/// Lines that are asked for after an undo are tried as if it were done, and
/// everything is where it was afterwards: the person can still redo what they
/// had undone.
#[test]
fn a_script_is_tried_after_the_undo_that_waits_before_it() {
    let mut app = asking();
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\")");
    app.undo();
    let steps = |app: &App| -> Vec<u64> {
        let steps = app.history.entries().iter();
        steps.map(|step| step.serial()).collect()
    };
    let (was, all) = (app.doc.clone(), steps(&app));
    let as_it_was = |app: &App| {
        assert!(app.doc.changes_since(&was).is_empty());
        assert_eq!((app.history.cursor(), steps(app)), (1, all.clone()));
    };
    held(&mut app, "undo", json!({}));
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    let undo = "Undo, steps: 1 (Add Primitive)";
    let lines = [undo, "added Cube · steps: Add Primitive"];
    assert_eq!(waiting(&app), lines, "tried beside the cube that goes");
    as_it_was(&app);
    // The picture is of both, and made again it is the same.
    preview(&mut app, true);
    assert_eq!(names(&app), ["Cube"]);
    preview(&mut app, false);
    as_it_was(&app);
    app.doc.selection.clear();
    preview(&mut app, true);
    assert_eq!(
        (names(&app), waiting(&app)),
        (vec!["Cube"], lines.map(String::from).to_vec())
    );
    preview(&mut app, false);
    // One that fails can be mended, here as anywhere.
    decide(&mut app, false);
    held(&mut app, "undo", json!({}));
    let wrong = json!({ "script": "kreate.ops.object.add_primitive(shape=\"nothing\")" });
    let out = ask(&mut app, "run", wrong).expect("tried");
    assert!(out.get("pending_approval").is_none(), "{out}");
    as_it_was(&app);
    held(
        &mut app,
        "run",
        json!({ "fix": [{ "line": 1, "text": ADD_A_CUBE }] }),
    );
    assert_eq!(waiting(&app), lines);
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube"]);
    assert_eq!(app.history.cursor(), 1);
    assert!(!steps(&app).contains(&all[0]), "it is the new one");

    // And after a redo that waits.
    app.undo();
    held(&mut app, "redo", json!({}));
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    assert_eq!(waiting(&app)[1], "added Cube.001 · steps: Add Primitive");
    assert!(names(&app).is_empty() && app.history.can_redo());
    decide(&mut app, true);
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
}

/// What an assistant did before the person asked to be asked is not taken back
/// unasked either, nor are lines tried on another document than they are for.
#[test]
fn what_cannot_be_tried_as_it_would_be_done_is_refused() {
    let folder = Folder::new("refused");
    let mut app = asking();
    app.ui.chat_approve = false;
    let half = format!("{ADD_A_CUBE}\nkreate.ops.object.delete(object=\"Nobody\")");
    ask(&mut app, "run", json!({ "script": half })).expect("run");
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    app.ui.chat_approve = true;
    let fix = json!({ "fix": [{ "line": 2, "text": "" }] });
    let why = ask(&mut app, "run", fix.clone()).unwrap_err();
    assert!(why.contains("send it whole"), "{why}");
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    app.ui.chat_approve = false;
    ask(&mut app, "run", fix).expect("mended");
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    app.ui.chat_approve = true;

    let other = folder.join("other.kreate");
    app.save_to(other.clone()).expect("saved");
    held(&mut app, "open", json!({ "path": other }));
    let why = ask(&mut app, "run", json!({ "script": ADD_A_CUBE })).unwrap_err();
    assert!(why.contains("wait until they have decided"), "{why}");
    assert_eq!(waiting(&app).len(), 1);
    app.ui.ai_pending = None;

    // Nor is a key pressed for them: nobody can say what it does.
    let undo = json!({ "id": "edit.undo" });
    let why = ask(&mut app, "action", undo.clone()).unwrap_err();
    assert!(why.contains("cannot be shown"), "{why}");
    assert_eq!(names(&app), ["Cube", "Cube.001"]);
    app.ui.chat_approve = false;
    assert!(app.held_for_approval("action", &undo).is_none());
}

/// A material of the library is put on something, and that is said: it is not
/// what is active when it comes.
#[test]
fn a_material_is_shown_with_what_it_goes_on() {
    let mut app = asking();
    app.assets = Some(kreate::assets::Library::new(|| {}));
    let oak = |objects: Value| json!({ "kind": "material", "id": "oak", "objects": objects });
    let goes_on = |app: &mut App, objects: Value| -> Value {
        app.ui.ai_pending = None;
        held(app, "add_asset", oak(objects));
        app.ui.ai_pending.as_ref().expect("it waits").calls[0].params["objects"].clone()
    };
    assert_eq!(goes_on(&mut app, Value::Null), json!(["Cube"]));
    let line = "Add oak (polyhaven, material) from the asset library, onto: Cube";
    assert_eq!(waiting(&app), [line]);
    app.run_script_reporting("kreate.ops.object.add_primitive(shape=\"cone\")");
    assert_eq!(goes_on(&mut app, json!(["Cube"])), json!(["Cube"]));
    assert_eq!(waiting(&app), [line]);
    // Those that are called so now, and not what is called so by then.
    assert_eq!(goes_on(&mut app, json!(["C*"])), json!(["Cube", "Cone"]));
    assert!(waiting(&app)[0].ends_with("onto: Cube, Cone"));
    assert!(ask(&mut app, "add_asset", oak(json!(["Nobody"]))).is_err());
    app.doc.selection.clear();
    let why = ask(&mut app, "add_asset", oak(Value::Null)).unwrap_err();
    assert!(why.contains("name it in `objects`"), "{why}");
}

/// What is open is not thrown away for another document: not over work that is
/// not saved unless that was said, and with approval not before the yes.
#[test]
fn opening_another_document_loses_nothing_without_a_word() {
    let folder = Folder::new("open");
    let first = folder.join("first.kreate");
    let mut app = app();
    app.run_script_reporting(ADD_A_CUBE);
    app.bridge_call("save", &json!({ "path": first }))
        .expect("saved");
    app.run_script_reporting(ADD_A_CUBE);
    let open = json!({ "path": first });
    let why = app.bridge_call("open", &open).unwrap_err();
    assert!(why.contains("discard_unsaved"), "{why}");
    assert_eq!(app.doc.object_count(), 2);
    let anyway = json!({ "path": first, "discard_unsaved": true });
    app.bridge_call("open", &anyway).expect("opened");
    assert_eq!(app.doc.object_count(), 1);

    // Nothing is lost now, but it is theirs to say yes to all the same.
    app.ui.chat_approve = true;
    let was = app.doc_generation;
    held(&mut app, "open", anyway);
    assert_eq!(app.doc_generation, was, "opened before they said yes");
    decide(&mut app, true);
    assert!(app.doc_generation > was);
    assert!(ask(
        &mut app,
        "open",
        json!({ "path": folder.join("no.kreate") })
    )
    .is_err());
    assert!(waiting(&app).is_empty());
}

/// Files are written when they said yes, and one that is written over is
/// called that.
#[test]
fn a_file_is_saved_and_exported_when_they_said_yes() {
    let folder = Folder::new("write");
    let (file, model) = (folder.join("room"), folder.join("room.obj"));
    let mut app = asking();
    assert!(ask(&mut app, "save", json!({})).is_err(), "never saved");
    held(&mut app, "save", json!({ "path": file }));
    held(&mut app, "export", json!({ "path": model }));
    let [save, export] = &waiting(&app)[..] else {
        panic!("{:?}", waiting(&app));
    };
    assert!(save.starts_with("Save this document as") && save.contains("room.kreate"));
    assert!(export.starts_with("Export to"), "{export}");
    let saved = folder.join("room.kreate");
    assert!(!saved.exists() && !model.exists(), "before they said yes");
    decide(&mut app, true);
    assert!(saved.is_file() && model.is_file());

    held(&mut app, "export", json!({ "path": model }));
    held(&mut app, "save", json!({}));
    std::fs::copy(&saved, folder.join("other.kreate")).expect("copied");
    held(
        &mut app,
        "save",
        json!({ "path": folder.join("other.kreate") }),
    );
    let lines = waiting(&app);
    assert!(lines[0].starts_with("Export over the file"), "{lines:?}");
    assert!(lines[1].starts_with("Save this document as"), "{lines:?}");
    assert!(lines[2].contains("over another file"), "{lines:?}");
    // Nobody is asked about a file that cannot be made.
    let scan = json!({ "path": folder.join("scan.ply") });
    let why = ask(&mut app, "export", scan).unwrap_err();
    assert!(why.contains("is not written"), "{why}");
    // One that does not say where it is: that is shown.
    held(&mut app, "export", json!({ "path": "part.glb" }));
    let whole = std::path::absolute("part.glb").expect("a path");
    let line = &waiting(&app)[3];
    assert!(line.ends_with(whole.to_str().expect("text")), "{line}");
}

/// The document goes into the file that was shown, and over no other: it may
/// be another document's by the time they say yes.
#[test]
fn a_save_goes_where_it_was_shown_to_go() {
    let folder = Folder::new("save");
    let (first, second) = (folder.join("first.kreate"), folder.join("second.kreate"));
    let mut app = asking();
    app.save_to(first.clone()).expect("saved");
    let was = std::fs::read(&first).expect("there");
    held(&mut app, "save", json!({}));
    assert!(waiting(&app)[0].contains("first.kreate"));
    app.run_script_reporting(ADD_A_CUBE);
    app.save_to(second.clone()).expect("saved as another");
    let told = too_late(&mut app);
    assert!(told.starts_with("first.kreate"), "{told}");
    assert!(std::fs::read(&first).expect("there") == was, "written over");
    assert_eq!(app.file.path(), Some(&*second));

    // A name that was free when it was shown, and is not any more.
    let third = folder.join("third.kreate");
    held(&mut app, "save", json!({ "path": third }));
    assert!(waiting(&app)[0].starts_with("Save this document as"));
    std::fs::write(&third, "theirs").expect("written");
    too_late(&mut app);
    assert_eq!(std::fs::read_to_string(&third).expect("there"), "theirs");
    // And shown for what it is, it is theirs to say yes to.
    held(&mut app, "save", json!({ "path": third }));
    assert!(waiting(&app)[0].contains("over another file"));
    decide(&mut app, true);
    assert_eq!(app.file.path(), Some(&*third));
}

/// An export puts files beside the one it is asked for: those that are there
/// are named too, and one that nobody named is not written over.
#[test]
fn an_export_names_every_file_it_goes_over() {
    let folder = Folder::new("beside");
    let (model, paint) = (folder.join("crate.obj"), folder.join("crate.mtl"));
    let mut app = asking();
    app.run_script_reporting(PAINT_IT);
    std::fs::write(&paint, "theirs").expect("written");
    let theirs = |why: &str| {
        let kept = std::fs::read_to_string(&paint).expect("there");
        assert_eq!(kept, "theirs", "{why}");
        assert!(!model.exists(), "{why}");
    };
    // By a call that cannot wait: not at all.
    let export = json!({ "out_path": model });
    let why = ask(&mut app, "mhub_artifact_export", export).unwrap_err();
    assert!(why.contains("crate.mtl is there already"), "{why}");
    let export = json!({ "out_path": model, "object_uid": "Cube" });
    let why = ask(&mut app, "mhub_artifact_export", export).unwrap_err();
    assert!(why.contains("crate.mtl is there already"), "{why}");
    theirs("answered at once");

    held(&mut app, "export", json!({ "path": model }));
    let line = &waiting(&app)[0];
    assert!(line.ends_with("over files that are there: crate.mtl"));
    decide(&mut app, false);
    // Nobody was told of it: it came after they were asked.
    std::fs::remove_file(&paint).expect("gone");
    held(&mut app, "export", json!({ "path": model }));
    assert!(waiting(&app)[0].starts_with("Export to") && !waiting(&app)[0].contains("over"));
    std::fs::write(&paint, "theirs").expect("written");
    let told = too_late(&mut app);
    assert!(told.starts_with("crate.mtl"), "{told}");
    theirs("not told of");

    held(&mut app, "export", json!({ "path": model }));
    decide(&mut app, true);
    let written = std::fs::read_to_string(&paint).expect("there");
    assert!(written.contains("newmtl Paint"), "{written}");
    let picture = folder.join("crate_textures/Grain.png");
    assert!(model.is_file() && picture.is_file());
    held(&mut app, "export", json!({ "path": model }));
    let line = &waiting(&app)[0];
    let all = "over files that are there: Grain.png, crate.mtl, crate.obj";
    assert!(line.ends_with(all), "{line}");
    decide(&mut app, false);
}

/// Two stages in one folder have the same pictures beside them: the second
/// goes over what the first has just made, for the same yes.
#[test]
fn what_one_yes_wrote_it_may_write_again() {
    let folder = Folder::new("stages");
    let mut app = asking();
    app.run_script_reporting(PAINT_IT);
    for name in ["one.usda", "two.usda"] {
        held(&mut app, "export", json!({ "path": folder.join(name) }));
    }
    decide(&mut app, true);
    let news = app.news_for_assistant().expect("a decision").to_string();
    assert!(news.contains("applied by the person\""), "{news}");
    assert!(folder.join("one.usda").is_file() && folder.join("two.usda").is_file());
    assert!(folder.join("textures/Grain.png").is_file());
}

/// Which formats put files beside the one that is asked for is known without
/// making them.
#[test]
fn the_formats_in_parts_are_known() {
    let mut app = asking();
    app.run_script_reporting(PAINT_IT);
    for format in kreate::formats::EXPORT {
        for ending in format.extensions {
            let path = PathBuf::from(format!("a.{ending}"));
            // A drawing is all there is to these, and this scene has none.
            let Ok(made) = app.make_export(&path, false, 1.0) else {
                assert!(["dxf", "pdf"].contains(ending), "{ending}");
                continue;
            };
            let parts = made.files(&path).len() > 1;
            assert_eq!(parts, IN_PARTS.contains(ending), "{ending}");
        }
    }
}

/// A file is what it is called, and what it is asked to be where its name
/// does not say: one part as well as all there is.
#[test]
fn a_file_is_of_the_format_its_name_or_the_call_says() {
    let folder = Folder::new("format");
    let mut app = app();
    app.run_script_reporting(ADD_A_CUBE);
    let part = app.doc.objects().next().expect("a cube").1.uid.raw();
    let mut export = |name: &str, format: Option<&str>, one: bool| {
        let path = folder.join(name);
        let mut call = json!({ "out_path": path });
        if let Some(format) = format {
            call["format"] = json!(format);
        }
        if one {
            call["object_uid"] = json!(part);
        }
        let answer = app.bridge_call("mhub_artifact_export", &call)?;
        let start = std::fs::read(&path).expect("written");
        std::fs::remove_file(&path).expect("there");
        let format = answer["format"].as_str().expect("said").to_string();
        Ok::<_, String>((format, String::from_utf8_lossy(&start[..4]).into_owned()))
    };
    for one in [true, false] {
        for (name, asked, format, start) in [
            ("a.glb", None, "glb", "glTF"),
            ("a.glb", Some("step"), "glb", "glTF"),
            ("a.STP", None, "stp", "ISO-"),
            ("a.part", Some("STEP"), "step", "ISO-"),
            ("a.part", Some(".glb"), "glb", "glTF"),
            ("a", Some("glb"), "glb", "glTF"),
            ("a", None, "step", "ISO-"),
        ] {
            let made = export(name, asked, one);
            let want = (format.to_string(), start.to_string());
            assert_eq!(made, Ok(want), "{name} as {asked:?}");
        }
        for (name, asked) in [("a.ply", None), ("a.ply", Some("ply")), ("a", Some("doc"))] {
            let why = export(name, asked, one).unwrap_err();
            assert!(why.contains("is not written, only .glb"), "{why}");
            assert!(!folder.join(name).exists(), "{name}");
        }
    }
}

/// A call that needs its answer cannot wait, and so writes over nothing that
/// was there before; what it made itself it may make again.
#[test]
fn a_picture_is_not_written_over_a_file_of_the_persons() {
    let folder = Folder::new("over");
    let (theirs, new) = (folder.join("theirs.step"), folder.join("new.step"));
    std::fs::write(&theirs, "theirs").expect("written");
    let mut app = asking();
    let export = |path: &Path| json!({ "out_path": path, "format": "step" });
    let why = ask(&mut app, "mhub_artifact_export", export(&theirs)).unwrap_err();
    assert!(why.contains("is there already"), "{why}");
    let why = ask(&mut app, "mhub_snapshot", export(&theirs)).unwrap_err();
    assert!(why.contains("is there already"), "{why}");
    let why = ask(&mut app, "capture", json!({ "path": theirs })).unwrap_err();
    assert!(why.contains("is there already"), "{why}");
    let kept = std::fs::read_to_string(&theirs).expect("still there");
    assert_eq!(kept, "theirs");
    for _ in 0..2 {
        ask(&mut app, "mhub_artifact_export", export(&new)).expect("written");
    }
    // It is theirs from when they have worked on it, and a file it could not
    // make was never the assistant's.
    std::fs::write(&new, "theirs by now").expect("written");
    assert!(ask(&mut app, "mhub_artifact_export", export(&new)).is_err());
    let plan = folder.join("plan.dxf");
    let drawing = json!({ "out_path": plan });
    let why = ask(&mut app, "mhub_artifact_export", drawing.clone()).unwrap_err();
    assert!(why.contains("2D drawing"), "{why}");
    std::fs::write(&plan, "theirs").expect("written");
    let why = ask(&mut app, "mhub_artifact_export", drawing).unwrap_err();
    assert!(why.contains("is there already"), "{why}");
    // Not asked to be asked: as before.
    app.ui.chat_approve = false;
    ask(&mut app, "mhub_artifact_export", export(&theirs)).expect("written over");
}

/// What is asked for together waits together: a script after the calls that
/// wait and before those that follow it. Another script takes its place, and
/// the assistant is told.
#[test]
fn what_is_asked_for_together_is_decided_together() {
    let folder = Folder::new("together");
    let model = folder.join("both.obj");
    let mut app = asking();
    held(&mut app, "undo", json!({}));
    held(
        &mut app,
        "run",
        json!({ "script": "kreate.ops.object.add_primitive(shape=\"cone\", name=\"Hat\")" }),
    );
    held(&mut app, "export", json!({ "path": model }));
    let lines = waiting(&app);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].starts_with("Undo") && lines[1].contains("Hat"));
    assert!(lines[2].starts_with("Export"));
    decide(&mut app, true);
    assert_eq!(names(&app), ["Hat"], "the cube undone, then the hat made");
    let written = std::fs::read_to_string(&model).expect("exported");
    assert!(written.contains("Hat") && !written.contains("Cube"));

    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    held(&mut app, "save", json!({ "path": folder.join("a.kreate") }));
    let ball = "kreate.ops.object.add_primitive(shape=\"uv_sphere\", name=\"Ball\")";
    let out = ask(&mut app, "run", json!({ "script": ball })).expect("tried");
    let said = out["pending_approval"].as_str().expect("it waits");
    assert!(said.contains("not shown any more"), "{said}");
    let lines = waiting(&app);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("Ball"));
}

/// A script that only looks has nothing to be asked about, and one that only
/// selects has: it would be undone, and the next one build on it.
#[test]
fn a_script_that_only_looks_is_answered_at_once() {
    let mut app = asking();
    let look = json!({ "script": "print(bbox(\"Cube\").max.z)" });
    let out = ask(&mut app, "run", look).expect("run");
    assert!(out.get("pending_approval").is_none(), "{out}");
    assert!(out.get("rolled_back").is_none(), "{out}");
    assert!(waiting(&app).is_empty() && app.ai_tried.is_none());
    held(
        &mut app,
        "run",
        json!({ "script": "kreate.ops.object.mode_set(mode=\"edit\")" }),
    );
}

/// What waits can still be looked at after a script that only looked, and
/// after one that failed.
#[test]
fn what_waits_keeps_its_picture() {
    let mut app = asking();
    held(&mut app, "run", json!({ "script": ADD_A_CUBE }));
    let look = json!({ "script": "print(bbox(\"Cube\").max.z)" });
    ask(&mut app, "run", look).expect("run");
    let wrong = json!({ "script": "kreate.ops.object.add_primitive(shape=\"nothing\")" });
    let out = ask(&mut app, "run", wrong).expect("tried");
    assert!(out.get("pending_approval").is_none(), "{out}");
    assert_eq!(waiting(&app).len(), 1);
    app.ui.ai_pending.as_mut().expect("it waits").previewing = true;
    app.settle_ai_pending();
    assert!(app.ai_preview_shown());
    assert_eq!(app.doc.object_count(), 2);
    decide(&mut app, false);
    assert_eq!(app.doc.object_count(), 1);
}

/// The clock, the views and every question are answered at once; what is kept
/// is asked about.
#[test]
fn only_what_changes_something_is_asked_about() {
    /// The first call each tool makes.
    struct Asked(Option<String>);
    impl kreate_mcp::App for Asked {
        fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
            self.0.get_or_insert(method.to_string());
            Err("only the method is wanted".into())
        }
    }
    const LOOK: [&str; 23] = [
        "guide",
        "get_scene",
        "list_operators",
        "capture_viewport",
        "get_context",
        "get_history",
        "get_mesh",
        "get_sketch",
        "get_drawing",
        "get_sheet",
        "measure",
        "check_overlaps",
        "check_proportions",
        "compare_silhouette",
        "analyze_mesh",
        "check_rig",
        "search_assets",
        "generate_height_map",
        "generate_motion",
        "render_image",
        "mhub.info",
        "mhub.artifact_export",
        "mhub.snapshot",
    ];
    let folder = Folder::new("tools");
    let chair = a_model(&folder);
    let mut app = asking();
    app.run_script_reporting(ADD_A_CUBE);
    app.undo();
    app.assets = Some(kreate::assets::Library::new(|| {}));
    let mut tools: Vec<String> = kreate_mcp::tools()
        .as_array()
        .expect("a list")
        .iter()
        .map(|t| t["name"].as_str().expect("a name").to_string())
        .collect();
    for tool in LOOK {
        tools.retain(|t| t != tool);
        let mut asked = Asked(None);
        let message = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": {} },
        });
        kreate_mcp::handle(&message, &mut asked);
        if let Some(method) = asked.0 {
            let said = app.held_for_approval(&method, &json!({}));
            assert!(said.is_none(), "{tool}: {said:?}");
        }
    }
    for (tool, method, params) in [
        ("import_file", "import", json!({ "path": chair })),
        ("open_file", "open", json!({ "path": chair })),
        (
            "save_file",
            "save",
            json!({ "path": folder.join("x.kreate") }),
        ),
        (
            "export_file",
            "export",
            json!({ "path": folder.join("x.glb") }),
        ),
        (
            "add_asset",
            "add_asset",
            json!({ "kind": "model", "source": "local", "id": chair }),
        ),
        ("generate_model", "generate", json!({ "prompt": "a stool" })),
        ("undo", "undo", json!({})),
        ("redo", "redo", json!({})),
        ("environment", "environment", json!({ "name": "sunset" })),
        ("run_script", "run", json!({ "script": ADD_A_CUBE })),
    ] {
        tools.retain(|t| t != tool);
        app.ui.ai_pending = None;
        held(&mut app, method, params);
        assert_eq!(waiting(&app).len(), 1, "{tool}");
        assert!(!waiting(&app)[0].contains("chat-"), "{:?}", waiting(&app));
    }
    // The clock is moved at once, and a strip of an animation is not
    // switched; of either, one that is not there is told.
    tools.retain(|t| t != "timeline");
    for free in [json!({}), json!({ "frame": 3.0 }), json!({ "play": false })] {
        assert!(app.held_for_approval("timeline", &free).is_none());
    }
    let strip = json!({ "object": "Cube", "strip": 0, "mute": true });
    let said = app.held_for_approval("timeline", &strip);
    assert!(matches!(said, Some(Err(_))), "{said:?}");
    assert!(ask(&mut app, "environment", json!({ "name": "moon" })).is_err());
    assert!(
        tools.is_empty(),
        "whether the person is asked about these is not said: {tools:?}"
    );
}

/// An animation's strip is switched when they said yes, its other settings
/// kept.
#[test]
fn a_strip_is_switched_when_they_said_yes() {
    let mut app = asking();
    let id = app.doc.objects().next().expect("the cube").0;
    let walk = app.doc.add_action(Default::default());
    let mut strip = kreate_scene::nla::NlaStrip::new("Walk", walk, 1.0, (1.0, 25.0));
    strip.influence = 0.5;
    app.doc.object_mut(id).expect("the cube").nla.push(strip);
    let off = json!({ "object": "Cube", "strip": 0, "mute": true });
    held(&mut app, "timeline", off);
    assert_eq!(waiting(&app), ["Switch off an animation strip of Cube (0)"]);
    assert!(!app.doc.object(id).expect("the cube").nla[0].mute);
    decide(&mut app, true);
    let strip = &app.doc.object(id).expect("the cube").nla[0];
    assert!(strip.mute && strip.influence == 0.5);
}

/// No more waits than is read, and what is read is of a length to read.
#[test]
fn what_waits_is_of_a_length_that_is_read() {
    let mut app = asking();
    let long = "chair ".repeat(100_000);
    for _ in 0..MOST_WAITING {
        held(&mut app, "generate", json!({ "prompt": long }));
    }
    assert!(ask(&mut app, "generate", json!({ "prompt": "one more" })).is_err());
    assert_eq!(waiting(&app).len(), MOST_WAITING);
    assert!(waiting(&app).iter().all(|l| l.chars().count() < 300));

    assert_eq!(shown("a\nb\u{7}c"), "a b c");
    let path = format!("C:/{}/chair.obj", "folder/".repeat(50));
    let said = shown(&path);
    assert!(said.starts_with("C:/folder") && said.ends_with("chair.obj"));

    // Many things made are a number, after the first few.
    app.ui.ai_pending = None;
    let many = "for i in range(40):\n    kreate.ops.object.add_primitive(shape=\"cube\")";
    held(&mut app, "run", json!({ "script": many }));
    assert!(waiting(&app)[0].contains("+28"), "{:?}", waiting(&app));
}

/// Whether the person said yes is known here, and not from who asks: through
/// the socket itself, with everything a program on this computer can send.
#[test]
fn nobody_outside_can_say_that_the_person_said_yes() {
    use std::io::{BufRead as _, BufReader, Write as _};
    let folder = Folder::new("socket");
    let info = folder.join("bridge.json");
    let bridge = kreate::bridge::start(&info, || {}).expect("the socket opens");
    let record = std::fs::read_to_string(&info).expect("written");
    let record: Value = serde_json::from_str(&record).expect("json");
    let port = bridge.port;
    let mut app = asking();
    app.bridge = Some(bridge);
    let send = |app: &mut App, method: &str, params: Value| -> Value {
        let line = json!({ "token": record["token"], "method": method, "params": params });
        let asker = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
            writeln!(stream, "{line}").expect("sent");
            let mut answer = String::new();
            let _ = BufReader::new(stream).read_line(&mut answer);
            answer
        });
        while !asker.is_finished() {
            app.serve_bridge();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        serde_json::from_str(&asker.join().expect("asked")).expect("an answer")
    };
    let theirs = folder.join("theirs.png");
    std::fs::write(&theirs, "theirs").expect("written");
    for (method, params) in [
        ("undo", json!({ "approved": true })),
        ("run", json!({ "script": ADD_A_CUBE, "approved": true })),
        (
            "run",
            json!({ "script": ADD_A_CUBE, "approved": "added Cube.001 · steps: Add Primitive" }),
        ),
        (
            "import",
            json!({ "path": a_model(&folder), "approved": true }),
        ),
    ] {
        let answer = send(&mut app, method, params);
        assert!(answer["ok"]["pending_approval"].is_string(), "{answer}");
        assert_eq!(app.doc.object_count(), 1, "{method}");
    }
    assert!(app.importing.is_empty());
    let answer = send(
        &mut app,
        "render",
        json!({ "path": theirs, "approved": true }),
    );
    let why = answer["error"].as_str().expect("refused");
    assert!(why.contains("is there already"), "{why}");
    let answer = send(&mut app, "scene", json!({}));
    assert_eq!(answer["ok"]["objects"].as_array().map(Vec::len), Some(1));
}
