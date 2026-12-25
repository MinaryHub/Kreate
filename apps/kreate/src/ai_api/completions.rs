//! EXAONE, and whatever else speaks the way OpenAI's Chat Completions do: a
//! server of the person's own, a service that offers many models.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::attach::{Kind, Said};
use crate::talk::{Answer, Call, Done, Failed, Service, Tool, Wire, PICTURES};

pub(super) struct Completions {
    pub name: &'static str,
    pub url: String,
    pub key: String,
    pub model: String,
    pub effort: Option<String>,
    /// The most it may write in one answer, where the service has to be told.
    pub most: Option<u32>,
    pub system: String,
    pub tools: Vec<Value>,
    pub sees: bool,
}

/// The tools as these services take them.
pub(super) fn functions(tools: &[Tool]) -> Vec<Value> {
    let function = |tool: &Tool| {
        json!({
            "type": "function",
            "function": {
                "name": tool.name,
                "description": tool.about,
                "parameters": tool.takes,
            }
        })
    };
    tools.iter().map(function).collect()
}

/// Where a service at `base`, an address with or without `/v1` or already the
/// whole of it, is asked.
pub(super) fn url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

fn picture(media_type: &str, data: &str) -> Value {
    json!({
        "type": "image_url",
        "image_url": { "url": format!("data:{media_type};base64,{data}") },
    })
}

impl Completions {
    pub fn question(&self, talk: &[Value], tools: bool) -> Value {
        let system = json!({ "role": "system", "content": self.system });
        let messages: Vec<&Value> = std::iter::once(&system).chain(talk).collect();
        let mut question = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
        });
        if let Some(most) = self.most {
            question["max_tokens"] = json!(most);
        }
        if let Some(effort) = &self.effort {
            question["reasoning_effort"] = json!(effort);
        }
        if tools && !self.tools.is_empty() {
            question["tools"] = json!(self.tools);
        }
        question
    }
}

impl Service for Completions {
    fn name(&self) -> &str {
        self.name
    }

    fn id(&self) -> String {
        format!("{} {}", self.url, self.model)
    }

    fn sees(&self) -> bool {
        self.sees
    }

    fn reads(&self, first: &Value) -> bool {
        first.get("type").is_none()
    }

    fn asked(&self, said: &Said) -> Value {
        let mut content = vec![json!({ "type": "text", "text": said.text() })];
        for file in &said.files {
            if let Kind::Image { media_type, .. } = &file.kind {
                content.push(picture(media_type, &file.base64()));
            }
        }
        if content.len() == 1 {
            return json!({ "role": "user", "content": said.text() });
        }
        json!({ "role": "user", "content": content })
    }

    fn spoken(&self, words: &str) -> Value {
        json!({ "role": "assistant", "content": words })
    }

    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value> {
        let given = done.iter().map(
            |done| json!({ "role": "tool", "tool_call_id": done.call.id, "content": done.words }),
        );
        let mut messages: Vec<Value> = given.collect();
        // A tool's answer can only be words here.
        let pictures = done.iter().flat_map(|done| &done.pictures);
        let mut content = vec![json!({ "type": "text", "text": PICTURES })];
        content.extend(pictures.map(|p| picture("image/png", p)));
        if content.len() > 1 {
            messages.push(json!({ "role": "user", "content": content }));
        }
        messages.extend(said.map(|said| self.asked(said)));
        messages
    }

    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed> {
        let mut reading = Reading::default();
        let headers = [("Authorization", format!("Bearer {}", self.key))];
        let question = self.question(talk, tools);
        let mut take = |piece: &Value| {
            reading.take(piece, wire);
            Ok(false)
        };
        wire.ask(&self.url, &headers, &question, &mut take)?;
        Ok(reading.finish(wire))
    }
}

/// An answer as it comes: words, and calls a few letters at a time.
#[derive(Default)]
pub(super) struct Reading {
    words: String,
    /// What it thought, where the service tells.
    thought: String,
    /// Each call's id, name and arguments, by its number.
    calls: BTreeMap<u64, (String, String, String)>,
    cut_off: bool,
    read: u64,
    written: u64,
}

impl Reading {
    pub fn take(&mut self, piece: &Value, wire: &Wire) {
        let count = |key: &str| piece["usage"][key].as_u64().unwrap_or(0);
        self.read = self.read.max(count("prompt_tokens"));
        self.written = self.written.max(count("completion_tokens"));
        let choice = &piece["choices"][0];
        self.cut_off |= choice["finish_reason"] == "length";
        // A server that does not write as it goes gives the message whole.
        let part = match choice.get("delta") {
            Some(delta) if !delta.is_null() => delta,
            _ => &choice["message"],
        };
        if let Some(words) = part["content"].as_str() {
            self.words.push_str(words);
            wire.words(words);
        }
        let thought = part["reasoning_content"].as_str();
        if let Some(thought) = thought.or_else(|| part["reasoning"].as_str()) {
            self.thought.push_str(thought);
            wire.thought(thought);
        }
        for (i, call) in part["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let at = call["index"].as_u64().unwrap_or(i as u64);
            let (id, name, arguments) = self.calls.entry(at).or_default();
            if let Some(given) = call["id"].as_str().filter(|id| !id.is_empty()) {
                *id = given.to_string();
            }
            let function = &call["function"];
            if let Some(given) = function["name"].as_str().filter(|n| !n.is_empty()) {
                name.push_str(given);
                wire.calling(name);
            }
            match &function["arguments"] {
                Value::String(part) => arguments.push_str(part),
                Value::Null => {}
                whole => arguments.push_str(&whole.to_string()),
            }
        }
    }

    pub fn finish(mut self, wire: &Wire) -> Answer {
        // One that only thought aloud: that was its answer.
        if self.words.is_empty() && self.calls.is_empty() && !self.thought.is_empty() {
            wire.words(&self.thought);
            self.words = std::mem::take(&mut self.thought);
        }
        let mut calls = Vec::new();
        for (at, (id, name, arguments)) in self.calls {
            let id = if id.is_empty() {
                format!("call_{at}")
            } else {
                id
            };
            calls.push(Call::written(id, name, &arguments, self.cut_off));
        }
        let mut answer = Answer {
            read: self.read,
            written: self.written,
            ..Answer::default()
        };
        let mut message = json!({ "role": "assistant", "content": self.words });
        if self.words.is_empty() {
            message["content"] = Value::Null;
        }
        if !calls.is_empty() {
            let told = calls.iter().map(|call| {
                let input = call.input.as_ref().map_or("{}".into(), Value::to_string);
                let function = json!({ "name": call.name, "arguments": input });
                json!({ "id": call.id, "type": "function", "function": function })
            });
            message["tool_calls"] = told.collect();
        }
        // An answer of nothing is not one the next question may carry.
        if !self.words.is_empty() || !calls.is_empty() {
            answer.messages.push(message);
        }
        answer.calls = calls;
        answer
    }
}
