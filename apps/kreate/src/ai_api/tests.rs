//! What each service is asked, and what is made of what it says, by the
//! examples of its documentation. None of them is asked here.

use serde_json::{json, Value};

use super::*;
use crate::attach::{Attachment, Kind};
use crate::talk::{tests::read, Answer, Call, Done, Failed};

fn tools() -> Vec<Tool> {
    let tool = |name: &str, takes: Value| Tool {
        name: name.into(),
        about: format!("{name}, told of."),
        takes,
    };
    vec![
        tool("undo", json!({ "type": "object", "properties": {} })),
        tool(
            "look",
            json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "names": { "type": "array", "items": { "type": "string" } },
                    "size": { "type": ["integer", "string"], "default": 512 },
                    "default": { "type": "boolean", "description": "a name like any other" },
                },
                "required": ["names"],
            }),
        ),
    ]
}

/// A message with one file of each kind.
fn said() -> Said {
    let file = |name: &str, kind: Kind, data: &[u8]| Attachment {
        name: name.into(),
        kind,
        data: data.to_vec(),
    };
    let picture = Kind::Image {
        media_type: "image/jpeg",
        width: 4,
        height: 4,
    };
    let files = [
        file("plan.pdf", Kind::Pdf, &[1, 2, 3]),
        file("shot.jpg", picture, &[4, 5, 6]),
        file("list.txt", Kind::Text, b"two cups"),
    ];
    Said::new("make these", &files)
}

const WORDS: &str = "make these\n\n<file name=\"list.txt\">\ntwo cups\n</file>";

fn done(id: &str, pictures: &[&str]) -> Done {
    Done {
        call: Call::written(id.into(), "look".into(), "{}", false),
        words: "a cup".into(),
        pictures: pictures.iter().map(|p| p.to_string()).collect(),
        failed: false,
    }
}

/// The calls of an answer: id, name, and what they were given.
fn calls(answer: &Answer) -> Vec<(&str, &str, Result<Value, String>)> {
    let calls = answer.calls.iter();
    calls.map(|c| (&*c.id, &*c.name, c.input.clone())).collect()
}

#[test]
fn a_model_is_asked_for_by_the_name_its_service_knows() {
    assert_eq!(default_model(Provider::Claude, None), "claude-sonnet-5-5");
    for name in Provider::Claude.suggested_models() {
        let model = default_model(Provider::Claude, Some(name));
        assert!(model.starts_with("claude-"), "{name} is {model}");
    }
    let typed = Some("claude-opus-4-8");
    assert_eq!(default_model(Provider::Claude, typed), "claude-opus-4-8");
    let everyday = default_model(Provider::ChatGpt, Some(" "));
    assert!(Provider::ChatGpt.suggested_models().contains(&&*everyday));
    let gemini = default_model(Provider::Gemini, None);
    assert_eq!(gemini, "gemini-flash-latest");
    for name in ["", "EXAONE", "k_exaone", "K-EXAONE-2.5", "k-exaone_v2.5"] {
        let model = default_model(Provider::Exaone, Some(name));
        assert_eq!(model, "k-exaone_v2.5", "{name}");
    }
    let other = Some("exaone-v4.5_33b");
    assert_eq!(default_model(Provider::Exaone, other), "exaone-v4.5_33b");
}

// --- Claude ---------------------------------------------------------------

fn claude(base: &str, model: &str) -> claude::Claude {
    let effort = Some("high".to_string());
    claude::Claude::new(
        base,
        "k".into(),
        model.into(),
        effort,
        "Here.".into(),
        &tools(),
    )
}

/// The names of the settings under test that a service was asked with.
fn beta(claude: &claude::Claude) -> String {
    let headers = claude.headers();
    let beta = headers.iter().find(|(name, _)| *name == "anthropic-beta");
    beta.map(|(_, value)| value.clone()).unwrap_or_default()
}

#[test]
fn claude_is_asked_with_marks_up_to_which_it_is_kept() {
    let claude = claude("https://api.anthropic.com", "claude-opus-5-5");
    let mut talk = vec![claude.asked(&Said::new("one", &[])), claude.spoken("two")];
    talk.extend(claude.results(&[done("t1", &[])], None));
    talk.push(claude.spoken("three"));
    talk.push(claude.asked(&Said::new("four", &[])));
    let question = claude.question(&talk, true);
    let hour = json!({ "type": "ephemeral", "ttl": "1h" });
    assert_eq!(question["system"][0]["text"], "Here.");
    assert_eq!(question["system"][0]["cache_control"], hour);
    let messages = question["messages"].as_array().unwrap();
    let marked = |m: &Value| !m["content"][0]["cache_control"].is_null();
    let marked: Vec<bool> = messages.iter().map(marked).collect();
    // This question's own, and the one before it from the person's side.
    assert_eq!(marked, [false, false, true, false, true]);
    assert!(!talk[4].to_string().contains("cache_control"), "only sent");
    assert_eq!(question["tools"][1]["name"], "look");
    assert_eq!(question["tools"][1]["input_schema"], tools()[1].takes);
    assert_eq!(question["output_config"]["effort"], "high");
    assert_eq!(question["stream"], true);
    assert!(question.get("tool_choice").is_none());
    // At the end of its tries the tools stay named: the calls refer to them.
    let last = claude.question(&talk, false);
    assert_eq!(last["tool_choice"]["type"], "none");
    assert_eq!(last["tools"], question["tools"]);
}

#[test]
fn claudes_newest_settings_go_only_to_whom_knows_them() {
    let own = claude("https://api.anthropic.com/v1/", "claude-opus-5-5");
    let question = own.question(&[], true);
    assert_eq!(question["thinking"]["display"], "updates");
    assert_eq!(question["fallbacks"], "default");
    assert!(beta(&own).contains("fallback") && beta(&own).contains("updates"));
    // One that has neither.
    let haiku = claude("https://api.anthropic.com", "claude-haiku-5-5");
    let question = haiku.question(&[], true);
    assert!(question.get("thinking").is_none() && question.get("fallbacks").is_none());
    assert_eq!(beta(&haiku), "");
    // And somebody in between.
    let other = claude("https://gateway.example.com", "claude-opus-5-5");
    let question = other.question(&[], true);
    assert!(question.get("thinking").is_none() && question.get("fallbacks").is_none());
    assert_eq!(
        question["system"][0]["cache_control"],
        json!({ "type": "ephemeral" })
    );
    assert_eq!(beta(&other), "");
}

#[test]
fn claude_is_given_files_and_what_tools_gave_as_it_takes_them() {
    let claude = claude("https://api.anthropic.com", "claude-opus-5-5");
    let content = claude.asked(&said())["content"].clone();
    assert_eq!(content[0]["type"], "document");
    assert_eq!(content[0]["source"]["data"], "AQID");
    assert_eq!(content[1]["source"]["media_type"], "image/jpeg");
    assert_eq!(content[2], json!({ "type": "text", "text": WORDS }));
    let more = Said::new("taller", &[]);
    let back = claude.results(&[done("t1", &["AAAA"]), done("t2", &[])], Some(&more));
    assert_eq!(back.len(), 1, "all in one message");
    let content = &back[0]["content"];
    assert_eq!(content[0]["tool_use_id"], "t1");
    assert_eq!(content[0]["content"][0]["text"], "a cup");
    assert_eq!(content[0]["content"][1]["source"]["data"], "AAAA");
    assert_eq!(content[1]["tool_use_id"], "t2");
    assert_eq!(content[2], json!({ "type": "text", "text": "taller" }));
}

/// An answer of Claude's as it comes over the line.
fn claude_says(pieces: &[Value]) -> (Result<Answer, Failed>, String) {
    let lines = pieces.iter().map(|p| {
        let name = p["type"].as_str().unwrap_or("");
        format!("event: {name}\ndata: {p}\n\n")
    });
    let mut reading = claude::Reading::default();
    let answer: String = lines.collect();
    let (end, shown) = read("Claude", &answer, |piece, wire| {
        Ok(reading.take(piece, wire))
    });
    (end.and_then(|whole| reading.finish(whole)), shown)
}

fn begins(at: usize, block: Value) -> Value {
    json!({ "type": "content_block_start", "index": at, "content_block": block })
}

fn adds(at: usize, delta: Value) -> Value {
    json!({ "type": "content_block_delta", "index": at, "delta": delta })
}

fn ends(why: &str) -> [Value; 2] {
    [
        json!({
            "type": "message_delta",
            "delta": { "stop_reason": why, "stop_sequence": null },
            "usage": { "output_tokens": 50 },
        }),
        json!({ "type": "message_stop" }),
    ]
}

#[test]
fn claudes_answer_is_read_as_it_is_written() {
    let mut pieces = vec![
        json!({ "type": "message_start", "message": { "usage": {
            "input_tokens": 10,
            "cache_creation_input_tokens": 100,
            "cache_read_input_tokens": 1000,
            "output_tokens": 1,
        }}}),
        begins(
            0,
            json!({ "type": "thinking", "thinking": "", "signature": "" }),
        ),
        adds(
            0,
            json!({ "type": "thinking_delta", "thinking": "First a look." }),
        ),
        adds(0, json!({ "type": "signature_delta", "signature": "c2ln" })),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({ "type": "ping" }),
        begins(1, json!({ "type": "text", "text": "" })),
        adds(1, json!({ "type": "text_delta", "text": "Now " })),
        adds(1, json!({ "type": "text_delta", "text": "the cup." })),
        begins(
            2,
            json!({ "type": "tool_use", "id": "t1", "name": "look", "input": {} }),
        ),
        adds(2, json!({ "type": "input_json_delta", "partial_json": "" })),
        adds(
            2,
            json!({ "type": "input_json_delta", "partial_json": "{\"names\": [\"C" }),
        ),
        adds(
            2,
            json!({ "type": "input_json_delta", "partial_json": "up\"]}" }),
        ),
    ];
    pieces.extend(ends("tool_use"));
    let (answer, shown) = claude_says(&pieces);
    assert_eq!(shown, "First a look.\n\nNow the cup.");
    let answer = answer.expect("an answer");
    assert_eq!((answer.read, answer.written), (1110, 50));
    let given = json!({ "names": ["Cup"] });
    assert_eq!(calls(&answer), [("t1", "look", Ok(given.clone()))]);
    // Back it goes as it came, its note signed.
    assert_eq!(
        answer.messages,
        [json!({ "role": "assistant", "content": [
            { "type": "thinking", "thinking": "First a look.", "signature": "c2ln" },
            { "type": "text", "text": "Now the cup." },
            { "type": "tool_use", "id": "t1", "name": "look", "input": given },
        ]})]
    );
}

#[test]
fn a_call_of_claudes_cut_off_at_the_limit_is_not_run() {
    let mut pieces = vec![
        begins(
            0,
            json!({ "type": "tool_use", "id": "t1", "name": "look", "input": {} }),
        ),
        adds(
            0,
            json!({ "type": "input_json_delta", "partial_json": "{\"names\": [\"C" }),
        ),
    ];
    pieces.extend(ends("max_tokens"));
    let answer = claude_says(&pieces).0.expect("an answer");
    let cut_off = Err(Call::CUT_OFF.to_string());
    assert_eq!(calls(&answer), [("t1", "look", cut_off)]);
    // What goes back has to be something it could have asked for.
    assert_eq!(answer.messages[0]["content"][0]["input"], json!({}));
}

/// Room for as many blocks as the number says would be more than any memory.
#[test]
fn a_block_of_claudes_may_have_any_number() {
    let far = u64::MAX;
    let mut pieces = vec![
        json!({ "type": "content_block_start", "index": far,
                "content_block": { "type": "text", "text": "And " } }),
        json!({ "type": "content_block_delta", "index": far,
                "delta": { "type": "text_delta", "text": "a cup." } }),
        begins(3, json!({ "type": "text", "text": "One." })),
        // One that never began.
        adds(9, json!({ "type": "text_delta", "text": "lost" })),
    ];
    pieces.extend(ends("end_turn"));
    let answer = claude_says(&pieces).0.expect("an answer");
    let content = &answer.messages[0]["content"];
    assert_eq!(content[0]["text"], "One.");
    assert_eq!(content[1]["text"], "And a cup.");
    assert_eq!(content.as_array().map(Vec::len), Some(2));
}

#[test]
fn what_claude_will_not_answer_is_told_and_what_another_took_over_is_not_done() {
    let mut pieces = vec![begins(0, json!({ "type": "text", "text": "" }))];
    pieces.extend(ends("refusal"));
    pieces[1]["delta"]["stop_details"] = json!({ "category": "cyber", "explanation": "No." });
    let why = "Claude declined to answer this. No.".to_string();
    assert_eq!(claude_says(&pieces).0.err(), Some(Failed::Declined(why)));

    let mut pieces = vec![
        begins(
            0,
            json!({ "type": "thinking", "thinking": "Hm.", "signature": "a" }),
        ),
        begins(
            1,
            json!({ "type": "tool_use", "id": "t1", "name": "undo", "input": {} }),
        ),
        begins(2, json!({ "type": "fallback" })),
        begins(3, json!({ "type": "text", "text": "Done." })),
    ];
    pieces.extend(ends("end_turn"));
    let answer = claude_says(&pieces).0.expect("an answer");
    assert_eq!(calls(&answer), []);
    let content = &answer.messages[0]["content"];
    assert_eq!(content[0]["type"], "fallback");
    assert_eq!(content[1]["text"], "Done.");
}

#[test]
fn an_answer_of_claudes_that_comes_all_at_once_or_breaks_off() {
    let whole = json!({
        "type": "message",
        "content": [
            { "type": "text", "text": "Look." },
            { "type": "tool_use", "id": "t1", "name": "look", "input": { "names": [] } },
        ],
        "stop_reason": "tool_use",
        "usage": { "input_tokens": 7, "output_tokens": 3 },
    });
    let mut reading = claude::Reading::default();
    let text = serde_json::to_string_pretty(&whole).unwrap();
    let (end, shown) = read("Claude", &text, |piece, wire| Ok(reading.take(piece, wire)));
    assert_eq!((end, &*shown), (Ok(true), "Look."));
    let answer = reading.finish(true).expect("an answer");
    assert_eq!((answer.read, answer.written), (7, 3));
    assert_eq!(calls(&answer), [("t1", "look", Ok(json!({ "names": [] })))]);

    let half = [begins(0, json!({ "type": "text", "text": "Loo" }))];
    assert!(matches!(claude_says(&half).0, Err(Failed::Busy(_, None))));
    // A word of its own that it is too busy, in the middle of it.
    let error = json!({ "type": "overloaded_error", "message": "Overloaded" });
    let busy = [json!({ "type": "error", "error": error })];
    let why = "Claude: Overloaded".to_string();
    assert_eq!(claude_says(&busy).0.err(), Some(Failed::Busy(why, None)));
}

// --- ChatGPT --------------------------------------------------------------

fn openai(effort: Option<&str>) -> openai::OpenAi {
    let effort = effort.map(str::to_string);
    let base = "https://api.openai.com/v1";
    openai::OpenAi::new(
        base,
        "k".into(),
        "gpt-6.2-sol".into(),
        effort,
        "Here.".into(),
        &tools(),
    )
}

#[test]
fn chatgpt_is_asked_with_everything_said_so_far() {
    assert!(openai::OpenAi::is_at("https://api.openai.com/v1"));
    assert!(!openai::OpenAi::is_at("https://openrouter.ai/api/v1"));
    let openai = openai(Some("xhigh"));
    let asked = openai.asked(&said());
    assert!(openai.reads(&asked) && !openai.reads(&json!({ "role": "user", "content": "a" })));
    assert_eq!(
        asked["content"][0],
        json!({ "type": "input_text", "text": WORDS })
    );
    assert_eq!(asked["content"][1]["filename"], "plan.pdf");
    assert_eq!(
        asked["content"][1]["file_data"],
        "data:application/pdf;base64,AQID"
    );
    assert_eq!(
        asked["content"][2]["image_url"],
        "data:image/jpeg;base64,BAUG"
    );
    let back = openai.results(&[done("c1", &["AAAA"]), done("c2", &[])], None);
    assert_eq!(back[0]["call_id"], "c1");
    assert_eq!(back[0]["output"][0]["text"], "a cup");
    assert_eq!(
        back[0]["output"][1]["image_url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(back[1]["output"], "a cup");
    let question = openai.question(&back, true);
    assert_eq!(question["instructions"], "Here.");
    assert_eq!(question["input"], json!(back));
    assert_eq!(question["store"], false);
    assert_eq!(question["reasoning"]["effort"], "xhigh");
    assert_eq!(question["tools"][1]["strict"], false);
    assert!(question.get("tool_choice").is_none());
    assert_eq!(openai.question(&back, false)["tool_choice"], "none");
}

fn openai_says(pieces: &[Value]) -> (Result<Answer, Failed>, String) {
    let answer: String = pieces.iter().map(|p| format!("data: {p}\n\n")).collect();
    let mut reading = openai::Reading::default();
    let (end, shown) = read("ChatGPT", &answer, |piece, wire| reading.take(piece, wire));
    (end.and_then(|whole| reading.finish(whole)), shown)
}

#[test]
fn chatgpts_answer_is_read_as_it_is_written() {
    let thought = json!({ "type": "reasoning", "id": "r1", "encrypted_content": "x" });
    let words = json!({ "type": "message", "role": "assistant", "content": [
        { "type": "output_text", "text": "Looking." },
    ]});
    let call = json!({
        "type": "function_call",
        "id": "f1",
        "call_id": "c1",
        "name": "look",
        "arguments": "{\"names\":[\"Cup\"]}",
    });
    let items = [thought.clone(), words, call];
    let item = |i: usize| json!({ "type": "response.output_item.done", "item": items[i] });
    let part = |i: usize, words: &str| json!({ "type": "response.output_text.delta", "output_index": i, "delta": words });
    let usage = json!({ "input_tokens": 900, "output_tokens": 40 });
    let pieces = [
        json!({ "type": "response.created", "response": { "status": "in_progress" } }),
        item(0),
        part(1, "Look"),
        part(1, "ing."),
        item(1),
        json!({ "type": "response.output_item.added", "item": { "type": "function_call" } }),
        item(2),
        json!({ "type": "response.completed", "response": { "usage": usage, "output": [] } }),
    ];
    let (answer, shown) = openai_says(&pieces);
    assert_eq!(shown, "Looking.");
    let answer = answer.expect("an answer");
    assert_eq!((answer.read, answer.written), (900, 40));
    let given = Ok(json!({ "names": ["Cup"] }));
    assert_eq!(calls(&answer), [("c1", "look", given)]);
    assert_eq!(answer.messages, items);

    // A thought that nothing came of is refused when it is sent back.
    let usage = json!({ "input_tokens": 1, "output_tokens": 1 });
    let alone = json!({ "object": "response", "output": [thought], "usage": usage });
    let answer = openai_says(&[alone]).0.expect("an answer");
    assert_eq!(answer.messages, [] as [Value; 0]);
}

#[test]
fn chatgpt_says_why_it_does_not_answer() {
    let failed = |code: &str| {
        let error = json!({ "code": code, "message": "Sorry." });
        let failed = json!({ "type": "response.failed", "response": { "error": error } });
        openai_says(&[failed]).0.err()
    };
    let why = || "ChatGPT: Sorry.".to_string();
    assert_eq!(failed("server_error"), Some(Failed::Busy(why(), None)));
    assert_eq!(failed("invalid_prompt"), Some(Failed::Other(why())));
    let stopped = |reason: &str| {
        let call = json!({ "type": "function_call", "call_id": "c1", "name": "look",
                           "arguments": "{\"names\":" });
        let response = json!({ "incomplete_details": { "reason": reason }, "output": [call] });
        openai_says(&[json!({ "type": "response.incomplete", "response": response })]).0
    };
    assert!(matches!(
        stopped("content_filter"),
        Err(Failed::Declined(_))
    ));
    let answer = stopped("max_output_tokens").expect("half an answer");
    let cut_off = Err(Call::CUT_OFF.to_string());
    assert_eq!(calls(&answer), [("c1", "look", cut_off)]);
    assert_eq!(answer.messages[0]["arguments"], "{}");
    assert!(matches!(openai_says(&[]).0, Err(Failed::Busy(..))));
}

// --- EXAONE, and others that speak that way -------------------------------

fn exaone() -> completions::Completions {
    completions::Completions {
        name: "EXAONE",
        url: completions::url("https://api.exaone.ai/v1"),
        key: "k".into(),
        model: "k-exaone_v2.5".into(),
        effort: Some("high".into()),
        most: Some(EXAONE_MOST),
        system: "Here.".into(),
        tools: completions::functions(&tools()),
        sees: false,
    }
}

#[test]
fn a_service_is_asked_at_its_address_however_that_is_given() {
    let whole = "https://a.example/v1/chat/completions";
    for base in ["https://a.example", "https://a.example/v1/", whole] {
        assert_eq!(completions::url(base), whole, "{base}");
    }
}

#[test]
fn exaone_is_asked_as_it_is_used_to() {
    let exaone = exaone();
    assert!(!exaone.sees());
    let talk = [exaone.asked(&Said::new("make a cup", &[]))];
    let question = exaone.question(&talk, true);
    assert_eq!(question["model"], "k-exaone_v2.5");
    assert_eq!(question["max_tokens"], 16_384);
    assert_eq!(question["reasoning_effort"], "high");
    assert_eq!(question["messages"][0]["content"], "Here.");
    assert_eq!(question["messages"][1]["content"], "make a cup");
    assert_eq!(question["tools"][0]["function"]["name"], "undo");
    assert!(exaone.question(&talk, false).get("tools").is_none());
    // Words alone stay words; a picture makes parts of them.
    let asked = exaone.asked(&said());
    assert_eq!(asked["content"][0]["text"], WORDS);
    let url = &asked["content"][1]["image_url"]["url"];
    assert_eq!(url, "data:image/jpeg;base64,BAUG");
    // Pictures that tools gave come after all the tools' own words.
    let back = exaone.results(&[done("c1", &["AAAA"]), done("c2", &[])], None);
    let roles: Vec<&Value> = back.iter().map(|m| &m["role"]).collect();
    assert_eq!(roles, ["tool", "tool", "user"]);
    assert_eq!(back[2]["content"][0]["text"], crate::talk::PICTURES);
}

fn exaone_says(answer: &str) -> (Answer, String) {
    let mut reading = completions::Reading::default();
    let (end, shown) = read("EXAONE", answer, |piece, wire| {
        reading.take(piece, wire);
        Ok(false)
    });
    end.expect("read to its end");
    let ear = Ear::default();
    let added = std::cell::RefCell::new(shown);
    let say = |event: Event| {
        if let Event::TextPart(words) = event {
            added.borrow_mut().push_str(&words);
        }
    };
    let answer = reading.finish(&crate::talk::Wire::new("EXAONE", &ear, &say));
    let shown = added.borrow().clone();
    (answer, shown)
}

#[test]
fn an_answer_in_pieces_of_exaones_is_put_together() {
    let delta = |delta: Value| format!("data: {}\n\n", json!({ "choices": [{ "delta": delta }] }));
    let call = |at: u64, id: Option<&str>, name: &str, arguments: &str| {
        let function = match id {
            Some(_) => json!({ "name": name, "arguments": arguments }),
            None => json!({ "arguments": arguments }),
        };
        delta(json!({ "tool_calls": [{ "index": at, "id": id, "function": function }] }))
    };
    let answer = [
        delta(json!({ "role": "assistant", "content": "" })),
        delta(json!({ "reasoning_content": "A cup, then." })),
        delta(json!({ "content": "Look" })),
        delta(json!({ "content": "ing." })),
        call(0, Some("c1"), "look", ""),
        call(0, None, "", "{\"names\":"),
        call(0, None, "", "[\"Cup\"]}"),
        call(1, Some("c2"), "undo", "{}"),
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":70,\"completion_tokens\":9}}\n\n"
            .into(),
        "data: [DONE]\n\n".into(),
    ];
    let (answer, shown) = exaone_says(&answer.concat());
    assert_eq!(shown, "Looking.");
    assert_eq!((answer.read, answer.written), (70, 9));
    let first = ("c1", "look", Ok(json!({ "names": ["Cup"] })));
    assert_eq!(calls(&answer), [first, ("c2", "undo", Ok(json!({})))]);
    let message = &answer.messages[0];
    assert_eq!(message["content"], "Looking.");
    assert_eq!(
        message["tool_calls"][0]["function"]["arguments"],
        "{\"names\":[\"Cup\"]}"
    );
    assert!(
        message.get("reasoning_content").is_none(),
        "its thoughts stay"
    );
}

#[test]
fn an_answer_of_exaones_in_one_piece_or_of_thoughts_alone() {
    let whole = json!({
        "choices": [{
            "finish_reason": "length",
            "message": {
                "content": null,
                "tool_calls": [{ "function": { "name": "look", "arguments": "{\"na" } }],
            },
        }],
    });
    let (answer, shown) = exaone_says(&whole.to_string());
    assert_eq!(shown, "");
    let cut_off = Err(Call::CUT_OFF.to_string());
    assert_eq!(calls(&answer), [("call_0", "look", cut_off)]);
    assert_eq!(answer.messages[0]["content"], Value::Null);
    let only = json!({ "choices": [{ "message": { "reasoning_content": "A cup." } }] });
    let (answer, shown) = exaone_says(&only.to_string());
    assert_eq!(shown, "A cup.");
    assert_eq!(answer.messages[0]["content"], "A cup.");
}

// --- Gemini ---------------------------------------------------------------

fn gemini(model: &str, effort: &str) -> gemini::Gemini {
    let base = "https://generativelanguage.googleapis.com/v1beta/";
    let effort = Some(effort.to_string());
    gemini::Gemini::new(
        base,
        "k".into(),
        model.into(),
        effort,
        "Here.".into(),
        &tools(),
    )
}

#[test]
fn gemini_is_asked_as_its_models_take_it() {
    let own = gemini("gemini-3.8-flash", "max");
    let asked = own.asked(&said());
    assert_eq!(
        asked["parts"][0]["inlineData"]["mimeType"],
        "application/pdf"
    );
    assert_eq!(asked["parts"][1]["inlineData"]["data"], "BAUG");
    assert_eq!(asked["parts"][2]["text"], WORDS);
    let question = own.question(&[asked], true);
    assert_eq!(question["systemInstruction"]["parts"][0]["text"], "Here.");
    let told = &question["tools"][0]["functionDeclarations"];
    assert!(told[0].get("parameters").is_none(), "nothing to give");
    let takes = &told[1]["parameters"];
    assert!(takes.get("$schema").is_none() && takes.get("additionalProperties").is_none());
    assert_eq!(
        takes["properties"]["size"],
        json!({ "anyOf": [{ "type": "integer" }, { "type": "string" }] })
    );
    assert_eq!(
        takes["properties"]["default"]["type"], "boolean",
        "a name stays"
    );
    assert_eq!(takes["required"], json!(["names"]));
    let level = |model: &str, effort: &str| {
        let question = gemini(model, effort).question(&[], false);
        assert!(question.get("tools").is_none());
        question["generationConfig"]["thinkingConfig"]["thinkingLevel"].clone()
    };
    assert_eq!(level("gemini-3.8-flash", "max"), "HIGH");
    assert_eq!(level("gemini-helium", "max"), "XHIGH");
    assert_eq!(level("gemini-flash-latest", "low"), "LOW");
    assert_eq!(level("gemini-2.5-flash", "low"), Value::Null);

    let mut failed = done("", &[]);
    failed.failed = true;
    let more = Said::new("taller", &[]);
    let back = own.results(&[done("f1", &["AAAA"]), failed], Some(&more));
    let parts = &back[0]["parts"];
    let given = &parts[0]["functionResponse"];
    assert_eq!(given["id"], "f1");
    assert_eq!(given["response"]["output"], "a cup");
    assert_eq!(given["parts"][0]["inlineData"]["data"], "AAAA");
    let given = &parts[1]["functionResponse"];
    assert!(given.get("id").is_none());
    assert_eq!(given["response"]["error"], "a cup");
    assert_eq!(parts[2]["text"], "taller");
}

/// Every one of Kreate's tools, in the words Gemini has for them: one other
/// word, and it refuses every message.
#[test]
fn kreates_own_tools_are_told_in_geminis_words() {
    const WORDS: [&str; 21] = [
        "type",
        "format",
        "title",
        "description",
        "nullable",
        "enum",
        "maxItems",
        "minItems",
        "properties",
        "required",
        "minProperties",
        "maxProperties",
        "minLength",
        "maxLength",
        "pattern",
        "example",
        "anyOf",
        "propertyOrdering",
        "items",
        "minimum",
        "maximum",
    ];
    fn check(tool: &str, takes: &Value) {
        for (key, value) in takes.as_object().into_iter().flatten() {
            assert!(WORDS.contains(&&**key), "{tool}: {key}");
            match key.as_str() {
                "properties" => {
                    let each = value.as_object().expect("names").values();
                    each.for_each(|takes| check(tool, takes));
                }
                "items" => check(tool, value),
                "anyOf" => {
                    let each = value.as_array().expect("choices").iter();
                    each.for_each(|takes| check(tool, takes));
                }
                "type" => assert!(value.is_string(), "{tool}: {value}"),
                _ => {}
            }
        }
    }
    let there = kreate_mcp::tools();
    let there = there.as_array().expect("a list");
    assert!(there.len() > 20);
    for tool in there {
        let name = tool["name"].as_str().expect("a name");
        check(name, &gemini::schema(&tool["inputSchema"]));
    }
}

fn gemini_says(pieces: &[Value]) -> (Result<Answer, Failed>, String) {
    let answer: String = pieces
        .iter()
        .map(|p| format!("data: {p}\r\n\r\n"))
        .collect();
    let mut reading = gemini::Reading::default();
    let (end, shown) = read("Gemini", &answer, |piece, wire| {
        reading.take(piece, wire);
        Ok(false)
    });
    (end.and_then(|_| reading.finish()), shown)
}

fn candidate(parts: Value, ended: Option<&str>) -> Value {
    json!({ "candidates": [{
        "content": { "role": "model", "parts": parts },
        "finishReason": ended,
    }]})
}

#[test]
fn geminis_answer_is_read_as_it_is_written() {
    let call = json!({ "id": "f1", "name": "look", "args": { "names": ["Cup"] } });
    let mut last = candidate(
        json!([{ "functionCall": call, "thoughtSignature": "c2ln" }]),
        Some("STOP"),
    );
    last["usageMetadata"] = json!({
        "promptTokenCount": 500,
        "candidatesTokenCount": 20,
        "thoughtsTokenCount": 30,
    });
    let pieces = [
        candidate(json!([{ "text": "Hm.", "thought": true }]), None),
        candidate(json!([{ "text": "Look" }]), None),
        candidate(json!([{ "text": "ing." }]), None),
        candidate(json!([{ "text": "", "thoughtSignature": "YQ" }]), None),
        last,
    ];
    let (answer, shown) = gemini_says(&pieces);
    assert_eq!(shown, "Looking.");
    let answer = answer.expect("an answer");
    assert_eq!((answer.read, answer.written), (500, 50));
    let given = Ok(json!({ "names": ["Cup"] }));
    assert_eq!(calls(&answer), [("f1", "look", given)]);
    // The words together, and what is signed as it came.
    let parts = &answer.messages[0]["parts"];
    assert_eq!(parts[1], json!({ "text": "Looking." }));
    assert_eq!(parts[2]["thoughtSignature"], "YQ");
    assert_eq!(parts[3]["thoughtSignature"], "c2ln");
    assert_eq!(answer.messages[0]["role"], "model");
}

#[test]
fn gemini_says_why_it_does_not_answer() {
    let ended = |why: &str| gemini_says(&[candidate(json!([]), Some(why))]).0.err();
    let lost = ended("MALFORMED_FUNCTION_CALL");
    assert!(matches!(lost, Some(Failed::Busy(_, None))), "{lost:?}");
    assert!(matches!(ended("SAFETY"), Some(Failed::Declined(_))));
    let blocked = json!({ "promptFeedback": { "blockReason": "PROHIBITED_CONTENT" } });
    let why = gemini_says(&[blocked]).0.err();
    assert!(matches!(why, Some(Failed::Declined(_))), "{why:?}");
    assert_eq!(ended("MAX_TOKENS"), None);
}
