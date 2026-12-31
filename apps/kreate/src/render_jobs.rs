//! Renders the user asks for — F12's still, Ctrl+F12's animation, the
//! turntable — and an assistant's.
//!
//! Each is made from a copy of the document on a thread of its own
//! ([`kreate::renders`]), and the window goes on with its work: it hears how
//! far the render is, shows the picture as it comes, and says at the end where
//! it went. And the view read back, for the connector's captures.

use super::*;
use kreate::evaluate::Evaluator;
use kreate::renders::{self, Ended, News, Orbit, Order, Outcome, Progress, Render, What};
use kreate::shell::RenderProgress;
use kreate::stills::{Look, Picture};
use kreate_scene::render::OutputFormat;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// A render that took this long is told of at the window's button, when it is
/// not the window being worked in.
const WORTH_CALLING: Duration = Duration::from_secs(10);

/// How long a render that is given up has for its last file when Kreate is
/// closed.
const LAST_FILES: Duration = Duration::from_secs(10);

/// A render under way.
pub(super) struct Rendering {
    render: Render,
    /// Where the history stood when it was ordered: elsewhere now, and the
    /// user has gone on working.
    ordered_at: kreate_ops::history::HistoryState,
    /// The assistant's call that it answers, if it was one that asked.
    call: Option<Call>,
    /// How fast its frames play.
    fps: f64,
    /// How far it is.
    progress: Option<Progress>,
    written: Vec<PathBuf>,
    /// The picture as it comes, as the interface knows it, and its size.
    shown: Option<(egui::TextureId, (u32, u32))>,
}

impl Rendering {
    /// Gives it up, for the window is closed: the files it has written are
    /// whole, and a video plays what it has.
    pub(super) fn leave(self) {
        if !self.render.leave(LAST_FILES) {
            tracing::warn!("closed without waiting for the render to end");
        }
    }

    /// The window is being used, and wants the device back soon.
    pub(super) fn touched(&self) {
        self.render.touched();
    }
}

/// An assistant's call that waits for its render.
struct Call {
    request: kreate::bridge::Request,
    since: Option<serde_json::Value>,
    path: PathBuf,
}

impl Call {
    /// Tells it what became of the render.
    fn answer(self, ended: Ended) {
        // Making the picture small takes longer than a frame may.
        std::thread::spawn(move || {
            let result = said_of(&self.path, ended);
            finish_bridge_request(self.request, self.since, result);
        });
    }
}

/// What an assistant hears of a render: where the picture went, and a small one
/// to look at.
fn said_of(path: &Path, ended: Ended) -> Result<serde_json::Value, String> {
    let picture = match (ended.outcome, ended.picture) {
        (Outcome::Failed(why), _) => return Err(why),
        (_, Some(picture)) => picture,
        (_, None) => {
            return Err(
                "the time was up, or the user stopped it, before there was anything to see: \
                 a scene's first render takes some seconds to get ready. Ask again, or give it a \
                 longer time_limit"
                    .into(),
            )
        }
    };
    let whole = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
        .ok_or("the picture has the wrong size")?;
    let small = image::DynamicImage::from(whole).thumbnail(800, 800);
    let mut png = Vec::new();
    small
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("cannot encode the preview: {e}"))?;
    Ok(serde_json::json!({
        "path": path.display().to_string(),
        "width": picture.width,
        "height": picture.height,
        "samples": picture.samples,
        "finished": picture.finished,
        "png_base64": kreate::bridge::base64(&png),
    }))
}

/// The last picture rendered, for View Render.
pub(super) struct LastRender {
    pub(super) picture: Arc<Picture>,
    /// What the render wrote, in order.
    files: Vec<PathBuf>,
    /// What became of it.
    message: String,
    fps: f64,
}

/// A length of time as a clock shows it: 0:07, 12:34, 1:02:03.
fn clock(time: Duration) -> String {
    let s = time.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

/// What a render is doing, in words.
fn in_words(catalog: &kreate_i18n::Catalog, progress: &Progress) -> String {
    let say = |key: &str, a: (&str, String), b: (&str, String)| {
        catalog.get_args(key, &[(a.0, &a.1), (b.0, &b.1)])
    };
    let step = &progress.step;
    let mut said = Vec::new();
    if let Some((number, last)) = progress.number {
        let (number, last) = (number.to_string(), last.to_string());
        said.push(say("render-at-frame", ("frame", number), ("last", last)));
    }
    if step.bands > 1 {
        let (part, parts) = ((step.band + 1).to_string(), step.bands.to_string());
        said.push(say("render-at-part", ("part", part), ("parts", parts)));
    }
    if step.moments > 1 {
        let (at, of) = ((step.moment + 1).to_string(), step.moments.to_string());
        said.push(say("render-at-moment", ("moment", at), ("moments", of)));
    }
    said.push(if step.denoising {
        catalog.get("render-at-denoising")
    } else if step.preparing {
        catalog.get("render-preparing")
    } else {
        let (at, of) = (step.samples.to_string(), step.asked.to_string());
        say("render-at-samples", ("samples", at), ("asked", of))
    });
    let time = clock(progress.elapsed);
    said.push(catalog.get_args("render-at-elapsed", &[("time", &time)]));
    if let Some(left) = progress.left {
        // Not nought while there is something left to do.
        let time = clock(left + Duration::from_millis(999));
        said.push(catalog.get_args("render-time-left", &[("time", &time)]));
    }
    said.join(", ")
}

impl App {
    /// F12 and Ctrl+F12: a render through the scene camera, at the scene's
    /// render settings.
    pub(super) fn start_render(&mut self, animation: bool) {
        self.render_for_user(if animation {
            let (first, last) = (self.doc.playback.start, self.doc.playback.end);
            What::Frames(first, last.max(first))
        } else {
            What::Still(self.doc.render.still_path(&self.render_folder()))
        });
    }

    /// Once round what is selected, or what the view turns about, starting
    /// from the view: the scene stands still meanwhile.
    pub(super) fn start_turntable(&mut self, stops: u32) {
        let center = self.selection_pivot().unwrap_or(self.camera.pivot);
        let orbit = Orbit::past(self.camera.eye(), center, stops);
        self.render_for_user(What::Turntable(orbit));
    }

    fn render_for_user(&mut self, what: What) {
        if self.gfx.is_none() {
            return;
        }
        if self.rendering.is_some() {
            let text = self.ui.catalog.get("render-under-way");
            self.status(&text);
            return;
        }
        if self.scene_camera(None).is_none() && self.align_or_create_camera_to_view().is_none() {
            self.status("there is no camera to render through: add one with Add > Camera");
            return;
        }
        self.ui.render_result = None;
        let text = self.ui.catalog.get("render-started");
        self.status(&text);
        let order = self.order(what);
        self.begin_render(order, None);
    }

    /// A render of the document as it is now and as the view shows it.
    fn order(&mut self, what: What) -> Order {
        self.run_drivers();
        let view = self.gfx.as_ref().map(|g| &g.viewport);
        Order {
            doc: self.doc.clone(),
            what,
            settings: self.doc.render.clone(),
            look: Look {
                view: self.ui.view_transform,
                studio: self.ui.studio(),
                optics: self.ui.optics,
                no_bloom: view.is_some_and(|v| !v.show_bloom),
                no_floor_shadow: view.is_some_and(|v| !v.show_ground_shadow),
            },
            camera: None,
            looking_from: self.camera,
            aside: self
                .local_view
                .as_ref()
                .map(|(aside, _)| aside.clone())
                .unwrap_or_default(),
            folder: self.render_folder(),
            limit: None,
            partial: false,
            passes: true,
            evaluator: Evaluator {
                modifiers: self.modifiers.clone(),
                whole: self.unhidden.clone(),
                cuts: self.sectioned.clone(),
            },
            shapes: self.path_trace_shapes.clone(),
        }
    }

    fn begin_render(&mut self, order: Order, call: Option<Call>) {
        let Some(gpu) = self.gfx.as_ref().map(|g| g.gpu.clone()) else {
            return;
        };
        let wake = self.import_wake.clone().unwrap_or_else(|| Arc::new(|| {}));
        let fps = order.doc.playback.fps;
        match Render::start(gpu, order, wake) {
            Ok(render) => {
                self.ui.render_progress = Some(RenderProgress {
                    text: self.ui.catalog.get("render-preparing"),
                    share: f32::NAN,
                    picture: None,
                });
                self.rendering = Some(Rendering {
                    render,
                    ordered_at: self.history.state(),
                    call,
                    fps,
                    progress: None,
                    written: Vec::new(),
                    shown: None,
                });
                self.redraw.set(RedrawReason::UI);
            }
            Err(why) => match call {
                Some(call) => call.answer(Ended::failed(why)),
                None => {
                    let catalog = &self.ui.catalog;
                    let message = catalog.get_args("render-failed", &[("why", &why)]);
                    self.status(&message);
                    self.render_said = Some(message);
                }
            },
        }
    }

    /// Where renders go when the settings name no place: beside the
    /// document, or in the pictures folder.
    pub(super) fn render_folder(&self) -> PathBuf {
        if let Some(dir) = self.file.path().and_then(|p| p.parent()) {
            return dir.to_path_buf();
        }
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join("Pictures").join("Kreate")
    }

    /// Hears what there is to hear of the render under way.
    pub(super) fn follow_render(&mut self) {
        while let Some(news) = self.rendering.as_ref().and_then(|r| r.render.news()) {
            self.redraw.set(RedrawReason::UI);
            match news {
                News::Going(progress) => {
                    if let Some(rendering) = self.rendering.as_mut() {
                        rendering.progress = Some(progress);
                    }
                    self.show_progress();
                }
                News::Showing(texture) => {
                    self.show_coming(&texture);
                    self.show_progress();
                }
                News::Wrote(path) => {
                    if self.rendering.as_ref().is_some_and(|r| r.call.is_some()) {
                        self.wrote(&path);
                    }
                    if let Some(rendering) = self.rendering.as_mut() {
                        rendering.written.push(path);
                    }
                }
                News::Ended(ended) => self.end_render(ended),
            }
        }
    }

    fn show_progress(&mut self) {
        let Some(rendering) = &self.rendering else {
            return;
        };
        let Some(progress) = &rendering.progress else {
            return;
        };
        self.ui.render_progress = Some(RenderProgress {
            text: in_words(&self.ui.catalog, progress),
            // How long getting ready takes, nobody knows.
            share: match progress.share() {
                share if share > 0.0 => share,
                _ => f32::NAN,
            },
            picture: rendering.shown,
        });
    }

    /// Has the interface show the picture as it comes.
    fn show_coming(&mut self, texture: &wgpu::Texture) {
        let (Some(gfx), Some(rendering)) = (self.gfx.as_mut(), self.rendering.as_mut()) else {
            return;
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(kreate::stills::SHOWN_AS),
            ..Default::default()
        });
        let id = gfx.egui_renderer.register_native_texture(
            &gfx.gpu.device,
            &view,
            wgpu::FilterMode::Linear,
        );
        let size = (texture.width(), texture.height());
        if let Some((before, _)) = rendering.shown.replace((id, size)) {
            gfx.egui_renderer.free_texture(&before);
        }
    }

    /// The render window's Stop, the menu's, and Escape: what there is so far
    /// is the picture.
    pub(super) fn stop_render(&mut self) {
        match &self.rendering {
            Some(rendering) => rendering.render.stop(),
            None => self.status("nothing is rendering"),
        }
    }

    /// Whether Escape is meant for the render under way: there is nothing else
    /// for it to put away, and nothing has been worked on since.
    pub(super) fn escape_stops_render(&self) -> bool {
        !self.ui.takes_escape()
            && self
                .rendering
                .as_ref()
                .is_some_and(|r| r.ordered_at == self.history.state())
    }

    fn end_render(&mut self, ended: Ended) {
        let Some(rendering) = self.rendering.take() else {
            return;
        };
        self.ui.render_progress = None;
        if let (Some((id, _)), Some(gfx)) = (rendering.shown, self.gfx.as_mut()) {
            gfx.egui_renderer.free_texture(&id);
        }
        // The views go on refining where they left off for it.
        self.redraw.set(RedrawReason::ACCUMULATE);
        if let Some(call) = rendering.call {
            call.answer(ended);
            return;
        }
        let progress = rendering.progress;
        if progress.is_some_and(|p| p.elapsed >= WORTH_CALLING) {
            if let Some(window) = self.window.as_ref().filter(|w| !w.has_focus()) {
                window
                    .request_user_attention(Some(winit::window::UserAttentionType::Informational));
            }
        }
        let message = self.what_became(&ended, progress);
        self.render_said = Some(message.clone());
        let Some(picture) = ended.picture else {
            self.status(&message);
            return;
        };
        self.last_render = Some(LastRender {
            picture,
            files: ended.files,
            message: message.clone(),
            fps: rendering.fps,
        });
        if rendering.ordered_at == self.history.state() {
            self.status(&message);
            self.show_last_render();
        } else {
            // Whoever has gone on working is told, and has no window put in
            // the way.
            let later = &[("message", message.as_str())];
            let text = self.ui.catalog.get_args("render-look-later", later);
            self.status(&text);
        }
    }

    /// What became of a render, in words.
    fn what_became(&self, ended: &Ended, progress: Option<Progress>) -> String {
        let catalog = &self.ui.catalog;
        // Where its files are: the one, or the folder of many.
        let place = match ended.files.as_slice() {
            [] => String::new(),
            [one] => one.display().to_string(),
            [first, ..] => first
                .parent()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default(),
        };
        match (&ended.outcome, &ended.picture) {
            (Outcome::Done, _) => catalog.get_args("render-saved", &[("path", &place)]),
            (Outcome::Failed(why), _) => catalog.get_args("render-failed", &[("why", why)]),
            (Outcome::Stopped, _) if !ended.files.is_empty() => {
                catalog.get_args("render-stopped-frames", &[("path", &place)])
            }
            (Outcome::Stopped, Some(picture)) if picture.samples > 0 => {
                let samples = picture.samples;
                let asked = progress.map_or(samples, |p| p.step.asked).to_string();
                let samples = samples.to_string();
                let said = &[("samples", samples.as_str()), ("asked", asked.as_str())];
                catalog.get_args("render-stopped-picture", said)
            }
            (Outcome::Stopped, _) => catalog.get("render-stopped"),
        }
    }

    /// View Render: the last render's picture, in its window.
    pub(super) fn show_last_render(&mut self) {
        let Some(last) = &self.last_render else {
            self.status("nothing has been rendered yet: Render > Render Image (F12)");
            return;
        };
        let picture = &last.picture;
        let size = [picture.width as usize, picture.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
        let texture =
            self.egui_ctx
                .load_texture("render-result", image, egui::TextureOptions::LINEAR);
        let size = (picture.width, picture.height);
        let passes = picture.passes.clone();
        let view = self.ui.view_transform;
        self.ui.render_result = Some(kreate::shell::RenderResultView {
            message: last.message.clone(),
            files: last.files.clone(),
            fps: last.fps,
            ..kreate::shell::RenderResultView::new(texture, size, passes, view)
        });
        self.redraw.set(RedrawReason::UI);
    }

    /// The bytes of what the render window shows, where somebody changed it from
    /// what was rendered; `size` is how many the picture has.
    pub(super) fn graded_render(&self, size: usize) -> Option<std::sync::Arc<Vec<u8>>> {
        let shown = self.ui.render_result.as_ref()?;
        shown.graded.clone().filter(|g| g.len() == size)
    }

    /// The render window's Save As: a picture to look at, or everything there
    /// is of it for a compositor.
    pub(super) fn save_render_as(&mut self) {
        let Some(picture) = self.last_render.as_ref().map(|last| last.picture.clone()) else {
            return;
        };
        let mut dialog = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .set_title("Save Render As")
            .set_file_name("render.png");
        if picture.passes.is_some() {
            dialog = dialog.add_filter("OpenEXR", &["exr"]);
        }
        let Some(path) = dialog.save_file() else {
            return;
        };
        let exr = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exr"));
        let saved = if exr {
            renders::save(&path, &picture, OutputFormat::Exr)
        } else {
            // As it is looked at: mixed, graded, or its map of lux.
            let graded = self.graded_render(picture.rgba.len());
            let bytes = graded.as_ref().map_or(&picture.rgba, |g| g.as_ref());
            save_render_image(&path, picture.width, picture.height, bytes)
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        match saved {
            Ok(()) => self.status(&format!("saved {}", path.display())),
            Err(why) => self.status(&format!("cannot save {why}")),
        }
    }

    /// How far the render under way is, for an assistant that asks: or what
    /// became of the last one.
    pub(super) fn render_status(&self) -> serde_json::Value {
        let Some(rendering) = &self.rendering else {
            return serde_json::json!({ "rendering": false, "last": self.render_said });
        };
        let progress = rendering.progress;
        let number = progress.and_then(|p| p.number);
        let step = progress.map(|p| p.step).unwrap_or_default();
        let written: Vec<String> = rendering
            .written
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        serde_json::json!({
            "rendering": true,
            "frame": number.map(|(frame, _)| frame),
            "last_frame": number.map(|(_, last)| last),
            "samples": step.samples,
            "of": step.asked,
            "percent": progress.map(|p| (p.share() * 100.0).round() as u32),
            "seconds_left": progress.and_then(|p| p.left).map(|left| left.as_secs() + 1),
            "written": written,
        })
    }

    /// An assistant's render: answered when there is a picture, or when
    /// `limit` is up, with what there is by then.
    pub(super) fn start_bridge_render(
        &mut self,
        request: kreate::bridge::Request,
        since: Option<serde_json::Value>,
        camera: Option<&str>,
        ((width, height), samples): ((u32, u32), u32),
        path: PathBuf,
        limit: Duration,
    ) {
        let order = self.bridge_order(camera, &path);
        let call = Call {
            request,
            since,
            path,
        };
        match order {
            Ok(mut order) => {
                let settings = &mut order.settings;
                (settings.width, settings.height) = (width.clamp(16, 8192), height.clamp(16, 8192));
                settings.samples = samples;
                settings.denoise = true;
                order.limit = Some(limit);
                self.begin_render(order, Some(call));
            }
            Err(why) => call.answer(Ended::failed(why)),
        }
    }

    fn bridge_order(&mut self, camera: Option<&str>, path: &Path) -> Result<Order, String> {
        if self.gfx.is_none() {
            return Err("the window is not open yet".into());
        }
        if self.rendering.is_some() {
            return Err("a render is already running; wait for it to finish".into());
        }
        let through = match camera {
            Some(name) => Some(
                self.scene_camera(Some(name))
                    .ok_or_else(|| format!("no camera called {name:?}"))?,
            ),
            None => None,
        };
        if camera.is_none()
            && self.scene_camera(None).is_none()
            // One made of the view is a change to the scene.
            && (self.ui.chat_approve || self.align_or_create_camera_to_view().is_none())
        {
            return Err("the scene has no camera; add one with object.add_camera".into());
        }
        let mut order = self.order(What::Still(path.to_path_buf()));
        order.camera = through;
        order.partial = true;
        order.passes = false;
        let exr = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exr"));
        order.settings.format = if exr {
            OutputFormat::Exr
        } else {
            OutputFormat::Png
        };
        Ok(order)
    }

    /// The viewport as a PNG, once the still view has settled.
    pub(super) fn capture_png(&mut self) -> Result<(u32, u32, Vec<u8>), String> {
        self.capture_shot(None, None)
    }

    /// The same, made smaller where its longer side is over `size` pixels: an
    /// assistant pays for every pixel it is shown, and sees a shape in a
    /// thousand across as well as in four. `whole` is a file that gets the
    /// picture as large as it is.
    pub(super) fn capture_shot(
        &mut self,
        size: Option<u32>,
        whole: Option<&Path>,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        self.settle_view()?;
        let (w, h, pixels) = self.read_target_rgba()?;
        let mut shot =
            image::RgbaImage::from_raw(w, h, pixels).ok_or("the capture has the wrong size")?;
        if let Some(path) = whole {
            std::fs::write(path, png_of(&shot)?)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        }
        let (w, h) = fitted((w, h), size.unwrap_or(u32::MAX));
        if (w, h) != shot.dimensions() {
            shot = image::imageops::resize(&shot, w, h, image::imageops::FilterType::Triangle);
        }
        Ok((w, h, png_of(&shot)?))
    }

    /// Draws until the viewport is the picture it is to be.
    fn settle_view(&mut self) -> Result<(), String> {
        if self.gfx.is_none() {
            return Err("the window is not open yet".into());
        }
        // Draw until the picture stops changing: the still view's mean, or
        // the path tracer's, filled and denoised. Bounded, so a view that
        // never settles still answers.
        let started = Instant::now();
        self.capturing = true;
        self.restart_mean_if_changed();
        self.render();
        self.redraw.clear();
        while started.elapsed() < Duration::from_secs(30) {
            let Some(view) = self.gfx.as_ref().map(|g| &g.viewport) else {
                break;
            };
            if !unfinished(view) {
                break;
            }
            if !view.accumulating() {
                // Another thread has it now: a shader's, a picture's, or the
                // denoiser's.
                std::thread::sleep(Duration::from_millis(5));
            }
            self.render();
            self.redraw.clear();
        }
        self.capturing = false;
        Ok(())
    }

    /// The viewport's colour target as raw opaque RGBA8 rows.
    pub(super) fn read_target_rgba(&self) -> Result<(u32, u32, Vec<u8>), String> {
        let gfx = self.gfx.as_ref().ok_or("the window closed")?;
        let (w, h) = gfx.viewport.render_size();
        let row = (w * 4).div_ceil(256) * 256;
        let bytes = u64::from(row) * u64::from(h);
        let buffer = gfx.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gfx
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("capture"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &gfx.target.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        gfx.gpu.queue.submit([encoder.finish()]);
        // A render on its own thread goes on handing the device work meanwhile.
        kreate_render::wait::mapped(&gfx.gpu.device, &buffer, bytes)?;
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        {
            let data = buffer.slice(..).get_mapped_range();
            for y in 0..h as usize {
                let start = y * row as usize;
                pixels.extend_from_slice(&data[start..start + (w * 4) as usize]);
            }
        }
        buffer.unmap();
        // Keep coverage alpha when Film Transparent is enabled; otherwise mark
        // opaque because the target's alpha is a compositing detail.
        if !self.doc.render.transparent_background {
            for p in pixels.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
        }
        Ok((w, h, pixels))
    }
}

/// A picture as the bytes of a PNG.
fn png_of(picture: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    picture
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("cannot encode the capture: {e}"))?;
    Ok(png)
}

/// The size of a picture whose longer side is at most `most` pixels, in the
/// shape it has.
fn fitted((w, h): (u32, u32), most: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= most {
        return (w, h);
    }
    let part = |side: u32| (u64::from(side) * u64::from(most) / u64::from(long)).max(1) as u32;
    (part(w), part(h))
}

/// Whether a view is not yet the picture it is to be: its samples are still
/// coming in, a shader or a picture it is drawn with is on its way, or they are
/// being denoised.
pub(super) fn unfinished(view: &Viewport) -> bool {
    view.accumulating() || view.dressing() || view.path_trace_building() || view.cleaning()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate::stills::Step;

    fn picture(samples: u32, finished: bool) -> Arc<Picture> {
        Arc::new(Picture {
            width: 4,
            height: 2,
            rgba: vec![200; 32],
            samples,
            finished,
            passes: None,
            took: Default::default(),
        })
    }

    fn progress(step: Step) -> Progress {
        Progress {
            picture: 0,
            pictures: 1,
            number: None,
            step,
            elapsed: Duration::from_secs(65),
            left: None,
        }
    }

    #[test]
    fn a_picture_is_made_smaller_and_never_larger() {
        assert_eq!(fitted((1920, 1080), 1024), (1024, 576));
        assert_eq!(fitted((900, 1600), 800), (450, 800));
        assert_eq!(fitted((640, 480), 1024), (640, 480));
        assert_eq!(fitted((4000, 1), 100), (100, 1));
    }

    #[test]
    fn progress_is_said_in_words() {
        let catalog = kreate::shell::load_catalog("en-US");
        let mut p = progress(Step {
            moments: 1,
            bands: 1,
            samples: 12,
            asked: 64,
            ..Step::default()
        });
        assert_eq!(in_words(&catalog, &p), "12 of 64 samples, 1:05 so far");
        p.number = Some((3, 10));
        (p.step.bands, p.step.band) = (4, 1);
        p.left = Some(Duration::from_millis(3_700_200));
        assert_eq!(
            in_words(&catalog, &p),
            "Frame 3 of 10, part 2 of 4, 12 of 64 samples, 1:05 so far, about 1:01:41 left"
        );
        p.step.denoising = true;
        assert!(in_words(&catalog, &p).contains("taking out the noise"));
    }

    #[test]
    fn an_assistant_gets_the_picture_or_the_reason() {
        let path = Path::new("shot.png");
        let ended = |outcome, picture| Ended {
            outcome,
            files: Vec::new(),
            picture,
        };
        let said = said_of(path, ended(Outcome::Done, Some(picture(64, true)))).unwrap();
        assert_eq!(said["width"], 4);
        assert_eq!(said["samples"], 64);
        assert_eq!(said["finished"], true);
        assert!(said["png_base64"].as_str().is_some_and(|s| !s.is_empty()));
        // Its time was up: what there is by then.
        let said = said_of(path, ended(Outcome::Stopped, Some(picture(7, false)))).unwrap();
        assert_eq!(said["finished"], false);
        let why = said_of(path, ended(Outcome::Stopped, None)).unwrap_err();
        assert!(why.contains("time_limit"), "{why}");
        let why = said_of(path, Ended::failed("the disk is full".into())).unwrap_err();
        assert_eq!(why, "the disk is full");
    }
}
