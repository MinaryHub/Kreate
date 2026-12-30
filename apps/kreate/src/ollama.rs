//! Ollama: a model on this computer, with no account and nothing sent away.
//!
//! The other assistants are programs of their own that run the conversation
//! and call Kreate's tools through `kreate-mcp`. Ollama is only a model behind
//! an HTTP endpoint, so here Kreate runs the conversation itself
//! ([`crate::talk`]).
//!
//! The endpoint is `OLLAMA_HOST`, as for Ollama's own command, or
//! `http://localhost:11434`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::attach::Said;
use crate::claude::Event;
use crate::talk::{self, Answer, Call, Done, Ear, Failed, Service, Tool, Wire};

/// The most rounds of tool calls one message may take; after them the model
/// is asked to answer with what it has. A small model can ask for the same
/// thing forever.
const MAX_ROUNDS: usize = 16;

/// How many tokens of conversation the model is given, unless
/// `OLLAMA_CONTEXT_LENGTH` says, as it does to Ollama itself. Ollama's own
/// default is a few thousand on most cards — less than the tools'
/// descriptions and one look at the scene, and a model that has lost the
/// question asks the tools again and again.
const CONTEXT: usize = 32_768;

/// The tools a model on this computer is given: the ones a conversation
/// about the scene uses. Every tool, with every description, is thousands
/// of words a small model reads before each answer — on a laptop, most of
/// the wait.
const LOCAL_TOOLS: [&str; 17] = [
    "get_scene",
    "get_context",
    "list_operators",
    "guide",
    "run_script",
    "get_mesh",
    "get_drawing",
    "get_sheet",
    "measure",
    "analyze_mesh",
    "check_overlaps",
    "capture_viewport",
    "render_image",
    "undo",
    "timeline",
    "search_assets",
    "add_asset",
];

/// The most of a tool's answer a model is handed. A scene's description can
/// run to pages; the start of it says what a small model can use.
const MAX_RESULT: usize = 12_000;

/// How long Ollama keeps the model loaded between messages, so the next one
/// does not wait for it to load again.
const KEEP_ALIVE: &str = "30m";

/// A description cut to its first sentences: what the tool is for.
fn brief(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let mut end = 0;
    for (i, _) in text.match_indices(". ") {
        if i + 1 > most {
            break;
        }
        end = i + 1;
    }
    if end == 0 {
        end = text
            .char_indices()
            .take_while(|(i, _)| *i < most)
            .last()
            .map_or(0, |(i, c)| i + c.len_utf8());
    }
    text[..end].to_string()
}

/// A model Ollama has, and what it can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    /// It can call tools — without that it can talk about the scene but not
    /// look at it or change it.
    pub tools: bool,
    /// It can see pictures.
    pub vision: bool,
    /// It thinks before it answers, and can be told not to.
    pub thinking: bool,
}

/// Where Ollama listens.
pub fn host() -> String {
    let given = std::env::var("OLLAMA_HOST").unwrap_or_default();
    let given = given.trim().trim_end_matches('/');
    if given.is_empty() {
        return "http://localhost:11434".into();
    }
    // `OLLAMA_HOST` is often just `127.0.0.1:11434`, or `0.0.0.0` — which
    // a server listens on and a client cannot reach.
    let with_scheme = if given.contains("://") {
        given.to_string()
    } else {
        format!("http://{given}")
    };
    with_scheme.replace("://0.0.0.0", "://localhost")
}

/// The models Ollama has, or why it could not be asked.
pub fn models() -> Result<Vec<Model>, String> {
    const WAIT: Duration = Duration::from_secs(5);
    const MOST: u64 = 8 * 1024 * 1024;
    let host = host();
    let body = crate::http::get_text(&format!("{host}/api/tags"), WAIT, MOST)
        .map_err(|_| not_running(&host))?;
    let url = format!("{host}/api/show");
    let show = |name: &str| {
        let question = json!({ "model": name }).to_string();
        let headers = [("Content-Type", "application/json")];
        crate::http::post_text(&url, &headers, question.as_bytes(), WAIT, MOST).ok()
    };
    parse_models(&body, show).ok_or_else(|| not_running(&host))
}

fn not_running(host: &str) -> String {
    format!(
        "Ollama is not answering at {host}. Install it from https://ollama.com, start it, \
         and fetch a model that can use tools: `ollama pull qwen3`."
    )
}

/// `/api/tags`'s answer. What a model can do is asked with `show`
/// (`/api/show`) where the list does not say; one nothing is known of is
/// taken to have tools, and the model itself says if not.
fn parse_models(json: &str, show: impl Fn(&str) -> Option<String>) -> Option<Vec<Model>> {
    let value: Value = serde_json::from_str(json).ok()?;
    let list = value.get("models")?.as_array()?;
    let listed = |told: &Value| -> Option<Vec<String>> {
        let list = told.get("capabilities")?.as_array()?;
        let words = list.iter().filter_map(Value::as_str);
        Some(words.map(str::to_string).collect())
    };
    let models = list.iter().filter_map(|m| {
        let name = m.get("name").or_else(|| m.get("model"))?.as_str()?;
        let shown = || listed(&serde_json::from_str(&show(name)?).ok()?);
        let can = listed(m).or_else(shown);
        let says = |what: &str| can.as_ref().is_some_and(|c| c.iter().any(|c| c == what));
        // Embedding models answer no chat at all.
        if can.is_some() && !says("completion") {
            return None;
        }
        Some(Model {
            name: name.to_string(),
            tools: can.is_none() || says("tools"),
            vision: says("vision"),
            thinking: says("thinking"),
        })
    });
    Some(models.collect())
}

fn model_path() -> Option<PathBuf> {
    Some(crate::prefs::config_dir()?.join("ollama-model"))
}

/// The model picked last time.
pub fn saved_model() -> Option<String> {
    let text = std::fs::read_to_string(model_path()?).ok()?;
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Remembers the model picked.
pub fn save_model(name: &str) {
    if let Some(path) = model_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, name);
    }
}

/// Which of `models` to talk to: the one picked last time if Ollama still
/// has it, or else the first that can use tools, or else the first.
pub fn pick(models: &[Model], saved: Option<&str>) -> Option<usize> {
    saved
        .and_then(|s| models.iter().position(|m| m.name == s))
        .or_else(|| models.iter().position(|m| m.tools))
        .or(if models.is_empty() { None } else { Some(0) })
}

/// The connector's tools as Ollama takes them: the ones a local model is
/// given (and `capture_viewport` only to one that can see), each described
/// in its first sentences. Of `run_script` all is told: a small model writes
/// its scripts after the example in it.
fn functions(tools: &[Tool], sees: bool) -> Vec<Value> {
    let given = tools.iter().filter(|tool| {
        LOCAL_TOOLS.contains(&&*tool.name) && (sees || tool.name != "capture_viewport")
    });
    let function = given.map(|tool| {
        let about = match &*tool.name {
            "run_script" => tool.about.clone(),
            _ => brief(&tool.about, 320),
        };
        json!({
            "type": "function",
            "function": {
                "name": tool.name,
                "description": about,
                "parameters": tool.takes,
            }
        })
    });
    function.collect()
}

/// The context a model is given: `OLLAMA_CONTEXT_LENGTH`, or [`CONTEXT`].
fn context() -> usize {
    let given = std::env::var("OLLAMA_CONTEXT_LENGTH").ok();
    let given = given.and_then(|n| n.trim().parse().ok());
    given.filter(|n| *n >= 4096).unwrap_or(CONTEXT)
}

/// What Ollama is asked to load a model and nothing more: a question without
/// messages, and with the context of those to come, for which it would load
/// it again.
fn loading(name: &str) -> Value {
    json!({
        "model": name,
        "keep_alive": KEEP_ALIVE,
        "options": { "num_ctx": context() },
    })
}

/// Has Ollama load the model `name`, which can take it half a minute; back
/// when it has. That it cannot is told when it is asked something.
pub fn load(name: &str) {
    const WAIT: Duration = Duration::from_secs(300);
    let url = format!("{}/api/chat", host());
    let headers = [("Content-Type", "application/json")];
    let question = loading(name).to_string();
    let _ = crate::http::post_text(&url, &headers, question.as_bytes(), WAIT, 1024 * 1024);
}

/// What a model that cannot call tools is told of it.
const NO_TOOLS: &str = "This model cannot use the tools: you can neither look at the document nor \
change it. Answer in words, and when asked to do something say that a model with tools is needed, \
qwen3 for one.";

/// One message to be answered by a model on this computer.
pub struct Asking {
    pub model: Model,
    /// Whether one that can think is to.
    pub think: bool,
    /// What the assistant is told of where it is.
    pub system: String,
    pub connector: PathBuf,
}

/// Answers `said`; runs on a thread of its own and ends with
/// [`Event::Done`]. `talk` is the conversation so far, and grows.
pub fn turn(
    asking: Asking,
    talk: Arc<Mutex<Vec<Value>>>,
    said: Said,
    ear: Arc<Ear>,
    say: &dyn Fn(Event),
) {
    let connector = asking.connector.clone();
    let service = move |told: String, tools: &[Tool]| -> Box<dyn Service> {
        Box::new(Local::new(asking, &told, tools))
    };
    talk::hold(&connector, service, &talk, &said, &ear, say);
}

/// A model on this computer, as one to hold a conversation with.
struct Local {
    host: String,
    model: Model,
    think: bool,
    system: String,
    tools: Vec<Value>,
    context: usize,
}

impl Local {
    fn new(asking: Asking, told: &str, tools: &[Tool]) -> Self {
        let Asking {
            model,
            think,
            system,
            ..
        } = asking;
        let (told, tools) = match model.tools {
            true => (told, functions(tools, model.vision)),
            false => (NO_TOOLS, Vec::new()),
        };
        Self {
            host: host(),
            model,
            think,
            system: format!("{system}\n\n{told}"),
            tools,
            context: context(),
        }
    }

    fn question(&self, talk: &[Value], tools: bool) -> Value {
        let system = json!({ "role": "system", "content": self.system });
        let messages: Vec<&Value> = std::iter::once(&system).chain(talk).collect();
        let mut question = json!({
            "model": self.model.name,
            "messages": messages,
            "stream": true,
            "keep_alive": KEEP_ALIVE,
            "options": { "num_ctx": self.context },
        });
        // No tools once it has had enough: then it can only answer.
        if tools && !self.tools.is_empty() {
            question["tools"] = json!(self.tools);
        }
        // A thinking model's thoughts are slow and not shown: told not to,
        // unless the panel's effort asks for them.
        if self.model.thinking {
            question["think"] = json!(self.think);
        }
        question
    }
}

impl Service for Local {
    fn name(&self) -> &str {
        "Ollama"
    }

    fn id(&self) -> String {
        format!("{} {}", self.host, self.model.name)
    }

    fn sees(&self) -> bool {
        self.model.vision
    }

    /// Two characters to a token, most of it being numbers: past what it can
    /// hold, Ollama drops the beginning without a word.
    fn room(&self) -> (usize, usize) {
        (self.context * 2, self.context)
    }

    fn result_room(&self) -> usize {
        MAX_RESULT
    }

    fn rounds(&self) -> usize {
        MAX_ROUNDS
    }

    /// The same call a third time running: it has what it asked for.
    fn patience(&self) -> usize {
        3
    }

    fn asked(&self, said: &Said) -> Value {
        let mut message = json!({ "role": "user", "content": said.text() });
        let pictures = said.files.iter().filter(|file| file.is_image());
        let pictures: Vec<String> = pictures.map(|file| file.base64()).collect();
        if !pictures.is_empty() {
            message["images"] = json!(pictures);
        }
        message
    }

    fn spoken(&self, words: &str) -> Value {
        json!({ "role": "assistant", "content": words })
    }

    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value> {
        let given = done.iter().map(|done| {
            let mut message = json!({
                "role": "tool",
                "tool_name": done.call.name,
                "content": done.words,
            });
            if !done.pictures.is_empty() {
                message["images"] = json!(done.pictures);
            }
            message
        });
        given.chain(said.map(|said| self.asked(said))).collect()
    }

    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed> {
        let mut reading = Reading::default();
        let url = format!("{}/api/chat", self.host);
        let question = self.question(talk, tools);
        let mut take = |piece: &Value| Ok(reading.take(piece, wire));
        let asked = wire.ask(&url, &[], &question, &mut take);
        // On this computer there is no crowd to wait out: nobody there, or a
        // model there is no room for, is the same in a minute.
        asked.map_err(|failed| match failed {
            Failed::Down(why) => Failed::Other(format!("{} ({why})", not_running(&self.host))),
            Failed::Busy(why, _) => Failed::Other(why),
            other => other,
        })?;
        Ok(reading.finish())
    }
}

/// An answer as it comes, a line of JSON at a time.
#[derive(Default)]
struct Reading {
    words: String,
    thought: String,
    calls: Vec<Value>,
    read: u64,
    written: u64,
}

impl Reading {
    /// Takes the next line; true when it was the last.
    fn take(&mut self, piece: &Value, wire: &Wire) -> bool {
        let message = &piece["message"];
        let words = message["content"].as_str().unwrap_or("");
        self.words.push_str(words);
        wire.words(words);
        let thought = message["thinking"].as_str().unwrap_or("");
        self.thought.push_str(thought);
        wire.thought(thought);
        let calls = message["tool_calls"].as_array();
        self.calls.extend(calls.into_iter().flatten().cloned());
        let count = |key: &str| piece[key].as_u64().unwrap_or(0);
        self.read = self.read.max(count("prompt_eval_count"));
        self.written = self.written.max(count("eval_count"));
        piece["done"] == true
    }

    fn finish(self) -> Answer {
        let calls = self.calls.iter().map(|call| {
            let function = &call["function"];
            let of = |value: &Value| value.as_str().unwrap_or("").to_string();
            let (id, name) = (of(&call["id"]), of(&function["name"]));
            // Some models give the arguments as a string of JSON.
            let arguments = match &function["arguments"] {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                given => given.to_string(),
            };
            Call::written(id, name, &arguments, false)
        });
        let calls: Vec<Call> = calls.collect();
        let mut messages = Vec::new();
        if !self.words.is_empty() || !calls.is_empty() {
            let mut message = json!({ "role": "assistant", "content": self.words });
            if !calls.is_empty() {
                message["tool_calls"] = json!(self.calls);
                // What it was thinking when it made them, for it to go on
                // from when it has their answers.
                if !self.thought.is_empty() {
                    message["thinking"] = json!(self.thought);
                }
            }
            messages.push(message);
        }
        Answer {
            messages,
            calls,
            read: self.read,
            written: self.written,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_models_are_read_with_what_they_can_do() {
        let json = r#"{"models":[
            {"name":"qwen3:8b","capabilities":["completion","tools","thinking"]},
            {"name":"llava:7b","capabilities":["completion","vision"]},
            {"name":"nomic-embed-text","capabilities":["embedding"]},
            {"name":"old:1b"},
            {"name":"gemma4:12b"}
        ]}"#;
        let show = |name: &str| {
            let gemma = r#"{"capabilities":["completion","tools","vision","thinking"]}"#;
            (name == "gemma4:12b").then(|| gemma.to_string())
        };
        let models = parse_models(json, show).unwrap();
        assert_eq!(
            models
                .iter()
                .map(|m| (m.name.as_str(), m.tools, m.vision, m.thinking))
                .collect::<Vec<_>>(),
            vec![
                ("qwen3:8b", true, false, true),
                ("llava:7b", false, true, false),
                ("old:1b", true, false, false),
                ("gemma4:12b", true, true, true),
            ],
            "the embedding model is not one to talk to"
        );
        assert_eq!(pick(&models, None), Some(0));
        assert_eq!(pick(&models, Some("llava:7b")), Some(1));
        assert_eq!(pick(&models, Some("gone")), Some(0));
        assert_eq!(pick(&[], None), None);
    }

    fn tool(name: &str, about: &str) -> Tool {
        Tool {
            name: name.into(),
            about: about.into(),
            takes: json!({ "type": "object", "properties": {} }),
        }
    }

    fn local(vision: bool, tools: &[Tool]) -> Local {
        let model = Model {
            name: "qwen3:8b".into(),
            tools: !tools.is_empty(),
            vision,
            thinking: true,
        };
        let asking = Asking {
            model,
            think: false,
            system: "Here.".into(),
            connector: PathBuf::new(),
        };
        Local::new(asking, "Told.", tools)
    }

    #[test]
    fn a_line_of_json_at_a_time_is_an_answer() {
        let answer = r#"{"message":{"role":"assistant","content":"","thinking":"Hm."},"done":false}
{"message":{"role":"assistant","content":"Look"},"done":false}
{"message":{"role":"assistant","content":"ing."},"done":false}
{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"get_scene","arguments":{}}},{"function":{"name":"undo","arguments":"{\"steps\":2}"}}]},"done":false}
{"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":900,"eval_count":12}
"#;
        let mut reading = Reading::default();
        let (end, shown) =
            talk::tests::read(
                "Ollama",
                answer,
                |piece, wire| Ok(reading.take(piece, wire)),
            );
        assert_eq!((end, &*shown), (Ok(true), "Looking."));
        let answer = reading.finish();
        assert_eq!((answer.read, answer.written), (900, 12));
        let calls = answer.calls.iter();
        let calls: Vec<_> = calls.map(|c| (&*c.name, c.input.clone())).collect();
        let steps = json!({ "steps": 2 });
        assert_eq!(calls, [("get_scene", Ok(json!({}))), ("undo", Ok(steps))]);
        let message = &answer.messages[0];
        assert_eq!(message["content"], "Looking.");
        assert_eq!(message["thinking"], "Hm.");
        assert_eq!(message["tool_calls"][0]["function"]["name"], "get_scene");
        // What Ollama says is wrong is told.
        let wrong = r#"{"error":"llama runner process has terminated"}"#;
        let (end, _) = talk::tests::read("Ollama", wrong, |_, _| Ok(false));
        let why = "Ollama: llama runner process has terminated";
        assert_eq!(end, Err(Failed::Other(why.into())));
    }

    #[test]
    fn what_tools_gave_goes_back_as_ollama_takes_it() {
        let local = local(true, &[tool("get_scene", "Looks.")]);
        let done = Done {
            call: Call::written(String::new(), "capture_viewport".into(), "{}", false),
            words: "a picture".into(),
            pictures: vec!["AAAA".into()],
            failed: false,
        };
        let more = Said::new("and smaller", &[]);
        let back = local.results(&[done], Some(&more));
        assert_eq!(
            back,
            [
                json!({
                    "role": "tool",
                    "tool_name": "capture_viewport",
                    "content": "a picture",
                    "images": ["AAAA"],
                }),
                json!({ "role": "user", "content": "and smaller" }),
            ]
        );
        let question = local.question(&back, true);
        // Loaded ahead it is with the same context: else it is loaded twice.
        let ahead = loading("qwen3:8b");
        for same in ["model", "keep_alive", "options"] {
            assert_eq!(ahead[same], question[same], "{same}");
        }
        assert!(ahead.get("messages").is_none());
        assert_eq!(question["messages"][0]["content"], "Here.\n\nTold.");
        assert_eq!(question["messages"][2], back[1]);
        assert_eq!(question["think"], false);
        assert_eq!(question["tools"].as_array().map(Vec::len), Some(1));
        assert!(local.question(&back, false).get("tools").is_none());
        // One that has no tools is told so, and not of them.
        let system = self::local(true, &[]).system;
        assert!(system.contains(NO_TOOLS) && !system.contains("Told."));
    }

    #[test]
    fn a_local_model_is_given_the_tools_it_uses_described_briefly() {
        let long = format!("Looks at the scene. {}", "More words. ".repeat(100));
        let tools = [
            tool("get_scene", &long),
            tool("run_script", &long),
            tool("capture_viewport", "A picture."),
            tool("check_rig", "Rigs."),
        ];
        let blind = functions(&tools, false);
        let told = |i: usize| blind[i]["function"]["description"].as_str().unwrap();
        let names: Vec<_> = blind.iter().map(|t| &t["function"]["name"]).collect();
        assert_eq!(
            names,
            ["get_scene", "run_script"],
            "no picture for a model that cannot see, no rigging"
        );
        assert!(told(0).len() <= 320 && told(0).starts_with("Looks at the scene."));
        assert_eq!(told(1), long, "its example is what it learns by");
        assert_eq!(functions(&tools, true).len(), 3);
        // Every one of them is a tool there is.
        let there = kreate_mcp::tools();
        let there = there.as_array().expect("a list");
        for name in LOCAL_TOOLS {
            assert!(there.iter().any(|t| t["name"] == name), "no tool {name}");
        }
        assert_eq!(brief("Short.", 320), "Short.");
    }
}
