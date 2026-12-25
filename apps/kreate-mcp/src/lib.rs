//! The Model Context Protocol, for Kreate: what Claude talks to.
//!
//! Claude Code and Claude Desktop start `kreate-mcp` and speak JSON-RPC 2.0 to
//! it on its standard input and output, one message per line. Each tool call
//! becomes a request to the Kreate that is running on this machine, through
//! the socket it opens at start-up (see `kreate::bridge` in the application),
//! and comes back as the tool's result.
//!
//! The protocol is written out here rather than taken from an SDK: what a
//! tools-only server needs is four methods, and the parts it can get wrong are
//! few enough to test one by one.
//!
//! What an assistant reads is written for it: the tools ([`tools`]), how each
//! kind of work is done ([`guide`]), and Kreate's answers without what goes
//! without saying (`answer`). It pays for every word, again at every step.

use serde_json::{json, Value};

mod answer;
mod call;
pub mod guide;
mod socket;
mod tools;

pub use socket::Socket;
pub use tools::tools;

/// The newest protocol revision this server speaks. A client asking for an
/// older one it also knows is answered in that one.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The other end: a running Kreate, or a stand-in in a test.
pub trait App {
    /// Sends one request and waits for its answer.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

/// Handles one JSON-RPC message; `None` when it wants no answer.
pub fn handle(message: &Value, app: &mut dyn App) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    // A notification has no id and gets no answer, whatever it says.
    // KAgent pushes cross-department digital-twin updates via
    // `notifications/twin_patch`: forward them into the running Kreate app so
    // the Object Inspector reflects CAE/ELEC/SIM states in real time.
    if id.is_none() {
        if method == "notifications/twin_patch" {
            let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
            let _ = app.call("twin_patch", params);
        }
        return None;
    }
    let id = id?;
    let said = |pointer: &str| message.pointer(pointer).and_then(Value::as_str);
    let result = match method {
        "initialize" => {
            let asked = said("/params/protocolVersion").unwrap_or(PROTOCOL_VERSION);
            let version = if KNOWN_VERSIONS.contains(&asked) {
                asked
            } else {
                PROTOCOL_VERSION
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": { "name": "kreate", "version": env!("CARGO_PKG_VERSION") },
                "instructions": guide::INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "prompts/list" => Ok(json!({
            "prompts": guide::PROMPTS
                .iter()
                .map(|(name, description, argument, _)| json!({
                    "name": name,
                    "description": description,
                    "arguments": [{ "name": argument, "required": true }],
                }))
                .collect::<Vec<_>>()
        })),
        "prompts/get" => {
            let name = said("/params/name").unwrap_or("");
            match guide::PROMPTS.iter().find(|p| p.0 == name) {
                None => Err((-32602, format!("no prompt called `{name}`"))),
                Some((_, description, argument, text)) => {
                    let given = said(&format!("/params/arguments/{argument}")).unwrap_or("");
                    Ok(json!({
                        "description": description,
                        "messages": [{
                            "role": "user",
                            "content": { "type": "text", "text": text.replace("{}", given) }
                        }]
                    }))
                }
            }
        }
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = said("/params/name").unwrap_or("");
            let args = message.pointer("/params/arguments");
            call::call_tool(name, args.unwrap_or(&json!({})), app)
        }
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

#[cfg(test)]
mod tests;
