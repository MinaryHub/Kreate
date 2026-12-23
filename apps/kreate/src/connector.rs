//! What `kreate-mcp` asks of the open document, answered on the main
//! thread: the bridge's requests, served by method — the scene and a mesh
//! as the connector sees them, scripts, captures, the clock, assets, the
//! checks — and the JSON each comes back as. See `kreate::bridge` for the
//! wire, and `kreate-mcp` for the tools these methods stand behind.

use super::*;
use kreate_math::DAffine3;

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
            self.leave_ai_preview();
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
            let since = self.user_changes_since_mark();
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
                    Ok((source, kind, id, resolution, location, height, waiting)) => {
                        let folders = self.ui.asset_folders.clone();
                        let tx = self.resolved_assets.0.clone();
                        let wake = self.import_wake.clone();
                        self.ai_mark = Some((self.history.cursor(), self.scene_snapshot()));
                        std::thread::spawn(move || {
                            let entry = kreate::assets::find_now(source, kind, &folders, &id);
                            let _ = tx.send(ResolvedAsset {
                                request,
                                since,
                                resolution,
                                location,
                                height,
                                waiting,
                                entry,
                            });
                            if let Some(wake) = wake {
                                wake();
                            }
                        });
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
            // An asset asked for with `wait` is answered when it has landed.
            let waiting = request.method == "add_asset"
                && request.params.get("wait").and_then(|v| v.as_bool()) == Some(true);
            match (&result, waiting) {
                (Ok(value), true) => {
                    let id = value["id"].as_str().unwrap_or_default().to_string();
                    match self.asset_wishes.get_mut(&id) {
                        Some(wish) => wish.reply = Some(request),
                        None => finish_bridge_request(request, since, result),
                    }
                }
                _ => finish_bridge_request(request, since, result),
            }
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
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
            let entry = match item.entry {
                Ok(entry) => entry,
                Err(why) => {
                    finish_bridge_request(item.request, item.since, Err(why));
                    continue;
                }
            };
            let Some(library) = self.assets.as_ref() else {
                finish_bridge_request(
                    item.request,
                    item.since,
                    Err("the asset library is not running".into()),
                );
                continue;
            };
            if item.waiting {
                self.asset_wishes.insert(
                    entry.id.clone(),
                    ImportWish {
                        location: item.location,
                        height: item.height,
                        reply: Some(item.request),
                    },
                );
            } else {
                self.asset_wishes.insert(
                    entry.id.clone(),
                    ImportWish {
                        location: item.location,
                        height: item.height,
                        reply: None,
                    },
                );
                let out = serde_json::json!({
                    "id": entry.id,
                    "message": format!("fetching {}; it is added when it arrives", entry.name),
                });
                finish_bridge_request(item.request, item.since, Ok(out));
            }
            if self.ui.asset_fetching.insert(entry.id.clone()) {
                library.fetch(entry, item.resolution);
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
        self.leave_ai_preview();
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
                if let (Some(object), Some(strip)) =
                    (text("object"), params.get("strip").and_then(|v| v.as_u64()))
                {
                    let mute = params
                        .get("mute")
                        .and_then(|v| v.as_bool())
                        .ok_or("`mute` says whether the strip is switched off")?;
                    let id = self
                        .doc
                        .objects()
                        .find(|(_, o)| o.name == object)
                        .map(|(id, _)| id)
                        .ok_or_else(|| format!("no object called `{object}`"))?;
                    let current = self
                        .doc
                        .object(id)
                        .and_then(|o| o.nla.get(strip as usize))
                        .map(|s| kreate_ops::ops::anim::nla_strip_params(strip as usize, s))
                        .ok_or_else(|| format!("`{object}` has no strip {strip}"))?;
                    let mut changed = current;
                    changed.mute = mute;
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
            "operators" => match text("search").filter(|w| !w.trim().is_empty()) {
                Some(words) => Ok(self.operators_search(&words)),
                None => Ok(self.operators_json(text("filter").as_deref().unwrap_or(""))),
            },
            "sketch" => self.sketch_json(text("object").as_deref()),
            "drawing" => self.drawing_json(text("object").as_deref()),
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
            "run" => {
                let script = text("script").ok_or("`script` is required")?;
                let flag = |name: &str| params.get(name).and_then(|v| v.as_bool()) == Some(true);
                let (atomic, dry_run) = (flag("atomic"), flag("dry_run"));
                // The person asked to approve the assistant's changes: tried,
                // shown in the chat with Apply and Discard, and made only
                // when applied (which runs them again with `approved`).
                if self.ui.chat_approve && !dry_run && !flag("approved") {
                    self.ai_preview_docs = None;
                    let mut tried = params.clone();
                    tried["dry_run"] = json!(true);
                    let mut out = self.bridge_call("run", &tried)?;
                    if let Some(o) = out.as_object_mut() {
                        o.remove("rolled_back");
                    }
                    let summary = self.change_summary(&out["changes"]);
                    if let Some(after_doc) = self.ai_trial_after.take() {
                        self.ai_preview_docs = Some((self.doc.clone(), after_doc, false));
                    }
                    self.ui.ai_pending = Some(kreate::shell::AiPending {
                        script: script.clone(),
                        atomic,
                        summary,
                        previewing: false,
                    });
                    out["pending_approval"] = json!(
                        "the person asked to approve each change: these lines were tried and undone, and are shown to them with Apply and Discard. Nothing is made until they apply it. Say briefly what you proposed and wait for them."
                    );
                    return Ok(out);
                }
                // Where the history and the mode stand, to come back to; and
                // what the scene is, to say afterwards what the lines changed.
                let start = self.history.cursor();
                let saved_redo = self.history.take_redo_tail();
                let mode_before = self.op_ctx.mode;
                let before = self.scene_snapshot();
                // Said, so a person reading the console knows whose lines
                // these are.
                self.ui.console_log.push(kreate_ui::console::ConsoleLine {
                    text: self.ui.catalog.get("console-from-assistant"),
                    kind: kreate_ui::console::LineKind::Note,
                });
                let lines: Vec<_> = self
                    .run_script_reporting(&script)
                    .into_iter()
                    .map(|line| {
                        let mut v = match line.result {
                            // A line that changed nothing is not an error —
                            // the lines after it still run — but it is said,
                            // with why when the operator said why.
                            Ok(r) if r.starts_with("Cancelled") => {
                                let why = r
                                    .strip_prefix("Cancelled")
                                    .and_then(|s| s.strip_prefix(": "))
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| {
                                        "the operator had nothing to do or declined its input: \
                                         check the active object, the selection and the values"
                                            .to_string()
                                    });
                                json!({ "line": line.text, "ok": true, "result": "cancelled", "warning": format!("nothing changed: {why}") })
                            }
                            Ok(r) => json!({ "line": line.text, "ok": true, "result": r }),
                            Err(e) => json!({ "line": line.text, "ok": false, "error": e }),
                        };
                        let listed = |made: &[(String, u64)]| -> serde_json::Value {
                            made.iter()
                                .map(|(name, uid)| json!({ "name": name, "uid": uid }))
                                .collect()
                        };
                        if !line.created.is_empty() {
                            v["created"] = listed(&line.created);
                        }
                        if !line.materials.is_empty() {
                            v["materials_created"] = listed(&line.materials);
                        }
                        if !line.images.is_empty() {
                            v["images_created"] = listed(&line.images);
                        }
                        v
                    })
                    .collect();
                let active = self
                    .doc
                    .selection
                    .active
                    .and_then(|id| self.doc.object(id))
                    .map(|o| o.name.clone());
                // What the picture now shows that the lines did not say: a
                // boolean modifier that gave up leaves its object uncut, and
                // only the status bar knew.
                self.evaluate_scene();
                let warnings: Vec<String> = self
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
                let changes = scene_changes(&before, &self.scene_snapshot());
                let failed = lines.iter().any(|l| l["ok"] == false);
                if dry_run {
                    self.ai_trial_after = Some(self.doc.clone());
                }
                // A trial, or an all-or-nothing batch that failed: every step
                // these lines took is undone, and the mode and redo tail put back.
                let rolled_back = dry_run || (atomic && failed);
                if rolled_back {
                    self.forget_sketch_picks();
                    while self.history.cursor() > start && self.history.undo(&mut self.doc) {}
                    self.history.restore_redo_tail(start, saved_redo);
                    self.collab_after_undo();
                    if self.op_ctx.mode != mode_before {
                        self.set_mode(mode_before);
                    }
                    self.redraw.set(RedrawReason::SCENE_CHANGED);
                }
                let mut out = json!({
                    "lines": lines,
                    "mode": self.op_ctx.mode.tag(),
                    "active": active,
                    "changes": changes,
                });
                if rolled_back {
                    out["rolled_back"] = json!(if dry_run {
                        "dry run: the changes above were made and then undone; nothing stays"
                    } else {
                        "a line failed, so every line of this call was undone"
                    });
                }
                if !warnings.is_empty() {
                    out["warnings"] = json!(warnings);
                }
                Ok(out)
            }
            // An application action by its keymap id — `render.image`,
            // `render.animation`, `view.frame_all` — as if its key were pressed.
            // For what has no operator: a render runs frame by frame, so this
            // starts it and `render_status` follows it.
            "action" => {
                let id = text("id").ok_or("`id` is required")?;
                self.dispatch(&Action {
                    op_id: id,
                    params: PropertyMap::new(),
                });
                Ok(json!({ "message": self.ui.status.clone().unwrap_or_default() }))
            }
            "render_status" => Ok(match &self.render_job {
                Some(job) => json!({
                    "rendering": true,
                    "frame": job.frames.map(|(f, _)| f),
                    "last_frame": job.frames.map(|(_, e)| e),
                    "samples": self.gfx.as_ref().map(|g| g.viewport.path_trace_samples()).unwrap_or(0),
                    "of": job.settings.samples,
                    "written": job.written.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                }),
                None => json!({
                    "rendering": false,
                    "last": self.last_render.as_ref().map(|(_, _, _, m)| m.clone()),
                }),
            }),
            "undo" | "redo" => {
                let steps = params
                    .get("steps")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1)
                    .clamp(1, 1000);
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
            // From several sides at once, or of some objects alone: what an
            // assistant needs to judge a shape it cannot turn round itself.
            "capture" if params.get("views").is_some() || params.get("only").is_some() => {
                self.capture_views(params)
            }
            "context" => Ok(self.context_json()),
            // The studio the views and renders are lit and backed by.
            "environment" => {
                use kreate_render::studio::Preset;
                if let Some(name) = text("name") {
                    let room = Preset::from_name(&name).ok_or_else(|| {
                        format!(
                            "no environment {name:?}; one of {}",
                            Preset::ALL.map(|p| p.name()).join(", ")
                        )
                    })?;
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
                let request = match (text("prompt"), text("image")) {
                    (Some(words), _) if !words.trim().is_empty() => {
                        kreate::generate::Request::Text(words)
                    }
                    (_, Some(path)) => {
                        let path = std::path::PathBuf::from(path);
                        if !path.is_file() {
                            return Err(format!("no picture at {}", path.display()));
                        }
                        kreate::generate::Request::Image(path)
                    }
                    _ => return Err("give `prompt` (words) or `image` (a picture's path)".into()),
                };
                if self.ui.asset_generating {
                    return Err("a model is being made already; one at a time".into());
                }
                let library = self
                    .assets
                    .as_ref()
                    .ok_or("the asset library is not running")?;
                library.generate(request);
                self.ui.asset_generating = true;
                Ok(json!({
                    "message": "making it on Hugging Face: a minute or two; it is added to the scene when it arrives — check with get_scene"
                }))
            }
            "capture" => {
                let camera = match params.get("camera") {
                    Some(serde_json::Value::String(name)) if !name.is_empty() => {
                        Some(Some(name.clone()))
                    }
                    Some(serde_json::Value::Bool(true)) => Some(None),
                    _ => None,
                };
                let (w, h, png) = match camera {
                    None => self.capture_png()?,
                    Some(name) => {
                        let object = self.scene_camera(name.as_deref()).ok_or(match &name {
                            Some(n) => format!("no camera called {n:?}"),
                            None => "the scene has no camera".to_string(),
                        })?;
                        // Through the camera for this one picture, then back
                        // to where the user was looking — and with the
                        // camera's lens, as its own view would be.
                        let saved = (
                            self.camera,
                            self.motion,
                            self.camera_view,
                            self.camera_view_object,
                        );
                        self.motion.interrupt(&self.camera);
                        self.camera = self.view_through(object);
                        self.motion.target = self.camera;
                        self.camera_view = Some(saved.0);
                        self.camera_view_object = Some(object);
                        let shot = self.capture_png();
                        (
                            self.camera,
                            self.motion,
                            self.camera_view,
                            self.camera_view_object,
                        ) = saved;
                        self.redraw.set(RedrawReason::CAMERA_MOVED);
                        shot?
                    }
                };
                let mut shot =
                    json!({ "width": w, "height": h, "png_base64": kreate::bridge::base64(&png) });
                if let Some(path) = text("path") {
                    std::fs::write(&path, &png).map_err(|e| format!("cannot write {path}: {e}"))?;
                    shot["path"] = json!(path);
                }
                Ok(shot)
            }
            "open" => {
                let path = text("path").ok_or("`path` is required")?;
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
                use kreate::assets::{Kind, Source};
                let kind = text("kind")
                    .and_then(|k| Kind::from_tag(&k))
                    .ok_or("`kind` is model, material or hdri")?;
                let source = Source::from_tag(&text("source").unwrap_or("polyhaven".into()))
                    .ok_or(
                    "`source` is polyhaven, ambientcg, objaverse, sketchfab, polypizza or local",
                )?;
                let id = text("id").ok_or("`id` is required")?;
                let resolution = match text("resolution").as_deref() {
                    Some("2k") => "2k",
                    Some("4k") => "4k",
                    _ => "1k",
                };
                let entry = kreate::assets::find_now(source, kind, &self.ui.asset_folders, &id)?;
                let library = self
                    .assets
                    .as_ref()
                    .ok_or("the asset library is not running")?;
                let point = |key: &str| -> Option<DVec3> {
                    let a = params.get(key)?.as_array()?;
                    Some(DVec3::new(
                        a.first()?.as_f64()?,
                        a.get(1)?.as_f64()?,
                        a.get(2)?.as_f64()?,
                    ))
                };
                self.asset_wishes.insert(
                    entry.id.clone(),
                    ImportWish {
                        location: point("location"),
                        height: params
                            .get("height")
                            .and_then(|v| v.as_f64())
                            .filter(|h| *h > 0.0),
                        reply: None,
                    },
                );
                if self.ui.asset_fetching.insert(entry.id.clone()) {
                    library.fetch(entry.clone(), resolution);
                }
                Ok(json!({
                    "id": entry.id,
                    "message": format!("fetching {}; it is added when it arrives", entry.name),
                }))
            }
            "import" => {
                let path = text("path").ok_or("`path` is required")?;
                // Here and now, not on a thread: the connector is told what
                // happened when it returns.
                let mut params = PropertyMap::new();
                params.set("path", PropertyValue::Text(path.clone()));
                self.run_op("object.import", params);
                if self
                    .history
                    .last()
                    .is_some_and(|e| e.op_id == "object.import")
                {
                    self.status(&format!("added {path}"));
                } else {
                    self.status(&format!("cannot import {path}"));
                }
                let said = self.ui.status.clone().unwrap_or_default();
                if said.starts_with("cannot") {
                    Err(said)
                } else {
                    Ok(json!({ "message": said }))
                }
            }
            "save" => {
                let path = match text("path") {
                    Some(p) => std::path::PathBuf::from(p),
                    None => self
                        .file
                        .path()
                        .map(|p| p.to_path_buf())
                        .ok_or("the document has never been saved; give a path")?,
                };
                self.save_to(path).map(|m| json!({ "message": m }))
            }
            "export" => {
                let path = text("path").ok_or("`path` is required")?;
                self.export_to(std::path::Path::new(&path))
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
                "busy": self.render_job.is_some() || self.ui.chat_busy,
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
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let format = params
            .get("format")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                out_path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_else(|| "step".to_string())
            });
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
                        let parts = [(object_name.clone(), &*mesh, world)];
                        let step_text = kreate_io::step::write_step(
                            &stem,
                            &parts,
                            self.doc.design.length_unit.metres(),
                        );
                        std::fs::write(&out_path, step_text)
                            .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
                    }
                }
                _ => {
                    // Export single object via temporary selection isolation for other formats.
                    let saved_sel = self.doc.selection.clone();
                    self.doc.selection.clear();
                    self.doc.selection.add(id);
                    self.doc.selection.active = Some(id);
                    let res =
                        self.export_to_opts(&out_path, true, self.doc.design.length_unit.metres());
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
            self.export_to(&out_path)?;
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

    /// Pictures from named sides — front, back, left, right, top, bottom,
    /// or the user's own view — framed on the scene or on the objects named
    /// in `only`, which are all that shows. The user's view and what they
    /// had hidden come back afterwards.
    pub(super) fn capture_views(
        &mut self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use kreate_render::ViewAxis;
        use serde_json::json;
        let names: Vec<String> = match params.get("views") {
            Some(serde_json::Value::Array(v)) => v
                .iter()
                .filter_map(|n| n.as_str().map(str::to_lowercase))
                .collect(),
            _ => vec!["user".to_string()],
        };
        if names.is_empty() || names.len() > 6 {
            return Err("`views` names one to six sides".into());
        }
        let axis_of = |name: &str| -> Result<Option<ViewAxis>, String> {
            Ok(match name {
                "front" => Some(ViewAxis::NegY),
                "back" => Some(ViewAxis::PosY),
                "right" => Some(ViewAxis::PosX),
                "left" => Some(ViewAxis::NegX),
                "top" => Some(ViewAxis::PosZ),
                "bottom" => Some(ViewAxis::NegZ),
                "user" => None,
                other => {
                    return Err(format!(
                        "`{other}` is not a side: front, back, left, right, top, bottom or user"
                    ))
                }
            })
        };
        let axes = names
            .iter()
            .map(|n| axis_of(n))
            .collect::<Result<Vec<_>, _>>()?;
        // The others hidden for these pictures only.
        let only: Option<Vec<String>> = params.get("only").and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect()
        });
        if let Some(only) = &only {
            for name in only {
                if !self.doc.objects().any(|(_, o)| &o.name == name) {
                    return Err(format!("no object called `{name}`"));
                }
            }
        }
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
        self.motion.interrupt(&self.camera);
        self.camera_view = None;
        self.camera_view_object = None;
        // Framed on the meshes that show: a lamp or a camera far off is
        // part of the scene, not of the shape being looked at.
        self.evaluate_scene();
        let boxes = self.mesh_boxes();
        let (center, radius) = match boxes
            .iter()
            .copied()
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        {
            Some((lo, hi)) => ((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(1e-3)),
            None => {
                let b = self.doc.world_bounds();
                let c = b.center();
                (
                    DVec3::new(c.x as f64, c.y as f64, c.z as f64),
                    b.bounding_radius().max(1e-3) as f64,
                )
            }
        };
        let aspect = self
            .gfx
            .as_ref()
            .map(|g| g.viewport.aspect())
            .unwrap_or(16.0 / 9.0);
        let mut shots = Vec::new();
        let mut failed = None;
        for (name, axis) in names.iter().zip(&axes) {
            let mut view = match axis {
                Some(axis) => {
                    let mut c = saved.0.looking_along(*axis);
                    c.projection = kreate_render::Projection::Orthographic;
                    c
                }
                None => saved.0,
            };
            // Framed on what shows when a side was asked for or the scene was
            // narrowed; the user's view as it is otherwise.
            if axis.is_some() || only.is_some() {
                view.frame_sphere(center, radius, aspect);
            }
            self.camera = view;
            self.motion.target = view;
            self.redraw.set(RedrawReason::CAMERA_MOVED);
            match self.capture_png() {
                Ok((w, h, png)) => shots.push(json!({
                    "view": name,
                    "width": w,
                    "height": h,
                    "png_base64": kreate::bridge::base64(&png),
                })),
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
        if was_saved && !hidden.is_empty() {
            self.file.still_saved(&self.doc);
        }
        self.redraw.set(RedrawReason::SCENE_CHANGED);
        match failed {
            Some(e) => Err(e),
            None => Ok(json!({ "shots": shots })),
        }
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
            "last_operation": self
                .history
                .last()
                .map(|e| e.to_script_preview(kreate::shell::SCRIPT_PREVIEW)),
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
            "animated": animated,
        })
    }

    /// The document as the connector sees it: what is in it and where.
    /// One mesh's vertices, and its faces if asked: what an edit by position
    /// needs to know where things are. The active object when `name` is empty.
    ///
    /// Indices are the mesh's own, so they are the ones `mesh.select_set`
    /// takes. Capped at `limit` vertices, with the count of what was left out,
    /// so a scanned model does not flood the answer.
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
        let mut vertices = Vec::new();
        let mut matching = 0usize;
        for (i, p) in mesh.positions().iter().enumerate() {
            if !wanted(Domain::Point, i as u32) {
                continue;
            }
            matching += 1;
            if vertices.len() < limit {
                vertices.push(json!({ "index": i, "position": at(*p) }));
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
        if faces {
            let normals = mesh.compute_face_normals();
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
                    let middle = ring
                        .iter()
                        .map(|v| mesh.positions()[*v as usize])
                        .sum::<kreate_math::Vec3>()
                        / ring.len().max(1) as f32;
                    json!({
                        "index": f,
                        "vertices": ring,
                        "normal": n.to_array(),
                        "center": at(middle),
                    })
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

    #[allow(clippy::type_complexity)]
    fn prepare_add_asset(
        &self,
        params: &serde_json::Value,
    ) -> Result<
        (
            kreate::assets::Source,
            kreate::assets::Kind,
            String,
            &'static str,
            Option<DVec3>,
            Option<f64>,
            bool,
        ),
        String,
    > {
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
        let source = Source::from_tag(&text("source").unwrap_or("polyhaven".into()))
            .ok_or("`source` is polyhaven, ambientcg, objaverse, sketchfab, polypizza or local")?;
        let id = text("id").ok_or("`id` is required")?;
        let resolution = match text("resolution").as_deref() {
            Some("2k") => "2k",
            Some("4k") => "4k",
            _ => "1k",
        };
        let point = |key: &str| -> Option<DVec3> {
            let a = params.get(key)?.as_array()?;
            Some(DVec3::new(
                a.first()?.as_f64()?,
                a.get(1)?.as_f64()?,
                a.get(2)?.as_f64()?,
            ))
        };
        let height = params
            .get("height")
            .and_then(|v| v.as_f64())
            .filter(|h| *h > 0.0);
        let waiting = params.get("wait").and_then(|v| v.as_bool()) == Some(true);
        if self.assets.is_none() {
            return Err("the asset library is not running".into());
        }
        Ok((
            source,
            kind,
            id,
            resolution,
            point("location"),
            height,
            waiting,
        ))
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
        let mesh = kreate_scene::modifier::shown_base(&self.doc, id)
            .ok_or_else(|| format!("`{}` is not a mesh", object.name))?;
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
        let seeds = kreate_scene::feature::profile_seeds(doc, id);
        let regions: Vec<_> = drawing
            .regions(1e-7)
            .iter()
            .map(|r| {
                let seed = seeds
                    .iter()
                    .find(|s| r.contains(kreate_math::DVec2::new(s[0], s[1])));
                json!({ "area": r.area, "holes": r.holes.len(), "seed": seed })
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
                let own = given.unwrap_or_else(|| doc.density_of(*id));
                v["volume_m3"] = json!(m.volume.abs());
                v["density_kg_m3"] = json!(own);
                v["mass_kg"] = json!(m.volume.abs() * own);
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
            .map(|(i, e)| json!({ "step": first + i + 1, "label": e.label, "line": e.to_script_preview(HISTORY_LINE) }))
            .collect();
        let undone: Vec<_> = entries[cursor..]
            .iter()
            .map(|e| json!({ "label": e.label, "line": e.to_script_preview(HISTORY_LINE) }))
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

    /// The document, the objects as `filter` picks them: all of it when
    /// nothing is asked, and a short line each past `COMPACT_FROM` objects
    /// — a big assembly listed in full was more than the caller could read,
    /// and it read the saved file's tail instead.
    pub(super) fn scene_json_with(&self, filter: &SceneFilter) -> serde_json::Value {
        use kreate_scene::document::ObjectData;
        use serde_json::json;
        let doc = &self.doc;
        let total = doc.objects().count();
        let picked: Vec<_> = doc
            .objects()
            .filter(|(id, o)| {
                (filter.names.is_empty() || filter.names.contains(&o.name))
                    && filter
                        .prefix
                        .as_ref()
                        .is_none_or(|p| o.name.starts_with(p.as_str()))
                    && (!filter.selected || doc.selection.contains(*id))
            })
            .collect();
        let matched = picked.len();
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
        let objects: Vec<_> = picked
            .into_iter()
            .take(listed)
            .map(|(id, o)| {
                let t = &o.transform;
                let r = kreate_scene::animation::to_euler(t.rotation);
                let kind = match o.data {
                    ObjectData::Empty => "empty",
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
                        "selected": doc.selection.contains(id),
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
                    let shown = self.evaluated_mesh_for(id);
                    if let Some(m) = shown.as_deref() {
                        let local = m.bounds();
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
                    "selected": doc.selection.contains(id),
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
                        let evaluated = self.evaluated_mesh_for(id);
                        if let Some(m) = evaluated.as_deref().or_else(|| doc.mesh(mesh)) {
                            v["vertices"] = json!(m.num_verts());
                            v["faces"] = json!(m.num_faces());
                            // Blender's Dimensions: the mesh's own extent times
                            // the scale. And where it is in the world, which is
                            // what placing one thing on another needs.
                            let local = m.bounds();
                            if local.min.x <= local.max.x {
                                let size = (local.max - local.min).as_dvec3() * t.scale;
                                v["dimensions"] = json!(size.abs().to_array());
                                let world = doc.world_transform(id);
                                let mut lo = glam::DVec3::splat(f64::INFINITY);
                                let mut hi = glam::DVec3::splat(f64::NEG_INFINITY);
                                for &x in &[local.min.x, local.max.x] {
                                    for &y in &[local.min.y, local.max.y] {
                                        for &z in &[local.min.z, local.max.z] {
                                            let p = world.transform_point3(glam::DVec3::new(
                                                x as f64, y as f64, z as f64,
                                            ));
                                            lo = lo.min(p);
                                            hi = hi.max(p);
                                        }
                                    }
                                }
                                v["bounds"] = json!({ "min": lo.to_array(), "max": hi.to_array() });
                            }
                        }
                        let slots: Vec<_> = (0..32)
                            .map_while(|slot| doc.material_id_at(id, slot))
                            .filter_map(|m| doc.material(m).map(|mat| json!({ "name": mat.name, "uid": doc.material_uid(m).map(|u| u.raw()) })))
                            .collect();
                        v["materials"] = json!(slots);
                        if self.modifiers.boolean_failed(id) {
                            v["boolean_failed"] = json!(true);
                            v["warning"] = json!(
                                "a boolean modifier gave up (too many faces): the object shows its mesh uncut"
                            );
                        }
                    }
                    ObjectData::Light(light) => {
                        if let Some(l) = doc.light(light) {
                            v["light"] = json!({
                                "kind": format!("{:?}", l.kind),
                                "color": rgb(l.color),
                                "intensity": l.intensity,
                            });
                        }
                    }
                    ObjectData::Camera(camera) => {
                        if let Some(c) = doc.camera(camera) {
                            v["camera"] = json!({
                                "focal_length_mm": c.focal_length_mm,
                                "auto_exposure": c.auto_exposure,
                                "f_stop": c.f_stop,
                                "iso": c.iso,
                                "exposure_compensation": c.exposure_compensation,
                            });
                        }
                    }
                    _ => {}
                }
                // A body's design history, a sketch's state and a part's
                // mate: what an assistant changes a design through, rather
                // than making its shape again.
                if !o.features.is_empty() {
                    v["features"] = features_json(doc, id, &o.name);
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
        let materials: Vec<_> = doc
            .materials()
            .map(|(mid, m)| {
                let users = doc
                    .objects()
                    .filter(|(oid, _)| {
                        (0..32)
                            .map_while(|slot| doc.material_id_at(*oid, slot))
                            .any(|x| x == mid)
                    })
                    .count();
                json!({
                    "name": m.name,
                    "uid": doc.material_uid(mid).map(|u| u.raw()),
                    "users": users,
                    "base_color": rgb(m.base_color),
                    "metallic": m.metallic,
                    "roughness": m.roughness,
                    "alpha": m.alpha,
                    "emission": rgb(m.emission),
                    "emission_strength_nits": m.emission_strength,
                    "transmission": m.transmission,
                    "ior": m.ior,
                    "uses_nodes": m.graph.is_some(),
                })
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
            "rollback": doc.design.rollback,
            "images": doc
                .images()
                .map(|(iid, i)| json!({ "name": i.name, "uid": doc.image_uid(iid).map(|u| u.raw()), "width": i.width(), "height": i.height() }))
                .collect::<Vec<_>>(),
            // The exposure the picture is being made at, and whether the meter
            // chose it or the scene camera's dials did.
            "view": {
                "shading": format!("{:?}", self.ui.view_status.shading),
                "environment": self.ui.studio_preset.name(),
                "exposure_ev": self.ui.view_status.exposure,
                "metered": self.ui.view_status.metered,
                "through_camera": self.camera_view_object.and_then(|id| doc.object(id)).map(|o| o.name.clone()),
            },
            "last_operation": self
                .history
                .last()
                .map(|e| e.to_script_preview(kreate::shell::SCRIPT_PREVIEW)),
        })
    }

    /// The operators a script can call, with their parameters: the grammar
    /// `run` speaks.
    /// The operators that answer to `words` — in their ids, their names
    /// and descriptions in English and in Korean, and their parameters'
    /// names — best first, each with a line to run it by: "구멍", "round
    /// the edges", "fillet" all find their way.
    pub(super) fn operators_search(&self, words: &str) -> serde_json::Value {
        use serde_json::json;
        const MOST: usize = 12;
        // Every operator's names and descriptions in both languages, read
        // once: a search may come every few seconds, and the catalogues
        // take most of a second to load.
        static INDEX: std::sync::OnceLock<OperatorTexts> = std::sync::OnceLock::new();
        let index = INDEX.get_or_init(|| {
            let catalogs = [
                kreate::shell::load_catalog("en-US"),
                kreate::shell::load_catalog("ko-KR"),
            ];
            let text_of = |key: &str| -> Vec<String> {
                catalogs
                    .iter()
                    .filter(|c| c.has(key))
                    .map(|c| c.get(key))
                    .collect()
            };
            self.registry
                .iter()
                .map(|info| {
                    (
                        info.id.to_string(),
                        (
                            text_of(&kreate_ui::command_info::name_key(info.id)),
                            text_of(&kreate_ui::command_info::description_key(info.id)),
                        ),
                    )
                })
                .collect()
        });
        let words: Vec<String> = words
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
        let none = (Vec::new(), Vec::new());
        let mut found: Vec<(u32, &kreate_ops::operator::OperatorInfo)> = self
            .registry
            .iter()
            .filter_map(|info| {
                let id = info.id.to_lowercase();
                let (names, descs) = index.get(info.id).unwrap_or(&none);
                let names: Vec<String> = names
                    .iter()
                    .map(|n| n.to_lowercase())
                    .chain([info.label.to_lowercase()])
                    .collect();
                let descs: Vec<String> = descs.iter().map(|d| d.to_lowercase()).collect();
                let params: Vec<&str> = info
                    .schema
                    .iter()
                    .filter(|d| !d.hidden)
                    .map(|d| d.name)
                    .collect();
                let mut score = 0;
                for w in &words {
                    let mut s = 0;
                    if id.contains(w.as_str()) {
                        s = s.max(4);
                    }
                    if names.iter().any(|n| n.contains(w.as_str())) {
                        s = s.max(4);
                    }
                    if descs.iter().any(|d| d.contains(w.as_str())) {
                        s = s.max(2);
                    }
                    if params.iter().any(|p| p.contains(w.as_str())) {
                        s = s.max(1);
                    }
                    score += s;
                }
                (score > 0).then_some((score, info))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(b.1.id)));
        let total = found.len();
        let ops: Vec<_> = found
            .into_iter()
            .take(MOST)
            .map(|(score, info)| {
                let mut v = self.operators_json(info.id)["operators"]
                    .as_array()
                    .and_then(|a| a.iter().find(|o| o["id"] == info.id).cloned())
                    .unwrap_or_else(|| json!({ "id": info.id }));
                v["score"] = json!(score);
                if let Some(desc) = index.get(info.id).and_then(|(_, d)| d.first()) {
                    v["description"] = json!(desc);
                }
                v["example"] = json!(info.defaults().to_script_call(info.id));
                v
            })
            .collect();
        json!({
            "operators": ops,
            "matched": total,
            "note": if total > MOST {
                Some(format!("the {MOST} best of {total}; more words narrow it"))
            } else {
                None
            },
        })
    }

    pub(super) fn operators_json(&self, filter: &str) -> serde_json::Value {
        use kreate_reflect::PropertyKind;
        use serde_json::json;
        let ops: Vec<_> = self
            .registry
            .iter()
            .filter(|info| info.id.starts_with(filter) || info.id.contains(filter))
            .map(|info| {
                let params: Vec<_> = info
                    .schema
                    .iter()
                    .filter(|d| !d.hidden)
                    .map(|d| {
                        let (kind, variants): (&str, &[&str]) = match d.kind {
                            PropertyKind::Bool => ("bool", &[]),
                            PropertyKind::Int => ("int", &[]),
                            PropertyKind::Float => ("float", &[]),
                            PropertyKind::Vec3 => ("vec3", &[]),
                            PropertyKind::Color => ("color", &[]),
                            PropertyKind::Text => ("text", &[]),
                            PropertyKind::Enum { variants } => ("enum", variants),
                            PropertyKind::Ints => ("ints", &[]),
                            PropertyKind::Floats => ("floats", &[]),
                        };
                        let mut p = json!({ "name": d.name, "kind": kind });
                        if !variants.is_empty() {
                            p["variants"] = json!(variants);
                        }
                        if let Some(min) = d.min {
                            p["min"] = json!(min);
                        }
                        if let Some(max) = d.max {
                            p["max"] = json!(max);
                        }
                        if !d.doc.is_empty() {
                            p["doc"] = json!(d.doc);
                        }
                        p
                    })
                    .collect();
                json!({
                    "id": info.id,
                    "label": info.label,
                    "available_now": info.poll(&self.op_ctx, &self.doc),
                    "params": params,
                })
            })
            .collect::<Vec<_>>();
        // The lines the application answers itself, listed with the operators
        // because a script writes them the same way.
        let mut ops = ops;
        for (id, doc, params) in kreate::appcall::LISTING {
            if id.starts_with(filter) || id.contains(filter) {
                ops.push(json!({
                    "id": id,
                    "label": doc,
                    "available_now": true,
                    "params": params.iter().map(|(name, doc)| json!({ "name": name, "doc": doc })).collect::<Vec<_>>(),
                }));
            }
        }
        if ops.len() <= FULL_LISTING {
            return json!({ "operators": ops });
        }
        // Many: one line each, names and kinds without the descriptions — a
        // whole family in full ran past what a reply holds, and was set aside
        // in a file a session with no file tools cannot read.
        let lines: Vec<String> = ops.iter().map(compact_operator).collect();
        json!({
            "operators": lines,
            "note": "Short form: a filter matching a few operators (an exact id) lists limits and descriptions. * marks one that cannot run right now.",
        })
    }
}

/// How many operators a listing gives in full before it gives one line each.
const FULL_LISTING: usize = 12;

/// One operator as a line: `id(name: kind, choice: a|b|c, ...)`.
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

impl App {
    /// Cached evaluated mesh for `id` (unwrapping section cuts), falling back to
    /// base/feature evaluation only when `id` is hidden or not yet evaluated.
    pub(super) fn evaluated_mesh_for(&self, id: ObjectId) -> Option<Arc<MeshData>> {
        if let Some((_, mesh)) = self.evaluated.iter().find(|(eid, _)| *eid == id) {
            let whole = self
                .sectioned
                .iter()
                .find(|(_, _, out)| Arc::ptr_eq(out, mesh))
                .map(|(input, _, _)| input.clone())
                .unwrap_or_else(|| mesh.clone());
            return Some(whole);
        }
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
        doc.objects()
            .filter_map(|(id, o)| {
                let uid = doc.object_uid(id)?.raw();
                let t = o.transform;
                let r = kreate_scene::animation::to_euler(t.rotation);
                let shown = self.evaluated_mesh_for(id);
                let (dimensions, vertices, faces) = match shown.as_deref() {
                    Some(m) => {
                        let b = m.bounds();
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
    /// `changes` as the person reads it, in their language: what is added,
    /// removed and changed, by name.
    pub(super) fn change_summary(&self, changes: &serde_json::Value) -> String {
        let names = |key: &str| -> Vec<String> {
            changes[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().or_else(|| v["name"].as_str()))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut parts = Vec::new();
        for (key, label) in [
            ("added", "chat-change-added"),
            ("removed", "chat-change-removed"),
            ("changed", "chat-change-changed"),
        ] {
            let list = names(key);
            if !list.is_empty() {
                parts.push(self.ui.catalog.format(
                    label,
                    kreate_i18n::TextKind::Ui,
                    &[("names", &list.join(", "))],
                ));
            }
        }
        if parts.is_empty() {
            self.ui.catalog.get("chat-change-none")
        } else {
            parts.join(" · ")
        }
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
                .map(|e| e.to_script_preview(HISTORY_LINE))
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

    /// Whether the viewport shows a proposal rather than the document.
    pub(super) fn ai_preview_shown(&self) -> bool {
        self.ai_preview_docs.as_ref().is_some_and(|d| d.2)
    }

    /// Puts the document back if a proposal is being shown in its place.
    ///
    /// Called before anything that edits, saves or answers for the document:
    /// an edit made to the picture went into the history as a step of a
    /// document that never was, and was lost when the preview ended.
    pub(super) fn leave_ai_preview(&mut self) {
        let Some((before, _, shown)) = &mut self.ai_preview_docs else {
            return;
        };
        if !std::mem::take(shown) {
            return;
        }
        // Adopted, not assigned: a version that goes back leaves the caches
        // showing the proposal.
        self.doc.adopt(before.clone());
        *before = self.doc.clone();
        self.edit.clear();
        if let Some(pending) = &mut self.ui.ai_pending {
            pending.previewing = false;
        }
        self.redraw.set(RedrawReason::SCENE_CHANGED);
    }

    /// Shows the proposal in the viewport, tried again first if the document
    /// has changed since it was made.
    fn show_ai_preview(&mut self) {
        let Some((before, _, _)) = &self.ai_preview_docs else {
            return;
        };
        if before.version() != self.doc.version() {
            let Some(pending) = &self.ui.ai_pending else {
                return;
            };
            let again = serde_json::json!({
                "script": pending.script,
                "atomic": pending.atomic,
                "dry_run": true,
            });
            let tried = self.bridge_call("run", &again);
            let after = self.ai_trial_after.take();
            let (Ok(_), Some(after)) = (tried, after) else {
                if let Some(pending) = &mut self.ui.ai_pending {
                    pending.previewing = false;
                }
                return;
            };
            self.ai_preview_docs = Some((self.doc.clone(), after, false));
        }
        if let Some((_, after, shown)) = &mut self.ai_preview_docs {
            *shown = true;
            self.doc.adopt(after.clone());
            self.edit.clear();
            self.redraw.set(RedrawReason::SCENE_CHANGED);
        }
    }

    /// The assistant's change waiting in the chat: syncs live 3D Before/After
    /// viewport preview, and applies or discards the proposal when decided.
    pub(super) fn settle_ai_pending(&mut self) {
        use kreate_ui::chat::{ChatMessage, ChatRole};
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
        let text = if apply {
            let done = self.bridge_call(
                "run",
                &serde_json::json!({
                    "script": pending.script,
                    "atomic": pending.atomic,
                    "approved": true,
                }),
            );
            // The scene may have moved on since it was tried: what failed is
            // said, not covered with "applied".
            let failed = match done {
                Err(why) => Some(why),
                Ok(out) => out["lines"].as_array().and_then(|lines| {
                    let line = lines.iter().find(|l| l["ok"] == false)?;
                    Some(line["error"].as_str().unwrap_or_default().to_string())
                }),
            };
            failed.unwrap_or_else(|| self.ui.catalog.get("chat-applied"))
        } else {
            self.ui.catalog.get("chat-discarded")
        };
        self.ui.chat_log.push(ChatMessage {
            role: ChatRole::Note,
            text,
        });
        self.redraw.set(RedrawReason::SCENE_CHANGED);
    }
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

/// A body's features in their order, each with what `feature.set` edits —
/// its `amount` means a different thing for each kind, said in
/// `amount_is` — and a ready line to change it.
fn features_json(doc: &Document, id: kreate_scene::ObjectId, body: &str) -> serde_json::Value {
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
                Shape::Mirror { .. } | Shape::Loft { .. } | Shape::ImportedBrep { .. } => {
                    (None, "nothing: not edited by amount")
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
            match &f.shape {
                Shape::Extrude { symmetric, more, .. } => {
                    v["symmetric"] = json!(symmetric);
                    v["second"] = json!(more.second);
                    v["offset"] = json!(more.offset);
                    v["taper"] = json!(more.taper);
                    v["through"] = json!(more.through);
                }
                Shape::Round { chamfer, edges, distance2, .. } => {
                    v["chamfer"] = json!(chamfer);
                    v["edges"] = json!(edges.len());
                    if *distance2 > 0.0 {
                        v["distance2"] = json!(distance2);
                    }
                }
                Shape::Shell { open, .. } => {
                    v["open_side"] = json!(kreate_scene::feature::SHELL_SIDES.get(*open as usize));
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
                Shape::SheetMetal { thickness, radius, angle, flat, .. } => {
                    v["thickness"] = json!(thickness);
                    v["bend_radius"] = json!(radius);
                    v["bend_angle"] = json!(angle);
                    v["flat"] = json!(flat);
                }
                _ => {}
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
    }
}

/// Each operator's names and its descriptions, in every language read, by
/// its id: what `operators_search` matches words against.
type OperatorTexts = std::collections::HashMap<String, (Vec<String>, Vec<String>)>;

fn compact_operator(op: &serde_json::Value) -> String {
    let params: Vec<String> = op["params"]
        .as_array()
        .map(|ps| {
            ps.iter()
                .map(|p| {
                    let name = p["name"].as_str().unwrap_or("");
                    match p["variants"].as_array() {
                        Some(v) if v.len() <= 12 => {
                            let names: Vec<&str> = v.iter().filter_map(|x| x.as_str()).collect();
                            format!("{name}: {}", names.join("|"))
                        }
                        Some(v) => format!("{name}: enum of {}", v.len()),
                        None => match p["kind"].as_str() {
                            Some(kind) => format!("{name}: {kind}"),
                            None => name.to_string(),
                        },
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let unavailable = if op["available_now"].as_bool() == Some(false) {
        "*"
    } else {
        ""
    };
    format!(
        "{}{unavailable}({})",
        op["id"].as_str().unwrap_or(""),
        params.join(", ")
    )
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
fn hidden_for_only(doc: &Document, only: &[String]) -> Vec<kreate_scene::ObjectId> {
    let mut keep: Vec<kreate_scene::ObjectId> = Vec::new();
    for (id, o) in doc.objects() {
        if !only.contains(&o.name) {
            continue;
        }
        let mut at = Some(id);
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

/// How much of a history step's script line `get_history` gives.
const HISTORY_LINE: usize = 240;

/// Which objects `get_scene` lists, and how much of each.
#[derive(Clone, Debug, Default)]
pub(super) struct SceneFilter {
    /// Only these, by name; empty for all.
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
        let hidden = hidden_for_only(&doc, &["Leg".to_string()]);
        assert_eq!(hidden, vec![other]);
    }

    #[test]
    fn a_long_listing_is_one_line_an_operator() {
        let op = serde_json::json!({
            "id": "object.add_gear",
            "available_now": false,
            "params": [
                { "name": "kind", "kind": "enum", "variants": ["spur", "rack"], "doc": "long words" },
                { "name": "teeth", "kind": "int", "doc": "more words" },
            ],
        });
        assert_eq!(
            compact_operator(&op),
            "object.add_gear*(kind: spur|rack, teeth: int)"
        );
    }
}
