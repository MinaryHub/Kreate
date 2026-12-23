//! Direct HTTPS AI API clients for Anthropic (Claude), OpenAI (ChatGPT),
//! Google (Gemini), and LG AI Research (EXAONE), running Kreate's MCP tool
//! loop in-process over `ureq` + `rustls` with no external CLI binary
//! (Claude Code, Codex, Gemini CLI, or Node.js) required whenever an API key
//! is configured.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::claude::{Event, Provider};
use crate::ollama::{Connector, Stop};

const MAX_ROUNDS: usize = 20;
const MAX_RESULT_CHARS: usize = 24_000;
const MAX_HISTORY_CHARS: usize = 160_000;
const API_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
/// Claude's answers come whole rather than streamed, and one that thinks
/// first can take minutes.
const CLAUDE_TIMEOUT: Duration = Duration::from_secs(600);
const CLAUDE_MAX_TOKENS: u32 = 16_000;
const EXAONE_DEFAULT_MAX_TOKENS: u32 = 16_384;

/// Resolves an API key for `provider` from Kreate's key store first, then from
/// standard environment variables (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`,
/// `GEMINI_API_KEY`, `EXAONE_API_KEY`).
pub fn api_key_for(provider: Provider) -> Option<String> {
    let service = provider.service()?;
    if let Some(k) = crate::ai_keys::key(service) {
        return Some(k);
    }
    for var in service.variables() {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Resolves the API Base URL in priority order: saved UI setting -> env var -> built-in default.
fn resolve_base_url(service: crate::ai_keys::Service, env_var: &str) -> String {
    if let Some(saved) = crate::ai_keys::base_url(service) {
        return saved;
    }
    if let Ok(env) = std::env::var(env_var) {
        let trimmed = env.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    service.default_base_url().to_string()
}

/// Formats a readable API error message from a non-2xx HTTP status and response
/// body (extracting JSON `error.message` / `message` / `detail` when available).
fn extract_api_error(label: &str, status: u16, body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(body) {
        let msg = val
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
            .or_else(|| val.get("message").and_then(Value::as_str))
            .or_else(|| val.get("detail").and_then(Value::as_str));
        if let Some(msg) = msg.map(str::trim).filter(|s| !s.is_empty()) {
            return format!("{label} (HTTP {status}): {msg}");
        }
    }
    let snippet: String = body.trim().chars().take(240).collect();
    if snippet.is_empty() {
        format!("{label}: HTTP {status}")
    } else {
        format!("{label} (HTTP {status}): {snippet}")
    }
}

/// Default model name when the user left the model box on "Default".
pub fn default_model(provider: Provider, requested: Option<&str>) -> String {
    if let Some(m) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        // Translate Claude Code short aliases to current Anthropic API model IDs.
        if provider == Provider::Claude {
            return match m {
                "fable" => "claude-fable-5-2".to_string(),
                "opus" => "claude-opus-5-5".to_string(),
                "sonnet" => "claude-sonnet-5-5".to_string(),
                "haiku" => "claude-haiku-5-5".to_string(),
                other => other.to_string(),
            };
        }
        // Normalise common K-EXAONE 2.5 spellings to the exact API model ID.
        if provider == Provider::Exaone {
            return match m.to_ascii_lowercase().as_str() {
                "exaone" | "k-exaone" | "k-exaone-2.5" | "k-exaone-v2.5" | "k-exaone_v2.5" => {
                    "k-exaone_v2.5".to_string()
                }
                _ => m.to_string(),
            };
        }
        return m.to_string();
    }
    match provider {
        Provider::Claude => "claude-sonnet-5-5".to_string(),
        Provider::ChatGpt => "gpt-4.1".to_string(),
        Provider::Gemini => "gemini-2.5-flash".to_string(),
        Provider::Exaone => "k-exaone_v2.5".to_string(),
        Provider::Ollama => String::new(),
    }
}

/// Shortens a conversation past `max_chars`: whole turns from the front, then
/// the older tool results of the turn under way. A leading system message and
/// the newest turn always stay.
///
/// Whole turns, because the providers refuse a conversation in which a tool's
/// call and its result do not come as a pair, or which begins with an answer:
/// cut one message at a time, every message after that was refused until a new
/// chat was started.
pub fn prune_history(history: &mut Vec<Value>, max_chars: usize) {
    let total = |h: &[Value]| -> usize { h.iter().map(weight).sum() };
    if total(history) <= max_chars {
        return;
    }
    let first = usize::from(role(history.first()) == Some("system"));
    while total(history) > max_chars {
        let next = (first + 1..history.len()).find(|i| is_question(&history[*i]));
        let Some(next) = next else { break };
        history.drain(first..next);
    }
    let recent = history.len().saturating_sub(4);
    for i in first..recent {
        if total(history) <= max_chars {
            break;
        }
        forget_results(&mut history[i]);
    }
    // Claude's thinking is signed for the conversation it was thought in, and
    // is refused in one that has been shortened. Left out, it is fine.
    for message in history.iter_mut() {
        if let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) {
            let thinking = |b: &Value| {
                matches!(
                    b.get("type").and_then(Value::as_str),
                    Some("thinking" | "redacted_thinking")
                )
            };
            if !blocks.iter().all(thinking) {
                blocks.retain(|b| !thinking(b));
            }
        }
    }
}

fn role(message: Option<&Value>) -> Option<&str> {
    message?.get("role")?.as_str()
}

/// How long a message is, a picture or a PDF counted as a page of words: its
/// base64 is megabytes, and would push out everything said around it.
fn weight(value: &Value) -> usize {
    const FILE: usize = 6_000;
    match value {
        Value::String(s) => s.len().min(if s.starts_with("data:") {
            FILE
        } else {
            s.len()
        }),
        Value::Array(items) => items.iter().map(weight).sum(),
        Value::Object(map) if map.get("type").and_then(Value::as_str) == Some("base64") => FILE,
        Value::Object(map) => map.iter().map(|(k, v)| k.len() + weight(v)).sum(),
        _ => 4,
    }
}

/// Whether a message is the person's own, and not a tool's results, which
/// Claude and Gemini take from the same role.
fn is_question(message: &Value) -> bool {
    let holds = |list: &str, test: &dyn Fn(&Value) -> bool| {
        message
            .get(list)
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(test))
    };
    role(Some(message)) == Some("user")
        && !holds("content", &|b| {
            b.get("type").and_then(Value::as_str) == Some("tool_result")
        })
        && !holds("parts", &|p| p.get("functionResponse").is_some())
}

/// Empties a message's tool results, leaving that there were some.
fn forget_results(message: &mut Value) {
    const GONE: &str = "[an older result, left out to keep the conversation short]";
    if role(Some(message)) == Some("tool") {
        message["content"] = json!(GONE);
        return;
    }
    for block in message
        .get_mut("content")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if block.get("type").and_then(Value::as_str) == Some("tool_result") {
            block["content"] = json!(GONE);
        }
    }
    for part in message
        .get_mut("parts")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(response) = part.get_mut("functionResponse") {
            response["response"]["result"] = json!(GONE);
        }
    }
}

/// What a call the person stopped before it ran is answered with: every call
/// must be answered, or the provider refuses the conversation from then on.
const STOPPED_CALL: &str = "not run: the person stopped the answer";

/// The person's message as OpenAI takes it: words, or words and pictures.
pub fn openai_content(words: String, attachments: &[crate::attach::Attachment]) -> Value {
    let mut content = vec![json!({ "type": "text", "text": words })];
    for a in attachments {
        if let crate::attach::Kind::Image { media_type, .. } = &a.kind {
            let data = crate::bridge::base64(&a.data);
            content.push(json!({
                "type": "image_url",
                "image_url": { "url": format!("data:{media_type};base64,{data}") },
            }));
        }
    }
    if content.len() == 1 {
        return content[0]["text"].take();
    }
    Value::Array(content)
}

fn truncate_result(text: String) -> String {
    if text.len() <= MAX_RESULT_CHARS {
        return text;
    }
    let cut = text
        .char_indices()
        .take_while(|(i, _)| *i < MAX_RESULT_CHARS)
        .last()
        .map_or(0, |(i, c)| i + c.len_utf8());
    format!(
        "{}\n[… truncated: {} characters total]",
        &text[..cut],
        text.len()
    )
}

/// Builds an OpenAI-compatible `/chat/completions` URL from a base URL such as
/// `https://api.exaone.ai`, `https://api.exaone.ai/v1`, or a full endpoint URL.
fn chat_completions_url(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Runs one assistant turn against Anthropic, OpenAI, Gemini, or EXAONE
/// directly over HTTPS, calling `kreate-mcp` tools until the model finishes
/// answering.
#[allow(clippy::too_many_arguments)]
pub fn turn(
    provider: Provider,
    api_key: String,
    model: String,
    effort: Option<String>,
    history: Arc<Mutex<Vec<Value>>>,
    said: Value,
    connector: PathBuf,
    system: &'static str,
    stop: Arc<Stop>,
    tx: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let say = |event: Event| {
        let _ = tx.send(event);
        wake();
    };
    let end = run(
        provider,
        &api_key,
        &model,
        effort.as_deref(),
        &history,
        said,
        &connector,
        system,
        &stop,
        &say,
    )
    .err();
    // A question that was never answered — the line down, the key refused —
    // is asked again by the person; kept, it went along twice.
    if end.is_some() {
        if let Ok(mut h) = history.lock() {
            if h.last().is_some_and(is_question) {
                h.pop();
            }
        }
    }
    say(Event::Done(end));
}

#[allow(clippy::too_many_arguments)]
fn run(
    provider: Provider,
    api_key: &str,
    model: &str,
    effort: Option<&str>,
    history: &Mutex<Vec<Value>>,
    said: Value,
    connector: &Path,
    system: &str,
    stop: &Stop,
    say: &dyn Fn(Event),
) -> Result<(), String> {
    let mut mcp = Connector::start(connector)?;
    let hello = mcp.call(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "kreate-direct-api", "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;
    mcp.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
    let listed = mcp.call("tools/list", json!({}))?;
    let mcp_tools = listed
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let instructions = hello
        .get("instructions")
        .and_then(Value::as_str)
        .unwrap_or("");
    let full_system = if instructions.is_empty() {
        system.to_string()
    } else {
        format!("{system}\n\n{instructions}")
    };

    match provider {
        Provider::Claude => run_anthropic(
            api_key,
            model,
            effort,
            &full_system,
            &mcp_tools,
            &mut mcp,
            history,
            said,
            stop,
            say,
        ),
        Provider::ChatGpt => {
            let endpoint = resolve_base_url(crate::ai_keys::Service::OpenAi, "OPENAI_BASE_URL");
            let url = chat_completions_url(&endpoint);
            run_openai_compatible(
                "OpenAI",
                &url,
                api_key,
                model,
                None,
                None,
                &full_system,
                &mcp_tools,
                &mut mcp,
                history,
                said,
                stop,
                say,
            )
        }
        Provider::Exaone => {
            let endpoint = resolve_base_url(crate::ai_keys::Service::Exaone, "EXAONE_BASE_URL");
            let url = chat_completions_url(&endpoint);
            run_openai_compatible(
                "EXAONE",
                &url,
                api_key,
                model,
                effort,
                Some(EXAONE_DEFAULT_MAX_TOKENS),
                &full_system,
                &mcp_tools,
                &mut mcp,
                history,
                said,
                stop,
                say,
            )
        }
        Provider::Gemini => run_gemini(
            api_key,
            model,
            &full_system,
            &mcp_tools,
            &mut mcp,
            history,
            said,
            stop,
            say,
        ),
        Provider::Ollama => Err("Ollama uses its own local client".into()),
    }
}

fn call_mcp_tool(
    mcp: &mut Connector,
    name: &str,
    arguments: &Value,
    say: &dyn Fn(Event),
) -> (String, bool) {
    say(Event::Tool {
        name: name.to_string(),
        detail: crate::claude::tool_detail(name, arguments),
    });
    let (content, _, failed) = match mcp.call(
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    ) {
        Ok(result) => crate::ollama::tool_result(&result),
        Err(why) => (why, Vec::new(), true),
    };
    let content = truncate_result(content);
    if failed {
        say(Event::ToolError(content.clone()));
    }
    (content, failed)
}

#[allow(clippy::too_many_arguments)]
fn run_anthropic(
    api_key: &str,
    model: &str,
    effort: Option<&str>,
    system: &str,
    mcp_tools: &[Value],
    mcp: &mut Connector,
    history: &Mutex<Vec<Value>>,
    said: Value,
    stop: &Stop,
    say: &dyn Fn(Event),
) -> Result<(), String> {
    let tools: Vec<Value> = mcp_tools
        .iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?;
            Some(json!({
                "name": name,
                "description": t.get("description").and_then(Value::as_str).unwrap_or(""),
                "input_schema": t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"})),
            }))
        })
        .collect();

    {
        let mut h = history.lock().map_err(|_| "conversation lock poisoned")?;
        h.push(json!({ "role": "user", "content": said }));
        prune_history(&mut h, MAX_HISTORY_CHARS);
    }

    let endpoint = resolve_base_url(crate::ai_keys::Service::Anthropic, "ANTHROPIC_BASE_URL");
    let url = format!("{}/v1/messages", endpoint.trim_end_matches('/'));

    for round in 0..=MAX_ROUNDS {
        if stop.stopped() {
            return Err("stopped".into());
        }
        let messages = {
            let mut h = history.lock().map_err(|_| "conversation lock poisoned")?;
            prune_history(&mut h, MAX_HISTORY_CHARS);
            h.clone()
        };
        let mut body = json!({
            "model": model,
            "max_tokens": CLAUDE_MAX_TOKENS,
            "system": system,
            "messages": messages,
        });
        if let Some(effort) = effort.map(str::trim).filter(|s| !s.is_empty()) {
            body["output_config"] = json!({ "effort": effort });
        }
        if !tools.is_empty() {
            // Always named, as the calls already made refer to them; on the
            // last round they are only not to be used.
            body["tools"] = json!(tools);
            if round == MAX_ROUNDS {
                body["tool_choice"] = json!({ "type": "none" });
            }
        }
        let (status, resp_text) = crate::http::post_text_with_status(
            &url,
            &[
                ("Content-Type", "application/json"),
                ("x-api-key", api_key),
                ("anthropic-version", "2023-06-01"),
            ],
            body.to_string().as_bytes(),
            CLAUDE_TIMEOUT,
            MAX_RESPONSE_BYTES,
        )?;
        if !(200..300).contains(&status) {
            return Err(extract_api_error("Anthropic", status, &resp_text));
        }
        let resp: Value =
            serde_json::from_str(&resp_text).map_err(|e| format!("Anthropic invalid JSON: {e}"))?;
        if let Some(err) = resp
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
        {
            return Err(format!("Anthropic: {err}"));
        }
        let content = resp
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let ended = resp.get("stop_reason").and_then(Value::as_str);
        if ended == Some("refusal") {
            return Err("Claude declined to answer this.".into());
        }
        // An empty answer is not one the next request may carry.
        if content.is_empty() {
            return Ok(());
        }
        // Cut off at the length limit, a call last in the answer is not whole.
        let cut_off = (ended == Some("max_tokens")).then(|| content.len() - 1);
        history
            .lock()
            .map_err(|_| "conversation lock poisoned")?
            .push(json!({ "role": "assistant", "content": content }));

        let mut tool_results = Vec::new();
        for (i, block) in content.iter().enumerate() {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(t) = block.get("text").and_then(Value::as_str) {
                        if !t.is_empty() {
                            say(Event::TextPart(t.to_string()));
                        }
                    }
                }
                Some("tool_use") => {
                    let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    let (out, failed) = if stop.stopped() {
                        (STOPPED_CALL.to_string(), true)
                    } else if cut_off == Some(i) {
                        let why = "not run: the call was cut off at the length limit; \
                                   send it again in smaller parts";
                        (why.to_string(), true)
                    } else {
                        call_mcp_tool(mcp, name, &input, say)
                    };
                    tool_results.push(json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": out,
                        "is_error": failed,
                    }));
                }
                _ => {}
            }
        }
        if tool_results.is_empty() {
            return Ok(());
        }
        history
            .lock()
            .map_err(|_| "conversation lock poisoned")?
            .push(json!({ "role": "user", "content": tool_results }));
    }
    Ok(())
}

/// Drops verbose `reasoning_content` / `reasoning` fields before storing an
/// assistant message in conversation history so subsequent rounds stay compact.
fn strip_reasoning_for_history(mut message: Value) -> Value {
    if let Some(map) = message.as_object_mut() {
        map.remove("reasoning_content");
        map.remove("reasoning");
    }
    message
}

fn build_openai_request(
    model: &str,
    messages: &[Value],
    tools: &[Value],
    include_tools: bool,
    reasoning_effort: Option<&str>,
    max_tokens: Option<u32>,
) -> Value {
    let mut body = json!({
        "model": model,
        "messages": messages,
    });
    if let Some(limit) = max_tokens {
        body["max_tokens"] = json!(limit);
    }
    if let Some(effort) = reasoning_effort.map(str::trim).filter(|s| !s.is_empty()) {
        body["reasoning_effort"] = json!(effort);
    }
    if include_tools && !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    body
}

struct StreamedOpenAiTurn {
    message: Value,
    tool_calls: Vec<Value>,
    usage: Option<(u64, u64)>,
}

/// Reads an OpenAI-compatible SSE response stream (or falls back to a plain
/// JSON completion response if the server ignored `"stream": true`).
/// Streams `delta.content` chunks immediately via `say(Event::TextPart)` and
/// checks `stop.stopped()` on every line for responsive cancellation.
fn read_openai_sse_response<R: BufRead>(
    label: &str,
    mut reader: R,
    stop: &Stop,
    say: &dyn Fn(Event),
) -> Result<StreamedOpenAiTurn, String> {
    let mut raw_non_sse = String::new();
    let mut saw_sse = false;
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls_by_index: std::collections::BTreeMap<usize, (String, String, String)> =
        std::collections::BTreeMap::new();
    let mut usage: Option<(u64, u64)> = None;

    let mut line = String::new();
    loop {
        if stop.stopped() {
            return Err("stopped".into());
        }
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("{label} stream read error: {e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            if !saw_sse {
                raw_non_sse.push_str(&line);
            }
            continue;
        };
        saw_sse = true;
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        let chunk: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(err) = chunk
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
        {
            return Err(format!("{label}: {err}"));
        }
        if let Some(u) = chunk.get("usage") {
            let input = u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output = u
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if input > 0 || output > 0 {
                usage = Some((input, output));
            }
        }
        let Some(delta) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("delta"))
        else {
            continue;
        };
        if let Some(piece) = delta.get("content").and_then(Value::as_str) {
            if !piece.is_empty() {
                content.push_str(piece);
                say(Event::TextPart(piece.to_string()));
            }
        }
        if let Some(piece) = delta.get("reasoning_content").and_then(Value::as_str) {
            reasoning.push_str(piece);
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in calls {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let entry = tool_calls_by_index.entry(idx).or_default();
                if let Some(id) = tc.get("id").and_then(Value::as_str) {
                    if !id.is_empty() {
                        entry.0 = id.to_string();
                    }
                }
                if let Some(func) = tc.get("function") {
                    if let Some(name) = func.get("name").and_then(Value::as_str) {
                        entry.1.push_str(name);
                    }
                    if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                        entry.2.push_str(args);
                    }
                }
            }
        }
    }

    if !saw_sse && !raw_non_sse.trim().is_empty() {
        let resp: Value =
            serde_json::from_str(&raw_non_sse).map_err(|e| format!("{label} invalid JSON: {e}"))?;
        if let Some(err) = resp
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
        {
            return Err(format!("{label}: {err}"));
        }
        if let Some(u) = resp.get("usage") {
            let input = u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output = u
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if input > 0 || output > 0 {
                usage = Some((input, output));
            }
        }
        let message = resp
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("message"))
            .cloned()
            .ok_or_else(|| format!("{label} returned no message"))?;
        let tool_calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(text) = message
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            say(Event::TextPart(text.to_string()));
        } else if tool_calls.is_empty() {
            if let Some(r) = message
                .get("reasoning_content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                say(Event::TextPart(r.to_string()));
            }
        }
        return Ok(StreamedOpenAiTurn {
            message: strip_reasoning_for_history(message),
            tool_calls,
            usage,
        });
    }

    let tool_calls: Vec<Value> = tool_calls_by_index
        .into_iter()
        .map(|(idx, (id, name, args))| {
            let call_id = if id.is_empty() {
                format!("call_{idx}")
            } else {
                id
            };
            json!({
                "id": call_id,
                "type": "function",
                "function": {
                    "name": name,
                    "arguments": args,
                }
            })
        })
        .collect();

    if content.is_empty() && tool_calls.is_empty() && !reasoning.is_empty() {
        say(Event::TextPart(reasoning.clone()));
        content = reasoning;
    }

    let mut message = json!({
        "role": "assistant",
        "content": if content.is_empty() { Value::Null } else { Value::String(content) },
    });
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls.clone());
    }
    Ok(StreamedOpenAiTurn {
        message,
        tool_calls,
        usage,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_openai_compatible(
    label: &str,
    url: &str,
    api_key: &str,
    model: &str,
    reasoning_effort: Option<&str>,
    max_tokens: Option<u32>,
    system: &str,
    mcp_tools: &[Value],
    mcp: &mut Connector,
    history: &Mutex<Vec<Value>>,
    said: Value,
    stop: &Stop,
    say: &dyn Fn(Event),
) -> Result<(), String> {
    let tools: Vec<Value> = mcp_tools
        .iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?;
            Some(json!({
                "type": "function",
                "function": {
                    "name": name,
                    "description": t.get("description").and_then(Value::as_str).unwrap_or(""),
                    "parameters": t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"})),
                }
            }))
        })
        .collect();

    {
        let mut h = history.lock().map_err(|_| "conversation lock poisoned")?;
        if h.is_empty() {
            h.push(json!({ "role": "system", "content": system }));
        }
        h.push(json!({ "role": "user", "content": said }));
        prune_history(&mut h, MAX_HISTORY_CHARS);
    }

    let auth = format!("Bearer {api_key}");

    for round in 0..=MAX_ROUNDS {
        if stop.stopped() {
            return Err("stopped".into());
        }
        let messages = {
            let mut h = history.lock().map_err(|_| "conversation lock poisoned")?;
            prune_history(&mut h, MAX_HISTORY_CHARS);
            h.clone()
        };
        let mut body = build_openai_request(
            model,
            &messages,
            &tools,
            round < MAX_ROUNDS,
            reasoning_effort,
            max_tokens,
        );
        body["stream"] = json!(true);
        let (status, mut reader) = crate::http::post_stream_with_status(
            url,
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &auth),
            ],
            body.to_string().as_bytes(),
            Duration::from_secs(20),
            API_TIMEOUT,
        )?;
        if !(200..300).contains(&status) {
            let mut err_body = String::new();
            let _ = std::io::Read::read_to_string(
                &mut std::io::Read::take(&mut reader, 64 * 1024),
                &mut err_body,
            );
            return Err(extract_api_error(label, status, &err_body));
        }
        let streamed = read_openai_sse_response(label, reader, stop, say)?;
        if let Some((input, output)) = streamed.usage {
            say(Event::Usage {
                input,
                output,
                cost: None,
            });
        }
        // An empty answer is not one the next request may carry.
        if streamed.tool_calls.is_empty()
            && streamed.message.get("content").is_none_or(Value::is_null)
        {
            return Ok(());
        }
        history
            .lock()
            .map_err(|_| "conversation lock poisoned")?
            .push(streamed.message);
        if streamed.tool_calls.is_empty() {
            return Ok(());
        }
        for call in streamed.tool_calls {
            let id = call.get("id").and_then(Value::as_str).unwrap_or("");
            let func = call.get("function").cloned().unwrap_or(Value::Null);
            let name = func.get("name").and_then(Value::as_str).unwrap_or("");
            let args: Value = match func.get("arguments") {
                Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                Some(v) => v.clone(),
                None => json!({}),
            };
            let out = if stop.stopped() {
                STOPPED_CALL.to_string()
            } else {
                call_mcp_tool(mcp, name, &args, say).0
            };
            history
                .lock()
                .map_err(|_| "conversation lock poisoned")?
                .push(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": out,
                }));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_gemini(
    api_key: &str,
    model: &str,
    system: &str,
    mcp_tools: &[Value],
    mcp: &mut Connector,
    history: &Mutex<Vec<Value>>,
    said: Value,
    stop: &Stop,
    say: &dyn Fn(Event),
) -> Result<(), String> {
    let declarations: Vec<Value> = mcp_tools
        .iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?;
            Some(json!({
                "name": name,
                "description": t.get("description").and_then(Value::as_str).unwrap_or(""),
                "parameters": sanitize_gemini_schema(
                    &t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"}))
                ),
            }))
        })
        .collect();

    {
        let mut h = history.lock().map_err(|_| "conversation lock poisoned")?;
        h.push(json!({ "role": "user", "parts": [{ "text": said }] }));
        prune_history(&mut h, MAX_HISTORY_CHARS);
    }

    let endpoint = resolve_base_url(crate::ai_keys::Service::Google, "GEMINI_BASE_URL");
    let url = format!(
        "{}/v1beta/models/{model}:generateContent",
        endpoint.trim_end_matches('/')
    );

    for round in 0..=MAX_ROUNDS {
        if stop.stopped() {
            return Err("stopped".into());
        }
        let contents = {
            let mut h = history.lock().map_err(|_| "conversation lock poisoned")?;
            prune_history(&mut h, MAX_HISTORY_CHARS);
            h.clone()
        };
        let mut body = json!({
            "system_instruction": { "parts": [{ "text": system }] },
            "contents": contents,
        });
        if round < MAX_ROUNDS && !declarations.is_empty() {
            body["tools"] = json!([{ "function_declarations": declarations }]);
        }
        let (status, resp_text) = crate::http::post_text_with_status(
            &url,
            &[
                ("Content-Type", "application/json"),
                ("x-goog-api-key", api_key),
            ],
            body.to_string().as_bytes(),
            API_TIMEOUT,
            MAX_RESPONSE_BYTES,
        )?;
        if !(200..300).contains(&status) {
            return Err(extract_api_error("Gemini", status, &resp_text));
        }
        let resp: Value =
            serde_json::from_str(&resp_text).map_err(|e| format!("Gemini invalid JSON: {e}"))?;
        if let Some(err) = resp
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
        {
            return Err(format!("Gemini: {err}"));
        }
        let parts = resp
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if parts.is_empty() {
            return Ok(());
        }
        history
            .lock()
            .map_err(|_| "conversation lock poisoned")?
            .push(json!({ "role": "model", "parts": parts }));

        let mut fn_responses = Vec::new();
        for part in &parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    say(Event::TextPart(text.to_string()));
                }
            }
            if let Some(fc) = part.get("functionCall") {
                let name = fc.get("name").and_then(Value::as_str).unwrap_or("");
                let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                let (out, failed) = if stop.stopped() {
                    (STOPPED_CALL.to_string(), true)
                } else {
                    call_mcp_tool(mcp, name, &args, say)
                };
                fn_responses.push(json!({
                    "functionResponse": {
                        "name": name,
                        "response": { "result": out, "error": failed }
                    }
                }));
            }
        }
        if fn_responses.is_empty() {
            return Ok(());
        }
        history
            .lock()
            .map_err(|_| "conversation lock poisoned")?
            .push(json!({ "role": "user", "parts": fn_responses }));
    }
    Ok(())
}

/// Strips JSON Schema keywords Gemini's `function_declarations` rejects (such as
/// `additionalProperties` and `$schema`).
fn sanitize_gemini_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(k.as_str(), "additionalProperties" | "$schema" | "default") {
                    continue;
                }
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_gemini_schema).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six turns, each a question, a call, its long result and an answer, in
    /// each provider's own form.
    fn long_talks() -> Vec<Vec<Value>> {
        let long = "x".repeat(400);
        let mut talks = vec![
            Vec::new(),
            vec![json!({"role": "system", "content": "s"})],
            vec![],
        ];
        for i in 0..6 {
            talks[0].extend([
                json!({"role": "user", "content": format!("q{i}")}),
                json!({"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "", "signature": "sig"},
                    {"type": "tool_use", "id": "t", "name": "n", "input": {}}]}),
                json!({"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t", "content": long}]}),
                json!({"role": "assistant", "content": [{"type": "text", "text": "a"}]}),
            ]);
            talks[1].extend([
                json!({"role": "user", "content": format!("q{i}")}),
                json!({"role": "assistant", "content": null, "tool_calls": [{"id": "t"}]}),
                json!({"role": "tool", "tool_call_id": "t", "content": long}),
                json!({"role": "assistant", "content": "a"}),
            ]);
            talks[2].extend([
                json!({"role": "user", "parts": [{"text": format!("q{i}")}]}),
                json!({"role": "model", "parts": [{"functionCall": {"name": "n"}}]}),
                json!({"role": "user", "parts": [
                    {"functionResponse": {"name": "n", "response": {"result": long}}}]}),
                json!({"role": "model", "parts": [{"text": "a"}]}),
            ]);
        }
        talks
    }

    #[test]
    fn a_shortened_talk_begins_with_a_question_and_keeps_calls_with_results() {
        for mut h in long_talks() {
            let first = usize::from(h[0]["role"] == "system");
            prune_history(&mut h, 1500);
            assert!(h.len() < 24 && h.len() > first + 3, "{}", h.len());
            assert!(is_question(&h[first]), "{}", h[first]);
            assert_eq!((h.len() - first) % 4, 0, "whole turns");
            assert!(!json!(h).to_string().contains("signature"));
        }
    }

    #[test]
    fn one_long_turn_loses_its_older_results_and_no_message() {
        let long = "x".repeat(400);
        let mut h = vec![json!({"role": "user", "content": "q"})];
        for _ in 0..8 {
            h.push(json!({"role": "assistant", "content": null, "tool_calls": [{"id": "t"}]}));
            h.push(json!({"role": "tool", "tool_call_id": "t", "content": long}));
        }
        prune_history(&mut h, 1800);
        assert_eq!(h.len(), 17);
        assert!(h[2]["content"].as_str().unwrap().starts_with("[an older"));
        assert_eq!(h[16]["content"], json!(long));
    }

    #[test]
    fn a_picture_goes_to_openai_and_does_not_push_the_talk_out() {
        let a =
            crate::attach::Attachment::from_rgba("p".into(), 64, 64, vec![9; 64 * 64 * 4]).unwrap();
        assert_eq!(openai_content("hi".into(), &[]), json!("hi"));
        let content = openai_content("hi".into(), &[a]);
        assert!(content[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        let big = json!({"type": "image", "source": {
            "type": "base64", "data": "A".repeat(3_000_000)}});
        let mut h = vec![
            json!({"role": "user", "content": "q"}),
            json!({"role": "assistant", "content": "a"}),
            json!({"role": "user", "content": [big]}),
        ];
        prune_history(&mut h, MAX_HISTORY_CHARS);
        assert_eq!(h.len(), 3);
    }

    #[test]
    fn prune_history_keeps_system_and_recent_turns() {
        let mut h = vec![json!({"role": "system", "content": "sys"})];
        for i in 0..20 {
            h.push(json!({"role": "user", "content": format!("msg {i} {}", "x".repeat(200))}));
        }
        prune_history(&mut h, 1500);
        assert_eq!(h[0]["role"], "system");
        assert!(h.len() < 12);
        assert!(h.last().unwrap()["content"]
            .as_str()
            .unwrap()
            .starts_with("msg 19"));
    }

    #[test]
    fn default_model_maps_claude_aliases() {
        assert_eq!(
            default_model(Provider::Claude, Some("sonnet")),
            "claude-sonnet-5-5"
        );
        assert_eq!(
            default_model(Provider::Claude, Some("opus")),
            "claude-opus-5-5"
        );
        // Every name the panel offers is one the API knows.
        for name in Provider::Claude.suggested_models() {
            assert!(default_model(Provider::Claude, Some(name)).starts_with("claude-"));
        }
        assert_eq!(default_model(Provider::ChatGpt, None), "gpt-4.1");
        assert_eq!(default_model(Provider::Gemini, None), "gemini-2.5-flash");
        assert_eq!(default_model(Provider::Exaone, None), "k-exaone_v2.5");
        assert_eq!(
            default_model(Provider::Exaone, Some("k-exaone-2.5")),
            "k-exaone_v2.5"
        );
        assert_eq!(
            default_model(Provider::Exaone, Some("exaone-v4.5_33b")),
            "exaone-v4.5_33b"
        );
    }

    #[test]
    fn exaone_url_and_request_builder_handle_base_url_and_reasoning() {
        assert_eq!(
            chat_completions_url("https://api.exaone.ai"),
            "https://api.exaone.ai/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.exaone.ai/v1/"),
            "https://api.exaone.ai/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.exaone.ai/v1/chat/completions"),
            "https://api.exaone.ai/v1/chat/completions"
        );
        let req = build_openai_request(
            "k-exaone_v2.5",
            &[json!({"role": "user", "content": "hi"})],
            &[json!({"type": "function", "function": {"name": "ping"}})],
            true,
            Some("low"),
            Some(16_384),
        );
        assert_eq!(req["model"], "k-exaone_v2.5");
        assert_eq!(req["reasoning_effort"], "low");
        assert_eq!(req["max_tokens"], 16_384);
        assert!(req["tools"].is_array());

        let cleaned = strip_reasoning_for_history(json!({
            "role": "assistant",
            "content": "done",
            "reasoning_content": "long internal chain of thought",
            "tool_calls": [{"id": "1"}]
        }));
        assert!(cleaned.get("reasoning_content").is_none());
        assert_eq!(cleaned["content"], "done");
        assert!(cleaned["tool_calls"].is_array());
    }

    #[test]
    fn sanitize_gemini_schema_removes_unsupported_keys() {
        let s = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "additionalProperties": false,
            "properties": { "a": { "type": "string", "default": "x" } }
        });
        let clean = sanitize_gemini_schema(&s);
        assert!(clean.get("$schema").is_none());
        assert!(clean.get("additionalProperties").is_none());
        assert!(clean["properties"]["a"].get("default").is_none());
        assert_eq!(clean["properties"]["a"]["type"], "string");
    }

    #[test]
    fn extract_api_error_reads_structured_json_and_fallback_text() {
        let structured = r#"{"error":{"message":"Invalid API key provided"}}"#;
        assert_eq!(
            extract_api_error("EXAONE", 401, structured),
            "EXAONE (HTTP 401): Invalid API key provided"
        );
        let detail_msg = r#"{"detail":"Rate limit exceeded"}"#;
        assert_eq!(
            extract_api_error("OpenAI", 429, detail_msg),
            "OpenAI (HTTP 429): Rate limit exceeded"
        );
        assert_eq!(
            extract_api_error("Anthropic", 503, "Service temporarily unavailable"),
            "Anthropic (HTTP 503): Service temporarily unavailable"
        );
        assert_eq!(extract_api_error("Gemini", 500, "   "), "Gemini: HTTP 500");
    }

    #[test]
    fn read_openai_sse_response_streams_text_assembles_tool_calls_and_falls_back_to_json() {
        let sse = concat!(
            ": keep-alive\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Kreate\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"add_\",\"arguments\":\"{\\\"r\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"cube\",\"arguments\":\"2}\"}}]}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":8}}\n\n",
            "data: [DONE]\n\n"
        );
        let stop = Stop::default();
        let streamed = std::sync::Mutex::new(Vec::<String>::new());
        let turn = read_openai_sse_response(
            "EXAONE",
            std::io::Cursor::new(sse.as_bytes()),
            &stop,
            &|ev| {
                if let Event::TextPart(t) = ev {
                    streamed.lock().unwrap().push(t);
                }
            },
        )
        .expect("sse turn");
        assert_eq!(*streamed.lock().unwrap(), vec!["Hello ", "Kreate"]);
        assert_eq!(turn.message["content"], "Hello Kreate");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0]["id"], "call_1");
        assert_eq!(turn.tool_calls[0]["function"]["name"], "add_cube");
        assert_eq!(turn.tool_calls[0]["function"]["arguments"], "{\"r\":2}");
        assert_eq!(turn.usage, Some((12, 8)));

        // Non-SSE JSON fallback (servers that ignore stream: true)
        let plain = r#"{"choices":[{"message":{"role":"assistant","content":"Done"}}],"usage":{"prompt_tokens":5,"completion_tokens":3}}"#;
        let streamed_plain = std::sync::Mutex::new(Vec::<String>::new());
        let fallback = read_openai_sse_response(
            "EXAONE",
            std::io::Cursor::new(plain.as_bytes()),
            &stop,
            &|ev| {
                if let Event::TextPart(t) = ev {
                    streamed_plain.lock().unwrap().push(t);
                }
            },
        )
        .expect("plain fallback");
        assert_eq!(*streamed_plain.lock().unwrap(), vec!["Done"]);
        assert_eq!(fallback.message["content"], "Done");
        assert_eq!(fallback.usage, Some((5, 3)));
    }
}
