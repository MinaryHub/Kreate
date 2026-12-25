//! Keeping a conversation short enough to be read again at every step.
//!
//! Each service writes its messages down in its own way; what is asked of one
//! here (is it the person's own, does it hold a tool's result) knows them all.

use serde_json::{json, Value};

/// What stands in place of an older tool result.
const GONE: &str = "[an older result, left out to keep the conversation short]";
/// What stands in place of a picture the model does not take.
const UNSEEN: &str = "[a picture, which this model does not take]";
/// How the pictures of a tool are handed over where a tool's answer can only
/// be words: in a message as if from the person, that begins with this.
pub(crate) const PICTURES: &str = "[The pictures these calls gave:]";

/// Shortens a conversation of over `most` characters to `kept`: whole turns
/// from the front, then the older tool results of the turn under way. The
/// newest turn always stays.
///
/// Whole turns, because the services refuse a conversation in which a tool's
/// call and its result do not come as a pair, or which begins with an answer:
/// cut one message at a time, every message after that was refused until a new
/// chat was started. And well below `most`, because what a service has read it
/// keeps, and reads on from there for a fraction of the price: a conversation
/// cut a little at every step is read anew at every step.
pub(super) fn shorten(talk: &mut Vec<Value>, most: usize, kept: usize) {
    let mut long: usize = talk.iter().map(weight).sum();
    if long <= most {
        return;
    }
    while long > kept {
        let next = (1..talk.len()).find(|i| is_question(&talk[*i]));
        let Some(next) = next else { break };
        long -= talk.drain(..next).map(|m| weight(&m)).sum::<usize>();
    }
    let recent = talk.len().saturating_sub(4);
    for message in &mut talk[..recent] {
        if long <= kept {
            break;
        }
        let was = weight(message);
        forget_results(message);
        long -= was.saturating_sub(weight(message));
    }
    // Claude's thinking is signed for the conversation it was thought in, and
    // is refused in one that has been shortened. Left out, it is fine.
    for message in talk.iter_mut() {
        if let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) {
            let thinking = |b: &Value| b["type"] == "thinking" || b["type"] == "redacted_thinking";
            if !blocks.iter().all(thinking) {
                blocks.retain(|b| !thinking(b));
            }
        }
    }
}

/// How long a message is, a picture or a PDF counted as a page of words: its
/// base64 is megabytes, and would push out everything said around it.
fn weight(value: &Value) -> usize {
    const FILE: usize = 6_000;
    match value {
        Value::String(s) if s.starts_with("data:") => s.len().min(FILE),
        Value::String(s) => s.len(),
        Value::Array(items) => items.iter().map(weight).sum(),
        Value::Object(map) => {
            let is_file = map.get("type").is_some_and(|t| t == "base64")
                || (map.contains_key("data") && map.contains_key("mimeType"));
            if is_file {
                return FILE;
            }
            let each = map.iter().map(|(key, value)| match value {
                // Ollama's, bare base64.
                Value::Array(pictures) if key == "images" => pictures.len() * FILE,
                value => key.len() + weight(value),
            });
            each.sum()
        }
        _ => 4,
    }
}

/// The parts of a message, whichever way its service calls them.
fn parts<'a>(message: &'a mut Value, list: &str) -> impl Iterator<Item = &'a mut Value> {
    let parts = message.get_mut(list).and_then(Value::as_array_mut);
    parts.into_iter().flatten()
}

/// Whether a message is what the person said, and not what tools gave, which
/// some services take from the same side.
pub(super) fn is_question(message: &Value) -> bool {
    let has = |list: &str, test: &dyn Fn(&Value) -> bool| {
        let parts = message.get(list).and_then(Value::as_array);
        parts.is_some_and(|parts| parts.iter().any(test))
    };
    message["role"] == "user"
        && !has("content", &|b| {
            b["type"] == "tool_result" || b["text"] == PICTURES
        })
        && !has("parts", &|p| p.get("functionResponse").is_some())
}

/// Empties a message's tool results, leaving that there were some, and what
/// Ollama's thought when it asked for them.
fn forget_results(message: &mut Value) {
    if let Some(message) = message.as_object_mut() {
        message.remove("thinking");
    }
    if message["role"] == "tool" {
        message["content"] = json!(GONE);
        if let Some(message) = message.as_object_mut() {
            message.remove("images");
        }
    }
    if message["type"] == "function_call_output" {
        message["output"] = json!(GONE);
    }
    let pictures = message["content"][0]["text"] == PICTURES;
    if let (true, Some(parts)) = (pictures, message["content"].as_array_mut()) {
        parts.truncate(1);
    }
    for block in parts(message, "content") {
        if block["type"] == "tool_result" {
            block["content"] = json!(GONE);
        }
    }
    for part in parts(message, "parts") {
        if let Some(given) = part.get_mut("functionResponse") {
            given["response"] = json!({ "result": GONE });
            if let Some(given) = given.as_object_mut() {
                given.remove("parts");
            }
        }
    }
}

/// Takes the pictures that tools gave out of the conversation; whether there
/// were any. The person's own stay.
pub(super) fn forget_pictures(talk: &mut [Value]) -> bool {
    let mut any = false;
    let mut without = |list: &mut Value| {
        for item in list.as_array_mut().into_iter().flatten() {
            let (kind, words) = match item["type"].as_str() {
                Some("image") => ("text", "text"),
                Some("input_image") => ("input_text", "text"),
                Some("image_url") => ("text", "text"),
                _ => continue,
            };
            *item = json!({ "type": kind, words: UNSEEN });
            any = true;
        }
    };
    for message in talk.iter_mut() {
        if message["type"] == "function_call_output" {
            without(&mut message["output"]);
        }
        if message["content"][0]["text"] == PICTURES {
            without(&mut message["content"]);
        }
        for block in parts(message, "content") {
            if block["type"] == "tool_result" {
                without(&mut block["content"]);
            }
        }
    }
    for message in talk.iter_mut() {
        for part in parts(message, "parts") {
            if let Some(given) = part
                .get_mut("functionResponse")
                .and_then(Value::as_object_mut)
            {
                any |= given.remove("parts").is_some();
            }
        }
        if message["role"] == "tool" {
            if let Some(message) = message.as_object_mut() {
                any |= message.remove("images").is_some();
            }
        }
    }
    any
}
