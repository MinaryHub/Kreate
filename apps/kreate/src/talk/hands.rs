//! `kreate-mcp` from the other end: the tools a conversation of Kreate's own
//! uses, spoken to as every MCP client does, one JSON message a line.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use serde_json::{json, Value};

use super::Ear;

/// What runs the tools: the connector, or a stand-in in a test.
pub(super) trait Hands {
    /// Asks, and waits for the answer or for the person to stop it.
    fn ask(&mut self, method: &str, params: Value, ear: &Ear) -> Result<Value, String>;

    fn use_tool(&mut self, name: &str, input: &Value, ear: &Ear) -> Given {
        let params = json!({ "name": name, "arguments": input });
        match self.ask("tools/call", params, ear) {
            Ok(result) => Given::of(&result),
            Err(why) => Given::failed(&why),
        }
    }
}

/// What a tool gave: its words, and its pictures as base64.
#[derive(Debug, PartialEq)]
pub(super) struct Given {
    pub words: String,
    pub pictures: Vec<String>,
    pub failed: bool,
}

impl Given {
    pub fn failed(why: &str) -> Self {
        Self {
            words: why.to_string(),
            pictures: Vec::new(),
            failed: true,
        }
    }

    pub fn of(result: &Value) -> Self {
        let items = result.get("content").and_then(Value::as_array);
        let of = |kind: &str, key: &str| -> Vec<String> {
            let items = items.into_iter().flatten();
            items
                .filter(|item| item["type"] == kind)
                .filter_map(|item| item.get(key)?.as_str().map(str::to_string))
                .collect()
        };
        Self {
            words: of("text", "text").join("\n"),
            pictures: of("image", "data"),
            failed: result["isError"] == true,
        }
    }
}

/// A tool, as a service is told of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tool {
    pub name: String,
    pub about: String,
    /// The JSON Schema of its arguments.
    pub takes: Value,
}

/// Greets the connector: what it says of itself, and its tools.
///
/// Without those of another program's profile, `mhub.*`, which do what others
/// here do: the services take letters, digits, `_` and `-` in a name, and
/// refuse every message that comes with another.
pub(super) fn greet(hands: &mut dyn Hands, ear: &Ear) -> Result<(String, Vec<Tool>), String> {
    let hello = hands.ask(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "kreate-chat", "version": env!("CARGO_PKG_VERSION") }
        }),
        ear,
    )?;
    let listed = hands.ask("tools/list", json!({}), ear)?;
    let plain = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
    };
    let tools = listed.get("tools").and_then(Value::as_array);
    let tools = tools.into_iter().flatten().filter_map(|tool| {
        let text = |key: &str| tool.get(key).and_then(Value::as_str).unwrap_or("");
        let nothing = || json!({ "type": "object", "properties": {} });
        plain(text("name")).then(|| Tool {
            name: text("name").to_string(),
            about: text("description").to_string(),
            takes: tool.get("inputSchema").cloned().unwrap_or_else(nothing),
        })
    });
    let said = hello.get("instructions").and_then(Value::as_str);
    Ok((said.unwrap_or("").to_string(), tools.collect()))
}

/// `kreate-mcp`, running for one answer.
pub(super) struct Connector {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

impl Connector {
    pub fn start(path: &Path) -> Result<Self, String> {
        let mut child = crate::claude::quiet_command(path)
            .env("KREATE_BRIDGE_PID", std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start kreate-mcp: {e}"))?;
        let input = child.stdin.take().expect("piped");
        let output = BufReader::new(child.stdout.take().expect("piped"));
        // Read on a thread of its own, so that an answer can be stopped while
        // a tool is still at work.
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines() {
                let Ok(line) = line else { return };
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            child,
            input,
            lines,
            next: 1,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        writeln!(self.input, "{message}")
            .and_then(|_| self.input.flush())
            .map_err(|e| format!("kreate-mcp stopped listening: {e}"))
    }
}

impl Hands for Connector {
    fn ask(&mut self, method: &str, params: Value, ear: &Ear) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        let reply = loop {
            if ear.stopped() {
                return Err("stopped".into());
            }
            let line = match self.lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("kreate-mcp stopped".into()),
            };
            match serde_json::from_str::<Value>(&line) {
                Ok(reply) if reply["id"] == id => break reply,
                _ => continue,
            }
        };
        if method == "initialize" {
            self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        }
        if let Some(error) = reply.get("error") {
            let why = error.get("message").and_then(Value::as_str);
            return Err(why.unwrap_or("kreate-mcp refused").to_string());
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }
}

impl Drop for Connector {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
