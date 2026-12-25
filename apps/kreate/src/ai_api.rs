//! The assistants straight from their services, over HTTPS: Claude from
//! Anthropic, ChatGPT from OpenAI, Gemini from Google, EXAONE from LG AI
//! Research, wherever an API key is at hand. No program of theirs has to be
//! installed: Kreate holds the conversation itself ([`crate::talk`]).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::ai_keys::{self, Service as Keys};
use crate::attach::Said;
use crate::claude::{Event, Provider};
use crate::talk::{self, Ear, Service, Tool};

mod claude;
mod completions;
mod gemini;
mod openai;
#[cfg(test)]
mod tests;

/// The most EXAONE is let write in one answer; it has to be told.
const EXAONE_MOST: u32 = 16_384;

/// The API key for `provider`: the one kept in Kreate, or else one in the
/// environment (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`,
/// `EXAONE_API_KEY`).
pub fn api_key_for(provider: Provider) -> Option<String> {
    let service = provider.service()?;
    let given = |name: &&str| std::env::var(name).ok();
    let kept = ai_keys::key(service);
    let key = kept.or_else(|| service.variables().iter().find_map(given))?;
    Some(key.trim().to_string()).filter(|key| !key.is_empty())
}

/// Where `service` is asked: the address set in Kreate, or in `variable`, or
/// its own.
fn base_url(service: Keys, variable: &str) -> String {
    let given = std::env::var(variable).ok();
    let given = given.map(|url| url.trim().to_string());
    ai_keys::base_url(service)
        .or(given.filter(|url| !url.is_empty()))
        .unwrap_or_else(|| service.default_base_url().to_string())
}

/// Where ChatGPT is asked.
fn openai_url() -> String {
    base_url(Keys::OpenAi, "OPENAI_BASE_URL")
}

/// Whether `provider`, asked straight from its service, reads PDFs.
pub fn reads_pdfs(provider: Provider) -> bool {
    match provider {
        Provider::Claude | Provider::Gemini => true,
        Provider::ChatGpt => openai::OpenAi::is_at(&openai_url()),
        Provider::Exaone | Provider::Ollama => false,
    }
}

/// The model's name as the service knows it: the one `asked` for, or the
/// provider's everyday one.
pub fn default_model(provider: Provider, asked: Option<&str>) -> String {
    let asked = asked.map(str::trim).unwrap_or("");
    let name = match (provider, asked) {
        // Claude Code's short names, which follow the newest of each.
        (Provider::Claude, "fable") => "claude-fable-5-2",
        (Provider::Claude, "opus") => "claude-opus-5-5",
        (Provider::Claude, "" | "sonnet") => "claude-sonnet-5-5",
        (Provider::Claude, "haiku") => "claude-haiku-5-5",
        (Provider::ChatGpt, "") => "gpt-6.2-sol",
        // Google's own name for the newest of its quick ones.
        (Provider::Gemini, "") => "gemini-flash-latest",
        (Provider::Exaone, name) => {
            // The ways K-EXAONE 2.5 is commonly written.
            let plain = name.to_ascii_lowercase().replace('_', "-");
            match plain.as_str() {
                "" | "exaone" | "k-exaone" | "k-exaone-2.5" | "k-exaone-v2.5" => "k-exaone_v2.5",
                _ => name,
            }
        }
        (_, name) => name,
    };
    name.to_string()
}

/// One message to be answered.
pub struct Asking {
    pub provider: Provider,
    pub key: String,
    /// As [`default_model`] gives it.
    pub model: String,
    pub effort: Option<String>,
    /// What the assistant is told of where it is.
    pub system: String,
    pub connector: PathBuf,
}

/// Answers `said` straight from the service; runs on a thread of its own and
/// ends with [`Event::Done`]. `talk` is the conversation so far, and grows.
pub fn turn(
    asking: Asking,
    talk: Arc<Mutex<Vec<Value>>>,
    said: Said,
    ear: Arc<Ear>,
    say: &dyn Fn(Event),
) {
    let connector = asking.connector.clone();
    let service = move |told: String, tools: &[Tool]| service(asking, told, tools);
    talk::hold(&connector, service, &talk, &said, &ear, say);
}

/// The service a message is answered by, with what the connector `told` of
/// itself added to what the assistant is told.
fn service(asking: Asking, told: String, tools: &[Tool]) -> Box<dyn Service> {
    let Asking {
        provider,
        key,
        model,
        effort,
        system,
        ..
    } = asking;
    let system = format!("{system}\n\n{told}").trim().to_string();
    let effort = effort.filter(|e| !e.trim().is_empty());
    let completions = |name, base: String, most, sees| completions::Completions {
        name,
        url: completions::url(&base),
        key: key.clone(),
        model: model.clone(),
        effort: effort.clone(),
        most,
        system: system.clone(),
        tools: completions::functions(tools),
        sees,
    };
    match provider {
        Provider::Claude => {
            let base = base_url(Keys::Anthropic, "ANTHROPIC_BASE_URL");
            Box::new(claude::Claude::new(
                &base, key, model, effort, system, tools,
            ))
        }
        Provider::Gemini => {
            let base = base_url(Keys::Google, "GEMINI_BASE_URL");
            Box::new(gemini::Gemini::new(
                &base, key, model, effort, system, tools,
            ))
        }
        Provider::ChatGpt => {
            let base = openai_url();
            if openai::OpenAi::is_at(&base) {
                return Box::new(openai::OpenAi::new(
                    &base, key, model, effort, system, tools,
                ));
            }
            Box::new(completions("ChatGPT", base, None, true))
        }
        // Ollama has a service of its own; it holds no key and never comes
        // here.
        Provider::Exaone | Provider::Ollama => {
            let base = base_url(Keys::Exaone, "EXAONE_BASE_URL");
            Box::new(completions("EXAONE", base, Some(EXAONE_MOST), false))
        }
    }
}
