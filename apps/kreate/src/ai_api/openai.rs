//! ChatGPT, by OpenAI's Responses API: the one its newer models call tools
//! with. Nothing is stored there: the conversation, what the model thought in
//! it included (sealed, for it alone to read), goes along each time.

use serde_json::{json, Value};

use crate::attach::{Kind, Said};
use crate::talk::{Answer, Call, Done, Failed, Service, Tool, Wire};

pub(super) struct OpenAi {
    url: String,
    key: String,
    model: String,
    effort: Option<String>,
    system: String,
    tools: Vec<Value>,
}

impl OpenAi {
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
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.about,
                "parameters": tool.takes,
                // Strict, every argument would have to be given in every call.
                "strict": false,
            })
        });
        Self {
            url: format!("{}/v1/responses", base.trim_end_matches("/v1")),
            key,
            model,
            effort,
            system,
            tools: tools.collect(),
        }
    }

    /// Whether `base` is OpenAI's own address. What others offer under the
    /// name "OpenAI-compatible" is the older way of asking.
    pub fn is_at(base: &str) -> bool {
        base.contains("//api.openai.com")
    }

    pub fn question(&self, talk: &[Value], tools: bool) -> Value {
        let mut question = json!({
            "model": self.model,
            "instructions": self.system,
            "input": talk,
            "tools": self.tools,
            "store": false,
            "include": ["reasoning.encrypted_content"],
            "stream": true,
        });
        if let Some(effort) = &self.effort {
            question["reasoning"] = json!({ "effort": effort });
        }
        if !tools {
            question["tool_choice"] = json!("none");
        }
        question
    }
}

fn picture(media_type: &str, data: &str) -> Value {
    json!({
        "type": "input_image",
        "image_url": format!("data:{media_type};base64,{data}"),
        "detail": "auto",
    })
}

impl Service for OpenAi {
    fn name(&self) -> &str {
        "ChatGPT"
    }

    fn id(&self) -> String {
        format!("{} {}", self.url, self.model)
    }

    fn reads(&self, first: &Value) -> bool {
        first["type"] == "message"
    }

    fn asked(&self, said: &Said) -> Value {
        let mut content = vec![json!({ "type": "input_text", "text": said.text() })];
        for file in &said.files {
            match &file.kind {
                Kind::Image { media_type, .. } => content.push(picture(media_type, &file.base64())),
                Kind::Pdf => content.push(json!({
                    "type": "input_file",
                    "filename": file.name,
                    "file_data": format!("data:application/pdf;base64,{}", file.base64()),
                })),
                Kind::Text => {}
            }
        }
        json!({ "type": "message", "role": "user", "content": content })
    }

    fn spoken(&self, words: &str) -> Value {
        json!({ "type": "message", "role": "assistant", "content": words })
    }

    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value> {
        let given = done.iter().map(|done| {
            let output = match done.pictures.as_slice() {
                [] => json!(done.words),
                pictures => {
                    let words = json!({ "type": "input_text", "text": done.words });
                    let pictures = pictures.iter().map(|p| picture("image/png", p));
                    json!(std::iter::once(words).chain(pictures).collect::<Vec<_>>())
                }
            };
            json!({ "type": "function_call_output", "call_id": done.call.id, "output": output })
        });
        given.chain(said.map(|said| self.asked(said))).collect()
    }

    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed> {
        let mut reading = Reading::default();
        let headers = [("Authorization", format!("Bearer {}", self.key))];
        let question = self.question(talk, tools);
        let mut take = |piece: &Value| reading.take(piece, wire);
        let whole = wire.ask(&self.url, &headers, &question, &mut take)?;
        reading.finish(whole)
    }
}

/// An answer as it comes: the words of it a few at a time, and each item, a
/// thought, a message or a call, once it is done.
#[derive(Default)]
pub(super) struct Reading {
    items: Vec<Value>,
    /// The item that is speaking.
    speaking: Option<u64>,
    cut_off: bool,
    read: u64,
    written: u64,
}

impl Reading {
    pub fn take(&mut self, piece: &Value, wire: &Wire) -> Result<bool, Failed> {
        let said = |error: &Value| {
            let why = error["message"].as_str().unwrap_or("it went wrong there");
            let code = error["code"].as_str().unwrap_or("");
            let why = format!("ChatGPT: {why}");
            match code.contains("server_error") || code.contains("rate_limit") {
                true => Failed::Busy(why, None),
                false => Failed::Other(why),
            }
        };
        match piece["type"].as_str().unwrap_or("") {
            "response.output_text.delta" | "response.refusal.delta" => {
                let item = piece["output_index"].as_u64();
                if self.speaking != item {
                    wire.new_paragraph();
                    self.speaking = item;
                }
                wire.words(piece["delta"].as_str().unwrap_or(""));
            }
            "response.output_item.added" if piece["item"]["type"] == "function_call" => {
                wire.calling(piece["item"]["name"].as_str().unwrap_or(""));
            }
            "response.output_item.done" => self.items.push(piece["item"].clone()),
            "response.completed" | "response.incomplete" => {
                self.end(&piece["response"])?;
                return Ok(true);
            }
            "response.failed" => return Err(said(&piece["response"]["error"])),
            "error" => return Err(said(piece)),
            // From a server that does not write as it goes, all at once.
            _ if piece["object"] == "response" => {
                self.end(piece)?;
                for item in &self.items {
                    for part in item["content"].as_array().into_iter().flatten() {
                        wire.new_paragraph();
                        let words = part["text"].as_str().or(part["refusal"].as_str());
                        wire.words(words.filter(|_| item["type"] == "message").unwrap_or(""));
                    }
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn end(&mut self, response: &Value) -> Result<(), Failed> {
        if let Some(all) = response["output"].as_array().filter(|o| !o.is_empty()) {
            self.items = all.clone();
        }
        let count = |key: &str| response["usage"][key].as_u64().unwrap_or(0);
        (self.read, self.written) = (count("input_tokens"), count("output_tokens"));
        match response["incomplete_details"]["reason"].as_str() {
            Some("content_filter") => {
                Err(Failed::Declined("ChatGPT declined to answer this.".into()))
            }
            reason => {
                self.cut_off = reason.is_some();
                Ok(())
            }
        }
    }

    pub fn finish(mut self, whole: bool) -> Result<Answer, Failed> {
        if !whole {
            return Err(Failed::Busy("ChatGPT's answer broke off".into(), None));
        }
        let mut calls = Vec::new();
        for item in &mut self.items {
            if item["type"] != "function_call" {
                continue;
            }
            let of = |key: &str| item[key].as_str().unwrap_or("").to_string();
            let call = Call::written(of("call_id"), of("name"), &of("arguments"), self.cut_off);
            if call.input.is_err() {
                item["arguments"] = json!("{}");
            }
            calls.push(call);
        }
        // A thought is only taken back with what came of it.
        while self.items.last().is_some_and(|i| i["type"] == "reasoning") {
            self.items.pop();
        }
        Ok(Answer {
            messages: self.items,
            calls,
            read: self.read,
            written: self.written,
        })
    }
}
