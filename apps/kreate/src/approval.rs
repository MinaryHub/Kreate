//! What an assistant wants to do, while the person wants to be asked first.
//!
//! With "Ask before the assistant changes anything" on, a script is tried,
//! undone, and shown by what it would change: that part is `App::bridge_run`'s.
//! What is no script cannot be tried — a file or an asset to add, steps to
//! undo, a document to open or to save, a file to write — and is shown by what
//! it is. All of it waits in the card over the chat, and is done in the order
//! it was asked for when Apply is pressed. What is done then is what was shown:
//! no file is written over that the card did not tell of, and no step is undone
//! that was taken since.
//!
//! What only reads, or moves nothing but the view and the clock, is not asked
//! about.

use super::*;
use kreate::generate::Request as Wanted;
use kreate::shell::{AiCall, AiPending};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The most calls that wait together: more than anybody reads before saying
/// yes to them.
const MOST_WAITING: usize = 20;

/// The formats an export puts files beside in: pictures, meshes, materials.
const IN_PARTS: [&str; 5] = ["obj", "usd", "usda", "usdc", "urdf"];

/// A file as an assistant left it. One that is another by now was changed by
/// somebody, and is theirs.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Left {
    long: u64,
    at: Option<std::time::SystemTime>,
}

impl Left {
    fn of(path: &Path) -> Option<Self> {
        let file = std::fs::metadata(path).ok()?;
        Some(Self {
            long: file.len(),
            at: file.modified().ok(),
        })
    }
}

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
        let call = match self.asked_first(method, params) {
            Ok(call) => call?,
            Err(why) => return Some(Err(why)),
        };
        let waiting = self.ui.ai_pending.get_or_insert_with(AiPending::default);
        if waiting.calls.len() >= MOST_WAITING {
            return Some(Err(format!(
                "{MOST_WAITING} things wait for the person's yes already: wait until they have decided"
            )));
        }
        waiting.calls.push(call);
        self.redraw.set(RedrawReason::UI);
        Some(Ok(json!({
            "pending_approval": "the person asked to approve each change: this is shown to them with Apply and Discard, and nothing is done until they apply it. Say briefly what you proposed and wait for them."
        })))
    }

    /// A call as it waits, with what it would do in a line in the person's
    /// language, when that is theirs to say yes to. An error is the call's
    /// own: what it names is not there, and there is nothing to ask about.
    fn asked_first(&mut self, method: &str, params: &Value) -> Result<Option<AiCall>, String> {
        let params = &with_whole_path(params);
        let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default();
        let mut call = AiCall {
            method: method.to_string(),
            params: params.clone(),
            ..Default::default()
        };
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
                // The document's own file may be another by then.
                if let Some(path) = path.to_str() {
                    call.params["path"] = json!(path);
                }
                let what = path.display().to_string();
                if self.file.path() != Some(&*path) && path.exists() {
                    call.over.push(path);
                }
                let key = match call.over.is_empty() {
                    true => "chat-call-save",
                    false => "chat-call-save-over",
                };
                (key, what)
            }
            "export" => {
                let path = text("path");
                if path.is_empty() {
                    return Err("`path` is required".into());
                }
                call.over = self.export_goes_over(Path::new(path));
                let key = match call.over.as_slice() {
                    [] => "chat-call-export",
                    [one] if one == Path::new(path) => "chat-call-export-over",
                    _ => "chat-call-export-files",
                };
                (key, path.to_string())
            }
            "undo" | "redo" => {
                let steps = self.steps_meant(method, params);
                if steps.is_empty() {
                    return Ok(None);
                }
                // It would take back what comes before it, once that is done,
                // and not the steps there are to show.
                if self.ui.ai_pending.is_some() {
                    return Err("what you asked for before waits for the person's yes still, and this would take that back instead of what is there now: wait until they have decided. `steps` takes several at once".into());
                }
                call.asked_at = Some(self.history.state());
                let key = match method {
                    "undo" => "chat-call-undo",
                    _ => "chat-call-redo",
                };
                (key, format!("{} ({})", steps.len(), some_of(&steps, 4)))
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
        call.says = self.ui.catalog.format(
            key,
            kreate_i18n::TextKind::Ui,
            &[("what", &shown(&what)), ("files", &names_of(&call.over))],
        );
        Ok(Some(call))
    }

    /// The steps an `undo` or a `redo` call would take, by name, in the order
    /// it would take them.
    fn steps_meant(&self, method: &str, params: &Value) -> Vec<String> {
        let (all, here) = (self.history.entries(), self.history.cursor());
        let most = connector::steps_of(params) as usize;
        let name = |step: &kreate_ops::HistoryEntry| step.label.clone();
        match method {
            "undo" => all[..here].iter().rev().take(most).map(name).collect(),
            _ => all[here..].iter().take(most).map(name).collect(),
        }
    }

    /// The files that are there and an export to `path` would write over, as
    /// the scene is now.
    fn export_goes_over(&mut self, path: &Path) -> Vec<PathBuf> {
        let ending = path.extension().unwrap_or_default().to_string_lossy();
        let in_parts = IN_PARTS.iter().any(|e| ending.eq_ignore_ascii_case(e));
        // In a folder that is not there is nothing to write over.
        let there = |dir: &Path| dir.as_os_str().is_empty() || dir.is_dir();
        let mut files = vec![path.to_path_buf()];
        if in_parts && path.parent().is_some_and(there) {
            let metres = self.doc.design.length_unit.metres();
            if let Ok(made) = self.make_export(path, false, metres) {
                files = made.files(path);
            }
        }
        files.retain(|file| file.exists());
        files
    }

    /// Whether an assistant may write `path` now, for the calls that need an
    /// answer and so cannot wait for a yes: a picture, another program's
    /// export. Not over a file of the person's while they want to be asked;
    /// one it made itself here it may make again.
    pub(super) fn may_write(&self, path: &Path) -> Result<(), String> {
        if self.ui.chat_approve && path.exists() && !self.is_the_assistants(path) {
            return Err(format!(
                "{} is there already, and the person asked to approve each change: give a name that is not taken",
                path.display()
            ));
        }
        Ok(())
    }

    /// Notes that an assistant's call has written `path`.
    pub(super) fn wrote(&mut self, path: &Path) {
        if let Some(left) = Left::of(path) {
            self.ai_files.insert(path.to_path_buf(), left);
        }
    }

    /// Whether the file at `path` is one an assistant made here, and as it
    /// made it.
    fn is_the_assistants(&self, path: &Path) -> bool {
        let left = self.ai_files.get(path);
        left.is_some() && left == Left::of(path).as_ref()
    }

    /// An export that is answered at once: see [`App::may_write`]. The files
    /// that go beside it are written over no more than it is.
    pub(super) fn export_unasked(
        &mut self,
        path: &Path,
        selected_only: bool,
    ) -> Result<String, String> {
        let metres = self.doc.design.length_unit.metres();
        let made = self.make_export(path, selected_only, metres);
        let files = made.as_ref().map_or(Vec::new(), |made| made.files(path));
        for file in &files {
            self.may_write(file)?;
        }
        let said = self.write_export(path, made)?;
        for file in &files {
            self.wrote(file);
        }
        Ok(said)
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
        self.steps_are_as_shown(pending)?;
        // What this writes it may write again: two stages in one folder have
        // the same pictures beside them.
        let mut written = Vec::new();
        let (before, after) = pending
            .calls
            .split_at(pending.before_script.min(pending.calls.len()));
        for call in before {
            self.call_approved(call, &mut written)?;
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
            self.call_approved(call, &mut written)?;
        }
        Ok(())
    }

    /// Whether what waits to be undone and done again is what it was when it
    /// was shown. The person goes on working meanwhile, and it would be their
    /// own last steps that were taken back.
    fn steps_are_as_shown(&mut self, pending: &AiPending) -> Result<(), String> {
        for call in &pending.calls {
            let Some(then) = call.asked_at else {
                continue;
            };
            let now = self.history.state();
            let stands = !now.is_past(then) && !then.is_past(now);
            let again = self.asked_first(&call.method, &call.params);
            if !stands || !matches!(again, Ok(Some(again)) if again.says == call.says) {
                return Err(self.ui.catalog.get("chat-undo-late"));
            }
        }
        Ok(())
    }

    /// That no file of `files` is written over that the person was not told
    /// of, or that was not made since for the same yes.
    fn only_as_told(
        &self,
        files: &[PathBuf],
        call: &AiCall,
        written: &[PathBuf],
    ) -> Result<(), String> {
        let known = |file: &PathBuf| {
            call.over.contains(file) || written.contains(file) || self.is_the_assistants(file)
        };
        let new = files.iter().filter(|file| file.exists() && !known(file));
        let new: Vec<PathBuf> = new.cloned().collect();
        match new.is_empty() {
            true => Ok(()),
            false => Err(self.ui.catalog.format(
                "chat-not-told",
                kreate_i18n::TextKind::Ui,
                &[("files", &names_of(&new))],
            )),
        }
    }

    fn call_approved(&mut self, call: &AiCall, written: &mut Vec<PathBuf>) -> Result<(), String> {
        let (method, params) = (call.method.as_str(), &call.params);
        match method {
            "save" => {
                let path = self.path_to_save(params)?;
                if self.file.path() != Some(&*path) {
                    self.only_as_told(std::slice::from_ref(&path), call, written)?;
                }
                self.save_to(path.clone())?;
                written.push(path);
            }
            "export" => {
                let path = params["path"].as_str().unwrap_or_default();
                let (path, metres) = (Path::new(path), self.doc.design.length_unit.metres());
                let made = self.make_export(path, false, metres);
                let files = made.as_ref().map_or(Vec::new(), |made| made.files(path));
                self.only_as_told(&files, call, written)?;
                self.write_export(path, made)?;
                written.extend(files);
            }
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

/// What a call was asked with, and its path in whole: from a short one nobody
/// sees where the file is.
fn with_whole_path(params: &Value) -> Value {
    let mut params = match params.is_object() {
        true => params.clone(),
        false => json!({}),
    };
    let path = params["path"].as_str().filter(|path| !path.is_empty());
    let whole = path.and_then(|path| std::path::absolute(path).ok());
    if let Some(whole) = whole.as_deref().and_then(Path::to_str) {
        params["path"] = json!(whole);
    }
    params
}

/// The first of many names, and how many more there are.
pub(super) fn some_of(names: &[String], most: usize) -> String {
    let mut said = names[..names.len().min(most)].join(", ");
    if names.len() > most {
        said.push_str(&format!(" +{}", names.len() - most));
    }
    said
}

/// Files by their names, as they go into a line of the card.
fn names_of(files: &[PathBuf]) -> String {
    let name = |file: &PathBuf| shown(&file.file_name().unwrap_or_default().to_string_lossy());
    let names: Vec<String> = files.iter().map(name).collect();
    some_of(&names, 4)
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
