//! Scripts run in the open document: a person's from the console, and an
//! assistant's from over the bridge.
//!
//! `kreate_ops::program` reads a script, looks it over and works it out; this
//! is the scene it does that in. A line goes to the history, or to the
//! application for the few things that are no operators
//! (`kreate::appcall`), with the object it names selected and the mode it
//! needs entered for it; a question is answered from what is on the screen.

use super::*;
use approval::Tried;
use glam::{DAffine3, DVec3};
use kreate_ops::mode::ActsOn;
use kreate_ops::program::{Host, Mistake, Program, Stop, Stopped, Value};
use kreate_ops::script::{did_you_mean, fits, object_called, objects_called, take_apart};
use kreate_ops::HistoryState;
use kreate_reflect::{DatablockKind, Uid};
use kreate_ui::console::{ConsoleLine, LineKind};
use serde_json::json;
use std::collections::HashSet;

/// What became of one line of a script.
pub(super) struct ScriptLine {
    /// The line of the script it came from, counted from one: those a loop
    /// makes have it in common.
    pub at: usize,
    pub text: String,
    /// What the line became, or why it did not run.
    pub result: Result<String, String>,
    /// The objects it made, by name and uid.
    pub created: Vec<(String, u64)>,
    /// And the materials and images.
    pub materials: Vec<(String, u64)>,
    pub images: Vec<(String, u64)>,
    /// Whether it is something the script printed.
    pub printed: bool,
}

impl ScriptLine {
    fn new(at: usize, text: impl Into<String>, result: Result<String, String>) -> Self {
        Self {
            at,
            text: text.into(),
            result,
            created: Vec::new(),
            materials: Vec::new(),
            images: Vec::new(),
            printed: false,
        }
    }

    /// As the bridge says it.
    fn json(&self) -> serde_json::Value {
        let mut v = match &self.result {
            // A line that changed nothing is not an error — the lines after
            // it still run — but it is said, with why when the operator said
            // why.
            Ok(r) if r.starts_with("Cancelled") => {
                let why = r
                    .strip_prefix("Cancelled")
                    .and_then(|s| s.strip_prefix(": "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or(
                        "the operator had nothing to do or declined its input: check the active \
                         object, the selection and the values",
                    );
                json!({ "ok": true, "result": "cancelled", "warning": format!("nothing changed: {why}") })
            }
            Ok(r) => json!({ "ok": true, "result": r }),
            Err(e) => json!({ "ok": false, "error": e }),
        };
        v["line"] = json!(self.text);
        v["at"] = json!(self.at);
        if self.printed {
            v["printed"] = json!(true);
        }
        for (key, made) in [
            ("created", &self.created),
            ("materials_created", &self.materials),
            ("images_created", &self.images),
        ] {
            if !made.is_empty() {
                v[key] = made
                    .iter()
                    .map(|(name, uid)| json!({ "name": name, "uid": uid }))
                    .collect();
            }
        }
        v
    }
}

/// A script of an assistant's that stopped on a mistake, kept so that the
/// lines at fault can be put right without the rest being sent again: writing
/// two hundred lines out a second time is most of a minute.
pub(super) struct StoppedScript {
    source: String,
    /// Where the history stood before it and when it stopped, and the mode it
    /// started in.
    before: HistoryState,
    after: HistoryState,
    mode: OpMode,
}

impl StoppedScript {
    /// It left nothing behind, and is to be run again from here.
    pub fn starts_at(&mut self, here: HistoryState) {
        (self.before, self.after) = (here, here);
    }
}

/// Whether what an assistant's lines do is kept.
#[derive(Clone, Copy)]
pub(super) enum Stay<'a> {
    /// Up to a line that fails.
    Yes,
    /// If none of them fails.
    IfAll,
    /// They are run to see what comes of it.
    No,
    /// If none of them fails and this comes of it, which the person said yes
    /// to.
    IfThis(&'a Tried),
}

/// What running an assistant's lines came to.
pub(super) struct Ran {
    /// What the assistant is answered.
    pub said: serde_json::Value,
    /// Why the first line that failed did.
    pub failed: Option<String>,
    /// What came of them, if it was not kept and is anything at all.
    pub tried: Option<Tried>,
}

/// What an assistant's lines may write to, as it was before them.
pub(super) struct AsItWas {
    pub doc: Document,
    pub mode: OpMode,
    /// What is open in the document for that mode, and what is being drawn.
    edit: kreate_ops::EditSessions,
    sketching: kreate::sketching::SketchUi,
    shading: Option<ShadingMode>,
    /// Whether the file has it as it is.
    saved: bool,
}

/// The last identities handed out before a line, to find what it made by.
pub(super) struct Before {
    object: Uid,
    material: Uid,
    image: Uid,
}

impl Before {
    pub fn of(doc: &Document) -> Self {
        Self {
            object: doc.last_uid(DatablockKind::Object),
            material: doc.last_uid(DatablockKind::Material),
            image: doc.last_uid(DatablockKind::Image),
        }
    }

    /// The name and the uid of each object, material and image made since, in
    /// the order they were made.
    pub fn made(&self, doc: &Document) -> [Vec<(String, u64)>; 3] {
        /// Looked for only when an identity was handed out: a line that makes
        /// nothing costs nothing in a scene of any size.
        fn since<'a>(
            doc: &Document,
            kind: DatablockKind,
            last: Uid,
            all: impl Iterator<Item = (Option<Uid>, &'a String)>,
        ) -> Vec<(String, u64)> {
            if !doc.made_after(last, doc.last_uid(kind)) {
                return Vec::new();
            }
            let mut made: Vec<_> = all
                .filter_map(|(uid, name)| Some((uid?, name)))
                .filter(|(uid, _)| doc.made_after(last, *uid))
                .map(|(uid, name)| (name.clone(), uid.raw()))
                .collect();
            made.sort_by_key(|(_, uid)| *uid);
            made
        }
        let objects = doc.objects().map(|(id, o)| (doc.object_uid(id), &o.name));
        let materials = doc
            .materials()
            .map(|(id, m)| (doc.material_uid(id), &m.name));
        let images = doc.images().map(|(id, i)| (doc.image_uid(id), &i.name));
        [
            since(doc, DatablockKind::Object, self.object, objects),
            since(doc, DatablockKind::Material, self.material, materials),
            since(doc, DatablockKind::Image, self.image, images),
        ]
    }
}

/// A script on its way through the document.
struct Running<'a> {
    app: &'a mut App,
    report: Vec<ScriptLine>,
    /// The last object a line made, for `$last` in the lines after it.
    last_made: Option<String>,
}

impl Host for Running<'_> {
    fn line(&mut self, at: usize, line: &str) -> Result<Value, Stop> {
        let text = match &self.last_made {
            // Inside a text, so written as one is.
            Some(name) if line.contains("$last") => {
                let name = name.replace('\\', "\\\\").replace('"', "\\\"");
                line.replace("$last", &name)
            }
            _ => line.to_string(),
        };
        self.app.say_in_console(LineKind::Input, &text);
        let before = Before::of(&self.app.doc);
        let result = self.app.run_script_line(&text);
        match &result {
            Ok(r) if r == "finished" => {}
            Ok(other) => self.app.say_in_console(LineKind::Note, other),
            Err(e) => self.app.say_in_console(LineKind::Error, e),
        }
        let [created, materials, images] = before.made(&self.app.doc);
        let main = self.app.main_of(&created);
        if main.is_some() {
            self.last_made.clone_from(&main);
        }
        let uid = |made: &[(String, u64)]| made.last().map(|(_, uid)| Value::Uid(*uid));
        let worth = main
            .map(Value::Text)
            .or_else(|| uid(&materials))
            .or_else(|| uid(&images))
            .or_else(|| self.app.active_name().map(Value::Text))
            .unwrap_or(Value::None);
        let failed = result.is_err();
        self.report.push(ScriptLine {
            created,
            materials,
            images,
            ..ScriptLine::new(at, text, result)
        });
        match failed {
            true => Err(Stop),
            false => Ok(worth),
        }
    }

    fn ask(&mut self, what: &str, args: &[Value]) -> Result<Value, String> {
        self.app.answer_script(what, args)
    }

    fn say(&mut self, at: usize, text: &str) {
        self.app.say_in_console(LineKind::Note, text);
        self.report.push(ScriptLine {
            printed: true,
            ..ScriptLine::new(at, "print", Ok(text.to_string()))
        });
    }
}

impl App {
    pub(super) fn say_in_console(&mut self, kind: LineKind, text: &str) {
        /// What is kept. All of it is laid out for every picture of the
        /// console, and a script may print without end.
        const LETTERS: usize = 4_000;
        const LINES: usize = 1_000;
        // Said by an operator or a script, and so as it is in every language.
        let text = match text.char_indices().nth(LETTERS) {
            Some((at, _)) => format!("{}… (+{})", &text[..at], text[at..].chars().count()),
            None => text.to_string(),
        };
        let log = &mut self.ui.console_log;
        // The oldest go, many at a time.
        if log.len() >= LINES + LINES / 4 {
            log.drain(..log.len() - LINES);
        }
        log.push(ConsoleLine { text, kind });
    }

    fn active_name(&self) -> Option<String> {
        let active = self.doc.object(self.doc.selection.active?)?;
        Some(active.name.clone())
    }

    /// Of the objects a line made, the one that is meant by what it made: the
    /// active one of them, or the last — and of a thing in parts what they all
    /// hang from, a door and not its handle. Of a person and their skeleton,
    /// the person.
    fn main_of(&self, created: &[(String, u64)]) -> Option<String> {
        let object = |(_, uid): &(String, u64)| self.doc.object_by_uid(Uid::from_raw(*uid));
        let last = created.last().and_then(object)?;
        let made: HashSet<ObjectId> = created.iter().filter_map(object).collect();
        let active = self.doc.selection.active.filter(|id| made.contains(id));
        let up = std::iter::successors(Some(active.unwrap_or(last)), |id| {
            let parent = self.doc.object(*id).and_then(|o| o.parent);
            parent.filter(|id| made.contains(id))
        });
        let main = up.take(made.len()).last()?;
        let person = kreate_ops::ops::human::person(&self.doc, main);
        let main = person.map_or(main, |(id, _)| id);
        self.doc.object(main).map(|o| o.name.clone())
    }

    /// The materials a script made that nothing is made of: a name forgotten
    /// where the object was made, most often.
    fn materials_on_nothing(&self, lines: &[ScriptLine]) -> Option<String> {
        let mut made = lines.iter().flat_map(|l| &l.materials).peekable();
        made.peek()?;
        let used = self.doc.materials_in_use();
        let unused: Vec<&str> = made
            .filter_map(|(_, uid)| self.doc.material_by_uid(Uid::from_raw(*uid)))
            .filter(|id| !used.contains(id))
            .filter_map(|id| Some(self.doc.material(id)?.name.as_str()))
            .collect();
        let first = unused.first()?;
        Some(format!(
            "on no object yet: {}; material={first:?} on a line that makes an object puts it on, \
             or material.link(object=\"Name\", uid={first:?})",
            unused.join(", ")
        ))
    }

    /// Asks for a file of script lines and runs it, as the console would.
    pub(super) fn run_script_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Script", &["txt", "kscript", "py"])
            .set_title("Run Script")
            .pick_file()
        else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(source) => self.run_script(&source),
            Err(e) => self.status(&format!("cannot read {}: {e}", path.display())),
        }
    }

    /// Runs what the console was given, and tells the console what happened.
    pub(super) fn run_script(&mut self, source: &str) {
        self.run_script_reporting(source);
    }

    /// Runs a script as [`App::run_script`] does, and says what became of
    /// each line: the line, what it became or why it did not, and the objects
    /// it made.
    ///
    /// Looked over first: with a name, an operator or a parameter in it that
    /// there is not, none of it runs and every such mistake is told. A line
    /// that fails when it is run stops it there. Every line after it was
    /// written for a document the failed one would have made, and running
    /// them anyway only buries the one error that matters under a column of
    /// ones it caused.
    pub(super) fn run_script_reporting(&mut self, source: &str) -> Vec<ScriptLine> {
        let program = match Program::parse(source) {
            Ok(program) => program,
            Err(mistake) => return self.refuse_script(vec![mistake]),
        };
        let mistakes = program.check(&self.registry, &kreate::appcall::LISTING);
        if !mistakes.is_empty() {
            return self.refuse_script(mistakes);
        }
        let mut running = Running {
            app: self,
            report: Vec::new(),
            last_made: None,
        };
        let done = program.run(&mut running);
        let mut report = running.report;
        if let Err(Stopped { mistake, left }) = done {
            if let Some(m) = mistake {
                self.say_in_console(LineKind::Error, &m.to_string());
                report.push(ScriptLine::new(m.line, m.text, Err(m.why)));
            }
            if !left.is_empty() {
                let note = format!("{} line(s) after it not run", left.len());
                self.say_in_console(LineKind::Note, &note);
            }
            self.status(&format!(
                "script: a line failed; {} after it not run",
                left.len()
            ));
            report.extend(left.into_iter().map(|(at, text)| {
                ScriptLine::new(at, text, Err("skipped: an earlier line failed".into()))
            }));
        }
        if let Some(note) = self.materials_on_nothing(&report) {
            self.say_in_console(LineKind::Note, &note);
        }
        self.redraw.set(RedrawReason::SCENE_CHANGED);
        report
    }

    /// Says what is wrong in a script, none of which is run.
    fn refuse_script(&mut self, mistakes: Vec<Mistake>) -> Vec<ScriptLine> {
        for m in &mistakes {
            self.say_in_console(LineKind::Error, &m.to_string());
        }
        self.status(&format!(
            "script: {} mistake(s) in it; none of it was run",
            mistakes.len()
        ));
        mistakes
            .into_iter()
            .map(|m| ScriptLine::new(m.line, m.text, Err(m.why)))
            .collect()
    }

    /// Runs one line, and says what it became.
    ///
    /// By itself and not with the lines round it, because a line may change
    /// the mode, and the one after it has to run in the mode it left.
    fn run_script_line(&mut self, line: &str) -> Result<String, String> {
        // What the line had done for it before it ran, said with its result:
        // the object it named selected, the mode it needed entered.
        let mut notes: Vec<String> = Vec::new();
        let apart = take_apart(&self.registry, line).map_err(|e| e.to_string())?;
        if apart.line.is_empty() {
            return Ok("finished".into());
        }
        self.select_for_line(&apart.objects, &mut notes)?;
        self.enter_mode_for_line(&apart.line, &mut notes)?;
        let done = match kreate::appcall::parse(&apart.line) {
            Some(call) => {
                let call = call?;
                let opened = matches!(call, kreate::appcall::AppCall::OpenMaterial { .. });
                let before = Before::of(&self.doc);
                let done = self.run_app_call(call)?;
                let [_, made, _] = before.made(&self.doc);
                match made.last() {
                    // Put on what the line named.
                    Some((_, uid)) if opened && !apart.objects.is_empty() => {
                        let on = objects_called(&self.doc, &apart.objects)?;
                        let on = on.iter().filter_map(|id| self.doc.object(*id));
                        let on: Vec<String> = on.map(|o| json!(o.name).to_string()).collect();
                        self.run_script_line(&format!(
                            "kreate.ops.material.link(objects=[{}], uid=\"{uid}\")",
                            on.join(", ")
                        ))?;
                    }
                    _ => {}
                }
                done
            }
            None => {
                let ran = self.history.run_line(
                    &self.registry,
                    &mut self.doc,
                    Some(&mut self.edit),
                    &self.op_ctx,
                    &apart,
                );
                let (result, said) = ran.map_err(|e| {
                    // What it had done of the line is undone.
                    self.collab_after_undo();
                    e.to_string()
                })?;
                let done = match result {
                    kreate_ops::OpResult::Finished => "finished".to_string(),
                    other => format!("{other:?}"),
                };
                match said.is_empty() {
                    true => done,
                    false => format!("{done}: {}", said.join("; ")),
                }
            }
        };
        // As between two pictures: a size asked for next is that of the part
        // whose drawings have followed it.
        let ctx = self.eval_ctx();
        self.modifiers.seat_drawings(&mut self.doc, &ctx);
        Ok(match notes.is_empty() {
            true => done,
            false => format!("{done} ({})", notes.join(", ")),
        })
    }

    /// Selects the objects a script line named with `object=`, the last of
    /// them the active one, so the line acts on them. Out of edit mode first
    /// when that is another object than the one being edited: the mesh
    /// operators after it go back in by themselves.
    fn select_for_line(&mut self, named: &[Value], notes: &mut Vec<String>) -> Result<(), String> {
        let ids = objects_called(&self.doc, named)?;
        let Some(last) = ids.last().copied() else {
            return Ok(());
        };
        let wanted: HashSet<ObjectId> = ids.iter().copied().collect();
        let chosen = &self.doc.selection;
        if chosen.active == Some(last) && chosen.lookup() == wanted {
            return Ok(());
        }
        if self.op_ctx.mode != OpMode::RESTING && chosen.active != Some(last) {
            notes.push(left(self.op_ctx.mode));
            self.run_app_call(kreate::appcall::AppCall::ModeSet("object".into()))?;
        }
        let others = ids[..ids.len() - 1].iter().filter(|id| **id != last);
        let name = |id: ObjectId| self.doc.object(id).map(|o| o.name.as_str());
        let mut names: Vec<&str> = others.filter_map(|id| name(*id)).collect();
        let active = name(last).ok_or("the object is gone")?;
        let mut p = PropertyMap::new();
        p.set("name", PropertyValue::Text(active.to_string()));
        p.set("also", PropertyValue::Text(names.join("\n")));
        names.push(active);
        notes.push(match names.len() {
            1..=4 => format!("{} selected", names.join(", ")),
            n => format!("{n} objects selected"),
        });
        self.run_op("object.select", p);
        Ok(())
    }

    /// Switches mode for a script line that needs another one: a mesh.* or
    /// uv.* line out of edit mode enters it on the active mesh, an armature.*
    /// line on the active armature, a pose.* line pose mode, and an object.*
    /// line goes back to objects. The commonest error a script met, and one
    /// with only one fix.
    fn enter_mode_for_line(&mut self, line: &str, notes: &mut Vec<String>) -> Result<(), String> {
        let body = line
            .trim()
            .strip_prefix("kreate.ops.")
            .unwrap_or(line.trim());
        let Some(id) = body.split('(').next().map(str::trim) else {
            return Ok(());
        };
        let Some(info) = self.registry.get(id) else {
            return Ok(());
        };
        if info.poll(&self.op_ctx, &self.doc) {
            return Ok(());
        }
        let mode = self.op_ctx.mode;
        let has = kreate_ops::mode::Has::of(&self.doc);
        let has_mesh = has.mesh
            || self
                .doc
                .selection
                .objects
                .iter()
                .any(|o| self.doc.object(*o).and_then(|o| o.mesh()).is_some());
        let (wanted, note) = match id.split('.').next() {
            Some("mesh" | "uv") if has_mesh && !mode.edits_elements() => {
                ("edit", "entered edit mode".to_string())
            }
            Some("armature") if has.armature && mode.acts_on() != ActsOn::BoneJoints => {
                ("edit_armature", "entered edit mode".to_string())
            }
            Some("pose") if has.armature && mode.acts_on() != ActsOn::Bones => {
                ("pose", "entered pose mode".to_string())
            }
            Some("object") if mode != OpMode::RESTING => (OpMode::RESTING.tag(), left(mode)),
            _ => return Ok(()),
        };
        self.run_app_call(kreate::appcall::AppCall::ModeSet(wanted.into()))?;
        notes.push(note);
        Ok(())
    }

    // --- what a script asks -------------------------------------------------

    /// Answers one of `kreate_ops::program::QUERIES`.
    fn answer_script(&mut self, what: &str, args: &[Value]) -> Result<Value, String> {
        let one = match args {
            [] | [Value::None] => None,
            [one] => Some(one),
            _ => return Err(format!("{what} takes one name: {what}(\"Cube\")")),
        };
        let name = || -> Result<&str, String> {
            let text = one.and_then(Value::text);
            text.ok_or_else(|| format!("{what} takes a name: {what}(\"...\")"))
        };
        let texts = |names: Vec<&String>| -> Value {
            Value::list(names.into_iter().map(|n| n.as_str().into()).collect())
        };
        let vector = |v: DVec3| Value::Vector(v.to_array().to_vec());
        match what {
            "active" => return Ok(self.active_name().map_or(Value::None, Value::Text)),
            "selected" => {
                let chosen = self.doc.selection.objects.iter();
                let chosen = chosen.filter_map(|id| self.doc.object(*id));
                return Ok(texts(chosen.map(|o| &o.name).collect()));
            }
            "objects" => {
                let pattern = one.map(|_| name()).transpose()?;
                let all = self.doc.objects().map(|(_, o)| &o.name);
                let fitting = all.filter(|n| pattern.is_none_or(|p| fits(p, n)));
                return Ok(texts(fitting.collect()));
            }
            "exists" => {
                let name = name()?;
                let there = self.doc.objects().any(|(_, o)| o.name == name);
                return Ok(Value::Bool(there));
            }
            "param" => {
                let (name, all) = (name()?, &self.doc.design.parameters);
                return match all.iter().find(|p| p.name == name) {
                    Some(p) => Ok(Value::Number(p.value)),
                    None => {
                        let near = did_you_mean(name, all.iter().map(|p| p.name.as_str()));
                        Err(format!("no design parameter called {name:?}{near}"))
                    }
                };
            }
            "material" => {
                let name = name()?;
                let all = || self.doc.materials();
                let id = all().find(|(_, m)| m.name == name).map(|(id, _)| id);
                let uid = id.and_then(|id| self.doc.material_uid(id));
                return uid.map(|u| Value::Uid(u.raw())).ok_or_else(|| {
                    let near = did_you_mean(name, all().map(|(_, m)| m.name.as_str()));
                    format!("no material called {name:?}{near}")
                });
            }
            "image" => {
                let name = name()?;
                let all = || self.doc.images();
                let id = all().find(|(_, i)| i.name == name).map(|(id, _)| id);
                let uid = id.and_then(|id| self.doc.image_uid(id));
                return uid.map(|u| Value::Uid(u.raw())).ok_or_else(|| {
                    let near = did_you_mean(name, all().map(|(_, i)| i.name.as_str()));
                    format!("no image called {name:?}{near}")
                });
            }
            _ => {}
        }
        let id = match one {
            Some(one) => object_called(&self.doc, one)?,
            None => self.doc.selection.active.ok_or_else(|| {
                format!("{what}() is asked of the active object, and none is: name one")
            })?,
        };
        let object = self.doc.object(id).ok_or("the object is gone")?;
        let name = object.name.clone();
        match what {
            "pos" => return Ok(vector(object.transform.translation)),
            "rot" => return Ok(vector(object.angles())),
            _ => {}
        }
        let (lo, hi) = self.shown_box(id).ok_or_else(|| {
            format!("{name:?} has no surface to measure: pos(\"{name}\") is where it is")
        })?;
        let vector = |v: DVec3| vector(DVec3::from_array(v.to_array().map(tidy)));
        match what {
            "size" => Ok(vector(hi - lo)),
            "center" => Ok(vector((lo + hi) / 2.0)),
            "bbox" => {
                let ends = [lo.to_array(), hi.to_array()].concat();
                Ok(Value::Vector(ends.into_iter().map(tidy).collect()))
            }
            other => Err(format!("{other} is nothing a scene can be asked")),
        }
    }

    /// The box in the world round what an object shows, with its modifiers
    /// and features on: for one without a surface of its own, a group's
    /// empty, round all that is under it.
    fn shown_box(&mut self, id: ObjectId) -> Option<(DVec3, DVec3)> {
        let ctx = self.eval_ctx();
        let own = self.modifiers.evaluated(&self.doc, id, &ctx);
        let measured: Vec<ObjectId> = match own.is_some() {
            true => vec![id],
            false => {
                let all = self.doc.hierarchy();
                let from = all.iter().position(|(at, _)| *at == id)?;
                let depth = all[from].1;
                let under = all[from + 1..].iter().take_while(|(_, d)| *d > depth);
                under.map(|(id, _)| *id).collect()
            }
        };
        let mut whole: Option<(DVec3, DVec3)> = None;
        for id in measured {
            let Some(mesh) = self.modifiers.evaluated(&self.doc, id, &ctx) else {
                continue;
            };
            let world = self.doc.world_transform(id);
            if let Some((lo, hi)) = world_box(&mesh, mesh.bounds(), &world) {
                whole = Some(whole.map_or((lo, hi), |(l, h)| (l.min(lo), h.max(hi))));
            }
        }
        whole
    }

    // --- the assistant's ----------------------------------------------------

    /// Runs an assistant's script and says what it did: the bridge's `run`.
    ///
    /// `atomic` undoes all of it when a line fails, `dry_run` undoes it
    /// whatever happens, and `fix` mends lines of the last one that failed
    /// instead of sending all of it again. While the person wants to be asked
    /// it is only proposed to them: see `App::propose`.
    pub(super) fn bridge_run(
        &mut self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let flag = |name: &str| params.get(name).and_then(|v| v.as_bool()) == Some(true);
        let fixes = params.get("fix").filter(|v| !v.is_null());
        let script = match (params.get("script").and_then(|v| v.as_str()), fixes) {
            (_, Some(fixes)) => self.mended_script(fixes)?,
            (Some(script), None) => script.to_string(),
            (None, None) => return Err("`script` is required".into()),
        };
        let stay = match (flag("dry_run"), flag("atomic")) {
            (true, _) => Stay::No,
            (false, true) => Stay::IfAll,
            (false, false) => Stay::Yes,
        };
        if self.ui.chat_approve && !matches!(stay, Stay::No) {
            return self.propose(script);
        }
        Ok(self.run_lines(&script, stay).said)
    }

    /// Runs an assistant's lines, and keeps what they did or puts everything
    /// back.
    pub(super) fn run_lines(&mut self, script: &str, stay: Stay) -> Ran {
        // Where the history stands and what the scene is, to say afterwards
        // what the lines did, and to come back to.
        let start = self.history.state();
        self.evaluate_scene();
        let was = self.as_it_is();
        let mode = was.mode;
        // Lines that may not stay take their steps in a history of their own.
        // The person's loses nothing to them then: what can be redone in it,
        // nor its oldest steps, which a long script would push out.
        let persons = match stay {
            Stay::Yes => None,
            _ => Some(std::mem::replace(&mut self.history, History::new())),
        };
        if let Stay::No = stay {
            // What the person is in the middle of drawing is not finished
            // for them either, on the way out of the sketch.
            self.sketching.clicks.clear();
        }
        let first = self.history.state();
        let before = self.scene_snapshot();
        // Said, so a person reading the console knows whose lines these are.
        let whose = self.ui.catalog.get("console-from-assistant");
        self.say_in_console(LineKind::Note, &whose);
        let lines = self.run_script_reporting(script);
        // What the picture now shows that the lines did not say: a boolean
        // modifier that gave up leaves its object uncut, and only the status
        // bar knew.
        self.evaluate_scene();
        let mut warnings: Vec<String> = self
            .doc
            .objects()
            .filter(|(id, _)| self.modifiers.boolean_failed(*id))
            .map(|(_, o)| {
                format!(
                    "{}: a boolean modifier gave up (too many faces); the object shows its mesh uncut",
                    o.name
                )
            })
            .collect();
        let changes = connector::scene_changes(&before, &self.scene_snapshot());
        let failed = lines.iter().find_map(|l| l.result.as_ref().err()).cloned();
        if failed.is_none() {
            warnings.extend(self.materials_on_nothing(&lines));
        }
        // Of lines the person is asked about: what they did, if it is
        // anything. Not all of it is in a step: a picture that is opened is
        // in none.
        let asked = failed.is_none() && matches!(stay, Stay::No | Stay::IfThis(_));
        let did = |app: &Self| {
            app.history.state() != first
                || app.op_ctx.mode != mode
                || !app.doc.unchanged_since(&was.doc)
        };
        let outcome = (asked && did(self)).then(|| self.outcome_since(&was, first, &changes));
        let stays = match stay {
            Stay::Yes => true,
            Stay::IfAll => failed.is_none(),
            Stay::No => false,
            Stay::IfThis(shown) => outcome
                .as_ref()
                .is_some_and(|now| shown.is_what_came(now, &was.doc, &self.doc)),
        };
        let mut said = json!({
            "lines": lines.iter().map(ScriptLine::json).collect::<Vec<_>>(),
            "active": self.active_name(),
            "changes": changes,
        });
        let mut tried = None;
        if let Some(persons) = persons {
            let steps = std::mem::replace(&mut self.history, persons);
            if stays {
                self.history.go_on_with(steps);
            } else {
                let docs = [was.doc.clone(), self.doc.clone()];
                let modes = (mode, self.op_ctx.mode);
                self.put_back(was);
                let here = self.doc.clone();
                tried = outcome.map(|outcome| Tried::new(outcome, steps, docs, modes, here));
                said["rolled_back"] = json!(match stay {
                    Stay::No =>
                        "dry run: the changes above were made and then undone; nothing stays",
                    _ => "a line failed, so every line of this call was undone",
                });
            }
        }
        said["mode"] = json!(self.op_ctx.mode.tag());
        if !warnings.is_empty() {
            said["warnings"] = json!(warnings);
        }
        self.ai_stopped = None;
        if failed.is_some() {
            if !lines.iter().any(|l| l.result.is_ok()) {
                said["nothing_run"] = json!(true);
            }
            self.ai_stopped = Some(StoppedScript {
                source: script.to_string(),
                before: start,
                after: self.history.state(),
                mode,
            });
        }
        Ran {
            said,
            failed,
            tried,
        }
    }

    /// All that lines may write to, as it is, for [`App::put_back`].
    pub(super) fn as_it_is(&self) -> AsItWas {
        AsItWas {
            doc: self.doc.clone(),
            mode: self.op_ctx.mode,
            edit: self.edit.clone(),
            sketching: self.sketching.clone(),
            shading: self.gfx.as_ref().map(|gfx| gfx.viewport.shading),
            saved: !self.file.is_modified(&self.doc),
        }
    }

    /// Puts everything back as it was before something was only tried: not by
    /// undoing its steps, for not all that lines do is in one, and leaving a
    /// mode is a step itself.
    pub(super) fn put_back(&mut self, was: AsItWas) {
        self.doc.put_back(was.doc);
        if was.saved {
            self.file.still_saved(&self.doc);
        }
        (self.edit, self.sketching) = (was.edit, was.sketching);
        if let (Some(gfx), Some(shading)) = (&mut self.gfx, was.shading) {
            gfx.viewport.shading = shading;
        }
        if self.op_ctx.mode != was.mode {
            self.op_ctx.mode = was.mode;
            self.refresh_command_info();
        }
        // What the others of a shared session see locked.
        self.collab_may_enter(was.mode);
        self.redraw.set(RedrawReason::SCENE_CHANGED);
    }

    /// The last script that stopped, with `fixes` put into it, and what had
    /// run of it undone: it runs again from its start, for the names its
    /// lines gave values to are gone.
    fn mended_script(&mut self, fixes: &serde_json::Value) -> Result<String, String> {
        const SEND: &str = "send it whole, as `script`";
        let Some(stopped) = &self.ai_stopped else {
            return Err(format!("there is no script that stopped to mend: {SEND}"));
        };
        if self.history.state() != stopped.after || !self.history.reaches(stopped.before) {
            self.ai_stopped = None;
            return Err(format!(
                "the document has been changed since that script stopped, so it cannot be taken \
                 back and run again: {SEND}"
            ));
        }
        // From before they wanted to be asked.
        if self.ui.chat_approve && stopped.after.is_past(stopped.before) {
            return Err(format!(
                "what that script did before it stopped is still there, and the person asked to \
                 approve each change, the undoing of it too: {SEND}, less what is done already"
            ));
        }
        let mut source = mend(&stopped.source, fixes, true)?;
        if Program::parse(&source).is_err() {
            let as_sent = mend(&stopped.source, fixes, false)?;
            if Program::parse(&as_sent).is_ok() {
                source = as_sent;
            }
        }
        let (before, mode) = (stopped.before, stopped.mode);
        if stopped.after.is_past(before) {
            self.forget_sketch_picks();
            self.history.undo_to(&mut self.doc, before);
            self.collab_after_undo();
            self.stand_in(mode);
            // Its own steps, undone: nobody is to redo them.
            drop(self.history.take_redo_tail());
        }
        self.ai_stopped = None;
        Ok(source)
    }
}

/// `source` with lines of it written anew: `[{"line": 3, "text": "..."}]`. A
/// text may be several lines, or none to leave the line out. With `set_in`,
/// one that comes without any indentation is given that of the line whose
/// place it takes: in a loop's body it would end the loop otherwise.
fn mend(source: &str, fixes: &serde_json::Value, set_in: bool) -> Result<String, String> {
    const HOW: &str = "`fix` is a list of {\"line\": n, \"text\": \"...\"}";
    let mut lines: Vec<String> = source.lines().map(str::to_string).collect();
    let count = lines.len();
    let fixes = match fixes {
        serde_json::Value::Array(fixes) if !fixes.is_empty() => fixes.as_slice(),
        one @ serde_json::Value::Object(_) => std::slice::from_ref(one),
        _ => return Err(HOW.into()),
    };
    for fix in fixes {
        let (at, text) = (fix["line"].as_u64(), fix["text"].as_str());
        let (Some(at), Some(text)) = (at, text) else {
            return Err(HOW.into());
        };
        let old = (at as usize).checked_sub(1).and_then(|i| lines.get_mut(i));
        let old = old.ok_or_else(|| format!("line {at}: the script has lines 1 to {count}"))?;
        let bare = !text.lines().any(|l| l.starts_with([' ', '\t']));
        let by = match set_in && bare {
            true => &old[..old.len() - old.trim_start().len()],
            false => "",
        };
        let new: Vec<String> = text.lines().map(|l| format!("{by}{l}")).collect();
        *old = new.join("\n");
    }
    Ok(lines.join("\n"))
}

/// That a line left the mode it found, by the name people know it by.
fn left(mode: OpMode) -> String {
    let tag = mode.tag();
    let name = if tag.starts_with("edit_") {
        "edit"
    } else {
        tag
    };
    format!("left {} mode", name.replace('_', " "))
}

/// A measure without the noise of the single precision a mesh is kept in: 1.2
/// and not 1.2000000476837158. To a micrometre, and what is smaller than a
/// metre to seven digits.
fn tidy(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let digits = 6 - x.abs().log10().floor() as i32;
    let by = 10f64.powi(digits.clamp(6, 18));
    (x * by).round() / by
}

/// The box in the world round a mesh whose own box is `local`; `None` for one
/// with nothing in it.
///
/// From its box's corners when each of its axes lies along one of the
/// world's, where that is exact, and from its vertices otherwise: the box
/// round a box turned by 45° is far wider than what is in it, and a thing
/// stood against it stood off it.
pub(super) fn world_box(
    mesh: &MeshData,
    local: kreate_math::Aabb,
    world: &DAffine3,
) -> Option<(DVec3, DVec3)> {
    if local.is_empty() {
        return None;
    }
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    let mut put = |p: DVec3| {
        let p = world.transform_point3(p);
        (lo, hi) = (lo.min(p), hi.max(p));
    };
    let turned = world.matrix3.transpose();
    let along_one = |row: DVec3| {
        let parts = row.abs();
        let most = parts.max_element();
        parts.element_sum() - most <= 1e-12 * most
    };
    if [turned.x_axis, turned.y_axis, turned.z_axis]
        .into_iter()
        .all(along_one)
    {
        let (a, b) = (local.min.as_dvec3(), local.max.as_dvec3());
        for i in 0..8 {
            let of = |bit: usize, a: f64, b: f64| if i >> bit & 1 == 0 { a } else { b };
            put(DVec3::new(
                of(0, a.x, b.x),
                of(1, a.y, b.y),
                of(2, a.z, b.z),
            ));
        }
    } else {
        mesh.positions().iter().for_each(|p| put(p.as_dvec3()));
    }
    Some((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_fits_the_names_it_should() {
        for (pattern, name, does) in [
            ("Leg", "Leg", true),
            ("Leg", "Legs", false),
            ("Leg*", "Leg", true),
            ("Leg*", "Leg_01", true),
            ("*eg*", "A Leg here", true),
            ("*.0?1", "Cube.001", true),
            ("*.0?1", "Cube.0011", false),
            ("a*b*c", "aXbYbZc", true),
            ("a*b*c", "aXcYb", false),
            ("*", "", true),
            ("", "x", false),
            ("탁자*", "탁자 다리", true),
        ] {
            assert_eq!(fits(pattern, name), does, "{pattern} {name}");
        }
    }

    /// What a line that adds a person is worth is the person, by the name the
    /// line gives them, and not the skeleton they hang from.
    #[test]
    fn a_person_is_what_the_line_that_made_them_is_worth() {
        let mut app = crate::tests::app();
        let before = Before::of(&app.doc);
        let line = "kreate.ops.object.add_human(name=\"Ann\", skeleton=True)";
        app.run_script_line(line).unwrap();
        let [made, ..] = before.made(&app.doc);
        assert_eq!(made.len(), 2);
        assert_eq!(app.main_of(&made).as_deref(), Some("Ann"));
    }

    /// A script may print without end, and all that is kept is laid out for
    /// every picture of the console.
    #[test]
    fn the_console_keeps_what_can_be_read() {
        let mut app = crate::tests::app();
        app.say_in_console(LineKind::Note, "가나다");
        app.say_in_console(LineKind::Note, &"가".repeat(5_000));
        let log = &app.ui.console_log;
        assert_eq!(log[0].text, "가나다");
        assert!(log[1].text.ends_with("가… (+1000)"));
        assert!(log[1].text.chars().count() < 4_020);
        for i in 0..5_000 {
            app.say_in_console(LineKind::Note, &i.to_string());
        }
        let log = &app.ui.console_log;
        assert!((1_000..=1_250).contains(&log.len()), "{}", log.len());
        assert_eq!(log[log.len() - 1].text, "4999");
        assert_eq!(log[log.len() - 1_000].text, "4000");
    }

    #[test]
    fn a_measure_comes_without_the_noise_of_its_mesh() {
        for x in [
            1.2,
            0.6,
            0.04,
            2.4,
            16.1,
            -0.0355,
            0.000_5,
            0.000_012_3,
            0.0,
            1000.0,
        ] {
            assert_eq!(tidy(f64::from(x as f32)), x);
        }
        assert_eq!(tidy(12_345.678_901_2), 12_345.678_901);
        assert!(tidy(f64::INFINITY).is_infinite());
    }

    #[test]
    fn lines_are_written_anew_in_a_script_that_stopped() {
        let source = "a = 1\nfor i in range(3):\n    kreate.ops.a(v=i)\n    kreate.ops.b()";
        let fixed = |fixes: serde_json::Value| mend(source, &fixes, true);
        assert_eq!(
            fixed(json!([{ "line": 3, "text": "kreate.ops.c(v=i)" }])).unwrap(),
            "a = 1\nfor i in range(3):\n    kreate.ops.c(v=i)\n    kreate.ops.b()",
            "set in as the line it replaces"
        );
        let as_sent = mend(source, &json!({ "line": 3, "text": "x = 1" }), false);
        assert!(as_sent.unwrap().contains("(3):\nx = 1\n    kreate"));
        assert_eq!(
            fixed(json!([{ "line": 1, "text": "" }, { "line": 4, "text": "    x = 1\n    kreate.ops.b(v=x)" }]))
                .unwrap(),
            "\nfor i in range(3):\n    kreate.ops.a(v=i)\n    x = 1\n    kreate.ops.b(v=x)"
        );
        assert!(fixed(json!([{ "line": 5, "text": "" }]))
            .unwrap_err()
            .contains("lines 1 to 4"));
        assert!(fixed(json!([{ "line": 0, "text": "" }])).is_err());
        assert!(fixed(json!([])).unwrap_err().contains("list"));
        assert!(fixed(json!("x")).unwrap_err().contains("list"));
    }
}
