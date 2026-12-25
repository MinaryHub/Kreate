//! What an assistant wants to do, while the person wants to be asked first.
//!
//! With "Ask before the assistant changes anything" on, a script is tried,
//! undone, and shown by what it would change: that part is `App::bridge_run`'s.
//! What is no script cannot be tried — a file or an asset to add, steps to
//! undo, a document to open or to save, a file to write — and is shown by what
//! it is. All of it waits in the card over the chat, and is done in the order
//! it was asked for when Apply is pressed.
//!
//! What only reads, or moves nothing but the view and the clock, is not asked
//! about.

use super::*;
use kreate::generate::Request as Wanted;
use kreate::shell::{AiCall, AiPending};
use serde_json::{json, Value};
use std::path::Path;

/// The most calls that wait together: more than anybody reads before saying
/// yes to them.
const MOST_WAITING: usize = 20;

impl App {
    /// An assistant's call kept back for the person's yes, and what it is
    /// answered meanwhile. `None` for one to be answered at once: every one
    /// while they have not asked to be asked, and one that changes nothing
    /// always.
    pub(super) fn held_for_approval(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, String>> {
        if !self.ui.chat_approve {
            return None;
        }
        let says = match self.asked_first(method, params) {
            Ok(says) => says?,
            Err(why) => return Some(Err(why)),
        };
        let waiting = self.ui.ai_pending.get_or_insert_with(AiPending::default);
        if waiting.calls.len() >= MOST_WAITING {
            return Some(Err(format!(
                "{MOST_WAITING} things wait for the person's yes already: wait until they have decided"
            )));
        }
        waiting.calls.push(AiCall {
            method: method.to_string(),
            params: params.clone(),
            says,
        });
        self.redraw.set(RedrawReason::UI);
        Some(Ok(json!({
            "pending_approval": "the person asked to approve each change: this is shown to them with Apply and Discard, and nothing is done until they apply it. Say briefly what you proposed and wait for them."
        })))
    }

    /// What a call would do, in a line in the person's language, when that is
    /// theirs to say yes to. An error is the call's own: what it names is not
    /// there, and there is nothing to ask about.
    fn asked_first(&self, method: &str, params: &Value) -> Result<Option<String>, String> {
        let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default();
        let (key, what) = match method {
            "import" => {
                let (path, _) = self.prepare_import(params)?;
                ("chat-call-import", path.display().to_string())
            }
            "add_asset" => {
                let asked = self.prepare_add_asset(params)?;
                let (source, kind) = (asked.source.tag(), asked.kind.tag());
                (
                    "chat-call-asset",
                    format!("{} ({source}, {kind})", asked.id),
                )
            }
            "generate" => {
                let what = match Self::prepare_generate(params)? {
                    Wanted::Text(words) => words,
                    Wanted::Image(path) => path.display().to_string(),
                };
                ("chat-call-generate", what)
            }
            "open" => {
                let path = text("path");
                if path.is_empty() {
                    return Err("`path` is required".into());
                }
                if !Path::new(path).is_file() {
                    return Err(format!("there is no file {path}"));
                }
                ("chat-call-open", path.to_string())
            }
            "save" => {
                let path = self.path_to_save(params)?;
                let another = self.file.path() != Some(&*path) && path.exists();
                let key = match another {
                    true => "chat-call-save-over",
                    false => "chat-call-save",
                };
                (key, path.display().to_string())
            }
            "export" => {
                let path = text("path");
                if path.is_empty() {
                    return Err("`path` is required".into());
                }
                let key = match Path::new(path).exists() {
                    true => "chat-call-export-over",
                    false => "chat-call-export",
                };
                (key, path.to_string())
            }
            "undo" if self.history.can_undo() => {
                ("chat-call-undo", connector::steps_of(params).to_string())
            }
            "redo" if self.history.can_redo() => {
                ("chat-call-redo", connector::steps_of(params).to_string())
            }
            // The clock moved or let run changes nothing that is kept.
            "timeline" => match self.strip_asked(params)? {
                Some((_, strip)) => {
                    let key = match strip.mute {
                        true => "chat-call-strip-off",
                        false => "chat-call-strip-on",
                    };
                    (key, format!("{} ({})", text("object"), strip.index))
                }
                None => return Ok(None),
            },
            "environment" => match connector::studio_asked(params)? {
                Some(room) => ("chat-call-environment", room.name().to_string()),
                None => return Ok(None),
            },
            // As pressing its key is, whatever that does.
            "action" => ("chat-call-action", text("id").to_string()),
            _ => return Ok(None),
        };
        Ok(Some(self.ui.catalog.format(
            key,
            kreate_i18n::TextKind::Ui,
            &[("what", &shown(&what))],
        )))
    }

    /// Whether an assistant may write `path` now, for the calls that need an
    /// answer and so cannot wait for a yes: a picture, another program's
    /// export. Not over a file that was there before while the person wants to
    /// be asked; one it made itself here it may make again.
    pub(super) fn may_write(&mut self, path: &Path) -> Result<(), String> {
        if self.ui.chat_approve && !self.ai_files.contains(path) && path.exists() {
            return Err(format!(
                "{} is there already, and the person asked to approve each change: give a name that is not taken",
                path.display()
            ));
        }
        self.ai_files.insert(path.to_path_buf());
        Ok(())
    }

    /// The assistant's change waiting in the chat: syncs live 3D Before/After
    /// viewport preview, and applies or discards the proposal when decided.
    pub(super) fn settle_ai_pending(&mut self) {
        if self.ui.ai_pending_decision.is_none() {
            let want = self.ui.ai_pending.as_ref().is_some_and(|p| p.previewing);
            if want != self.ai_preview_shown() {
                if want {
                    self.show_ai_preview();
                } else {
                    self.leave_ai_preview();
                }
            }
            return;
        }
        let Some(apply) = self.ui.ai_pending_decision.take() else {
            return;
        };
        self.leave_ai_preview();
        self.ai_preview_docs = None;
        let Some(pending) = self.ui.ai_pending.take() else {
            return;
        };
        let (text, told) = match apply.then(|| self.done_as_approved(&pending)) {
            Some(Ok(())) => (
                self.ui.catalog.get("chat-applied"),
                "applied by the person".to_string(),
            ),
            Some(Err(why)) => {
                let told = format!("applied by the person, but it failed: {why}");
                (why, told)
            }
            None => (
                self.ui.catalog.get("chat-discarded"),
                "discarded by the person".to_string(),
            ),
        };
        self.ai_arrived.push(json!({ "your_proposal": told }));
        self.note_in_chat(text);
        self.redraw.set(RedrawReason::SCENE_CHANGED);
    }

    /// Does what waited, in the order it was asked for. Stops at the first of
    /// it that fails, and says why.
    fn done_as_approved(&mut self, pending: &AiPending) -> Result<(), String> {
        let (before, after) = pending
            .calls
            .split_at(pending.before_script.min(pending.calls.len()));
        for call in before {
            self.call_approved(call)?;
        }
        if pending.has_script() {
            let out = self.bridge_call(
                "run",
                &json!({
                    "script": pending.script,
                    "atomic": pending.atomic,
                    "approved": true,
                }),
            )?;
            // The scene may have moved on since it was tried: what failed is
            // said, not covered with "applied".
            let lines = out["lines"].as_array();
            if let Some(line) = lines.and_then(|l| l.iter().find(|l| l["ok"] == false)) {
                return Err(line["error"].as_str().unwrap_or_default().to_string());
            }
        }
        for call in after {
            self.call_approved(call)?;
        }
        Ok(())
    }

    fn call_approved(&mut self, call: &AiCall) -> Result<(), String> {
        let (method, params) = (call.method.as_str(), &call.params);
        match method {
            // Read on a thread of its own, as a file is that the person adds.
            "import" => {
                let (path, wish) = self.prepare_import(params)?;
                self.read_in_background(&path, false, vec![wish]);
            }
            "add_asset" => {
                let asked = self.prepare_add_asset(params)?;
                self.look_up_asset(asked, None);
            }
            // Work that is not saved is asked about as it is for File > Open.
            "open" => {
                if !self.confirm_discarding_changes("unsaved-what-open") {
                    return Err(self.ui.catalog.get("chat-discarded"));
                }
                let mut params = params.clone();
                params["discard_unsaved"] = json!(true);
                self.bridge_call(method, &params)?;
            }
            _ => {
                self.bridge_call(method, params)?;
            }
        }
        Ok(())
    }

    /// A line in the chat that nobody said.
    pub(super) fn note_in_chat(&mut self, text: String) {
        self.ui.chat_log.push(kreate_ui::chat::ChatMessage {
            role: kreate_ui::chat::ChatRole::Note,
            text,
        });
    }
}

/// A path, a name or somebody's words as they go into a line of the card. Of a
/// long one both ends: a path says the most with its last part, and where it
/// is with its first.
fn shown(text: &str) -> String {
    const HEAD: usize = 120;
    const TAIL: usize = 80;
    let plain = |c: char| if c.is_control() { ' ' } else { c };
    let letters = text.chars().count();
    if letters <= HEAD + TAIL {
        return text.chars().map(plain).collect();
    }
    let head: String = text.chars().take(HEAD).map(plain).collect();
    let tail: String = text.chars().skip(letters - TAIL).map(plain).collect();
    format!("{head} … {tail}")
}

#[cfg(test)]
mod tests;
