//! The side panels that talk to the outside: the asset browser's library,
//! downloads and imports, and the chat panel's
//! conversation and the turns it can undo.

use super::*;

impl App {
    /// The asset browser: lists asked for, pictures and downloads arrived.
    pub(super) fn serve_assets(&mut self) {
        use kreate::assets::{Event, Kind, Source};
        let Some(library) = &mut self.assets else {
            return;
        };
        let source = Source::ALL
            .get(self.ui.asset_source)
            .copied()
            .unwrap_or(Source::Local);
        let kind = Kind::ALL
            .get(self.ui.asset_kind)
            .copied()
            .unwrap_or(Kind::Model);
        if std::mem::take(&mut self.ui.asset_list_wanted) {
            self.ui.asset_busy = Some(self.ui.catalog.format(
                "asset-loading",
                kreate_i18n::TextKind::Ui,
                &[],
            ));
            self.ui.asset_key_held = match source {
                Source::Sketchfab => kreate::sketchfab::token().is_some(),
                _ => kreate::assets::polypizza_key().is_some(),
            };
            library.list(
                source,
                kind,
                self.ui.asset_folders.clone(),
                self.ui.asset_query.clone(),
            );
        }
        for id in std::mem::take(&mut self.ui.asset_wanted) {
            if let Some(entry) = self.ui.asset_entries.iter().find(|e| e.id == id) {
                library.thumbnail(entry);
                self.ui.asset_asked.insert(id);
            }
        }
        let mut ready = Vec::new();
        let mut changed = false;
        for event in library.poll() {
            changed = true;
            match event {
                Event::Listed {
                    source: s,
                    kind: k,
                    result,
                } => {
                    // A list for a choice since changed is not the one shown.
                    if (s, k) != (source, kind) {
                        continue;
                    }
                    self.ui.asset_busy = None;
                    match result {
                        Ok(entries) => {
                            self.ui.asset_error = None;
                            self.ui.asset_entries = entries;
                        }
                        Err(why) => self.ui.asset_error = Some(why),
                    }
                }
                Event::Thumbnail { id, image } => {
                    if let Some(image) = image {
                        self.ui.asset_incoming.push((id, image));
                    }
                }
                Event::Progress(said) => {
                    let (key, count) = said.split_once('|').unwrap_or((said.as_str(), ""));
                    self.ui.asset_busy = Some(self.ui.catalog.format(
                        key,
                        kreate_i18n::TextKind::Ui,
                        &[("count", count)],
                    ));
                }
                Event::Fetched { entry, result } => {
                    self.ui.asset_fetching.remove(&entry.id);
                    self.ui.asset_busy = None;
                    // A made model joins the list it will be found in again.
                    if entry.source == Source::Generated {
                        self.ui.asset_generating = false;
                        if source == Source::Generated {
                            self.ui.asset_list_wanted = true;
                        }
                    }
                    match *result {
                        Ok(r) => ready.push((*entry, r)),
                        Err(why) => {
                            for wish in self.asset_wishes.remove(&entry.id).unwrap_or_default() {
                                self.tell(wish, Err(why.clone()));
                            }
                            self.ui.asset_error = Some(why);
                        }
                    }
                }
            }
        }
        for (entry, r) in ready {
            self.add_asset(&entry, r);
        }
        if changed {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
    }

    /// An asset's files are on the disk: add it as its kind says.
    pub(super) fn add_asset(
        &mut self,
        entry: &kreate::assets::Entry,
        ready: kreate::assets::Ready,
    ) {
        use kreate::assets::Ready;
        let mut wishes = self.asset_wishes.remove(&entry.id).unwrap_or_default();
        if wishes.is_empty() {
            wishes.push(ImportWish::default());
        }
        let credit = entry.credit();
        for wish in &mut wishes {
            wish.credit = credit.clone();
        }
        match ready {
            Ready::Model(path) => {
                // One thing, by the name it was chosen by: its file may call
                // it Object_4 and have it in nine pieces.
                for wish in &mut wishes {
                    wish.name.get_or_insert_with(|| entry.name.clone());
                }
                self.read_in_background(&path, false, wishes);
                // Said where the user will see it, and in the console, which
                // keeps it: a CC-BY model is theirs to use if they credit it.
                if let Some(credit) = credit {
                    let line = self.ui.catalog.format(
                        "asset-credit-owed",
                        kreate_i18n::TextKind::Ui,
                        &[("credit", credit.as_str())],
                    );
                    self.ui.console_log.push(kreate_ui::console::ConsoleLine {
                        text: line.clone(),
                        kind: kreate_ui::console::LineKind::Note,
                    });
                    self.status(&line);
                }
            }
            // A material or a sky is there now; a model when it is read.
            Ready::Hdri(path) => {
                let before = self.history.cursor();
                let there = self.set_world_image_from(&path);
                self.done_for_assistant(before);
                let told = there.map(|name| serde_json::json!({ "sky": name }));
                for wish in wishes {
                    self.tell(wish, told.clone());
                }
            }
            Ready::Material(maps) => {
                let before = self.history.cursor();
                let onto: Vec<String> = wishes.iter().flat_map(|w| w.onto.clone()).collect();
                let there = self.add_material_asset(&entry.name, &maps, &onto);
                self.done_for_assistant(before);
                for wish in wishes {
                    self.tell(wish, there.clone());
                }
            }
        }
    }

    /// A material made of texture maps — colour, and roughness, metal and a
    /// normal map when there are — as a node graph, put on the active object.
    ///
    /// The images and the material are added outside the history, as an image
    /// picked for a material is; putting it on the object is the undo step.
    ///
    /// `onto` names what it goes on instead; what it answers is what it is
    /// called and what it is on.
    pub(super) fn add_material_asset(
        &mut self,
        name: &str,
        maps: &kreate::assets::Maps,
        onto: &[String],
    ) -> Result<serde_json::Value, String> {
        let made = kreate::assets::material_from_maps(&mut self.doc, name, maps);
        let uid = made.and_then(|material| self.doc.material_uid(material));
        let Some(uid) = uid else {
            let why = format!("cannot read the colour map of {name}");
            self.status(&why);
            return Err(why);
        };
        let uid = uid.raw().to_string();
        let mut told = serde_json::json!({ "material": name, "uid": uid });
        if !onto.is_empty() {
            // As a script's line does it: each by its name, or by a pattern.
            let named: Vec<String> = onto
                .iter()
                .map(|n| serde_json::json!(n).to_string())
                .collect();
            let line = format!(
                "kreate.ops.material.link(uid=\"{uid}\", objects=[{}])",
                named.join(", ")
            );
            for done in self.run_script_reporting(&line) {
                done.result?;
            }
            told["on"] = serde_json::json!(onto);
            self.status(&format!("{name} is on {}", onto.join(", ")));
            return Ok(told);
        }
        let active = self.doc.selection.active.and_then(|id| self.doc.object(id));
        let on = active
            .filter(|o| matches!(o.data, kreate_scene::document::ObjectData::Mesh(_)))
            .map(|o| o.name.clone());
        if let Some(on) = on {
            let mut params = PropertyMap::new();
            params.set("slot", PropertyValue::Int(0));
            params.set("uid", PropertyValue::Text(uid));
            self.run_op("material.link", params);
            self.status(&format!("{name} is on the active object"));
            told["on"] = serde_json::json!([on]);
        } else {
            self.status(&format!(
                "made the material {name}; select a mesh and choose it in the Material tab"
            ));
            told["on"] = serde_json::json!([]);
        }
        Ok(told)
    }

    /// The panel's view of what the assistant can be asked for: its models
    /// and efforts, and which of each is picked.
    pub(super) fn publish_chat_choices(&mut self) {
        let Some(chat) = &self.chat else { return };
        self.ui.chat_models = chat.model_names();
        self.ui.chat_model = chat.model_index();
        self.ui.chat_efforts = chat.effort_names();
        self.ui.chat_effort = chat.effort_index();
        self.redraw.set(RedrawReason::UI);
    }

    /// An answer has ended: how long it took and, where the assistant's
    /// program counts them, the tokens — with their cost when an API key
    /// paid for them. Nothing after one that failed or was stopped.
    fn note_chat_usage(&mut self, failed: bool, keyed: bool) {
        use kreate_ui::chat::{ChatMessage, ChatRole};
        let (sent, usage) = (self.chat_sent.take(), self.chat_usage.take());
        let Some(sent) = sent else { return };
        if failed {
            return;
        }
        let seconds = sent.elapsed().as_secs();
        let clock = if seconds >= 60 {
            format!("{}:{:02}", seconds / 60, seconds % 60)
        } else {
            format!("{seconds} s")
        };
        let short = |n: u64| {
            if n >= 1000 {
                format!("{:.1}k", n as f64 / 1000.0)
            } else {
                n.to_string()
            }
        };
        let mut parts = vec![self.ui.catalog.format(
            "chat-usage-time",
            kreate_i18n::TextKind::Ui,
            &[("time", clock.as_str())],
        )];
        if let Some((input, output, cost)) = usage {
            parts.push(self.ui.catalog.format(
                "chat-usage-tokens",
                kreate_i18n::TextKind::Ui,
                &[
                    ("input", short(input).as_str()),
                    ("output", short(output).as_str()),
                ],
            ));
            // What a signed-in account's plan covers is not a bill.
            if let (Some(cost), true) = (cost, keyed) {
                parts.push(format!("${cost:.3}"));
            }
        }
        self.ui.chat_log.push(ChatMessage {
            role: ChatRole::Note,
            text: parts.join(" · "),
        });
    }

    /// Says something to the assistant from the chat panel, with what is
    /// attached: at any time. What it cannot hear in the middle of an answer
    /// is said when that has ended.
    pub(super) fn chat_send(&mut self, text: String) {
        let files = std::mem::take(&mut self.chat_attachments);
        let said = kreate::attach::Said { words: text, files };
        match self.chat_waiting.take() {
            // In the order it was said.
            Some(before) => self.chat_waiting = Some(before.and(said)),
            None => self.say(said),
        }
        self.publish_chat();
        self.save_chat();
    }

    fn say(&mut self, said: kreate::attach::Said) {
        use kreate::claude::Sent;
        use kreate_ui::chat::{ChatMessage, ChatRole};
        // What the person is looking at, sent with the words so "this" and
        // "the selected one" mean something without a question first; the
        // log shows the words alone.
        let words = format!("{}\n\n{}", said.words, self.chat_context());
        let Some(chat) = &mut self.chat else {
            self.unsay(said);
            return;
        };
        match chat.send(&words, &said.files) {
            Ok(Sent::Later) => self.chat_waiting = Some(said),
            Ok(sent) => {
                self.ui.chat_log.push(ChatMessage {
                    role: ChatRole::User,
                    text: as_shown(&said),
                });
                if sent == Sent::Begun {
                    self.ui.chat_work.doing = Default::default();
                    self.chat_streaming = None;
                    self.chat_sent = Some(std::time::Instant::now());
                    self.chat_usage = None;
                    self.chat_turns.push(ChatTurn {
                        start: self.history.cursor(),
                        end: None,
                        objects: self.doc.objects().map(|(_, o)| o.uid.raw()).collect(),
                    });
                }
            }
            // Kept (both typed prompt and attachments), so a message that could
            // not go can be edited or retried immediately without retyping.
            Err(e) => {
                self.unsay(said);
                self.ui.chat_log.push(ChatMessage {
                    role: ChatRole::Error,
                    text: e,
                });
            }
        }
    }

    /// Puts what was not said back in the box, before what has been typed
    /// there since.
    fn unsay(&mut self, said: kreate::attach::Said) {
        let typed = std::mem::take(&mut self.ui.chat_input);
        self.ui.chat_input = match typed.trim() {
            "" => said.words,
            typed => format!("{}\n{typed}", said.words),
        };
        self.chat_attachments.splice(0..0, said.files);
    }

    /// What waits for the answer to end goes back in the box.
    pub(super) fn chat_take_back(&mut self) {
        if let Some(said) = self.chat_waiting.take() {
            self.unsay(said);
        }
        self.publish_chat();
    }

    /// Puts the conversation away: nothing of it is shown or under way, and
    /// what comes next has a page of its own among those kept.
    pub(super) fn clear_chat(&mut self) {
        self.ui.chat_log.clear();
        self.ui.chat_work = Default::default();
        self.chat_turns.clear();
        self.chat_streaming = None;
        self.chat_sent = None;
        self.chat_usage = None;
        self.chat_record = None;
        self.chat_take_back();
    }

    /// The panel's view of the answer under way, and of what is yet to be
    /// said.
    fn publish_chat(&mut self) {
        self.ui.chat_busy = self.chat.as_ref().is_some_and(|chat| chat.busy());
        self.ui.chat_work.waiting = self.chat_waiting.as_ref().map(as_shown);
        self.publish_chat_attachments();
    }

    /// Has the assistant get ready while somebody begins to type to it.
    pub(super) fn watch_chat_box(&mut self) {
        use kreate_ui::chat::ChatAccount;
        if self.ui.chat_input.trim().is_empty() {
            self.chat_ready = false;
        } else if !self.chat_ready && matches!(self.ui.chat_account, ChatAccount::SignedIn { .. }) {
            self.chat_ready = true;
            if let Some(chat) = &mut self.chat {
                chat.get_ready();
            }
        }
    }

    /// Brief active-object CAD feature count and mesh element selection summary
    /// (counts, world-space centroid, and average normal) read straight off
    /// `MeshData` without decoding a `BMesh`.
    fn active_selection_brief(&self) -> Option<String> {
        use kreate_mesh::{selection, Domain};

        let active_id = self.doc.selection.active?;
        let obj = self.doc.object(active_id)?;
        let mut parts = Vec::new();
        if !obj.features.is_empty() {
            parts.push(format!("{} CAD features", obj.features.len()));
        }
        if let Some(mesh) = obj.mesh().and_then(|m| self.doc.mesh(m)) {
            let sel_v = selection::selected(mesh, Domain::Point);
            let sel_e = selection::selected(mesh, Domain::Edge);
            let sel_f = selection::selected(mesh, Domain::Face);
            if !sel_v.is_empty() || !sel_e.is_empty() || !sel_f.is_empty() {
                parts.push(format!(
                    "mesh selection {}/{} verts, {}/{} edges, {}/{} faces",
                    sel_v.len(),
                    mesh.num_verts(),
                    sel_e.len(),
                    mesh.num_edges(),
                    sel_f.len(),
                    mesh.num_faces()
                ));
                let world = self.doc.world_transform(active_id);
                let positions = mesh.positions();
                let mut sum = kreate_math::DVec3::ZERO;
                let mut count = 0usize;
                if !sel_v.is_empty() {
                    for &v in &sel_v {
                        if let Some(p) = positions.get(v as usize) {
                            sum += world.transform_point3(p.as_dvec3());
                            count += 1;
                        }
                    }
                } else if !sel_f.is_empty() {
                    for &f in &sel_f {
                        for &v in mesh.face_verts(f) {
                            if let Some(p) = positions.get(v as usize) {
                                sum += world.transform_point3(p.as_dvec3());
                                count += 1;
                            }
                        }
                    }
                } else {
                    let edges = mesh.edges();
                    for &e in &sel_e {
                        if let Some(&[a, b]) = edges.get(e as usize) {
                            for v in [a, b] {
                                if let Some(p) = positions.get(v as usize) {
                                    sum += world.transform_point3(p.as_dvec3());
                                    count += 1;
                                }
                            }
                        }
                    }
                }
                if count > 0 {
                    let c = sum / count as f64;
                    parts.push(format!(
                        "selection center ({:.4}, {:.4}, {:.4})",
                        c.x, c.y, c.z
                    ));
                }
                if !sel_f.is_empty() {
                    let normal_mat = world.matrix3.inverse().transpose();
                    let mut n_sum = kreate_math::DVec3::ZERO;
                    for &f in &sel_f {
                        let ring = mesh.face_verts(f);
                        if ring.len() >= 3 {
                            let mut local_n = kreate_math::Vec3::ZERO;
                            let p0 = positions[ring[0] as usize];
                            for i in 1..ring.len() - 1 {
                                let p1 = positions[ring[i] as usize];
                                let p2 = positions[ring[i + 1] as usize];
                                local_n += (p1 - p0).cross(p2 - p0);
                            }
                            n_sum += normal_mat * local_n.as_dvec3();
                        }
                    }
                    if let Some(n) = n_sum.try_normalize() {
                        parts.push(format!("avg normal ({:.3}, {:.3}, {:.3})", n.x, n.y, n.z));
                    }
                }
            }
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// The document as the person sees it now, in a line for the assistant:
    /// the mode, the active object, what is selected, the file, and whether
    /// changes wait for their approval.
    pub(super) fn chat_context(&self) -> String {
        let doc = &self.doc;
        let active = doc
            .selection
            .active
            .and_then(|id| doc.object(id))
            .map(|o| o.name.clone());
        let selected: Vec<String> = doc
            .objects()
            .filter(|(id, _)| doc.selection.contains(*id))
            .take(12)
            .map(|(_, o)| o.name.clone())
            .collect();
        let more = doc.selection.objects.len().saturating_sub(selected.len());
        // i18n-exempt: written for the assistant, not shown to the person
        let mut line = format!(
            "[Kreate now: mode {}, active {}, selected [{}{}], {} objects, file {}",
            self.op_ctx.mode.tag(),
            active.as_deref().unwrap_or("none"),
            selected.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            },
            doc.objects().count(),
            self.file
                .path()
                .map_or("unsaved".to_string(), |p| p.display().to_string()),
        );
        if let Some(brief) = self.active_selection_brief() {
            line.push_str(", ");
            line.push_str(&brief);
        }
        if self.ui.chat_approve {
            line.push_str(", changes wait for the person's approval");
        }
        line.push(']');
        line
    }

    /// Attaches a structured snapshot (`selection.md`) of the current 3D
    /// selection — selected objects, world bounds, CAD feature counts, and
    /// active mesh element indices/centroid/normal — to the next chat message.
    pub(super) fn attach_selection_to_chat(&mut self) {
        use kreate_mesh::{selection, Domain};
        use std::fmt::Write as _;

        // i18n-exempt: structured context attachment written for the AI assistant
        let mut md = String::new();
        let _ = writeln!(md, "# Kreate 3D Selection Snapshot");
        let _ = writeln!(md, "- Mode: `{}`", self.op_ctx.mode.tag());
        if let Some(brief) = self.active_selection_brief() {
            let _ = writeln!(md, "- Active summary: {brief}");
        }

        let mut listed = 0usize;
        for (id, obj) in self.doc.objects() {
            if !self.doc.selection.contains(id) {
                continue;
            }
            listed += 1;
            if listed > 24 {
                let _ = writeln!(md, "- …and additional selected objects");
                break;
            }
            let is_active = self.doc.selection.active == Some(id);
            let _ = write!(
                md,
                "- Object `{}`{} (modifiers: {}, CAD features: {}",
                obj.name,
                if is_active { " [active]" } else { "" },
                obj.modifiers.len(),
                obj.features.len()
            );
            if let Some((lo, hi)) = self.doc.object_world_bounds(id) {
                let size = hi - lo;
                let _ = write!(
                    md,
                    ", world bounds ({:.4}, {:.4}, {:.4})..({:.4}, {:.4}, {:.4}), size ({:.4}, {:.4}, {:.4})",
                    lo.x, lo.y, lo.z, hi.x, hi.y, hi.z, size.x, size.y, size.z
                );
            }
            let _ = writeln!(md, ")");

            if is_active {
                if let Some(mesh) = obj.mesh().and_then(|m| self.doc.mesh(m)) {
                    let sel_v = selection::selected(mesh, Domain::Point);
                    let sel_e = selection::selected(mesh, Domain::Edge);
                    let sel_f = selection::selected(mesh, Domain::Face);
                    let sample = |ids: &[u32]| -> String {
                        let head: Vec<String> =
                            ids.iter().take(16).map(ToString::to_string).collect();
                        if ids.len() > 16 {
                            format!("[{}, … +{}]", head.join(", "), ids.len() - 16)
                        } else {
                            format!("[{}]", head.join(", "))
                        }
                    };
                    if !sel_f.is_empty() {
                        let _ = writeln!(md, "  - Selected face indices: {}", sample(&sel_f));
                    }
                    if !sel_e.is_empty() {
                        let _ = writeln!(md, "  - Selected edge indices: {}", sample(&sel_e));
                    }
                    if !sel_v.is_empty() {
                        let _ = writeln!(md, "  - Selected vertex indices: {}", sample(&sel_v));
                    }
                }
            }
        }
        if listed == 0 {
            let _ = writeln!(md, "- No objects currently selected.");
        }

        if let Ok(attachment) =
            kreate::attach::Attachment::from_bytes("selection.md".to_string(), md.into_bytes())
        {
            self.chat_attachments.retain(|a| a.name != "selection.md");
            self.chat_attachments.push(attachment);
            self.publish_chat_attachments();
        }
    }

    /// The panel's view of what goes with the next message.
    pub(super) fn publish_chat_attachments(&mut self) {
        self.ui.chat_attachments = self
            .chat_attachments
            .iter()
            .map(|a| kreate_ui::chat::ChatAttachment {
                name: a.name.clone(),
                detail: a.describe(),
            })
            .collect();
        self.redraw.set(RedrawReason::UI);
    }

    /// Adds files to the next chat message. One that cannot go is said in
    /// the conversation, and the rest still go.
    pub(super) fn attach_to_chat(
        &mut self,
        attachments: Vec<Result<kreate::attach::Attachment, String>>,
    ) {
        use kreate_ui::chat::{ChatMessage, ChatRole};
        for a in attachments {
            match a {
                Ok(a) => self.chat_attachments.push(a),
                Err(e) => self.ui.chat_log.push(ChatMessage {
                    role: ChatRole::Error,
                    text: e,
                }),
            }
        }
        self.publish_chat_attachments();
    }

    /// The chat panel's Attach button.
    pub(super) fn pick_chat_attachments(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter(
                "Pictures, PDFs and text",
                &[
                    "png", "jpg", "jpeg", "gif", "webp", "pdf", "txt", "md", "json", "csv", "obj",
                    "gltf", "usda",
                ],
            )
            .add_filter("All files", &["*"])
            .set_title("Attach")
            .pick_files()
        else {
            return;
        };
        let read = paths
            .iter()
            .map(|p| kreate::attach::Attachment::from_path(p))
            .collect();
        self.attach_to_chat(read);
    }

    /// Ctrl+V in the chat's box: files copied in the file manager, or a
    /// picture — a screenshot, an image copied from a browser.
    pub(super) fn paste_into_chat(&mut self) {
        let Ok(mut clipboard) = arboard::Clipboard::new() else {
            return;
        };
        if let Ok(paths) = clipboard.get().file_list() {
            if !paths.is_empty() {
                let read = paths
                    .iter()
                    .map(|p| kreate::attach::Attachment::from_path(p))
                    .collect();
                self.attach_to_chat(read);
                return;
            }
        }
        if let Ok(image) = clipboard.get_image() {
            let n = self
                .chat_attachments
                .iter()
                .filter(|a| a.is_image())
                .count()
                + 1;
            let pasted = kreate::attach::Attachment::from_rgba(
                format!("pasted-{n}"),
                image.width as u32,
                image.height as u32,
                image.bytes.into_owned(),
            );
            self.attach_to_chat(vec![pasted]);
        }
    }

    /// Moves what Claude has said since the last wake into the panel.
    pub(super) fn serve_chat(&mut self) {
        let events = self.chat.as_mut().map(|chat| chat.poll());
        if let Some(events) = events.filter(|events| !events.is_empty()) {
            self.chat_heard(events);
        }
    }

    /// Shows what came from the assistant.
    pub(super) fn chat_heard(&mut self, events: Vec<kreate::claude::Event>) {
        use kreate::claude::Event;
        use kreate_ui::chat::{ChatDoing, ChatMessage, ChatRole};
        let mut answered = false;
        let mut failed = false;
        let provider = self.chat.as_ref().map(|chat| chat.provider());
        let service = provider.and_then(|p| p.service());
        let mut log_dirty = false;
        for event in events {
            answered |= matches!(event, Event::Done(_));
            failed |= matches!(event, Event::Done(Some(_)));
            let (role, text) = match event {
                // What it says after this it says anew.
                Event::Usage {
                    input,
                    output,
                    cost,
                } => {
                    self.chat_streaming = None;
                    log_dirty = true;
                    self.chat_usage = Some((input, output, cost));
                    continue;
                }
                Event::Session(_) | Event::Done(None) => {
                    self.chat_streaming = None;
                    log_dirty = true;
                    continue;
                }
                Event::Thinking(words) => {
                    self.chat_streaming = None;
                    self.ui.chat_work.thinks(&words);
                    continue;
                }
                Event::Calling(tool) => {
                    self.chat_streaming = None;
                    self.ui.chat_work.doing = ChatDoing::Calling(tool);
                    continue;
                }
                // A streamed reply: onto the end of what it is saying, while
                // it is still saying it.
                Event::TextPart(part) => {
                    self.ui.chat_work.doing = ChatDoing::Working;
                    log_dirty = true;
                    let log = &mut self.ui.chat_log;
                    if let Some(entry) = self.chat_streaming.and_then(|at| log.get_mut(at)) {
                        entry.text.push_str(&part);
                        continue;
                    }
                    // A break sets these words off from none before them.
                    let text = part.trim_start_matches('\n').to_string();
                    if !text.is_empty() {
                        self.chat_streaming = Some(log.len());
                        let role = ChatRole::Claude;
                        log.push(ChatMessage { role, text });
                    }
                    continue;
                }
                Event::Account(account) => {
                    use kreate::claude::Account;
                    use kreate_ui::chat::ChatAccount;
                    // A sign-in waiting on the browser keeps its box until it
                    // ends, whatever an earlier question answers.
                    if self.chat.as_ref().is_some_and(|chat| chat.signing_in()) {
                        continue;
                    }
                    // An API key (saved or environment) is managed under API keys,
                    // not signed out of; EXAONE and Ollama have no CLI account.
                    self.ui.chat_leaves = provider.is_some_and(|provider| {
                        provider != kreate::claude::Provider::Exaone
                            && service.is_some()
                            && kreate::ai_api::api_key_for(provider).is_none()
                    });
                    self.ui.chat_account = match account {
                        Account::Checking => ChatAccount::Checking,
                        Account::SignedOut => ChatAccount::SignedOut,
                        Account::Unavailable(why) => ChatAccount::Unavailable(why),
                        Account::SignedIn {
                            email,
                            organisation,
                            plan,
                        } => ChatAccount::SignedIn {
                            email,
                            detail: [organisation, plan.map(|p| format!("({p})"))]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(" "),
                        },
                    };
                    continue;
                }
                Event::Models(_) => {
                    self.publish_chat_choices();
                    continue;
                }
                Event::SignInUrl(url) => {
                    self.ui.chat_account = kreate_ui::chat::ChatAccount::SigningIn {
                        url: Some(url),
                        terminal: false,
                    };
                    continue;
                }
                Event::SignedIn(None) => {
                    self.ui.chat_account = kreate_ui::chat::ChatAccount::Checking;
                    continue;
                }
                Event::SignedIn(Some(why)) if why == "stopped" => {
                    self.ui.chat_account = kreate_ui::chat::ChatAccount::Checking;
                    continue;
                }
                Event::SignedIn(Some(why)) => {
                    self.ui.chat_account = kreate_ui::chat::ChatAccount::Checking;
                    log_dirty = true;
                    (ChatRole::Error, why)
                }
                Event::Text(text) => {
                    log_dirty = true;
                    (ChatRole::Claude, text)
                }
                Event::Tool { name, detail } if detail.is_empty() => {
                    log_dirty = true;
                    (ChatRole::Tool, name)
                }
                Event::Tool { name, detail } => {
                    log_dirty = true;
                    (ChatRole::Tool, format!("{name}: {detail}"))
                }
                Event::ToolError(text) => {
                    log_dirty = true;
                    (ChatRole::Error, text)
                }
                Event::Done(Some(why)) if why == "stopped" => {
                    log_dirty = true;
                    (ChatRole::Note, self.ui.catalog.get("chat-stopped"))
                }
                Event::Done(Some(why)) => {
                    log_dirty = true;
                    (ChatRole::Error, why)
                }
            };
            self.ui.chat_log.push(ChatMessage { role, text });
            self.ui.chat_work.doing = ChatDoing::Working;
            self.chat_streaming = None;
        }
        if answered {
            self.finish_chat_turn();
            let keyed = service.is_some_and(|s| kreate::ai_keys::key(s).is_some());
            self.note_chat_usage(failed, keyed);
            match self.chat_waiting.take() {
                // It was meant to come after an answer there is not: the
                // person decides what becomes of it.
                Some(said) if failed => self.unsay(said),
                Some(said) => self.say(said),
                None => {}
            }
        }
        self.publish_chat();
        // Kept as it goes, so a crash mid-answer loses nothing said. Written
        // off-thread and only when the log actually changed (and never on
        // every streamed fragment).
        if answered || (log_dirty && self.chat_streaming.is_none()) {
            self.save_chat();
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// An answer has ended: what it did to the document, said under it with
    /// a button that takes it all back. Nothing is said for an answer that
    /// changed nothing.
    pub(super) fn finish_chat_turn(&mut self) {
        use kreate_ui::chat::{ChatMessage, ChatRole};
        let end = self.history.cursor();
        let Some((index, turn)) = self
            .chat_turns
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, t)| t.end.is_none())
        else {
            return;
        };
        turn.end = Some(end);
        if end <= turn.start {
            return;
        }
        let now: std::collections::HashSet<u64> =
            self.doc.objects().map(|(_, o)| o.uid.raw()).collect();
        let added = now.difference(&turn.objects).count().to_string();
        let removed = turn.objects.difference(&now).count().to_string();
        let steps = (end - turn.start).to_string();
        let text = self.ui.catalog.format(
            "chat-turn",
            kreate_i18n::TextKind::Ui,
            &[
                ("steps", steps.as_str()),
                ("added", added.as_str()),
                ("removed", removed.as_str()),
            ],
        );
        self.ui.chat_log.push(ChatMessage {
            role: ChatRole::Turn(index),
            text,
        });
    }

    /// Takes back everything one answer did, if nothing has been done since:
    /// undoing past later edits of the user's would take those too.
    pub(super) fn revert_chat_turn(&mut self, index: usize) {
        use kreate_ui::chat::{ChatMessage, ChatRole};
        let Some(turn) = self.chat_turns.get(index) else {
            return;
        };
        let (start, end) = (turn.start, turn.end.unwrap_or(turn.start));
        let message = if self.history.cursor() != end || self.history.entries().len() < end {
            self.ui.catalog.get("chat-turn-later")
        } else {
            while self.history.cursor() > start {
                if !self.history.undo(&mut self.doc) {
                    break;
                }
            }
            self.collab_after_undo();
            self.edit.clear();
            self.redraw.set(RedrawReason::SCENE_CHANGED);
            // Done once: the button goes, and the line says what happened.
            for m in &mut self.ui.chat_log {
                if m.role == ChatRole::Turn(index) {
                    m.role = ChatRole::Note;
                }
            }
            if let Some(turn) = self.chat_turns.get_mut(index) {
                turn.end = Some(start);
            }
            let steps = (end - start).to_string();
            self.ui.catalog.format(
                "chat-turn-reverted",
                kreate_i18n::TextKind::Ui,
                &[("steps", steps.as_str())],
            )
        };
        self.ui.chat_log.push(ChatMessage {
            role: ChatRole::Note,
            text: message,
        });
    }
}

/// A message as the conversation keeps it: the words, then what went with
/// them, by name.
fn as_shown(said: &kreate::attach::Said) -> String {
    let words = Some(said.words.clone()).filter(|words| !words.is_empty());
    // i18n-exempt: a file's own name
    let files = said.files.iter().map(|a| format!("[{}]", a.name));
    words
        .into_iter()
        .chain(files)
        .collect::<Vec<_>>()
        .join("\n")
}
