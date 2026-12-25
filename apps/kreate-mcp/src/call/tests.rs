//! Tools called, with a stand-in for Kreate.

use super::*;
use crate::tests::{fake, fakes, Fake};

/// What a tool answers: its content, and whether it failed.
fn called(app: &mut Fake, tool: &str, args: Value) -> (Vec<Value>, bool) {
    let result = call_tool(tool, &args, app).expect("a tool there is");
    let content = result["content"].as_array().expect("content").clone();
    (content, result["isError"] == true)
}

fn texts(content: &[Value]) -> Vec<&str> {
    content.iter().filter_map(|c| c["text"].as_str()).collect()
}

fn a_picture() -> Value {
    json!({ "png_base64": "iVBORw0=", "width": 4, "height": 3 })
}

#[test]
fn a_tool_call_reaches_the_app_with_its_arguments_and_returns_text() {
    let mut app = fake(Ok(
        json!({ "lines": [{ "at": 1, "line": "x", "ok": true }] }),
    ));
    let args = json!({ "script": "kreate.ops.object.delete()", "stray": 1 });
    let (content, failed) = called(&mut app, "run_script", args);
    assert_eq!(app.asked[0].0, "run");
    let script = json!({ "script": "kreate.ops.object.delete()" });
    assert_eq!(app.asked[0].1, script);
    assert_eq!(content[0]["type"], "text");
    assert!(!failed);
    // What was not understood is said, and what would have been.
    let last = texts(&content).pop().expect("a word on it");
    assert!(
        last.contains("`stray`") && last.contains("dry_run"),
        "{last}"
    );
}

#[test]
fn mhub_tools_dispatch_to_expected_bridge_methods() {
    let mut app = fake(Ok(json!({ "app": "Kreate", "ok": true })));
    let (info, failed) = called(&mut app, "mhub.info", json!({}));
    assert!(!failed);
    assert_eq!(app.asked[0].0, "mhub_info");
    // Another program reads these: whole, and nothing beside them.
    let read: Value = serde_json::from_str(texts(&info)[0]).expect("JSON");
    assert_eq!(read, json!({ "app": "Kreate", "ok": true }));

    let export = json!({ "object_uid": "42", "out_path": "/tmp/part.step", "format": "step" });
    let (_, failed) = called(&mut app, "mhub.artifact_export", export.clone());
    assert!(!failed);
    assert_eq!(app.asked[1], ("mhub_artifact_export".into(), export));

    let snap = json!({ "out_path": "/tmp/view.png", "width": 800, "height": 600 });
    let (told, failed) = called(&mut app, "mhub.snapshot", snap);
    assert!(!failed);
    assert_eq!(app.asked[2].0, "mhub_snapshot");
    assert_eq!(app.asked[2].1["out_path"], "/tmp/view.png");
    assert_eq!(told.len(), 1);
}

/// A value such as its schema asks for.
fn fit_for(schema: &Value) -> Value {
    if let Some(one) = schema["enum"].get(0) {
        return one.clone();
    }
    let kind = match &schema["type"] {
        Value::Array(kinds) => &kinds[0],
        kind => kind,
    };
    match kind.as_str().expect("a type") {
        "string" => json!("one"),
        "boolean" => json!(true),
        "integer" => json!(3),
        "number" => json!(2.5),
        "array" => {
            let many = schema["minItems"].as_u64().unwrap_or(1);
            (0..many).map(|_| fit_for(&schema["items"])).collect()
        }
        "object" => {
            let entries = schema["properties"].as_object().into_iter().flatten();
            let entries = entries.map(|(k, s)| (k.clone(), fit_for(s)));
            Value::Object(entries.collect())
        }
        other => panic!("no such type: {other}"),
    }
}

/// Every argument a tool's schema names reaches the app, and one it does not
/// name does not: the list is the schema, not one kept beside it.
#[test]
fn every_schema_argument_is_forwarded_and_nothing_else() {
    for tool in tools::tools().as_array().expect("a list") {
        let name = tool["name"].as_str().expect("a name");
        let Some(method) = tools::method_of(name) else {
            assert_eq!(name, "guide", "only the guide needs no Kreate");
            continue;
        };
        let mut args = Fields::new();
        for (key, schema) in tool["inputSchema"]["properties"]
            .as_object()
            .into_iter()
            .flatten()
        {
            args.insert(key.clone(), fit_for(schema));
        }
        let mut given = args.clone();
        given.insert("stray".into(), json!(1));
        let mut app = fakes([("capture", Ok(a_picture())), ("*", Ok(json!({})))]);
        called(&mut app, name, given.into());
        assert_eq!(app.asked[0].0, method);
        if name == "run_script" {
            // What to look at is for the pictures, and none are taken of a
            // script that was only tried.
            LOOKING
                .iter()
                .for_each(|k| assert!(args.remove(*k).is_some()));
        }
        assert_eq!(app.asked[0].1, Value::Object(args), "{name}");
        assert_eq!(app.asked.len(), 1);
    }
}

#[test]
fn arguments_are_taken_as_they_were_meant() {
    let sent = |tool: &str, args: Value| -> Value {
        let mut app = fakes([("capture", Ok(a_picture())), ("*", Ok(json!({})))]);
        let (content, failed) = called(&mut app, tool, args);
        assert!(!failed, "{content:?}");
        app.asked.swap_remove(0).1
    };
    let front = json!({ "views": ["front"], "size": 512 });
    for given in [
        json!({ "views": ["front"], "size": 512 }),
        json!({ "views": "front", "size": "512" }),
        json!({ "view": "front", "size": 512.0 }),
        json!({ "views": "[\"front\"]", "size": "512", "only": null }),
    ] {
        assert_eq!(sent("capture_viewport", given), front);
    }
    let two = sent(
        "capture_viewport",
        json!({ "views": "front, right", "frames": "1, 24" }),
    );
    assert_eq!(two["views"], json!(["front", "right"]));
    assert_eq!(two["frames"], json!([1, 24]));
    // A camera is a yes or a name.
    let named = sent("capture_viewport", json!({ "camera": "Close-up" }));
    assert_eq!(named["camera"], "Close-up");
    let legs = sent("get_scene", json!({ "object": "Leg*", "compact": "false" }));
    assert_eq!(legs, json!({ "objects": ["Leg*"], "compact": false }));
    let leg = sent("get_mesh", json!({ "objects": ["Leg"], "faces": "yes" }));
    assert_eq!(leg["object"], "Leg");
    assert_eq!(leg["faces"], true);
    let fix = json!({ "fix": { "line": "7", "text": "x" } });
    assert_eq!(
        sent("run_script", fix),
        json!({ "fix": [{ "line": 7, "text": "x" }] })
    );
}

#[test]
fn a_failed_script_line_is_an_error_result_the_model_reads() {
    let line = json!({ "at": 1, "line": "x", "ok": false, "error": "no operator" });
    let mut app = fake(Ok(json!({ "lines": [line] })));
    let args = json!({ "script": "x", "look": ["user"] });
    let (content, failed) = called(&mut app, "run_script", args);
    assert!(failed);
    assert!(texts(&content)[0].contains("no operator"));
    assert_eq!(app.asked.len(), 1, "no picture of what did not happen");
}

#[test]
fn a_script_comes_back_with_the_pictures_asked_for() {
    let done = json!({
        "lines": [{ "at": 1, "line": "x", "ok": true, "result": "finished" }],
        "changes": { "added": ["Leg"], "removed": [], "changed": [] },
    });
    let shots = json!({ "shots": [
        { "view": "front", "frame": 1.0, "width": 4, "height": 3, "png_base64": "one" },
        { "view": "front", "frame": 12.0, "width": 4, "height": 3, "png_base64": "two" },
    ] });
    let mut app = fakes([("run", Ok(done.clone())), ("capture", Ok(shots))]);
    let args = json!({ "script": "x", "look": "front", "frames": [1, 12], "only": ["Leg"] });
    let (content, failed) = called(&mut app, "run_script", args);
    assert!(!failed);
    assert_eq!(app.asked[0].1, json!({ "script": "x" }));
    let looked = json!({ "views": ["front"], "frames": [1, 12], "only": ["Leg"], "size": 768 });
    assert_eq!(app.asked[1], ("capture".into(), looked));
    let kinds: Vec<&str> = content.iter().filter_map(|c| c["type"].as_str()).collect();
    assert_eq!(kinds, ["text", "image", "text", "image", "text"]);
    assert_eq!(texts(&content)[2], "front view, frame 12, 4 x 3");
    // One alone is of the view the user has.
    let mut app = fakes([("run", Ok(done.clone())), ("capture", Ok(a_picture()))]);
    let args = json!({ "script": "x", "size": 300 });
    let (content, _) = called(&mut app, "run_script", args);
    assert_eq!(app.asked[1].1, json!({ "size": 300 }));
    assert_eq!(texts(&content)[1], "the user's view, 4 x 3");
    // What cannot be seen does not undo what was done.
    let blind = Err("the window is minimised".to_string());
    let mut app = fakes([("run", Ok(done.clone())), ("capture", blind)]);
    let args = json!({ "script": "x", "look": ["user"] });
    let (content, failed) = called(&mut app, "run_script", args);
    assert!(!failed);
    assert!(texts(&content)[1].contains("minimised"));
    // Tried only, or waiting for a yes: nothing to see yet.
    let mut waits = done.clone();
    waits["pending_approval"] = json!("the user is asked");
    let look = json!({ "script": "x", "look": ["user"] });
    let tried = json!({ "script": "x", "look": ["user"], "dry_run": true });
    let blind = json!({ "script": "x", "look": [], "size": 300 });
    for (answer, args) in [(done.clone(), tried), (waits, look), (done, blind)] {
        let mut app = fake(Ok(answer));
        called(&mut app, "run_script", args);
        assert_eq!(app.asked.len(), 1);
    }
}

#[test]
fn kreate_not_running_is_a_tool_error_and_not_a_protocol_error() {
    let mut app = fake(Err("Kreate is not running".into()));
    let (content, failed) = called(&mut app, "get_scene", json!({}));
    assert!(failed);
    assert!(texts(&content)[0].contains("not running"));
}

#[test]
fn a_capture_comes_back_as_an_image() {
    let mut app = fake(Ok(a_picture()));
    let (content, failed) = called(&mut app, "capture_viewport", json!({}));
    assert!(!failed);
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["mimeType"], "image/png");
    assert_eq!(content[0]["data"], "iVBORw0=");
    assert_eq!(app.asked[0].1, json!({ "size": 1024 }));
    let (content, _) = called(&mut app, "capture_viewport", json!({ "camera": true }));
    assert_eq!(texts(&content), ["camera view, 4 x 3"]);
    let mut saved = a_picture();
    saved["path"] = json!("C:/a.png");
    let (content, _) = called(
        &mut fake(Ok(saved)),
        "capture_viewport",
        json!({ "views": ["top"] }),
    );
    assert_eq!(texts(&content), ["top view, 4 x 3, saved to C:/a.png"]);
}

#[test]
fn the_guide_is_told_without_kreate() {
    let mut app = fakes([]);
    let (content, failed) = called(&mut app, "guide", json!({ "topics": ["cad", "script"] }));
    assert!(!failed);
    let told = texts(&content)[0];
    assert!(
        told.contains("feature.extrude") && told.contains("bbox("),
        "{told}"
    );
    let (content, failed) = called(&mut app, "guide", json!({ "topic": "knitting" }));
    assert!(failed && texts(&content)[0].contains("- cad: "));
}

/// `n` objects as Kreate gives them, whole or in short.
fn a_scene(n: usize, whole: bool) -> Value {
    let object = |i: usize| {
        let mut o = json!({
            "name": format!("Bolt.{i:03}"), "type": "mesh", "parent": null,
            "location": [i, 0.0, 0.0], "dimensions": [0.01, 0.01, 0.03],
        });
        if whole {
            o["uid"] = json!(i);
            o["scale"] = json!([1.0, 1.0, 1.0]);
            o["bounds"] = json!({ "min": [i, 0.0, 0.0], "max": [i, 1.0, 1.0] });
            o["modifiers"] = json!(["bevel(width=0.001, segments=3)"]);
        }
        o
    };
    json!({ "object_count": n, "objects": (0..n).map(object).collect::<Vec<_>>() })
}

#[test]
fn a_long_scene_comes_short_unless_it_was_asked_for_whole() {
    struct Scene(Vec<Value>);
    impl App for Scene {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert_eq!(method, "scene");
            let whole = params.get("compact") != Some(&json!(true));
            let mut scene = a_scene(400, whole);
            // Told once.
            if self.0.is_empty() {
                scene["arrived_since_your_last_call"] = json!([{ "added": [{ "name": "Oak" }] }]);
            }
            self.0.push(params);
            Ok(scene)
        }
    }
    let told = |args: Value| {
        let mut app = Scene(Vec::new());
        let result = call_tool("get_scene", &args, &mut app).expect("told");
        let text = result["content"][0]["text"].as_str().expect("text");
        assert!(text.chars().count() <= answer::MOST + 200);
        assert!(text.contains("Oak"), "what came is told");
        (serde_json::from_str::<Value>(text).expect("JSON"), app.0)
    };
    let (short, asked) = told(json!({}));
    assert_eq!(asked, [json!({}), json!({ "compact": true })]);
    assert_eq!(short["objects"].as_array().map(Vec::len), Some(400));
    assert_eq!(short["by_name"], "400 Bolt");
    let (whole, asked) = told(json!({ "prefix": "Bolt" }));
    assert_eq!(asked, [json!({ "prefix": "Bolt" })]);
    assert!(whole["objects"][0]["modifiers"].is_array());
    let (_, asked) = told(json!({ "compact": false }));
    assert_eq!(asked.len(), 1);
}

#[test]
fn what_a_search_found_comes_with_its_pictures() {
    let mut app = fake(Ok(
        json!({ "source": "polyhaven", "kind": "model", "found": [
        { "id": "oak", "name": "Oak", "licence": "CC0", "tags": ["tree", "leaf"],
          "authors": [], "animated": false, "png_base64": "tree" },
        { "id": "elm", "name": "Elm", "licence": "CC0", "tags": [], "authors": ["A"],
          "animated": true },
    ] }),
    ));
    let (content, _) = called(&mut app, "search_assets", json!({ "kind": "model" }));
    assert_eq!(content[0]["data"], "tree");
    assert_eq!(texts(&content)[0], "above: oak");
    let list: Value = serde_json::from_str(texts(&content)[1]).expect("JSON");
    assert_eq!(list["licence"], "CC0");
    let oak = json!({ "id": "oak", "name": "Oak", "tags": "tree leaf" });
    let elm = json!({ "id": "elm", "name": "Elm", "authors": ["A"], "animated": true });
    assert_eq!(list["found"], json!([oak, elm]));
}

#[test]
fn a_render_says_where_the_whole_picture_is() {
    let mut app = fake(Ok(json!({
        "png_base64": "small", "width": 1920, "height": 1080, "samples": 64,
        "finished": false, "path": "C:/room.png",
    })));
    let (content, _) = called(&mut app, "render_image", json!({ "path": "C:/room.png" }));
    assert_eq!(content[0]["data"], "small");
    let what = "rendered 1920 x 1080 at 64 samples (stopped at the time limit) to C:/room.png";
    assert_eq!(texts(&content), [what]);
}
