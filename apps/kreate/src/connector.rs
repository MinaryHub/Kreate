//! What `kreate-mcp` asks of the open document, answered on the main
//! thread: the bridge's requests, served by method — the scene and a mesh
//! as the connector sees them, scripts, captures, the clock, assets, the
//! checks — and the JSON each comes back as. See `kreate::bridge` for the
//! wire, and `kreate-mcp` for the tools these methods stand behind.

use super::*;
use kreate_math::DAffine3;
use kreate_ops::ops::anim::NlaStripParams;
use kreate_ops::program::Value as Called;
use kreate_ops::script::{fits, objects_called};
use kreate_reflect::OpParams as _;
use std::collections::HashSet;

/// How near counts as touching, whether to measure it exactly, the objects
/// asked about — all of them when not named — and how long it may take.
type OverlapCheck = (
    f64,
    bool,
    Option<Vec<kreate_scene::ObjectId>>,
    std::time::Duration,
);

/// The reference picture, the view it is of, which side that is, and the
/// meshes to draw the outline of.
type SilhouetteCheck = (
    String,
    String,
    kreate::silhouette::Side,
    Vec<(Arc<MeshData>, DAffine3)>,
);

impl App {
    /// Answers every request waiting since the last wake.
    pub(super) fn serve_bridge(&mut self) {
        let Some(bridge) = self.bridge.as_ref() else {
            return;
        };
        for request in bridge.pending() {
            self.leave_preview();
            if let Some(held) = self.held_for_approval(&request.method, &request.params) {
                let since = self.news_for_assistant();
                self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                finish_bridge_request(request, since, held);
                continue;
            }
            // A search may wait on a slow source and on pictures: answered
            // from a thread of its own, the window going on meanwhile.
            // A height map takes Z-Image some seconds: answered from a
            // thread, with the file's path.
            if request.method == "height_map" {
                std::thread::spawn(move || {
                    let words = request
                        .params
                        .get("prompt")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let result = if words.is_empty() {
                        Err("`prompt` says what the surface is: skin, scales, bark…".to_string())
                    } else {
                        kreate::generate::height_map(&words, &|_| {}).map(|path| {
                            serde_json::json!({
                                "path": path.display().to_string(),
                                "next": "kreate.ops.image.open(path=..., color=False), then sculpt.displace_image(image=<uid>) on a mesh fine enough to carry it",
                            })
                        })
                    };
                    request.answer(result);
                });
                continue;
            }
            // And a movement up to minutes: the same way.
            if request.method == "motion" {
                std::thread::spawn(move || {
                    let made = kreate::movement::asked(&request.params);
                    request.answer(made);
                });
                continue;
            }
            // Which operators there are has nothing to do with the document.
            if request.method == "operators" {
                let registry = self.registry.clone();
                std::thread::spawn(move || {
                    let told = kreate::oplist::asked(&registry, &request.params);
                    request.answer(Ok(told));
                });
                continue;
            }
            if request.method == "assets" {
                let folders = self.ui.asset_folders.clone();
                std::thread::spawn(move || {
                    let result = assets_search(&request.params, &folders);
                    request.answer(result);
                });
                continue;
            }
            // What the person did since the assistant last heard, said with
            // this answer; then the mark moves past this call's own work.
            let since = self.news_for_assistant();
            if request.method == "render" {
                let text = |name: &str| {
                    request
                        .params
                        .get(name)
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                };
                let Some(path) = text("path") else {
                    finish_bridge_request(request, since, Err("`path` is required".into()));
                    continue;
                };
                if let Err(why) = self.may_write(std::path::Path::new(&path)) {
                    finish_bridge_request(request, since, Err(why));
                    continue;
                }
                let number = |key: &str, default: u64| {
                    request
                        .params
                        .get(key)
                        .and_then(|v| v.as_u64())
                        .unwrap_or(default)
                };
                let size = (number("width", 1920) as u32, number("height", 1080) as u32);
                let samples = number("samples", 128).clamp(1, 512) as u32;
                let limit = std::time::Duration::from_secs(number("time_limit", 110).clamp(1, 110));
                let camera = text("camera");
                self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                self.start_bridge_render(
                    request,
                    since,
                    camera.as_deref(),
                    (size, samples),
                    std::path::PathBuf::from(path),
                    limit,
                );
                continue;
            }
            if request.method == "overlaps" {
                match self.prepare_overlaps(&request.params) {
                    Ok((tolerance, exact, scope, limit)) => {
                        let doc = self.doc.clone();
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        std::thread::spawn(move || {
                            let out =
                                overlaps_json_on(&doc, tolerance, exact, scope.as_deref(), limit);
                            finish_bridge_request(request, since, Ok(out));
                        });
                    }
                    Err(e) => finish_bridge_request(request, since, Err(e)),
                }
                continue;
            }
            if request.method == "add_asset" {
                match self.prepare_add_asset(&request.params) {
                    Ok(asked) => {
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        self.look_up_asset(asked, Some((request, since)));
                    }
                    Err(e) => finish_bridge_request(request, since, Err(e)),
                }
                continue;
            }
            // Read on a thread of its own, as when the person imports a file,
            // and answered when it is there.
            if request.method == "import" {
                match self.prepare_import(&request.params) {
                    Ok((path, mut wish)) => {
                        wish.reply = Some((request, since));
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        self.read_in_background(&path, false, vec![wish]);
                    }
                    Err(e) => finish_bridge_request(request, since, Err(e)),
                }
                continue;
            }
            if request.method == "silhouette" {
                match self.prepare_silhouette(&request.params) {
                    Ok((path, view, side, meshes)) => {
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        std::thread::spawn(move || {
                            let res = silhouette_json_from(&path, &view, side, meshes);
                            finish_bridge_request(request, since, res);
                        });
                    }
                    Err(e) => finish_bridge_request(request, since, Err(e)),
                }
                continue;
            }
            if request.method == "proportions" {
                let meshes = self.collect_mesh_snapshot(&request.params);
                self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                std::thread::spawn(move || {
                    let res = proportions_json_from(meshes);
                    finish_bridge_request(request, since, res);
                });
                continue;
            }
            if request.method == "analyze_mesh" {
                match self.prepare_analyze_mesh(&request.params) {
                    Ok((name, mesh, world)) => {
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        std::thread::spawn(move || {
                            let out = analyze_mesh_json_from(&name, &mesh, &world);
                            finish_bridge_request(request, since, Ok(out));
                        });
                    }
                    Err(e) => finish_bridge_request(request, since, Err(e)),
                }
                continue;
            }
            if request.method == "rig_check" {
                match self.prepare_rig_check(&request.params) {
                    Ok((rig, degrees)) => {
                        let doc = self.doc.clone();
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        std::thread::spawn(move || {
                            let res = rig_check_json_from(&doc, rig, degrees);
                            finish_bridge_request(request, since, res);
                        });
                    }
                    Err(e) => finish_bridge_request(request, since, Err(e)),
                }
                continue;
            }
            let result = self.bridge_call(&request.method, &request.params);
            self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
            finish_bridge_request(request, since, result);
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Looks up what `asked` names, on a thread of its own, to be fetched when
    /// it is found: see `serve_resolved_assets`.
    pub(super) fn look_up_asset(
        &self,
        asked: AssetAsked,
        reply: Option<(kreate::bridge::Request, Option<serde_json::Value>)>,
    ) {
        let folders = self.ui.asset_folders.clone();
        let tx = self.resolved_assets.0.clone();
        let wake = self.import_wake.clone();
        std::thread::spawn(move || {
            let entry = kreate::assets::find_now(asked.source, asked.kind, &folders, &asked.id);
            let _ = tx.send(ResolvedAsset {
                reply,
                asked,
                entry,
            });
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    /// Completes background HTTP lookups spawned for bridge `"add_asset"` calls.
    pub(super) fn serve_resolved_assets(&mut self) {
        let mut arrived = Vec::new();
        while let Ok(item) = self.resolved_assets.1.try_recv() {
            arrived.push(item);
        }
        if arrived.is_empty() {
            return;
        }
        for item in arrived {
            let mut asked = item.asked;
            match (item.entry, item.reply) {
                (Err(why), Some((request, since))) => {
                    finish_bridge_request(request, since, Err(why));
                }
                // The person pressed Apply for it, and looks for it to come.
                (Err(why), None) => {
                    self.note_in_chat(why.clone());
                    self.tell(asked.wish, Err(why));
                }
                (Ok(entry), Some(reply)) if asked.waiting => {
                    asked.wish.reply = Some(reply);
                    self.fetch_asset(entry, asked.resolution, asked.wish);
                }
                (Ok(entry), reply) => {
                    let told = self.fetch_asset(entry, asked.resolution, asked.wish);
                    if let Some((request, since)) = reply {
                        finish_bridge_request(request, since, Ok(told));
                    }
                }
            }
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    pub(super) fn bridge_call(
        &mut self,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let text = |name: &str| {
            params
                .get(name)
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        // Every answer is about the document, and every edit goes to it.
        self.leave_preview();
        match method {
            "scene" => {
                let names = |key: &str| -> Vec<String> {
                    params
                        .get(key)
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let filter = SceneFilter {
                    names: names("objects"),
                    prefix: text("prefix").filter(|p| !p.is_empty()),
                    selected: params
                        .get("selected")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    limit: params
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize),
                    compact: params.get("compact").and_then(|v| v.as_bool()),
                };
                Ok(self.scene_json_with(&filter))
            }
            // The clock and what moves: read it, move it, play or stop it,
            // and switch a take on or off — a strip changed with its other
            // settings kept, which a script line naming only `mute` would
            // reset.
            "timeline" => {
                if let Some((id, changed)) = self.strip_asked(params)? {
                    self.doc.selection.clear();
                    self.doc.selection.add(id);
                    self.doc.selection.active = Some(id);
                    let before = self.history.cursor();
                    self.run_op(
                        "anim.nla_strip_set",
                        kreate_reflect::OpParams::to_map(&changed),
                    );
                    if self.history.cursor() == before {
                        return Err("the strip did not change".into());
                    }
                }
                if let Some(frame) = params.get("frame").and_then(|v| v.as_f64()) {
                    self.set_frame(frame);
                }
                if let Some(play) = params.get("play").and_then(|v| v.as_bool()) {
                    self.playing = play.then(std::time::Instant::now);
                    self.redraw.set(RedrawReason::PLAYING);
                }
                Ok(self.timeline_json())
            }
            "mesh" => {
                let name = text("object").unwrap_or_default();
                let world = text("space").as_deref() != Some("local");
                let selected = params
                    .get("selected")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let faces = params
                    .get("faces")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2000)
                    .clamp(1, 100_000) as usize;
                self.mesh_json(&name, world, selected, faces, limit)
            }
            "render" => Err(
                "render runs asynchronously through the bridge socket; use serve_bridge or action=render.image"
                    .into(),
            ),
            "overlaps" => {
                let (tolerance, exact, scope, limit) = self.prepare_overlaps(params)?;
                Ok(overlaps_json_on(
                    &self.doc,
                    tolerance,
                    exact,
                    scope.as_deref(),
                    limit,
                ))
            }
            "operators" => Ok(kreate::oplist::asked(&self.registry, params)),
            "sketch" => self.sketch_json(text("object").as_deref()),
            "drawing" => self.drawing_json(text("object").as_deref()),
            "sheet" => self.sheet_json(params),
            "measure" => {
                let names: Vec<String> = params
                    .get("objects")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let density = params.get("density").and_then(|v| v.as_f64());
                self.measure_json(&names, density)
            }
            "history" => {
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(20)
                    .clamp(1, 500) as usize;
                Ok(self.history_json(limit))
            }
            "run" => self.bridge_run(params),
            // An application action by its keymap id — `render.image`,
            // `render.animation`, `view.frame_all` — as if its key were pressed.
            // For what has no operator: a render goes on by itself, so this
            // starts it and `render_status` follows it.
            "action" => {
                let id = text("id").ok_or("`id` is required")?;
                self.dispatch(&Action {
                    op_id: id,
                    params: PropertyMap::new(),
                });
                Ok(json!({ "message": self.ui.status.clone().unwrap_or_default() }))
            }
            "render_status" => Ok(self.render_status()),
            "undo" | "redo" => {
                let steps = steps_of(params);
                for _ in 0..steps {
                    if method == "undo" {
                        self.undo();
                    } else {
                        self.redo();
                    }
                }
                self.redraw.set(RedrawReason::SCENE_CHANGED);
                Ok(json!({ "steps": steps, "history_position": self.history.cursor() }))
            }
            "capture" => self.capture(params),
            "context" => Ok(self.context_json()),
            // The studio the views and renders are lit and backed by.
            "environment" => {
                use kreate_render::studio::Preset;
                if let Some(room) = studio_asked(params)? {
                    kreate::shell::choose_environment(&mut self.ui, room);
                }
                Ok(json!({
                    "environment": self.ui.studio_preset.name(),
                    "choices": Preset::ALL.map(|p| p.name()),
                    // An HDRI of the user's own in use in the room's place.
                    "file": self.ui.environment_file.as_ref().map(|f| f.display().to_string()),
                }))
            }
            // The model's outline against a picture's, and where they differ.
            "silhouette" => {
                let (path, view, side, meshes) = self.prepare_silhouette(params)?;
                silhouette_json_from(&path, &view, side, meshes)
            }
            // A standing figure against a realistic adult's proportions.
            "proportions" => proportions_json_from(self.collect_mesh_snapshot(params)),
            // A mesh read for what a sculptor looks for, each with where.
            "analyze_mesh" => {
                let (name, mesh, world) = self.prepare_analyze_mesh(params)?;
                Ok(analyze_mesh_json_from(&name, &mesh, &world))
            }
            // Every bone bent in turn and the skin measured: what is torn,
            // where, and what no bone holds.
            "rig_check" => {
                let (rig, degrees) = self.prepare_rig_check(params)?;
                rig_check_json_from(&self.doc, rig, degrees)
            }
            // A model made by AI, added when it arrives — as an asset is.
            "generate" => {
                let request = Self::prepare_generate(params)?;
                if self.ui.asset_generating {
                    return Err("a model is being made already; one at a time".into());
                }
                let library = self
                    .assets
                    .as_ref()
                    .ok_or("the asset library is not running")?;
                let id = kreate::assets::made_id(&request);
                library.generate(request);
                self.ui.asset_generating = true;
                let wishes = self.asset_wishes.entry(id.clone()).or_default();
                wishes.push(Self::wish_of(params, &id));
                Ok(json!({
                    "message": "making it on Hugging Face: a minute or two; it is added to the scene when it arrives, and an answer after that says so"
                }))
            }
            "open" => {
                let path = text("path").ok_or("`path` is required")?;
                // The person is asked about this at File > Open; whoever asks
                // from outside has to have asked them.
                let known = params.get("discard_unsaved") == Some(&json!(true));
                if !known && self.file.is_modified(&self.doc) && self.doc.object_count() > 0 {
                    return Err("what is open has changes that are not saved, and opening another document loses them: save_file first, or ask the user and pass discard_unsaved=true".into());
                }
                self.load_from(std::path::Path::new(&path));
                let said = self.ui.status.clone().unwrap_or_default();
                if said.starts_with("cannot") {
                    Err(said)
                } else {
                    Ok(json!({ "message": said }))
                }
            }
            "assets" => assets_search(params, &self.ui.asset_folders),
            "add_asset" => {
                let asked = self.prepare_add_asset(params)?;
                let folders = &self.ui.asset_folders;
                let entry =
                    kreate::assets::find_now(asked.source, asked.kind, folders, &asked.id)?;
                Ok(self.fetch_asset(entry, asked.resolution, asked.wish))
            }
            "save" => {
                let path = self.path_to_save(params)?;
                self.save_to(path).map(|m| json!({ "message": m }))
            }
            "export" => {
                let path = text("path").ok_or("`path` is required")?;
                let path = std::path::Path::new(&path);
                let made = self.make_asked_export(path, params);
                self.write_export(path, made)
                    .map(|m| json!({ "message": m }))
            }
            "twin_patch" => {
                let uid = kreate::korchestra::apply_twin_patch(&mut self.ui.twin_states, params);
                self.redraw.set(RedrawReason::UI);
                Ok(json!({
                    "ok": uid.is_some(),
                    "entity_uid": uid,
                }))
            }
            "mhub_info" => Ok(json!({
                "app": "kreate",
                "version": kreate::version::VERSION,
                "open_file": self.file.path().map(|p| p.display().to_string()),
                "busy": self.rendering.is_some() || self.ui.chat_busy,
                "object_count": self.doc.object_count(),
                "capabilities": [
                    "step_export",
                    "single_object_step_export",
                    "snapshot",
                    "twin_patch",
                    "layer:mech"
                ],
            })),
            "mhub_artifact_export" => self.mhub_artifact_export(params),
            "mhub_snapshot" => self.mhub_snapshot(params),
            other => Err(format!("unknown method `{other}`")),
        }
    }

    /// Exports either one object (by numeric uid, entity_uid, or name) or the
    /// whole scene to `out_path` (STEP by default), returning URI + SHA-256 + metrics.
    fn mhub_artifact_export(
        &mut self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let out_path_str = params
            .get("out_path")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("`out_path` is required")?;
        let out_path = std::path::PathBuf::from(out_path_str);
        // As the file is called, where that names a format: whoever opens it
        // goes by that. And where it does not, as it is asked for.
        let ending = out_path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        let asked = params.get("format").and_then(|v| v.as_str());
        let asked = asked
            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let known = |ending: &str| kreate::formats::exported(ending).is_ok();
        let format = match (ending, asked) {
            (Some(ending), asked) if asked.is_none() || known(&ending) => ending,
            (_, Some(asked)) => asked,
            _ => "step".to_string(),
        };
        kreate::formats::exported(&format)?;
        self.may_write(&out_path)?;
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let object_uid_query: Option<String> = match params.get("object_uid") {
            Some(serde_json::Value::Number(n)) => Some(n.to_string()),
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => {
                Some(s.trim().to_string())
            }
            _ => None,
        };

        let mut metrics = serde_json::Map::new();
        if let Some(query) = object_uid_query {
            let (id, object_name, raw_uid, entity_uid) = self
                .find_object_for_uid_query(&query)
                .ok_or_else(|| format!("no object matching object_uid `{query}`"))?;
            let mesh = self
                .evaluated_mesh_for(id)
                .or_else(|| {
                    self.doc
                        .object(id)
                        .and_then(|o| o.mesh())
                        .and_then(|mid| self.doc.mesh(mid).cloned().map(std::sync::Arc::new))
                })
                .ok_or_else(|| format!("object `{object_name}` has no mesh geometry"))?;
            let world = self.doc.world_transform(id);
            let mut exact_brep = false;
            match format.as_str() {
                "step" | "stp" => {
                    let millimetres = (self.doc.design.length_unit.metres() - 0.001).abs() < 1e-6;
                    if kreate_scene::feature::exact::enabled() {
                        if let Some(solid) =
                            kreate_scene::feature::exact::world_solid(&self.doc, id)
                        {
                            let refs = [(object_name.as_str(), &solid)];
                            if kreate_occt::write_step_named(&refs, &out_path, millimetres, false) {
                                exact_brep = true;
                            }
                        }
                    }
                    if !exact_brep {
                        let stem = out_path
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| object_name.clone());
                        let unit = self.doc.design.length_unit.metres();
                        // A part of a CAD file is as that file had it.
                        let shown = [(id, mesh.clone())];
                        let made =
                            kreate_io::step_scene::write(&self.doc, &shown, true, &stem, unit);
                        exact_brep = made.is_some();
                        let step_text = match made {
                            Some(made) => made.text,
                            None => {
                                let parts = [(object_name.clone(), &*mesh, world)];
                                kreate_io::step::write_step(&stem, &parts, unit)
                            }
                        };
                        std::fs::write(&out_path, step_text)
                            .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
                    }
                    self.wrote(&out_path);
                }
                _ => {
                    // Export single object via temporary selection isolation for other formats.
                    let saved_sel = self.doc.selection.clone();
                    self.doc.selection.clear();
                    self.doc.selection.add(id);
                    self.doc.selection.active = Some(id);
                    let res = self.export_unasked(&format, &out_path, true);
                    self.doc.selection = saved_sel;
                    res?;
                }
            }
            metrics.insert("object_count".into(), json!(1));
            metrics.insert("object_name".into(), json!(object_name));
            metrics.insert("object_uid".into(), json!(raw_uid));
            if let Some(euid) = entity_uid {
                metrics.insert("entity_uid".into(), json!(euid));
            }
            metrics.insert("verts".into(), json!(mesh.num_verts()));
            metrics.insert("faces".into(), json!(mesh.num_faces()));
            metrics.insert("exact_brep".into(), json!(exact_brep));
        } else {
            self.export_unasked(&format, &out_path, false)?;
            metrics.insert("object_count".into(), json!(self.doc.object_count()));
        }

        let bytes = std::fs::read(&out_path)
            .map_err(|e| format!("cannot read exported {}: {e}", out_path.display()))?;
        let sha256 = kreate::korchestra::sha256_hex(&bytes);
        metrics.insert("bytes".into(), json!(bytes.len()));

        let uri = out_path.display().to_string();
        Ok(json!({
            "ok": true,
            "uri": uri,
            "out_path": out_path.display().to_string(),
            "format": format,
            "sha256": sha256,
            "metrics": serde_json::Value::Object(metrics),
        }))
    }

    fn find_object_for_uid_query(
        &self,
        query: &str,
    ) -> Option<(kreate_scene::ObjectId, String, u64, Option<String>)> {
        let trimmed = query.trim();
        let parsed_num = trimmed.parse::<u64>().ok().or_else(|| {
            trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .and_then(|h| u64::from_str_radix(h, 16).ok())
        });
        for (id, o) in self.doc.objects() {
            let euid = o.resolved_entity_uid();
            let matched = o.entity_uid.as_deref() == Some(trimmed)
                || euid.as_deref() == Some(trimmed)
                || parsed_num.is_some_and(|n| n != 0 && o.uid.raw() == n)
                || o.name == trimmed;
            if matched {
                return Some((id, o.name.clone(), o.uid.raw(), euid));
            }
        }
        None
    }

    /// Captures a PNG of the 3D viewport to `out_path` for `mhub.snapshot`.
    fn mhub_snapshot(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let out_path_str = params
            .get("out_path")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("`out_path` is required")?;
        let out_path = std::path::PathBuf::from(out_path_str);
        self.may_write(&out_path)?;
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let view = params
            .get("view")
            .and_then(|v| v.as_str())
            .unwrap_or("user")
            .trim()
            .to_ascii_lowercase();

        let (w, h, png) = if view == "user" || view.is_empty() {
            self.capture_png()?
        } else {
            let axis = match view.as_str() {
                "front" => kreate_render::ViewAxis::NegY,
                "back" => kreate_render::ViewAxis::PosY,
                "right" => kreate_render::ViewAxis::PosX,
                "left" => kreate_render::ViewAxis::NegX,
                "top" => kreate_render::ViewAxis::PosZ,
                "bottom" => kreate_render::ViewAxis::NegZ,
                other => {
                    return Err(format!(
                        "unsupported view `{other}` (use user, front, back, left, right, top, bottom)"
                    ));
                }
            };
            let saved = (
                self.camera,
                self.motion,
                self.camera_view,
                self.camera_view_object,
            );
            self.motion.interrupt(&self.camera);
            self.camera_view = None;
            self.camera_view_object = None;
            self.camera = saved.0.looking_along(axis);
            self.camera.projection = kreate_render::Projection::Orthographic;
            self.frame_all();
            self.motion.target = self.camera;
            let shot = self.capture_png();
            (
                self.camera,
                self.motion,
                self.camera_view,
                self.camera_view_object,
            ) = saved;
            self.redraw.set(RedrawReason::CAMERA_MOVED);
            shot?
        };
        std::fs::write(&out_path, &png)
            .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
        self.wrote(&out_path);
        let sha256 = kreate::korchestra::sha256_hex(&png);
        Ok(json!({
            "ok": true,
            "image_uri": out_path.display().to_string(),
            "out_path": out_path.display().to_string(),
            "view": view,
            "width": w,
            "height": h,
            "sha256": sha256,
        }))
    }

    /// Pictures of the scene: as the user sees it, through its camera, or from
    /// named sides, framed on the scene or on the objects named in `only`,
    /// which are all that shows then; at the frame shown, or at each of
    /// `frames`. `size` is the longer side of a picture in the answer; in the
    /// file at `path` it is whole. The user's view and frame and what they had
    /// hidden come back afterwards.
    pub(super) fn capture(
        &mut self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use kreate_render::ViewAxis;
        use serde_json::json;
        /// Where a picture is taken from.
        #[derive(Clone, Copy)]
        enum From {
            User,
            Side(ViewAxis),
            Camera(kreate_scene::ObjectId),
        }
        let names = |key: &str| -> Option<Vec<String>> {
            let names = params.get(key)?.as_array()?.iter();
            Some(
                names
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect(),
            )
        };
        let scene_camera = || self.scene_camera(None).ok_or("the scene has no camera");
        let from_of = |name: &str| -> Result<From, String> {
            Ok(match name.trim().to_lowercase().as_str() {
                "user" => From::User,
                "camera" => From::Camera(scene_camera()?),
                "front" => From::Side(ViewAxis::NegY),
                "back" => From::Side(ViewAxis::PosY),
                "right" => From::Side(ViewAxis::PosX),
                "left" => From::Side(ViewAxis::NegX),
                "top" => From::Side(ViewAxis::PosZ),
                "bottom" => From::Side(ViewAxis::NegZ),
                _ => From::Camera(self.scene_camera(Some(name)).ok_or_else(|| {
                    format!(
                        "`{name}` is not a view: front, back, left, right, top, bottom, user, \
                         camera, or a camera by its name"
                    )
                })?),
            })
        };
        let several = ["views", "only", "frames"].map(|key| params.get(key).is_some());
        let several = several.contains(&true);
        let mut views = Vec::new();
        for name in names("views").unwrap_or_default() {
            views.push((from_of(&name)?, name));
        }
        match params.get("camera") {
            Some(serde_json::Value::String(name)) if !name.is_empty() => {
                let camera = self.scene_camera(Some(name));
                let camera = camera.ok_or_else(|| format!("no camera called {name:?}"))?;
                views.push((From::Camera(camera), name.clone()));
            }
            Some(serde_json::Value::Bool(true)) => {
                views.push((From::Camera(scene_camera()?), "camera".into()));
            }
            _ => {}
        }
        if views.is_empty() && params.get("views").is_none() {
            views.push((From::User, "user".into()));
        }
        if views.is_empty() || views.len() > 6 {
            return Err("`views` names one to six views".into());
        }
        let frames: Option<Vec<f64>> = match params.get("frames") {
            None | Some(serde_json::Value::Null) => None,
            Some(frames) => {
                let each = frames.as_array().map(|all| all.iter().map(|f| f.as_f64()));
                let each = each.and_then(|all| all.collect::<Option<Vec<f64>>>());
                Some(each.ok_or("`frames` is a list of numbers, [1, 24, 48]")?)
            }
        };
        let pictures = views.len() * frames.as_ref().map_or(1, Vec::len);
        if pictures == 0 || pictures > MOST_PICTURES {
            return Err(format!(
                "one to {MOST_PICTURES} pictures at a time, not {pictures}: `views` times `frames`"
            ));
        }
        let size = params.get("size").and_then(|v| v.as_u64());
        let size = size.map(|s| s.clamp(64, 4096) as u32);
        let file = params.get("path").and_then(|v| v.as_str());
        // The others hidden for these pictures only.
        let only = match names("only") {
            Some(names) => {
                let names: Vec<_> = names.into_iter().map(Called::Text).collect();
                Some(objects_called(&self.doc, &names)?)
            }
            None => None,
        };
        let was_saved = !self.file.is_modified(&self.doc);
        let hidden: Vec<kreate_scene::ObjectId> = match &only {
            Some(only) => hidden_for_only(&self.doc, only),
            None => Vec::new(),
        };
        for id in &hidden {
            if let Some(o) = self.doc.object_mut(*id) {
                o.visible = false;
            }
        }
        let saved = (
            self.camera,
            self.motion,
            self.camera_view,
            self.camera_view_object,
        );
        // Framed on the meshes that show: a lamp or a camera far off is
        // part of the scene, not of the shape being looked at.
        let framed = only.is_some() || views.iter().any(|(v, _)| matches!(v, From::Side(_)));
        let frame_now = self.doc.playback.frame;
        let at_each: Vec<Option<f64>> = match &frames {
            Some(frames) => frames.iter().copied().map(Some).collect(),
            None => vec![None],
        };
        let (center, radius) = if framed {
            // One frame round all of them: what moves is seen to move.
            let mut boxes = Vec::new();
            for frame in &at_each {
                if let Some(frame) = frame {
                    self.set_frame(*frame);
                }
                self.evaluate_scene();
                boxes.extend(self.mesh_boxes());
            }
            self.sphere_round(boxes)
        } else {
            (DVec3::ZERO, 1.0)
        };
        let aspect = self
            .gfx
            .as_ref()
            .map(|g| g.viewport.aspect())
            .unwrap_or(16.0 / 9.0);
        let mut shots = Vec::new();
        let mut failed = None;
        let each = at_each
            .iter()
            .flat_map(|f| views.iter().map(move |v| (*f, v)));
        for (frame, (from, name)) in each {
            if let Some(frame) = frame {
                self.set_frame(frame);
            }
            // The user's view as it is, unless the scene was narrowed.
            if !matches!(from, From::User) || only.is_some() {
                self.motion.interrupt(&self.camera);
                self.camera = saved.0;
                self.camera_view = None;
                self.camera_view_object = None;
            }
            match from {
                From::Side(axis) => {
                    self.camera = saved.0.looking_along(*axis);
                    self.camera.projection = kreate_render::Projection::Orthographic;
                    self.camera.frame_sphere(center, radius, aspect);
                }
                // With the camera's lens, as its own view would be.
                From::Camera(object) => {
                    self.camera = self.view_through(*object);
                    self.camera_view = Some(saved.0);
                    self.camera_view_object = Some(*object);
                }
                From::User if only.is_some() => self.camera.frame_sphere(center, radius, aspect),
                From::User => {
                    (
                        self.camera,
                        self.motion,
                        self.camera_view,
                        self.camera_view_object,
                    ) = saved;
                }
            }
            if !matches!(from, From::User) || only.is_some() {
                self.motion.target = self.camera;
            }
            self.redraw.set(RedrawReason::CAMERA_MOVED);
            let called = [
                (views.len() > 1).then(|| name.clone()),
                frame.map(|f| f.to_string()),
            ];
            let called: Vec<String> = called.into_iter().flatten().collect();
            let file = file.map(|path| match pictures {
                1 => std::path::PathBuf::from(path),
                _ => numbered(std::path::Path::new(path), &called.join("-")),
            });
            let shot = match &file {
                Some(file) => self.may_write(file),
                None => Ok(()),
            };
            match shot.and_then(|()| self.capture_shot(size, file.as_deref())) {
                Ok((w, h, png)) => {
                    let mut shot = json!({
                        "width": w,
                        "height": h,
                        "png_base64": kreate::bridge::base64(&png),
                    });
                    if several {
                        shot["view"] = json!(name);
                    }
                    if let Some(frame) = frame {
                        shot["frame"] = json!(frame);
                    }
                    if let Some(file) = file {
                        self.wrote(&file);
                        shot["path"] = json!(file.display().to_string());
                    }
                    shots.push(shot);
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        (
            self.camera,
            self.motion,
            self.camera_view,
            self.camera_view_object,
        ) = saved;
        for id in &hidden {
            if let Some(o) = self.doc.object_mut(*id) {
                o.visible = true;
            }
        }
        if frames.is_some() {
            self.set_frame(frame_now);
        }
        let as_it_was = hidden.is_empty() && frames.is_none();
        if was_saved && !as_it_was {
            self.file.still_saved(&self.doc);
        }
        self.redraw.set(match as_it_was {
            true => RedrawReason::CAMERA_MOVED,
            false => RedrawReason::SCENE_CHANGED,
        });
        match (failed, several) {
            (Some(e), _) => Err(e),
            (None, true) => Ok(json!({ "shots": shots })),
            (None, false) => Ok(shots.remove(0)),
        }
    }

    /// The middle of these boxes and how far round it they reach; of the whole
    /// scene when there is none.
    fn sphere_round(&self, boxes: Vec<(DVec3, DVec3)>) -> (DVec3, f64) {
        let boxes = boxes.into_iter();
        if let Some((lo, hi)) = boxes.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) {
            return ((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(1e-3));
        }
        let b = self.doc.world_bounds();
        let c = b.center();
        (
            DVec3::new(c.x as f64, c.y as f64, c.z as f64),
            b.bounding_radius().max(1e-3) as f64,
        )
    }

    /// What the user is working on, in a breath: the mode, the selection
    /// (and in edit mode how many vertices, edges and faces of it), the 3D
    /// cursor, where the view looks from, the shading and the frame — what
    /// "this", "here" and "make it rounder" refer to.
    pub(super) fn context_json(&self) -> serde_json::Value {
        use kreate_mesh::attribute::names;
        use serde_json::json;
        let doc = &self.doc;
        let name = |id: kreate_scene::ObjectId| doc.object(id).map(|o| o.name.clone());
        let selected: Vec<String> = doc
            .selection
            .objects
            .iter()
            .filter_map(|id| name(*id))
            .collect();
        let elements = self
            .op_ctx
            .mode
            .edits_elements()
            .then(|| kreate_ops::ops::mesh::target_mesh(doc))
            .flatten()
            .and_then(|m| doc.mesh(m))
            .map(|mesh| {
                let count = |layer: &str| {
                    mesh.attributes()
                        .get_bool(layer)
                        .map_or(0, |f| f.iter().filter(|b| **b).count())
                };
                json!({
                    "vertices": count(names::SELECT_VERT),
                    "edges": count(names::SELECT_EDGE),
                    "faces": count(names::SELECT_FACE),
                    "of_vertices": mesh.num_verts(),
                    "of_faces": mesh.num_faces(),
                })
            });
        let eye = self.camera.eye();
        let looking = (self.camera.pivot - eye).normalize_or_zero();
        json!({
            "mode": self.op_ctx.mode.tag(),
            "active": doc.selection.active.and_then(name),
            "selected": selected,
            "selected_elements": elements,
            "cursor": doc.cursor.to_array(),
            "view": {
                "eye": eye.to_array(),
                "looking": looking.to_array(),
                "pivot": self.camera.pivot.to_array(),
                "orthographic": self.camera.projection == kreate_render::Projection::Orthographic,
                "through_camera": self.camera_view_object.and_then(name),
                "shading": format!("{:?}", self.ui.view_status.shading),
                "environment": self.ui.studio_preset.name(),
            },
            "frame": doc.playback.frame,
            "last_operation": self.history.last().map(|e| self.step_told(e)),
        })
    }

    /// The clock, and every object that moves with what it plays.
    pub(super) fn timeline_json(&self) -> serde_json::Value {
        use serde_json::json;
        let p = self.doc.playback;
        let animated: Vec<serde_json::Value> = self
            .doc
            .objects()
            .filter(|(_, o)| o.action.is_some() || !o.nla.is_empty())
            .map(|(_, o)| {
                let action = o.action.and_then(|a| self.doc.action(a)).map(|a| {
                    let frames = a.key_frames();
                    json!({
                        "name": a.name,
                        "first_key": frames.first(),
                        "last_key": frames.last(),
                    })
                });
                let strips: Vec<serde_json::Value> = o
                    .nla
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        json!({
                            "index": i,
                            "name": s.name,
                            "start": s.start,
                            "frames": s.action_end - s.action_start,
                            "muted": s.mute,
                        })
                    })
                    .collect();
                json!({ "object": o.name, "action": action, "strips": strips })
            })
            .collect();
        json!({
            "frame": p.frame,
            "start": p.start,
            "end": p.end,
            "fps": p.fps,
            "playing": self.playing.is_some(),
            // What is played over and over, where a part of it is.
            "preview_range": p.preview.map(|(from, to)| [from, to]),
            "animated": animated,
            // As sound.set takes them.
            "sounds": self.doc.sounds.iter().map(|s| json!({
                "name": s.name,
                "start": s.start,
                "skip": s.skip,
                "length": s.length,
                "volume": s.volume,
                "mute": s.mute,
            })).collect::<Vec<_>>(),
        })
    }

    /// The document as the connector sees it: what is in it and where.
    /// One mesh's vertices, and its faces if asked: what an edit by position
    /// needs to know where things are. The active object when `name` is empty.
    ///
    /// Indices are the mesh's own, so they are the ones `mesh.select_set`
    /// takes. Capped at `limit` vertices, with the count of what was left out,
    /// so a scanned model does not flood the answer.
    ///
    /// A body in a pose, or a face with a shape key on it, is told as it
    /// stands, which is where shaping by number finds it — and with each place
    /// the one it has at rest, which is what edit mode works on.
    pub(super) fn mesh_json(
        &self,
        name: &str,
        world: bool,
        selected: bool,
        faces: bool,
        limit: usize,
    ) -> Result<serde_json::Value, String> {
        use kreate_mesh::attribute::Domain;
        use serde_json::json;
        let doc = &self.doc;
        let id = if name.is_empty() {
            doc.selection
                .active
                .ok_or("no object is active; name one")?
        } else {
            doc.objects()
                .find(|(_, o)| o.name == name)
                .map(|(id, _)| id)
                .ok_or(format!("no object called {name:?}"))?
        };
        let object = doc.object(id).ok_or("the object is gone")?;
        object
            .mesh()
            .ok_or(format!("{:?} is not a mesh", object.name))?;
        // As it shows: a body built from sketches holds an empty mesh.
        let shown = kreate_scene::modifier::shown_base(doc, id)
            .ok_or(format!("{:?} is not a mesh", object.name))?;
        let mesh = &*shown;
        let to_world = doc.world_transform(id);
        let at = |p: kreate_math::Vec3| {
            let p = p.as_dvec3();
            if world {
                to_world.transform_point3(p).to_array()
            } else {
                p.to_array()
            }
        };
        let wanted = |domain: Domain, i: u32| {
            !selected || kreate_mesh::selection::is_selected(mesh, domain, i)
        };
        let stance = match self.op_ctx.mode.edits_elements() {
            true => None,
            false => kreate_scene::stance::Stance::of(doc, id),
        };
        let stands = stance.as_ref().map_or(mesh, |s| s.mesh());
        let seen = stands.positions();
        let mut vertices = Vec::new();
        let mut matching = 0usize;
        for (i, p) in mesh.positions().iter().enumerate() {
            if !wanted(Domain::Point, i as u32) {
                continue;
            }
            matching += 1;
            if vertices.len() < limit {
                let mut vertex = json!({ "index": i, "position": at(seen[i]) });
                if stance.is_some() {
                    vertex["rest"] = json!(at(*p));
                }
                vertices.push(vertex);
            }
        }
        let mut out = json!({
            "object": object.name,
            "space": if world { "world" } else { "local" },
            "units": { "length": "m" },
            "vertex_count": mesh.num_verts(),
            "edge_count": mesh.num_edges(),
            "face_count": mesh.num_faces(),
            "vertices": vertices,
            "omitted": matching.saturating_sub(limit),
        });
        if let Some(stance) = &stance {
            out["note"] = json!(
                "`position` is where it is seen, posed and with its shape keys: what \
                 sculpt.* takes. `rest` is where mesh.* finds it."
            );
            if let Some(key) = stance.key() {
                out["shape_key"] = json!(key);
            }
        }
        if faces {
            let normals = stands.compute_face_normals();
            let linear = to_world.matrix3.inverse().transpose();
            let list: Vec<_> = (0..mesh.num_faces())
                .filter(|f| wanted(Domain::Face, *f))
                .take(limit)
                .map(|f| {
                    let n = normals[f as usize].as_dvec3();
                    let n = if world {
                        (linear * n).normalize_or_zero()
                    } else {
                        n
                    };
                    // The middle, in the same space as the vertices: what
                    // a selection by position tests, and where to look.
                    let ring = mesh.face_verts(f);
                    let middle = |of: &[kreate_math::Vec3]| {
                        ring.iter()
                            .map(|v| of[*v as usize])
                            .sum::<kreate_math::Vec3>()
                            / ring.len().max(1) as f32
                    };
                    let mut face = json!({
                        "index": f,
                        "vertices": ring,
                        "normal": n.to_array(),
                        "center": at(middle(seen)),
                    });
                    if stance.is_some() {
                        face["rest_center"] = json!(at(middle(mesh.positions())));
                    }
                    face
                })
                .collect();
            out["faces"] = json!(list);
        }
        Ok(out)
    }

    /// Which visible mesh objects run into each other, by their world-space
    /// boxes: two whose boxes overlap by more than `tolerance` on every axis.
    /// Touching — a vase standing on a table — is not running into.
    ///
    /// With `exact`, each pair whose boxes overlap is then tested on its
    /// triangles (see `kreate_mesh::intersect`): kept only if the surfaces
    /// cross or one is inside the other, and said which. Without it, boxes
    /// alone — quick, and a pair can be reported that only comes close.
    ///
    /// `scope` limits it to those objects, and the pairs are tested biggest
    /// box overlap first, so what `limit` cuts off is the least of them —
    /// said as `unchecked_pairs`. Every pair of a large assembly took longer
    /// than the bridge waits, and the caller heard nothing at all.
    fn prepare_overlaps(&self, params: &serde_json::Value) -> Result<OverlapCheck, String> {
        let tolerance = params
            .get("tolerance")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.001)
            .max(0.0);
        let exact = params
            .get("exact")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let named: Vec<String> = params
            .get("objects")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let selected = params
            .get("selected")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let scope: Option<Vec<kreate_scene::ObjectId>> = if !named.is_empty() {
            let mut ids = Vec::new();
            for name in &named {
                let id = self
                    .doc
                    .objects()
                    .find(|(_, o)| o.name == *name)
                    .map(|(id, _)| id)
                    .ok_or_else(|| format!("no object called {name:?}"))?;
                ids.push(id);
            }
            Some(ids)
        } else if selected {
            Some(self.doc.selection.objects.to_vec())
        } else {
            None
        };
        let limit = std::time::Duration::from_secs(
            params
                .get("time_limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(60)
                .clamp(1, 110),
        );
        Ok((tolerance, exact, scope, limit))
    }

    /// Starts fetching `entry`, to be added as `wish` has it. What it answers
    /// whoever does not wait.
    fn fetch_asset(
        &mut self,
        entry: kreate::assets::Entry,
        resolution: &'static str,
        wish: ImportWish,
    ) -> serde_json::Value {
        let told = serde_json::json!({
            "id": entry.id,
            "message": format!("fetching {}; it is added when it arrives", entry.name),
        });
        let wishes = self.asset_wishes.entry(entry.id.clone()).or_default();
        wishes.push(wish);
        // Once for all who want it.
        if self.ui.asset_fetching.insert(entry.id.clone()) {
            if let Some(library) = &self.assets {
                library.fetch(entry, resolution);
            }
        }
        told
    }

    /// Where, how tall and by what name something is to land, of a call's
    /// parameters.
    fn wish_of(params: &serde_json::Value, asked: &str) -> ImportWish {
        let text = |key: &str| {
            let text = params.get(key).and_then(|v| v.as_str()).map(str::trim);
            text.filter(|t| !t.is_empty()).map(str::to_string)
        };
        let point = |key: &str| -> Option<DVec3> {
            let a = params.get(key)?.as_array()?;
            Some(DVec3::new(
                a.first()?.as_f64()?,
                a.get(1)?.as_f64()?,
                a.get(2)?.as_f64()?,
            ))
        };
        let height = params.get("height").and_then(|v| v.as_f64());
        ImportWish {
            location: point("location"),
            height: height.filter(|h| *h > 0.0),
            name: text("name"),
            asked: Some(asked.to_string()),
            ..Default::default()
        }
    }

    /// What a `generate` call wants made.
    pub(super) fn prepare_generate(
        params: &serde_json::Value,
    ) -> Result<kreate::generate::Request, String> {
        use kreate::generate::Request;
        let text = |key: &str| params.get(key).and_then(|v| v.as_str());
        match (text("prompt"), text("image")) {
            (Some(words), _) if !words.trim().is_empty() => Ok(Request::Text(words.to_string())),
            (_, Some(path)) => {
                let path = std::path::PathBuf::from(path);
                if !path.is_file() {
                    return Err(format!("no picture at {}", path.display()));
                }
                Ok(Request::Image(path))
            }
            _ => Err("give `prompt` (words) or `image` (a picture's path)".into()),
        }
    }

    /// The file a `save` call saves into: the document's own if it names none.
    pub(super) fn path_to_save(
        &self,
        params: &serde_json::Value,
    ) -> Result<std::path::PathBuf, String> {
        let named = params.get("path").and_then(|v| v.as_str());
        let path = named.map(std::path::PathBuf::from);
        let own = || self.file.path().map(std::path::Path::to_path_buf);
        let path = path.or_else(own);
        let path = path.ok_or("the document has never been saved; give a path")?;
        Ok(as_a_document(path))
    }

    /// The strip a `timeline` call switches on or off, with all it is set to:
    /// a script line naming only `mute` would reset the rest.
    pub(super) fn strip_asked(
        &self,
        params: &serde_json::Value,
    ) -> Result<Option<(kreate_scene::ObjectId, NlaStripParams)>, String> {
        let object = params.get("object").and_then(|v| v.as_str());
        let strip = params.get("strip").and_then(|v| v.as_u64());
        let (Some(object), Some(strip)) = (object, strip) else {
            return Ok(None);
        };
        let mute = params
            .get("mute")
            .and_then(|v| v.as_bool())
            .ok_or("`mute` says whether the strip is switched off")?;
        let (id, o) = self
            .doc
            .objects()
            .find(|(_, o)| o.name == object)
            .ok_or_else(|| format!("no object called `{object}`"))?;
        let mut strip = o
            .nla
            .get(strip as usize)
            .map(|s| kreate_ops::ops::anim::nla_strip_params(strip as usize, s))
            .ok_or_else(|| format!("`{object}` has no strip {strip}"))?;
        strip.mute = mute;
        Ok(Some((id, strip)))
    }

    /// The file an `import` call names, and how what is in it is to land.
    pub(super) fn prepare_import(
        &self,
        params: &serde_json::Value,
    ) -> Result<(std::path::PathBuf, ImportWish), String> {
        let path = params.get("path").and_then(|v| v.as_str()).map(str::trim);
        let path = path.filter(|p| !p.is_empty()).ok_or("`path` is required")?;
        let wish = Self::wish_of(params, path);
        let file = std::path::PathBuf::from(path);
        if !file.is_file() {
            return Err(format!("there is no file {path}"));
        }
        if !kreate_io::scene_file::is_scene_file(&file) {
            return Err(format!(
                "{path} is no scene: it takes .kreate, .{}. A picture is kreate.ops.image.open(path=...)",
                kreate_io::scene_file::SCENE_FORMATS.join(", .")
            ));
        }
        Ok((file, wish))
    }

    pub(super) fn prepare_add_asset(
        &self,
        params: &serde_json::Value,
    ) -> Result<AssetAsked, String> {
        use kreate::assets::{Kind, Source};
        let text = |name: &str| {
            params
                .get(name)
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        let kind = text("kind")
            .and_then(|k| Kind::from_tag(&k))
            .ok_or("`kind` is model, material or hdri")?;
        let source = Source::from_tag(&text("source").unwrap_or("polyhaven".into())).ok_or(
            "`source` is polyhaven, ambientcg, nvidia, objaverse, sketchfab, polypizza or local",
        )?;
        let id = text("id").ok_or("`id` is required")?;
        let resolution = match text("resolution").as_deref() {
            Some("2k") => "2k",
            Some("4k") => "4k",
            _ => "1k",
        };
        if self.assets.is_none() {
            return Err("the asset library is not running".into());
        }
        let mut wish = Self::wish_of(params, &id);
        // Looked for before anything is fetched, so that a wrong name is told
        // at once.
        let onto = params.get("objects").and_then(|v| v.as_array());
        wish.onto = onto
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if kind == Kind::Material && !wish.onto.is_empty() {
            let called: Vec<Called> = wish.onto.iter().cloned().map(Called::Text).collect();
            objects_called(&self.doc, &called)?;
        }
        Ok(AssetAsked {
            source,
            kind,
            id,
            resolution,
            wish,
            waiting: params.get("wait").and_then(|v| v.as_bool()) == Some(true),
        })
    }

    fn collect_mesh_snapshot(
        &mut self,
        params: &serde_json::Value,
    ) -> Vec<(Arc<MeshData>, DAffine3)> {
        let names: Option<Vec<String>> =
            params.get("objects").and_then(|v| v.as_array()).map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect()
            });
        self.evaluate_scene();
        self.evaluated
            .iter()
            .filter_map(|(id, mesh)| {
                let o = self.doc.object(*id)?;
                if names.as_ref().is_some_and(|n| !n.contains(&o.name)) {
                    return None;
                }
                Some((Arc::clone(mesh), self.doc.world_transform(*id)))
            })
            .collect()
    }

    fn prepare_silhouette(
        &mut self,
        params: &serde_json::Value,
    ) -> Result<SilhouetteCheck, String> {
        use kreate::silhouette::Side;
        let text = |name: &str| {
            params
                .get(name)
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        let path = text("reference").ok_or("`reference` is the picture's path")?;
        let view = text("view").unwrap_or_else(|| "front".into());
        let side =
            Side::from_name(&view).ok_or("`view` is front, back, left, right (or side) or top")?;
        let meshes = self.collect_mesh_snapshot(params);
        Ok((path, view, side, meshes))
    }

    fn prepare_analyze_mesh(
        &self,
        params: &serde_json::Value,
    ) -> Result<(String, Arc<MeshData>, DAffine3), String> {
        let id = match params.get("object").and_then(|v| v.as_str()) {
            Some(name) => self
                .doc
                .objects()
                .find(|(_, o)| o.name == name)
                .map(|(id, _)| id)
                .ok_or_else(|| format!("no object called `{name}`"))?,
            None => self.doc.selection.active.ok_or("nothing is active")?,
        };
        let object = self.doc.object(id).ok_or("no such object")?;
        object
            .mesh()
            .ok_or_else(|| format!("`{}` is not a mesh", object.name))?;
        // As it stands: the places it gives are for a line that shapes them.
        let mesh = match kreate_scene::stance::Stance::of(&self.doc, id) {
            Some(stance) => Arc::new(stance.mesh().clone()),
            None => kreate_scene::modifier::shown_base(&self.doc, id)
                .ok_or_else(|| format!("`{}` is not a mesh", object.name))?,
        };
        Ok((object.name.clone(), mesh, self.doc.world_transform(id)))
    }

    fn prepare_rig_check(
        &self,
        params: &serde_json::Value,
    ) -> Result<(kreate_scene::ObjectId, f64), String> {
        let rig = match params.get("rig").and_then(|v| v.as_str()) {
            Some(name) => self
                .doc
                .objects()
                .find(|(_, o)| o.name == name)
                .map(|(id, _)| id)
                .ok_or_else(|| format!("no object called `{name}`"))?,
            None => self
                .doc
                .selection
                .active
                .filter(|id| {
                    matches!(
                        self.doc.object(*id).map(|o| &o.data),
                        Some(kreate_scene::document::ObjectData::Armature(_))
                    )
                })
                .or_else(|| {
                    self.doc
                        .objects()
                        .find(|(_, o)| {
                            matches!(o.data, kreate_scene::document::ObjectData::Armature(_))
                        })
                        .map(|(id, _)| id)
                })
                .ok_or("the scene has no armature")?,
        };
        let degrees = params.get("angle").and_then(|v| v.as_f64()).unwrap_or(45.0);
        Ok((rig, degrees))
    }

    #[cfg(test)]
    pub(super) fn overlaps_json(
        &self,
        tolerance: f64,
        exact: bool,
        scope: Option<&[kreate_scene::ObjectId]>,
        limit: std::time::Duration,
    ) -> serde_json::Value {
        overlaps_json_on(&self.doc, tolerance, exact, scope, limit)
    }

    /// A sketch read out: its plane, points, lines, constraints and regions,
    /// by the indices the sketch operators take.
    pub(super) fn sketch_json(&self, name: Option<&str>) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let doc = &self.doc;
        let id = match name {
            Some(name) => doc
                .objects()
                .find(|(_, o)| o.name == name)
                .map(|(id, _)| id)
                .ok_or_else(|| format!("no object called {name:?}"))?,
            None => kreate_ops::ops::sketch_draw::active_sketch(doc)
                .ok_or("no sketch is active: name one with object=, or select it")?,
        };
        let o = doc.object(id).ok_or("no such object")?;
        if o.sketch_lines.is_empty() && o.sketch.is_empty() {
            return Err(format!("{:?} is not a sketch", o.name));
        }
        let world = doc.world_transform(id);
        let on_plane = |p: &kreate_math::DVec2| {
            world
                .transform_point3(kreate_math::DVec3::new(p.x, p.y, 0.0))
                .to_array()
        };
        let pts = kreate_ops::ops::sketch_draw::points(doc, id);
        let points: Vec<_> = pts
            .iter()
            .enumerate()
            .map(|(i, p)| json!({ "index": i, "x": p.x, "y": p.y, "world": on_plane(p) }))
            .collect();
        let lines: Vec<_> = o
            .sketch_lines
            .iter()
            .enumerate()
            .map(|(i, [a, b])| json!({ "index": i, "a": a, "b": b }))
            .collect();
        let constraints: Vec<_> = o
            .sketch
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut v = json!({ "index": i, "kind": c.tag(), "points": c.points() });
                if let Some(value) = c.value() {
                    v["value"] = json!(value);
                }
                v
            })
            .collect();
        let regions: Vec<_> = kreate_scene::feature::sketch_regions(doc, id)
            .iter()
            .map(|r| {
                json!({
                    "area": r.area().abs(),
                    "outline": r.outline.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>(),
                    "holes": r.holes.len(),
                })
            })
            .collect();
        Ok(json!({
            "object": o.name,
            "parent": o.parent.and_then(|p| doc.object(p)).map(|p| p.name.clone()),
            "plane": {
                "origin": world.translation.to_array(),
                "x_axis": world.transform_vector3(kreate_math::DVec3::X).normalize_or_zero().to_array(),
                "y_axis": world.transform_vector3(kreate_math::DVec3::Y).normalize_or_zero().to_array(),
                "normal": world.transform_vector3(kreate_math::DVec3::Z).normalize_or_zero().to_array(),
            },
            "points": points,
            "lines": lines,
            "constraints": constraints,
            "regions": regions,
            "made_solid": o.geometry_nodes.is_some(),
        }))
    }

    /// A drawing read out: its plane, its layers, its entities, constraints
    /// and dimensions as the file holds them, how held each connected piece
    /// is, and the regions it closes with a point inside each — what
    /// feature.extrude's seeds take.
    /// A drawing sheet: what is on it, and a picture of it as it comes out
    /// on paper.
    fn sheet_json(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let text = |key: &str| params.get(key).and_then(|v| v.as_str());
        let number = |key: &str| params.get(key).and_then(|v| v.as_u64());
        let name = text("sheet").unwrap_or_default();
        let at = kreate_ops::ops::sheet::asked(&self.doc, name).map_err(|e| e.to_string())?;
        let sheet = self.doc.design.sheets[at].clone();
        let page = self.sheet_pages(std::slice::from_ref(&sheet)).remove(0);
        let mut told = kreate::sheets::told(&self.doc, &sheet, &page);
        if params.get("picture").and_then(|v| v.as_bool()) != Some(false) {
            let view = number("view").unwrap_or(0) as u32;
            let size = number("size").unwrap_or(1600).clamp(256, 4096) as u32;
            let (width, height, png) = kreate::sheets::as_picture(&page, view, size)?;
            told["width"] = json!(width);
            told["height"] = json!(height);
            told["png_base64"] = json!(kreate::bridge::base64(&png));
        }
        Ok(told)
    }

    /// What an `export` call comes to, with nothing of it written yet: the
    /// scene, or the one drawing sheet it names.
    pub(super) fn make_asked_export(
        &mut self,
        path: &std::path::Path,
        params: &serde_json::Value,
    ) -> Result<super::Exported, String> {
        let Some(sheet) = params.get("sheet").and_then(|v| v.as_str()) else {
            let metres = self.doc.design.length_unit.metres();
            return self.make_export(path, false, metres);
        };
        let pdf = match kreate::formats::ending_of(path).as_str() {
            "pdf" => true,
            "dxf" => false,
            other => {
                return Err(format!(
                    "a drawing sheet is a .pdf or a .dxf, not a .{other}"
                ))
            }
        };
        Ok(super::Exported {
            bytes: self.sheets_as(sheet, pdf)?,
            beside: Vec::new(),
            notes: Vec::new(),
        })
    }

    pub(super) fn drawing_json(&self, name: Option<&str>) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let doc = &self.doc;
        let id = match name {
            Some(name) => doc
                .objects()
                .find(|(_, o)| o.name == name)
                .map(|(id, _)| id)
                .ok_or_else(|| format!("no object called {name:?}"))?,
            None => kreate_ops::ops::draft::active_drawing(doc)
                .ok_or("no drawing is active: name one with object=, or select it")?,
        };
        let o = doc.object(id).ok_or("no such object")?;
        let drawing = o
            .drawing
            .as_deref()
            .ok_or_else(|| format!("{:?} is not a drawing", o.name))?;
        let world = doc.world_transform(id);
        let record = kreate_io::drawing_record::record(drawing);
        let pieces: Vec<_> = drawing
            .clone()
            .solve()
            .iter()
            .map(|p| {
                json!({
                    "entities": p.entities.iter().map(|e| e.0).collect::<Vec<_>>(),
                    "converged": p.converged,
                    "freedom": p.freedom,
                })
            })
            .collect();
        let taken = kreate_scene::feature::profile_seeds(doc, id);
        let points = kreate_scene::feature::region_points(doc, id);
        let regions: Vec<_> = drawing
            .regions(1e-7)
            .iter()
            .map(|r| {
                let inside = |s: &&[f64; 2]| r.contains(kreate_math::DVec2::new(s[0], s[1]));
                let seed = taken.iter().find(inside);
                json!({
                    "area": r.area,
                    "holes": r.holes.len(),
                    "seed": seed.or_else(|| points.iter().find(inside)),
                    // Whether a feature that is not told which regions to
                    // take would take this one.
                    "in_profile": seed.is_some(),
                })
            })
            .collect();
        Ok(json!({
            "object": o.name,
            "parent": o.parent.and_then(|p| doc.object(p)).map(|p| p.name.clone()),
            "plane": {
                "origin": world.translation.to_array(),
                "x_axis": world.transform_vector3(kreate_math::DVec3::X).normalize_or_zero().to_array(),
                "y_axis": world.transform_vector3(kreate_math::DVec3::Y).normalize_or_zero().to_array(),
                "normal": world.transform_vector3(kreate_math::DVec3::Z).normalize_or_zero().to_array(),
            },
            "layers": record.layers,
            "current_layer": record.current_layer,
            "entities": record.entities,
            "constraints": record.constraints,
            "pieces": pieces,
            "regions": regions,
        }))
    }

    /// One or two objects measured in the world; two, how far apart.
    pub(super) fn measure_json(
        &self,
        names: &[String],
        density: Option<f64>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let doc = &self.doc;
        let ids: Vec<kreate_scene::ObjectId> = if names.is_empty() {
            doc.selection.objects.iter().copied().take(2).collect()
        } else {
            names
                .iter()
                .map(|name| {
                    doc.objects()
                        .find(|(_, o)| o.name == *name)
                        .map(|(id, _)| id)
                        .ok_or_else(|| format!("no object called {name:?}"))
                })
                .collect::<Result<_, _>>()?
        };
        if ids.is_empty() || ids.len() > 2 {
            return Err("name one or two objects, or select them".into());
        }
        // A density given wins for every part; otherwise each is weighed by
        // what it is made of — its physical material, or the scene's.
        let given = density;
        let density = density.unwrap_or(doc.design.density);
        let mut measured = Vec::new();
        let mut meshes = Vec::new();
        for id in &ids {
            let o = doc.object(*id).ok_or("no such object")?;
            o.mesh()
                .ok_or_else(|| format!("{:?} has no mesh to measure", o.name))?;
            // As it shows: a body's own mesh is empty, and measured by that
            // it was an open surface of no volume.
            let mesh = kreate_scene::modifier::shown_base(doc, *id)
                .ok_or_else(|| format!("{:?} has no mesh to measure", o.name))?;
            let world = doc.world_transform(*id);
            let m = kreate_mesh::measure::mass_properties(&mesh, |p| world.transform_point3(p));
            let mut v = json!({
                "object": o.name,
                "closed": m.closed,
                "area_m2": m.area,
                "centroid": m.centroid.to_array(),
            });
            if m.closed {
                // By what each piece of it is made of, where that is known.
                let by_stuff = doc.weight_of(*id, &mesh, &world).mass;
                let mass = match given {
                    Some(density) => m.volume.abs() * density,
                    None => by_stuff.unwrap_or(m.volume.abs() * doc.density_of(*id)),
                };
                v["volume_m3"] = json!(m.volume.abs());
                v["density_kg_m3"] = json!(mass / m.volume.abs().max(f64::MIN_POSITIVE));
                v["mass_kg"] = json!(mass);
                if given.is_none() && by_stuff.is_none() {
                    v["note"] = json!("nothing says what it is made of, so the mass is only by the scene's density: give it a physical material (material.apply_physical) or set scene.density_set");
                }
            } else {
                v["note"] = json!("the surface is open, so it holds no volume and has no mass");
            }
            if let Some((lo, hi)) = doc.object_world_bounds(*id) {
                v["bounds"] = json!({ "min": lo.to_array(), "max": hi.to_array() });
                v["dimensions"] = json!((hi - lo).to_array());
            }
            measured.push(v);
            meshes.push((mesh, world));
        }
        let mut out = json!({ "density_kg_m3": density, "objects": measured });
        if let [(ma, wa), (mb, wb)] = meshes.as_slice() {
            let ta = kreate_mesh::intersect::world_triangles(ma, *wa);
            let tb = kreate_mesh::intersect::world_triangles(mb, *wb);
            let va: Vec<kreate_math::Vec3> = ma
                .positions()
                .iter()
                .map(|p| wa.transform_point3(p.as_dvec3()).as_vec3())
                .collect();
            let vb: Vec<kreate_math::Vec3> = mb
                .positions()
                .iter()
                .map(|p| wb.transform_point3(p.as_dvec3()).as_vec3())
                .collect();
            let (gap, how) = surface_gap(&va, &ta, &vb, &tb);
            let overlapping = matches!(
                kreate_mesh::intersect::contact(&ta, &tb),
                kreate_mesh::intersect::Contact::Crossing
                    | kreate_mesh::intersect::Contact::Inside { .. }
            );
            let (ca, cb) = (
                measured[0]["centroid"].clone(),
                measured[1]["centroid"].clone(),
            );
            let centre = |v: &serde_json::Value| {
                kreate_math::DVec3::new(
                    v[0].as_f64().unwrap_or(0.0),
                    v[1].as_f64().unwrap_or(0.0),
                    v[2].as_f64().unwrap_or(0.0),
                )
            };
            let box_gap = match (
                doc.object_world_bounds(ids[0]),
                doc.object_world_bounds(ids[1]),
            ) {
                (Some((alo, ahi)), Some((blo, bhi))) => {
                    Some((alo.max(blo) - ahi.min(bhi)).to_array())
                }
                _ => None,
            };
            out["between"] = json!({
                "surface_gap_m": if overlapping { 0.0 } else { gap },
                "overlapping": overlapping,
                "measured": how,
                "centre_distance_m": centre(&ca).distance(centre(&cb)),
                "box_gap": box_gap,
            });
        }
        Ok(out)
    }

    /// A step of the history in the words an assistant would do it with.
    fn step_told(&self, step: &kreate_ops::HistoryEntry) -> String {
        step.to_script_brief(self.registry.get(&step.op_id), HISTORY_LINE)
    }

    /// The undo history: how far it goes, where it stands, and the last
    /// `limit` steps as script lines — each cut to a preview, as the history
    /// panel shows them: a paste's line carries the whole copied scene, and
    /// nobody asking what was done wants megabytes of it.
    pub(super) fn history_json(&self, limit: usize) -> serde_json::Value {
        use serde_json::json;
        let h = &self.history;
        let entries = h.entries();
        let cursor = h.cursor();
        let first = cursor.saturating_sub(limit);
        let done: Vec<_> = entries[first..cursor]
            .iter()
            .enumerate()
            .map(|(i, e)| json!({ "step": first + i + 1, "label": e.label, "line": self.step_told(e) }))
            .collect();
        let undone: Vec<_> = entries[cursor..]
            .iter()
            .map(|e| json!({ "label": e.label, "line": self.step_told(e) }))
            .collect();
        json!({
            "steps": entries.len(),
            "cursor": cursor,
            "evicted": h.evicted(),
            "can_undo": h.can_undo(),
            "can_redo": h.can_redo(),
            "done": done,
            "undone": undone,
        })
    }

    /// An object's modifiers in their order, each as its setter would be
    /// called: `bevel(width=0.004, segments=3)`.
    fn modifiers_json(&self, o: &kreate_scene::Object) -> serde_json::Value {
        let line = |(i, m): (usize, &kreate_scene::modifier::ModifierInstance)| {
            let id = kreate::shell::setter_for(&m.kind);
            let info = self.registry.get(id)?;
            let mut params = PropertyMap::new();
            for (name, value) in
                kreate_ops::ops::modifier::setter_params(&self.doc, i as u32, &m.kind).iter()
            {
                if name != "index" {
                    params.set(name, kreate_ops::history::in_short(value));
                }
            }
            let call = info.script_call(&params);
            let call = call.trim_start_matches("kreate.ops.object.modifier_set_");
            Some(match m.enabled {
                true => call.to_string(),
                false => format!("{call} - switched off"),
            })
        };
        let all = o.modifiers.iter().enumerate();
        all.filter_map(line).collect::<Vec<_>>().into()
    }

    /// The document, the objects as `filter` picks them: all of it when
    /// nothing is asked, and a short line each past `COMPACT_FROM` objects
    /// — a big assembly listed in full was more than the caller could read,
    /// and it read the saved file's tail instead.
    pub(super) fn scene_json_with(&self, filter: &SceneFilter) -> serde_json::Value {
        use kreate_scene::document::ObjectData;
        use serde_json::json;
        let doc = &self.doc;
        let shown = Shown::of(self);
        let selected = doc.selection.lookup();
        let total = doc.objects().count();
        let named: HashSet<&str> = filter.names.iter().map(String::as_str).collect();
        let patterns: Vec<&str> = named
            .iter()
            .copied()
            .filter(|n| n.contains(['*', '?']))
            .collect();
        let picked: Vec<_> = doc
            .objects()
            .filter(|(id, o)| {
                (named.is_empty()
                    || named.contains(o.name.as_str())
                    || patterns.iter().any(|p| fits(p, &o.name)))
                    && filter
                        .prefix
                        .as_ref()
                        .is_none_or(|p| o.name.starts_with(p.as_str()))
                    && (!filter.selected || selected.contains(id))
            })
            .collect();
        let matched = picked.len();
        // A name that is not there is said, and not left to be missed among
        // those that are.
        let not_found: Vec<String> = {
            let there: HashSet<&str> = picked.iter().map(|(_, o)| o.name.as_str()).collect();
            let found = |name: &str| {
                there.contains(name)
                    || (patterns.contains(&name) && there.iter().any(|o| fits(name, o)))
            };
            let all = || doc.objects().map(|(_, o)| o.name.as_str());
            let missing = filter.names.iter().filter(|n| !found(n));
            missing
                .map(|n| {
                    let bare = n.replace(['*', '?'], "");
                    format!("{n}{}", kreate_ops::script::did_you_mean(&bare, all()))
                })
                .collect()
        };
        let unfiltered = filter.names.is_empty() && filter.prefix.is_none() && !filter.selected;
        let compact = filter
            .compact
            .unwrap_or(unfiltered && matched > SceneFilter::COMPACT_FROM);
        let listed = picked.len().min(filter.limit.unwrap_or(usize::MAX));
        // Colours as the set_* operators take them — sRGB swatches, as a
        // colour picker holds them — so a value read here can be written back
        // unchanged. The linear numbers the renderer uses are not what a
        // script types.
        let rgb = |c: kreate_math::SceneRgb| {
            let s = c.as_swatch();
            [s.r, s.g, s.b]
        };
        // By what sets it: a value read here is one to write back.
        let setting = |id: &str, params: PropertyMap, applies: &dyn Fn(&str) -> bool| {
            let info = self.registry.get(id);
            info.map(|info| settings_json(info, &params, applies))
        };
        let objects: Vec<_> = picked
            .into_iter()
            .take(listed)
            .map(|(id, o)| {
                let t = &o.transform;
                let r = o.angles();
                let kind = match o.data {
                    ObjectData::Empty if o.drawing.is_some() => "drawing",
                    ObjectData::Empty if o.reference.is_some() => "reference",
                    ObjectData::Empty => "empty",
                    ObjectData::Mesh(_) if o.curve.is_some() => "curve",
                    ObjectData::Mesh(_) => "mesh",
                    ObjectData::Camera(_) => "camera",
                    ObjectData::Light(_) => "light",
                    ObjectData::Armature(_) => "armature",
                };
                let (world_pos_mm, world_rot_deg) = doc
                    .object_world_pose_mm_deg(id)
                    .unwrap_or(([0.0; 3], [0.0; 3]));
                if compact {
                    let mut v = json!({
                        "name": o.name,
                        "type": kind,
                        "uid": doc.object_uid(id).map(|u| u.raw()),
                        "location": t.translation.to_array(),
                        "world_position_mm": world_pos_mm,
                        "rotation_deg": world_rot_deg,
                        "visible": doc.is_shown(id),
                        "selected": selected.contains(&id),
                        "parent": o.parent.and_then(|p| doc.object(p)).map(|p| p.name.clone()),
                    });
                    if let Some(entity_uid) = o.resolved_entity_uid() {
                        v["entity_uid"] = json!(entity_uid);
                    }
                    if let Some(ek) = &o.engineering_kind {
                        v["engineering_kind"] = json!(ek);
                    }
                    if !o.engineering_props.is_empty() {
                        v["engineering_props"] =
                            kreate::korchestra::engineering_props_to_json(&o.engineering_props);
                    }
                    if let Some(m) = shown.mesh(id) {
                        let local = shown.bounds(&m);
                        if local.min.x <= local.max.x {
                            let size = (local.max - local.min).as_dvec3() * t.scale;
                            v["dimensions"] = json!(size.abs().to_array());
                        }
                        if self.modifiers.boolean_failed(id) {
                            v["boolean_failed"] = json!(true);
                        }
                    }
                    return v;
                }
                let mut v = json!({
                    "name": o.name,
                    "type": kind,
                    "location": t.translation.to_array(),
                    "world_position_mm": world_pos_mm,
                    // In radians, as every operator takes it, so a value read
                    // here goes back unchanged; and in degrees, to read.
                    "rotation": [r.x, r.y, r.z],
                    "rotation_degrees": [r.x.to_degrees(), r.y.to_degrees(), r.z.to_degrees()],
                    "rotation_deg": world_rot_deg,
                    "scale": t.scale.to_array(),
                    "visible": doc.is_shown(id),
                    "selected": selected.contains(&id),
                    "active": doc.selection.active == Some(id),
                    "parent": o.parent.and_then(|p| doc.object(p)).map(|p| p.name.clone()),
                    "uid": doc.object_uid(id).map(|u| u.raw()),
                });
                if let Some(entity_uid) = o.resolved_entity_uid() {
                    v["entity_uid"] = json!(entity_uid);
                }
                if let Some(ek) = &o.engineering_kind {
                    v["engineering_kind"] = json!(ek);
                }
                if !o.engineering_props.is_empty() {
                    v["engineering_props"] =
                        kreate::korchestra::engineering_props_to_json(&o.engineering_props);
                }
                match o.data {
                    ObjectData::Mesh(mesh) => {
                        if let Some(m) = shown.mesh(id).or_else(|| doc.mesh_arc(mesh).cloned()) {
                            v["vertices"] = json!(m.num_verts());
                            v["faces"] = json!(m.num_faces());
                            // Blender's Dimensions: the mesh's own extent times
                            // the scale. And where it is in the world, which is
                            // what placing one thing on another needs.
                            let local = shown.bounds(&m);
                            if local.min.x <= local.max.x {
                                let size = (local.max - local.min).as_dvec3() * t.scale;
                                v["dimensions"] = json!(size.abs().to_array());
                                let world = doc.world_transform(id);
                                if let Some((lo, hi)) = scripting::world_box(&m, local, &world) {
                                    v["bounds"] =
                                        json!({ "min": lo.to_array(), "max": hi.to_array() });
                                }
                            }
                        }
                        let slots: Vec<_> = (0..32)
                            .map_while(|slot| doc.material_id_at(id, slot))
                            .filter_map(|m| doc.material(m).map(|mat| json!({ "name": mat.name, "uid": doc.material_uid(m).map(|u| u.raw()) })))
                            .collect();
                        v["materials"] = json!(slots);
                        // What each slot is made of, where it is painted over.
                        if doc.object(id).is_some_and(|o| !o.looks.is_empty()) {
                            let made: Vec<_> = (0..slots.len())
                                .map(|slot| doc.made_of(id, slot).and_then(|m| doc.material(m)))
                                .map(|m| json!(m.map(|m| m.name.as_str())))
                                .collect();
                            v["made_of"] = json!(made);
                        }
                        if self.modifiers.boolean_failed(id) {
                            v["boolean_failed"] = json!(true);
                            v["warning"] = json!(
                                "a boolean modifier gave up (too many faces): the object shows its mesh uncut"
                            );
                        }
                    }
                    ObjectData::Light(light) => {
                        if let Some(l) = doc.light(light) {
                            use kreate_ops::ops::object::{light_param_applies, light_params};
                            let p = light_params(l);
                            let applies = |name: &str| {
                                light_param_applies(p.kind, name)
                                    && match name {
                                        "exposure" => l.exposure != 0.0,
                                        "cast_shadow" => !l.cast_shadow,
                                        "affect_diffuse" => !l.affect_diffuse,
                                        "affect_specular" => !l.affect_specular,
                                        "visible_to_camera" => !l.visible_to_camera,
                                        "spread" => p.spread < 3.1,
                                        "temperature" => l.temperature.is_some(),
                                        _ => true,
                                    }
                            };
                            v["light"] =
                                json!(setting("light.set_properties", p.to_map(), &applies));
                            // What is on the lamp's box, and what other lines
                            // than that one set.
                            if let Some(lumens) = l.lumens() {
                                v["light"]["lumens"] = json!(lumens.round());
                            }
                            if !l.group.is_empty() {
                                v["light"]["group"] = json!(l.group);
                            }
                            if let Some(picture) = l.picture.and_then(|i| doc.image(i)) {
                                v["light"]["picture"] = json!(picture.name);
                            }
                            for (key, reach) in [
                                ("lights", &o.light_links.lit),
                                ("shadows_of", &o.light_links.shadowed),
                            ] {
                                if reach.is_all() {
                                    continue;
                                }
                                let named: Vec<&str> = (doc.objects())
                                    .filter(|(_, o)| reach.objects.contains(&o.uid))
                                    .map(|(_, o)| o.name.as_str())
                                    .collect();
                                let which = if reach.only { "only" } else { "all_but" };
                                v["light"][key] = json!({ which: named });
                            }
                        }
                    }
                    ObjectData::Camera(camera) => {
                        if let Some(c) = doc.camera(camera) {
                            v["camera"] = json!({
                                "focal_length_mm": c.focal_length_mm,
                                "auto_exposure": c.auto_exposure,
                                "meter_picture": c.meter_picture,
                                "f_stop": c.f_stop,
                                "iso": c.iso,
                                "exposure_compensation": c.exposure_compensation,
                                "white_balance": c.white_balance,
                            });
                        }
                    }
                    _ => {}
                }
                if !o.modifiers.is_empty() {
                    v["modifiers"] = self.modifiers_json(o);
                }
                if let Some(c) = doc.collection_of(id).and_then(|c| doc.collection(c)) {
                    v["collection"] = json!(c.name);
                }
                if let Some(v) = v.as_object_mut() {
                    v.extend(kreate::described::described(&self.registry, doc, id));
                }
                // A body's design history, a sketch's state and a part's
                // mate: what an assistant changes a design through, rather
                // than making its shape again.
                if !o.features.is_empty() {
                    let status = self.modifiers.body_status(o.uid).unwrap_or_default();
                    v["features"] = features_json(doc, id, &o.name, status);
                }
                if let Some(d) = o.drawing.as_deref() {
                    let free = d.freedom();
                    v["drawing"] = json!({
                        "entities": d.entities.len(),
                        "constraints": d.constraints.len(),
                        "free": free,
                        "fully_defined": free == 0,
                        "detail": "get_drawing for its entities, constraints and dimensions",
                    });
                }
                if let Some(r) = o.reference.as_deref() {
                    // As reference.set takes it.
                    v["reference"] = json!({
                        "film": r.is_film(),
                        "pixels": r.size,
                        "height": r.height,
                        "opacity": r.opacity,
                        "depth": r.depth.tag(),
                        "in_camera": r.in_camera,
                        "start": r.start,
                        "skip": r.skip,
                        "speed": r.speed,
                    });
                }
                if let Some(m) = &o.mate {
                    v["mate"] = json!({
                        "to": doc.object_by_uid(m.target).and_then(|t| doc.object(t)).map(|t| t.name.clone()),
                        "offset": m.offset,
                        "angle": m.angle,
                    });
                }
                v
            })
            .collect();
        // How many objects wear each material, counted in one look through
        // the scene rather than one for every material in it.
        let mut users: std::collections::HashMap<_, usize> = Default::default();
        for (oid, _) in doc.objects() {
            let mut worn: Vec<_> = (0..32)
                .map_while(|slot| doc.material_id_at(oid, slot))
                .collect();
            worn.sort_unstable();
            worn.dedup();
            for m in worn {
                *users.entry(m).or_default() += 1;
            }
        }
        let materials: Vec<_> = doc
            .materials()
            .map(|(mid, m)| {
                // Its pictures, by the names material.set_image has for them,
                // and what else its nodes read.
                let graph = m.graph.as_ref();
                let stuff = m;
                let m = &m.flat().material;
                let name = |id| doc.image(id).map(|i| i.name.clone());
                let read = graph.map(|g| g.images()).unwrap_or_default();
                let told = kreate_scene::MaterialMap::ALL.iter().filter_map(|map| {
                    let image = m.map(*map)?;
                    let shown = graph.is_none() || read.contains(&image);
                    shown.then_some((map.tag(), image))
                });
                let told: Vec<_> = told.collect();
                let rest = read.iter().filter(|id| !told.iter().any(|(_, i)| i == *id));
                let rest: Vec<_> = rest.filter_map(|id| name(*id)).collect();
                let maps = told
                    .iter()
                    .filter_map(|(tag, image)| Some((tag.to_string(), json!(name(*image)?))));
                let maps: serde_json::Map<_, _> = maps.collect();
                let mut v = json!({
                    "name": m.name,
                    "uid": doc.material_uid(mid).map(|u| u.raw()),
                    "users": users.get(&mid).copied().unwrap_or(0),
                    "maps": maps,
                    "images": rest,
                    "base_color": rgb(m.base_color),
                    "metallic": m.metallic,
                    "roughness": m.roughness,
                    "alpha": m.alpha,
                    "emission": rgb(m.emission),
                    "emission_strength_nits": m.emission_strength,
                    "transmission": m.transmission,
                    "ior": m.ior,
                    "uses_nodes": graph.is_some(),
                    "library": stuff.physical.as_deref(),
                    "density_kg_m3": stuff.density,
                });
                if !compact {
                    let figures = kreate_scene::material_library::engineering_of(stuff);
                    for (property, value) in figures.iter() {
                        v[property.tag()] = json!(value);
                    }
                }
                v
            })
            .collect();
        json!({
            // What every number here and every operator's parameters are in,
            // and the unit the user sees lengths in on screen.
            "units": {
                "length": "m",
                "angle": "rad",
                "display_length": doc.design.length_unit.tag(),
            },
            "file": self.file.path().map(|p| p.display().to_string()),
            "mode": self.op_ctx.mode.tag(),
            "frame": doc.playback.frame,
            "cursor": doc.cursor.to_array(),
            "object_count": total,
            "objects_listed": objects.len(),
            "not_found": not_found,
            "objects": objects,
            "note": if compact || objects.len() < matched {
                Some(format!(
                    "{} of {total} objects listed{}: ask with objects=[names], prefix=\"...\" or selected=true for the full detail of some, limit=n for fewer, compact=false for all of it",
                    objects.len(),
                    if compact { ", in short" } else { "" }
                ))
            } else {
                None
            },
            "materials": materials,
            // The design's named numbers, what is held to them, the
            // measurements left on it, and where the timeline is rolled back
            // to: change a parameter with design.parameter_set and every
            // dimension and feature bound to it follows.
            "parameters": doc.design.parameters.iter().map(|p| json!({
                "name": p.name,
                "expression": p.expression,
                "value": p.value,
            })).collect::<Vec<_>>(),
            "bindings": doc.design.bindings.iter().map(|b| json!({
                "target": bound_json(doc, &b.target),
                "expression": b.expression,
            })).collect::<Vec<_>>(),
            "measurements": doc.design.measurements.iter().enumerate().map(|(i, m)| json!({
                "index": i,
                "length": m.length(),
                "angle": m.angle(),
            })).collect::<Vec<_>>(),
            // The makes of the design, and which of them it is now: see
            // design.config_use.
            "configurations": doc.design.configurations.iter().map(|c| json!({
                "name": c.name,
                "values": c.values.iter().cloned().collect::<std::collections::BTreeMap<_, _>>(),
                "features_left_out": c.left_out.len(),
            })).collect::<Vec<_>>(),
            "configuration": doc.design.configuration
                .and_then(|at| doc.design.configurations.get(at))
                .map(|c| &c.name),
            "rollback": doc.design.rollback,
            // A building's floors, and the lines it is set out by.
            "storeys": doc.design.storeys.iter().map(|s| json!({
                "name": s.name,
                "level": s.level,
                "height": s.height,
            })).collect::<Vec<_>>(),
            "grid": doc.design.grid.iter().map(|g| json!({
                "name": g.name,
                "axis": (["x", "y"][(g.axis as usize).min(1)]),
                "at": g.at,
            })).collect::<Vec<_>>(),
            "drawing_sheets": doc.design.sheets.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "images": doc
                .images()
                .map(|(iid, i)| json!({ "name": i.name, "uid": doc.image_uid(iid).map(|u| u.raw()), "width": i.width(), "height": i.height() }))
                .collect::<Vec<_>>(),
            // The one a picture is made through when none is named.
            "scene_camera": doc.scene_camera.and_then(|c| doc.object(c)).map(|o| o.name.clone()),
            "world": doc.active_world().and_then(|w| doc.world(w)).map(|w| {
                let p = kreate_ops::ops::object::world_params(w).to_map();
                let image = match w.background {
                    kreate_scene::Background::Image(i) => doc.image(i).map(|i| i.name.clone()),
                    _ => None,
                };
                let mut v = json!(setting("world.set_properties", p, &|name| {
                    name != "color" || (image.is_none() && w.sky().is_none())
                }));
                if let Some(image) = image {
                    v["image"] = json!(image);
                }
                use kreate_ops::ops::lighting::{fog_params_of, sky_params_of};
                if let Some(sky) = sky_params_of(w) {
                    v["sky"] = json!(setting("world.set_sky", sky.to_map(), &|_| true));
                }
                if let Some(fog) = fog_params_of(w) {
                    v["fog"] = json!(setting("world.set_fog", fog.to_map(), &|_| true));
                }
                v
            }),
            // The exposure the picture is being made at, and whether the meter
            // chose it or the scene camera's dials did.
            "view": {
                "shading": format!("{:?}", self.ui.view_status.shading),
                "environment": self.ui.studio_preset.name(),
                "exposure_ev": self.ui.view_status.exposure,
                "metered": self.ui.view_status.metered,
                "through_camera": self.camera_view_object.and_then(|id| doc.object(id)).map(|o| o.name.clone()),
            },
            "last_operation": self.history.last().map(|e| self.step_told(e)),
        })
    }
}

/// What an operator would set to what it is, by the names it takes that by: of
/// `params`, those that `applies`.
fn settings_json(
    info: &kreate_ops::OperatorInfo,
    params: &PropertyMap,
    applies: &dyn Fn(&str) -> bool,
) -> serde_json::Value {
    use kreate_reflect::PropertyKind;
    use serde_json::json;
    let shown = info.schema.iter().filter(|d| !d.hidden && applies(d.name));
    let value = |d: &kreate_reflect::PropertyDesc| {
        Some(match (&d.kind, params.get(d.name)?) {
            (PropertyKind::Enum { variants }, PropertyValue::Enum(i)) => {
                json!(variants.get(*i as usize))
            }
            (_, PropertyValue::Bool(v)) => json!(v),
            (_, PropertyValue::Int(v)) => json!(v),
            (_, PropertyValue::Float(v)) => json!(v),
            (_, PropertyValue::Vec3(v)) => json!(v),
            (_, other) => json!(d.script_value(other)),
        })
    };
    shown
        .filter_map(|d| Some((d.name.to_string(), value(d)?)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// `shot.png` for the front, where one name is given for several pictures:
/// `shot-front.png`.
fn numbered(path: &std::path::Path, view: &str) -> std::path::PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let of_a_file = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    let view: String = view
        .chars()
        .map(|c| if of_a_file(c) { c } else { '_' })
        .collect();
    let kind = path.extension().unwrap_or("png".as_ref()).to_string_lossy();
    path.with_file_name(format!("{stem}-{view}.{kind}"))
}

/// What an object is, for saying what a script changed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ObjectSnap {
    name: String,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
    dimensions: Option<[f64; 3]>,
    vertices: u32,
    faces: u32,
    features: usize,
    visible: bool,
    parent: Option<u64>,
}

/// What every object shows, for an answer that asks after many of them.
///
/// [`App::evaluated_mesh_for`] looks through the evaluated meshes for the one
/// it is asked for. Asked once for each object in turn that is the whole list
/// read as many times as it is long — twenty-five million steps for a scene of
/// five thousand parts, and a script takes several such looks — so an answer
/// about the whole scene makes the list into a map first.
struct Shown<'a> {
    app: &'a App,
    evaluated: std::collections::HashMap<ObjectId, &'a Arc<MeshData>>,
    /// What a section cut was made from, by the cut mesh.
    whole: std::collections::HashMap<*const MeshData, &'a Arc<MeshData>>,
    /// Bounds already measured, by mesh: a thousand copies of a bolt share
    /// one. The mesh is kept with them, so its address cannot come to be
    /// another's while they are.
    bounds: std::cell::RefCell<
        std::collections::HashMap<*const MeshData, (Arc<MeshData>, kreate_math::Aabb)>,
    >,
}

impl<'a> Shown<'a> {
    fn of(app: &'a App) -> Self {
        Self {
            app,
            evaluated: app.evaluated.iter().map(|(id, m)| (*id, m)).collect(),
            whole: app.uncut(),
            bounds: Default::default(),
        }
    }

    /// The mesh [`App::evaluated_mesh_for`] gives.
    fn mesh(&self, id: ObjectId) -> Option<Arc<MeshData>> {
        match self.evaluated.get(&id) {
            Some(m) => Some((*self.whole.get(&Arc::as_ptr(m)).unwrap_or(m)).clone()),
            None => self.app.unevaluated_mesh(id),
        }
    }

    fn bounds(&self, mesh: &Arc<MeshData>) -> kreate_math::Aabb {
        self.bounds
            .borrow_mut()
            .entry(Arc::as_ptr(mesh))
            .or_insert_with(|| (mesh.clone(), mesh.bounds()))
            .1
    }
}

impl App {
    /// Cached evaluated mesh for `id` (unwrapping section cuts), falling back to
    /// base/feature evaluation only when `id` is hidden or not yet evaluated.
    ///
    /// For one object. An answer about many asks [`Shown`].
    pub(super) fn evaluated_mesh_for(&self, id: ObjectId) -> Option<Arc<MeshData>> {
        let Some((_, mesh)) = self.evaluated.iter().find(|(eid, _)| *eid == id) else {
            return self.unevaluated_mesh(id);
        };
        Some(self.sectioned.whole_of(mesh).unwrap_or(mesh).clone())
    }

    /// The mesh of an object the viewport has not evaluated: a hidden one, or
    /// one made since the last look.
    fn unevaluated_mesh(&self, id: ObjectId) -> Option<Arc<MeshData>> {
        let o = self.doc.object(id)?;
        let m = o.mesh()?;
        if o.features.is_empty() && o.curve.is_none() {
            self.doc.mesh_arc(m).cloned()
        } else {
            kreate_scene::modifier::shown_base(&self.doc, id)
        }
    }

    /// Every object as `ObjectSnap`s, by uid.
    pub(super) fn scene_snapshot(&self) -> std::collections::BTreeMap<u64, ObjectSnap> {
        let doc = &self.doc;
        let meshes = Shown::of(self);
        doc.objects()
            .filter_map(|(id, o)| {
                let uid = doc.object_uid(id)?.raw();
                let t = o.transform;
                let r = o.angles();
                let (dimensions, vertices, faces) = match meshes.mesh(id) {
                    Some(m) => {
                        let b = meshes.bounds(&m);
                        let dims = (b.min.x <= b.max.x).then(|| {
                            let d = (b.max - b.min).as_dvec3() * t.scale;
                            [d.x.abs(), d.y.abs(), d.z.abs()]
                        });
                        (dims, m.num_verts(), m.num_faces())
                    }
                    None => (None, 0, 0),
                };
                Some((
                    uid,
                    ObjectSnap {
                        name: o.name.clone(),
                        location: t.translation.to_array(),
                        rotation: r.to_array(),
                        scale: t.scale.to_array(),
                        dimensions,
                        vertices,
                        faces,
                        features: o.features.len(),
                        visible: doc.is_shown(id),
                        parent: o.parent.and_then(|p| doc.object_uid(p)).map(|u| u.raw()),
                    },
                ))
            })
            .collect()
    }
}

impl App {
    /// What is news to an assistant, said with its next answer: what the
    /// person did meanwhile, and what it asked for that has come.
    pub(super) fn news_for_assistant(&mut self) -> Option<serde_json::Value> {
        let mut news = serde_json::Map::new();
        if let Some(did) = self.user_changes_since_mark() {
            news.insert("user_changes_since_your_last_call".into(), did);
        }
        let came = std::mem::take(&mut self.ai_arrived);
        if !came.is_empty() {
            news.insert("arrived_since_your_last_call".into(), came.into());
        }
        (!news.is_empty()).then(|| news.into())
    }

    /// What the person did since an assistant last heard from the
    /// document: the history steps made since (or how many were undone),
    /// and what they changed. `None` when nothing was.
    pub(super) fn user_changes_since_mark(&self) -> Option<serde_json::Value> {
        use serde_json::json;
        let (mark, before) = self.ai_mark.as_ref()?;
        let now = self.history.cursor();
        let changes = scene_changes(before, &self.scene_snapshot());
        let steps: Vec<String> = if now > *mark {
            self.history.entries()[*mark..now]
                .iter()
                .map(|e| self.step_told(e))
                .collect()
        } else {
            Vec::new()
        };
        let empty = |k: &str| changes[k].as_array().is_none_or(|a| a.is_empty());
        if steps.is_empty()
            && now >= *mark
            && empty("added")
            && empty("removed")
            && empty("changed")
        {
            return None;
        }
        let mut v = json!({ "changes": changes });
        if !steps.is_empty() {
            v["steps"] = json!(steps);
        }
        if now < *mark {
            v["undone"] = json!(mark - now);
        }
        Some(v)
    }
}

/// How many steps an `undo` or a `redo` call means.
pub(super) fn steps_of(params: &serde_json::Value) -> u64 {
    let steps = params.get("steps").and_then(|v| v.as_u64());
    steps.unwrap_or(1).clamp(1, 1000)
}

/// The studio an `environment` call changes to, if it names one.
pub(super) fn studio_asked(
    params: &serde_json::Value,
) -> Result<Option<kreate_render::studio::Preset>, String> {
    use kreate_render::studio::Preset;
    let Some(name) = params.get("name").and_then(|v| v.as_str()) else {
        return Ok(None);
    };
    let room = Preset::from_name(name).ok_or_else(|| {
        format!(
            "no environment {name:?}; one of {}",
            Preset::ALL.map(|p| p.name()).join(", ")
        )
    })?;
    Ok(Some(room))
}

/// What changed between two snapshots, said briefly: objects added and
/// removed, and for each one that changed, what did and from what to what.
pub(super) fn scene_changes(
    before: &std::collections::BTreeMap<u64, ObjectSnap>,
    after: &std::collections::BTreeMap<u64, ObjectSnap>,
) -> serde_json::Value {
    use serde_json::json;
    let near = |a: &[f64; 3], b: &[f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
    let round = |v: &[f64; 3]| v.map(|x| (x * 1e6).round() / 1e6);
    let added: Vec<&str> = after
        .iter()
        .filter(|(uid, _)| !before.contains_key(uid))
        .map(|(_, s)| s.name.as_str())
        .collect();
    let removed: Vec<&str> = before
        .iter()
        .filter(|(uid, _)| !after.contains_key(uid))
        .map(|(_, s)| s.name.as_str())
        .collect();
    let mut changed = Vec::new();
    for (uid, b) in before {
        let Some(a) = after.get(uid) else { continue };
        if a == b {
            continue;
        }
        let mut what = serde_json::Map::new();
        if a.name != b.name {
            what.insert("renamed".into(), json!([b.name, a.name]));
        }
        if !near(&a.location, &b.location) {
            what.insert(
                "location".into(),
                json!([round(&b.location), round(&a.location)]),
            );
        }
        if !near(&a.rotation, &b.rotation) {
            what.insert(
                "rotation".into(),
                json!([round(&b.rotation), round(&a.rotation)]),
            );
        }
        if !near(&a.scale, &b.scale) {
            what.insert("scale".into(), json!([round(&b.scale), round(&a.scale)]));
        }
        match (&b.dimensions, &a.dimensions) {
            (Some(x), Some(y)) if !near(x, y) => {
                what.insert("dimensions".into(), json!([round(x), round(y)]));
            }
            (x, y) if x.is_some() != y.is_some() => {
                what.insert(
                    "dimensions".into(),
                    json!([x.map(|v| round(&v)), y.map(|v| round(&v))]),
                );
            }
            _ => {}
        }
        if (a.vertices, a.faces) != (b.vertices, b.faces) {
            what.insert("vertices".into(), json!([b.vertices, a.vertices]));
            what.insert("faces".into(), json!([b.faces, a.faces]));
        }
        if a.features != b.features {
            what.insert("features".into(), json!([b.features, a.features]));
        }
        if a.visible != b.visible {
            what.insert("visible".into(), json!(a.visible));
        }
        if a.parent != b.parent {
            what.insert(
                "parent".into(),
                json!(a.parent.and_then(|p| after.get(&p)).map(|p| p.name.clone())),
            );
        }
        if !what.is_empty() {
            what.insert("name".into(), json!(a.name));
            changed.push(serde_json::Value::Object(what));
        }
    }
    json!({ "added": added, "removed": removed, "changed": changed })
}

/// Why a feature did not come out as asked, for an assistant.
fn feature_warning(why: &'static str) -> &'static str {
    match why {
        "feature-failed-sketch" => "makes nothing: its sketch is gone",
        "feature-failed-region" => {
            "makes nothing: its sketch no longer has the region it was made from"
        }
        "feature-failed-edges" => {
            "rounds nothing: the edges it was put on are no longer where they were"
        }
        "feature-failed-source" => {
            "repeats nothing: the feature before it is suppressed or made nothing"
        }
        "feature-failed-goal" => {
            "makes nothing: the face or the plane it goes up to is gone, or is not in front of it"
        }
        "feature-failed-split" => {
            "cuts nothing: the plane it cuts along is gone, or misses the body"
        }
        kreate_scene::feature::NOT_EXACT => {
            "the exact CAD kernel could not make this, so the whole body is of flat faces, in a STEP file too: try a smaller radius or thickness, or another order of the features"
        }
        other => other,
    }
}

/// A body's features in their order, each with what `feature.set` edits —
/// its `amount` means a different thing for each kind, said in
/// `amount_is` — and a ready line to change it.
fn features_json(
    doc: &Document,
    id: kreate_scene::ObjectId,
    body: &str,
    status: &[kreate_scene::feature::FeatureStatus],
) -> serde_json::Value {
    use kreate_scene::feature::Shape;
    use serde_json::json;
    let Some(o) = doc.object(id) else {
        return json!([]);
    };
    let uid = doc.object_uid(id);
    o.features
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let (amount, amount_is): (Option<f64>, &str) = match &f.shape {
                Shape::Extrude { distance, .. } => (Some(*distance), "distance in metres"),
                Shape::Revolve { angle, .. } => (Some(*angle), "angle in radians"),
                Shape::Round { radius, .. } => (Some(*radius), "radius in metres"),
                Shape::Shell { thickness, .. } => (Some(*thickness), "wall thickness in metres"),
                Shape::Draft { angle, .. } => (Some(*angle), "draft angle in radians"),
                Shape::Pattern { count, .. } | Shape::Circular { count, .. } => {
                    (Some(f64::from(*count)), "count")
                }
                Shape::Sweep { scale_end, .. } => (Some(*scale_end), "the profile's scale at the end"),
                Shape::SheetMetal { height, .. } => (Some(*height), "flange height in metres"),
                Shape::Hole { depth, .. } => (Some(*depth), "depth in metres"),
                Shape::Rib { thickness, .. } => (Some(*thickness), "rib thickness in metres"),
                Shape::Mirror { .. }
                | Shape::Split { .. }
                | Shape::Loft { .. }
                | Shape::ImportedBrep { .. } => (None, "nothing: not edited by amount"),
            };
            // Where an extrude ends, or what a split cuts along.
            let goal = |goal: &kreate_scene::feature::Goal| {
                use kreate_scene::feature::Goal;
                match goal {
                    Goal::Face(_) => json!("a face"),
                    Goal::Plane(uid) => {
                        let plane = doc.object_by_uid(*uid).and_then(|id| doc.object(id));
                        json!({ "plane": plane.map(|o| o.name.clone()) })
                    }
                    Goal::Across { axis, at } => json!({
                        "axis": (["x", "y", "z"][(*axis as usize).min(2)]),
                        "offset": at,
                    }),
                }
            };
            let mut v = json!({
                "index": i,
                // Its place on the document's timeline: what design.bind
                // (kind="feature") takes as its index.
                "order": f.order,
                "kind": f.kind_tag(),
                "name": f.name,
                "operation": f.operation.tag(),
                "suppressed": f.suppressed,
                "sketch": doc.object_by_uid(f.sketch).and_then(|s| doc.object(s)).map(|s| s.name.clone()),
                "regions": f.seeds.len(),
                "amount": amount,
                "amount_is": amount_is,
            });
            if let Some(why) = status.get(i).copied().flatten() {
                v["warning"] = json!(feature_warning(why));
            }
            match &f.shape {
                Shape::Extrude { symmetric, more, .. } => {
                    v["symmetric"] = json!(symmetric);
                    v["second"] = json!(more.second);
                    v["offset"] = json!(more.offset);
                    v["taper"] = json!(more.taper);
                    if more.old_lean {
                        v["taper_is"] = json!("as before 0.30, when this was made: positive narrows it along the sketch's normal, but for an outline with ellipses or splines");
                    }
                    v["through"] = json!(more.through);
                    if let Some(to) = &more.to {
                        v["up_to"] = goal(to);
                    }
                }
                Shape::Split { by, other } => {
                    v["along"] = goal(by);
                    v["keeps"] = json!(if *other { "front" } else { "back" });
                }
                Shape::Round { chamfer, edges, distance2, radius2, .. } => {
                    v["chamfer"] = json!(chamfer);
                    v["edges"] = json!(edges.len());
                    if *distance2 > 0.0 {
                        v["distance2"] = json!(distance2);
                    }
                    if *radius2 > 0.0 {
                        v["radius2"] = json!(radius2);
                    }
                }
                Shape::Shell { open, open_faces, .. } => {
                    v["open_side"] = json!(kreate_scene::feature::SHELL_SIDES.get(*open as usize));
                    if !open_faces.is_empty() {
                        v["open_faces"] = json!(open_faces.len());
                    }
                }
                Shape::Draft { pull, neutral, .. } => {
                    v["pull"] = json!(pull);
                    v["neutral"] = json!(neutral);
                }
                Shape::Rib { depth, flip, .. } => {
                    v["depth"] = json!(depth);
                    v["flip"] = json!(flip);
                }
                Shape::ImportedBrep { brep } => {
                    v["brep_bytes"] = json!(brep.len());
                }
                Shape::Pattern { count2, step, step2, .. } => {
                    v["step"] = json!(step);
                    v["count2"] = json!(count2);
                    v["step2"] = json!(step2);
                }
                Shape::Circular { axis, angle, .. } => {
                    v["axis"] = json!(axis);
                    v["angle"] = json!(angle);
                }
                Shape::Hole { diameter, through, .. } => {
                    v["diameter"] = json!(diameter);
                    v["through"] = json!(through);
                }
                Shape::SheetMetal { thickness, radius, angle, flat, own, .. } => {
                    v["thickness"] = json!(thickness);
                    v["bend_radius"] = json!(radius);
                    v["bend_angle"] = json!(angle);
                    v["flat"] = json!(flat);
                    if !own.is_empty() {
                        v["own_flanges"] = own
                            .iter()
                            .map(|f| json!({ "height": f.height, "angle": f.angle }))
                            .collect();
                    }
                }
                _ => {}
            }
            // Which features a pattern, a ring or a mirror repeats, by index.
            if let Some(of) = f.repeats().filter(|of| !of.is_empty()) {
                let places = o.features.iter().enumerate();
                let named = places.filter(|(_, f)| of.contains(&f.order));
                v["repeats"] = named.map(|(i, _)| json!(i)).collect();
            }
            // Held to an expression: changing the amount by hand would be
            // undone by the next evaluation; change the parameter instead.
            if let Some(b) = doc.design.bindings.iter().find(|b| {
                matches!(b.target, kreate_scene::design::Bound::FeatureAmount { body, order }
                    if Some(body) == uid && order == f.order)
            }) {
                v["bound_to"] = json!(b.expression);
            }
            if amount.is_some() {
                v["edit"] = json!(format!(
                    "kreate.ops.feature.set(body=\"{body}\", index={i}, amount=...)"
                ));
            }
            v
        })
        .collect()
}

/// What a binding holds, by names an assistant can find in the scene.
fn bound_json(doc: &Document, b: &kreate_scene::design::Bound) -> serde_json::Value {
    use kreate_scene::design::Bound;
    use serde_json::json;
    let name = |uid| {
        doc.object_by_uid(uid)
            .and_then(|o| doc.object(o))
            .map(|o| o.name.clone())
    };
    match b {
        Bound::SketchDimension { sketch, index } => {
            json!({ "sketch_dimension": { "sketch": name(*sketch), "constraint": index } })
        }
        Bound::FeatureAmount { body, order } => {
            let index = doc
                .object_by_uid(*body)
                .and_then(|o| doc.object(o))
                .and_then(|o| o.features.iter().position(|f| f.order == *order));
            json!({ "feature": { "body": name(*body), "index": index } })
        }
        Bound::DrawingDimension { drawing, dim } => {
            json!({ "drawing_dimension": { "drawing": name(*drawing), "dimension": dim } })
        }
        Bound::Element {
            object,
            name: parameter,
        } => json!({ "element": { "object": name(*object), "parameter": parameter } }),
    }
}

/// How far apart two surfaces are: each vertex of one to the nearest
/// triangle of the other, both ways, the least of it. Vertex to vertex when
/// the meshes are too big to afford that, and said so.
fn surface_gap(
    va: &[kreate_math::Vec3],
    ta: &[kreate_mesh::intersect::Triangle],
    vb: &[kreate_math::Vec3],
    tb: &[kreate_mesh::intersect::Triangle],
) -> (f64, &'static str) {
    use kreate_scene::physics::collide::closest_on_triangle;
    let work = va.len() * tb.len() + vb.len() * ta.len();
    let mut best = f32::MAX;
    if work <= 20_000_000 {
        for (verts, tris) in [(va, tb), (vb, ta)] {
            for p in verts {
                for t in tris {
                    let d = closest_on_triangle(*p, t[0], t[1], t[2]).distance(*p);
                    best = best.min(d);
                }
            }
        }
        (best as f64, "vertex to surface")
    } else {
        for p in va {
            for q in vb {
                best = best.min(p.distance(*q));
            }
        }
        (best as f64, "vertex to vertex (the meshes are large)")
    }
}

/// The objects to hide so that only `only` shows: every visible one that is
/// neither named nor an ancestor of one named. A hidden parent hides its
/// children, so hiding the empty a rig hangs from left the pictures blank.
fn hidden_for_only(doc: &Document, only: &[kreate_scene::ObjectId]) -> Vec<kreate_scene::ObjectId> {
    let mut keep: Vec<kreate_scene::ObjectId> = Vec::new();
    for id in only {
        let mut at = Some(*id);
        while let Some(here) = at {
            if keep.contains(&here) {
                break;
            }
            keep.push(here);
            at = doc.object(here).and_then(|o| o.parent);
        }
    }
    doc.objects()
        .filter(|(id, o)| o.visible && !keep.contains(id))
        .map(|(id, _)| id)
        .collect()
}

/// How many pictures one `capture` takes: each is drawn, sent and looked at.
const MOST_PICTURES: usize = 8;

/// How much of a history step's script line `get_history` gives.
const HISTORY_LINE: usize = 240;

/// Which objects `get_scene` lists, and how much of each.
#[derive(Clone, Debug, Default)]
pub(super) struct SceneFilter {
    /// Only these, by name, or by a pattern with a `*` in it; empty for all.
    pub names: Vec<String>,
    /// Only names starting so.
    pub prefix: Option<String>,
    /// Only the selected.
    pub selected: bool,
    /// At most this many.
    pub limit: Option<usize>,
    /// A short line each; `None` decides by how many there are.
    pub compact: Option<bool>,
}

impl SceneFilter {
    /// Past this many objects, an unfiltered listing is the short kind.
    pub const COMPACT_FROM: usize = 120;
}

fn overlaps_json_on(
    doc: &Document,
    tolerance: f64,
    exact: bool,
    scope: Option<&[kreate_scene::ObjectId]>,
    limit: std::time::Duration,
) -> serde_json::Value {
    use serde_json::json;
    let started = std::time::Instant::now();
    let boxes: Vec<_> = doc
        .objects()
        .filter(|(id, _)| doc.is_shown(*id) && scope.is_none_or(|s| s.contains(id)))
        .filter_map(|(id, o)| Some((id, o.name.clone(), doc.object_world_bounds(id)?)))
        .collect();
    let related = |a, b| {
        let mut up = doc.object(a).and_then(|o| o.parent);
        while let Some(p) = up {
            if p == b {
                return true;
            }
            up = doc.object(p).and_then(|o| o.parent);
        }
        false
    };
    let mut pairs = Vec::new();
    let mut touching = Vec::new();
    let mut candidates: Vec<(usize, usize, kreate_math::DVec3)> = Vec::new();
    for (i, (a, _, (alo, ahi))) in boxes.iter().enumerate() {
        for (j, (b, _, (blo, bhi))) in boxes.iter().enumerate().skip(i + 1) {
            let depth = ahi.min(*bhi) - alo.max(*blo);
            if depth.min_element() > tolerance && !related(*a, *b) && !related(*b, *a) {
                candidates.push((i, j, depth));
            }
        }
    }
    candidates.sort_by(|x, y| {
        let (vx, vy) = (x.2.element_product(), y.2.element_product());
        vy.partial_cmp(&vx).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut unchecked = 0usize;
    for (k, (i, j, depth)) in candidates.iter().enumerate() {
        let (a, an, _) = &boxes[*i];
        let (b, bn, _) = &boxes[*j];
        let depth = *depth;
        if !exact {
            pairs.push(json!({ "a": an, "b": bn, "overlap": depth.to_array() }));
            continue;
        }
        if started.elapsed() > limit {
            unchecked = candidates.len() - k;
            break;
        }
        let mesh = |id| {
            doc.object(id).and_then(|o| o.mesh())?;
            kreate_scene::modifier::shown_base(doc, id)
        };
        let (Some(ma), Some(mb)) = (mesh(*a), mesh(*b)) else {
            continue;
        };
        let (ma, mb) = (&*ma, &*mb);
        let (wa, wb) = (doc.world_transform(*a), doc.world_transform(*b));
        let box_overlap = depth.to_array();
        if let Some((volume, deep)) = kreate_mesh::intersect::shared_volume(ma, wa, mb, wb) {
            if deep < tolerance * 0.1 {
                if volume > 0.0 {
                    touching.push(json!({ "a": an, "b": bn, "depth": deep }));
                }
                continue;
            }
            let own = |m, w: kreate_math::DAffine3| {
                let det = w.matrix3.determinant().abs();
                kreate_mesh::measure::mass_properties(m, |p| p).volume.abs() * det
            };
            let (va, vb) = (own(ma, wa), own(mb, wb));
            let how = if volume >= va * 0.999 {
                format!("{an} inside {bn}")
            } else if volume >= vb * 0.999 {
                format!("{bn} inside {an}")
            } else {
                "crossing".to_string()
            };
            pairs.push(json!({
                "a": an, "b": bn, "contact": how,
                "volume": volume, "depth": deep, "box_overlap": box_overlap,
            }));
            continue;
        }
        let (ta, tb) = (
            kreate_mesh::intersect::world_triangles(ma, wa),
            kreate_mesh::intersect::world_triangles(mb, wb),
        );
        use kreate_mesh::intersect::Contact;
        let how = match kreate_mesh::intersect::contact(&ta, &tb) {
            Contact::Clear => continue,
            Contact::Crossing => "crossing".to_string(),
            Contact::Inside {
                first_in_second: true,
            } => format!("{an} inside {bn}"),
            Contact::Inside {
                first_in_second: false,
            } => format!("{bn} inside {an}"),
        };
        pairs.push(json!({ "a": an, "b": bn, "contact": how, "box_overlap": box_overlap }));
    }
    let mut out = json!({
        "checked": boxes.len(),
        "pairs_tested": candidates.len() - unchecked,
        "overlapping": pairs,
        "touching": touching,
    });
    if unchecked > 0 {
        out["unchecked_pairs"] = json!(unchecked);
        out["note"] = json!(format!(
            "the time limit ran out with {unchecked} pair(s) of overlapping boxes untested, the smallest overlaps; \
             ask again with objects=[...] or selected=true, a longer time_limit, or exact=false"
        ));
    }
    out
}

fn silhouette_json_from(
    path: &str,
    view: &str,
    side: kreate::silhouette::Side,
    meshes: Vec<(Arc<MeshData>, DAffine3)>,
) -> Result<serde_json::Value, String> {
    use kreate::silhouette::{compare, outline, picture_outline};
    use serde_json::json;
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut triangles = Vec::new();
    for (mesh, world) in meshes {
        let p: Vec<DVec3> = mesh
            .positions()
            .iter()
            .map(|q| world.transform_point3(q.as_dvec3()))
            .collect();
        for f in 0..mesh.num_faces() {
            let ring = mesh.face_verts(f);
            for i in 1..ring.len().saturating_sub(1) {
                triangles.push([
                    p[ring[0] as usize],
                    p[ring[i] as usize],
                    p[ring[i + 1] as usize],
                ]);
            }
        }
    }
    if triangles.is_empty() {
        return Err("no mesh to outline".into());
    }
    let (model, plane) = outline(&triangles, side).ok_or("the model has no extent")?;
    let (lo, hi) = triangles.iter().flatten().fold(
        (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let depth = ((lo + hi) * 0.5).dot(side.depth_axis());
    let c = compare(&model, plane, &picture_outline(&bytes)?, side, depth)?;
    let differences: Vec<serde_json::Value> = c
        .differences
        .iter()
        .map(|d| {
            json!({
                "model_has": if d.model_has_more { "more" } else { "less" },
                "at": d.at.map(|v| (v * 1000.0).round() / 1000.0),
                "share": (d.share * 1000.0).round() / 1000.0,
            })
        })
        .collect();
    Ok(json!({
        "view": view,
        "agreement": (c.agreement * 1000.0).round() / 1000.0,
        "model_width_over_height": (c.model_aspect * 1000.0).round() / 1000.0,
        "picture_width_over_height": (c.picture_aspect * 1000.0).round() / 1000.0,
        "differences": differences,
        "png_base64": kreate::bridge::base64(&c.png),
    }))
}

fn proportions_json_from(
    meshes: Vec<(Arc<MeshData>, DAffine3)>,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let mut points = Vec::new();
    for (mesh, world) in meshes {
        points.extend(
            mesh.positions()
                .iter()
                .map(|p| world.transform_point3(p.as_dvec3())),
        );
    }
    let measures = kreate::proportions::measure(&points);
    if measures.is_empty() {
        return Err("no figure to measure".into());
    }
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    Ok(json!({
        "standard": "a realistic adult; a stylised figure departs on purpose",
        "measures": measures
            .iter()
            .map(|m| json!({
                "name": m.name,
                "value": round(m.value),
                "usual": [m.usual.0, m.usual.1],
                "verdict": m.verdict(),
                "how": m.how,
            }))
            .collect::<Vec<_>>(),
    }))
}

fn analyze_mesh_json_from(name: &str, mesh: &MeshData, world: &DAffine3) -> serde_json::Value {
    use serde_json::json;
    let r = kreate::meshcheck::analyze(mesh, world);
    let spots = |list: &[kreate::meshcheck::Spot]| -> Vec<serde_json::Value> {
        list.iter()
            .map(|s| {
                json!({
                    "at": s.at,
                    "count": s.count,
                    "worst": (s.worst * 100.0).round() / 100.0,
                })
            })
            .collect()
    };
    json!({
        "object": name,
        "vertices": r.vertices,
        "faces": { "triangles": r.triangles, "quads": r.quads, "ngons": r.ngons },
        "typical_edge_m": r.edge_length,
        "open_edges": spots(&r.open_edges),
        "non_manifold_edges": spots(&r.non_manifold_edges),
        "degenerate_faces": r.degenerate_faces,
        "sliver_share": (r.sliver_share * 1000.0).round() / 1000.0,
        "bumpy_places": spots(&r.bumpy),
        "asymmetry": r.asymmetry.as_ref().map(|(mean, worst, places)| json!({
            "mean_edges": (mean * 100.0).round() / 100.0,
            "worst_edges": (worst * 100.0).round() / 100.0,
            "places": spots(places),
        })),
    })
}

fn rig_check_json_from(
    doc: &Document,
    rig: kreate_scene::ObjectId,
    degrees: f64,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let report = kreate::rigcheck::check(doc, rig, degrees)?;
    let bones: Vec<serde_json::Value> = report
        .bones
        .iter()
        .map(|b| {
            json!({
                "bone": b.bone,
                "moved_vertices": b.moved,
                "worst_edge_ratio": (b.worst_ratio * 1000.0).round() / 1000.0,
                "torn_edges": b.torn,
                "pinched_edges": b.pinched,
                "worst_at": b.worst_at,
            })
        })
        .collect();
    let idle: Vec<&str> = report
        .bones
        .iter()
        .filter(|b| b.moved == 0)
        .map(|b| b.bone.as_str())
        .collect();
    Ok(json!({
        "rig": report.rig,
        "meshes": report.meshes,
        "bent_by_degrees": degrees,
        "bones_worst_first": bones,
        "bones_moving_nothing": idle,
        "unweighted_vertices": report.unweighted,
        "unweighted_sample": report.unweighted_sample,
    }))
}

#[cfg(test)]
mod listing_tests {
    use super::*;

    /// Showing one object alone keeps what it hangs from: an empty hidden
    /// takes its children with it.
    #[test]
    fn showing_an_object_alone_keeps_its_ancestors() {
        use kreate_scene::document::{Object, ObjectData};
        let mut doc = Document::new();
        let root = doc.add_object(Object::new("Root", ObjectData::Empty));
        let hip = doc.add_object(Object::new("Hip", ObjectData::Empty));
        let leg = doc.add_mesh_object("Leg", kreate_mesh::primitives::cube(1.0));
        let other = doc.add_mesh_object("Other", kreate_mesh::primitives::cube(1.0));
        doc.set_parent(hip, Some(root)).unwrap();
        doc.set_parent(leg, Some(hip)).unwrap();
        let hidden = hidden_for_only(&doc, &[leg]);
        assert_eq!(hidden, vec![other]);
    }
}
