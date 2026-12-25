//! Gemini, by Google's `streamGenerateContent`.

use serde_json::{json, Value};

use crate::attach::{Kind, Said};
use crate::talk::{Answer, Call, Done, Failed, Service, Tool, Wire};

pub(super) struct Gemini {
    url: String,
    key: String,
    model: String,
    effort: Option<String>,
    system: String,
    tools: Vec<Value>,
}

impl Gemini {
    pub fn new(
        base: &str,
        key: String,
        model: String,
        effort: Option<String>,
        system: String,
        tools: &[Tool],
    ) -> Self {
        let base = base.trim_end_matches('/').trim_end_matches("/v1beta");
        let declared = tools.iter().map(|tool| {
            let mut told = json!({ "name": tool.name, "description": tool.about });
            // Nothing to give is told by saying nothing of it.
            let takes = tool.takes["properties"].as_object();
            if takes.is_some_and(|p| !p.is_empty()) {
                told["parameters"] = schema(&tool.takes);
            }
            told
        });
        Self {
            url: format!("{base}/v1beta/models/{model}:streamGenerateContent?alt=sse"),
            key,
            effort,
            system,
            tools: declared.collect(),
            model,
        }
    }

    pub fn question(&self, talk: &[Value], tools: bool) -> Value {
        let mut question = json!({
            "systemInstruction": { "parts": [{ "text": self.system }] },
            "contents": talk,
        });
        if tools && !self.tools.is_empty() {
            question["tools"] = json!([{ "functionDeclarations": self.tools }]);
        }
        // Models before the third have no such setting, and refuse it.
        let old = ["gemini-1", "gemini-2"];
        let old = old.iter().any(|m| self.model.starts_with(m));
        if let Some(effort) = self.effort.as_deref().filter(|_| !old) {
            let level = match effort {
                "low" => "LOW",
                "medium" => "MEDIUM",
                // Only one of them goes past it.
                "xhigh" | "max" if self.model.starts_with("gemini-helium") => "XHIGH",
                _ => "HIGH",
            };
            question["generationConfig"] = json!({ "thinkingConfig": { "thinkingLevel": level } });
        }
        question
    }
}

/// A JSON Schema as far as Gemini's own kind of it goes: one type to a value,
/// and none of the words it does not know.
pub(super) fn schema(takes: &Value) -> Value {
    match takes {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, value) in map {
                match (key.as_str(), value) {
                    ("additionalProperties" | "$schema" | "default", _) => {}
                    // Names, which may be any word.
                    ("properties", Value::Object(each)) => {
                        let each = each
                            .iter()
                            .map(|(name, takes)| (name.clone(), schema(takes)));
                        out.insert(key.clone(), Value::Object(each.collect()));
                    }
                    ("type", Value::Array(types)) => {
                        let each = types.iter().map(|t| json!({ "type": t }));
                        out.insert("anyOf".into(), each.collect());
                    }
                    _ => {
                        out.insert(key.clone(), schema(value));
                    }
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => items.iter().map(schema).collect(),
        other => other.clone(),
    }
}

fn picture(media_type: &str, data: &str) -> Value {
    json!({ "inlineData": { "mimeType": media_type, "data": data } })
}

/// What the person says, as parts of a message.
fn parts(said: &Said) -> Vec<Value> {
    let mut parts = Vec::new();
    for file in &said.files {
        match &file.kind {
            Kind::Image { media_type, .. } => parts.push(picture(media_type, &file.base64())),
            Kind::Pdf => parts.push(picture("application/pdf", &file.base64())),
            Kind::Text => {}
        }
    }
    parts.push(json!({ "text": said.text() }));
    parts
}

impl Service for Gemini {
    fn name(&self) -> &str {
        "Gemini"
    }

    fn id(&self) -> String {
        format!("{} {}", self.url, self.model)
    }

    fn asked(&self, said: &Said) -> Value {
        json!({ "role": "user", "parts": parts(said) })
    }

    fn spoken(&self, words: &str) -> Value {
        json!({ "role": "model", "parts": [{ "text": words }] })
    }

    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value> {
        let given = done.iter().map(|done| {
            let key = if done.failed { "error" } else { "output" };
            let mut given = json!({
                "name": done.call.name,
                "response": { key: done.words },
            });
            if !done.call.id.is_empty() {
                given["id"] = json!(done.call.id);
            }
            if !done.pictures.is_empty() {
                let pictures = done.pictures.iter().map(|p| picture("image/png", p));
                given["parts"] = pictures.collect();
            }
            json!({ "functionResponse": given })
        });
        let more = said.into_iter().flat_map(parts);
        let parts: Vec<Value> = given.chain(more).collect();
        vec![json!({ "role": "user", "parts": parts })]
    }

    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed> {
        let mut reading = Reading::default();
        let headers = [("x-goog-api-key", self.key.clone())];
        let question = self.question(talk, tools);
        let mut take = |piece: &Value| {
            reading.take(piece, wire);
            Ok(false)
        };
        wire.ask(&self.url, &headers, &question, &mut take)?;
        reading.finish()
    }
}

/// An answer as it comes: its parts, a few words to each.
#[derive(Default)]
pub(super) struct Reading {
    parts: Vec<Value>,
    /// Why it ended, or why the question was not let through.
    ended: String,
    blocked: String,
    read: u64,
    written: u64,
}

impl Reading {
    pub fn take(&mut self, piece: &Value, wire: &Wire) {
        let usage = &piece["usageMetadata"];
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        self.read = self.read.max(count("promptTokenCount"));
        let written = count("candidatesTokenCount") + count("thoughtsTokenCount");
        self.written = self.written.max(written);
        if let Some(why) = piece["promptFeedback"]["blockReason"].as_str() {
            self.blocked = why.to_string();
        }
        let candidate = &piece["candidates"][0];
        if let Some(why) = candidate["finishReason"].as_str() {
            self.ended = why.to_string();
        }
        let parts = candidate["content"]["parts"].as_array();
        for part in parts.into_iter().flatten() {
            let words = part["text"].as_str().filter(|_| part["thought"] != true);
            wire.words(words.unwrap_or(""));
            // The words of one part come in many. What is signed stays as it
            // came: the signature is asked for again.
            let plain = |p: &Value| {
                p.as_object()
                    .is_some_and(|p| p.len() == 1 && p.contains_key("text"))
            };
            match self.parts.last_mut() {
                Some(last) if plain(last) && plain(part) => {
                    let whole = [&last["text"], &part["text"]].map(|t| t.as_str().unwrap_or(""));
                    *last = json!({ "text": whole.concat() });
                }
                _ => self.parts.push(part.clone()),
            }
        }
    }

    pub fn finish(self) -> Result<Answer, Failed> {
        if !self.blocked.is_empty() {
            let why = format!("Gemini does not answer this ({})", self.blocked);
            return Err(Failed::Declined(why));
        }
        let mut calls = Vec::new();
        for part in &self.parts {
            if let Some(call) = part.get("functionCall") {
                let of = |key: &str| call[key].as_str().unwrap_or("").to_string();
                calls.push(Call {
                    id: of("id"),
                    name: of("name"),
                    input: Ok(call.get("args").cloned().unwrap_or_else(|| json!({}))),
                });
            }
        }
        match self.ended.as_str() {
            // A call it did not manage to write down: most often it does the
            // next time.
            "MALFORMED_FUNCTION_CALL" | "MALFORMED_RESPONSE" | "UNEXPECTED_TOOL_CALL"
                if calls.is_empty() =>
            {
                let why = "Gemini lost its way in a call; ask again";
                return Err(Failed::Busy(why.into(), None));
            }
            ""
            | "STOP"
            | "MAX_TOKENS"
            | "MALFORMED_FUNCTION_CALL"
            | "MALFORMED_RESPONSE"
            | "UNEXPECTED_TOOL_CALL" => {}
            why if calls.is_empty() => {
                let why = format!("Gemini stopped its answer ({why})");
                return Err(Failed::Declined(why));
            }
            _ => {}
        }
        let mut messages = Vec::new();
        if !self.parts.is_empty() {
            messages.push(json!({ "role": "model", "parts": self.parts }));
        }
        Ok(Answer {
            messages,
            calls,
            read: self.read,
            written: self.written,
        })
    }
}
