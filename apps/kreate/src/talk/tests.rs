//! The conversation, held with a service and with tools that are not there,
//! and over a line that ends in this file.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use super::*;

/// Reads `answer` as if it came over the line from the service of this name:
/// how it ended, and what of it was shown.
pub(crate) fn read(
    name: &str,
    answer: &str,
    mut take: impl FnMut(&Value, &Wire) -> Result<bool, Failed>,
) -> (Result<bool, Failed>, String) {
    let ear = Ear::default();
    let wire = Wire::new(name, &ear, &|_| {});
    let mut lines = answer.lines().map(|line| format!("{line}\n"));
    let end = wire.read(&mut || Ok(lines.next()), &mut |piece| take(piece, &wire));
    (end, wire.shown())
}

type Written = Box<dyn Fn(&Wire, &Ear) -> Result<Answer, Failed>>;

/// A service that answers as it was told to, one answer after another.
struct Scripted {
    name: &'static str,
    answers: RefCell<VecDeque<Written>>,
    /// What it was asked, and whether with tools.
    asked: RefCell<Vec<(Vec<Value>, bool)>>,
    ear: Ear,
}

impl Scripted {
    fn new(name: &'static str, answers: Vec<Written>) -> Self {
        Self {
            name,
            answers: RefCell::new(answers.into()),
            asked: RefCell::default(),
            ear: Ear::default(),
        }
    }

    /// What it was asked the `n`th time.
    fn question(&self, n: usize) -> Vec<Value> {
        self.asked.borrow()[n].0.clone()
    }
}

impl Service for Scripted {
    fn name(&self) -> &str {
        self.name
    }
    fn id(&self) -> String {
        self.name.to_string()
    }
    fn asked(&self, said: &Said) -> Value {
        json!({ "role": "user", "content": said.text() })
    }
    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed> {
        self.asked.borrow_mut().push((talk.to_vec(), tools));
        let next = self.answers.borrow_mut().pop_front();
        next.expect("no more answers")(wire, &self.ear)
    }
    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value> {
        let given = done.iter().map(|d| {
            let mut message = json!({ "role": "tool", "content": d.words });
            if !d.pictures.is_empty() {
                message["images"] = json!(d.pictures);
            }
            message
        });
        given.chain(said.map(|said| self.asked(said))).collect()
    }
    fn spoken(&self, words: &str) -> Value {
        json!({ "role": "assistant", "content": words })
    }
    fn rounds(&self) -> usize {
        6
    }
    fn patience(&self) -> usize {
        3
    }
}

fn says(words: &'static str) -> Written {
    Box::new(move |wire, _| {
        wire.words(words);
        Ok(Answer {
            messages: vec![json!({ "role": "assistant", "content": words })],
            calls: Vec::new(),
            read: 100,
            written: 10,
        })
    })
}

fn calls(names: &'static [&'static str]) -> Written {
    Box::new(move |_, _| {
        let call = |name: &&str| Call::written("1".into(), name.to_string(), "{}", false);
        Ok(Answer {
            messages: vec![json!({ "role": "assistant", "tool_calls": names })],
            calls: names.iter().map(call).collect(),
            read: 100,
            written: 10,
        })
    })
}

fn fails(why: Failed) -> Written {
    Box::new(move |_, _| Err(why.clone()))
}

fn busy() -> Written {
    let soon = Some(Duration::from_millis(1));
    fails(Failed::Busy("busy".into(), soon))
}

/// Tools that say their own name; `look` gives a picture, `stop` and `more`
/// are the person doing so while it runs.
struct Tools<'a> {
    ear: &'a Ear,
    used: Vec<String>,
}

impl Hands for Tools<'_> {
    fn ask(&mut self, _: &str, params: Value, _: &Ear) -> Result<Value, String> {
        let name = params["name"].as_str().expect("a name").to_string();
        let mut content = vec![json!({ "type": "text", "text": format!("{name} ran") })];
        match &*name {
            "look" => content.push(json!({ "type": "image", "data": "AAAA" })),
            "stop" => self.ear.stop(),
            "more" => self.ear.say(Said::new("in blue", &[])).expect("heard"),
            "gone" => return Err("kreate-mcp stopped".into()),
            _ => {}
        }
        self.used.push(name);
        Ok(json!({ "content": content }))
    }
}

/// Says `words` to the service, going on from `talk`: what was told of it,
/// and the tools that ran.
fn ask(service: &Scripted, talk: &Mutex<Vec<Value>>, words: &str) -> (Vec<Event>, Vec<String>) {
    let events = RefCell::new(Vec::new());
    let mut tools = Tools {
        ear: &service.ear,
        used: Vec::new(),
    };
    let said = Said::new(words, &[]);
    turn(service, &mut tools, talk, &said, &service.ear, &|event| {
        events.borrow_mut().push(event)
    });
    (events.into_inner(), tools.used)
}

fn roles(talk: &Mutex<Vec<Value>>) -> Vec<String> {
    let talk = lock(talk);
    let role = |m: &Value| m["role"].as_str().expect("a role").to_string();
    talk.iter().map(role).collect()
}

fn ended(events: &[Event]) -> Option<String> {
    match events.last() {
        Some(Event::Done(end)) => end.clone(),
        other => panic!("not ended but {other:?}"),
    }
}

#[test]
fn a_question_goes_through_the_tools_to_an_answer() {
    let service = Scripted::new("A", vec![calls(&["get_scene", "gone"]), says("A cube.")]);
    let talk = Mutex::default();
    let (events, used) = ask(&service, &talk, "what is there?");
    let tool = |name: &str| Event::Tool {
        name: name.into(),
        detail: String::new(),
    };
    let usage = |input, output| Event::Usage {
        input,
        output,
        cost: None,
    };
    assert_eq!(
        events,
        [
            usage(100, 10),
            tool("get_scene"),
            tool("gone"),
            Event::ToolError("kreate-mcp stopped".into()),
            Event::TextPart("A cube.".into()),
            usage(200, 20),
            Event::Done(None),
        ]
    );
    assert_eq!(used, ["get_scene"]);
    assert_eq!(
        roles(&talk),
        ["user", "assistant", "tool", "tool", "assistant"]
    );
    assert_eq!(service.question(1)[2]["content"], "get_scene ran");
}

#[test]
fn what_is_said_meanwhile_goes_along_with_what_the_tools_gave() {
    // Once while a tool runs, and once with the last words already written.
    let last: Written = Box::new(|wire, ear| {
        ear.say(Said::new("and smaller", &[])).expect("heard");
        says("Blue.")(wire, ear)
    });
    let service = Scripted::new("B", vec![calls(&["more"]), last, says("Smaller.")]);
    let talk = Mutex::default();
    let (events, _) = ask(&service, &talk, "a cube");
    assert_eq!(ended(&events), None);
    assert_eq!(
        roles(&talk),
        [
            "user",
            "assistant",
            "tool",
            "user",
            "assistant",
            "user",
            "assistant"
        ]
    );
    assert_eq!(service.question(1)[3]["content"], "in blue");
    assert_eq!(service.question(2)[5]["content"], "and smaller");
    // Now it is over: what is said belongs to the next answer.
    let late = Said::new("green", &[]);
    assert_eq!(service.ear.say(late.clone()), Err(late));
}

#[test]
fn a_busy_service_is_asked_again_and_a_question_never_answered_is_not_kept() {
    let service = Scripted::new("C", vec![busy(), busy(), says("Here.")]);
    let talk = Mutex::default();
    assert_eq!(ended(&ask(&service, &talk, "hello").0), None);
    assert_eq!(roles(&talk), ["user", "assistant"]);

    let service = Scripted::new("C", vec![busy(), busy(), busy(), busy()]);
    let (events, _) = ask(&service, &talk, "hello?");
    assert_eq!(ended(&events), Some("busy".into()));
    assert_eq!(
        roles(&talk),
        ["user", "assistant"],
        "to be asked again whole"
    );

    // A wait of minutes is the person's to decide on.
    let long = Some(Duration::from_secs(300));
    let service = Scripted::new("C", vec![fails(Failed::Busy("busy".into(), long))]);
    let (events, _) = ask(&service, &talk, "hello?");
    assert_eq!(ended(&events), Some("busy (try again in 300 s)".into()));

    // Broken off with words on the screen, it does not say them again.
    let half: Written = Box::new(|wire, _| {
        wire.words("Hal");
        Err(Failed::Down("the line went down".into()))
    });
    let service = Scripted::new("C", vec![half]);
    let (events, _) = ask(&service, &talk, "hello?");
    assert_eq!(ended(&events), Some("the line went down".into()));
}

#[test]
fn a_stopped_answer_is_kept_as_far_as_it_came() {
    let half: Written = Box::new(|wire, ear| {
        wire.words("I will make");
        ear.stop();
        Err(Failed::Stopped)
    });
    let service = Scripted::new("D", vec![half]);
    let talk = Mutex::default();
    let (events, _) = ask(&service, &talk, "a cube");
    assert_eq!(ended(&events), Some("stopped".into()));
    let kept = lock(&talk)[1]["content"].clone();
    assert_eq!(kept, format!("I will make\n\n{STOPPED}"));

    // Every call has its answer, or the service takes no more of this talk.
    let service = Scripted::new("D", vec![calls(&["stop", "get_scene"])]);
    let talk = Mutex::default();
    let (events, used) = ask(&service, &talk, "a cube");
    assert_eq!(ended(&events), Some("stopped".into()));
    assert_eq!(used, ["stop"]);
    assert_eq!(roles(&talk), ["user", "assistant", "tool", "tool"]);
    assert_eq!(lock(&talk)[3]["content"], STOPPED_CALL);
}

#[test]
fn what_a_model_declines_is_not_asked_of_it_again() {
    let declined = || fails(Failed::Declined("no".into()));
    let service = Scripted::new("E", vec![says("Hi."), calls(&["get_scene"]), declined()]);
    let talk = Mutex::default();
    ask(&service, &talk, "hello");
    let (events, _) = ask(&service, &talk, "something it will not do");
    assert_eq!(ended(&events), Some("no".into()));
    assert_eq!(roles(&talk), ["user", "assistant"]);
}

#[test]
fn a_model_that_takes_no_pictures_is_asked_without_them_from_then_on() {
    let refused = || fails(Failed::Refused("no images".into()));
    let service = Scripted::new(
        "a model that sees nothing",
        vec![
            calls(&["look"]),
            refused(),
            says("Fine."),
            calls(&["look"]),
            says("Good."),
        ],
    );
    let talk = Mutex::default();
    assert_eq!(ended(&ask(&service, &talk, "look").0), None);
    assert_eq!(service.question(1)[2]["images"], json!(["AAAA"]));
    assert_eq!(service.question(2)[2].get("images"), None);
    ask(&service, &talk, "again");
    let given = service.question(4).pop().expect("the tool's answer");
    assert_eq!(given.get("images"), None);
    let words = given["content"].as_str().expect("words");
    assert!(words.contains("cannot look at"), "{words}");

    // Nothing to leave out: it is told.
    let service = Scripted::new("F", vec![refused()]);
    let (events, _) = ask(&service, &Mutex::default(), "hello");
    assert_eq!(ended(&events), Some("no images".into()));
}

#[test]
fn a_model_that_has_lost_its_way_is_asked_for_words() {
    // The same call three times running; six rounds of different ones.
    let again = || calls(&["get_scene"]);
    let service = Scripted::new("G", vec![again(), again(), again(), says("A cube.")]);
    ask(&service, &Mutex::default(), "what is there?");
    let tools = |service: &Scripted| -> Vec<bool> {
        let asked = service.asked.borrow();
        asked.iter().map(|(_, tools)| *tools).collect()
    };
    assert_eq!(tools(&service), [true, true, true, false]);
    let mut answers = Vec::new();
    for _ in 0..3 {
        answers.extend([calls(&["get_scene"]), calls(&["measure"])]);
    }
    answers.push(says("Enough."));
    let service = Scripted::new("G", answers);
    ask(&service, &Mutex::default(), "what is there?");
    assert_eq!(tools(&service), [true, true, true, true, true, true, false]);
    // An answer of nothing is said to be one.
    let service = Scripted::new("G", vec![says("")]);
    let (events, _) = ask(&service, &Mutex::default(), "hello");
    assert_eq!(ended(&events), Some("G gave no answer; ask again".into()));
}

#[test]
fn a_call_is_run_only_when_it_came_whole() {
    let written = |arguments: &str, cut_off| {
        Call::written("1".into(), "undo".into(), arguments, cut_off).input
    };
    assert_eq!(written("", false), Ok(json!({})));
    assert_eq!(written(r#"{"steps": 2}"#, true), Ok(json!({ "steps": 2 })));
    assert_eq!(written("", true), Err(Call::CUT_OFF.to_string()));
    assert_eq!(
        written(r#"{"steps": "#, true),
        Err(Call::CUT_OFF.to_string())
    );
    let wrong = written(r#"{"steps": "#, false).expect_err("not JSON");
    assert!(wrong.contains("not JSON"), "{wrong}");
    // It is answered with why, and not run.
    let cut: Written = Box::new(|_, _| {
        Ok(Answer {
            messages: vec![json!({ "role": "assistant" })],
            calls: vec![Call::written("1".into(), "undo".into(), "{", true)],
            ..Answer::default()
        })
    });
    let service = Scripted::new("H", vec![cut, says("In parts.")]);
    let (_, used) = ask(&service, &Mutex::default(), "undo");
    assert!(used.is_empty());
    assert_eq!(service.question(1)[2]["content"], Call::CUT_OFF);
    // A long answer is cut where it is handed over, and says so.
    let cut = shortened("가".repeat(30), 20);
    assert!(cut.starts_with(&"가".repeat(20)), "{cut}");
    assert!(cut.contains("30 characters"), "{cut}");
}

/// The connector as it is: what it says of itself and its tools are what the
/// services take.
#[test]
fn the_connector_is_greeted_and_its_tools_have_names_every_service_takes() {
    struct Nothing;
    impl kreate_mcp::App for Nothing {
        fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
            Err(format!("{method} is not asked"))
        }
    }
    struct Itself;
    impl Hands for Itself {
        fn ask(&mut self, method: &str, params: Value, _: &Ear) -> Result<Value, String> {
            let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
            let mut reply = kreate_mcp::handle(&message, &mut Nothing).expect("an answer");
            Ok(reply["result"].take())
        }
    }
    let (told, tools) = greet(&mut Itself, &Ear::default()).expect("greeted");
    assert!(told.contains("get_scene"));
    let listed = kreate_mcp::tools();
    let listed = listed.as_array().expect("a list").iter();
    let theirs = listed.filter(|t| t["name"].as_str().is_some_and(|n| n.contains('.')));
    assert_eq!(
        tools.len() + theirs.count(),
        kreate_mcp::tools().as_array().unwrap().len()
    );
    assert!(tools.iter().any(|t| t.name == "run_script"));
    for tool in &tools {
        let fits = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        assert!(
            tool.name.len() <= 64 && tool.name.chars().all(fits),
            "{}",
            tool.name
        );
        assert_eq!(tool.takes["type"], "object", "{}", tool.name);
        assert!(!tool.about.is_empty(), "{}", tool.name);
    }
}

/// Six turns, each a question, a call, its long result and an answer, in each
/// service's own form.
fn long_talks() -> Vec<Vec<Value>> {
    let long = "x".repeat(400);
    let mut talks = vec![Vec::new(); 5];
    for i in 0..6 {
        let q = format!("q{i}");
        talks[0].extend([
            json!({ "role": "user", "content": [{ "type": "text", "text": q }] }),
            json!({ "role": "assistant", "content": [
                { "type": "thinking", "thinking": "", "signature": "sig" },
                { "type": "tool_use", "id": "t", "name": "n", "input": {} }] }),
            json!({ "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t",
                  "content": [{ "type": "text", "text": long }] }] }),
            json!({ "role": "assistant", "content": [{ "type": "text", "text": "a" }] }),
        ]);
        talks[1].extend([
            json!({ "role": "user", "content": q }),
            json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "t" }] }),
            json!({ "role": "tool", "tool_call_id": "t", "content": long }),
            json!({ "role": "assistant", "content": "a" }),
        ]);
        talks[2].extend([
            json!({ "role": "user", "parts": [{ "text": q }] }),
            json!({ "role": "model", "parts": [{ "functionCall": { "name": "n" } }] }),
            json!({ "role": "user", "parts": [
                { "functionResponse": { "name": "n", "response": { "output": long } } }] }),
            json!({ "role": "model", "parts": [{ "text": "a" }] }),
        ]);
        talks[3].extend([
            json!({ "type": "message", "role": "user",
                    "content": [{ "type": "input_text", "text": q }] }),
            json!({ "type": "function_call", "call_id": "t", "name": "n", "arguments": "{}" }),
            json!({ "type": "function_call_output", "call_id": "t", "output": long }),
            json!({ "type": "message", "role": "assistant", "content": "a" }),
        ]);
        talks[4].extend([
            json!({ "role": "user", "content": q }),
            json!({ "role": "assistant", "content": "", "thinking": "hm",
                    "tool_calls": [{ "function": { "name": "n" } }] }),
            json!({ "role": "tool", "tool_name": "n", "content": long }),
            json!({ "role": "assistant", "content": "a" }),
        ]);
    }
    talks
}

#[test]
fn a_shortened_talk_begins_with_a_question_and_keeps_calls_with_results() {
    for mut talk in long_talks() {
        let whole = talk.clone();
        history::shorten(&mut talk, 100_000, 50_000);
        assert_eq!(talk, whole, "there was room");
        history::shorten(&mut talk, 2_400, 1_700);
        assert!((4..24).contains(&talk.len()), "{}", talk.len());
        assert!(history::is_question(&talk[0]), "{}", talk[0]);
        assert_eq!(talk.len() % 4, 0, "whole turns");
        assert!(!json!(talk).to_string().contains("signature"));
    }
}

#[test]
fn one_long_turn_loses_its_older_results_and_no_message() {
    let long = "x".repeat(400);
    let mut talk = vec![json!({ "role": "user", "content": "q" })];
    for _ in 0..8 {
        talk.push(json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "t" }] }));
        talk.push(json!({ "role": "tool", "tool_call_id": "t", "content": long }));
    }
    history::shorten(&mut talk, 1_800, 1_800);
    assert_eq!(talk.len(), 17);
    let words = talk[2]["content"].as_str().expect("words");
    assert!(words.starts_with("[an older"), "{words}");
    assert_eq!(talk[16]["content"], json!(long));
}

#[test]
fn a_picture_does_not_push_the_talk_out() {
    let data = "A".repeat(3_000_000);
    let pictures = [
        json!([{ "type": "image", "source": { "type": "base64", "data": data } }]),
        json!([{ "type": "input_image", "image_url": format!("data:image/png;base64,{data}") }]),
        json!([{ "type": "image_url",
                 "image_url": { "url": format!("data:image/png;base64,{data}") } }]),
    ];
    let mut talks: Vec<Value> = pictures
        .map(|content| json!({ "role": "user", "content": content }))
        .into();
    talks.push(json!({ "role": "user", "content": "q", "images": [data] }));
    let inline = json!({ "inlineData": { "mimeType": "image/png", "data": data } });
    talks.push(json!({ "role": "user", "parts": [inline] }));
    for asked in talks {
        let mut talk = vec![
            json!({ "role": "user", "content": "q" }),
            json!({ "role": "assistant", "content": "a" }),
            asked,
        ];
        history::shorten(&mut talk, 30_000, 15_000);
        assert_eq!(talk.len(), 3);
    }
}

#[test]
fn what_a_service_says_is_wrong_is_told_in_its_words() {
    let told = |status, body: &str| wire::error_text("EXAONE", status, body);
    let wrong_key = r#"{"error":{"message":"Invalid API key provided"}}"#;
    assert_eq!(
        told(401, wrong_key),
        "EXAONE (HTTP 401): Invalid API key provided"
    );
    // Google's, in a list; one word for it; no JSON at all; nothing.
    let listed = r#"[{"error":{"code":400,"message":"API key not valid."}}]"#;
    assert_eq!(told(400, listed), "EXAONE (HTTP 400): API key not valid.");
    assert_eq!(
        told(429, r#"{"detail":"Slow down"}"#),
        "EXAONE (HTTP 429): Slow down"
    );
    assert_eq!(told(503, "Unavailable"), "EXAONE (HTTP 503): Unavailable");
    assert_eq!(told(500, "   "), "EXAONE: HTTP 500");
}

/// Answers each question in turn, on one line as long as the other end keeps
/// it: gives the address, and what was asked with how many lines it took.
fn serve(answers: Vec<String>) -> (String, std::thread::JoinHandle<(Vec<String>, usize)>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}/v1", listener.local_addr().expect("an address"));
    let served = std::thread::spawn(move || {
        let (mut asked, mut lines) = (Vec::new(), 0);
        let mut line: Option<BufReader<TcpStream>> = None;
        for answer in answers {
            let question = line.as_mut().and_then(question);
            let question = question.unwrap_or_else(|| {
                let (stream, _) = listener.accept().expect("a caller");
                lines += 1;
                question_of(line.insert(BufReader::new(stream)))
            });
            asked.push(question);
            let stream = line.as_mut().expect("a line").get_mut();
            stream.write_all(answer.as_bytes()).expect("written");
        }
        (asked, lines)
    });
    (url, served)
}

fn question_of(line: &mut BufReader<TcpStream>) -> String {
    question(line).expect("a question")
}

/// The next question on a line: its headers and what it says.
fn question(line: &mut BufReader<TcpStream>) -> Option<String> {
    let (mut head, mut long) = (String::new(), 0);
    loop {
        let from = head.len();
        if line.read_line(&mut head).ok()? == 0 {
            return None;
        }
        let said = head[from..].trim().to_lowercase();
        if let Some(length) = said.strip_prefix("content-length:") {
            long = length.trim().parse().ok()?;
        }
        if said.is_empty() {
            break;
        }
    }
    let mut body = vec![0; long];
    line.read_exact(&mut body).ok()?;
    Some(head + &String::from_utf8_lossy(&body))
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    let long = body.len();
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {long}\r\n\r\n{body}")
}

#[test]
fn an_answer_comes_over_the_web_as_it_is_written_and_the_line_is_kept() {
    let stream = "data: {\"n\":1}\n\ndata: {\"n\":2}\n\ndata: [DONE]\n\n";
    let events = "Content-Type: text/event-stream\r\n";
    let busy = r#"{"error":{"message":"Slow down"}}"#;
    let (url, served) = serve(vec![
        reply("200 OK", events, stream),
        reply("429 Too Many Requests", "Retry-After: 7\r\n", busy),
        reply(
            "400 Bad Request",
            "",
            r#"{"error":{"message":"No images"}}"#,
        ),
        reply(
            "401 Unauthorized",
            "",
            r#"{"error":{"message":"Wrong key"}}"#,
        ),
        reply("200 OK", "", "{\n  \"n\": 3,\n  \"in\": {\n  }\n}"),
        // Cut in the middle.
        "HTTP/1.1 200 OK\r\nContent-Length: 900\r\n\r\ndata: {\"n\":4}\n\n".into(),
    ]);
    let ear = Ear::default();
    let wire = Wire::new("X", &ear, &|_| {});
    let seen = RefCell::new(Vec::new());
    let ask = || {
        let headers = [("x-api-key", "secret".to_string())];
        wire.ask(&url, &headers, &json!({ "say": "hi" }), &mut |piece| {
            seen.borrow_mut()
                .push(piece["n"].as_u64().expect("a number"));
            Ok(false)
        })
    };
    assert_eq!(ask(), Ok(true));
    let wait = Some(Duration::from_secs(7));
    assert_eq!(
        ask(),
        Err(Failed::Busy("X (HTTP 429): Slow down".into(), wait))
    );
    assert_eq!(
        ask(),
        Err(Failed::Refused("X (HTTP 400): No images".into()))
    );
    assert_eq!(ask(), Err(Failed::Other("X (HTTP 401): Wrong key".into())));
    // Whole and over several lines, from a server that writes no stream.
    assert_eq!(ask(), Ok(false));
    let broken = ask();
    assert!(
        matches!(&broken, Err(Failed::Down(why)) if why.contains("broke off")),
        "{broken:?}"
    );
    assert_eq!(*seen.borrow(), [1, 2, 3, 4]);
    let (asked, lines) = served.join().expect("served");
    assert_eq!(lines, 1, "one line for all of them");
    assert!(asked[0].starts_with("POST /v1 "), "{}", asked[0]);
    assert!(asked[0].to_lowercase().contains("x-api-key: secret"));
    assert!(asked[0].ends_with(r#"{"say":"hi"}"#), "{}", asked[0]);
}

#[test]
fn nobody_there_is_told_apart_and_a_stop_waits_for_no_answer() {
    // A port that was free a moment ago.
    let port = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", port.local_addr().expect("an address"));
    drop(port);
    let ear = Ear::default();
    let wire = Wire::new("X", &ear, &|_| {});
    let mut take = |_: &Value| Ok(false);
    let end = wire.ask(&url, &[], &json!({}), &mut take);
    assert!(matches!(&end, Err(Failed::Down(_))), "{end:?}");

    // One that listens and says nothing.
    let port = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", port.local_addr().expect("an address"));
    let begun = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            ear.stop();
        });
        let end = wire.ask(&url, &[], &json!({}), &mut take);
        assert_eq!(end, Err(Failed::Stopped));
    });
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn an_error_in_the_middle_of_an_answer_is_heard() {
    let told = |line: &str| read("X", line, |_, _| Ok(false)).0;
    let overloaded =
        r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Full"}}"#;
    assert_eq!(told(overloaded), Err(Failed::Busy("X: Full".into(), None)));
    let gone = r#"data: {"error":{"code":503,"message":"Gone","status":"UNAVAILABLE"}}"#;
    assert_eq!(told(gone), Err(Failed::Busy("X: Gone".into(), None)));
    let wrong = r#"data: {"error":{"message":"Wrong"}}"#;
    assert_eq!(told(wrong), Err(Failed::Other("X: Wrong".into())));
    // Signs of life and an error of nothing are no errors.
    assert_eq!(
        told(": ping\n\nevent: x\ndata: {\"error\":null}\n\n"),
        Ok(false)
    );
}
