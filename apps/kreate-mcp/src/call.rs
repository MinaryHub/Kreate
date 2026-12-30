//! A tool called: its arguments read as they were meant, Kreate asked, and its
//! answer told in few words, with pictures where there are any.

use serde_json::{json, Map, Value};

use crate::{answer, guide, tools, App};

type Fields = Map<String, Value>;

/// The longer side of a picture when nobody said: of one alone, and of each of
/// several. What an assistant pays for a picture goes by its area.
const ONE_PICTURE: u64 = 1024;
const OF_SEVERAL: u64 = 768;
/// How many vertices and faces of a mesh are told when nobody said.
const MESH_ROWS: u64 = 400;
/// The arguments of `run_script` that say what to look at when it has run.
const LOOKING: [&str; 4] = ["look", "only", "frames", "size"];

/// What a call comes to, as the protocol has it.
#[derive(Default)]
struct Told {
    content: Vec<Value>,
    failed: bool,
}

impl Told {
    fn text(text: impl Into<String>) -> Self {
        let mut told = Self::default();
        told.say(text);
        told
    }

    fn failed(why: impl Into<String>) -> Self {
        Self {
            failed: true,
            ..Self::text(why)
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        let text: String = text.into();
        self.content.push(json!({ "type": "text", "text": text }));
    }

    /// A picture, and what it is of.
    fn show(&mut self, (png, what): (Value, String)) {
        self.content
            .push(json!({ "type": "image", "data": png, "mimeType": "image/png" }));
        self.say(what);
    }
}

/// A tool call's result. A tool that ran and failed is a result with
/// `isError`, so the model reads why; only a tool that does not exist is a
/// protocol error.
pub fn call_tool(name: &str, args: &Value, app: &mut dyn App) -> Result<Value, (i64, String)> {
    let all = tools::tools();
    let mut listed = all.as_array().into_iter().flatten();
    let Some(tool) = listed.find(|t| t["name"] == name) else {
        return Err((-32602, format!("no tool called `{name}`")));
    };
    let nothing = Fields::new();
    let schema = tool["inputSchema"]["properties"].as_object();
    let schema = schema.unwrap_or(&nothing);
    let (params, strange) = arguments(schema, args);
    let mut told = ask(name, params, app).unwrap_or_else(Told::failed);
    // Another program reads its answers as they are, and nothing after them.
    if !strange.is_empty() && !name.starts_with("mhub.") {
        let takes: Vec<&str> = schema.keys().map(String::as_str).collect();
        told.say(match takes.is_empty() {
            true => format!(
                "{name} takes no arguments: `{}` was left out",
                strange.join("`, `")
            ),
            false => format!(
                "{name} takes no `{}`: that was left out. It takes {}.",
                strange.join("`, `"),
                takes.join(", ")
            ),
        });
    }
    Ok(json!({ "content": told.content, "isError": told.failed }))
}

// --- arguments ---------------------------------------------------------------

/// The arguments that the tool's own schema names, each as the schema has it,
/// and the names of the others.
///
/// Read off the schema rather than a list kept beside it, which was what left
/// a new parameter behind.
fn arguments(schema: &Fields, args: &Value) -> (Fields, Vec<String>) {
    let mut params = Fields::new();
    let mut strange = Vec::new();
    for (key, value) in args.as_object().into_iter().flatten() {
        if value.is_null() {
            continue;
        }
        // `view` for `views`, and `objects` where one is asked for.
        let other = match key.strip_suffix('s') {
            Some(one) => one.to_string(),
            None => format!("{key}s"),
        };
        let meant = [key.as_str(), other.as_str()]
            .into_iter()
            .find(|k| schema.contains_key(*k) && (*k == key || !args[*k].is_string()));
        match meant {
            Some(k) => {
                params.insert(k.to_string(), meant_by(value, &schema[k]));
            }
            None => strange.push(key.clone()),
        }
    }
    (params, strange)
}

/// `value` in the type its schema asks for, where there is no doubt what was
/// meant: "true" is a yes, and "front" where names are wanted is a list of it.
fn meant_by(value: &Value, schema: &Value) -> Value {
    // One that may be of several kinds is told apart where it is read.
    let Some(kind) = schema["type"].as_str() else {
        return value.clone();
    };
    let written = value.as_str().map(str::trim);
    match kind {
        "array" => {
            let items: Vec<Value> = match (value, written) {
                (Value::Array(items), _) => items.clone(),
                (_, Some(text)) if text.starts_with('[') => {
                    let read = serde_json::from_str(text).ok();
                    read.unwrap_or_else(|| vec![value.clone()])
                }
                (_, Some(text)) => {
                    let each = text.split(',').map(str::trim).filter(|t| !t.is_empty());
                    each.map(|t| json!(t)).collect()
                }
                _ => vec![value.clone()],
            };
            let each = items.iter().map(|i| meant_by(i, &schema["items"]));
            each.collect()
        }
        "boolean" => match (written.map(str::to_lowercase).as_deref(), value.as_i64()) {
            (Some("true" | "yes" | "1"), _) | (_, Some(1)) => json!(true),
            (Some("false" | "no" | "0" | ""), _) | (_, Some(0)) => json!(false),
            _ => value.clone(),
        },
        "integer" | "number" => {
            let number = value.as_f64().or_else(|| written?.parse().ok());
            match number {
                Some(x) if x.fract() == 0.0 && x.abs() < 1e15 => json!(x as i64),
                Some(x) => json!(x),
                None => value.clone(),
            }
        }
        "string" => match value {
            Value::Number(_) | Value::Bool(_) => json!(value.to_string()),
            Value::Array(items) => {
                let each = items.iter().map(|i| match i {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
                json!(each.collect::<Vec<_>>().join(", "))
            }
            _ => value.clone(),
        },
        "object" => match value {
            Value::Object(map) => {
                let each = map.iter();
                let each = each.map(|(k, v)| (k.clone(), meant_by(v, &schema["properties"][k])));
                Value::Object(each.collect())
            }
            _ => value.clone(),
        },
        _ => value.clone(),
    }
}

fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn how_many(params: &Fields, key: &str) -> usize {
    let list = params.get(key).and_then(Value::as_array);
    list.map_or(1, |l| l.len().max(1))
}

// --- answers -----------------------------------------------------------------

/// Asks what is asked for: the guide here, everything else of Kreate.
fn ask(name: &str, mut params: Fields, app: &mut dyn App) -> Result<Told, String> {
    let Some(method) = tools::method_of(name) else {
        let topic = params.get("topic").and_then(Value::as_str);
        return guide::answer(topic.unwrap_or_default()).map(Told::text);
    };
    Ok(match method {
        "scene" => Told::text(scene(params, app)?),
        "run" => run(params, app)?,
        "capture" => {
            let mut told = Told::default();
            let (shots, theirs) = pictures(params, app)?;
            shots.into_iter().for_each(|shot| told.show(shot));
            if let Some(theirs) = theirs {
                told.say(theirs);
            }
            told
        }
        "render" => rendered(app.call(method, params.into())?),
        "assets" => found(app.call(method, params.into())?),
        "silhouette" => {
            let mut answer = app.call(method, params.into())?;
            let png = taken(&mut answer, "png_base64");
            let mut told = Told::default();
            told.show((png, whole(answer)));
            told
        }
        "sheet" => {
            let mut answer = app.call(method, params.into())?;
            let png = taken(&mut answer, "png_base64");
            let what = whole(answer);
            let mut told = Told::default();
            match png.is_null() {
                true => told.say(what),
                false => told.show((png, what)),
            }
            told
        }
        "operators" => Told::text(answer::operators(app.call(method, params.into())?)),
        "mesh" => {
            params.entry("limit").or_insert(json!(MESH_ROWS));
            let rows = answer::mesh(app.call(method, params.into())?);
            Told::text(fitted(rows, "; selected=true gives those selected"))
        }
        "drawing" => Told::text(whole(answer::drawing(app.call(method, params.into())?))),
        "history" => Told::text(whole(answer::history(app.call(method, params.into())?))),
        "context" => Told::text(whole(answer::context(app.call(method, params.into())?))),
        "timeline" => Told::text(whole(answer::timeline(app.call(method, params.into())?))),
        // Another program's, which reads them by the letter.
        "mhub_info" | "mhub_artifact_export" | "mhub_snapshot" => {
            let answer = app.call(method, params.into())?;
            Told::text(serde_json::to_string_pretty(&answer).unwrap_or_default())
        }
        _ => Told::text(whole(app.call(method, params.into())?)),
    })
}

/// An answer as text, what the person did since the last one told in short.
fn whole(answer: Value) -> String {
    fitted(answer, "")
}

fn fitted(mut answer: Value, how: &str) -> String {
    answer::also(&mut answer);
    answer::fitted(answer, answer::MOST, how)
}

fn taken(answer: &mut Value, key: &str) -> Value {
    let map = answer.as_object_mut();
    map.and_then(|m| m.remove(key)).unwrap_or_default()
}

/// The scene, as long as it is worth reading: every object with all it has, or
/// a row for each when nobody said which it should be and there are many.
fn scene(params: Fields, app: &mut dyn App) -> Result<String, String> {
    const HOW: &str = ": objects=[\"Name*\"] or prefix= gives a part of them";
    let form = params.get("compact").cloned();
    let answer = app.call("scene", params.clone().into())?;
    if form == Some(json!(false)) {
        return Ok(fitted(answer, HOW));
    }
    let told = answer::scene(answer);
    let news = answer::news(&told);
    let text = fitted(told, HOW);
    let some = ["objects", "prefix", "selected"];
    let asked = form.is_some() || some.iter().any(|k| params.contains_key(*k));
    if asked || text.chars().count() <= answer::FULL_UP_TO {
        return Ok(text);
    }
    let mut params = params;
    params.insert("compact".into(), json!(true));
    let mut short = answer::scene(app.call("scene", params.into())?);
    // Told once by Kreate, and the first answer had it.
    answer::tell_news(&mut short, news);
    Ok(fitted(short, HOW))
}

/// Runs a script, and looks at what came of it if that was asked for.
fn run(mut params: Fields, app: &mut dyn App) -> Result<Told, String> {
    let mut looking = Fields::new();
    for key in LOOKING {
        if let Some(value) = params.remove(key) {
            looking.insert(key.into(), value);
        }
    }
    let tried = params.get("dry_run") == Some(&json!(true));
    let answer = app.call("run", params.into())?;
    let waits = answer.get("pending_approval").is_some();
    let (said, failed) = answer::run(answer);
    let mut told = Told {
        failed,
        ..Told::text(whole(said))
    };
    // look=[] is not to look.
    let blind = looking.get("look") == Some(&json!([]));
    if looking.is_empty() || blind || failed || tried || waits {
        return Ok(told);
    }
    if let Some(look) = looking.remove("look") {
        looking.insert("views".into(), look);
    }
    match pictures(looking, app) {
        Ok((shots, _)) => shots.into_iter().for_each(|shot| told.show(shot)),
        Err(why) => told.say(format!("the script ran, but there is no picture: {why}")),
    }
    Ok(told)
}

/// A picture as the protocol wants it, and what it is of.
type Picture = (Value, String);

/// Pictures of the scene as it is, and what else the answer said.
fn pictures(
    mut params: Fields,
    app: &mut dyn App,
) -> Result<(Vec<Picture>, Option<String>), String> {
    let several = how_many(&params, "views") * how_many(&params, "frames") > 1;
    let size = if several { OF_SEVERAL } else { ONE_PICTURE };
    params.entry("size").or_insert(json!(size));
    let first = |key: &str| params.get(key).and_then(|v| v.get(0)).cloned();
    let (view, frame) = (first("views"), first("frames"));
    let by_camera = params.get("camera").is_some_and(|c| *c != json!(false));
    let mut answer = app.call("capture", params.into())?;
    let mut shots = match taken(&mut answer, "shots") {
        Value::Array(shots) => shots,
        _ => {
            // One alone comes without saying what it is.
            let mut only = answer.clone();
            only["view"] = match view {
                None if by_camera => json!("camera"),
                view => view.unwrap_or(json!("user")),
            };
            if let Some(frame) = frame {
                only["frame"] = frame;
            }
            answer = answer::news(&answer);
            vec![only]
        }
    };
    let shown = shots.iter_mut().map(|shot| {
        let png = taken(shot, "png_base64");
        let mut what = match text_of(shot, "view") {
            "user" | "" => "the user's view".to_string(),
            view => format!("{view} view"),
        };
        if let Some(frame) = shot.get("frame").filter(|f| !f.is_null()) {
            what.push_str(&format!(", frame {}", answer::text(frame)));
        }
        let side = |key: &str| shot.get(key).and_then(Value::as_u64).unwrap_or(0);
        what.push_str(&format!(", {} x {}", side("width"), side("height")));
        if let Some(path) = shot.get("path").and_then(Value::as_str) {
            what.push_str(&format!(", saved to {path}"));
        }
        (png, what)
    });
    let shown = shown.collect();
    answer::also(&mut answer);
    let more = answer.as_object().is_some_and(|m| !m.is_empty());
    Ok((shown, more.then(|| answer::text(&answer))))
}

/// A finished picture: the small copy, and where the whole is.
fn rendered(mut answer: Value) -> Told {
    let png = taken(&mut answer, "png_base64");
    let side = |key: &str| answer.get(key).and_then(Value::as_u64).unwrap_or(0);
    let mut what = format!(
        "rendered {} x {} at {} samples{} to {}",
        side("width"),
        side("height"),
        side("samples"),
        match answer.get("finished") == Some(&json!(false)) {
            true => " (stopped at the time limit)",
            false => "",
        },
        text_of(&answer, "path"),
    );
    let news = answer::news(&answer);
    if news.as_object().is_some_and(|m| !m.is_empty()) {
        what.push('\n');
        what.push_str(&whole(news));
    }
    let mut told = Told::default();
    told.show((png, what));
    told
}

/// What a search found, with the pictures of those that have one before it.
fn found(mut answer: Value) -> Told {
    let mut told = Told::default();
    if let Some(Value::Array(found)) = answer.get_mut("found") {
        for item in found.iter_mut() {
            let png = taken(item, "png_base64");
            if !png.is_null() {
                told.show((png, format!("above: {}", text_of(item, "id"))));
            }
        }
    }
    told.say(whole(answer::found(answer)));
    told
}

#[cfg(test)]
mod tests;
