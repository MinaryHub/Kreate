//! Kreate as an assistant has it: through the server it talks to, with the
//! application behind it.

use crate::tests::app;
use crate::App;
use kreate::formats::{Format, EXPORT, IMPORT};
use serde_json::{json, Value};

/// The application, without the socket between.
struct Here(App);

impl kreate_mcp::App for Here {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.0.bridge_call(method, &params)
    }
}

/// What a tool answers, as the assistant reads it, and whether it failed.
fn asked(here: &mut Here, tool: &str, args: Value) -> (String, bool) {
    let message = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": args },
    });
    let reply = kreate_mcp::handle(&message, here).expect("an answer");
    let content = reply["result"]["content"].as_array().expect("content");
    let texts: Vec<&str> = content.iter().filter_map(|c| c["text"].as_str()).collect();
    (texts.join("\n"), reply["result"]["isError"] == true)
}

/// The same, of a tool that has to answer, and in JSON.
fn told(here: &mut Here, tool: &str, args: Value) -> Value {
    let (text, failed) = asked(here, tool, args);
    assert!(!failed, "{tool}: {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{tool}: {e}: {text}"))
}

fn run(here: &mut Here, script: &str) -> Value {
    told(here, "run_script", json!({ "script": script }))
}

/// The object of a scene's answer that has this name.
fn named<'a>(scene: &'a Value, name: &str) -> &'a Value {
    let objects = scene["objects"].as_array().expect("objects");
    let found = objects.iter().find(|o| o["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {scene}"))
}

fn description(tool: &str) -> String {
    let tools = kreate_mcp::tools();
    let tools = tools.as_array().expect("a list");
    let tool = tools.iter().find(|t| t["name"] == tool).expect("the tool");
    tool["description"].as_str().expect("words").to_string()
}

/// Every script of the guide is one an assistant copies: it runs as it stands,
/// after those that come before it in its topic. And what is there then can
/// be asked about, in an answer that is read whole.
#[test]
fn every_script_of_the_guide_runs() {
    let topics = &kreate_mcp::guide::TOPICS;
    for topic in topics {
        let mut here = Here(app());
        // Two go on with the figure that rigging stood up.
        let rigging = topics.iter().find(|t| t.name == "rigging");
        let before = rigging.expect("rigging").scripts();
        let before = before.into_iter().find(|s| s.contains("name=\"Rig\""));
        let before = before.into_iter();
        let before = before.filter(|_| ["animation", "posing"].contains(&topic.name));
        for script in before.chain(topic.scripts()) {
            let (text, failed) = asked(&mut here, "run_script", json!({ "script": script }));
            assert!(!failed, "{}: {text}", topic.name);
        }
        for tool in ["get_scene", "get_context", "timeline", "get_history"] {
            let answer = told(&mut here, tool, json!({}));
            assert!(answer.get("left_out").is_none(), "{}: {tool}", topic.name);
        }
    }
}

/// The example told with run_script is the first thing an assistant copies.
#[test]
fn the_example_told_with_run_script_runs() {
    let told_of_it = description("run_script");
    let example = told_of_it.split("\n\n").find(|p| p.contains("def leg("));
    let mut here = Here(app());
    let answer = run(&mut here, example.expect("the example"));
    let names = json!(["Top", "Leg", "Leg.001", "Leg.002", "Leg.003"]);
    let mut added = answer["changes"]["added"].clone();
    added
        .as_array_mut()
        .expect("names")
        .sort_by_key(|n| n != "Top");
    assert_eq!(added, names, "{answer}");
    let scene = told(&mut here, "get_scene", json!({}));
    let top = named(&scene, "Top");
    let bevel = json!(["bevel(width=0.004, angle=0.5235988, segments=3)"]);
    assert_eq!(top["modifiers"], bevel);
    assert_eq!(top["materials"].as_array().map(Vec::len), Some(1));
}

/// A format the readers or the writers learn is one an assistant is told of.
#[test]
fn every_format_of_the_menus_is_one_the_tools_name() {
    for (tool, formats) in [("import_file", IMPORT), ("export_file", EXPORT)] {
        let words = description(tool).to_lowercase();
        let words: Vec<&str> = words.split(|c: char| !c.is_alphanumeric()).collect();
        for Format { name, extensions } in formats {
            // STEP goes by two endings and a .usd is a .usdc: one will do.
            let said = extensions.iter().any(|e| words.contains(e));
            assert!(said, "{tool} says nothing of {name}");
        }
    }
}

/// Lamps off the shelf, whom they light and what is in the air are told too.
#[test]
fn the_scene_tells_of_its_lamps() {
    let mut here = Here(app());
    run(
        &mut here,
        r#"
kreate.ops.object.add_primitive(name="Bottle", dimensions=(10cm, 10cm, 30cm))
kreate.ops.object.add_primitive(name="Table", dimensions=(1, 1, 5cm), location=(0, 0, -20cm))
kreate.ops.light.add_fixture(fixture="track_spot", name="Accent", location=(1, -1, 2), target=(0, 0, 0))
kreate.ops.light.set_power(lights="Accent", lumens=900)
kreate.ops.light.set_group(object="Accent", group="Accents")
kreate.ops.light.set_pattern(object="Accent", pattern="leaves")
kreate.ops.light.link(lights="Accent", objects="Bottle", what="light", reach="only")
kreate.ops.light.link(lights="Accent", objects="Table", what="shadow", reach="all_but")
kreate.ops.world.set_sky(elevation=20deg, azimuth=100deg, clouds=0.25)
kreate.ops.world.set_fog(on=True, visibility=80)
"#,
    );
    let scene = told(&mut here, "get_scene", json!({}));
    let lamp = &named(&scene, "Accent")["light"];
    assert_eq!(lamp["lumens"], 900, "{lamp}");
    assert_eq!(lamp["group"], "Accents");
    assert!(lamp["picture"].is_string(), "{lamp}");
    assert_eq!(lamp["lights"], json!({ "only": ["Bottle"] }));
    assert_eq!(lamp["shadows_of"], json!({ "all_but": ["Table"] }));
    assert!(lamp["temperature"].as_f64().is_some_and(|k| k > 1000.0));
    let world = &scene["world"];
    assert_eq!(world["sky"]["clouds"], 0.25, "{world}");
    assert_eq!(world["fog"]["visibility"], 80, "{world}");
}

/// What a script set, the scene tells under the names it was set by: so that
/// it can be written back, and only what is not as it comes.
#[test]
fn the_scene_tells_what_was_set_by_the_names_that_set_it() {
    let mut here = Here(app());
    run(
        &mut here,
        r#"
kreate.ops.object.add_primitive(name="Board", dimensions=(1, 1, 10cm), collection="Furniture", material="oak")
rough = kreate.ops.image.generate(kind="noise", output="height", size=64, name="Rough")
kreate.ops.material.set_image(map="roughness", uid=rough)
kreate.ops.object.modifier_add(kind="bevel", width=4mm, segments=3)
kreate.ops.object.modifier_add(kind="array", count=3)
kreate.ops.object.add_light(kind="spot", name="Lamp", location=(0, 0, 3), intensity=800, color=(1, 0.5, 0.25))
kreate.ops.object.add_camera(name="Shot", focal_length_mm=35, location=(0, -4, 1), look_at="Board")
kreate.ops.scene.camera_set(camera="Shot")
kreate.ops.world.set_properties(color=(0.5, 0.5, 1), strength=50)
kreate.ops.draft.new(plane="xy", name="Plan")
kreate.ops.draft.rectangle(a=(0, 0, 0), b=(2, 1, 0))
kreate.ops.object.add_curve(name="Path", points=[(0, 0, 0), (1, 0, 0), (1, 1, 0)])
"#,
    );
    let scene = told(&mut here, "get_scene", json!({}));
    let board = named(&scene, "Board");
    assert_eq!(board["collection"], "Furniture");
    let modifiers = board["modifiers"].as_array().expect("modifiers");
    let line = |i: usize| modifiers[i].as_str().expect("a line");
    assert!(line(0).starts_with("bevel(width=0.004, "), "{}", line(0));
    assert!(line(1).starts_with("array(count=3, "), "{}", line(1));
    // A picture of roughness alone is kept as the one of both that is drawn.
    let oak = &scene["materials"][0];
    let maps = json!({ "metallic_roughness": "Rough (packed)" });
    assert_eq!(oak["maps"], maps, "{oak}");
    let lamp = &named(&scene, "Lamp")["light"];
    assert_eq!(
        (&lamp["kind"], &lamp["intensity"]),
        (&json!("spot"), &json!(800))
    );
    assert_eq!(lamp["color"], json!([1, 0.5, 0.25]));
    assert!(lamp.get("exposure").is_none() && lamp.get("cast_shadow").is_none());
    assert_eq!(
        named(&scene, "Shot")["camera"],
        json!({ "focal_length_mm": 35 })
    );
    assert_eq!(scene["scene_camera"], "Shot");
    assert_eq!(scene["world"]["strength"], 50);
    assert_eq!(scene["world"]["color"], json!([0.5, 0.5, 1]));
    assert_eq!(named(&scene, "Plan")["type"], "drawing");
    let path = named(&scene, "Path");
    assert_eq!(path["type"], "curve");
    assert!(path["curve"].as_str().expect("a line").contains("3 points"));
    // A place in each region it closes, for feature.extrude's seeds.
    let plan = told(&mut here, "get_drawing", json!({ "object": "Plan" }));
    let region = &plan["regions"][0];
    let seed: Vec<f64> = serde_json::from_value(region["seed"].clone()).expect("a place");
    assert!(
        (0.0..2.0).contains(&seed[0]) && (0.0..1.0).contains(&seed[1]),
        "{plan}"
    );
    // Some of them, by name; and a name that is not there is said.
    let some = told(
        &mut here,
        "get_scene",
        json!({ "objects": ["B*", "Lampe"] }),
    );
    assert_eq!(some["objects"].as_array().map(Vec::len), Some(1));
    let missing = some["not_found"][0].as_str().expect("said");
    assert!(
        missing.starts_with("Lampe") && missing.contains("Lamp"),
        "{missing}"
    );
}

/// A drawing sheet is made, looked at, told of and written.
#[test]
fn a_drawing_sheet_is_seen_and_written() {
    let dir = std::env::temp_dir().join(format!("kreate-sheets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let mut here = Here(app());
    let none = asked(&mut here, "get_sheet", json!({}));
    assert!(none.1 && none.0.contains("sheet.new"), "{}", none.0);
    run(
        &mut here,
        r#"
kreate.ops.scene.units_set(length="mm")
kreate.ops.object.add_primitive(name="Plate", dimensions=(80mm, 50mm, 10mm), location=(0, 0, 5mm))
kreate.ops.sheet.new(name="Plate", views="front, top", scale="1:1", title="Plate", number="P-1")
kreate.ops.sheet.add_size(view=1, kind="horizontal", points=[-40mm, -25mm, 10mm, 40mm, -25mm, 10mm], y=12, tolerance="±0.1")
kreate.ops.sheet.new(name="Second", views="front")
"#,
    );
    let scene = told(&mut here, "get_scene", json!({}));
    assert_eq!(scene["drawing_sheets"], json!(["Plate", "Second"]));
    let sheet = told(&mut here, "get_sheet", json!({ "sheet": "P-1" }));
    assert_eq!(sheet["views"].as_array().map(Vec::len), Some(2));
    assert_eq!(sheet["views"][1]["shows"], "top");
    assert_eq!(sheet["title_block"]["title"], "Plate");
    let size = &sheet["written"][0];
    assert_eq!((&size["id"], &size["view"]), (&json!(3), &json!(1)));
    assert_eq!(size["says"], "80 ±0.1");
    assert!(size.get("lost").is_none() && sheet.get("png_base64").is_none());
    assert_eq!(sheet["width"], 1600);
    let words = json!({ "sheet": "Plate", "picture": false });
    assert!(told(&mut here, "get_sheet", words).get("width").is_none());
    // All of them in one PDF; one of them as a PDF, or as a DXF with its
    // sizes as dimensions.
    let mut write = |name: &str, sheet: Option<&str>| {
        let path = dir.join(name);
        let mut args = json!({ "path": path });
        if let Some(sheet) = sheet {
            args["sheet"] = json!(sheet);
        }
        let (said, failed) = asked(&mut here, "export_file", args);
        assert!(!failed, "{said}");
        std::fs::read(&path).expect("written")
    };
    let pages = |pdf: &[u8]| {
        let text = String::from_utf8_lossy(pdf);
        text.matches("/Type /Page").count() - text.matches("/Type /Pages").count()
    };
    assert_eq!(pages(&write("all.pdf", None)), 2);
    assert_eq!(pages(&write("one.pdf", Some("P-1"))), 1);
    let dxf = String::from_utf8(write("one.dxf", Some("Plate"))).expect("ASCII");
    assert!(dxf.matches("\nDIMENSION\n").count() >= 3);
    let to = json!({ "path": dir.join("one.glb"), "sheet": "Plate" });
    assert!(asked(&mut here, "export_file", to).1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder of a material's pictures is opened as a material and put on what
/// is named, and the scene says which pictures it is of.
#[test]
fn a_folder_of_textures_is_opened_as_a_material() {
    let dir = std::env::temp_dir().join(format!("kreate-oak-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    for (name, value) in [
        ("oak_color", [200, 150, 90]),
        ("oak_normal", [128, 128, 255]),
    ] {
        let picture = image::RgbImage::from_pixel(4, 4, image::Rgb(value));
        picture
            .save(dir.join(format!("{name}.png")))
            .expect("written");
    }
    let mut here = Here(app());
    let folder = dir.display().to_string().replace('\\', "/");
    let answer = run(
        &mut here,
        &format!(
            "kreate.ops.object.add_primitive(name=\"Board\")\n\
             kreate.ops.object.add_primitive(name=\"Other\")\n\
             kreate.ops.material.open(path=\"{folder}\", name=\"Oak\", object=\"Board\")"
        ),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let scene = told(&mut here, "get_scene", json!({}));
    assert_eq!(named(&scene, "Board")["materials"], json!(["Oak"]));
    assert!(named(&scene, "Other").get("materials").is_none());
    let oak = &scene["materials"][0];
    let maps = json!({ "base_color": "oak_color", "normal": "oak_normal" });
    assert_eq!(oak["maps"], maps, "{oak}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A painted part is told with what it is made of, and a material with what it
/// weighs and bears.
#[test]
fn a_part_is_told_by_what_it_is_made_of_and_looks_like() {
    let mut here = Here(app());
    let answer = run(
        &mut here,
        "kreate.ops.object.add_primitive(name=\"Cover\", dimensions=(1, 1, 1), location=(0, 0, 0), material=\"steel\")\n\
         kreate.ops.material.apply_appearance(object=\"Cover\", material=\"car_paint_red\")\n\
         kreate.ops.material.apply_appearance(object=\"Cover\", material=\"brass\", faces=[0, 0, 0.5])",
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let scene = told(&mut here, "get_scene", json!({ "compact": false }));
    let cover = named(&scene, "Cover");
    let slots = cover["materials"].as_array().expect("materials");
    let looks: Vec<_> = slots.iter().map(|m| &m["name"]).collect();
    assert_eq!(looks, ["Car Paint Red", "Brass"], "{cover}");
    assert_eq!(cover["made_of"], json!(["Steel", "Steel"]), "{cover}");
    let materials = scene["materials"].as_array().expect("materials");
    let steel = materials.iter().find(|m| m["name"] == "Steel");
    let steel = steel.expect("what it is made of is told");
    assert_eq!(steel["library"], "steel");
    assert!(steel["density_kg_m3"].as_f64() > Some(7000.0), "{steel}");
    assert!(steel["youngs_modulus"].as_f64() > Some(150.0), "{steel}");
    let weighed = told(&mut here, "measure", json!({ "objects": ["Cover"] }));
    let mass = weighed["objects"][0]["mass_kg"].as_f64().expect("a mass");
    assert!(
        mass > 7000.0,
        "a painted steel part weighs what steel does: {mass}"
    );
}
