//! The protocol, message by message.

use super::*;

/// Records what it was asked, and answers each method from a script.
pub(crate) struct Fake {
    pub asked: Vec<(String, Value)>,
    answers: Vec<(&'static str, Result<Value, String>)>,
}

impl App for Fake {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.asked.push((method.to_string(), params));
        let mut answers = self.answers.iter();
        let answer = answers.find(|(of, _)| *of == method || *of == "*");
        answer.expect("an answer for it").1.clone()
    }
}

/// One that answers everything alike.
pub(crate) fn fake(answer: Result<Value, String>) -> Fake {
    fakes([("*", answer)])
}

/// One that answers by what it is asked.
pub(crate) fn fakes<const N: usize>(answers: [(&'static str, Result<Value, String>); N]) -> Fake {
    Fake {
        asked: Vec::new(),
        answers: answers.into(),
    }
}

fn asked(app: &mut Fake, method: &str, params: Value) -> Value {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let reply = handle(&message, app).expect("a request is answered");
    assert_eq!(reply["id"], 1);
    reply
}

#[test]
fn initialize_answers_in_the_clients_version_when_it_knows_it() {
    let mut app = fake(Ok(json!({})));
    let known = json!({ "protocolVersion": "2025-03-26" });
    let reply = asked(&mut app, "initialize", known);
    assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(reply["result"]["serverInfo"]["name"], "kreate");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    let told = reply["result"]["instructions"].as_str().expect("told");
    assert!(told.contains("get_scene"));
    let newer = json!({ "protocolVersion": "2099-01-01" });
    let newer = asked(&mut app, "initialize", newer);
    assert_eq!(newer["result"]["protocolVersion"], PROTOCOL_VERSION);
}

#[test]
fn a_notification_gets_no_answer() {
    let mut app = fake(Ok(json!({})));
    let message = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert!(handle(&message, &mut app).is_none());
}

#[test]
fn twin_patch_notification_forwards_to_app_without_reply() {
    let mut app = fake(Ok(json!({ "ok": true })));
    let message = json!({
        "jsonrpc": "2.0",
        "method": "notifications/twin_patch",
        "params": {
            "project_id": "proj-1",
            "entity_uid": "ent:cyl_1",
            "layer": "cae",
            "op": "patch_layer",
            "patch_json": { "safety_factor": 2.4, "verdict": "pass" }
        },
    });
    let reply = handle(&message, &mut app);
    assert!(reply.is_none(), "a notification gets no JSON-RPC reply");
    assert_eq!(app.asked.len(), 1);
    assert_eq!(app.asked[0].0, "twin_patch");
    assert_eq!(app.asked[0].1["entity_uid"], "ent:cyl_1");
    assert_eq!(app.asked[0].1["layer"], "cae");
}

#[test]
fn every_tool_has_a_name_a_description_and_an_object_schema() {
    let mut app = fake(Ok(json!({})));
    let listed = asked(&mut app, "tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().expect("a list");
    assert!(tools.len() >= 9);
    for t in tools {
        assert!(t["name"].is_string());
        // Past some two thousand characters a client cuts it.
        let told = t["description"].as_str().expect("a description");
        let length = told.chars().count();
        assert!((1..2_000).contains(&length), "{}: {length}", t["name"]);
        assert_eq!(t["inputSchema"]["type"], "object");
    }
}

#[test]
fn an_unknown_tool_and_an_unknown_method_are_protocol_errors() {
    let mut app = fake(Ok(json!({})));
    let tool = asked(&mut app, "tools/call", json!({ "name": "nope" }));
    assert_eq!(tool["error"]["code"], -32602);
    let method = asked(&mut app, "resources/list", json!({}));
    assert_eq!(method["error"]["code"], -32601);
    assert!(app.asked.is_empty());
}

#[test]
fn workflows_are_offered_as_prompts_with_the_argument_filled_in() {
    let mut app = fake(Ok(json!({})));
    let list = asked(&mut app, "prompts/list", json!({}));
    let prompts = list["result"]["prompts"].as_array().expect("prompts");
    let names: Vec<&str> = prompts.iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(names.contains(&"rig_character") && names.contains(&"sculpt_to_reference"));
    let knight = json!({ "name": "rig_character", "arguments": { "character": "the knight" } });
    let got = asked(&mut app, "prompts/get", knight);
    let text = &got["result"]["messages"][0]["content"]["text"];
    let text = text.as_str().expect("text");
    assert!(text.starts_with("Rig the knight"), "{text}");
    let none = asked(&mut app, "prompts/get", json!({ "name": "nope" }));
    assert_eq!(none["error"]["code"], -32602);
    assert!(app.asked.is_empty(), "nothing asked of Kreate");
}
