//! The chat panel's other end: an assistant's own command-line tool, run
//! headless for each message — Claude Code, the Gemini CLI, or OpenAI's Codex
//! CLI for ChatGPT.
//!
//! Each thing the user says starts the tool with Kreate's own connector as its
//! MCP server, and the turns after the first resume the same session, so the
//! conversation carries on. The assistant reaches the document the way any
//! connector client does — `kreate-mcp`, then the bridge, then the main thread
//! — so everything it does is an operator and an undo step.
//!
//! Using the user's own tools means whatever account each tool is signed in
//! to is the one that answers — unless an API key is kept in the panel's key
//! settings (`crate::ai_keys`), which the tool is then started with instead.
//!
//! # Keeping them to the document
//!
//! Each tool comes with tools of its own — a shell, file edits, the web — and
//! none of them is wanted here. Claude Code is given no built-in tools at all.
//! Gemini runs with its built-in tools excluded and only the connector
//! trusted, so anything else would need an approval nobody is there to give.
//! Codex runs in its read-only sandbox, in an empty folder. Each runs in a
//! folder of Kreate's own (`agents/<tool>` in the settings folder), where its
//! instructions are written for it to read: `GEMINI.md`, `AGENTS.md`.
//!
//! # The account
//!
//! Which account that is comes from `claude auth status`, asked when the
//! panel starts and again after a sign-in. Signing in is `claude auth login`:
//! it opens the browser, prints the page's address for when it could not, and
//! reads a code from its input if the page hands one out — so the panel shows
//! the address and a box for the code.
//!
//! # Threads
//!
//! The child's output is read on a thread of its own, turned into [`Event`]s
//! and sent across a channel; the thread wakes the event loop for each one, and
//! the main thread drains them with [`Chat::poll`].

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use serde_json::Value;

use crate::attach::{claude_user_message, prompt_with_text, Attachment, Kind as AttachKind};

/// What the assistant is told about where it is, on top of the connector's
/// own instructions.
const SYSTEM_PROMPT: &str = "You are talking with the user in the chat panel inside Kreate, \
a 3D modelling application, while they look at the same document. The kreate tools act on \
that document; use them to look at and change it. Your file tools reach only your own memory \
folder: keep there what is worth remembering about this user and their work. Answer in the language \
the user writes in. The tools take and give lengths in metres and angles in radians; tell the \
user lengths in the unit get_scene calls display_length (millimetres, as a rule). A body with \
features is a parametric design: change it through its features (feature.set) and the design's \
parameters, as get_scene lists them, rather than making its shape again. run_script answers with \
what changed; use dry_run to try something and atomic for a batch that must not half-happen. \
Each message ends with a [Kreate now: …] line saying the mode, the active and selected objects and \
the file. An answer with user_changes_since_your_last_call says what the user did themselves: build \
on it. An answer with pending_approval means the user approves each change: say what you proposed \
and wait. Keep replies short: the panel is narrow. Say what you changed in a sentence \
or two rather than repeating the script.";

/// Which assistant the panel talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Provider {
    #[default]
    Claude,
    Gemini,
    /// ChatGPT, through OpenAI's Codex CLI.
    ChatGpt,
    /// LG AI Research's EXAONE (K-EXAONE 2.5), directly over its HTTPS API.
    Exaone,
    /// A model on this computer, through Ollama: no account, nothing sent
    /// away. Kreate runs the conversation itself; see [`crate::ollama`].
    Ollama,
}

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::Claude,
        Provider::Gemini,
        Provider::ChatGpt,
        Provider::Exaone,
        Provider::Ollama,
    ];

    /// The name a person knows it by.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Gemini => "Gemini",
            Provider::ChatGpt => "ChatGPT",
            Provider::Exaone => "EXAONE",
            Provider::Ollama => "Ollama",
        }
    }

    /// The API key the assistant takes, kept in the panel's key settings;
    /// none for Ollama, which runs here.
    pub fn service(self) -> Option<crate::ai_keys::Service> {
        match self {
            Provider::Claude => Some(crate::ai_keys::Service::Anthropic),
            Provider::Gemini => Some(crate::ai_keys::Service::Google),
            Provider::ChatGpt => Some(crate::ai_keys::Service::OpenAi),
            Provider::Exaone => Some(crate::ai_keys::Service::Exaone),
            Provider::Ollama => None,
        }
    }

    /// The tool's command, and the variable that can point at it.
    fn command(self) -> (&'static str, &'static str) {
        match self {
            Provider::Claude => ("claude", "KREATE_CLAUDE"),
            Provider::Gemini => ("gemini", "KREATE_GEMINI"),
            Provider::ChatGpt => ("codex", "KREATE_CODEX"),
            Provider::Exaone => ("exaone", "KREATE_EXAONE"),
            Provider::Ollama => ("ollama", "KREATE_OLLAMA"),
        }
    }

    /// What to say when the tool is not installed.
    fn not_installed(self) -> String {
        if self == Provider::Exaone {
            return "EXAONE uses an API key directly — get one at https://docs.exaone.ai and save it under API keys, or set EXAONE_API_KEY."
                .into();
        }
        let (name, var) = self.command();
        let how = match self {
            Provider::Claude => "install Claude Code from https://claude.com/claude-code",
            Provider::Gemini => {
                "install the Antigravity CLI — in PowerShell: irm https://antigravity.google/cli/install.ps1 | iex — then run `agy` once to sign in with Google"
            }
            Provider::ChatGpt => "install the Codex CLI: npm install -g @openai/codex",
            Provider::Exaone => unreachable!(),
            Provider::Ollama => "install Ollama from https://ollama.com",
        };
        format!(
            "`{name}` was not found. To use {}, {how}, or set {var} to its path.",
            self.name()
        )
    }

    /// Models to offer for a tool that takes `--model`: names its own CLI
    /// knows. The tool's default comes first in the panel and any other name
    /// can be typed; Ollama's are asked of Ollama instead.
    pub fn suggested_models(self) -> &'static [&'static str] {
        match self {
            // Claude Code's aliases, which follow the newest of each.
            Provider::Claude => &["fable", "opus", "sonnet", "haiku"],
            // Antigravity's names are `agy models`'s, and change: its own
            // default, or one typed.
            Provider::Gemini => &[],
            Provider::ChatGpt => &["gpt-5", "gpt-5-codex"],
            Provider::Exaone => &["k-exaone_v2.5"],
            Provider::Ollama => &[],
        }
    }

    /// The key its model is remembered under.
    fn key(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Gemini => "gemini",
            Provider::ChatGpt => "codex",
            Provider::Exaone => "exaone",
            Provider::Ollama => "ollama",
        }
    }

    /// The model picked for it last time; `None` is the tool's own default.
    pub fn saved_model(self) -> Option<String> {
        let text = std::fs::read_to_string(chat_models_path()?).ok()?;
        saved_model_in(&text, self.key())
    }

    /// Remembers the model picked for it; `None` goes back to the tool's
    /// default.
    pub fn save_model(self, model: Option<&str>) {
        let Some(path) = chat_models_path() else {
            return;
        };
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, with_saved_model(&text, self.key(), model));
    }

    /// How hard the assistant can be told to think before it answers, least
    /// first, in the words its program takes; none where the program gives
    /// no say in it. More is slower and costs more, and does better on a
    /// part that takes working out.
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            // `claude --effort`.
            Provider::Claude => &["low", "medium", "high", "xhigh", "max"],
            // Codex's `model_reasoning_effort`.
            Provider::ChatGpt => &["low", "medium", "high"],
            // `agy --effort`; the Gemini CLI, kept for an API key, takes
            // none and is not given it.
            Provider::Gemini => &["low", "medium", "high", "xhigh", "max"],
            // K-EXAONE 2.5 `reasoning_effort` levels.
            Provider::Exaone => &["low", "high", "max"],
            // A model that thinks is let think, or told not to.
            Provider::Ollama => &["low", "high"],
        }
    }

    /// The effort picked for it last time; `None` is the tool's own.
    pub fn saved_effort(self) -> Option<String> {
        let text = std::fs::read_to_string(chat_models_path()?).ok()?;
        saved_model_in(&text, &format!("{}.effort", self.key()))
            .filter(|e| self.efforts().contains(&e.as_str()))
    }

    /// Remembers the effort picked for it; `None` goes back to its own.
    pub fn save_effort(self, effort: Option<&str>) {
        let Some(path) = chat_models_path() else {
            return;
        };
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let key = format!("{}.effort", self.key());
        let _ = std::fs::write(path, with_saved_model(&text, &key, effort));
    }

    /// The assistant the panel talked to last time, to start with it again.
    pub fn saved() -> Provider {
        chat_models_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| saved_model_in(&text, "assistant"))
            .and_then(|key| Provider::ALL.into_iter().find(|p| p.key() == key))
            .unwrap_or_default()
    }

    /// Remembers this as the assistant talked to.
    pub fn save(self) {
        let Some(path) = chat_models_path() else {
            return;
        };
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, with_saved_model(&text, "assistant", Some(self.key())));
    }

    /// A folder of Kreate's own for the tool to run in.
    fn folder(self) -> Option<PathBuf> {
        let id = match self {
            // A folder of its own and nothing in it: Claude Code reads what is
            // in its working folder without asking, and the settings folder
            // holds the bridge's token.
            Provider::Claude => "claude",
            Provider::Gemini => "gemini",
            Provider::ChatGpt => "codex",
            Provider::Exaone | Provider::Ollama => return None,
        };
        let dir = crate::prefs::config_dir()?.join("agents").join(id);
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    }
}

fn chat_models_path() -> Option<PathBuf> {
    Some(crate::prefs::config_dir()?.join("chat-models.txt"))
}

/// The model `key = model` names in `text`, the remembered choices.
fn saved_model_in(text: &str, key: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// `text` with `key`'s line set to `model`, or dropped for the default.
fn with_saved_model(text: &str, key: &str, model: Option<&str>) -> String {
    let mut out: String = text
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key))
        .map(|l| format!("{l}\n"))
        .collect();
    if let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) {
        out.push_str(&format!("{key} = {model}\n"));
    }
    out
}

/// Claude Code's name for a project folder: the path with everything but
/// letters and digits made `-`, as it names the folder of that project's
/// sessions and memory under `~/.claude/projects`.
pub fn project_key(folder: &Path) -> String {
    folder
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The permission path of Claude's memory folder for a session run in
/// `folder` — `~/.claude/projects/<key>/memory/**` — when this Claude Code
/// can be held to it: one that knows `--permission-prompts`, with its
/// settings in the usual place. `None` otherwise, and it runs without files.
fn memory_rule(folder: Option<&Path>, tool: &Path) -> Option<String> {
    let folder = folder?;
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() || !claude_knows_prompts(tool) {
        return None;
    }
    migrate_memory(folder);
    Some(format!(
        "~/.claude/projects/{}/memory/**",
        project_key(folder)
    ))
}

/// The tools and permissions a Claude turn runs with: the connector always;
/// with a memory rule, the file tools too, allowed only there.
pub fn claude_tool_args(memory: Option<String>) -> Vec<String> {
    match memory {
        None => vec![
            "--tools".into(),
            String::new(),
            "--allowedTools".into(),
            "mcp__kreate".into(),
        ],
        Some(rule) => vec![
            "--tools".into(),
            "Read,Write,Edit".into(),
            "--allowedTools".into(),
            "mcp__kreate".into(),
            // Edit rules cover every file-writing tool.
            format!("Read({rule})"),
            format!("Edit({rule})"),
            "--permission-prompts".into(),
            "none".into(),
        ],
    }
}

/// Whether this Claude Code can refuse what would need asking.
fn claude_knows_prompts(tool: &Path) -> bool {
    claude_knows(tool, "--permission-prompts")
}

/// Whether this Claude Code's help names `flag`: asked of it once, and
/// kept — an older one stops at a flag it does not know.
fn claude_knows(tool: &Path, flag: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static HELP: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    let known = HELP.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(answer) = known
        .lock()
        .ok()
        .and_then(|k| k.get(tool).map(|help| help.contains(flag)))
    {
        return answer;
    }
    let help = quiet_command(tool)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    let answer = help.contains(flag);
    if let Ok(mut k) = known.lock() {
        k.insert(tool.to_path_buf(), help);
    }
    answer
}

/// The memory kept when Claude ran in the settings folder itself, moved
/// once to where it runs now, so what it knew it still knows.
fn migrate_memory(folder: &Path) {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return;
    };
    let projects = Path::new(&home).join(".claude").join("projects");
    let new = projects.join(project_key(folder)).join("memory");
    let Some(old_folder) = crate::prefs::config_dir() else {
        return;
    };
    let old = projects.join(project_key(&old_folder)).join("memory");
    if new.exists() || !old.is_dir() {
        return;
    }
    if std::fs::create_dir_all(&new).is_err() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(&old) {
        for e in entries.flatten() {
            if e.path().is_file() {
                let _ = std::fs::copy(e.path(), new.join(e.file_name()));
            }
        }
    }
}

/// Whether Claude Code still has `session`, run in Kreate's folder for it —
/// a conversation from before it ran there does not carry on.
pub fn claude_has_session(session: &str) -> bool {
    let Some(folder) = Provider::Claude.folder() else {
        return false;
    };
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return false;
    };
    Path::new(&home)
        .join(".claude")
        .join("projects")
        .join(project_key(&folder))
        .join(format!("{session}.jsonl"))
        .is_file()
}

/// The prefixes the tools put on the connector's tool names.
const TOOL_PREFIXES: [&str; 4] = ["mcp__kreate__", "mcp_kreate_", "kreate__", "kreate."];

fn short_tool_name(name: &str) -> String {
    TOOL_PREFIXES
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .unwrap_or(name)
        .to_string()
}

/// Something that came out of a turn.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The session to resume for the next turn.
    Session(String),
    /// Something the assistant said.
    Text(String),
    /// More of what the assistant is saying, as it streams.
    TextPart(String),
    /// A tool Claude called: its short name, and a line about its input.
    Tool { name: String, detail: String },
    /// A tool that failed, and why.
    ToolError(String),
    /// The turn is over; `Some` if it ended in an error.
    Done(Option<String>),
    /// What `claude auth status` said.
    Account(Account),
    /// The sign-in page's address, from `claude auth login`.
    SignInUrl(String),
    /// Sign-in finished; `Some` if it failed. The account is asked again.
    SignedIn(Option<String>),
    /// The models Ollama has; [`Chat::model`] is the one picked.
    Models(Vec<crate::ollama::Model>),
    /// What the answer took, where the tool says: the tokens read and
    /// written, and what they cost in dollars.
    Usage {
        input: u64,
        output: u64,
        cost: Option<f64>,
    },
}

/// Who an assistant's tool is signed in as.
#[derive(Clone, Debug, PartialEq)]
pub enum Account {
    /// Not asked yet, or being asked.
    Checking,
    SignedIn {
        email: String,
        /// The organisation, when the account belongs to one.
        organisation: Option<String>,
        /// `pro`, `max`, `team`, … or the way it signs in when there is no
        /// subscription (an API key).
        plan: Option<String>,
    },
    SignedOut,
    /// The tool is not installed, or could not be asked.
    Unavailable(String),
}

/// The conversation: the session to carry on, and the turn in progress.
pub struct Chat {
    provider: Provider,
    session: Option<String>,
    turn: Option<Turn>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Account questions and sign-ins, which outlive any one turn.
    side: (Sender<Event>, Receiver<Event>),
    sign_in: Option<SignIn>,
    /// Ollama's models, the one talked to, and the conversation, which here
    /// is Kreate's to keep.
    models: Vec<crate::ollama::Model>,
    model: Option<usize>,
    /// The model a CLI tool is asked for, `None` its own default.
    cli_model: Option<String>,
    /// How hard the assistant is told to think, one of
    /// [`Provider::efforts`]; `None` its own default.
    effort: Option<String>,
    local: Arc<std::sync::Mutex<Vec<Value>>>,
    /// A message waiting on its YouTube links being read.
    preparing: Option<Preparing>,
}

/// A message held while Kreate reads the videos it links to; sent with what
/// was found when that arrives.
struct Preparing {
    words: Receiver<String>,
    attachments: Vec<Attachment>,
}

/// A `claude auth login` in progress.
struct SignIn {
    /// The tool signing in, when Kreate runs it; none when it runs in a
    /// terminal of its own (Gemini's), watched for its credentials instead.
    child: Option<Child>,
    input: Option<ChildStdin>,
    /// Tells the watcher of a terminal's sign-in to give up.
    stop: Arc<std::sync::atomic::AtomicBool>,
}

struct Turn {
    /// The assistant's program, or for Ollama the way to stop Kreate's own
    /// loop.
    child: Option<Child>,
    stop: Option<Arc<crate::ollama::Stop>>,
    events: Receiver<Event>,
}

impl Chat {
    /// `wake` is called from the reading thread whenever an event is waiting.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            provider: Provider::default(),
            session: None,
            turn: None,
            wake: Arc::new(wake),
            side: mpsc::channel(),
            sign_in: None,
            models: Vec::new(),
            model: None,
            cli_model: Provider::default().saved_model(),
            effort: Provider::default().saved_effort(),
            local: Arc::default(),
            preparing: None,
        }
    }

    /// Ollama's models, as last asked.
    pub fn models(&self) -> &[crate::ollama::Model] {
        &self.models
    }

    /// Which of [`Chat::models`] Ollama answers with.
    pub fn model(&self) -> Option<usize> {
        self.model
    }

    /// The models the panel offers. For a CLI tool the first is its own
    /// default, as an empty name, then the suggestions, then a name typed
    /// before that is none of them; for Ollama, what Ollama has.
    pub fn model_names(&self) -> Vec<String> {
        if self.provider == Provider::Ollama {
            return self.models.iter().map(|m| m.name.clone()).collect();
        }
        let mut names = vec![String::new()];
        names.extend(
            self.provider
                .suggested_models()
                .iter()
                .map(|s| s.to_string()),
        );
        if let Some(m) = &self.cli_model {
            if !names.contains(m) {
                names.push(m.clone());
            }
        }
        names
    }

    /// Which of [`Chat::model_names`] answers.
    pub fn model_index(&self) -> usize {
        if self.provider == Provider::Ollama {
            return self.model.unwrap_or(0);
        }
        self.cli_model
            .as_ref()
            .and_then(|m| self.model_names().iter().position(|n| n == m))
            .unwrap_or(0)
    }

    /// The model a CLI tool is asked for; `None` is its own default.
    pub fn cli_model(&self) -> Option<&str> {
        self.cli_model.as_deref()
    }

    /// Answers with another of [`Chat::model_names`] from the next message
    /// on, remembered for next time. The conversation carries over.
    pub fn set_model(&mut self, index: usize) {
        if self.provider == Provider::Ollama {
            if let Some(m) = self.models.get(index) {
                crate::ollama::save_model(&m.name);
                self.model = Some(index);
            }
            return;
        }
        if let Some(name) = self.model_names().get(index).cloned() {
            self.set_model_name(&name);
        }
    }

    /// Answers with the model named, for a CLI tool: one the panel does not
    /// list, typed. Empty goes back to the tool's default.
    pub fn set_model_name(&mut self, name: &str) {
        if self.provider == Provider::Ollama {
            if let Some(index) = self.models.iter().position(|m| m.name == name.trim()) {
                self.set_model(index);
            }
            return;
        }
        let name = name.trim();
        self.cli_model = (!name.is_empty()).then(|| name.to_string());
        self.provider.save_model(self.cli_model.as_deref());
    }

    /// The efforts the panel offers: the assistant's own default first, as
    /// an empty name, then [`Provider::efforts`]; empty when the assistant's
    /// program gives no say in it.
    pub fn effort_names(&self) -> Vec<String> {
        let efforts = self.provider.efforts();
        if efforts.is_empty() {
            return Vec::new();
        }
        std::iter::once(String::new())
            .chain(efforts.iter().map(|e| e.to_string()))
            .collect()
    }

    /// Which of [`Chat::effort_names`] the next message is answered with.
    pub fn effort_index(&self) -> usize {
        self.effort
            .as_ref()
            .and_then(|e| self.effort_names().iter().position(|n| n == e))
            .unwrap_or(0)
    }

    /// The effort the next message is answered with; `None` the tool's own.
    pub fn effort(&self) -> Option<&str> {
        self.effort.as_deref()
    }

    /// Answers with another of [`Chat::effort_names`] from the next message
    /// on, remembered for next time. The conversation carries over.
    pub fn set_effort(&mut self, index: usize) {
        let Some(name) = self.effort_names().get(index).cloned() else {
            return;
        };
        self.effort = (!name.is_empty()).then_some(name);
        self.provider.save_effort(self.effort.as_deref());
    }

    /// The assistant's session, which the next message carries on.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// Carries on `session` — a conversation kept from before a restart —
    /// with the next message.
    pub fn resume(&mut self, session: String) {
        self.session = Some(session);
    }

    /// Which assistant this is talking to.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Talks to another assistant from now on: the conversation so far is
    /// the old one's and is not carried over.
    pub fn set_provider(&mut self, provider: Provider) {
        if provider == self.provider {
            return;
        }
        self.reset();
        self.cancel_sign_in();
        self.provider = provider;
        self.cli_model = provider.saved_model();
        self.effort = provider.saved_effort();
        self.check_account();
    }

    /// Asks the tool who it is signed in as; the answer arrives as
    /// [`Event::Account`].
    pub fn check_account(&self) {
        let (tx, wake, provider) = (self.side.0.clone(), Arc::clone(&self.wake), self.provider);
        if provider == Provider::Ollama {
            // No account: whether Ollama answers, and what it has.
            std::thread::spawn(move || {
                let account = match crate::ollama::models() {
                    Ok(models) if models.is_empty() => Account::Unavailable(
                        "Ollama has no models yet. Fetch one that can use tools: `ollama pull qwen3`."
                            .into(),
                    ),
                    Ok(models) => {
                        let host = crate::ollama::host();
                        let _ = tx.send(Event::Models(models));
                        Account::SignedIn {
                            email: host,
                            organisation: None,
                            plan: Some("local".into()),
                        }
                    }
                    Err(why) => Account::Unavailable(why),
                };
                let _ = tx.send(Event::Account(account));
                wake();
            });
            return;
        }
        std::thread::spawn(move || {
            let _ = tx.send(Event::Account(ask_account(provider)));
            wake();
        });
    }

    /// Whether a sign-in is waiting on the browser.
    pub fn signing_in(&self) -> bool {
        self.sign_in.is_some()
    }

    /// Starts the tool's sign-in, which opens the browser: `claude auth
    /// login`, `codex login`, or for Gemini a first message that has it sign
    /// in with Google. The page's address arrives as [`Event::SignInUrl`] if
    /// the tool prints one, and the end as [`Event::SignedIn`].
    pub fn sign_in(&mut self) -> Result<(), String> {
        if self.sign_in.is_some() {
            return Ok(());
        }
        let provider = self.provider;
        if provider == Provider::Ollama {
            return Err("Ollama runs on this computer and needs no sign-in.".into());
        }
        if provider == Provider::Exaone {
            return Err(provider.not_installed());
        }
        let tool = find_cli(provider).ok_or_else(|| provider.not_installed())?;
        // The Gemini CLI signs in only where it can ask: in a terminal.
        if provider == Provider::Gemini {
            return self.sign_in_gemini(&tool);
        }
        let mut command = quiet_command(tool);
        match provider {
            // Turned away above: nothing to sign in to, or signed in apart.
            Provider::Ollama | Provider::Gemini | Provider::Exaone => {}
            Provider::Claude => {
                command.args(["auth", "login"]);
            }
            Provider::ChatGpt => {
                command.arg("login");
            }
        }
        if let Some(dir) = provider.folder() {
            command.current_dir(dir);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", provider.name()))?;
        let input = child.stdin.take();
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (tx, wake) = (self.side.0.clone(), Arc::clone(&self.wake));
        std::thread::spawn(move || {
            // Both streams: where the address is printed is the CLI's business.
            let (tx2, wake2) = (tx.clone(), Arc::clone(&wake));
            let errors = std::thread::spawn(move || scan_sign_in(stderr, &tx2, &*wake2));
            let mut said = scan_sign_in(stdout, &tx, &*wake);
            said.push_str(&errors.join().unwrap_or_default());
            let _ = tx.send(Event::SignedIn(Some(said)));
            wake();
        });
        self.sign_in = Some(SignIn {
            child: Some(child),
            input,
            stop: Arc::default(),
        });
        Ok(())
    }

    /// Gemini's sign-in. The CLI will not sign in with Google when it is run
    /// for one message — "manual authorization is required but the current
    /// session is non-interactive" — so on a Mac it is opened in Terminal,
    /// to choose Login with Google there, and Kreate watches for the
    /// credentials it then saves. Elsewhere, what to do is said.
    fn sign_in_gemini(&mut self, tool: &Path) -> Result<(), String> {
        if is_agy(tool) {
            return self.sign_in_agy(tool);
        }
        let advice = "Gemini signs in only in a terminal: run `gemini` and choose Login \
                      with Google — or save a Gemini API key under API keys.";
        if !cfg!(target_os = "macos") {
            return Err(advice.into());
        }
        let dir = Provider::Gemini
            .folder()
            .ok_or("no settings folder to run Gemini in")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = tool_path(tool).unwrap_or_default();
        let script = gemini_sign_in_script(&path, &dir, tool);
        let file = dir.join("sign-in.command");
        std::fs::write(&file, script).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        Command::new("open")
            .arg(&file)
            .status()
            .map_err(|e| format!("cannot open Terminal: {e}"))?;
        let creds = gemini_home()
            .map(|h| h.join("oauth_creds.json"))
            .ok_or(advice)?;
        let stop: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let (tx, wake, halt) = (
            self.side.0.clone(),
            Arc::clone(&self.wake),
            Arc::clone(&stop),
        );
        std::thread::spawn(move || {
            // Fifteen minutes to sign in, looked at once a second.
            let said = (0..900)
                .find_map(|_| {
                    if halt.load(std::sync::atomic::Ordering::Relaxed) {
                        return Some(Some("cancelled".to_string()));
                    }
                    // Signed in with Google, or given a key at its /auth.
                    if creds.is_file() || gemini_auth_type().is_some_and(|k| k != "oauth-personal")
                    {
                        return Some(None);
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    None
                })
                .unwrap_or_else(|| Some("no sign-in came back from Terminal".into()));
            let _ = tx.send(Event::SignedIn(said));
            wake();
        });
        self.sign_in = Some(SignIn {
            child: None,
            input: None,
            stop,
        });
        Ok(())
    }

    /// Antigravity's sign-in: `agy` opened in a window of its own, which
    /// signs in with Google in the browser on its first start. Closing the
    /// window ends it; the account is asked again then.
    fn sign_in_agy(&mut self, tool: &Path) -> Result<(), String> {
        let dir = Provider::Gemini
            .folder()
            .ok_or("no settings folder to run Antigravity in")?;
        let mut command = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.arg("/C")
                .arg("start")
                .arg("Antigravity sign-in")
                .arg("/WAIT")
                .arg(tool);
            c
        } else if cfg!(target_os = "macos") {
            let file = dir.join("sign-in.command");
            let path = tool_path(tool).unwrap_or_default();
            let quote =
                |p: &std::ffi::OsStr| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
            std::fs::write(
                &file,
                format!(
                    "#!/bin/sh\nexport PATH={}\ncd {}\necho 'Kreate: sign in with Google in the browser, then type /quit.'\n{}\n",
                    quote(&path),
                    quote(dir.as_os_str()),
                    quote(tool.as_os_str())
                ),
            )
            .map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700));
            }
            let mut c = Command::new("open");
            c.arg("-W").arg(&file);
            c
        } else {
            return Err(
                "Run `agy` in a terminal once to sign in with Google, then come back.".into(),
            );
        };
        command.current_dir(&dir);
        let mut child = command
            .spawn()
            .map_err(|e| format!("cannot open a window for Antigravity: {e}"))?;
        let stop: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let (tx, wake, halt) = (
            self.side.0.clone(),
            Arc::clone(&self.wake),
            Arc::clone(&stop),
        );
        std::thread::spawn(move || {
            let _ = child.wait();
            let said = halt
                .load(std::sync::atomic::Ordering::Relaxed)
                .then(|| "cancelled".to_string());
            let _ = tx.send(Event::SignedIn(said));
            wake();
        });
        self.sign_in = Some(SignIn {
            child: None,
            input: None,
            stop,
        });
        Ok(())
    }

    /// Hands the sign-in the code the browser showed.
    pub fn sign_in_code(&mut self, code: &str) {
        if let Some(input) = self.sign_in.as_mut().and_then(|s| s.input.as_mut()) {
            let _ = writeln!(input, "{}", code.trim());
            let _ = input.flush();
        }
    }

    /// Gives up on a sign-in.
    pub fn cancel_sign_in(&mut self) {
        if let Some(sign_in) = &mut self.sign_in {
            if let Some(child) = sign_in.child.as_mut() {
                let _ = child.kill();
            }
            sign_in
                .stop
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Whether the assistant is answering.
    pub fn busy(&self) -> bool {
        self.turn.is_some() || self.preparing.is_some()
    }

    /// Signs the tool out of its account: `claude auth logout`, `codex
    /// logout`, or for Gemini its saved Google sign-in removed. The account is
    /// asked again after, and the conversation starts over — it was the old
    /// account's.
    pub fn sign_out(&mut self) -> Result<(), String> {
        let provider = self.provider;
        if provider == Provider::Ollama {
            return Err("Ollama runs on this computer and has no account to sign out of.".into());
        }
        if provider == Provider::Exaone {
            return Err("EXAONE uses an API key — forget it under API keys to disconnect.".into());
        }
        self.reset();
        self.cancel_sign_in();
        let (tx, wake) = (self.side.0.clone(), Arc::clone(&self.wake));
        let tool = find_cli(provider);
        if provider == Provider::Gemini && tool.as_deref().is_some_and(is_agy) {
            return Err(
                "Antigravity signs out in its own window: run `agy` and type /logout.".into(),
            );
        }
        std::thread::spawn(move || {
            let failed = match provider {
                Provider::Gemini => gemini_home()
                    .map(|home| home.join("oauth_creds.json"))
                    .filter(|f| f.is_file())
                    .and_then(|f| std::fs::remove_file(f).err())
                    .map(|e| format!("cannot sign Gemini out: {e}")),
                _ => match tool {
                    None => Some(provider.not_installed()),
                    Some(tool) => {
                        let mut command = quiet_command(tool);
                        if provider == Provider::Claude {
                            command.args(["auth", "logout"]);
                        } else {
                            command.arg("logout");
                        }
                        match command.output() {
                            Ok(out) if out.status.success() => None,
                            Ok(out) => Some(first_complaint(&String::from_utf8_lossy(&out.stderr))),
                            Err(e) => Some(format!("cannot start {}: {e}", provider.name())),
                        }
                    }
                },
            };
            if let Some(why) = failed {
                let _ = tx.send(Event::Done(Some(why)));
            }
            let _ = tx.send(Event::Account(ask_account(provider)));
            wake();
        });
        Ok(())
    }

    /// Says `text` to the assistant, with `attachments`. An error if its
    /// tool cannot be started, or cannot take what is attached.
    ///
    /// How each tool takes them: Claude Code reads the whole turn as JSON on
    /// its input, pictures and PDFs as content blocks; Codex is handed the
    /// pictures as files (`--image`) and cannot take a PDF; Gemini here takes
    /// neither, its file reading being among the tools it runs without. Text
    /// files are read into the words for every one of them.
    pub fn send(&mut self, text: &str, attachments: &[Attachment]) -> Result<(), String> {
        if self.busy() {
            return Err(format!("{} is still answering", self.provider.name()));
        }
        // YouTube links: read first, on a thread, and the message sent with
        // what they lead to when that is done.
        if !crate::youtube::video_ids(text).is_empty() {
            let (tx, rx) = mpsc::channel();
            let (side, wake) = (self.side.0.clone(), Arc::clone(&self.wake));
            let text = text.to_string();
            // Captions in the language the message is written in, first.
            let korean = text.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
            let languages: &[&str] = if korean { &["ko", "en"] } else { &["en", "ko"] };
            let _ = side.send(Event::Tool {
                name: "YouTube".into(),
                detail: String::new(),
            });
            std::thread::spawn(move || {
                let (words, notes) = crate::youtube::enrich(&text, languages);
                for note in notes {
                    let _ = side.send(Event::Tool {
                        name: "YouTube".into(),
                        detail: note,
                    });
                }
                let _ = tx.send(words);
                wake();
            });
            self.preparing = Some(Preparing {
                words: rx,
                attachments: attachments.to_vec(),
            });
            return Ok(());
        }
        self.start(text, attachments)
    }

    /// Starts the assistant's turn with `text`, as said.
    fn start(&mut self, text: &str, attachments: &[Attachment]) -> Result<(), String> {
        let provider = self.provider;
        let has_pictures = attachments.iter().any(Attachment::is_image);
        let has_pdfs = attachments.iter().any(|a| a.kind == AttachKind::Pdf);
        match provider {
            Provider::Gemini if has_pictures || has_pdfs => {
                return Err(
                    "Gemini here takes text files only. Pictures and PDFs: Claude, or ChatGPT for pictures."
                        .into(),
                )
            }
            Provider::Exaone if has_pictures || has_pdfs => {
                return Err(
                    "EXAONE takes text files only. Pictures and PDFs: Claude, or ChatGPT for pictures."
                        .into(),
                )
            }
            Provider::ChatGpt if has_pdfs => {
                return Err("ChatGPT here cannot take PDFs. Claude can.".into())
            }
            _ => {}
        }
        let words = prompt_with_text(text, attachments);
        if provider == Provider::Ollama {
            return self.send_local(words, attachments);
        }
        // When an API key is configured (in Kreate's key store or environment),
        // talk directly to Anthropic / OpenAI / Gemini / EXAONE over HTTPS +
        // kreate-mcp with no external CLI binary required. Set
        // `KREATE_USE_CLI=1` to force an external CLI for CLI-backed providers.
        if let Some(api_key) = crate::ai_api::api_key_for(provider) {
            if provider == Provider::Exaone
                || std::env::var_os("KREATE_USE_CLI").is_none()
                || find_cli(provider).is_none()
            {
                // The pictures and PDFs along with the words, each provider's way.
                let said = match provider {
                    Provider::Claude if has_pictures || has_pdfs => {
                        claude_user_message(text, attachments)["message"]["content"].take()
                    }
                    Provider::ChatGpt => crate::ai_api::openai_content(words, attachments),
                    _ => words.into(),
                };
                return self.send_direct_api(provider, api_key, said);
            }
        } else if provider == Provider::Exaone {
            return Err(provider.not_installed());
        }
        // Claude Code's turn, as JSON on its input, when it carries more than
        // words.
        let mut stdin_turn: Option<String> = None;
        let tool = find_cli(provider).ok_or_else(|| provider.not_installed())?;
        let connector = find_connector().ok_or(
            "kreate-mcp was not found next to Kreate. Build it with `cargo build -p kreate-mcp`.",
        )?;
        let folder = provider.folder();
        let agy = provider == Provider::Gemini && is_agy(&tool);
        let skip_trust = provider == Provider::Gemini && !agy && gemini_knows_skip_trust(&tool);
        let mut command = quiet_command(&tool);
        let parse: fn(&str) -> Vec<Event> = match provider {
            // Sent by Kreate itself, above.
            Provider::Ollama | Provider::Exaone => {
                return Err(format!("{} is not a CLI program to start", provider.name()))
            }
            Provider::Claude => {
                let config = serde_json::json!({
                    "mcpServers": { "kreate": { "command": connector, "args": [] } }
                });
                command.arg("-p");
                if has_pictures || has_pdfs {
                    command.args(["--input-format", "stream-json"]);
                    stdin_turn = Some(claude_user_message(text, attachments).to_string());
                } else {
                    // On its input, not as an argument: a command line has
                    // a length — 32,767 characters on Windows — and a text
                    // file attached, or a long video's words, went past it
                    // and the tool would not start.
                    stdin_turn = Some(words.clone());
                }
                command
                    .args(["--output-format", "stream-json", "--verbose"])
                    .arg("--mcp-config")
                    .arg(config.to_string())
                    .arg("--strict-mcp-config");
                if claude_knows(&tool, "--include-partial-messages") {
                    command.arg("--include-partial-messages");
                }
                // The document, and its own memory folder: no shell, no web,
                // and no file anywhere else — anything not allowed here is
                // refused, there being nobody to ask.
                command.args(claude_tool_args(memory_rule(folder.as_deref(), &tool)));
                command.arg("--append-system-prompt").arg(SYSTEM_PROMPT);
                if let Some(model) = &self.cli_model {
                    command.arg("--model").arg(model);
                }
                if let Some(effort) = self.effort.as_deref() {
                    if claude_knows(&tool, "--effort") {
                        command.arg("--effort").arg(effort);
                    }
                }
                if let Some(session) = &self.session {
                    command.args(["--resume", session]);
                }
                parse_line
            }
            // Antigravity, signed in with Google.
            Provider::Gemini if agy => {
                let dir = folder
                    .as_ref()
                    .ok_or("no settings folder to run Antigravity in")?;
                write_agy_folder(dir, &connector)
                    .map_err(|e| format!("cannot set up Antigravity's folder: {e}"))?;
                command
                    .arg("-p")
                    .arg(as_argument(&words, &tool))
                    .args(["--output-format", "stream-json"]);
                if let Some(model) = &self.cli_model {
                    command.arg("--model").arg(model);
                }
                if let Some(effort) = self.effort.as_deref() {
                    command.arg("--effort").arg(effort);
                }
                if let Some(id) = &self.session {
                    command.arg("--conversation").arg(id);
                }
                parse_agy_line
            }
            Provider::Gemini => {
                let dir = folder
                    .as_ref()
                    .ok_or("no settings folder to run Gemini in")?;
                write_gemini_folder(dir, &connector)
                    .map_err(|e| format!("cannot set up Gemini's folder: {e}"))?;
                command
                    .arg("-p")
                    .arg(as_argument(&words, &tool))
                    .args(["--output-format", "stream-json"])
                    .args(["--allowed-mcp-server-names", "kreate"]);
                if skip_trust {
                    command.arg("--skip-trust");
                }
                if let Some(model) = &self.cli_model {
                    command.arg("--model").arg(model);
                }
                // Kreate's folder holds only Kreate's conversation, so the
                // latest session in it is this one.
                if self.session.is_some() {
                    command.args(["--resume", "latest"]);
                }
                // Signed in with Google, unless an API key says otherwise:
                // one in the environment, or one kept in Kreate's settings.
                if std::env::var_os("GEMINI_API_KEY").is_none()
                    && crate::ai_keys::key(crate::ai_keys::Service::Google).is_none()
                    && gemini_auth_type().is_none()
                {
                    command.env("GOOGLE_GENAI_USE_GCA", "true");
                }
                parse_gemini_line
            }
            Provider::ChatGpt => {
                let dir = folder
                    .as_ref()
                    .ok_or("no settings folder to run Codex in")?;
                std::fs::write(dir.join("AGENTS.md"), SYSTEM_PROMPT)
                    .map_err(|e| format!("cannot set up Codex's folder: {e}"))?;
                command
                    .arg("exec")
                    .args(["--json", "--skip-git-repo-check", "--sandbox", "read-only"])
                    .arg("--cd")
                    .arg(dir)
                    .arg("-c")
                    .arg(format!(
                        "mcp_servers.kreate.command={}",
                        toml_string(&connector.to_string_lossy())
                    ))
                    .args(["-c", "approval_policy=\"never\""]);
                if let Some(model) = &self.cli_model {
                    command.arg("--model").arg(model);
                }
                if let Some(effort) = self.effort.as_deref() {
                    command
                        .arg("-c")
                        .arg(format!("model_reasoning_effort={}", toml_string(effort)));
                }
                // Pictures as files in Kreate's own folder for the tool, the
                // only place it is let read.
                if has_pictures {
                    let pictures = dir.join("attachments");
                    let _ = std::fs::remove_dir_all(&pictures);
                    std::fs::create_dir_all(&pictures)
                        .map_err(|e| format!("cannot keep the pictures for Codex: {e}"))?;
                    for (i, a) in attachments.iter().filter(|a| a.is_image()).enumerate() {
                        let path = pictures.join(format!("{i}-{}", a.name));
                        std::fs::write(&path, &a.data)
                            .map_err(|e| format!("cannot keep {} for Codex: {e}", a.name))?;
                        command.arg("--image").arg(path);
                    }
                }
                if let Some(thread) = &self.session {
                    command.args(["resume", thread]);
                }
                // On its input, as Claude Code's: npm installs Codex as a
                // `.cmd`, which Windows does not let be given an argument
                // of more than one line.
                command.arg("-");
                stdin_turn = Some(words.clone());
                parse_codex_line
            }
        };
        if let Some(dir) = &folder {
            command.current_dir(dir);
        }
        // An API key kept in the settings: in the variable the program reads,
        // ahead of any account it is signed in to.
        if let Some(service) = provider.service() {
            for (name, value) in crate::ai_keys::environment(service) {
                command.env(name, value);
            }
        }
        let mut child = command
            .stdin(if stdin_turn.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", provider.name()))?;
        // Written on a thread of its own: a turn with pictures is megabytes,
        // more than a pipe holds, and the tool reads it while it also writes.
        // Closed when written, which is what ends the turn's input.
        if let (Some(turn), Some(mut input)) = (stdin_turn, child.stdin.take()) {
            std::thread::spawn(move || {
                use std::io::Write;
                let _ = input.write_all(turn.as_bytes());
                let _ = input.write_all(b"\n");
            });
        }

        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (tx, rx) = mpsc::channel();
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || read_turn(stdout, stderr, &tx, &*wake, parse));
        self.turn = Some(Turn {
            child: Some(child),
            stop: None,
            events: rx,
        });
        Ok(())
    }

    /// A message to Ollama: Kreate's own loop, on a thread, with the
    /// connector's tools.
    fn send_local(&mut self, words: String, attachments: &[Attachment]) -> Result<(), String> {
        let model = self
            .model
            .and_then(|i| self.models.get(i))
            .cloned()
            .ok_or("Ollama has no model to answer with: fetch one with `ollama pull qwen3`.")?;
        if attachments.iter().any(|a| a.kind == AttachKind::Pdf) {
            return Err("Ollama here cannot take PDFs. Claude can.".into());
        }
        let pictures: Vec<String> = attachments
            .iter()
            .filter(|a| a.is_image())
            .map(|a| base64::encode(&a.data))
            .collect();
        if !pictures.is_empty() && !model.vision {
            return Err(format!(
                "{} cannot see pictures. Pick a model that can (llava, qwen2.5vl, gemma3), or Claude.",
                model.name
            ));
        }
        let connector = find_connector().ok_or(
            "kreate-mcp was not found next to Kreate. Build it with `cargo build -p kreate-mcp`.",
        )?;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(crate::ollama::Stop::default());
        let (history, wake, halt) = (
            Arc::clone(&self.local),
            Arc::clone(&self.wake),
            Arc::clone(&stop),
        );
        // A model that thinks is let think only when asked for the effort.
        let think = self.effort.as_deref() == Some("high");
        std::thread::spawn(move || {
            crate::ollama::turn(
                model,
                history,
                words,
                pictures,
                think,
                connector,
                SYSTEM_PROMPT,
                halt,
                tx,
                wake,
            )
        });
        self.turn = Some(Turn {
            child: None,
            stop: Some(stop),
            events: rx,
        });
        Ok(())
    }

    /// Runs a turn directly against Anthropic, OpenAI, Gemini, or EXAONE HTTPS
    /// APIs using Kreate's own MCP tool loop — no external CLI binary required.
    fn send_direct_api(
        &mut self,
        provider: Provider,
        api_key: String,
        said: serde_json::Value,
    ) -> Result<(), String> {
        let connector = find_connector().ok_or(
            "kreate-mcp was not found next to Kreate. Build it with `cargo build -p kreate-mcp`.",
        )?;
        let model = crate::ai_api::default_model(provider, self.cli_model.as_deref());
        let effort = self.effort.clone();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(crate::ollama::Stop::default());
        let (history, wake, halt) = (
            Arc::clone(&self.local),
            Arc::clone(&self.wake),
            Arc::clone(&stop),
        );
        std::thread::spawn(move || {
            crate::ai_api::turn(
                provider,
                api_key,
                model,
                effort,
                history,
                said,
                connector,
                SYSTEM_PROMPT,
                halt,
                tx,
                wake,
            )
        });
        self.turn = Some(Turn {
            child: None,
            stop: Some(stop),
            events: rx,
        });
        Ok(())
    }

    /// Stops the answer in progress. What was already done stays done.
    pub fn stop(&mut self) {
        if self.preparing.take().is_some() {
            let _ = self.side.0.send(Event::Done(Some("stopped".into())));
            (self.wake)();
        }
        if let Some(turn) = &mut self.turn {
            if let Some(child) = &mut turn.child {
                let _ = child.kill();
            }
            if let Some(stop) = &turn.stop {
                stop.stop();
            }
        }
    }

    /// Forgets the conversation; the next message starts another.
    pub fn reset(&mut self) {
        self.stop();
        self.session = None;
        // Another one, not the same one emptied: a turn just stopped still
        // holds the old, and writes its last answer there.
        self.local = Arc::default();
    }

    /// Everything that has happened since the last call.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out: Vec<Event> = Vec::new();
        while let Ok(event) = self.side.1.try_recv() {
            if let Event::SignedIn(said) = event {
                // The process's word on how it went is its exit status; what it
                // printed is the reason, when it failed.
                let ok = match self.sign_in.take() {
                    Some(SignIn {
                        child: Some(mut child),
                        ..
                    }) => child.wait().is_ok_and(|status| status.success()),
                    // Watched from a terminal: its word is whether it failed.
                    Some(SignIn { child: None, .. }) => said.is_none(),
                    None => false,
                };
                out.push(Event::SignedIn(if ok {
                    None
                } else {
                    Some(
                        said.map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "stopped".into()),
                    )
                }));
                self.check_account();
                continue;
            }
            if let Event::Models(models) = &event {
                let current = self
                    .model
                    .and_then(|i| self.models.get(i))
                    .map(|m| m.name.clone());
                let saved = current.or_else(crate::ollama::saved_model);
                self.model = crate::ollama::pick(models, saved.as_deref());
                self.models = models.clone();
            }
            out.push(event);
        }
        // The videos read: the message goes now, with what they say.
        if let Some(p) = &self.preparing {
            match p.words.try_recv() {
                Ok(words) => {
                    let p = self.preparing.take().expect("checked");
                    if let Err(why) = self.start(&words, &p.attachments) {
                        out.push(Event::Done(Some(why)));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.preparing = None;
                    out.push(Event::Done(Some("the videos could not be read".into())));
                }
            }
        }
        out.extend(self.poll_turn());
        out
    }

    fn poll_turn(&mut self) -> Vec<Event> {
        let Some(turn) = &mut self.turn else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut finished = false;
        loop {
            match turn.events.try_recv() {
                Ok(event) => {
                    if let Event::Session(id) = &event {
                        self.session = Some(id.clone());
                    }
                    finished |= matches!(event, Event::Done(_));
                    // Antigravity's sign-in cannot be read beforehand: a
                    // turn refused for the want of one says it is signed
                    // out, and the panel offers to sign in.
                    let signed_out = matches!(&event, Event::Done(Some(why))
                        if self.provider == Provider::Gemini && wants_sign_in(why));
                    out.push(event);
                    if signed_out {
                        out.push(Event::Account(Account::SignedOut));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
        if finished {
            if let Some(child) = &mut turn.child {
                let _ = child.wait();
            }
            self.turn = None;
        }
        out
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop();
        self.cancel_sign_in();
    }
}

/// Whether a turn's failure is for the want of a sign-in.
fn wants_sign_in(why: &str) -> bool {
    let why = why.to_lowercase();
    [
        "authentication required",
        "not authenticated",
        "unauthenticated",
        "please sign in",
        "please log in",
        "not logged in",
    ]
    .iter()
    .any(|w| why.contains(w))
}

/// Who the provider's tool is signed in as.
fn ask_account(provider: Provider) -> Account {
    // A key kept in the settings (or environment) answers directly over HTTPS,
    // even when no external CLI is installed.
    if let Some(tail) = provider.service().and_then(crate::ai_keys::tail) {
        return Account::SignedIn {
            // i18n-exempt: the key's last characters
            email: format!("API key …{tail}"),
            organisation: None,
            plan: None,
        };
    }
    if crate::ai_api::api_key_for(provider).is_some() {
        return Account::SignedIn {
            // i18n-exempt: provider name + API key
            email: format!("{} API key", provider.name()),
            organisation: None,
            plan: None,
        };
    }
    if provider == Provider::Exaone {
        return Account::Unavailable(provider.not_installed());
    }
    let Some(tool) = find_cli(provider) else {
        return Account::Unavailable(provider.not_installed());
    };
    match provider {
        Provider::Claude => {
            // Not logged in exits with 1 and still prints the answer, so the
            // output is read whatever the status.
            match quiet_command(tool)
                .args(["auth", "status", "--json"])
                .stdin(Stdio::null())
                .output()
            {
                Ok(out) => {
                    parse_account(&String::from_utf8_lossy(&out.stdout)).unwrap_or_else(|| {
                        Account::Unavailable(
                            String::from_utf8_lossy(&out.stderr).trim().to_string(),
                        )
                    })
                }
                Err(e) => Account::Unavailable(format!("cannot start Claude Code: {e}")),
            }
        }
        // Antigravity keeps its sign-in in the system's keyring, where it
        // cannot be read: taken as signed in, and told otherwise by the
        // first answer when it is not (see `Chat::poll`).
        Provider::Gemini if is_agy(&tool) => Account::SignedIn {
            email: "Google account (Antigravity)".into(),
            organisation: None,
            plan: None,
        },
        Provider::Gemini => gemini_account(),
        // Asked through its endpoint, by `check_account`, or handled above.
        Provider::Ollama | Provider::Exaone => Account::Checking,
        Provider::ChatGpt => match quiet_command(tool)
            .args(["login", "status"])
            .stdin(Stdio::null())
            .output()
        {
            Ok(out) => {
                let said = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                codex_account(&said, read_codex_auth().as_deref())
            }
            Err(e) => Account::Unavailable(format!("cannot start Codex: {e}")),
        },
    }
}

/// Gemini's account: the Google account it signed in with, which the CLI
/// keeps in `google_accounts.json` beside its cached credentials; or an API
/// key in the environment.
fn gemini_account() -> Account {
    if std::env::var_os("GEMINI_API_KEY").is_some() {
        return Account::SignedIn {
            email: "Gemini API key".into(),
            organisation: None,
            plan: None,
        };
    }
    // A key given to the CLI itself (its /auth, kept in the system's
    // keychain), or Vertex AI: the CLI answers with it, and needs no Google
    // sign-in from here.
    if let Some(kind) = gemini_auth_type().filter(|k| k != "oauth-personal") {
        return Account::SignedIn {
            email: match kind.as_str() {
                "gemini-api-key" => "Gemini CLI's API key".into(),
                other => format!("Gemini CLI: {other}"),
            },
            organisation: None,
            plan: None,
        };
    }
    let Some(dir) = gemini_home() else {
        return Account::SignedOut;
    };
    if !dir.join("oauth_creds.json").is_file() {
        return Account::SignedOut;
    }
    let email = std::fs::read_to_string(dir.join("google_accounts.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.get("active").and_then(Value::as_str).map(str::to_string));
    Account::SignedIn {
        email: email.unwrap_or_else(|| "signed in with Google".into()),
        organisation: None,
        plan: None,
    }
}

/// How the Gemini CLI was told to sign in, in its settings: `gemini-api-key`,
/// `vertex-ai`, `oauth-personal` for Google — none when it was never told.
fn gemini_auth_type() -> Option<String> {
    let text = std::fs::read_to_string(gemini_home()?.join("settings.json")).ok()?;
    let settings: Value = serde_json::from_str(&text).ok()?;
    settings
        .pointer("/security/auth/selectedType")
        .or_else(|| settings.get("selectedAuthType"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Where the Gemini CLI keeps its settings and credentials.
fn gemini_home() -> Option<PathBuf> {
    let base = std::env::var_os("GEMINI_CLI_HOME")
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(Path::new(&base).join(".gemini"))
}

/// Codex's `auth.json`, where the signed-in account's token is.
fn read_codex_auth() -> Option<String> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| Path::new(&h).join(".codex"))
        })?;
    std::fs::read_to_string(home.join("auth.json")).ok()
}

/// Codex's account from `codex login status` and its `auth.json`: signed in
/// or not from the first, and who from the identity token in the second.
pub fn codex_account(status: &str, auth: Option<&str>) -> Account {
    let lower = status.to_lowercase();
    if lower.contains("not logged in") || !lower.contains("logged in") {
        return Account::SignedOut;
    }
    let claims = auth
        .and_then(|a| serde_json::from_str::<Value>(a).ok())
        .and_then(|v| {
            v.pointer("/tokens/id_token")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .and_then(|token| jwt_claims(&token));
    let email = claims
        .as_ref()
        .and_then(|c| c.get("email").and_then(Value::as_str).map(str::to_string));
    let plan = claims
        .as_ref()
        .and_then(|c| {
            c.pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    let fallback = if lower.contains("api key") {
        "OpenAI API key"
    } else {
        "signed in with ChatGPT"
    };
    Account::SignedIn {
        email: email.unwrap_or_else(|| fallback.into()),
        organisation: None,
        plan,
    }
}

/// The claims of a JSON Web Token, read without checking its signature: only
/// to show whose it is, never to trust it.
fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    serde_json::from_slice(&base64url(payload)?).ok()
}

fn base64url(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'-' | b'+' => Some(62),
        b'_' | b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        acc = (acc << 6) | value(c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// `words` as an argument `tool` can be started with.
///
/// npm installs a tool as a `.cmd`, and Windows refuses to start a batch file
/// with an argument of more than one line: a message with Shift+Enter in it,
/// or a file attached, was answered with "batch file arguments are invalid".
fn as_argument(words: &str, tool: &Path) -> String {
    let batch = tool
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if batch {
        words.lines().collect::<Vec<_>>().join(" ")
    } else {
        words.to_string()
    }
}

/// A string as TOML writes it, for a `-c key=value` override.
fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The Gemini CLI's folder: the connector as its one trusted MCP server, its
/// own tools excluded, and the instructions where it reads them.
fn write_gemini_folder(dir: &Path, connector: &Path) -> std::io::Result<()> {
    let settings = serde_json::json!({
        "mcpServers": { "kreate": { "command": connector, "args": [], "trust": true } },
        "tools": { "exclude": GEMINI_BUILTINS },
    });
    std::fs::create_dir_all(dir.join(".gemini"))?;
    std::fs::write(
        dir.join(".gemini").join("settings.json"),
        serde_json::to_vec_pretty(&settings)?,
    )?;
    std::fs::write(dir.join("GEMINI.md"), SYSTEM_PROMPT)
}

/// The Gemini CLI's own tools, none of which the panel wants.
const GEMINI_BUILTINS: [&str; 12] = [
    "run_shell_command",
    "write_file",
    "replace",
    "read_file",
    "read_many_files",
    "list_directory",
    "glob",
    "search_file_content",
    "grep",
    "web_fetch",
    "google_web_search",
    "save_memory",
];

/// The account in `claude auth status --json`'s answer.
pub fn parse_account(json: &str) -> Option<Account> {
    let v: Value = serde_json::from_str(json).ok()?;
    if v.get("loggedIn").and_then(Value::as_bool) != Some(true) {
        return Some(Account::SignedOut);
    }
    let text = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(Account::SignedIn {
        email: text("email").unwrap_or_else(|| "signed in".into()),
        organisation: text("orgName"),
        plan: text("subscriptionType").or_else(|| text("authMethod")),
    })
}

/// Reads a sign-in's output, sending the page's address when it shows, and
/// returns everything it said.
fn scan_sign_in(stream: impl Read, tx: &Sender<Event>, wake: &(dyn Fn() + Send + Sync)) -> String {
    let mut said = String::new();
    let mut sent = false;
    // By bytes rather than lines: the prompt for a code ends without a newline.
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let text = String::from_utf8_lossy(&line).to_string();
        if !sent {
            if let Some(url) = sign_in_url(&text) {
                let _ = tx.send(Event::SignInUrl(url));
                wake();
                sent = true;
            }
        }
        said.push_str(&text);
        line.clear();
    }
    said
}

/// The first web address in a line of output.
pub fn sign_in_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let url: String = line[start..]
        .chars()
        .take_while(|c| !c.is_whitespace())
        .collect();
    Some(url)
}

/// Reads one turn's output to the end, then says it is over.
fn read_turn(
    stdout: impl Read,
    stderr: impl Read + Send + 'static,
    tx: &Sender<Event>,
    wake: &(dyn Fn() + Send + Sync),
    parse: fn(&str) -> Vec<Event>,
) {
    // Read on its own thread so a chatty stderr cannot stall stdout.
    let stderr = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut text);
        text
    });
    let mut done = false;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        for event in parse(&line) {
            done |= matches!(event, Event::Done(_));
            let _ = tx.send(event);
        }
        wake();
    }
    if !done {
        // No result line: the process was stopped, or died before answering.
        let why = stderr.join().unwrap_or_default();
        let why = first_complaint(&why);
        let _ = tx.send(Event::Done(Some(if why.is_empty() {
            "stopped".to_string()
        } else {
            why
        })));
    }
    wake();
}

/// What a tool said on its way down, cut to what a person reads: the first
/// line that is not a warning or a log line, without the stack trace and the
/// timestamps under it.
pub fn first_complaint(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let useful = |l: &str| {
        !l.starts_with("Warning")
            && !l.starts_with("at ")
            && !l.starts_with('{')
            && !l.starts_with('}')
    };
    let line = lines
        .iter()
        .find(|l| useful(l) && !l.starts_with(|c: char| c.is_ascii_digit()))
        .or_else(|| lines.iter().find(|l| useful(l)))
        .or(lines.first())
        .copied()
        .unwrap_or("");
    let mut out: String = line.chars().take(400).collect();
    if line.chars().count() > 400 {
        out.push('…');
    }
    out
}

/// The events in one line of the Gemini CLI's `--output-format stream-json`.
pub fn parse_gemini_line(line: &str) -> Vec<Event> {
    let Ok(m) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let text = |key: &str| m.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    match m.get("type").and_then(Value::as_str) {
        Some("init") => vec![Event::Session(text("session_id"))],
        Some("message") if text("role") == "assistant" => {
            let content = text("content");
            if content.is_empty() {
                Vec::new()
            } else if m.get("delta").and_then(Value::as_bool) == Some(true) {
                vec![Event::TextPart(content)]
            } else {
                vec![Event::Text(content.trim().to_string())]
            }
        }
        Some("tool_use") => {
            let name = short_tool_name(&text("tool_name"));
            let detail = tool_detail(&name, m.get("parameters").unwrap_or(&Value::Null));
            vec![Event::Tool { name, detail }]
        }
        Some("tool_result") if text("status") == "error" => {
            let why = m
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| text("output"));
            vec![Event::ToolError(why)]
        }
        Some("error") if text("severity") != "warning" => vec![Event::ToolError(text("message"))],
        Some("result") => {
            let failed = text("status") == "error";
            let mut out = usage_of(m.get("stats"), None);
            out.push(Event::Done(failed.then(|| {
                m.pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Gemini did not answer")
                    .to_string()
            })));
            out
        }
        _ => Vec::new(),
    }
}

/// The events in one line of `codex exec --json`.
pub fn parse_codex_line(line: &str) -> Vec<Event> {
    let Ok(m) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let item = m.get("item").unwrap_or(&Value::Null);
    let field = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    match (
        m.get("type").and_then(Value::as_str),
        field(item, "type").as_str(),
    ) {
        (Some("thread.started"), _) => vec![Event::Session(field(&m, "thread_id"))],
        (Some("item.completed"), "agent_message") => {
            let text = field(item, "text");
            if text.trim().is_empty() {
                Vec::new()
            } else {
                vec![Event::Text(text.trim().to_string())]
            }
        }
        (Some("item.started"), "mcp_tool_call") => {
            let name = short_tool_name(&field(item, "tool"));
            let detail = tool_detail(&name, item.get("arguments").unwrap_or(&Value::Null));
            vec![Event::Tool { name, detail }]
        }
        (Some("item.completed"), "mcp_tool_call") if field(item, "status") == "failed" => {
            let why = item
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("the tool failed");
            vec![Event::ToolError(why.to_string())]
        }
        // Its own shell, which the read-only sandbox keeps from changing
        // anything; shown, so nothing it does is hidden.
        (Some("item.started"), "command_execution") => {
            vec![Event::Tool {
                name: "shell".into(),
                detail: field(item, "command"),
            }]
        }
        (Some("turn.completed"), _) => {
            let mut out = usage_of(m.get("usage"), None);
            out.push(Event::Done(None));
            out
        }
        (Some("turn.failed"), _) => {
            let why = m
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("ChatGPT did not answer");
            vec![Event::Done(Some(why.to_string()))]
        }
        (Some("error"), _) => vec![Event::ToolError(field(&m, "message"))],
        _ => Vec::new(),
    }
}

/// The events in one line of Claude Code's `--output-format stream-json`.
pub fn parse_line(line: &str) -> Vec<Event> {
    use std::cell::Cell;
    thread_local! {
        static STREAMED: Cell<bool> = const { Cell::new(false) };
    }
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match message.get("type").and_then(Value::as_str) {
        Some("system") => {
            STREAMED.with(|s| s.set(false));
            if let Some(id) = message.get("session_id").and_then(Value::as_str) {
                out.push(Event::Session(id.to_string()));
            }
        }
        Some("stream_event") => {
            let ev = message.get("event").unwrap_or(&Value::Null);
            if ev.get("type").and_then(Value::as_str) == Some("content_block_delta") {
                let delta = ev.get("delta").unwrap_or(&Value::Null);
                if delta.get("type").and_then(Value::as_str) == Some("text_delta") {
                    if let Some(text) = delta.get("text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            STREAMED.with(|s| s.set(true));
                            out.push(Event::TextPart(text.to_string()));
                        }
                    }
                }
            }
        }
        Some("assistant") => {
            let already_streamed = STREAMED.with(|s| s.replace(false));
            for block in content(&message) {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") if !already_streamed => {
                        let text = block
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if !text.is_empty() {
                            out.push(Event::Text(text.to_string()));
                        }
                    }
                    Some("tool_use") => {
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("?");
                        let name = short_tool_name(name);
                        let detail = tool_detail(&name, block.get("input").unwrap_or(&Value::Null));
                        out.push(Event::Tool { name, detail });
                    }
                    _ => {}
                }
            }
        }
        Some("user") => {
            for block in content(&message) {
                let failed = block.get("type").and_then(Value::as_str) == Some("tool_result")
                    && block.get("is_error").and_then(Value::as_bool) == Some(true);
                if failed {
                    out.push(Event::ToolError(result_text(block.get("content"))));
                }
            }
        }
        Some("result") => {
            STREAMED.with(|s| s.set(false));
            if let Some(id) = message.get("session_id").and_then(Value::as_str) {
                out.push(Event::Session(id.to_string()));
            }
            let failed = message.get("is_error").and_then(Value::as_bool) == Some(true)
                || message
                    .get("subtype")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s != "success");
            out.extend(usage_of(
                message.get("usage"),
                message.get("total_cost_usd").and_then(Value::as_f64),
            ));
            out.push(Event::Done(failed.then(|| {
                message
                    .get("result")
                    .and_then(Value::as_str)
                    .or_else(|| message.get("subtype").and_then(Value::as_str))
                    .unwrap_or("Claude did not answer")
                    .to_string()
            })));
        }
        _ => {}
    }
    out
}

/// A tool's count of what a turn took, as [`Event::Usage`]: the tokens it
/// read — those it had kept from before among them — and wrote. Nothing
/// when the tool counted none.
fn usage_of(usage: Option<&Value>, cost: Option<f64>) -> Vec<Event> {
    let Some(usage) = usage else {
        return Vec::new();
    };
    let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    let input = count("input_tokens")
        + count("cache_creation_input_tokens")
        + count("cache_read_input_tokens");
    let output = count("output_tokens");
    if input + output == 0 {
        return Vec::new();
    }
    vec![Event::Usage {
        input,
        output,
        cost: cost.filter(|c| *c > 0.0),
    }]
}

fn content(message: &Value) -> &[Value] {
    message
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// A line about a tool's input: the script for `run_script`, otherwise the
/// arguments as they were given.
pub(crate) fn tool_detail(name: &str, input: &Value) -> String {
    if name == "run_script" {
        if let Some(script) = input.get("script").and_then(Value::as_str) {
            return script.trim().to_string();
        }
    }
    match input.as_object() {
        Some(fields) if !fields.is_empty() => input.to_string(),
        _ => String::new(),
    }
}

/// A tool result's text, whether it came as a string or as content blocks.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A provider's tool: its `KREATE_*` variable, then the search path, then
/// where its installers put it — a window opened from the Finder or a desktop
/// menu does not get the shell's path.
/// A command for a console program, with no console window.
///
/// Kreate is a windowed program, and on Windows a console program it starts
/// gets a console window of its own unless told otherwise — so every check of
/// an assistant's sign-in flashed a black window over Kreate as it opened.
/// Their input and output are pipes; nothing is lost by hiding it.
pub fn quiet_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let program = program.as_ref();
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    // The program's own folder first on its PATH, then where package managers
    // put things. The Gemini CLI, and Codex installed by npm, are scripts that
    // start with `#!/usr/bin/env node`; Kreate started from Finder or the Dock
    // has only the system's folders on its PATH, and `node` — beside the
    // script, in /opt/homebrew/bin or an nvm folder — was not found.
    if let Some(path) = tool_path(Path::new(program)) {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The script Terminal runs for Gemini's sign-in: the tool, in Kreate's
/// folder for it, with the PATH Kreate would give it. Every path quoted for
/// the shell, whatever is in it.
fn gemini_sign_in_script(path: &std::ffi::OsStr, dir: &Path, tool: &Path) -> String {
    let quote = |p: &std::ffi::OsStr| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    format!(
        "#!/bin/sh\n\
         export PATH={}\n\
         export GEMINI_CLI_TRUST_WORKSPACE=true\n\
         cd {}\n\
         echo 'Kreate: choose \"Login with Google\", finish in the browser, then close this window.'\n\
         {}\n",
        quote(path),
        quote(dir.as_os_str()),
        quote(tool.as_os_str()),
    )
}

/// The PATH a tool at `program` is started with: its folder, then the
/// folders it would have from a shell, then the one Kreate was given.
fn tool_path(program: &Path) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = program.parent().filter(|d| !d.as_os_str().is_empty()) {
        dirs.push(dir.to_path_buf());
    }
    if cfg!(unix) {
        dirs.extend(
            ["/opt/homebrew/bin", "/usr/local/bin"]
                .iter()
                .map(PathBuf::from),
        );
    }
    if let Some(given) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&given));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if !seen.contains(&d) {
            seen.push(d);
        }
    }
    std::env::join_paths(seen).ok()
}

/// Whether this Gemini CLI takes `--skip-trust`.
///
/// Newer versions ask before trusting a folder and take the flag to skip the
/// question; older ones have no question and refuse a flag they do not know
/// ("Unknown arguments: skip-trust") — so the flag goes only to a CLI whose
/// help lists it. Asked once per program and remembered.
fn gemini_knows_skip_trust(tool: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static KNOWN: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(answer) = known.lock().ok().and_then(|k| k.get(tool).copied()) {
        return answer;
    }
    let mut command = quiet_command(tool);
    command.arg("--help").stdin(Stdio::null());
    let answer = command
        .output()
        .map(|out| help_lists_skip_trust(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or(false);
    if let Ok(mut k) = known.lock() {
        k.insert(tool.to_path_buf(), answer);
    }
    answer
}

fn help_lists_skip_trust(help: &str) -> bool {
    help.contains("--skip-trust")
}

pub(crate) fn find_cli(provider: Provider) -> Option<PathBuf> {
    // Gemini signed in with Google is Antigravity's now: `agy`, where it
    // is installed and no API key is kept for the Gemini CLI.
    if provider == Provider::Gemini && !gemini_keyed() {
        if let Some(agy) = find_agy() {
            return Some(agy);
        }
    }
    let (command, var) = provider.command();
    if let Some(path) = std::env::var_os(var) {
        return Some(PathBuf::from(path));
    }
    // npm installs a `.cmd` shim on Windows; Claude's installer an `.exe`.
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{command}.exe"), format!("{command}.cmd")]
    } else {
        vec![command.to_string()]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .collect();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = Path::new(&home);
        dirs.extend([
            home.join(".local/bin"),
            home.join(".claude/local"),
            home.join(".npm-global/bin"),
        ]);
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(Path::new(&appdata).join("npm"));
        }
    }
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// Whether Gemini is to answer with an API key: one kept in Kreate, or in
/// the environment. The Gemini CLI still takes a key; signed in with
/// Google, it is Antigravity's `agy` that answers.
fn gemini_keyed() -> bool {
    std::env::var_os("GEMINI_API_KEY").is_some()
        || crate::ai_keys::key(crate::ai_keys::Service::Google).is_some()
}

/// The Antigravity CLI: `KREATE_AGY`, else `agy` on the search path or where
/// its installer puts it.
pub fn find_agy() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KREATE_AGY") {
        return Some(PathBuf::from(path));
    }
    let names: &[&str] = if cfg!(windows) {
        &["agy.exe", "agy.cmd"]
    } else {
        &["agy"]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .collect();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(Path::new(&local).join("agy").join("bin"));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = Path::new(&home);
        dirs.extend([home.join(".local/bin"), home.join(".agy/bin")]);
    }
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// Whether `tool` is Antigravity's `agy`.
fn is_agy(tool: &Path) -> bool {
    tool.file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("agy"))
}

/// Antigravity's folder for Kreate: the connector as its one MCP server, in
/// the workspace's own config, and the panel's instructions where an agent
/// reads them. And in `agy`'s settings, the connector's tools allowed and
/// the folder trusted — without them a headless run is refused its tools,
/// there being nobody to approve them. Nothing else is allowed: its shell
/// and file tools stay behind their prompts, which a headless run refuses.
fn write_agy_folder(dir: &Path, connector: &Path) -> std::io::Result<()> {
    let config = serde_json::json!({
        "mcpServers": { "kreate": { "command": connector, "args": [] } },
    });
    std::fs::create_dir_all(dir.join(".agents"))?;
    std::fs::write(
        dir.join(".agents").join("mcp_config.json"),
        serde_json::to_vec_pretty(&config)?,
    )?;
    std::fs::write(dir.join("AGENTS.md"), SYSTEM_PROMPT)?;
    std::fs::write(dir.join("GEMINI.md"), SYSTEM_PROMPT)?;
    let Some(home) = gemini_home() else {
        return Ok(());
    };
    let settings_path = home.join("antigravity-cli").join("settings.json");
    let mut settings: Value = std::fs::read_to_string(&settings_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    let before = settings.clone();
    let push = |list: &mut Value, item: &str| {
        if !list.is_array() {
            *list = Value::Array(Vec::new());
        }
        let list = list.as_array_mut().expect("made an array");
        if !list.iter().any(|v| v.as_str() == Some(item)) {
            list.push(Value::String(item.to_string()));
        }
    };
    let root = settings.as_object_mut().expect("an object");
    let permissions = root
        .entry("permissions")
        .or_insert_with(|| serde_json::json!({}));
    if !permissions.is_object() {
        *permissions = serde_json::json!({});
    }
    push(
        permissions
            .as_object_mut()
            .expect("an object")
            .entry("allow")
            .or_insert(Value::Null),
        "mcp(kreate/*)",
    );
    push(
        root.entry("trustedWorkspaces").or_insert(Value::Null),
        &dir.to_string_lossy(),
    );
    if settings != before {
        std::fs::create_dir_all(home.join("antigravity-cli"))?;
        std::fs::write(&settings_path, serde_json::to_vec_pretty(&settings)?)?;
    }
    Ok(())
}

/// The events in one line of `agy -p --output-format stream-json`: its
/// conversation, its answer as it comes, the tools it runs, and the end.
pub fn parse_agy_line(line: &str) -> Vec<Event> {
    use std::cell::Cell;
    thread_local! {
        // Whether this turn's answer came in pieces: the end then carries
        // it again whole, and is not said twice.
        static STREAMED: Cell<bool> = const { Cell::new(false) };
    }
    let Ok(m) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    match m.get("event").and_then(Value::as_str) {
        Some("init") => {
            STREAMED.with(|s| s.set(false));
            let id = text(&m, "conversation_id");
            if id.is_empty() {
                Vec::new()
            } else {
                vec![Event::Session(id)]
            }
        }
        Some("step_update") => {
            let step = m.get("step_update").unwrap_or(&Value::Null);
            let done = text(step, "state") == "DONE";
            match text(step, "step_type").as_str() {
                "agent_response" => {
                    let part = text(step, "text_delta");
                    if part.is_empty() || (done && STREAMED.with(Cell::get)) {
                        Vec::new()
                    } else {
                        STREAMED.with(|s| s.set(true));
                        vec![Event::TextPart(part)]
                    }
                }
                "tool" if done => {
                    let info = step.get("tool_info").unwrap_or(&Value::Null);
                    let raw = Some(text(info, "name"))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| text(step, "tool_name"));
                    let name = short_tool_name(&raw);
                    let detail = tool_detail(&name, info.get("parameters").unwrap_or(&Value::Null));
                    let mut out = vec![Event::Tool { name, detail }];
                    if let Some(error) = info.get("error").filter(|e| !e.is_null()) {
                        let why = error
                            .get("message")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| error.to_string());
                        out.push(Event::ToolError(why));
                    }
                    out
                }
                _ => Vec::new(),
            }
        }
        Some("result") => {
            let r = m.get("result").unwrap_or(&Value::Null);
            let mut out = Vec::new();
            let id = text(r, "conversation_id");
            if !id.is_empty() {
                out.push(Event::Session(id));
            }
            let answer = text(r, "response");
            if !answer.trim().is_empty() && !STREAMED.with(Cell::get) {
                out.push(Event::Text(answer.trim().to_string()));
            }
            STREAMED.with(|s| s.set(false));
            if let Some(usage) = r.get("usage") {
                let count = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
                let (input, output) = (
                    count("input_tokens") + count("cache_read_tokens"),
                    count("output_tokens") + count("thinking_tokens"),
                );
                if input + output > 0 {
                    out.push(Event::Usage {
                        input,
                        output,
                        cost: None,
                    });
                }
            }
            let status = text(r, "status");
            out.push(Event::Done((status != "SUCCESS").then(|| {
                r.pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| r.get("error").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_else(|| {
                        if status == "CANCELED" || status == "INTERRUPTED" {
                            "stopped".to_string()
                        } else {
                            format!("Gemini did not answer ({status})")
                        }
                    })
            })));
            out
        }
        _ => Vec::new(),
    }
}

/// `kreate-mcp`, which ships next to Kreate.
pub fn find_connector() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "kreate-mcp.exe"
    } else {
        "kreate-mcp"
    };
    let here = std::env::current_exe().ok()?;
    let beside = here.parent()?.join(name);
    beside.is_file().then_some(beside)
}

#[cfg(test)]
mod tests {
    #[test]
    fn claude_is_held_to_its_memory_folder() {
        assert_eq!(
            project_key(Path::new(
                r"C:\Users\SMIC\AppData\Roaming\Kreate\agents\claude"
            )),
            "C--Users-SMIC-AppData-Roaming-Kreate-agents-claude"
        );
        // Without a memory rule: no file tools at all.
        assert_eq!(
            claude_tool_args(None),
            vec!["--tools", "", "--allowedTools", "mcp__kreate"]
        );
        let args = claude_tool_args(Some("~/.claude/projects/K/memory/**".into()));
        assert!(args.contains(&"Read,Write,Edit".to_string()));
        assert!(args.contains(&"Edit(~/.claude/projects/K/memory/**)".to_string()));
        assert!(args.contains(&"Read(~/.claude/projects/K/memory/**)".to_string()));
        // Nothing else allowed, and nobody to ask: refused.
        let at = args
            .iter()
            .position(|a| a == "--permission-prompts")
            .unwrap();
        assert_eq!(args[at + 1], "none");
        assert!(!args
            .iter()
            .any(|a| a.contains("Bash") || a.contains("WebFetch")));
    }

    use super::*;

    /// The sign-in script survives paths with spaces and quotes in them:
    /// the shell reads each back as it was.
    #[test]
    fn the_gemini_sign_in_script_quotes_its_paths() {
        let dir = Path::new("/Users/a b/Library/Application Support/kreate/agents/gemini");
        let tool = Path::new("/opt/it's/bin/gemini");
        let script =
            gemini_sign_in_script(std::ffi::OsStr::new("/opt/it's/bin:/usr/bin"), dir, tool);
        assert!(script.starts_with("#!/bin/sh\n"));
        if cfg!(unix) {
            // The shell parses it, and `cd` and the tool get their whole paths.
            let checked = std::process::Command::new("sh")
                .arg("-n")
                .arg("-c")
                .arg(&script)
                .status()
                .unwrap();
            assert!(checked.success(), "{script}");
            let said = std::process::Command::new("sh")
                .arg("-c")
                .arg(script.replace("cd ", "printf '%s\\n' ").replace(
                    "'/opt/it'\\''s/bin/gemini'\n",
                    "printf '%s\\n' '/opt/it'\\''s/bin/gemini'\n",
                ))
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&said.stdout);
            assert!(
                out.contains("/Users/a b/Library/Application Support/kreate/agents/gemini"),
                "{out}"
            );
            assert!(out.contains("/opt/it's/bin/gemini"), "{out}");
        }
    }

    /// A tool is started with its own folder first on its PATH: the Gemini
    /// CLI's `#!/usr/bin/env node` finds the `node` beside it even when
    /// Kreate was started with only the system's folders.
    #[test]
    fn a_tool_finds_what_sits_beside_it() {
        let command = quiet_command("/opt/tools/bin/gemini");
        let path = command
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .and_then(|(_, v)| v)
            .expect("a PATH");
        let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
        assert_eq!(dirs[0], PathBuf::from("/opt/tools/bin"));
        if cfg!(unix) {
            assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
        }
        let unique: std::collections::HashSet<_> = dirs.iter().collect();
        assert_eq!(unique.len(), dirs.len(), "each folder once");
    }

    #[test]
    fn skip_trust_goes_only_to_a_gemini_whose_help_lists_it() {
        // 0.23 has no folder trust and refuses the flag; later versions list it.
        let old = "  -y, --yolo  Automatically accept all actions
  -o, --output-format  The format";
        let new = "  --skip-trust  Trust the current folder for this session
";
        assert!(!help_lists_skip_trust(old));
        assert!(help_lists_skip_trust(new));
    }

    #[test]
    fn init_line_gives_the_session() {
        let events =
            parse_line(r#"{"type":"system","subtype":"init","session_id":"abc","tools":[]}"#);
        assert_eq!(events, vec![Event::Session("abc".into())]);
    }

    #[test]
    fn assistant_text_and_tool_calls() {
        let line = r#"{"type":"assistant","message":{"content":[
            {"type":"text","text":"  Adding a sphere.  "},
            {"type":"tool_use","id":"t1","name":"mcp__kreate__run_script",
             "input":{"script":"kreate.ops.object.add_primitive(shape=\"uv_sphere\")\n"}},
            {"type":"tool_use","id":"t2","name":"mcp__kreate__get_scene","input":{}}
        ]}}"#
            .replace('\n', "");
        assert_eq!(
            parse_line(&line),
            vec![
                Event::Text("Adding a sphere.".into()),
                Event::Tool {
                    name: "run_script".into(),
                    detail: "kreate.ops.object.add_primitive(shape=\"uv_sphere\")".into(),
                },
                Event::Tool {
                    name: "get_scene".into(),
                    detail: String::new(),
                },
            ]
        );
    }

    #[test]
    fn failed_tool_results_are_reported() {
        let line = r#"{"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"no object called Nope"}]},
            {"type":"tool_result","tool_use_id":"t2","content":"fine"}
        ]}}"#
            .replace('\n', "");
        assert_eq!(
            parse_line(&line),
            vec![Event::ToolError("no object called Nope".into())]
        );
    }

    #[test]
    fn result_ends_the_turn() {
        let ok = parse_line(
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","session_id":"abc"}"#,
        );
        assert_eq!(ok, vec![Event::Session("abc".into()), Event::Done(None)]);
        let failed = parse_line(
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"session_id":"abc"}"#,
        );
        assert_eq!(
            failed,
            vec![
                Event::Session("abc".into()),
                Event::Done(Some("error_max_turns".into()))
            ]
        );
    }

    #[test]
    fn the_account_is_read_from_auth_status() {
        let signed_in = r#"{"loggedIn": true, "authMethod": "claude.ai", "email": "a@b.kr",
            "orgName": "Studio", "subscriptionType": "team"}"#;
        assert_eq!(
            parse_account(signed_in),
            Some(Account::SignedIn {
                email: "a@b.kr".into(),
                organisation: Some("Studio".into()),
                plan: Some("team".into()),
            })
        );
        assert_eq!(
            parse_account(r#"{"loggedIn": false, "authMethod": "none"}"#),
            Some(Account::SignedOut)
        );
        assert_eq!(parse_account("Not logged in."), None);
    }

    #[test]
    fn the_sign_in_address_is_found_in_its_line() {
        assert_eq!(
            sign_in_url("If the browser didn't open, visit: https://claude.com/cai/oauth/authorize?code=true&x=1\n"),
            Some("https://claude.com/cai/oauth/authorize?code=true&x=1".into())
        );
        assert_eq!(sign_in_url("Opening browser to sign in…"), None);
    }

    #[test]
    fn gemini_streams_its_reply_and_names_its_tools() {
        assert_eq!(
            parse_gemini_line(r#"{"type":"init","session_id":"g1","model":"gemini-2.5-pro"}"#),
            vec![Event::Session("g1".into())]
        );
        assert_eq!(
            parse_gemini_line(
                r#"{"type":"message","role":"assistant","content":"Adding ","delta":true}"#
            ),
            vec![Event::TextPart("Adding ".into())]
        );
        assert!(parse_gemini_line(r#"{"type":"message","role":"user","content":"hi"}"#).is_empty());
        assert_eq!(
            parse_gemini_line(
                r#"{"type":"tool_use","tool_name":"run_script","tool_id":"t","parameters":{"script":"kreate.ops.object.delete()"}}"#
            ),
            vec![Event::Tool {
                name: "run_script".into(),
                detail: "kreate.ops.object.delete()".into()
            }]
        );
        assert_eq!(
            parse_gemini_line(
                r#"{"type":"tool_result","tool_id":"t","status":"error","output":"","error":{"type":"X","message":"no object called Nope"}}"#
            ),
            vec![Event::ToolError("no object called Nope".into())]
        );
        assert_eq!(
            parse_gemini_line(r#"{"type":"result","status":"success","stats":{}}"#),
            vec![Event::Done(None)]
        );
        assert_eq!(
            parse_gemini_line(
                r#"{"type":"result","status":"error","error":{"type":"FatalAuthenticationError","message":"sign in first"}}"#
            ),
            vec![Event::Done(Some("sign in first".into()))]
        );
    }

    #[test]
    fn codex_reports_its_thread_messages_and_tool_calls() {
        assert_eq!(
            parse_codex_line(r#"{"type":"thread.started","thread_id":"th-1"}"#),
            vec![Event::Session("th-1".into())]
        );
        assert_eq!(
            parse_codex_line(
                r#"{"type":"item.started","item":{"id":"i1","type":"mcp_tool_call","server":"kreate","tool":"get_scene","arguments":{},"status":"in_progress"}}"#
            ),
            vec![Event::Tool {
                name: "get_scene".into(),
                detail: String::new()
            }]
        );
        assert_eq!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"id":"i1","type":"mcp_tool_call","server":"kreate","tool":"run_script","status":"failed","error":{"message":"bad line"}}}"#
            ),
            vec![Event::ToolError("bad line".into())]
        );
        assert_eq!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":" Done. "}}"#
            ),
            vec![Event::Text("Done.".into())]
        );
        assert_eq!(
            parse_codex_line(r#"{"type":"turn.completed","usage":{}}"#),
            vec![Event::Done(None)]
        );
        assert_eq!(
            parse_codex_line(r#"{"type":"turn.failed","error":{"message":"usage limit"}}"#),
            vec![Event::Done(Some("usage limit".into()))]
        );
        assert!(parse_codex_line(
            r#"{"type":"item.completed","item":{"type":"reasoning","text":"…"}}"#
        )
        .is_empty());
    }

    #[test]
    fn codex_account_names_whoever_the_token_names() {
        // A token of three parts; only the middle one is read.
        let claims =
            r#"{"email":"a@b.kr","https://api.openai.com/auth":{"chatgpt_plan_type":"plus"}}"#;
        let payload: String = {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let b = claims.as_bytes();
            let mut out = String::new();
            for chunk in b.chunks(3) {
                let n =
                    chunk.iter().fold(0u32, |a, c| (a << 8) | *c as u32) << (8 * (3 - chunk.len()));
                for i in 0..=chunk.len() {
                    out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
                }
            }
            out
        };
        let auth = format!(r#"{{"tokens":{{"id_token":"h.{payload}.s"}}}}"#);
        assert_eq!(
            codex_account("Logged in using ChatGPT\n", Some(&auth)),
            Account::SignedIn {
                email: "a@b.kr".into(),
                organisation: None,
                plan: Some("plus".into())
            }
        );
        assert_eq!(
            codex_account("Not logged in\n", Some(&auth)),
            Account::SignedOut
        );
    }

    #[test]
    fn tool_names_lose_whatever_prefix_their_client_gave_them() {
        for name in [
            "mcp__kreate__run_script",
            "mcp_kreate_run_script",
            "kreate__run_script",
            "run_script",
        ] {
            assert_eq!(short_tool_name(name), "run_script");
        }
    }

    #[test]
    fn a_dying_tool_is_summed_up_in_its_first_complaint() {
        let gemini = "Warning: 256-color support not detected.\nError authenticating: FatalAuthenticationError: Manual authorization is required.\n    at initOauthClient (file:///x.js:1:2)\n";
        assert_eq!(
            first_complaint(gemini),
            "Error authenticating: FatalAuthenticationError: Manual authorization is required."
        );
        let codex = "2026-10-05T11:11:15Z ERROR codex_api: 401 Unauthorized\n";
        assert_eq!(
            first_complaint(codex),
            "2026-10-05T11:11:15Z ERROR codex_api: 401 Unauthorized"
        );
        assert_eq!(first_complaint(""), "");
    }

    #[test]
    fn noise_is_ignored() {
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(r#"{"type":"stream_event"}"#).is_empty());
    }

    /// Each assistant's model is its own line; the default drops it, and the
    /// others' lines stay.
    #[test]
    fn the_models_picked_are_kept_one_line_each() {
        let text = with_saved_model("", "claude", Some("opus"));
        let text = with_saved_model(&text, "gemini", Some(" gemini-2.5-pro "));
        assert_eq!(saved_model_in(&text, "claude").as_deref(), Some("opus"));
        assert_eq!(
            saved_model_in(&text, "gemini").as_deref(),
            Some("gemini-2.5-pro")
        );
        let text = with_saved_model(&text, "claude", Some("haiku"));
        assert_eq!(saved_model_in(&text, "claude").as_deref(), Some("haiku"));
        assert_eq!(text.matches("claude").count(), 1, "{text}");
        let text = with_saved_model(&text, "claude", None);
        assert_eq!(saved_model_in(&text, "claude"), None);
        assert_eq!(
            saved_model_in(&text, "gemini").as_deref(),
            Some("gemini-2.5-pro")
        );
        assert_eq!(saved_model_in(&text, "codex"), None);
    }

    /// The file the choices are kept in is every test's: those that write
    /// it take turns.
    static CHOICES: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A program's list starts with its own default, then what it is known
    /// to take; a name typed is added to it, picked, and kept for that
    /// assistant only.
    #[test]
    fn a_model_is_picked_from_the_list_or_typed() {
        let _turn = CHOICES.lock();
        let mut chat = Chat::new(|| {});
        chat.set_provider(Provider::Gemini);
        chat.set_model_name("");
        chat.set_provider(Provider::Claude);
        chat.set_model_name("");
        let names = chat.model_names();
        assert_eq!(names[0], "", "the default first");
        assert!(names.iter().any(|n| n == "sonnet"));
        assert_eq!(chat.model_index(), 0);
        assert_eq!(chat.cli_model(), None);

        let sonnet = names.iter().position(|n| n == "sonnet").unwrap();
        chat.set_model(sonnet);
        assert_eq!(chat.cli_model(), Some("sonnet"));
        assert_eq!(chat.model_index(), sonnet);

        chat.set_model_name("  claude-exp-1  ");
        assert_eq!(chat.cli_model(), Some("claude-exp-1"));
        assert_eq!(
            chat.model_names().last().map(String::as_str),
            Some("claude-exp-1")
        );
        assert_eq!(chat.model_index(), chat.model_names().len() - 1);

        // Another assistant has its own; coming back finds this one's.
        // Gemini lists none of its own: a name is typed.
        chat.set_provider(Provider::Gemini);
        assert_eq!(chat.cli_model(), None);
        assert_eq!(chat.model_names(), [""]);
        chat.set_model_name("gemini-3-pro");
        assert_eq!(chat.model_names(), ["", "gemini-3-pro"]);
        chat.set_provider(Provider::Claude);
        assert_eq!(chat.cli_model(), Some("claude-exp-1"));

        chat.set_model(0);
        assert_eq!(chat.cli_model(), None);
        assert_eq!(Provider::Claude.saved_model(), None);
        chat.set_provider(Provider::Gemini);
        chat.set_model(0);
        assert_eq!(Provider::Gemini.saved_model(), None);
    }

    /// An effort is one of the assistant's own, its default first; picked,
    /// it is kept for that assistant alone, beside its model. An assistant
    /// whose program takes none offers none.
    #[test]
    fn an_effort_is_picked_and_kept_for_its_assistant() {
        let _turn = CHOICES.lock();
        let mut chat = Chat::new(|| {});
        chat.set_provider(Provider::ChatGpt);
        chat.set_effort(0);
        assert_eq!(chat.effort_names(), ["", "low", "medium", "high"]);
        assert_eq!((chat.effort(), chat.effort_index()), (None, 0));
        chat.set_effort(3);
        assert_eq!((chat.effort(), chat.effort_index()), (Some("high"), 3));
        // Out of the list: nothing changes.
        chat.set_effort(9);
        assert_eq!(chat.effort(), Some("high"));

        chat.set_effort(0);
        assert_eq!(chat.effort(), None);

        // Another assistant has its own list, and its own pick.
        chat.set_provider(Provider::Gemini);
        assert_eq!(chat.effort_names().len(), 6);
        chat.set_effort(0);
        assert_eq!(chat.effort(), None);

        // Kept on a line of its own beside the assistant's model, which it
        // does not disturb. (By the text: the file is every test's.)
        let text = with_saved_model(
            "codex = gpt-5
",
            "codex.effort",
            Some("high"),
        );
        assert_eq!(
            saved_model_in(&text, "codex.effort").as_deref(),
            Some("high")
        );
        assert_eq!(saved_model_in(&text, "codex").as_deref(), Some("gpt-5"));
        let text = with_saved_model(&text, "codex.effort", None);
        assert_eq!(saved_model_in(&text, "codex.effort"), None);
        assert_eq!(saved_model_in(&text, "codex").as_deref(), Some("gpt-5"));

        // A saved word the program no longer takes is not passed on.
        let text = with_saved_model("", "codex.effort", Some("ludicrous"));
        assert_eq!(
            saved_model_in(&text, "codex.effort")
                .filter(|e| Provider::ChatGpt.efforts().contains(&e.as_str())),
            None
        );
    }

    /// Antigravity's stream: its conversation, its answer in pieces (not
    /// said again at the end), a tool and its failure, what it took, and
    /// an end that failed saying why.
    #[test]
    fn antigravitys_stream_is_read_as_documented() {
        let lines = [
            r#"{"event":"init","conversation_id":"c-1","init":{"cwd":"x","tools":[],"permission_mode":"request-review"}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c-1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"Made "}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c-1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"a cube."}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c-1","step_index":2,"state":"DONE","step_type":"tool","tool_name":"mcp_kreate_run_script","tool_info":{"name":"mcp__kreate__run_script","parameters":{"script":"kreate.ops.object.add_primitive()"},"output":"ok"}}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c-1","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"Made a cube."}}"#,
            r#"{"event":"result","result":{"conversation_id":"c-1","status":"SUCCESS","response":"Made a cube.","usage":{"input_tokens":100,"output_tokens":20,"thinking_tokens":5,"cache_read_tokens":50}}}"#,
        ];
        let events: Vec<Event> = lines.iter().flat_map(|l| parse_agy_line(l)).collect();
        assert_eq!(
            events,
            vec![
                Event::Session("c-1".into()),
                Event::TextPart("Made ".into()),
                Event::TextPart("a cube.".into()),
                Event::Tool {
                    name: "run_script".into(),
                    detail: "kreate.ops.object.add_primitive()".into(),
                },
                Event::Session("c-1".into()),
                Event::Usage {
                    input: 150,
                    output: 25,
                    cost: None,
                },
                Event::Done(None),
            ]
        );
        // An answer that came whole, at the end only, is said; a failure
        // says why.
        parse_agy_line(r#"{"event":"init","conversation_id":"c-2"}"#);
        let end = parse_agy_line(
            r#"{"event":"result","result":{"status":"ERROR","response":"","error":{"message":"authentication required"}}}"#,
        );
        assert_eq!(
            end,
            vec![Event::Done(Some("authentication required".into()))]
        );
        parse_agy_line(r#"{"event":"init","conversation_id":"c-3"}"#);
        let whole = parse_agy_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Hello."}}"#,
        );
        assert_eq!(whole, vec![Event::Text("Hello.".into()), Event::Done(None)]);
    }

    /// What a turn took is said once, before its end, where the program
    /// counts it: the tokens kept from before among those read, and the
    /// cost only where there is one.
    #[test]
    fn a_turn_says_what_it_took() {
        let claude = parse_line(
            r#"{"type":"result","subtype":"success","is_error":false,"session_id":"abc","total_cost_usd":0.0421,"usage":{"input_tokens":12,"cache_read_input_tokens":3000,"cache_creation_input_tokens":88,"output_tokens":240}}"#,
        );
        assert_eq!(
            claude,
            vec![
                Event::Session("abc".into()),
                Event::Usage {
                    input: 3100,
                    output: 240,
                    cost: Some(0.0421),
                },
                Event::Done(None),
            ]
        );
        let codex = parse_codex_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":900,"cached_input_tokens":800,"output_tokens":50}}"#,
        );
        assert_eq!(
            codex,
            vec![
                Event::Usage {
                    input: 900,
                    output: 50,
                    cost: None,
                },
                Event::Done(None),
            ]
        );
        // Nothing counted, nothing said.
        assert_eq!(
            parse_gemini_line(r#"{"type":"result","status":"success","stats":{}}"#),
            vec![Event::Done(None)]
        );
    }

    #[test]
    fn a_message_of_several_lines_reaches_a_batch_file_on_one() {
        let words = "make a cup\r\nwith a handle\n";
        assert_eq!(
            as_argument(words, Path::new("gemini.cmd")),
            "make a cup with a handle"
        );
        assert_eq!(as_argument(words, Path::new("agy.exe")), words);
    }

    #[test]
    fn exaone_provider_config_and_key_account_check() {
        let _turn = CHOICES.lock();
        crate::prefs::keep_to_a_test_folder();
        assert_eq!(Provider::Exaone.name(), "EXAONE");
        assert_eq!(
            Provider::Exaone.service(),
            Some(crate::ai_keys::Service::Exaone)
        );
        assert_eq!(Provider::Exaone.suggested_models(), &["k-exaone_v2.5"]);
        assert_eq!(Provider::Exaone.efforts(), &["low", "high", "max"]);

        crate::ai_keys::save(crate::ai_keys::Service::Exaone, "").unwrap();
        if std::env::var_os("EXAONE_API_KEY").is_none() {
            assert!(matches!(
                ask_account(Provider::Exaone),
                Account::Unavailable(ref msg) if msg.contains("docs.exaone.ai")
            ));
        }

        crate::ai_keys::save(
            crate::ai_keys::Service::Exaone,
            "exaone-test-key-0123456789EXAO",
        )
        .unwrap();
        assert_eq!(
            ask_account(Provider::Exaone),
            Account::SignedIn {
                email: "API key …EXAO".into(),
                organisation: None,
                plan: None,
            }
        );
        crate::ai_keys::save(crate::ai_keys::Service::Exaone, "").unwrap();
    }
}
