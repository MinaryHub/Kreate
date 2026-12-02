//! The assistants' API keys, for whoever would rather pay by the call than
//! sign the assistant's program in to an account: Anthropic's for Claude,
//! Google's for Gemini, OpenAI's for ChatGPT.
//!
//! Each is kept in the settings folder, `ai-keys/<assistant>`, readable only
//! by the user (0600, in a folder that is 0700), and never shown again
//! whole — the panel says which ones are held by their last four characters.
//! It reaches the assistant's program in the environment variable that
//! program reads, when Kreate starts it for a message (see
//! `crate::claude`); a program started from a Finder window never sees the
//! shell's own variables, which is why the keys are kept here at all.

use std::path::PathBuf;

/// An assistant that takes a key: the name of the file it is kept in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Anthropic,
    Google,
    OpenAi,
    Exaone,
}

impl Service {
    pub const ALL: [Service; 4] = [
        Service::Anthropic,
        Service::Google,
        Service::OpenAi,
        Service::Exaone,
    ];

    fn file(self) -> &'static str {
        match self {
            Service::Anthropic => "anthropic",
            Service::Google => "gemini",
            Service::OpenAi => "openai",
            Service::Exaone => "exaone",
        }
    }

    /// Who the key is from and what it is for, as the panel names it.
    pub fn label(self) -> &'static str {
        match self {
            Service::Anthropic => "Claude (Anthropic)",
            Service::Google => "Gemini (Google)",
            Service::OpenAi => "ChatGPT (OpenAI)",
            Service::Exaone => "EXAONE (LG AI Research)",
        }
    }

    /// Where a key is made.
    pub fn console(self) -> &'static str {
        match self {
            Service::Anthropic => "https://console.anthropic.com/settings/keys",
            Service::Google => "https://aistudio.google.com/apikey",
            Service::OpenAi => "https://platform.openai.com/api-keys",
            Service::Exaone => "https://docs.exaone.ai",
        }
    }

    /// The environment variables the assistant's program reads it from.
    /// Codex has read both, in its different versions.
    pub fn variables(self) -> &'static [&'static str] {
        match self {
            Service::Anthropic => &["ANTHROPIC_API_KEY"],
            Service::Google => &["GEMINI_API_KEY"],
            Service::OpenAi => &["OPENAI_API_KEY", "CODEX_API_KEY"],
            Service::Exaone => &["EXAONE_API_KEY"],
        }
    }

    /// Default HTTPS API base URL for direct API calls.
    pub fn default_base_url(self) -> &'static str {
        match self {
            Service::Anthropic => "https://api.anthropic.com",
            Service::Google => "https://generativelanguage.googleapis.com",
            Service::OpenAi => "https://api.openai.com/v1",
            Service::Exaone => "https://api.exaone.ai/v1",
        }
    }

    /// Whether this service requires an API key directly (no CLI login fallback).
    pub fn is_key_only(self) -> bool {
        self == Service::Exaone
    }
}

fn path(service: Service) -> Option<PathBuf> {
    crate::prefs::config_dir().map(|d| d.join("ai-keys").join(service.file()))
}

fn url_path(service: Service) -> Option<PathBuf> {
    crate::prefs::config_dir().map(|d| d.join("ai-keys").join(format!("{}.url", service.file())))
}

/// Optional custom Base URL saved for `service` in Kreate's settings folder.
pub fn base_url(service: Service) -> Option<String> {
    let url = std::fs::read_to_string(url_path(service)?).ok()?;
    let url = url.trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// Saves a custom Base URL for `service`, or clears it back to default when empty.
pub fn save_base_url(service: Service, url: &str) -> Result<(), String> {
    let path = url_path(service).ok_or("no settings folder")?;
    let url = url.trim();
    if url.is_empty() {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => return Ok(()),
        }
    }
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(char::is_whitespace)
    {
        return Err("Base URL must start with http:// or https://".into());
    }
    let dir = path.parent().ok_or("no settings folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(&path, url).map_err(|e| e.to_string())
}

/// The key held for `service`, if one is.
pub fn key(service: Service) -> Option<String> {
    let key = std::fs::read_to_string(path(service)?).ok()?;
    let key = key.trim().to_string();
    (!key.is_empty()).then_some(key)
}

/// The held key's last four characters, for the panel to say which it is.
pub fn tail(service: Service) -> Option<String> {
    let key = key(service)?;
    let chars: Vec<char> = key.chars().collect();
    Some(chars[chars.len().saturating_sub(4)..].iter().collect())
}

/// Keeps `key` for `service`, or forgets the one held when `key` is empty.
pub fn save(service: Service, key: &str) -> Result<(), String> {
    let path = path(service).ok_or("no settings folder")?;
    let key = key.trim();
    if key.is_empty() {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => return Ok(()),
        }
    }
    // A key is one word of printable characters: what was pasted with a
    // space or a line in it is something else.
    if key.len() < 16 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err("that does not look like an API key".into());
    }
    let dir = path.parent().ok_or("no settings folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        // Created 0600, so it is never readable by others even for a moment.
        let _ = std::fs::remove_file(&path);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        let mut file = options.open(&path).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, key.as_bytes()).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&path, key).map_err(|e| e.to_string())?;
    Ok(())
}

/// The variables to start the program for `service` with, when a key is
/// held.
pub fn environment(service: Service) -> Vec<(&'static str, String)> {
    match key(service) {
        Some(k) => service
            .variables()
            .iter()
            .map(|v| (*v, k.clone()))
            .collect(),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kept, said by its tail, private to the user, handed on in the
    /// program's variables; forgotten when saved empty. Nothing that is not
    /// a key is kept.
    #[test]
    fn a_key_is_kept_privately_and_forgotten() {
        crate::prefs::keep_to_a_test_folder();
        let s = Service::OpenAi;
        save(s, "").unwrap();
        assert_eq!(key(s), None);
        assert!(save(s, "not a key").is_err());
        assert!(save(s, "short").is_err());
        save(s, "  sk-test-0123456789abcdWXYZ\n").unwrap();
        assert_eq!(key(s).as_deref(), Some("sk-test-0123456789abcdWXYZ"));
        assert_eq!(tail(s).as_deref(), Some("WXYZ"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(s).unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let env = environment(s);
        assert_eq!(env.len(), 2);
        assert!(env.iter().all(|(_, v)| v == "sk-test-0123456789abcdWXYZ"));
        save(s, "").unwrap();
        assert_eq!(key(s), None);
        assert!(environment(s).is_empty());

        // Custom Base URL validation and round-trip.
        save_base_url(Service::Exaone, "").unwrap();
        assert_eq!(base_url(Service::Exaone), None);
        assert!(save_base_url(Service::Exaone, "not-a-url").is_err());
        assert!(save_base_url(Service::Exaone, "https://api.exaone.ai /v1").is_err());
        save_base_url(Service::Exaone, "https://proxy.example.com/v1").unwrap();
        assert_eq!(
            base_url(Service::Exaone).as_deref(),
            Some("https://proxy.example.com/v1")
        );
        save_base_url(Service::Exaone, "").unwrap();
        assert_eq!(base_url(Service::Exaone), None);
    }
}
