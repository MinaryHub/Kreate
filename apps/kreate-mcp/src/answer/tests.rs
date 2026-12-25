//! What of Kreate's answers is told, and how.

use super::*;

/// As the assistant's program reads it back.
fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

#[test]
fn a_number_is_as_short_as_it_can_be_said() {
    for (x, said) in [
        (f64::from(0.3_f32), "0.3"),
        (f64::from(1.4_f32), "1.4"),
        (0.1 + 0.2, "0.3"),
        (2.0, "2"),
        (-0.000_000_000_000_1, "0"),
        (0.012_345_678, "0.012346"),
        (0.001_234_567_8, "0.00123457"),
        (3.740_851_2e-5, "3.74085e-5"),
        (123_456.789_012, "123456.789012"),
        (-7.5, "-7.5"),
    ] {
        assert_eq!(text(&json!(x)), said, "{x}");
    }
    // What single precision left of a nought beside a one, and a small number
    // that is a number.
    assert_eq!(text(&json!([1.0, -4.371e-8, 0.0])), "[1,0,0]");
    assert_eq!(text(&json!([0.002, 0.0, 1.0])), "[0.002,0,1]");
    let turned = json!({ "rotation_degrees": [45.000_001_252_24, -0.000_001, 90.0] });
    assert_eq!(text(&turned), r#"{"rotation_degrees":[45,0,90]}"#);
}

#[test]
fn an_answer_is_json_with_what_is_read_first_before_the_rest() {
    let answer = json!({
        "zebra": 1, "name": "Table", "ok": true,
        "objects": [{ "size": [1, 2], "name": "A \"b\"" }, { "name": "C" }],
    });
    let said = text(&answer);
    assert_eq!(read(&said), answer);
    assert!(
        said.starts_with("{\"ok\":true,\n\"name\":\"Table\""),
        "{said}"
    );
    // A thing a line.
    assert!(
        said.contains("\n{\"name\":\"A \\\"b\\\"\",\"size\":[1,2]},\n{"),
        "{said}"
    );
}

/// An object as Kreate gives it whole.
fn whole_object(name: &str) -> Value {
    json!({
        "name": name, "uid": 7, "type": "mesh", "visible": true, "selected": false,
        "active": false, "parent": null, "collection": null,
        "location": [1.0, 2.0, 0.5], "rotation": [0.0, 0.0, 0.0],
        "rotation_degrees": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0],
        "world_position_mm": [1000.0, 2000.0, 500.0], "rotation_deg": [0.0, 0.0, 0.0],
        "dimensions": [f64::from(0.3_f32), 1.0, 1.0],
        "materials": [{ "name": "Oak", "uid": 3 }], "modifiers": [],
    })
}

fn a_scene(objects: Vec<Value>) -> Value {
    json!({
        "units": { "length": "m", "angle": "rad", "display_length": "mm" },
        "file": null, "cursor": [0.0, 0.0, 0.0],
        "object_count": objects.len(), "objects_listed": objects.len(),
        "objects": objects,
        "materials": [
            { "name": "Oak", "uid": 3, "roughness": 0.5, "metallic": 0.0, "alpha": 1.0,
              "emission": [1, 1, 1], "emission_strength_nits": 0.0 },
        ],
        "view": { "orthographic": false, "exposure_ev": 0.0, "metered": false,
                  "through_camera": null, "shading": "Material" },
        "last_operation": "kreate.ops.object.delete()",
    })
}

#[test]
fn what_goes_without_saying_is_not_said() {
    let told = scene(a_scene(vec![whole_object("Table")]));
    let same = json!({
        "display_length": "mm", "object_count": 1,
        "objects": [{
            "name": "Table", "uid": 7, "type": "mesh", "location": [1.0, 2.0, 0.5],
            "dimensions": [f64::from(0.3_f32), 1.0, 1.0], "materials": ["Oak"],
        }],
        "materials": [{ "name": "Oak", "uid": 3, "roughness": 0.5 }],
        "view": { "shading": "Material" },
        "last_operation": "object.delete()",
    });
    assert_eq!(told, same);
    // What is not as usual is.
    let mut odd = whole_object("Lid");
    odd["visible"] = json!(false);
    odd["parent"] = json!("Table");
    odd["scale"] = json!([2.0, 1.0, 1.0]);
    odd["rotation"] = json!([0.0, 0.0, std::f64::consts::FRAC_PI_2]);
    odd["rotation_degrees"] = json!([0.0, 0.0, 90.0]);
    odd["world_position_mm"] = json!([1000.0, 2000.0, 1250.0]);
    odd["rotation_deg"] = json!([0.0, 0.0, 90.000_1]);
    let told = scene(a_scene(vec![odd]));
    let lid = &told["objects"][0];
    assert_eq!(lid["visible"], false);
    assert_eq!(lid["scale"], json!([2.0, 1.0, 1.0]));
    assert_eq!(lid["rotation_degrees"], json!([0.0, 0.0, 90.0]));
    assert_eq!(lid["world_location"], json!([1.0, 2.0, 1.25]));
    // Radians say the same, and so does its turn in the world.
    assert!(lid.get("rotation").is_none() && lid.get("world_rotation_degrees").is_none());
    // Of two materials of one name each says which it is.
    let mut two = a_scene(vec![whole_object("Table")]);
    let again = two["materials"][0].clone();
    two["materials"].as_array_mut().expect("a list").push(again);
    let told = scene(two);
    assert_eq!(told["objects"][0]["materials"][0]["uid"], 3);
    // And an empty scene says that it is.
    assert_eq!(scene(a_scene(vec![]))["objects"], json!([]));
}

/// KOrchestra reads what it follows by its own keys.
#[test]
fn what_another_program_follows_stays_whole() {
    let mut followed = whole_object("Cylinder");
    followed["entity_uid"] = json!("ent:cyl_1");
    followed["engineering_kind"] = json!("air_cylinder");
    let told = scene(a_scene(vec![followed.clone()]));
    assert_eq!(told["objects"][0], followed);
}

/// What the scene gives of an object when it was asked in short.
fn in_short(name: &str, x: f64) -> Value {
    json!({
        "name": name, "uid": 7, "type": "mesh", "visible": true, "selected": false,
        "location": [x, 0.0, 0.0], "dimensions": [0.1, 0.1, 0.1], "parent": null,
        "world_position_mm": [x * 1000.0, 0.0, 0.0], "rotation_deg": [0.0, 0.0, 0.0],
    })
}

#[test]
fn a_long_scene_is_a_row_for_each() {
    let bolts = (0..30).map(|i| in_short(&format!("Bolt.{i:03}"), f64::from(i)));
    let mut all: Vec<Value> = bolts.collect();
    let mut plate = in_short("Plate", 0.0);
    plate["visible"] = json!(false);
    plate["rotation_deg"] = json!([0.0, 0.0, 30.0]);
    all.push(plate);
    let told = scene(a_scene(all));
    assert_eq!(told["by_name"], "30 Bolt, 1 Plate");
    assert_eq!(
        told["columns"].as_array().expect("columns").len(),
        COLUMNS.len()
    );
    let rows = told["objects"].as_array().expect("rows");
    // Its empty end is left off.
    assert_eq!(
        rows[2],
        json!(["Bolt.002", "mesh", [2.0, 0.0, 0.0], [0.1, 0.1, 0.1]])
    );
    let turned = json!([0.0, 0.0, 30.0]);
    assert_eq!(rows[30][4], turned);
    assert_eq!(rows[30][6], "hidden");
    // Names that are all their own are not counted besides.
    let own = ["Seat", "Back", "Arm", "Leg"].map(|n| in_short(n, 0.0));
    assert!(scene(a_scene(own.into())).get("by_name").is_none());
}

#[test]
fn a_rig_is_a_row_for_each_bone() {
    let bone = |name: &str, parent: Value, connected: bool| {
        json!({
            "name": name, "parent": parent, "connected": connected,
            "head": [0.0, 0.0, 1.0], "tail": [0.0, 0.0, 1.5],
        })
    };
    let mut hand = bone("Hand", json!("Arm"), true);
    hand["posed_head"] = json!([0.0, 0.1, 1.0]);
    hand["posed_tail"] = json!([0.0, 0.2, 1.5]);
    let mut rig = whole_object("Rig");
    rig["type"] = json!("armature");
    rig["bones"] = json!([bone("Arm", Value::Null, false), hand]);
    rig["animation"] = json!({ "from": 1, "to": 24, "bones": ["Arm", "Hand"] });
    let told = scene(a_scene(vec![rig]));
    assert_eq!(told["bones_are"], BONE);
    let rows = &told["objects"][0]["bones"];
    assert_eq!(
        rows[0],
        json!(["Arm", null, [0.0, 0.0, 1.0], [0.0, 0.0, 1.5]])
    );
    // It begins where the arm ends, posed too.
    let posed = json!({ "posed_tail": [0.0, 0.2, 1.5] });
    let hand = json!(["Hand", "Arm", [0.0, 0.0, 1.0], [0.0, 0.0, 1.5], posed]);
    assert_eq!(rows[1], hand);
    assert_eq!(told["objects"][0]["animation"]["bones"], "all");
}

#[test]
fn a_script_says_what_came_of_it_and_what_there_is_to_know() {
    let (told, failed) = run(json!({
        "lines": [
            { "at": 1, "line": "a", "ok": true, "result": "finished" },
            { "at": 2, "line": "b", "ok": true, "result": "finished: 3 left out (object mode)" },
            { "at": 3, "line": "b", "ok": true, "result": "finished: 3 left out" },
            { "at": 4, "line": "print(1)", "ok": true, "result": "1", "printed": true },
            { "at": 5, "line": "m", "ok": true, "result": "finished",
              "materials_created": [{ "name": "Oak", "uid": 4 }] },
        ],
        "active": "Table", "changes": { "added": ["Table"], "removed": [], "changed": [] },
        "rolled_back": null,
    }));
    assert!(!failed);
    let same = json!({
        "ok": true, "lines_run": 5, "active": "Table",
        "notes": [{ "line": [2, 3], "text": "b", "said": "3 left out" }],
        "printed": ["1"], "materials_created": { "Oak": 4 },
        "changes": { "added": ["Table"] },
    });
    assert_eq!(told, same);
}

#[test]
fn a_mistake_comes_first_with_how_it_is_mended() {
    let (told, failed) = run(json!({
        "lines": [
            { "at": 1, "line": "a", "ok": true, "result": "finished" },
            { "at": 7, "line": "b", "ok": false, "error": "no object is called \"Tabel\"" },
            { "at": 8, "line": "c", "ok": false, "error": "skipped: an earlier line failed" },
        ],
        "changes": {},
    }));
    assert!(failed);
    assert_eq!(told["ok"], false);
    let error = json!({ "line": 7, "text": "b", "error": "no object is called \"Tabel\"" });
    assert_eq!(told["errors"], json!([error]));
    assert_eq!(
        (&told["lines_run"], &told["lines_left"]),
        (&json!(1), &json!(1))
    );
    assert!(told["fix"].as_str().expect("how").contains("{\"line\": 7"));
    // Nothing changed, and that is not what there is to read.
    assert!(told.get("changes").is_none());
    let said = text(&told);
    assert!(said.find("errors") < said.find("lines_run"), "{said}");
}

#[test]
fn what_changed_is_told_by_what_is_not_the_same() {
    let table = json!({
        "name": "Table",
        "dimensions": [[1.4, 0.3, 0.05], [f64::from(1.4_f32), f64::from(0.3_f32), 0.05]],
        "rotation": [[0.0, 0.0, 0.0], [0.0, 0.0, std::f64::consts::FRAC_PI_2]],
    });
    let told = changed(json!({ "added": [], "changed": [table] }));
    let turned = json!([[0.0, 0.0, 0.0], [0.0, 0.0, 90.0]]);
    let same = json!({ "changed": [{ "name": "Table", "rotation_degrees": turned }] });
    assert_eq!(told, same);
    assert_eq!(changed(json!({ "added": [], "removed": [] })), "nothing");
    // Many are told by their kinds.
    let bolts: Vec<String> = (0..96).map(|i| format!("Bolt.{i:03}")).collect();
    let mut names = bolts.clone();
    names.push("Plate".into());
    let told = changed(json!({ "added": names }));
    assert_eq!(told["added"], json!(["Bolt.000 … Bolt.095 (96)", "Plate"]));
    let moved: Vec<Value> = bolts.iter().map(|n| json!({ "name": n })).collect();
    let told = changed(json!({ "changed": moved }));
    let list = told["changed"].as_array().expect("a list");
    assert_eq!(list.len(), CHANGED + 1);
    assert_eq!(list[CHANGED], "… and 36 more: 36 Bolt");
}

#[test]
fn what_the_person_did_is_told_in_short_too() {
    let mut answer = json!({
        "ok": true,
        THEIRS: {
            "steps": ["kreate.ops.object.delete()"],
            "changes": { "added": [], "removed": ["Lamp"] },
        },
    });
    also(&mut answer);
    let same = json!({ "steps": ["object.delete()"], "changes": { "removed": ["Lamp"] } });
    assert_eq!(answer[THEIRS], same);
    // Of an answer that is not given it goes into the one that is.
    let mut other = json!({ "ok": true });
    tell_news(&mut other, news(&answer));
    assert_eq!(other[THEIRS], same);
}

#[test]
fn where_the_user_is_and_what_was_done() {
    let told = context(json!({
        "mode": "object", "active": "Brick 4", "selected": ["Brick 4"], "frame": 1.0,
        "selected_elements": null, "cursor": [0.0, 0.0, 0.0],
        "last_operation": format!("kreate.ops.object.add_curve(points=[{}])", "0.0, ".repeat(99)),
        "view": { "eye": [1, 2, 3], "metered": false, "through_camera": null },
    }));
    let keys: Vec<&String> = told.as_object().expect("an object").keys().collect();
    assert_eq!(
        keys,
        [
            "active",
            "frame",
            "last_operation",
            "mode",
            "selected",
            "view"
        ]
    );
    assert_eq!(told["view"], json!({ "eye": [1, 2, 3] }));
    let last = told["last_operation"].as_str().expect("a line");
    assert!(last.starts_with("object.add_curve(") && last.chars().count() == LAST + 1);

    let step = |n: u32, line: &str| json!({ "step": n, "label": "x", "line": line });
    let mut answer = json!({
        "steps": 2, "cursor": 2, "evicted": 0, "can_undo": true, "can_redo": false,
        "done": [step(1, "kreate.ops.object.delete()"), step(2, "kreate.ops.edit.x()")],
        "undone": [],
    });
    let told = history(answer.clone());
    let same = json!({ "steps": 2, "done": ["1: object.delete()", "2: edit.x()"] });
    assert_eq!(told, same);
    // Stood back: where it stands, and what there is to redo.
    answer["cursor"] = json!(1);
    answer["can_redo"] = json!(true);
    answer["undone"] = json!([{ "label": "x", "line": "kreate.ops.edit.x()" }]);
    let told = history(answer);
    assert_eq!(
        (&told["cursor"], &told["can_redo"]),
        (&json!(1), &json!(true))
    );
    assert_eq!(told["undone"], json!(["edit.x()"]));

    let told = timeline(json!({
        "frame": 1.0, "animated": [
            { "object": "Ball", "strips": [],
              "action": { "name": "BallAction", "first_key": 1.0, "last_key": 97.0 } },
            { "object": "Rig", "strips": [{ "name": "Walk" }],
              "action": { "name": "Walk", "first_key": 1.0, "last_key": 25.0 } },
        ],
    }));
    let ball = json!({ "object": "Ball", "keys": { "first_key": 1.0, "last_key": 97.0 } });
    assert_eq!(told["animated"][0], ball);
    assert_eq!(told["animated"][1]["keys"]["name"], "Walk");
}

#[test]
fn an_operator_is_told_by_the_line_that_runs_it() {
    let said = operators(json!({
        "note": "the best two",
        "operators": [
            { "call": "kreate.ops.object.hide(unselected=False)", "does": "Hides it.",
              "left_out": "stays as it is", "params": ["unselected: the others instead"] },
            "object.show() - shows it again",
        ],
        "more": ["object.show_all()"],
        ARRIVED: [{ "asked_for": "oak" }],
    }));
    let same = "the best two\n\
                kreate.ops.object.hide(unselected=False)\n  Hides it. What is left out stays as \
                it is.\n  - unselected: the others instead\n\
                object.show() - shows it again\n\
                Others:\nobject.show_all()\n\
                {\"arrived_since_your_last_call\":[{\"asked_for\":\"oak\"}]}";
    assert_eq!(said, same);
}

#[test]
fn a_licence_all_share_is_said_once() {
    let one = |id: &str, licence: &str| {
        json!({ "id": id, "licence": licence, "animated": false, "author": "",
                "tags": ["oak", "wood", "a", "b", "c", "d", "e", "f", "g"] })
    };
    let told = found(json!({ "found": [one("a", "CC0"), one("b", "CC0")] }));
    assert_eq!(told["licence"], "CC0");
    let first = json!({ "id": "a", "tags": "oak wood a b c d e f" });
    assert_eq!(told["found"][0], first);
    let told = found(json!({ "found": [one("a", "CC0"), one("b", "CC BY")] }));
    assert!(told.get("licence").is_none());
    assert_eq!(told["found"][1]["licence"], "CC BY");
}

#[test]
fn a_mesh_is_rows_of_numbers() {
    let told = mesh(json!({
        "object": "Cube", "units": "m", "omitted": 0,
        "vertices": [{ "index": 0, "position": [0.0, 1.0, 2.0] }],
        "faces": [{ "index": 4, "vertices": [0, 1, 2], "normal": [0, 0, 1],
                    "center": [0, 0, 0.5] }],
    }));
    assert_eq!(told["vertices"], json!([[0, 0.0, 1.0, 2.0]]));
    let face = json!([4, [0, 1, 2], [0, 0, 1], [0, 0, 0.5]]);
    assert_eq!(told["faces"], json!([face]));
    assert!(told.get("units").is_none() && told.get("omitted").is_none());
}

#[test]
fn a_drawing_says_its_constraints_as_a_script_does() {
    let told = drawing(json!({
        "name": "Drawing", "current_layer": "0", "layers": [{ "name": "0" }],
        "entities": [
            { "id": 1, "layer": "0", "type": "curve", "construction": null,
              "curve": { "type": "line", "from": [0, 0], "to": [1, 0] } },
            { "id": 3, "layer": "Notes", "type": "dimension", "value": 1.0, "driving": true,
              "text_at": [0, 0], "refs": [[1, "end"], [2, "whole"]] },
        ],
        "constraints": [
            { "type": "coincident", "a": [1, "end"], "b": [2, "start"], "c": null },
            { "type": "distance", "a": [1, "whole"], "value": 0.5 },
        ],
    }));
    let line = json!({ "id": 1, "line": { "from": [0, 0], "to": [1, 0] } });
    assert_eq!(told["entities"][0], line);
    assert_eq!(told["entities"][1]["layer"], "Notes");
    assert_eq!(told["entities"][1]["refs"], "1.end 2");
    assert_eq!(told["constraints"][0], "0: coincident 1.end 2.start");
    // One with a number of its own is told as it is.
    assert_eq!(told["constraints"][1]["value"], 0.5);
    assert!(told.get("layers").is_none());
}

#[test]
fn what_is_too_long_ends_with_what_is_missing() {
    let many: Vec<Value> = (0..500)
        .map(|i| json!({ "name": format!("Thing {i}") }))
        .collect();
    let answer = json!({ "file": "a.kreate", "objects": many });
    let said = fitted(answer.clone(), 5_000, ": ask for some");
    assert!(said.chars().count() <= 5_000, "{}", said.chars().count());
    let back = read(&said);
    let left = back["objects"].as_array().expect("a list").len();
    assert!(left > 100);
    let missing = back["left_out"].as_str().expect("a note");
    assert!(missing.contains(&format!("the last {} of 500 `objects`", 500 - left)));
    assert!(missing.ends_with(": ask for some"), "{missing}");
    // What fits is given as it is.
    assert_eq!(read(&fitted(answer.clone(), 50_000, "")), answer);
    // One thing that is too long by itself is cut, and says so.
    let said = fitted(json!({ "text": "x".repeat(9_000) }), 5_000, "");
    assert!(said.ends_with("… (too long to give whole)") && said.chars().count() < 5_300);
}
