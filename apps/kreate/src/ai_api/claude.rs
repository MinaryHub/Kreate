//! Claude, by Anthropic's Messages API.
//!
//! What it has read of a conversation the service keeps for a while, and reads
//! on from there at a twentieth of the price: the tools and what it is told of
//! Kreate for an hour, the conversation for five minutes ([`marked`]).

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::attach::Said;
use crate::talk::{Answer, Call, Done, Failed, Service, Tool, Wire};

pub(super) struct Claude {
    url: String,
    key: String,
    model: String,
    effort: Option<String>,
    system: String,
    tools: Vec<Value>,
    /// Anthropic's own address, and not that of something in between that may
    /// not know its newest settings.
    own: bool,
}

/// Models whose notes between their tool calls can be shown.
const NOTES: [&str; 4] = [
    "claude-fable-5",
    "claude-mythos-5-",
    "claude-opus-5-5",
    "claude-sonnet-5-5",
];
/// Models whose refusal another model can be asked to look at again.
const FALLBACKS: [&str; 3] = ["claude-fable-5", "claude-opus-5", "claude-sonnet-5-5"];
/// Models that write longer answers than those before them.
const LONG: [&str; 5] = [
    "claude-fable-",
    "claude-mythos-",
    "claude-opus-5",
    "claude-sonnet-5",
    "claude-haiku-5",
];

impl Claude {
    pub fn new(
        base: &str,
        key: String,
        model: String,
        effort: Option<String>,
        system: String,
        tools: &[Tool],
    ) -> Self {
        let base = base.trim_end_matches('/');
        let tools = tools.iter().map(|tool| {
            json!({ "name": tool.name, "description": tool.about, "input_schema": tool.takes })
        });
        Self {
            url: format!("{}/v1/messages", base.trim_end_matches("/v1")),
            key,
            effort,
            system,
            tools: tools.collect(),
            own: base.contains("//api.anthropic.com"),
            model,
        }
    }

    fn is_one_of(&self, models: &[&str]) -> bool {
        models.iter().any(|m| self.model.starts_with(m))
    }

    pub fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("x-api-key", self.key.clone()),
            ("anthropic-version", "2023-06-01".into()),
        ];
        let mut betas = Vec::new();
        if self.own && self.is_one_of(&NOTES) {
            betas.push("thinking-display-updates-2026-08-18");
        }
        if self.own && self.is_one_of(&FALLBACKS) {
            betas.push("server-side-fallback-2026-07-01");
        }
        if !betas.is_empty() {
            headers.push(("anthropic-beta", betas.join(",")));
        }
        headers
    }

    pub fn question(&self, talk: &[Value], tools: bool) -> Value {
        // A person looks at the result, changes a thing by hand, and goes on
        // some minutes later: what is the same in every conversation is kept
        // for longer than those.
        let mut keep = json!({ "type": "ephemeral" });
        if self.own {
            keep["ttl"] = json!("1h");
        }
        let long = self.is_one_of(&LONG);
        let mut question = json!({
            "model": self.model,
            "max_tokens": if long { 32_000 } else { 16_000 },
            "stream": true,
            "system": [{ "type": "text", "text": self.system, "cache_control": keep }],
            "messages": marked(talk),
        });
        if let Some(effort) = &self.effort {
            question["output_config"] = json!({ "effort": effort });
        }
        if !self.tools.is_empty() {
            // Always named, as the calls already made refer to them; at the
            // end they are only not to be used.
            question["tools"] = json!(self.tools);
            if !tools {
                question["tool_choice"] = json!({ "type": "none" });
            }
        }
        if self.own && self.is_one_of(&NOTES) {
            question["thinking"] = json!({ "type": "adaptive", "display": "updates" });
        }
        if self.own && self.is_one_of(&FALLBACKS) {
            question["fallbacks"] = json!("default");
        }
        question
    }
}

/// The conversation with a mark on the last two messages from the person's
/// side. Up to a mark the service keeps what it has read: this question's is
/// where the next one is read on from, and the one before it is where this
/// one is.
fn marked(talk: &[Value]) -> Vec<Value> {
    let mut talk = talk.to_vec();
    let theirs = talk.iter_mut().rev().filter(|m| m["role"] == "user");
    for message in theirs.take(2) {
        let last = message["content"].as_array_mut().and_then(|c| c.last_mut());
        if let Some(last) = last {
            last["cache_control"] = json!({ "type": "ephemeral" });
        }
    }
    talk
}

impl Service for Claude {
    fn name(&self) -> &str {
        "Claude"
    }

    fn id(&self) -> String {
        format!("{} {}", self.url, self.model)
    }

    fn asked(&self, said: &Said) -> Value {
        json!({ "role": "user", "content": said.for_claude() })
    }

    fn spoken(&self, words: &str) -> Value {
        json!({ "role": "assistant", "content": [{ "type": "text", "text": words }] })
    }

    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value> {
        let mut content: Vec<Value> = Vec::new();
        for Done {
            call,
            words,
            pictures,
            failed,
        } in done
        {
            let mut given = vec![json!({ "type": "text", "text": words })];
            given.extend(pictures.iter().map(|data| {
                let source = json!({ "type": "base64", "media_type": "image/png", "data": data });
                json!({ "type": "image", "source": source })
            }));
            // The API takes no empty text.
            given.retain(|part| part["text"] != "");
            content.push(json!({
                "type": "tool_result",
                "tool_use_id": call.id,
                "content": given,
                "is_error": failed,
            }));
        }
        content.extend(said.into_iter().flat_map(Said::for_claude));
        vec![json!({ "role": "user", "content": content })]
    }

    fn room(&self) -> (usize, usize) {
        // Read again at a twentieth of the price, a long one is worth having.
        (300_000, 150_000)
    }

    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed> {
        let mut reading = Reading::default();
        let question = self.question(talk, tools);
        let mut take = |piece: &Value| Ok(reading.take(piece, wire));
        let whole = wire.ask(&self.url, &self.headers(), &question, &mut take)?;
        reading.finish(whole)
    }
}

/// An answer as it comes: its blocks, each begun, added to and ended.
#[derive(Default)]
pub(super) struct Reading {
    /// By the number each is given. Kept by it and not in a row as long as the
    /// largest: whatever answers at an address that was typed in may say any.
    blocks: BTreeMap<u64, Block>,
    /// Why it ended, and what is said of a refusal.
    ended: String,
    declined: String,
    read: u64,
    written: u64,
}

#[derive(Default)]
struct Block {
    value: Value,
    /// Its text, its thought, or its input as JSON.
    words: String,
    signature: String,
}

impl Reading {
    /// Takes the next piece; true when it was the last.
    pub fn take(&mut self, piece: &Value, wire: &Wire) -> bool {
        let at = piece["index"].as_u64().unwrap_or(0);
        match piece["type"].as_str().unwrap_or("") {
            "message_start" => self.count(&piece["message"]["usage"]),
            "content_block_start" => self.begin(at, &piece["content_block"], wire),
            "content_block_delta" => {
                let delta = &piece["delta"];
                let of = |key: &str| delta[key].as_str().unwrap_or("");
                match of("type") {
                    "text_delta" => self.say(at, of("text"), wire),
                    // A note on what it is about to do; its thoughts come
                    // empty.
                    "thinking_delta" => self.say(at, of("thinking"), wire),
                    "input_json_delta" => {
                        if let Some(block) = self.blocks.get_mut(&at) {
                            block.words.push_str(of("partial_json"));
                        }
                    }
                    "signature_delta" => {
                        if let Some(block) = self.blocks.get_mut(&at) {
                            block.signature.push_str(of("signature"));
                        }
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                self.end(&piece["delta"]);
                self.count(&piece["usage"]);
            }
            "message_stop" => return true,
            // From a server that does not write as it goes, all at once.
            "message" => {
                let content = piece["content"].as_array();
                for (at, block) in (0..).zip(content.into_iter().flatten()) {
                    self.begin(at, block, wire);
                }
                self.end(piece);
                self.count(&piece["usage"]);
                return true;
            }
            _ => {}
        }
        false
    }

    fn begin(&mut self, at: u64, block: &Value, wire: &Wire) {
        self.blocks.entry(at).or_default().value = block.clone();
        if block["type"] == "tool_use" {
            wire.calling(block["name"].as_str().unwrap_or(""));
        }
        for key in ["text", "thinking"] {
            self.say(at, block[key].as_str().unwrap_or(""), wire);
        }
    }

    fn say(&mut self, at: u64, words: &str, wire: &Wire) {
        let Some(block) = self.blocks.get_mut(&at).filter(|_| !words.is_empty()) else {
            return;
        };
        if block.words.is_empty() {
            wire.new_paragraph();
        }
        block.words.push_str(words);
        wire.words(words);
    }

    fn end(&mut self, told: &Value) {
        if let Some(why) = told["stop_reason"].as_str() {
            self.ended = why.to_string();
        }
        if let Some(why) = told["stop_details"]["explanation"].as_str() {
            self.declined = why.to_string();
        }
    }

    fn count(&mut self, usage: &Value) {
        let of = |key: &str| usage[key].as_u64().unwrap_or(0);
        let read =
            of("input_tokens") + of("cache_creation_input_tokens") + of("cache_read_input_tokens");
        self.read = self.read.max(read);
        self.written = self.written.max(of("output_tokens"));
    }

    pub fn finish(self, whole: bool) -> Result<Answer, Failed> {
        if !whole {
            return Err(Failed::Busy("Claude's answer broke off".into(), None));
        }
        if self.ended == "refusal" {
            let why = format!("Claude declined to answer this. {}", self.declined);
            return Err(Failed::Declined(why.trim().to_string()));
        }
        let cut_off = matches!(
            self.ended.as_str(),
            "max_tokens" | "model_context_window_exceeded"
        );
        let mut answer = Answer {
            read: self.read,
            written: self.written,
            ..Answer::default()
        };
        // Where another model took over from one that declined, what the first
        // was about to do is not done, and its thoughts are not the other's.
        let mut backwards = self.blocks.iter().rev();
        let taken_over = backwards.find(|(_, b)| b.value["type"] == "fallback");
        let taken_over = taken_over.map(|(i, _)| *i);
        let last = self.blocks.keys().next_back().copied();
        let mut content: Vec<Value> = Vec::new();
        for (i, block) in self.blocks {
            let Block {
                mut value,
                words,
                signature,
            } = block;
            let kind = value["type"].as_str().unwrap_or("").to_string();
            let ends_there = matches!(&*kind, "thinking" | "redacted_thinking" | "tool_use");
            if ends_there && taken_over.is_some_and(|t| i < t) {
                continue;
            }
            match &*kind {
                "text" => value["text"] = json!(words),
                "thinking" => {
                    value["thinking"] = json!(words);
                    if !signature.is_empty() {
                        value["signature"] = json!(signature);
                    }
                }
                "tool_use" => {
                    let of = |key: &str| value[key].as_str().unwrap_or("").to_string();
                    let given = value["input"].as_object().is_some_and(|i| !i.is_empty());
                    let input = match given {
                        true => value["input"].to_string(),
                        false => words,
                    };
                    let at_the_end = Some(i) == last;
                    let call = Call::written(of("id"), of("name"), &input, cut_off && at_the_end);
                    value["input"] = call.input.clone().unwrap_or_else(|_| json!({}));
                    answer.calls.push(call);
                }
                _ => {}
            }
            if !kind.is_empty() && value["text"] != "" {
                content.push(value);
            }
        }
        // A thought with nothing after it cannot end a message.
        let is_thought = |b: &Value| b["type"] == "thinking" || b["type"] == "redacted_thinking";
        while content.last().is_some_and(is_thought) {
            content.pop();
        }
        if !content.is_empty() {
            let message = json!({ "role": "assistant", "content": content });
            answer.messages.push(message);
        }
        Ok(answer)
    }
}
