//! Claude Code, kept running between messages.
//!
//! Started anew for each one it took some five seconds to get ready, its
//! settings, the session so far, the connector, before the model read a word
//! of it. Here it stays: a message is a line of JSON on its input, and what it
//! says comes back a line at a time ([`super::parse_message`]).
//!
//! # Saying more while it works
//!
//! What is said in the middle of an answer it takes up when the tool it waits
//! for is done, or, already at its last words, in another answer right after
//! them. Which of the two it was is told by the message itself: it says back
//! what it takes up, under the number it was given.
//!
//! # Its end
//!
//! Once its input is closed it goes by itself: when nobody has said anything
//! for a while ([`Patience::idle`]), when it is let go, and when Kreate itself
//! ends, however that came about. The next one carries the session on.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{
    claude_knows, claude_shows_thoughts, claude_tool_args, end, first_complaint, memory_rule,
    parse_message, quiet_command, Event, Wake, MEMORY_PROMPT, SYSTEM_PROMPT,
};
use crate::attach::Said;

/// What it is started with. When any of it changes another is started, which
/// carries the session on.
#[derive(Clone, PartialEq)]
pub(super) struct Settings {
    pub tool: PathBuf,
    pub connector: PathBuf,
    pub folder: Option<PathBuf>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The API key, by the variables it is read from.
    pub keys: Vec<(&'static str, String)>,
}

/// How long things are waited for.
#[derive(Clone, Copy)]
struct Patience {
    /// For somebody to say something, before it is let go: it holds a couple
    /// of hundred megabytes.
    idle: Duration,
    /// For the answer to what was said meanwhile, after the one before it.
    next: Duration,
    /// For it to stop when asked to, before it is made to.
    stop: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(600),
            next: Duration::from_secs(10),
            stop: Duration::from_secs(2),
        }
    }
}

/// How often the waits are looked at while it answers.
const TICK: Duration = Duration::from_millis(100);
/// How long it has to go by itself once its input is closed.
const LEAVE: Duration = Duration::from_secs(5);

/// The option with which its thoughts come in words. Its help does not name
/// it, so it is asked for apart.
const THOUGHTS: &str = "--thinking-display";
/// The option with which it says back what it takes up.
const ECHO: &str = "--replay-user-messages";

/// Claude Code, running or about to.
pub(super) struct Code {
    settings: Settings,
    state: Arc<Mutex<State>>,
    lines: Sender<String>,
    events: Receiver<Event>,
}

/// Something it was given and has not said that it took up.
struct Given {
    id: String,
    said: Said,
    /// It is the question of the answer under way, and not said in the middle
    /// of it.
    asks: bool,
}

#[derive(Default)]
struct State {
    child: Option<Child>,
    /// Somebody waits for an answer.
    answering: bool,
    given: Vec<Given>,
    /// It says back what it takes up.
    echoes: bool,
    /// Since when an answer has been over that another is to follow.
    goes_on: Option<Instant>,
    /// Since when it has been told to stop.
    stopped: Option<Instant>,
    /// The tokens of this answer so far, read and written.
    read: u64,
    written: u64,
    /// What it has cost since it was started, and had when this answer began.
    cost: f64,
    cost_before: f64,
    /// It has ended, or is about to, and is given nothing any more.
    over: bool,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where what happens is told. Told while the state is held, so that nothing
/// of an answer comes after its end.
#[derive(Clone)]
struct Tell {
    events: Sender<Event>,
    wake: Wake,
}

impl Tell {
    fn all(&self, events: Vec<Event>) {
        if events.is_empty() {
            return;
        }
        for event in events {
            let _ = self.events.send(event);
        }
        (self.wake)();
    }
}

impl State {
    /// Takes the next thing it says; what of it is to be told.
    fn heard(&mut self, message: &Value) -> Vec<Event> {
        let waited_for = self.answering;
        self.goes_on = None;
        if message["type"] == "user" && message["isReplay"] == true {
            self.given.retain(|given| message["uuid"] != *given.id);
            return Vec::new();
        }
        let mut out = Vec::new();
        for event in parse_message(message) {
            match event {
                Event::Usage {
                    input,
                    output,
                    cost,
                } => {
                    self.read += input;
                    self.written += output;
                    // Of all it has done, not of this alone.
                    self.cost = cost.unwrap_or(self.cost);
                }
                Event::Done(failed) => out.extend(self.answered(failed)),
                _ if self.stopped.is_some() => {}
                event => out.push(event),
            }
        }
        // It may well say something with nobody waiting for it.
        if !waited_for {
            out.clear();
        }
        out
    }

    /// It came to the end of an answer: of the last one, when it has taken up
    /// everything it was given.
    fn answered(&mut self, failed: Option<String>) -> Vec<Event> {
        let asked = self.given.iter().any(|given| given.asks);
        let more = !asked && !self.given.is_empty() && self.stopped.is_none();
        if !more {
            return self.finish(failed);
        }
        self.goes_on = Some(Instant::now());
        failed.map(Event::ToolError).into_iter().collect()
    }

    /// Nothing more is waited for.
    fn finish(&mut self, failed: Option<String>) -> Vec<Event> {
        if !std::mem::take(&mut self.answering) {
            return Vec::new();
        }
        self.goes_on = None;
        let failed = match self.stopped {
            Some(_) => Some("stopped".to_string()),
            None => {
                // One that failed is asked again by the person; kept, it went
                // along twice.
                self.given.retain(|given| !given.asks);
                failed
            }
        };
        let mut out = Vec::new();
        let cost = self.cost - self.cost_before;
        if self.read + self.written > 0 {
            out.push(Event::Usage {
                input: self.read,
                output: self.written,
                cost: Some(cost).filter(|cost| *cost > 0.0),
            });
        }
        out.push(Event::Done(failed));
        out
    }

    /// Something for it to take up; false when nobody is there to.
    fn give(&mut self, said: &Said, asks: bool, lines: &Sender<String>) -> bool {
        let id = new_id();
        let mut message = said.for_claude_code();
        message["uuid"] = json!(id);
        let gone = self.over || lines.send(message.to_string()).is_err();
        if !gone {
            let said = said.clone();
            self.given.push(Given { id, said, asks });
        }
        !gone
    }

    fn kill(&mut self, settings: &Settings) {
        if let Some(child) = &mut self.child {
            end(child, &settings.tool);
        }
    }
}

impl Code {
    /// Starts it, to go on with `session`.
    pub fn start(settings: Settings, session: Option<String>, wake: Wake) -> Self {
        Self::start_with(settings, session, wake, Patience::default())
    }

    fn start_with(
        settings: Settings,
        session: Option<String>,
        wake: Wake,
        patience: Patience,
    ) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let (lines, given) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let tell = Tell { events: tx, wake };
        let (own, shared) = (settings.clone(), Arc::clone(&state));
        std::thread::spawn(move || keep(&own, session, &shared, &given, &tell, patience));
        Self {
            settings,
            state,
            lines,
            events,
        }
    }

    /// Whether this is one started with `settings`, and still there.
    pub fn is(&self, settings: &Settings) -> bool {
        self.settings == *settings && !lock(&self.state).over
    }

    /// Asks it something; false when it has gone in the meantime.
    pub fn ask(&self, said: &Said) -> bool {
        let mut state = lock(&self.state);
        state.given.clear();
        if !state.give(said, true, &self.lines) {
            return false;
        }
        state.answering = true;
        (state.stopped, state.goes_on) = (None, None);
        (state.read, state.written) = (0, 0);
        state.cost_before = state.cost;
        true
    }

    /// Says something more in the middle of its answer; false when it would
    /// not be told whether that was heard.
    pub fn add(&self, said: &Said) -> bool {
        let mut state = lock(&self.state);
        let hears = state.answering && state.echoes && state.stopped.is_none();
        hears && state.give(said, false, &self.lines)
    }

    /// What it says to the question asked last.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// What it was given and never took up, now that its answer has ended.
    pub fn unheard(&self) -> Option<Said> {
        let given = std::mem::take(&mut lock(&self.state).given);
        given.into_iter().map(|given| given.said).reduce(Said::and)
    }

    /// Stops the answer. It stays, and the conversation with it.
    pub fn stop(&self) {
        let mut state = lock(&self.state);
        if !state.answering || state.stopped.is_some() {
            return;
        }
        state.stopped = Some(Instant::now());
        // What it has not taken up it would begin to answer right after.
        if !state.given.is_empty() {
            return state.kill(&self.settings);
        }
        let stop = json!({
            "type": "control_request",
            "request_id": new_id(),
            "request": { "subtype": "interrupt" },
        });
        let _ = self.lines.send(stop.to_string());
    }
}

impl Drop for Code {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        // At work it would go on till it is done; else the end of its input,
        // which goes with this, is enough.
        if state.answering {
            state.stopped.get_or_insert_with(Instant::now);
            state.kill(&self.settings);
        }
    }
}

/// Starts it and gives it what it is told, for as long as it is wanted.
fn keep(
    settings: &Settings,
    session: Option<String>,
    state: &Arc<Mutex<State>>,
    lines: &Receiver<String>,
    tell: &Tell,
    patience: Patience,
) {
    let mut input = match begin(settings, session, state, tell) {
        Ok(input) => input,
        Err(why) => {
            let mut state = lock(state);
            state.over = true;
            let why = format!("cannot start Claude Code: {why}");
            return tell.all(state.finish(Some(why)));
        }
    };
    loop {
        let answering = lock(state).answering;
        let wait = if answering { TICK } else { patience.idle };
        match lines.recv_timeout(wait) {
            Ok(line) => {
                let given = writeln!(input, "{line}").and_then(|()| input.flush());
                // It has gone. What it said to that is told where it is read.
                if given.is_err() {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                let mut state = lock(state);
                // Asked something this very moment, it finds it as the next
                // line.
                let wanted = answering || state.answering;
                if state.over || !wanted {
                    state.over = true;
                    break;
                }
                let past = |since: Option<Instant>, most: Duration| {
                    since.is_some_and(|since| since.elapsed() >= most)
                };
                if past(state.stopped, patience.stop) && state.answering {
                    state.kill(settings);
                    state.stopped = Some(Instant::now());
                }
                if past(state.goes_on, patience.next) {
                    let end = state.finish(None);
                    tell.all(end);
                }
            }
        }
    }
    lock(state).over = true;
    drop(input);
    let until = Instant::now() + LEAVE;
    loop {
        let mut state = lock(state);
        let Some(child) = &mut state.child else {
            return;
        };
        if !matches!(child.try_wait(), Ok(None)) {
            state.child = None;
            return;
        }
        if Instant::now() > until {
            state.kill(settings);
        }
        drop(state);
        std::thread::sleep(TICK);
    }
}

/// Starts the program, and a thread that hears what it says.
fn begin(
    settings: &Settings,
    session: Option<String>,
    state: &Arc<Mutex<State>>,
    tell: &Tell,
) -> Result<ChildStdin, String> {
    let tool = &settings.tool;
    // Two questions about what this version can do, a third of a second each.
    let thoughts = {
        let tool = tool.clone();
        std::thread::spawn(move || claude_shows_thoughts(&tool))
    };
    let memory = memory_rule(settings.folder.as_deref(), tool);
    let thoughts = thoughts.join().unwrap_or(false);
    let knows = |option: &str| match option {
        THOUGHTS => thoughts,
        option => claude_knows(tool, option),
    };
    let mut command = quiet_command(tool);
    command
        .args(arguments(settings, session.as_deref(), memory, &knows))
        .envs(settings.keys.iter().map(|(name, key)| (*name, key)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(folder) = &settings.folder {
        command.current_dir(folder);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let input = child.stdin.take().expect("piped");
    let output = child.stdout.take().expect("piped");
    let errors = child.stderr.take().expect("piped");
    {
        let mut state = lock(state);
        state.child = Some(child);
        state.echoes = knows(ECHO);
        // Stopped while it was being started.
        if state.stopped.is_some() {
            state.kill(settings);
        }
    }
    let (state, tell) = (Arc::clone(state), tell.clone());
    std::thread::spawn(move || listen(output, errors, &state, &tell));
    Ok(input)
}

/// What it is started with, as far as this version `knows` of it: an older one
/// stops at an option it does not know.
fn arguments(
    settings: &Settings,
    session: Option<&str>,
    memory: Option<String>,
    knows: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let kreate = json!({
        "command": settings.connector.to_string_lossy(),
        "args": [],
        "env": { super::BRIDGE_PID: std::process::id().to_string() },
        // All of its tools at hand from the start, and none to be looked up.
        "alwaysLoad": true,
    });
    let servers = json!({ "mcpServers": { "kreate": kreate } }).to_string();
    let mut out: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--strict-mcp-config",
        "--mcp-config",
        &servers,
    ]
    .map(str::to_string)
    .into();
    let mut option = |name: &str, value: Option<&str>| {
        if knows(name) {
            out.push(name.to_string());
            out.extend(value.map(str::to_string));
        }
    };
    option("--include-partial-messages", None);
    option(ECHO, None);
    option(THOUGHTS, Some("summarized"));
    // The person's own hooks are for their code, and took a second of every
    // message.
    option("--settings", Some(r#"{"disableAllHooks":true}"#));
    if let Some(effort) = &settings.effort {
        option("--effort", Some(effort));
    }
    let told = match memory {
        Some(_) => format!("{SYSTEM_PROMPT} {MEMORY_PROMPT}"),
        None => SYSTEM_PROMPT.to_string(),
    };
    // The document, and its own memory folder: no shell, no web, and no file
    // anywhere else. What is not allowed here is refused, there being nobody
    // to ask.
    out.extend(claude_tool_args(memory));
    out.extend(["--append-system-prompt".to_string(), told]);
    if let Some(model) = &settings.model {
        out.extend(["--model".to_string(), model.clone()]);
    }
    if let Some(session) = session {
        out.extend(["--resume".to_string(), session.to_string()]);
    }
    out
}

/// Hears what it says, to its end.
fn listen(output: ChildStdout, mut errors: ChildStderr, state: &Mutex<State>, tell: &Tell) {
    // Read as it comes, on a thread of its own: full, it held up the rest.
    let (tx, complaint) = mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = errors.by_ref().take(64 * 1024).read_to_end(&mut said);
        let _ = tx.send(String::from_utf8_lossy(&said).into_owned());
        let _ = std::io::copy(&mut errors, &mut std::io::sink());
    });
    let mut output = BufReader::new(output);
    let (mut line, mut plain) = (Vec::new(), String::new());
    while output.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let said = String::from_utf8_lossy(&line);
        match serde_json::from_str::<Value>(&said) {
            Ok(message) => {
                let mut state = lock(state);
                let events = state.heard(&message);
                tell.all(events);
            }
            Err(_) if plain.len() < 64 * 1024 => plain.push_str(&said),
            Err(_) => {}
        }
        line.clear();
    }
    // It has gone: that is the end of an answer under way too.
    let complaint = complaint.recv_timeout(Duration::from_secs(1));
    let why = [complaint.unwrap_or_default(), plain];
    let why = why.iter().map(|said| first_complaint(said));
    let why = why.into_iter().find(|why| !why.is_empty());
    let why = why.unwrap_or_else(|| "Claude Code ended without an answer".into());
    let mut state = lock(state);
    state.over = true;
    let end = state.finish(Some(why));
    tell.all(end);
}

/// A number no other message has: one that the session has seen before is
/// never answered.
fn new_id() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        b = now.unwrap_or_default().as_nanos().to_le_bytes();
    }
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    let part = |from: usize, to: usize| &hex[from..to];
    [
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32),
    ]
    .join("-")
}

#[cfg(test)]
mod tests;
