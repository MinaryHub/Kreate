//! What an assistant wants to do, while the person wants to be asked first.
//!
//! With "Ask before the assistant changes anything" on, a script is tried,
//! undone, and shown by what it would change. What is no script cannot be
//! tried — a file or an asset to add, steps to undo, a document to open or to
//! save, a file to write — and is shown by what it is. All of it waits in the
//! card over the chat, and is done in the order it was asked for when Apply is
//! pressed.
//!
//! What is done then is what was shown, though the person has gone on working.
//! What came of a script when it was tried is kept, and put in as it is. Only
//! if something has been done to the document since do its lines run again, and
//! if they come to something else by now, that is undone and shown in its turn.
//! No file is written over that the card did not tell of, and no step is undone
//! but the ones it named. And a yes is to what was on the card when it was
//! given, never to what an assistant has put there since.
//!
//! What only reads, or moves nothing but the view and the clock, is not asked
//! about.

use super::*;
use kreate::assets::Kind;
use kreate::generate::Request as Wanted;
use kreate::shell::{AiCall, AiPending};
use kreate_ops::program::Value as Called;
use kreate_ops::script::objects_called;
use kreate_ops::{EditSessions, HistoryEntry, HistoryState};
use kreate_reflect::DatablockKind;
use kreate_scene::{Object, ObjectData};
use scripting::{AsItWas, Before, Ran, Stay};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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

/// What lines of a script came to, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Outcome {
    /// Objects, and the materials and pictures that were made or read.
    added: Vec<String>,
    /// Objects.
    removed: Vec<String>,
    /// The objects that are otherwise than before in whatever they are made
    /// of: a place, a shape, a colour, a lamp's strength, a key.
    changed: Vec<String>,
    /// The kinds of steps that were taken, and the mode they ended in if that
    /// is another.
    steps: Vec<String>,
}

/// What came of lines that were tried, kept whole until the person has
/// decided: a yes is to this, and not to what the lines would do by then.
pub(super) struct Tried {
    outcome: Outcome,
    /// The steps they took, in a history of their own.
    steps: History,
    /// The document as they found it, and as they left it.
    on: Document,
    after: Document,
    /// And the mode.
    modes: (OpMode, OpMode),
    /// The document that is open, as it was when they had been undone.
    before: Document,
    /// Whether the viewport shows `after` in its place, and what was open in
    /// it for its mode meanwhile.
    shown: bool,
    edit: EditSessions,
}

impl Tried {
    pub fn new(
        outcome: Outcome,
        steps: History,
        [on, after]: [Document; 2],
        modes: (OpMode, OpMode),
        before: Document,
    ) -> Self {
        Self {
            outcome,
            steps,
            on,
            after,
            modes,
            before,
            shown: false,
            edit: EditSessions::default(),
        }
    }

    /// Whether the same lines, run on `was` by now, did the same again: what
    /// they came to by name, and all that they left in `now`.
    pub fn is_what_came(&self, outcome: &Outcome, was: &Document, now: &Document) -> bool {
        *outcome == self.outcome && Document::same_edit([was, now], [&self.on, &self.after])
    }

    /// Whether nothing has been done to the document since, so that this is
    /// what would come of the lines still.
    fn is_still(&self, app: &App) -> bool {
        app.op_ctx.mode == self.modes.0 && app.doc.is_still(&self.before)
    }
}

/// The document that is open: `shown` is, unless that is a proposal on show in
/// its place.
pub(super) fn what_is_open<'a>(shown: &'a Document, tried: Option<&'a Tried>) -> &'a Document {
    let over = tried.filter(|tried| tried.shown);
    over.map_or(shown, |tried| &tried.before)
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
        let mut waits = self.ui.ai_pending.clone().unwrap_or_default();
        if waits.calls.len() >= MOST_WAITING {
            return Some(Err(format!(
                "{MOST_WAITING} things wait for the person's yes already: wait until they have decided"
            )));
        }
        waits.calls.push(call);
        self.ask_the_person(waits);
        Some(Ok(json!({
            "pending_approval": "the person asked to approve each change: this is shown to them with Apply and Discard, and nothing is done until they apply it. Say briefly what you proposed and wait for them."
        })))
    }

    /// Puts what waits for a yes before the person. An answer to what was
    /// there before is none to this.
    fn ask_the_person(&mut self, waits: AiPending) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let serial = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        self.ui.ai_pending = Some(AiPending { serial, ..waits });
        self.redraw.set(RedrawReason::UI);
    }

    /// A call as it waits, with what it would do in a line in the person's
    /// language, when that is theirs to say yes to. An error is the call's
    /// own: what it names is not there, and there is nothing to ask about.
    fn asked_first(&mut self, method: &str, params: &Value) -> Result<Option<AiCall>, String> {
        let params = &with_whole_paths(params);
        let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default();
        let mut call = AiCall {
            method: method.to_string(),
            params: params.clone(),
            ..Default::default()
        };
        // What it is done to, where that is a list.
        let mut names = String::new();
        let (key, what) = match method {
            "import" => {
                let (path, _) = self.prepare_import(params)?;
                ("chat-call-import", path.display().to_string())
            }
            "add_asset" => {
                let asked = self.prepare_add_asset(params)?;
                let mut key = "chat-call-asset";
                if asked.kind == Kind::Material {
                    // Another object may be the active one by then, and more
                    // of them may be called as it was asked.
                    let onto = self.to_be_painted(&asked.wish.onto)?;
                    if onto.is_empty() {
                        return Err("a material goes on a mesh, and the person, who asked to approve each change, is told which: name it in `objects`".into());
                    }
                    call.params["objects"] = json!(onto);
                    key = "chat-call-asset-on";
                    names = some_of(&onto, 12);
                }
                let (source, kind) = (asked.source.tag(), asked.kind.tag());
                (key, format!("{} ({source}, {kind})", asked.id))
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
                kreate::formats::exported(&kreate::formats::ending_of(Path::new(path)))?;
                call.over = self.export_goes_over(Path::new(path));
                let key = match call.over.as_slice() {
                    [] => "chat-call-export",
                    [one] if one == Path::new(path) => "chat-call-export-over",
                    _ => "chat-call-export-files",
                };
                names = names_of(&call.over);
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
                let labels: Vec<String> = steps.iter().map(|s| s.label.clone()).collect();
                call.steps = steps.iter().map(|s| s.serial()).collect();
                let key = match method {
                    "undo" => "chat-call-undo",
                    _ => "chat-call-redo",
                };
                (key, format!("{} ({})", labels.len(), some_of(&labels, 4)))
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
            // It does what its key does by then, which nobody can be shown.
            "action" => {
                return Err("the person asked to approve each change, and what a command would do cannot be shown to them: use run, undo, redo, save, export or render".into());
            }
            _ => return Ok(None),
        };
        call.says = self.ui.catalog.format(
            key,
            kreate_i18n::TextKind::Ui,
            &[("what", &shown(&what)), ("names", &names)],
        );
        Ok(Some(call))
    }

    /// An assistant's lines while the person wants to be asked: tried, undone
    /// again, and shown to them with Apply and Discard. Lines that only look
    /// are answered at once.
    pub(super) fn propose(&mut self, script: String) -> Result<Value, String> {
        // After what waits already, unless that is a script: one of the two
        // was tried without what the other makes.
        let waits = self.ui.ai_pending.clone().unwrap_or_default();
        let instead = waits.has_script();
        if !instead && self.steps_are_as_shown(&waits).is_err() {
            return Err("the person has taken steps since you asked to undo or redo some, so that will not be done, and these lines come after it: wait until they have decided".into());
        }
        let calls = if instead { Vec::new() } else { waits.calls };
        if calls.iter().any(|call| call.method == "open") {
            return Err("the document you asked to open waits for the person's yes still, and these lines would be tried on the one that is open now: wait until they have decided".into());
        }
        let ran = self.try_lines(&script, &calls);
        let mut said = ran.said;
        // Nothing to approve in what does not run: it is the assistant's to
        // put right first.
        if ran.failed.is_some() {
            said["rolled_back"] = json!("a line failed, so what ran was undone, and nothing is shown to the person: put it right first");
            return Ok(said);
        }
        if let Some(said) = said.as_object_mut() {
            said.remove("rolled_back");
        }
        // It only looked: there is nothing to say yes to, and nothing was
        // undone.
        let Some(tried) = ran.tried else {
            return Ok(said);
        };
        let mut told = "the person asked to approve each change: these lines were tried and undone, and are shown to them with Apply and Discard. Nothing is made until they apply it. Say briefly what you proposed and wait for them.".to_string();
        if instead {
            told.push_str(
                " What you proposed before and they had not decided is not shown any more.",
            );
        }
        self.ask_the_person(AiPending {
            script,
            summary: self.in_words(&tried.outcome),
            before_script: calls.len(),
            calls,
            ..Default::default()
        });
        self.ai_tried = Some(tried);
        said["pending_approval"] = json!(told);
        Ok(said)
    }

    /// Lines run to see what comes of them once `calls`, which wait before
    /// them, are done: after the steps back or forward among those. All of it
    /// is put back.
    fn try_lines(&mut self, script: &str, calls: &[AiCall]) -> Ran {
        if calls.iter().all(|call| call.steps.is_empty()) {
            return self.run_lines(script, Stay::No);
        }
        let (was, stood) = (self.as_it_is(), self.history.cursor() as isize);
        for call in calls {
            for _ in &call.steps {
                match call.method.as_str() {
                    "undo" => self.undo(),
                    _ => self.redo(),
                }
            }
        }
        let moved = self.history.cursor() as isize - stood;
        let mut ran = self.run_lines(script, Stay::No);
        self.history.skip(-moved);
        self.put_back(was);
        if let Some(stopped) = &mut self.ai_stopped {
            stopped.starts_at(self.history.state());
        }
        if let Some(tried) = &mut ran.tried {
            tried.before = self.doc.clone();
        }
        ran
    }

    /// Tries the lines that wait again, on the document as it is by now, for
    /// the words and the picture they are shown by. Says whether there is
    /// anything to show.
    fn try_ai_pending(&mut self) -> bool {
        let Some(waits) = self.ui.ai_pending.clone() else {
            return false;
        };
        if !waits.has_script() || self.steps_are_as_shown(&waits).is_err() {
            return false;
        }
        let ran = self.try_lines(&waits.script, waits.split().0);
        let Some(tried) = ran.tried else {
            return false;
        };
        self.ask_the_person(AiPending {
            summary: self.in_words(&tried.outcome),
            ..waits
        });
        self.ai_tried = Some(tried);
        true
    }

    /// Whether the viewport shows a proposal rather than the document.
    pub(super) fn ai_preview_shown(&self) -> bool {
        self.ai_tried.as_ref().is_some_and(|tried| tried.shown)
    }

    /// Puts the document back if something else is being shown in its place:
    /// a proposal, or a joint on its way through what it can do.
    ///
    /// Called before anything that edits, saves or answers for the document:
    /// an edit made to the picture went into the history as a step of a
    /// document that never was, and was lost when the preview ended.
    pub(super) fn leave_preview(&mut self) {
        self.end_joint_animation();
        let Some(tried) = self.ai_tried.as_mut().filter(|tried| tried.shown) else {
            return;
        };
        tried.shown = false;
        let saved = !self.file.is_modified(&tried.before);
        self.doc.put_back(tried.before.clone());
        tried.before = self.doc.clone();
        self.edit = std::mem::take(&mut tried.edit);
        if saved {
            self.file.still_saved(&self.doc);
        }
        if let Some(pending) = &mut self.ui.ai_pending {
            pending.previewing = false;
        }
        self.redraw.set(RedrawReason::SCENE_CHANGED);
    }

    /// Shows the proposal in the viewport, tried again first if anything has
    /// been done to the document since.
    fn show_ai_preview(&mut self) {
        self.end_joint_animation();
        let still = self.ai_tried.as_ref().is_some_and(|t| t.is_still(self));
        if !still && !self.try_ai_pending() {
            if let Some(pending) = &mut self.ui.ai_pending {
                pending.previewing = false;
            }
            return;
        }
        if let Some(tried) = &mut self.ai_tried {
            tried.shown = true;
            tried.edit = std::mem::take(&mut self.edit);
            self.doc.adopt(tried.after.clone());
            self.redraw.set(RedrawReason::SCENE_CHANGED);
        }
    }

    /// What lines did, by name, since everything was as in `was` and the
    /// history stood at `then`. `changes` is what the assistant hears of it:
    /// the objects' places and shapes.
    pub(super) fn outcome_since(
        &self,
        was: &AsItWas,
        then: HistoryState,
        changes: &Value,
    ) -> Outcome {
        let names = |key: &str| -> Vec<String> {
            let list = changes[key].as_array().into_iter().flatten();
            let names = list.filter_map(|v| v.as_str().or_else(|| v["name"].as_str()));
            names.map(str::to_string).collect()
        };
        let (mut added, mut changed) = (names("added"), names("changed"));
        let known: HashSet<String> = added.iter().chain(&changed).cloned().collect();
        let others = self.touched_since(&was.doc).into_iter();
        changed.extend(others.filter(|name| !known.contains(name)));
        // One that is read from a file is in no step.
        let [_, materials, images] = Before::of(&was.doc).made(&self.doc);
        added.extend(materials.into_iter().chain(images).map(|(name, _)| name));
        // What was selected on the way to something is not worth a word.
        let selects = |step: &&HistoryEntry| {
            let name = step.op_id.split_once('.').map_or("", |(_, name)| name);
            name.starts_with("select") || name.starts_with("keys_select")
        };
        let mut taken: Vec<&HistoryEntry> = self.history.since(then).iter().collect();
        if !taken.iter().all(selects) {
            taken.retain(|step| !selects(step));
        }
        let mut steps: Vec<String> = Vec::new();
        for step in taken {
            if !steps.contains(&step.label) {
                steps.push(step.label.clone());
            }
        }
        // Nor is the mode they leave the person in.
        let mode = self.op_ctx.mode;
        if mode != was.mode {
            steps.push(self.ui.catalog.get(mode.label_key()));
        }
        Outcome {
            added,
            removed: names("removed"),
            changed,
            steps,
        }
    }

    /// The objects that are otherwise than in `was`, or have a mesh, a
    /// material, a lamp or keys that are.
    fn touched_since(&self, was: &Document) -> Vec<String> {
        use DatablockKind as K;
        let (doc, now) = (&self.doc, self.doc.changes_since(was));
        let differs =
            |kind: K, uid: Option<kreate_reflect::Uid>| uid.is_some_and(|uid| now.has(kind, uid));
        let keyed = |action| differs(K::Action, doc.action_uid(action));
        let painted: HashSet<_> = doc
            .materials()
            .filter(|(id, material)| {
                let mut images = material.images().into_iter();
                differs(K::Material, doc.material_uid(*id))
                    || images.any(|image| differs(K::Image, doc.image_uid(image)))
                    || material.action.is_some_and(keyed)
            })
            .map(|(id, _)| id)
            .collect();
        let touched = |id: ObjectId, o: &Object| {
            let data = match o.data {
                ObjectData::Empty => false,
                ObjectData::Mesh(mesh) => differs(K::Mesh, doc.mesh_uid(mesh)),
                ObjectData::Camera(camera) => {
                    let keys = doc.camera(camera).and_then(|c| c.action);
                    differs(K::Camera, doc.camera_uid(camera)) || keys.is_some_and(keyed)
                }
                ObjectData::Light(light) => {
                    let keys = doc.light(light).and_then(|l| l.action);
                    differs(K::Light, doc.light_uid(light)) || keys.is_some_and(keyed)
                }
                ObjectData::Armature(bones) => differs(K::Armature, doc.armature_uid(bones)),
            };
            let slots = o.mesh().map_or(&[][..], |mesh| doc.mesh_slots(mesh));
            let own = o.material_overrides.iter().chain(&o.looks.slots);
            let mut paint = slots.iter().chain(own).flatten();
            let mut keys = o.action.into_iter().chain(o.nla.iter().map(|s| s.action));
            data || differs(K::Object, doc.object_uid(id))
                || paint.any(|material| painted.contains(material))
                || keys.any(keyed)
        };
        let touched = doc.objects().filter(|(id, o)| touched(*id, o));
        touched.map(|(_, o)| o.name.clone()).collect()
    }

    /// An outcome as the person reads it, in their language.
    fn in_words(&self, outcome: &Outcome) -> String {
        let mut parts = Vec::new();
        for (list, key) in [
            (&outcome.added, "chat-change-added"),
            (&outcome.removed, "chat-change-removed"),
            (&outcome.changed, "chat-change-changed"),
            (&outcome.steps, "chat-change-steps"),
        ] {
            if !list.is_empty() {
                // A script may make a thousand.
                let names = some_of(list, 12);
                parts.push(self.ui.catalog.format(
                    key,
                    kreate_i18n::TextKind::Ui,
                    &[("names", &names)],
                ));
            }
        }
        match parts.is_empty() {
            true => self.ui.catalog.get("chat-change-none"),
            false => parts.join(" · "),
        }
    }

    /// The names of the objects a material goes on that is asked for on
    /// `onto`: on the active one, if that says none.
    fn to_be_painted(&self, onto: &[String]) -> Result<Vec<String>, String> {
        let called: Vec<_> = onto.iter().cloned().map(Called::Text).collect();
        let ids = match called.is_empty() {
            true => self.doc.selection.active.into_iter().collect(),
            false => objects_called(&self.doc, &called)?,
        };
        let objects = ids.into_iter().filter_map(|id| self.doc.object(id));
        let with_mesh = objects.filter(|o| o.mesh().is_some());
        Ok(with_mesh.map(|o| o.name.clone()).collect())
    }

    /// The steps an `undo` or a `redo` call would take, in the order it would
    /// take them.
    fn steps_meant(&self, method: &str, params: &Value) -> Vec<&HistoryEntry> {
        let (all, here) = (self.history.entries(), self.history.cursor());
        let most = connector::steps_of(params) as usize;
        match method {
            "undo" => all[..here].iter().rev().take(most).collect(),
            "redo" => all[here..].iter().take(most).collect(),
            _ => Vec::new(),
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

    /// An export that is answered at once, in the format files with this
    /// ending are in: see [`App::may_write`]. The files that go beside it are
    /// written over no more than it is.
    pub(super) fn export_unasked(
        &mut self,
        ending: &str,
        path: &Path,
        selected_only: bool,
    ) -> Result<String, String> {
        let metres = self.doc.design.length_unit.metres();
        let made = self.make_export_as(ending, path, selected_only, metres);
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
        // Not in the middle of a gesture, as nothing from outside is: see
        // `App::serve_arrivals`.
        if self.mid_gesture() {
            return;
        }
        let Some(decision) = self.ui.ai_pending_decision.take() else {
            let want = self.ui.ai_pending.as_ref().is_some_and(|p| p.previewing);
            if want != self.ai_preview_shown() {
                if want {
                    self.show_ai_preview();
                } else {
                    self.leave_preview();
                }
            }
            return;
        };
        self.leave_preview();
        // If something else waits by now, nobody has said anything to that.
        let decided = |pending: &mut AiPending| pending.serial == decision.to;
        let Some(pending) = self.ui.ai_pending.take_if(decided) else {
            return;
        };
        let tried = self.ai_tried.take();
        let done = decision
            .apply
            .then(|| self.done_as_approved(&pending, tried));
        let (text, told) = match done {
            Some(Ok(None)) => (
                self.ui.catalog.get("chat-applied"),
                "applied by the person".to_string(),
            ),
            // It is not decided yet.
            Some(Ok(Some(rest))) => {
                self.ask_the_person(rest);
                let late = self.ui.catalog.get("chat-script-late");
                self.status(&late);
                self.note_in_chat(late);
                self.redraw.set(RedrawReason::SCENE_CHANGED);
                return;
            }
            Some(Err(why)) => {
                self.status(&why);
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
    /// it that fails, and says why. Lines that come to something else by now
    /// than was shown are not done, nor what follows them: they are given back
    /// as they are now, to be shown to the person once more.
    fn done_as_approved(
        &mut self,
        pending: &AiPending,
        tried: Option<Tried>,
    ) -> Result<Option<AiPending>, String> {
        self.steps_are_as_shown(pending)?;
        // What this writes it may write again: two stages in one folder have
        // the same pictures beside them.
        let mut written = Vec::new();
        let (before, after) = pending.split();
        for call in before {
            self.call_approved(call, &mut written)?;
        }
        if pending.has_script() {
            if let Some(tried) = self.lines_approved(&pending.script, tried)? {
                let mut calls = Vec::new();
                for call in after {
                    calls.extend(self.asked_first(&call.method, &call.params)?);
                }
                let summary = self.in_words(&tried.outcome);
                self.ai_tried = Some(tried);
                return Ok(Some(AiPending {
                    script: pending.script.clone(),
                    summary,
                    calls,
                    ..Default::default()
                }));
            }
        }
        for call in after {
            self.call_approved(call, &mut written)?;
        }
        Ok(None)
    }

    /// Does what lines came to when they were tried, and the person was
    /// shown. Not by running them again: a picture's file may be another by
    /// now. They run again if something has been done to the document since,
    /// and what they do is kept if it is the same. If it is not, it is given
    /// back.
    fn lines_approved(
        &mut self,
        script: &str,
        tried: Option<Tried>,
    ) -> Result<Option<Tried>, String> {
        let ends_in = tried.as_ref().map(|tried| tried.modes.1);
        if self.op_ctx.mode == OpMode::Sketch && ends_in != Some(OpMode::Sketch) {
            // What is being drawn there is the person's, and done first.
            self.finish_sketch_stroke();
        }
        let tried = match tried {
            Some(tried) if tried.is_still(self) && !self.collab_others_inside() => {
                self.take_on(tried);
                return Ok(None);
            }
            tried => tried,
        };
        let stay = tried.as_ref().map_or(Stay::No, Stay::IfThis);
        let ran = self.run_lines(script, stay);
        if let Some(why) = ran.failed {
            return Err(self.ui.catalog.format(
                "chat-script-failed",
                kreate_i18n::TextKind::Ui,
                &[("why", &why)],
            ));
        }
        if ran.tried.is_some() {
            // With the clock running they may come to something else with
            // every picture.
            self.playing = None;
        }
        Ok(ran.tried)
    }

    /// Goes on from what lines came to, on the document they were tried on.
    fn take_on(&mut self, tried: Tried) {
        self.forget_sketch_picks();
        self.history.go_on_with(tried.steps);
        self.doc.adopt(tried.after);
        self.stand_in(tried.modes.1);
    }

    /// Whether what waits to be undone and done again is what it was when it
    /// was shown. The person goes on working meanwhile, and it would be their
    /// own last steps that were taken back.
    fn steps_are_as_shown(&self, pending: &AiPending) -> Result<(), String> {
        let as_shown = |call: &AiCall| {
            let now = self.steps_meant(&call.method, &call.params);
            now.iter()
                .map(|step| step.serial())
                .eq(call.steps.iter().copied())
        };
        match pending.calls.iter().all(as_shown) {
            true => Ok(()),
            false => Err(self.ui.catalog.get("chat-undo-late")),
        }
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
                let path = Path::new(path);
                let made = self.make_asked_export(path, params);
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

/// What a call was asked with, and the paths in it in whole: from a short one
/// nobody sees where the file is.
fn with_whole_paths(params: &Value) -> Value {
    let mut params = match params.is_object() {
        true => params.clone(),
        false => json!({}),
    };
    for key in ["path", "image"] {
        let path = params[key].as_str().filter(|path| !path.is_empty());
        let whole = path.and_then(|path| std::path::absolute(path).ok());
        if let Some(whole) = whole.as_deref().and_then(Path::to_str) {
            params[key] = json!(whole);
        }
    }
    params
}

/// The first of many names, as they go into a line of the card, and how many
/// more there are.
fn some_of(names: &[String], most: usize) -> String {
    let first: Vec<String> = names.iter().take(most).map(|name| shown(name)).collect();
    let mut said = first.join(", ");
    if names.len() > most {
        said.push_str(&format!(" +{}", names.len() - most));
    }
    said
}

/// Files by their names, as they go into a line of the card.
fn names_of(files: &[PathBuf]) -> String {
    let names = files.iter().filter_map(|file| file.file_name());
    let names: Vec<String> = names.map(|n| n.to_string_lossy().into_owned()).collect();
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
