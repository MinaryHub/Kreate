//! Generates repository screenshots (`screenshots/01..18.png`) and multi-frame
//! animation sequences (`target/gif-frames/{overview,gears,walk,wind,roofs,walls,sizes}/`)
//! using the real application shell, operators, studio HDRI PBR/path-traced renderer,
//! material preview orb, and overlays.
//!
//! Run manually when updating visual documentation:
//! `cargo test -j 1 -p kreate --test media --features occt -- --ignored --nocapture`
//!
//! With the precise kernel, as the application is shipped: without it a round
//! part is a many-sided one, and measures a little less than it should.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kreate::material_preview::MaterialPreview;
use kreate::scenelights;
use kreate_math::{DQuat, DVec3, Srgb, Vec3};
use kreate_ops::operator::{Context, Mode};
use kreate_ops::{History, OperatorRegistry, PropertyMap, PropertyValue as V};
use kreate_render::studio::Preset as StudioPreset;
use kreate_render::viewport::{Draw, ShadingMode, Viewport};
use kreate_render::{Camera, GpuOptions, Projection, RenderMeshCpu};
use kreate_scene::document::{Collection, Material, ObjectData, ObjectId};
use kreate_scene::material_library;
use kreate_scene::Document;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const SAMPLED_AS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The frames a view at rest is the mean of in the application.
const STILL: u32 = kreate_render::accum::SAMPLES;

struct ShotSpec<'a> {
    doc: &'a Document,
    history: &'a History,
    locale: &'a str,
    mode: Mode,
    edit_mode: bool,
    shading: ShadingMode,
    /// Enable GPU compute path tracing (requires `ShadingMode::Rendered`).
    path_trace: bool,
    /// Number of path-traced or temporal supersampling frames to accumulate.
    samples: u32,
    /// Studio HDRI room preset used for reflections in Material/Rendered modes.
    studio_preset: Option<StudioPreset>,
    centre: DVec3,
    radius: f64,
    rotation: DQuat,
    ortho: bool,
    title: &'a str,
    /// The scene camera it is seen through, in place of the four above.
    through: Option<&'a str>,
    /// How far down the editor at the lower right is scrolled, in points.
    scroll: f32,
}

struct MediaRig {
    gpu: kreate_render::Gpu,
    w: u32,
    h: u32,
    bytes_per_row: u32,
    surface: wgpu::Texture,
    surface_view: wgpu::TextureView,
    vp_view: wgpu::TextureView,
    egui_renderer: egui_wgpu::Renderer,
    vp_id: egui::TextureId,
    viewport: Viewport,
    material_preview: MaterialPreview,
    shooter: Option<kreate::material_preview::Shooter>,
    readback: wgpu::Buffer,
    registry: OperatorRegistry,
    keymap: kreate_input::Keymap,
    loaded_env: Option<StudioPreset>,
    /// What is done with the pointer and the keys, and in which pass.
    events: Vec<(usize, egui::Event)>,
}

impl MediaRig {
    fn new(w: u32, h: u32) -> Option<Self> {
        let opts = GpuOptions::default();
        let instance = kreate_render::Gpu::create_instance(&opts);
        let gpu = pollster::block_on(kreate_render::Gpu::new(instance, &opts, None)).ok()?;
        let bytes_per_row = (w * 4).div_ceil(256) * 256;

        let make_target = |label, usage, view_formats: &[wgpu::TextureFormat]| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage,
                view_formats,
            })
        };

        let surface = make_target(
            "media-surface",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let surface_view = surface.create_view(&wgpu::TextureViewDescriptor::default());
        let vp = make_target(
            "media-viewport",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            &[SAMPLED_AS],
        );
        let vp_view = vp.create_view(&wgpu::TextureViewDescriptor::default());
        let vp_sampled = vp.create_view(&wgpu::TextureViewDescriptor {
            format: Some(SAMPLED_AS),
            ..Default::default()
        });

        let mut egui_renderer =
            egui_wgpu::Renderer::new(&gpu.device, FORMAT, egui_wgpu::RendererOptions::default());
        let vp_id = egui_renderer.register_native_texture(
            &gpu.device,
            &vp_sampled,
            wgpu::FilterMode::Linear,
        );
        let material_preview = MaterialPreview::new(&gpu.device, &gpu.queue, &mut egui_renderer);

        let viewport = Viewport::new(&gpu.device, FORMAT, w, h);
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("media-readback"),
            size: (bytes_per_row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let keymap = kreate_input::presets::load(kreate_input::Preset::default());

        Some(Self {
            gpu,
            w,
            h,
            bytes_per_row,
            surface,
            surface_view,
            vp_view,
            egui_renderer,
            vp_id,
            viewport,
            material_preview,
            shooter: None,
            readback,
            registry,
            keymap,
            loaded_env: None,
            events: Vec::new(),
        })
    }

    fn sync_environment(&mut self, preset: Option<StudioPreset>, doc: &Document) {
        if self.loaded_env == preset && preset.is_some() {
            return;
        }
        match preset {
            Some(room) => {
                let pixels = kreate_render::studio::equirect_of(room);
                self.viewport.set_environment(
                    &self.gpu.device,
                    &self.gpu.queue,
                    kreate_render::studio::WIDTH,
                    kreate_render::studio::HEIGHT,
                    &pixels,
                );
            }
            // The scene's own sky.
            None => match kreate::environment::background_image(doc) {
                Some(sky) => self.viewport.set_environment(
                    &self.gpu.device,
                    &self.gpu.queue,
                    sky.width(),
                    sky.height(),
                    &kreate::environment::pixels_of(sky),
                ),
                None => self
                    .viewport
                    .clear_environment(&self.gpu.device, &self.gpu.queue),
            },
        }
        self.loaded_env = preset;
    }

    fn render_to_png(
        &mut self,
        spec: &ShotSpec<'_>,
        out_path: &Path,
        arrange: impl FnOnce(&mut kreate::shell::ShellState),
    ) {
        // As the application does before it draws a frame.
        kreate_reflect::set_display_length_unit(spec.doc.design.length_unit);
        let ctx = egui::Context::default();
        kreate_ui::install_fonts(&ctx);
        kreate_ui::Theme::new(kreate_ui::Appearance::Dark, kreate_ui::Density::default())
            .install(&ctx);
        ctx.set_pixels_per_point(1.0);

        let overrides = std::collections::BTreeMap::new();
        let mut state =
            kreate::shell::ShellState::with_catalog(kreate::shell::load_catalog(spec.locale));
        state.document_title = spec.title.to_string();
        state.length_unit = spec.doc.design.length_unit.metres();
        state.view_status.shading = spec.shading;
        state.view_status.orthographic = spec.ortho;
        state.view_status.overlays.path_trace = spec.path_trace;
        state.view_status.samples = if spec.path_trace { spec.samples } else { 0 };
        state.timeline = kreate_ui::timeline::TimelineView {
            frame: spec.doc.playback.frame,
            start: spec.doc.playback.start,
            end: spec.doc.playback.end,
            fps: spec.doc.playback.fps,
            playing: false,
            autokey: false,
            keys: {
                let mut keys: Vec<f64> = kreate_ops::ops::anim::shown_actions(spec.doc)
                    .into_iter()
                    .filter_map(|a| spec.doc.action(a))
                    .flat_map(|a| a.key_frames())
                    .collect();
                keys.sort_by(f64::total_cmp);
                keys.dedup();
                keys
            },
            preview: spec.doc.playback.preview,
            ..Default::default()
        };
        let through = spec.through.map(|name| {
            let camera = kreate::stills::camera_of(spec.doc, Some(name));
            camera.unwrap_or_else(|| panic!("no camera called {name}"))
        });
        state.view_status.camera_view = through.is_some();
        state.view_status.active_camera_name = spec.through.unwrap_or_default().into();
        if spec.edit_mode {
            state.uv = kreate_ops::ops::mesh::target_mesh(spec.doc)
                .and_then(|mesh| spec.doc.mesh(mesh))
                .map(|mesh| kreate::uvview::from_bmesh(&mesh.to_bmesh()).unwrap_or_default());
        }
        state.view_status.overlays.grid = spec.shading != ShadingMode::Rendered;
        state.view_status.overlays.outline = true;
        arrange(&mut state);

        self.viewport.shading = spec.shading;
        self.viewport.path_trace = false;
        self.viewport.path_trace_when_still = false;
        self.viewport.path_trace_denoise = spec.path_trace;
        self.viewport.path_trace_clean = spec.path_trace;
        // A room is lit by what its walls hand on; a pot on a table hardly.
        self.viewport.path_trace_bounces = if through.is_some() { 8 } else { 4 };
        self.viewport.sample_cap = Some(spec.samples.max(1));
        self.viewport.show_grid = state.view_status.overlays.grid;
        self.viewport.show_outline = state.view_status.overlays.outline;
        self.viewport.show_ground_shadow = spec.shading != ShadingMode::Rendered;
        self.viewport.show_elements = spec.edit_mode;
        self.viewport.show_wireframe = spec.edit_mode;
        self.viewport.show_feature_edges = !matches!(spec.mode, Mode::Sculpt | Mode::Pose);

        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(self.w as f32, self.h as f32),
            )),
            ..Default::default()
        };

        let mut viewport_rect = egui::Rect::ZERO;
        let mut uv_extent = (1.0f32, 1.0f32);
        let mut last_output: Option<egui::FullOutput> = None;
        let mut texture_deltas: Vec<(egui::TextureId, egui::epaint::ImageDelta)> = Vec::new();
        let mut camera = Camera::default();

        // Warm up egui layout, compute exact viewport size, and check if a
        // Material Preview orb was requested so we can render it before the
        // final UI pass.
        let events = std::mem::take(&mut self.events);
        let last = events.iter().map(|e| e.0 + 4).max().unwrap_or(4);
        let passes = if spec.scroll > 0.0 { 24 } else { last };
        let mut sheet_cache = kreate_scene::modifier::ModifierCache::new();
        for pass in 0..passes {
            let mut input = raw_input.clone();
            input.time = Some(pass as f64 * 0.25);
            let now = events.iter().filter(|e| e.0 == pass);
            input.events.extend(now.map(|e| e.1.clone()));
            if state.sheets.open {
                let playback = spec.doc.playback;
                let time = kreate_math::SceneTime::new(playback.frame, playback.fps);
                let eval = kreate_scene::modifier::EvalCtx::at(time.unwrap_or_default());
                let labels = kreate::sheets::labels(&state.catalog);
                state
                    .sheets
                    .refresh(spec.doc, &mut sheet_cache, &eval, &labels, &ctx, true);
            }
            // The wheel turned over the panel, and the pointer gone again.
            if spec.scroll > 0.0 && pass == 3 {
                let over = egui::pos2(self.w as f32 * 0.9, self.h as f32 * 0.6);
                input.events.push(egui::Event::PointerMoved(over));
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -spec.scroll),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            if spec.scroll > 0.0 && pass == passes - 4 {
                input.events.push(egui::Event::PointerGone);
            }
            camera.rotation = spec.rotation;
            camera.projection = if spec.ortho {
                Projection::Orthographic
            } else {
                Projection::Perspective
            };
            camera.frame_sphere(spec.centre, spec.radius, self.viewport.aspect());
            if let Some(through) = through {
                let aspect = self.viewport.aspect();
                camera = kreate::stills::view_through(spec.doc, through, camera, aspect);
            }
            state.camera_rotation = camera.rotation;
            if viewport_rect.width() > 0.0 {
                state.projector = Some(kreate_ui::object_glyph::Projector {
                    eye: camera.eye(),
                    rotation: camera.rotation,
                    projection: camera.projection_matrix(self.viewport.aspect()).as_dmat4(),
                    rect: viewport_rect,
                });
            }
            let output = ctx.run_ui(input, |ui| {
                viewport_rect = kreate::shell::draw(
                    ui,
                    &mut state,
                    spec.doc,
                    &self.registry,
                    spec.history,
                    &self.keymap,
                    kreate_input::Preset::default(),
                    &overrides,
                    spec.mode,
                    Some(kreate::shell::ViewportImage {
                        texture: self.vp_id,
                        uv: uv_extent,
                    }),
                );
            });
            self.viewport.set_render_size(
                (viewport_rect.width() * output.pixels_per_point).max(1.0) as u32,
                (viewport_rect.height() * output.pixels_per_point).max(1.0) as u32,
            );
            uv_extent = self.viewport.uv_extent();
            texture_deltas.extend(output.textures_delta.set.iter().cloned());

            // Render the requested 256x256 material preview orb once layout settles.
            if pass == 2 {
                if let Some(of) = state.material_preview_wanted.take() {
                    for _ in 0..8 {
                        let mut enc = self.gpu.device.create_command_encoder(
                            &wgpu::CommandEncoderDescriptor {
                                label: Some("media-mat-preview"),
                            },
                        );
                        let drew = self.material_preview.draw(
                            &self.gpu.device,
                            &self.gpu.queue,
                            &mut enc,
                            spec.doc,
                            of,
                            kreate_math::ViewTransform::AgX,
                        );
                        self.gpu.queue.submit(Some(enc.finish()));
                        self.gpu
                            .device
                            .poll(wgpu::PollType::wait_indefinitely())
                            .expect("preview poll");
                        if !drew || !self.material_preview.accumulating() {
                            break;
                        }
                    }
                    state.material_preview = Some(self.material_preview.id);
                }
            }

            // And what the Materials window wants of this document's own.
            while !state.materials.wanted.is_empty() {
                kreate::material_preview::shoot(
                    &mut self.shooter,
                    &self.gpu,
                    &mut self.egui_renderer,
                    &mut state.materials,
                    spec.doc,
                );
            }

            last_output = Some(output);
        }
        let output = last_output.expect("egui passes ran");

        let materials = kreate::materials::Materials::compile(spec.doc);
        if matches!(spec.shading, ShadingMode::Material | ShadingMode::Rendered) {
            let preview_room = spec.studio_preset;
            let use_preview_rig = spec.shading == ShadingMode::Material;
            let light = use_preview_rig.then(|| {
                scenelights::material_preview_in(
                    camera.rotation,
                    preview_room.unwrap_or(StudioPreset::Studio),
                )
            });

            self.sync_environment(preview_room, spec.doc);
            self.viewport.backdrop = if use_preview_rig {
                Some([[0.09, 0.105, 0.135], [0.17, 0.19, 0.23]])
            } else if preview_room.is_some() {
                Some([[0.04, 0.05, 0.07], [0.09, 0.11, 0.14]])
            } else {
                None
            };
            self.viewport.set_world(
                light
                    .as_ref()
                    .map_or_else(|| scenelights::world_radiance(spec.doc), |p| p.world),
            );
            self.viewport.set_display(
                &self.gpu.queue,
                kreate_render::display::Display {
                    view: kreate_math::ViewTransform::AgX,
                    exposure: light.as_ref().map_or_else(
                        || {
                            // As the camera has it, where it is seen through one.
                            let metering = scenelights::Metering::of(
                                spec.doc,
                                through,
                                None,
                                24.0,
                                camera.pivot,
                            );
                            metering.shot(None).exposure as f32
                        },
                        |p| p.exposure,
                    ),
                },
            );
            let lights = light.as_ref().map_or_else(
                || scenelights::placed_lights(spec.doc),
                |p| p.lights.clone(),
            );
            self.viewport
                .set_lights(&self.gpu.device, &self.gpu.queue, camera.eye(), &lights);

            materials.hand_to(&mut [&mut self.viewport], &self.gpu.device, &self.gpu.queue);
            let (w_rot, w_str) = spec
                .doc
                .active_world()
                .and_then(|id| spec.doc.world(id))
                .map(|w| (w.rotation as f32, w.strength as f32))
                .unwrap_or((0.0, 1.0));
            let (w_rot, w_str) = light.as_ref().map_or((w_rot, w_str), |p| (p.yaw, 1.0));
            self.viewport.set_world_shape(&self.gpu.queue, w_rot, w_str);
        }

        let mut cache = kreate_scene::modifier::ModifierCache::new();
        let playback = spec.doc.playback;
        let sculpted = (spec.mode.acts_on() == kreate_ops::mode::ActsOn::Sculpt)
            .then_some(spec.doc.selection.active)
            .flatten();
        let eval_ctx = kreate_scene::modifier::EvalCtx {
            time: kreate_math::SceneTime::new(playback.frame, playback.fps).unwrap_or_default(),
            shaping: sculpted,
            bare: sculpted.is_some(),
        };
        let mut evaluated_meshes: Vec<(ObjectId, Arc<kreate_mesh::MeshData>)> = Vec::new();
        let uploaded: Vec<(ObjectId, kreate_render::GpuMesh, u32, Vec<u32>)> = spec
            .doc
            .objects()
            .filter(|(id, _)| spec.doc.is_shown(*id))
            .filter_map(|(id, _)| {
                let mesh = cache.evaluated(spec.doc, id, &eval_ctx)?;
                let mesh = if sculpted == Some(id) && state.sculpt.show_overlay {
                    kreate::sculptview::SculptDisplay::default()
                        .show(&mesh)
                        .unwrap_or(mesh)
                } else {
                    mesh
                };
                let mut cut = vec![(id, mesh)];
                let plane = kreate::evaluate::Plane::of(spec.doc);
                kreate::evaluate::Cuts::default().cut(spec.doc, &mut cut, plane, &[]);
                let (_, mesh) = cut.pop()?;
                evaluated_meshes.push((id, Arc::clone(&mesh)));
                let tint = spec
                    .doc
                    .material_at(id, 0)
                    .map(|m| {
                        let s = m.base_color.as_swatch();
                        glam::Vec4::new(s.r, s.g, s.b, 1.0)
                    })
                    .unwrap_or(glam::Vec4::new(0.76, 0.75, 0.73, 1.0));
                let cpu = RenderMeshCpu::extract(&mesh);
                Some((
                    id,
                    kreate_render::GpuMesh::upload(
                        &self.gpu.device,
                        &self.gpu.queue,
                        &self.viewport.layouts,
                        &cpu,
                        tint,
                    ),
                    materials.index_of(spec.doc, id),
                    materials.slots_of(spec.doc, id),
                ))
            })
            .collect();

        // Upload full BVH & shader graph scene to the GPU compute path tracer when requested.
        if spec.path_trace && spec.shading == ShadingMode::Rendered {
            let traced_materials = materials.for_tracer(spec.doc);
            let surfaces = traced_materials.surfaces.clone();

            type Shape = (
                Vec<[f32; 3]>,
                Vec<[f32; 2]>,
                Vec<kreate_math::Vec3>,
                Vec<u32>,
                Vec<u32>,
                Vec<kreate_render::mesh_gpu::Submesh>,
            );
            let mut shapes: HashMap<usize, Shape> = HashMap::new();
            for (_, mesh) in &evaluated_meshes {
                shapes.entry(Arc::as_ptr(mesh) as usize).or_insert_with(|| {
                    let cpu = RenderMeshCpu::extract(mesh);
                    (
                        cpu.positions.iter().map(|p| p.0).collect(),
                        cpu.uvs.clone(),
                        cpu.normals
                            .iter()
                            .map(|n| kreate_render::mesh_gpu::oct_decode(*n))
                            .collect(),
                        cpu.indices,
                        cpu.colors,
                        cpu.submeshes,
                    )
                });
            }
            let placed: Vec<_> = evaluated_meshes
                .iter()
                .map(|(id, mesh)| {
                    let key = Arc::as_ptr(mesh) as usize;
                    let shape = &shapes[&key];
                    (
                        key,
                        spec.doc.world_transform(*id),
                        materials.index_of(spec.doc, *id),
                        materials.runs_of(spec.doc, *id, &shape.5),
                    )
                })
                .collect();
            let pt_meshes: Vec<kreate_render::pathtrace::PtMesh<'_>> = placed
                .iter()
                .map(|(key, transform, surface, runs)| {
                    let (positions, uvs, normals, indices, colors, _) = &shapes[key];
                    kreate_render::pathtrace::PtMesh {
                        positions,
                        uvs,
                        normals,
                        colors,
                        indices,
                        transform: *transform,
                        surface: *surface,
                        runs,
                        serial: 0,
                    }
                })
                .collect();

            self.viewport.path_trace = true;
            self.viewport.set_path_trace_scene(
                &self.gpu.device,
                &self.gpu.queue,
                &pt_meshes,
                &surfaces,
                &traced_materials.pictures,
                &traced_materials.materials(),
            );
        } else {
            self.viewport.clear_path_trace(&self.gpu.device);
            self.viewport.path_trace = false;
        }

        let mut draws: Vec<Draw> = uploaded
            .iter()
            .map(|(id, m, mat_idx, slots)| {
                let show_selected = !spec.edit_mode
                    && spec.mode != Mode::Sculpt
                    && spec.shading != ShadingMode::Rendered
                    && spec.doc.selection.contains(*id);
                Draw::new(m, spec.doc.world_transform(*id))
                    .with_material(*mat_idx)
                    .with_materials(slots)
                    .selected(show_selected)
                    .active(show_selected && spec.doc.selection.active == Some(*id))
                    .shape_only(spec.doc.object(*id).is_some_and(|o| {
                        let made = o.generator.as_deref();
                        made.is_some_and(kreate_ops::ops::arch::is_element)
                    }))
            })
            .collect();

        let shown = match spec.mode.acts_on() {
            kreate_ops::mode::ActsOn::Bones => spec
                .doc
                .selection
                .active
                .map(|id| (id, kreate::glyphs::Bones::Pose)),
            kreate_ops::mode::ActsOn::BoneJoints => spec
                .doc
                .selection
                .active
                .map(|id| (id, kreate::glyphs::Bones::Edit)),
            _ => None,
        };
        let (marker_lines, marker_points) = if spec.shading == ShadingMode::Rendered {
            (Vec::new(), Vec::new())
        } else {
            kreate::glyphs::markers_with(spec.doc, shown)
        };
        self.viewport.set_markers(
            &self.gpu.device,
            &self.gpu.queue,
            camera.eye(),
            &marker_lines,
            &marker_points,
        );
        let ghosts = state.onion.on.then(|| {
            let frames = state.onion.frames(spec.doc, &state.timeline.keys);
            let of = kreate::onion::subjects(spec.doc);
            Arc::new(kreate::onion::ghosts(spec.doc, &of, &frames))
        });
        self.viewport.set_ghosts(&self.gpu.device, ghosts.as_ref());
        let seen = kreate::footage::Seen {
            camera: &camera,
            through,
        };
        let references = kreate::footage::Footage::default().settle(spec.doc, seen);
        self.viewport
            .set_references(&self.gpu.device, &self.gpu.queue, references);

        // Accumulate temporal supersampling or path-traced samples cleanly.
        // The traced one is cleaned at the end, on a thread of its own.
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(600);
        loop {
            let mut vp_enc =
                self.gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("media-viewport-pass"),
                    });
            self.viewport
                .prepare(&self.gpu.device, &self.gpu.queue, &camera, &mut draws);
            self.viewport.render(&mut vp_enc, &self.vp_view, &draws);
            self.gpu.queue.submit(Some(vp_enc.finish()));
            self.gpu
                .device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("viewport poll");
            if !self.viewport.accumulating() && !self.viewport.cleaning() {
                break;
            }
            assert!(
                std::time::Instant::now() < patience,
                "the picture never came to rest"
            );
        }

        // Composite final egui shell around the rendered viewport texture.
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("media-frame"),
            });
        let paint_jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, delta) in &texture_deltas {
            self.egui_renderer
                .update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.w, self.h],
            pixels_per_point: output.pixels_per_point,
        };
        let extra = self.egui_renderer.update_buffers(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &paint_jobs,
            &screen,
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("media-egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.surface_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.egui_renderer
                .render(&mut pass.forget_lifetime(), &paint_jobs, &screen);
        }
        for id in &output.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.surface,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.bytes_per_row),
                    rows_per_image: Some(self.h),
                },
            },
            wgpu::Extent3d {
                width: self.w,
                height: self.h,
                depth_or_array_layers: 1,
            },
        );
        self.gpu
            .queue
            .submit(extra.into_iter().chain(Some(encoder.finish())));

        let (tx, rx) = std::sync::mpsc::channel();
        self.readback.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        self.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        rx.recv().expect("map callback").expect("map");
        let data = self.readback.slice(..).get_mapped_range();
        let mut rgb = Vec::with_capacity((self.w * self.h * 3) as usize);
        for row in 0..self.h {
            let start = (row * self.bytes_per_row) as usize;
            let end = start + (self.w * 4) as usize;
            for &[r, g, b, _] in data[start..end].as_chunks::<4>().0 {
                rgb.push(r);
                rgb.push(g);
                rgb.push(b);
            }
        }
        drop(data);
        self.readback.unmap();

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        image::save_buffer(out_path, &rgb, self.w, self.h, image::ColorType::Rgb8)
            .expect("write png");
        eprintln!(
            "wrote {} (path_trace={}, samples={})",
            out_path.display(),
            self.viewport.path_tracing(),
            self.viewport.path_trace_samples()
        );
    }
}

fn run_op(
    r: &OperatorRegistry,
    h: &mut History,
    doc: &mut Document,
    mode: Mode,
    op: &str,
    pairs: &[(&'static str, V)],
) {
    let mut p = PropertyMap::new();
    for (k, v) in pairs {
        p.set(k, v.clone());
    }
    h.dispatch(r, doc, &Context { mode }, op, &p)
        .unwrap_or_else(|e| panic!("{op} failed: {e}"));
}

fn assign_mat(
    doc: &mut Document,
    id: ObjectId,
    mat: Material,
) -> kreate_scene::document::MaterialId {
    let mid = doc.add_material(mat);
    if let Some(mesh_id) = doc.object(id).and_then(|o| o.mesh()) {
        doc.set_mesh_slot(mesh_id, 0, Some(mid));
    }
    mid
}

fn physical_mat(id: &str, name: &str) -> Material {
    material_library::find(id)
        .unwrap_or_else(|| panic!("physical material {id} not found"))
        .material(name)
}

fn smooth_shade(mesh: &mut kreate_mesh::MeshData) {
    let nf = mesh.num_faces() as usize;
    mesh.attributes_mut().insert(
        kreate_mesh::attribute::names::SHADE_SMOOTH,
        kreate_mesh::attribute::Domain::Face,
        kreate_mesh::attribute::AttrData::Bool(Arc::new(vec![true; nf])),
    );
}

fn world_basis() -> [Vec3; 3] {
    [Vec3::X, Vec3::Y, Vec3::Z]
}

// --- Scene 1: Precision Mechanical Gearbox Assembly (+ Fasteners & Spring) ---

fn build_mechanical_scene(
    r: &OperatorRegistry,
    angle_rad: f64,
) -> (Document, History, ObjectId, ObjectId) {
    let mut h = History::new();
    let mut doc = Document::new();
    kreate::startup::starting_scene(&mut doc);
    let cube = doc
        .objects()
        .find(|(_, o)| o.mesh().is_some())
        .map(|(id, _)| id);
    if let Some(cube) = cube {
        doc.remove_object(cube);
    }
    doc.design.length_unit = kreate_reflect::LengthUnit::Millimetres;

    // Anodized dark aluminium baseplate: 200 x 124 x 10 mm
    let plate_mesh = {
        let mut m = kreate_mesh::primitives::cube(2.0);
        for p in m.positions_mut() {
            *p = Vec3::new(p.x * 0.100, p.y * 0.062, p.z * 0.005);
        }
        m
    };
    let plate = doc.add_mesh_object("Baseplate 200x124", plate_mesh);
    doc.object_mut(plate).unwrap().transform.translation = DVec3::new(0.032, 0.0, -0.005);
    assign_mat(
        &mut doc,
        plate,
        physical_mat("anodized_aluminum_black", "Anodized Black Aluminium"),
    );

    // Meshed Helical Gear Pair: module index 6 (2 mm), z1 = 36, z2 = 24
    // Centre distance = 2 * (36 + 24) / 2 = 60 mm
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_gear",
        &[
            ("module", V::Enum(6)),
            ("teeth", V::Int(36)),
            ("mate_teeth", V::Int(24)),
            ("width", V::Float(0.014)),
            ("bore", V::Float(0.012)),
            ("helix", V::Float(0.28)),
        ],
    );

    let gear_main = doc
        .objects()
        .find(|(_, o)| o.name.contains("z36"))
        .map(|(id, _)| id)
        .expect("main gear");
    let gear_pinion = doc
        .objects()
        .find(|(_, o)| o.name.contains("z24"))
        .map(|(id, _)| id)
        .expect("pinion gear");

    doc.object_mut(gear_main).unwrap().transform.translation.z = 0.024;
    doc.object_mut(gear_main).unwrap().transform.rotation = DQuat::from_rotation_z(angle_rad);
    let pinion_pos = doc.object(gear_pinion).unwrap().transform.translation;
    let pinion_base_rot = doc.object(gear_pinion).unwrap().transform.rotation;
    doc.object_mut(gear_pinion).unwrap().transform.translation.z = 0.024;
    doc.object_mut(gear_pinion).unwrap().transform.rotation =
        DQuat::from_rotation_z(-angle_rad * (36.0 / 24.0)) * pinion_base_rot;

    assign_mat(&mut doc, gear_main, physical_mat("brass", "Naval Brass"));
    assign_mat(
        &mut doc,
        gear_pinion,
        physical_mat("brushed_steel", "Hardened Brushed Steel"),
    );

    // 4 corner ISO 4762 M6 stainless steel socket head cap screws seated flush on the baseplate
    let bolt_mat = doc.add_material(physical_mat("stainless_steel", "Stainless Steel"));
    for (bx, by) in [
        (-0.056, -0.048),
        (0.120, -0.048),
        (-0.056, 0.048),
        (0.120, 0.048),
    ] {
        run_op(
            r,
            &mut h,
            &mut doc,
            Mode::Object,
            "object.add_fastener",
            &[
                ("kind", V::Enum(0)), // ISO 4762 cap screw
                ("size", V::Enum(5)), // M6
                ("length", V::Float(0.010)),
                ("thread", V::Bool(true)),
                ("at_cursor", V::Bool(false)),
                ("location", V::Vec3([bx, by, 0.0])),
            ],
        );
        if let Some(bid) = doc.selection.active {
            if let Some(mid) = doc.object(bid).and_then(|o| o.mesh()) {
                doc.set_mesh_slot(mid, 0, Some(bolt_mat));
            }
        }
    }

    // Shafts & Bearings at x=0 and x=pinion_pos.x
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_shaft",
        &[
            ("diameter", V::Float(0.012)),
            ("length", V::Float(0.082)),
            ("keyway", V::Bool(true)),
            ("with_key", V::Bool(true)),
            ("key_length", V::Float(0.024)),
            ("at_cursor", V::Bool(false)),
            ("location", V::Vec3([0.0, 0.0, -0.008])),
        ],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_bearing",
        &[
            ("size", V::Enum(4)), // 6001 (12x28x8)
            ("shields", V::Enum(2)),
            ("at_cursor", V::Bool(false)),
            ("location", V::Vec3([0.0, 0.0, 0.002])),
        ],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_shaft",
        &[
            ("diameter", V::Float(0.010)),
            ("length", V::Float(0.068)),
            ("keyway", V::Bool(true)),
            ("with_key", V::Bool(true)),
            ("key_length", V::Float(0.020)),
            ("at_cursor", V::Bool(false)),
            ("location", V::Vec3([pinion_pos.x, pinion_pos.y, -0.008])),
        ],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_bearing",
        &[
            ("size", V::Enum(3)), // 6000 (10x26x8)
            ("shields", V::Enum(2)),
            ("at_cursor", V::Bool(false)),
            ("location", V::Vec3([pinion_pos.x, pinion_pos.y, 0.002])),
        ],
    );
    // Tensioner coil spring mounted beside the pinion
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_spring",
        &[
            ("kind", V::Enum(0)),
            ("wire", V::Float(0.0024)),
            ("diameter", V::Float(0.016)),
            ("coils", V::Float(7.0)),
            ("length", V::Float(0.036)),
            ("at_cursor", V::Bool(false)),
            ("location", V::Vec3([0.104, 0.024, 0.0])),
        ],
    );
    if let Some(sid) = doc.selection.active {
        assign_mat(
            &mut doc,
            sid,
            physical_mat("copper", "Phosphor Bronze Spring"),
        );
    }

    let chrome = doc.add_material(physical_mat("chrome", "Polished Chrome Steel"));
    let shaft_ids: Vec<ObjectId> = doc
        .objects()
        .filter(|(id, o)| {
            *id != plate
                && *id != gear_main
                && *id != gear_pinion
                && o.mesh().is_some()
                && doc.material_at(*id, 0).is_none()
        })
        .map(|(id, _)| id)
        .collect();
    for id in shaft_ids {
        if let Some(mid) = doc.object(id).and_then(|o| o.mesh()) {
            doc.set_mesh_slot(mid, 0, Some(chrome));
        }
    }

    // Group mechanical parts into a named Outliner collection
    let col = doc.add_collection(Collection {
        name: "Gearbox Assembly".into(),
        objects: Vec::new(),
        hide: false,
    });
    let mech_ids: Vec<ObjectId> = doc
        .objects()
        .filter(|(_, o)| o.mesh().is_some())
        .map(|(id, _)| id)
        .collect();
    for id in mech_ids {
        doc.move_to_collection(id, Some(col));
    }

    let main_name = doc.object(gear_main).unwrap().name.clone();
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.select",
        &[("name", V::Text(main_name)), ("extend", V::Bool(false))],
    );
    doc.playback.fps = 24.0;
    doc.playback.start = 1;
    doc.playback.end = 120;

    (doc, h, gear_main, gear_pinion)
}

// --- Scene 2: Path-Traced PBR Still Life & Procedural Shader Nodes -----------

fn build_rendered_scene(r: &OperatorRegistry) -> (Document, History, ObjectId) {
    use kreate_scene::feature::AXIS_Y;

    let mut h = History::new();
    let mut doc = Document::new();
    doc.design.length_unit = kreate_reflect::LengthUnit::Millimetres;

    // Procedural Walnut Wood Studio Tabletop (full shader graph wood grain!)
    let mut table_mesh = kreate_mesh::primitives::cube(1.0);
    for p in table_mesh.positions_mut() {
        *p = Vec3::new(p.x * 2.8, p.y * 2.8, (p.z - 1.0) * 0.025);
    }
    let table = doc.add_mesh_object("Walnut Studio Table", table_mesh);
    assign_mat(&mut doc, table, physical_mat("walnut", "American Walnut"));

    // Smoothly curved Revolved Glazed Ceramic Vase
    run_op(r, &mut h, &mut doc, Mode::Object, "sketch.new", &[]);
    let sketch = kreate_ops::ops::sketch_draw::active_sketch(&doc).unwrap();
    let mut profile_pts = vec![0.0, 0.0];
    for step in 0..=28 {
        let t = step as f64 / 28.0;
        let y = t * 0.195;
        let belly = (t * std::f64::consts::PI).sin().powf(0.85) * 0.030;
        let neck = (-((t - 0.80).powi(2)) / 0.016).exp() * -0.020;
        let lip = ((t - 0.87).max(0.0) / 0.13).powi(2) * 0.009;
        let rad = 0.034 + belly + neck + lip;
        profile_pts.push(rad);
        profile_pts.push(y);
    }
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Sketch,
        "sketch.line",
        &[("points", V::Floats(profile_pts))],
    );
    let shape = kreate::sketching::revolve_shape([AXIS_Y; 2]);
    let seeds = kreate_scene::feature::shape_profile_seeds(&doc, sketch, &shape);
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Sketch,
        "feature.revolve",
        &[
            ("seeds", V::Floats(seeds[0].to_vec())),
            ("about", V::Enum(2)),
        ],
    );
    doc.object_mut(sketch).unwrap().visible = false;
    let vase = doc
        .objects()
        .find(|(_, o)| !o.features.is_empty())
        .map(|(id, _)| id)
        .expect("revolved vase");
    doc.object_mut(vase).unwrap().name = "Glazed Ceramic Vase".into();
    doc.object_mut(vase).unwrap().transform.rotation =
        DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
    doc.object_mut(vase).unwrap().transform.translation = DVec3::new(-0.055, 0.025, 0.0);

    // Rich Procedural Glazed Teal Ceramic with multi-node Shader Graph!
    let mut vase_mat = physical_mat("marble_white", "Teal Ceramic Glaze");
    vase_mat.base_color = Srgb::new(0.04, 0.36, 0.48).as_reflectance();
    vase_mat.metallic = 0.04;
    vase_mat.roughness = 0.14;
    vase_mat.layers = kreate_scene::shader::SurfaceLayers {
        coat: 0.95,
        coat_roughness: 0.04,
        ..Default::default()
    };
    if let Some(ref mut g) = vase_mat.graph {
        // Tint ALL ColorRamp stops to rich deep ocean-teal ceramic glaze tones
        let palette = [
            Srgb::new(0.015, 0.16, 0.26).as_reflectance(),
            Srgb::new(0.03, 0.32, 0.44).as_reflectance(),
            Srgb::new(0.05, 0.44, 0.56).as_reflectance(),
            Srgb::new(0.11, 0.58, 0.68).as_reflectance(),
        ];
        for node in &mut g.nodes {
            if let kreate_scene::shader::NodeKind::ColorRamp { stops, count, .. } = &mut node.kind {
                let n = (*count as usize).min(stops.len());
                for (i, stop) in stops.iter_mut().take(n).enumerate() {
                    stop.1 = palette[i.min(palette.len() - 1)];
                }
            }
            if let kreate_scene::shader::NodeKind::Surface {
                ref mut roughness,
                ref mut coat,
                ref mut coat_roughness,
                ..
            } = node.kind
            {
                *roughness = 0.14;
                *coat = 0.95;
                *coat_roughness = 0.04;
            }
        }
    }
    let vase_mid = doc.add_material(vase_mat);
    if let Some(mid) = doc.object(vase).and_then(|o| o.mesh()) {
        doc.set_mesh_slot(mid, 0, Some(vase_mid));
    }
    doc.object_mut(vase).unwrap().material_overrides = vec![Some(vase_mid)];

    // Ivory Porcelain Mug (smooth cylinder + torus handle)
    let mut mug_body = kreate_mesh::primitives::cylinder(0.038, 0.084, 64);
    for p in mug_body.positions_mut() {
        p.z += 0.042;
    }
    smooth_shade(&mut mug_body);
    let mug = doc.add_mesh_object("Porcelain Mug", mug_body);
    doc.object_mut(mug).unwrap().transform.translation = DVec3::new(0.048, -0.015, 0.0);
    let porcelain = physical_mat("ceramic_white", "Ivory Porcelain");
    assign_mat(&mut doc, mug, porcelain.clone());

    let mut handle_mesh = kreate_mesh::primitives::torus(0.024, 0.0065, 36, 20);
    smooth_shade(&mut handle_mesh);
    let handle = doc.add_mesh_object("Mug Handle", handle_mesh);
    doc.object_mut(handle).unwrap().transform.translation = DVec3::new(0.084, -0.015, 0.042);
    doc.object_mut(handle).unwrap().transform.rotation =
        DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
    assign_mat(&mut doc, handle, porcelain);

    // Refractive Clear Optical Glass Sphere
    let mut glass_mesh = kreate_mesh::primitives::uv_sphere(0.032, 64, 48);
    smooth_shade(&mut glass_mesh);
    let glass = doc.add_mesh_object("Crystal Glass Orb", glass_mesh);
    doc.object_mut(glass).unwrap().transform.translation = DVec3::new(-0.018, -0.048, 0.032);
    assign_mat(
        &mut doc,
        glass,
        physical_mat("glass_clear", "Optical Crystal"),
    );

    // Polished Gold Torus Accent resting on the table
    let mut ring_mesh = kreate_mesh::primitives::torus(0.032, 0.009, 64, 32);
    smooth_shade(&mut ring_mesh);
    let ring = doc.add_mesh_object("Polished Gold Ring", ring_mesh);
    doc.object_mut(ring).unwrap().transform.translation = DVec3::new(0.042, 0.056, 0.009);
    assign_mat(&mut doc, ring, physical_mat("gold", "24K Brushed Gold"));

    // Warm Key Sun Light for sculpted studio shadows & clearcoat highlights
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.add_light",
        &[("kind", V::Enum(1))], // Sun
    );
    let sun = doc.selection.active.unwrap();
    doc.object_mut(sun).unwrap().name = "Key Studio Sun".into();
    doc.object_mut(sun).unwrap().transform.rotation =
        DQuat::from_rotation_z(-0.72) * DQuat::from_rotation_x(0.84);
    if let ObjectData::Light(lid) = doc.object(sun).unwrap().data {
        let l = doc.light_mut(lid).unwrap();
        l.intensity = 2.6;
        l.color = Srgb::new(1.0, 0.94, 0.86).as_reflectance();
    }

    let world = doc.add_world(kreate_scene::World {
        name: "Dark Studio".into(),
        linkage: kreate_scene::document::Linkage::Local,
        uid: kreate_scene::Uid::NONE,
        background: kreate_scene::Background::Flat(Srgb::new(0.08, 0.10, 0.14).as_reflectance()),
        strength: 0.55,
        rotation: 0.4,
    });
    doc.set_active_world(Some(world));

    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.select",
        &[
            ("name", V::Text("Glazed Ceramic Vase".into())),
            ("extend", V::Bool(false)),
        ],
    );
    (doc, h, vase)
}

// --- Scene 3: Hard-Surface Aerospace Sensor Housing (Edit Mode + UV) ---------

fn build_edit_mode_scene(r: &OperatorRegistry) -> (Document, History, DVec3) {
    let mut h = History::new();
    let mut doc = Document::new();
    kreate::startup::starting_scene(&mut doc);
    let old_cube = doc
        .objects()
        .find(|(_, o)| o.mesh().is_some())
        .map(|(id, _)| id);
    if let Some(old_cube) = old_cube {
        doc.remove_object(old_cube);
    }
    doc.design.length_unit = kreate_reflect::LengthUnit::Millimetres;

    // Multi-tiered Aerospace Telemetry Module (220 x 170 x 110 mm)
    let mut base_mesh = kreate_mesh::primitives::cube(2.0);
    for p in base_mesh.positions_mut() {
        *p = Vec3::new(p.x * 0.11, p.y * 0.085, (p.z + 1.0) * 0.055);
    }
    let body = doc.add_mesh_object("Telemetry Housing", base_mesh);
    doc.selection.clear();
    doc.selection.add(body);
    doc.selection.active = Some(body);

    // Bevel the outer chassis corners first for a sleek machined profile!
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.select",
        &[("action", V::Enum(0))],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.bevel",
        &[("width", V::Float(0.012)), ("segments", V::Int(1))],
    );
    // Subdivide to create clean modular panel grid
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.select",
        &[("action", V::Enum(0))],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.subdivide",
        &[("cuts", V::Int(2))],
    );

    // Select top horizontal panel faces (+Z) for recessed inset & extruded sensor deck
    if let Some(mid) = doc.object(body).and_then(|o| o.mesh()) {
        let mut m = doc.mesh(mid).unwrap().clone();
        let mut sel_face = vec![false; m.num_faces() as usize];
        for f in 0..m.num_faces() {
            let verts = m.face_verts(f);
            let avg_z: f32 = verts
                .iter()
                .map(|&v| m.positions()[v as usize].z)
                .sum::<f32>()
                / verts.len() as f32;
            let avg_x: f32 = verts
                .iter()
                .map(|&v| m.positions()[v as usize].x)
                .sum::<f32>()
                / verts.len() as f32;
            if avg_z > 0.106 && avg_x.abs() < 0.085 {
                sel_face[f as usize] = true;
            }
        }
        m.attributes_mut().insert(
            kreate_mesh::attribute::names::SELECT_FACE,
            kreate_mesh::attribute::Domain::Face,
            kreate_mesh::attribute::AttrData::Bool(Arc::new(sel_face)),
        );
        *doc.mesh_mut(mid).unwrap() = m;
    }

    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.inset",
        &[
            ("thickness", V::Float(0.005)),
            ("individual", V::Bool(true)),
        ],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.extrude_region",
        &[("offset", V::Float(0.014))],
    );
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::EditMesh,
        "mesh.inset",
        &[
            ("thickness", V::Float(0.003)),
            ("individual", V::Bool(true)),
        ],
    );
    run_op(r, &mut h, &mut doc, Mode::EditMesh, "uv.smart_project", &[]);

    // Procedural high-contrast UV test grid texture
    let mut uv_grid =
        kreate_scene::Image::new("uv_checker.png", 256, 256, kreate_scene::PixelFormat::Rgba8);
    for y in 0..256u32 {
        for x in 0..256u32 {
            let even = ((x / 32) + (y / 32)) % 2 == 0;
            let border = (x % 32 == 0) || (y % 32 == 0);
            let sub = (x % 8 == 0) || (y % 8 == 0);
            let c = if border {
                [108u8, 138, 178, 255]
            } else if sub {
                [64, 74, 88, 255]
            } else if even {
                [56, 63, 74, 255]
            } else {
                [42, 47, 56, 255]
            };
            let tile = kreate_scene::TILE;
            let t = uv_grid.tile_mut(x / tile, y / tile).unwrap();
            let at = (((y % tile) * tile + (x % tile)) * 4) as usize;
            t.bytes_mut()[at..at + 4].copy_from_slice(&c);
        }
    }
    let grid_img = doc.add_image(uv_grid);

    assign_mat(
        &mut doc,
        body,
        Material {
            name: "Machined Titanium".into(),
            base_color: Srgb::new(0.76, 0.80, 0.86).as_reflectance(),
            base_color_image: Some(grid_img),
            metallic: 0.72,
            roughness: 0.30,
            ..Default::default()
        },
    );

    (doc, h, DVec3::new(0.0, 0.0, 0.124))
}

// --- Scene 5: Parametric 2D Sketch + Extruded Solid + Feature Edit -----------

fn build_sketch_cad_scene(
    r: &OperatorRegistry,
    width_m: f64,
    extrude_m: f64,
) -> (Document, History, ObjectId, Option<ObjectId>) {
    let mut h = History::new();
    let mut doc = Document::new();
    kreate::startup::starting_scene(&mut doc);
    let cube = doc
        .objects()
        .find(|(_, o)| o.mesh().is_some())
        .map(|(id, _)| id);
    if let Some(cube) = cube {
        doc.remove_object(cube);
    }
    doc.design.length_unit = kreate_reflect::LengthUnit::Millimetres;

    run_op(r, &mut h, &mut doc, Mode::Object, "sketch.new", &[]);
    let sketch = kreate_ops::ops::sketch_draw::active_sketch(&doc).unwrap();
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Sketch,
        "sketch.rectangle",
        &[
            ("a", V::Vec3([0.0, 0.0, 0.0])),
            ("b", V::Vec3([0.060, 0.036, 0.0])),
            ("join", V::Int(1)),
        ],
    );
    for (pts, val) in [(vec![0u32, 1], width_m), (vec![1u32, 2], 0.036)] {
        run_op(
            r,
            &mut h,
            &mut doc,
            Mode::Sketch,
            "sketch.constrain",
            &[
                ("kind", V::Enum(0)),
                ("points", V::Ints(pts)),
                ("value", V::Float(val)),
            ],
        );
    }
    // Two mounting holes that track cleanly inside the bracket
    for cx in [0.016, width_m - 0.016] {
        run_op(
            r,
            &mut h,
            &mut doc,
            Mode::Sketch,
            "sketch.circle",
            &[
                ("centre", V::Vec3([cx, 0.018, 0.0])),
                ("radius", V::Float(0.006)),
            ],
        );
    }
    run_op(
        r,
        &mut h,
        &mut doc,
        Mode::Sketch,
        "sketch.constrain",
        &[
            ("kind", V::Enum(0)),
            ("points", V::Ints(vec![4, 5])),
            ("value", V::Float(0.006)),
        ],
    );

    let mut body_out = None;
    if extrude_m > 0.0005 {
        run_op(
            r,
            &mut h,
            &mut doc,
            Mode::Sketch,
            "feature.extrude",
            &[
                ("seeds", V::Floats(vec![0.003, 0.003])),
                ("distance", V::Float(extrude_m)),
            ],
        );
        let body = doc
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .map(|(id, _)| id);
        if let Some(body) = body {
            doc.object_mut(body).unwrap().name = "Mounting Bracket".into();
            let mat = doc.add_material(physical_mat(
                "anodized_aluminum_blue",
                "Anodized Aerospace Aluminium",
            ));
            if let Some(mid) = doc.object(body).and_then(|o| o.mesh()) {
                doc.set_mesh_slot(mid, 0, Some(mat));
            }
            doc.object_mut(body).unwrap().material_overrides = vec![Some(mat)];
            body_out = Some(body);
        }
    }

    doc.selection.clear();
    doc.selection.add(sketch);
    doc.selection.active = Some(sketch);
    (doc, h, sketch, body_out)
}

// --- Scenes written as a script ----------------------------------------------

/// A document made by lines of script, as the console makes one.
struct Written {
    r: OperatorRegistry,
    doc: Document,
    h: History,
}

impl Written {
    fn new() -> Self {
        let mut r = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut r);
        Self {
            r,
            doc: Document::new(),
            h: History::new(),
        }
    }

    fn run(&mut self, mode: Mode, lines: &str) {
        let lines = lines.lines().map(str::trim);
        for line in lines.filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let apart = kreate_ops::script::take_apart(&self.r, line)
                .unwrap_or_else(|e| panic!("{line}: {e}"));
            let ctx = Context { mode };
            // A line that names its object acts on that one, as in the app.
            let named = kreate_ops::script::objects_called(&self.doc, &apart.objects);
            if let Some(last) = named.unwrap_or_default().last() {
                self.choose(*last);
            }
            self.h
                .run_line(&self.r, &mut self.doc, None, &ctx, &apart)
                .unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }

    fn called(&self, name: &str) -> ObjectId {
        let mut all = self.doc.objects();
        all.find(|(_, o)| o.name == name)
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("no object called {name}"))
    }

    fn choose(&mut self, id: ObjectId) {
        self.doc.selection.clear();
        self.doc.selection.add(id);
        self.doc.selection.active = Some(id);
    }

    /// The skeleton of the person called `name`.
    fn skeleton_of(&self, name: &str) -> ObjectId {
        let skin = self.doc.object(self.called(name)).and_then(|o| o.skin);
        skin.and_then(|uid| self.doc.object_by_uid(uid))
            .expect("a person with a skeleton")
    }

    /// Goes to a frame, as the timeline does.
    fn go_to(&mut self, frame: f64) {
        self.doc.playback.frame = frame;
        kreate::evaluate::pose(&mut self.doc, frame);
        kreate::evaluate::settle(&mut self.doc);
    }
}

/// Three Scanned Persons, each with a hairstyle, the middle one chosen.
fn build_people_scene() -> Written {
    let mut w = Written::new();
    for (name, person, hair) in [
        (
            "Walter",
            "gender=1, age=66, individual=7, european=1, asian=0, african=0, face_age=0.6, \
             beard=0.35, skin_color=(0.52, 0.32, 0.24), hair_color=(0.5, 0.48, 0.45), \
             location=(-0.46, 0.22, 0), rotation=(0, 0, 0.2)",
            "style=\"short\"",
        ),
        (
            "Amara",
            "gender=0, age=31, individual=2, african=1, asian=0, european=0, \
             skin_color=(0.12, 0.055, 0.032), lip_color=(0.2, 0.06, 0.05), \
             hair_color=(0.012, 0.009, 0.007), location=(0.46, 0.22, 0), rotation=(0, 0, -0.1)",
            "style=\"curly\"",
        ),
        (
            "Jina",
            "gender=0, age=28, individual=1, asian=1, european=0, african=0, \
             skin_color=(0.6, 0.39, 0.29), hair_color=(0.05, 0.022, 0.012), mouth_corners=0.3",
            "style=\"long\"",
        ),
    ] {
        w.run(
            Mode::Object,
            &format!(
                "kreate.ops.object.add_human(name=\"{name}\", model=\"scanned\", {person})
                 kreate.ops.object.add_hairstyle(object=\"{name}\", {hair})"
            ),
        );
    }
    w
}

/// A person walking on the spot, 24 frames a round, keyed at every eighth of
/// one. The keys repeat; the hair is baked over three rounds, the last of
/// which is the one shown.
fn build_walk_scene() -> Written {
    let mut w = Written::new();
    w.run(
        Mode::Object,
        "kreate.ops.object.add_human(name=\"Jina\", model=\"scanned\", skeleton=True, \
         gender=0, age=28, individual=1, asian=1, european=0, african=0, \
         skin_color=(0.6, 0.39, 0.29), hair_color=(0.05, 0.022, 0.012))
         kreate.ops.object.add_hairstyle(object=\"Jina\", style=\"bob\")",
    );
    w.doc.playback.fps = 24.0;
    let skeleton = w.skeleton_of("Jina");
    w.choose(skeleton);
    let (foot, thigh, shin) = {
        let (_, bones) = w.doc.armature_of(skeleton).expect("an armature");
        let bone = |name: &str| &bones.bones[bones.bone_index(name).expect("a bone")];
        let foot = bone("Foot.L");
        (
            (foot.tail - foot.head).normalize(),
            bone("Thigh.L").length(),
            bone("Shin.L").length(),
        )
    };
    // The left leg over a round from where its heel comes down, in degrees:
    // the hip bent, the knee bent, the foot's toes up. The right leg is half
    // a round behind.
    const HIP: [f64; 8] = [27.0, 21.0, 7.0, -7.0, -14.0, -2.0, 19.0, 30.0];
    const KNEE: [f64; 8] = [4.0, 17.0, 9.0, 5.0, 14.0, 44.0, 58.0, 26.0];
    const TOES: [f64; 8] = [18.0, 0.0, 0.0, 0.0, -24.0, -52.0, -24.0, 6.0];
    let ahead = |degrees: f64| {
        let (s, c) = degrees.to_radians().sin_cos();
        DVec3::new(0.0, -s, -c)
    };
    for step in 0..=8usize {
        let at = |of: &[f64; 8], behind: usize| of[(step + behind) % 8];
        // As low as the longer leg lets the hips be.
        let reach = [0, 4].map(|behind| {
            let hip = at(&HIP, behind);
            let knee = hip - at(&KNEE, behind);
            thigh * hip.to_radians().cos() + shin * knee.to_radians().cos()
        });
        let low = thigh + shin - reach[0].max(reach[1]);
        let turn = (step as f64 / 8.0 * std::f64::consts::TAU).cos();
        let mut lines = vec![
            format!(
                "kreate.ops.pose.set_bone(bone=\"Hips\", location=(0, {}, 0), rotation=(0, {}deg, 0))",
                -low,
                5.0 * turn
            ),
            format!(
                "kreate.ops.pose.set_bone(bone=\"Chest\", rotation=(0, {}deg, 0))",
                -9.0 * turn
            ),
            format!(
                "kreate.ops.pose.set_bone(bone=\"Neck\", rotation=(0, {}deg, 0))",
                4.0 * turn
            ),
        ];
        let mut point = |bone: &str, side: &str, way: DVec3| {
            lines.push(format!(
                "kreate.ops.pose.point_at(bone=\"{bone}.{side}\", direction=({}, {}, {}))",
                way.x, way.y, way.z
            ));
        };
        for (side, x, behind) in [("L", 1.0, 0usize), ("R", -1.0, 4)] {
            let hip = at(&HIP, behind);
            let knee = at(&KNEE, behind);
            point("Thigh", side, ahead(hip) + DVec3::X * 0.03 * x);
            point("Shin", side, ahead(hip - knee));
            let toes = DQuat::from_rotation_x(-at(&TOES, behind).to_radians());
            point("Foot", side, toes * DVec3::new(foot.x * x, foot.y, foot.z));
            // The arm goes with the other leg.
            let swing = -22.0 * turn * x;
            point("UpperArm", side, ahead(swing - 3.0) + DVec3::X * 0.2 * x);
            point("ForeArm", side, ahead(swing + 20.0) + DVec3::X * 0.05 * x);
            point("Hand", side, ahead(swing + 24.0));
        }
        let frame = 1 + 3 * step;
        lines.push(format!(
            "kreate.ops.anim.keyframe_insert(frame={frame}, what=\"rotation\", \
             bones=\"Hips, Chest, Neck, UpperArm*, ForeArm*, Hand.*, Thigh*, Shin*, Foot*\")"
        ));
        lines.push(format!(
            "kreate.ops.anim.keyframe_insert(frame={frame}, what=\"location\", bones=\"Hips\")"
        ));
        w.run(Mode::Pose, &lines.join("\n"));
    }
    w.run(
        Mode::Pose,
        "kreate.ops.anim.keys_select_all(action=\"select\")
         kreate.ops.anim.keys_extrapolation(extrapolation=\"cyclic\")
         kreate.ops.anim.keys_select_all(action=\"deselect\")
         kreate.ops.physics.world_set(frame_start=1, frame_end=72)",
    );
    w.go_to(1.0);
    w.run(Mode::Object, "kreate.ops.physics.bake(only=\"particles\")");
    w.doc.playback.start = 1;
    w.doc.playback.end = 72;
    let rig = w.doc.object_mut(skeleton).expect("the skeleton");
    rig.pose.entry("ForeArm.L").selected = true;
    rig.pose.active = Some("ForeArm.L".into());
    w.choose(skeleton);
    w
}

/// The walk as an animator has it: a voice under its keys, shapes on its bones
/// and colours to their groups, poses kept by name, and a part of it to play.
/// With the scene, its sounds as the timeline draws them.
fn build_animator_scene() -> (Written, Vec<kreate_ui::timeline::TimelineSound>) {
    // Four words of a kind: a tone that comes and goes.
    let rate = 16_000u32;
    let count = rate * 5 / 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + count * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend([16, 0, 0, 0, 1, 0, 1, 0]);
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend([2, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend((count * 2).to_le_bytes());
    for i in 0..count {
        let t = f64::from(i) / f64::from(rate);
        let word = (t * 1.7 * std::f64::consts::PI).sin().abs().powi(3);
        let shake = 0.7 + 0.3 * (t * 23.0).sin();
        let wave = (t * 180.0 * std::f64::consts::TAU).sin() * word * shake;
        wav.extend(((wave * 26_000.0) as i16).to_le_bytes());
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/animator-window");
    std::fs::create_dir_all(&dir).unwrap();
    let voice = dir.join("Voice.wav");
    std::fs::write(&voice, wav).unwrap();

    let mut w = build_walk_scene();
    let skeleton = w.skeleton_of("Jina");
    let voice = voice.to_string_lossy().replace('\\', "/");
    w.run(
        Mode::Pose,
        &format!(
            "kreate.ops.sound.add(path=\"{voice}\", frame=5)
             kreate.ops.armature.bone_shape(bones=\"Hips\", shape=\"arrows\", size=4)
             kreate.ops.armature.bone_shape(bones=\"Chest, Neck\", shape=\"circle\", size=1.6)
             kreate.ops.armature.bone_shape(bones=\"Hand.*\", shape=\"cube\", size=1.2)
             kreate.ops.armature.bone_shape(bones=\"Foot.*\", shape=\"square\", size=1.4)
             kreate.ops.armature.group_add(name=\"Spine\", bones=\"Hips, Chest, Neck\")
             kreate.ops.armature.group_add(name=\"Left\", bones=\"*.L\")
             kreate.ops.armature.group_add(name=\"Right\", bones=\"*.R\")
             kreate.ops.pose.library_add(name=\"Contact\")
             kreate.ops.pose.library_add(name=\"Passing\")
             kreate.ops.scene.set_preview_range(on=True, start=13, end=60)"
        ),
    );
    let rig = w.doc.object_mut(skeleton).expect("the skeleton");
    rig.pose.entry("ForeArm.L").selected = true;
    rig.pose.active = Some("ForeArm.L".into());
    w.choose(skeleton);
    let mut sounds = kreate::sounds::Sounds::default();
    let mut heard = sounds.follow(&w.doc, &mut Vec::new());
    while sounds.reading() {
        std::thread::yield_now();
        heard = sounds.follow(&w.doc, &mut Vec::new());
    }
    (w, heard)
}

/// Long hair in a gusty wind, baked.
fn build_wind_scene() -> Written {
    let mut w = Written::new();
    w.run(
        Mode::Object,
        "kreate.ops.object.add_human(name=\"Jina\", model=\"scanned\", \
         gender=0, age=28, individual=1, asian=1, european=0, african=0, \
         skin_color=(0.6, 0.39, 0.29), hair_color=(0.05, 0.022, 0.012))
         kreate.ops.object.add_hairstyle(object=\"Jina\", style=\"long\")",
    );
    w.doc.playback.fps = 24.0;
    w.run(
        Mode::Object,
        "kreate.ops.physics.world_set(wind=(5, 1.5, 0), gusts=0.7, frame_start=1, frame_end=96)
         kreate.ops.physics.bake(only=\"particles\")",
    );
    w.doc.playback.start = 1;
    w.doc.playback.end = 96;
    let person = w.called("Jina");
    w.choose(person);
    w
}

/// The house, its roof the one described, and chosen.
fn build_villa_scene(roof: &str) -> Written {
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/villa.py"));
    if !roof.is_empty() {
        let line = format!("kreate.ops.object.add_roof({roof})");
        let line = V::Text(line);
        let id = w.called("Roof");
        w.choose(id);
        run_op(
            &w.r,
            &mut w.h,
            &mut w.doc,
            Mode::Object,
            "object.arch_set",
            &[("call", line)],
        );
    }
    let roof = w.called("Roof");
    w.choose(roof);
    w
}

#[test]
#[ignore]
fn generate_screenshots_and_frames() {
    generate_screenshots();
    generate_sculpt();
    generate_pose();
    generate_people();
    generate_architecture();
    generate_hair();
    generate_designs();
    generate_plans();
    generate_reference();
    generate_gif_frames();
    generate_written_gif_frames();
    generate_design_gif_frames();
}

fn shots_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../screenshots")
}

#[test]
#[ignore]
fn generate_screenshots() {
    let shots_dir = shots_dir();

    // =========================================================================
    // 1. The Full-HD (1920 x 1080) pictures of parts and of the workspaces
    // =========================================================================
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let r = {
        let mut reg = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut reg);
        reg
    };

    // 01-mechanical.png — Precision Helical Gearbox Assembly (Studio Material Preview)
    {
        let (doc, h, gear_main, _) = build_mechanical_scene(&r, 0.14);
        let pivot = doc.world_transform(gear_main).translation;
        let rot = DQuat::from_rotation_z(-0.56) * DQuat::from_rotation_x(1.06);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Object,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.032, 0.0, 0.020),
                radius: 0.082,
                rotation: rot,
                ortho: false,
                title: "*gearbox_assembly.kreate",
                through: None,
                scroll: 0.0,
            },
            &shots_dir.join("01-mechanical.png"),
            |state| {
                state.tools.transform_gizmo = 1;
                state.gizmo_target = Some((pivot, world_basis()));
            },
        );
    }

    // 02-rendered.png — Path-Traced PBR Rendering + Live Shader Node Graph + Material Orb
    {
        let (doc, h, _) = build_rendered_scene(&r);
        let rot = DQuat::from_rotation_z(-0.36) * DQuat::from_rotation_x(1.18);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Object,
                edit_mode: false,
                shading: ShadingMode::Rendered,
                path_trace: true,
                samples: 512,
                studio_preset: Some(StudioPreset::GreyRoom),
                centre: DVec3::new(-0.005, 0.005, 0.082),
                radius: 0.128,
                rotation: rot,
                ortho: false,
                title: "studio_ceramics.kreate",
                through: None,
                scroll: 0.0,
            },
            &shots_dir.join("02-rendered.png"),
            |state| {
                state.open_workspace("Shading"); // Shading workspace (Viewport + Shader Graph + Properties)
                let areas: Vec<_> = state.screen().areas().iter().map(|(a, _)| *a).collect();
                for area in areas {
                    state.set_properties_tab(area, kreate::shell::PropertiesTab::Material);
                }
            },
        );
    }

    // 03-ai-assistant.png — Built-in Multi-Provider AI Chat (EXAONE / Claude / Gemini / ChatGPT / Ollama)
    {
        let (doc, h, _, _) = build_mechanical_scene(&r, 0.24);
        let rot = DQuat::from_rotation_z(-0.52) * DQuat::from_rotation_x(1.04);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Object,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.032, 0.0, 0.020),
                radius: 0.086,
                rotation: rot,
                ortho: false,
                title: "*gearbox_ai_session.kreate",
                through: None,
                scroll: 0.0,
            },
            &shots_dir.join("03-ai-assistant.png"),
            |state| {
                use kreate_ui::chat::{ChatAccount, ChatMessage, ChatRole};
                state.open_workspace("Scripting"); // Scripting workspace: Viewport + AI Chat + Live Script Console
                state.chat_provider = 3; // EXAONE (alongside Claude, Gemini, ChatGPT, Ollama)
                state.chat_leaves = false;
                state.chat_models = vec![
                    "exaone-4.0-32b".into(),
                    "exaone-4.0-1.2b".into(),
                    "exaone-deep-32b".into(),
                ];
                state.chat_model = 0;
                state.chat_account = ChatAccount::SignedIn {
                    email: "API key ••••9f4a".into(),
                    detail: "LG AI Research · EXAONE".into(),
                };
                state.chat_key_tails = Some(vec![
                    Some("4c8e".into()),
                    Some("a12b".into()),
                    None,
                    Some("9f4a".into()),
                ]);
                state.chat_log = vec![
                    ChatMessage {
                        role: ChatRole::User,
                        text: "Build a 3:2 helical gear reducer on an anodized black baseplate with M6 corner cap screws, keyed shafts, ball bearings, and a brass main gear.".into(),
                    },
                    ChatMessage {
                        role: ChatRole::Tool,
                        text: "object.add_gear(module=2mm, teeth=36, mate_teeth=24, helix=0.28)".into(),
                    },
                    ChatMessage {
                        role: ChatRole::Tool,
                        text: "object.add_shaft(diameter=12mm, keyway=true) × 2".into(),
                    },
                    ChatMessage {
                        role: ChatRole::Tool,
                        text: "object.add_bearing(size=6001-2Z) + object.add_fastener(ISO 4762 M6) × 4".into(),
                    },
                    ChatMessage {
                        role: ChatRole::Tool,
                        text: "material.assign(Naval Brass, Hardened Brushed Steel, Anodized Aluminium)".into(),
                    },
                    ChatMessage {
                        role: ChatRole::Claude,
                        text: "Created the 3:2 helical gearbox assembly in the `Gearbox Assembly` collection:\n- **36T Naval Brass main gear** meshed with **24T Brushed Steel pinion** at 60.0 mm centre distance\n- **Keyed shafts** (Ø12 mm & Ø10 mm) with DIN 6885 keys and **6001 / 6000 sealed ball bearings**\n- **200 × 124 mm anodized baseplate** secured by four ISO 4762 M6 stainless cap screws and a phosphor-bronze tensioner spring.".into(),
                    },
                    ChatMessage {
                        role: ChatRole::Turn(1),
                        text: "14 parts added · 5 physical materials assigned".into(),
                    },
                ];
                state.chat_input =
                    "Run interference check and verify it fits a 256 mm 3D print bed".into();
            },
        );
    }

    // 04-edit-mode.png — Hard-Surface Mesh Editing & Crisp Full-Scale UV Unwrapping
    {
        let (doc, h, gizmo_pos) = build_edit_mode_scene(&r);
        let rot = DQuat::from_rotation_z(-0.62) * DQuat::from_rotation_x(1.08);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::EditMesh,
                edit_mode: true,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.0, 0.0, 0.064),
                radius: 0.145,
                rotation: rot,
                ortho: false,
                title: "*telemetry_housing.kreate",
                through: None,
                scroll: 0.0,
            },
            &shots_dir.join("04-edit-mode.png"),
            |state| {
                state.open_workspace("UV Editing"); // UV Editing workspace
                let areas: Vec<_> = state.screen().areas().iter().map(|(a, _)| *a).collect();
                for area in areas {
                    state.set_uv_checker(area, true);
                    state.set_uv_scale(area, 640.0);
                }
                state.tools.transform_gizmo = 1;
                state.gizmo_target = Some((gizmo_pos, world_basis()));
            },
        );
    }

    // 06-sketch-cad.png — Parametric 2D Sketch, Solid CAD & Feature Edit
    {
        let (doc, h, sketch, _) = build_sketch_cad_scene(&r, 0.080, 0.014);
        let rot = DQuat::from_rotation_z(-0.48) * DQuat::from_rotation_x(0.76);
        let ui = kreate::sketching::SketchUi {
            tool: kreate::sketching::Tool::Dimension,
            seeds: vec![glam::DVec2::new(0.004, 0.004)],
            ..Default::default()
        };
        let points = kreate_ops::ops::sketch_draw::points(&doc, sketch);
        let pinned = kreate::sketching::pinned(&points, &doc.object(sketch).unwrap().sketch);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Sketch,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.040, 0.018, 0.007),
                radius: 0.052,
                rotation: rot,
                ortho: false,
                title: "*mounting_bracket.kreate",
                through: None,
                scroll: 0.0,
            },
            &shots_dir.join("06-sketch-cad.png"),
            |state| {
                state.sketch_view = Some(kreate::sketching::view(
                    &doc,
                    sketch,
                    &ui,
                    &state.catalog,
                    &pinned,
                ));
                state.features =
                    kreate::sketching::feature_rows(&doc, &state.catalog, &|_| Vec::new());
                if let Some(ext_row) = state
                    .features
                    .iter()
                    .find(|f| !f.is_sketch)
                    .cloned()
                    .or_else(|| state.features.last().cloned())
                {
                    state.feature_edit = Some(kreate::shell::FeatureEdit {
                        amount: 14.0,
                        second: 0.0,
                        offset: 0.0,
                        taper_deg: 0.0,
                        aux_u32: ext_row.aux_u32,
                        aux_u32_b: ext_row.aux_u32_b,
                        aux_f64: ext_row.aux_f64,
                        aux_vec: ext_row.aux_vec,
                        aux_vec2: ext_row.aux_vec2,
                        expression: "width / 5 - 2".into(),
                        form: None,
                        row: ext_row,
                    });
                }
            },
        );
    }
}

/// What most of the pictures have in common: object mode, the material
/// preview in the studio, seen from a little above.
fn shot<'a>(w: &'a Written, title: &'a str) -> ShotSpec<'a> {
    ShotSpec {
        doc: &w.doc,
        history: &w.h,
        locale: "en",
        mode: Mode::Object,
        edit_mode: false,
        shading: ShadingMode::Material,
        path_trace: false,
        samples: STILL,
        studio_preset: Some(StudioPreset::Studio),
        centre: DVec3::ZERO,
        radius: 1.0,
        rotation: DQuat::from_rotation_x(1.4),
        ortho: false,
        title,
        through: None,
        scroll: 0.0,
    }
}

/// Every Properties editor on `tab`.
fn show_tab(state: &mut kreate::shell::ShellState, tab: kreate::shell::PropertiesTab) {
    let areas: Vec<_> = state.screen().areas().iter().map(|(a, _)| *a).collect();
    for area in areas {
        state.set_properties_tab(area, tab);
    }
}

/// The walk as it is shown: pose mode in the Animation workspace.
fn walk_shot(w: &Written) -> ShotSpec<'_> {
    ShotSpec {
        mode: Mode::Pose,
        centre: DVec3::new(0.0, 0.0, 0.80),
        radius: 0.80,
        rotation: DQuat::from_rotation_z(0.95) * DQuat::from_rotation_x(1.42),
        ..shot(w, "walk_cycle.kreate")
    }
}

fn arrange_walk(state: &mut kreate::shell::ShellState, w: &Written) {
    state.open_workspace("Animation"); // Animation workspace (Dope Sheet + Timeline)
    show_tab(state, kreate::shell::PropertiesTab::Bone);
    state.tools.transform_gizmo = 2; // the rotate gizmo on the active bone
    let skeleton = w.skeleton_of("Jina");
    let (_, bones) = w.doc.armature_of(skeleton).expect("an armature");
    let bone = bones.bone_index("ForeArm.L").expect("a forearm");
    let at = w.doc.world_transform(skeleton) * w.doc.posed_bones(skeleton)[bone];
    state.gizmo_target = Some((at.translation, world_basis()));
}

/// The walk with its sounds, and the frames before and after this one.
fn arrange_animator(
    state: &mut kreate::shell::ShellState,
    w: &Written,
    heard: &[kreate_ui::timeline::TimelineSound],
) {
    arrange_walk(state, w);
    state.posing = true;
    state.timeline.sounds = heard.to_vec();
    state.timeline.tween = true;
    state.onion.on = true;
}

fn wind_shot(w: &Written) -> ShotSpec<'_> {
    ShotSpec {
        centre: DVec3::new(0.10, 0.0, 1.47),
        radius: 0.24,
        rotation: DQuat::from_rotation_z(-0.42) * DQuat::from_rotation_x(1.5),
        ..shot(w, "wind.kreate")
    }
}

fn arrange_wind(state: &mut kreate::shell::ShellState) {
    show_tab(state, kreate::shell::PropertiesTab::Physics);
    // Round every strand, it hides the hair.
    state.view_status.overlays.outline = false;
}

fn villa_shot(w: &Written) -> ShotSpec<'_> {
    ShotSpec {
        centre: DVec3::new(2.5, -1.4, 2.0),
        radius: 5.5,
        rotation: DQuat::from_rotation_z(0.62) * DQuat::from_rotation_x(1.30),
        scroll: 440.0,
        ..shot(w, "garden_house.kreate")
    }
}

fn arrange_villa(state: &mut kreate::shell::ShellState) {
    show_tab(state, kreate::shell::PropertiesTab::Object);
    state.view_status.overlays.grid = false;
}

/// The Drawing Sheets window as it is worked in, to look at: into
/// `target/sheet-window/`.
#[test]
#[ignore]
fn generate_sheet_window() {
    let mut hd = MediaRig::new(1600, 1000).expect("GPU adapter available");
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/bracket.py"));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/sheet-window");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = ShotSpec {
        centre: DVec3::new(0.0, 0.0, 0.01),
        radius: 0.09,
        ..shot(&w, "bracket.kreate")
    };
    let click = |pass: usize, x: f32, y: f32| {
        let at = egui::pos2(x, y);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        [
            (pass, egui::Event::PointerMoved(at)),
            (pass + 1, button(true)),
            (pass + 2, button(false)),
        ]
    };
    for (name, tool, clicks, over) in [
        ("sheet", kreate::sheets::Tool::Select, vec![], None),
        (
            "size",
            kreate::sheets::Tool::Size,
            vec![(520.0, 361.0)],
            Some((600.0, 300.0)),
        ),
        (
            "between",
            kreate::sheets::Tool::Size,
            vec![(520.0, 361.0), (450.0, 368.0)],
            Some((480.0, 250.0)),
        ),
        (
            "section",
            kreate::sheets::Tool::Section,
            vec![(380.0, 361.0)],
            Some((250.0, 400.0)),
        ),
        (
            "detail",
            kreate::sheets::Tool::Detail,
            vec![(520.0, 620.0)],
            Some((540.0, 640.0)),
        ),
        (
            "note",
            kreate::sheets::Tool::Note,
            vec![(738.0, 594.0)],
            Some((900.0, 560.0)),
        ),
        (
            "view",
            kreate::sheets::Tool::Select,
            vec![(470.0, 600.0)],
            None,
        ),
    ] {
        for (n, (x, y)) in clicks.iter().enumerate() {
            hd.events.extend(click(4 + n * 4, *x, *y));
        }
        if let Some((x, y)) = over {
            let moved = egui::Event::PointerMoved(egui::pos2(x, y));
            hd.events.push((5 + clicks.len() * 4, moved));
        }
        hd.render_to_png(&spec, &dir.join(format!("{name}.png")), |state| {
            state.sheets.open = true;
            state.sheets.turn_to(1);
            state.sheets.tool = tool;
        });
    }
}

/// Pictures of a building worked on in plan, written to
/// `target/building-window`: its storeys and grid in the Scene tab, a wall
/// being drawn, and the Architecture menu.
#[test]
#[ignore]
fn generate_building_window() {
    let mut hd = MediaRig::new(1600, 1000).expect("GPU adapter available");
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/house.py"));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/building-window");
    std::fs::create_dir_all(&dir).unwrap();
    let preview = kreate::building::WallPreview {
        points: vec![
            glam::DVec2::new(6.3, -2.1),
            glam::DVec2::new(8.3, -2.1),
            glam::DVec2::new(8.3, 1.2),
        ],
        guides: vec![[glam::DVec2::new(6.3, -2.1), glam::DVec2::new(8.3, -2.1)]],
        level: 0.0,
        thickness: 0.2,
        typed: "3.3".into(),
    };
    let menu = [
        (4, egui::Event::PointerMoved(egui::pos2(440.0, 44.0))),
        (
            5,
            egui::Event::PointerButton {
                pos: egui::pos2(440.0, 44.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ),
        (
            6,
            egui::Event::PointerButton {
                pos: egui::pos2(440.0, 44.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ),
    ];
    for plan in [true, false] {
        if plan {
            let cut =
                "kreate.ops.scene.section_set(enabled=True, axis=\"z\", offset=1.2, cap=True)";
            w.run(Mode::Object, cut);
        } else {
            w.run(Mode::Object, "kreate.ops.scene.section_set(enabled=False)");
            hd.events.extend(menu.clone());
        }
        let spec = ShotSpec {
            centre: DVec3::new(2.4, 0.0, if plan { 1.0 } else { 3.0 }),
            radius: if plan { 5.2 } else { 6.5 },
            rotation: match plan {
                true => DQuat::IDENTITY,
                false => DQuat::from_rotation_z(-0.5) * DQuat::from_rotation_x(1.1),
            },
            ortho: plan,
            ..shot(&w, "house.kreate")
        };
        let name = if plan { "plan.png" } else { "menu.png" };
        hd.render_to_png(&spec, &dir.join(name), |state| {
            show_tab(state, kreate::shell::PropertiesTab::Scene);
            state.building.show = true;
            state.building.storey = Some("1F".into());
            state.building.in_plan = plan;
            state.building.walls = plan.then(|| preview.clone());
        });
    }
    // A window whose size follows the design's parameters.
    w.run(
        Mode::Object,
        "kreate.ops.object.add_wall(name=\"Front\", length=4, height=2.7, location=(0, -8, 0))
         kreate.ops.object.add_window(name=\"Bay\", in_wall=True, location=(0, -8, 0))
         kreate.ops.design.parameter_set(name=\"glazing\", expression=\"1.4\")
         kreate.ops.design.bind(kind=\"element\", object=\"Bay\", parameter=\"width\", expression=\"glazing\")
         kreate.ops.design.bind(kind=\"element\", object=\"Bay\", parameter=\"height\", expression=\"glazing * 0.8\")",
    );
    w.choose(w.called("Bay"));
    let spec = ShotSpec {
        centre: DVec3::new(0.0, -8.0, 1.4),
        radius: 2.4,
        rotation: DQuat::from_rotation_z(0.5) * DQuat::from_rotation_x(1.3),
        scroll: 560.0,
        ..shot(&w, "house.kreate")
    };
    hd.render_to_png(&spec, &dir.join("driven.png"), |state| {
        show_tab(state, kreate::shell::PropertiesTab::Object);
    });
}

/// Pictures of what an animator works with, written to
/// `target/animator-window`: a walk with ghosts, a sound under its keys and
/// shapes on its bones; the armature's panels; the graph editor; a camera's
/// keys and the scene's sounds.
#[test]
#[ignore]
fn generate_animator_window() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/animator-window");
    std::fs::create_dir_all(&dir).unwrap();
    let (mut w, heard) = build_animator_scene();
    w.go_to(28.0);
    let animate =
        |state: &mut kreate::shell::ShellState, w: &Written| arrange_animator(state, w, &heard);
    use kreate::shell::PropertiesTab;
    for (name, tab) in [
        ("bone.png", PropertiesTab::Bone),
        ("armature.png", PropertiesTab::Data),
        ("scene.png", PropertiesTab::Scene),
    ] {
        hd.render_to_png(&walk_shot(&w), &dir.join(name), |state| {
            animate(state, &w);
            show_tab(state, tab);
        });
    }
    hd.render_to_png(&walk_shot(&w), &dir.join("graph.png"), |state| {
        animate(state, &w);
        state.onion.on = false;
        let index = state.workspaces.iter().position(|w| w.name == "Animation");
        state.workspaces.switch_to(index.expect("the workspace"));
        let areas = state.screen().areas();
        let sheet = areas
            .iter()
            .find(|a| a.1 == kreate_ui::EditorId::DOPE_SHEET);
        let sheet = sheet.expect("a dope sheet").0;
        let screen = state.screen_mut();
        screen.set_editor(sheet, kreate_ui::EditorId::GRAPH);
    });

    // A camera that moves in and changes its lens.
    w.run(
        Mode::Object,
        "kreate.ops.object.add_camera(name=\"Shot\", location=(0.6, -3, 1.4), rotation=(85deg, 0, 10deg))
         kreate.ops.anim.keyframe_insert_property(datablock=\"camera\", property=\"focal_length_mm\", frame=1)
         kreate.ops.camera.set_properties(focal_length_mm=85)
         kreate.ops.anim.keyframe_insert_property(datablock=\"camera\", property=\"focal_length_mm\", frame=28)",
    );
    let spec = ShotSpec {
        mode: Mode::Object,
        ..walk_shot(&w)
    };
    hd.render_to_png(&spec, &dir.join("camera.png"), |state| {
        state.open_workspace("Animation");
        show_tab(state, PropertiesTab::Data);
    });
}

/// A walk drawn as sticks, a second and a half of it: what is filmed to key
/// along.
fn filmed_walk(path: &Path) {
    use glam::DVec2;
    const SIZE: (usize, usize) = (360, 640);
    let mut film = kreate::video::Video::new(path, 360, 640, 24.0, 90).expect("a film");
    for i in 0..36 {
        let step = f64::from(i) / 24.0 * std::f64::consts::TAU;
        let (swing, lift) = (step.sin(), (2.0 * step).cos());
        let hip = DVec2::new(180.0, 330.0 + 6.0 * lift);
        let neck = hip + DVec2::new(8.0, -170.0);
        let limb = |from: DVec2, long: f64, turn: f64, bend: f64| {
            let to = |turn: f64| DVec2::new(turn.sin(), turn.cos()) * long;
            let joint = from + to(turn);
            [(from, joint), (joint, joint + to(turn + bend))]
        };
        let mut lines = vec![(hip, neck)];
        for side in [1.0, -1.0] {
            let back = (-side * swing).max(0.0);
            lines.extend(limb(hip, 125.0, 0.5 * side * swing, -0.7 * back));
            lines.extend(limb(neck, 80.0, -0.6 * side * swing, 0.4));
        }
        let mut rgba = Vec::with_capacity(4 * SIZE.0 * SIZE.1);
        for y in 0..SIZE.1 {
            for x in 0..SIZE.0 {
                let p = DVec2::new(x as f64, y as f64);
                let near = |(a, b): &(DVec2, DVec2)| {
                    let along =
                        ((p - *a).dot(*b - *a) / (*b - *a).length_squared()).clamp(0.0, 1.0);
                    p.distance(a.lerp(*b, along)) < 9.0
                };
                let head = p.distance(neck - DVec2::new(-4.0, 44.0)) < 34.0;
                let floor = y > 585;
                rgba.extend(match (head || lines.iter().any(near), floor) {
                    (true, _) => [38, 44, 60, 255],
                    (_, true) => [170, 150, 120, 255],
                    _ => [225, 228, 232, 255],
                });
            }
        }
        film.push(&rgba, 360, 640).expect("a picture");
    }
    film.finish().expect("the film");
}

/// The walk beside the film it is keyed along.
fn build_filmed_scene() -> Written {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/reference-window");
    std::fs::create_dir_all(&dir).unwrap();
    let film = dir.join("Walk Film.mp4");
    filmed_walk(&film);
    let film = film.to_string_lossy().replace('\\', "/");
    let mut w = build_walk_scene();
    w.run(
        Mode::Object,
        &format!(
            "kreate.ops.reference.add(path=\"{film}\", height=1.8, location=(-0.06, 1.63, 0))
             kreate.ops.object.set_transform(rotation=(0, 0, 55deg))"
        ),
    );
    w.go_to(10.0);
    w
}

/// `target/reference-window`: a walk beside the film it is keyed along, and
/// the film behind what the camera takes.
#[test]
#[ignore]
fn generate_reference_window() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/reference-window");
    let mut w = build_filmed_scene();
    let spec = ShotSpec {
        mode: Mode::Object,
        ..walk_shot(&w)
    };
    let beside = |state: &mut kreate::shell::ShellState| {
        state.open_workspace("Animation");
        show_tab(state, kreate::shell::PropertiesTab::Data);
    };
    hd.render_to_png(&spec, &dir.join("beside.png"), beside);
    w.run(
        Mode::Object,
        "kreate.ops.reference.set(in_camera=True, opacity=0.6)
         kreate.ops.object.add_camera(name=\"Shot\", location=(5, 0, 0.9), rotation=(90deg, 0, 90deg))
         kreate.ops.object.select(name=\"Walk Film\")",
    );
    let spec = ShotSpec {
        mode: Mode::Object,
        through: Some("Shot"),
        ..walk_shot(&w)
    };
    hd.render_to_png(&spec, &dir.join("camera.png"), beside);
}

/// Pictures of the CAD and Architecture workspaces, written to
/// `target/workspaces`.
#[test]
#[ignore]
fn generate_workspaces() {
    let mut hd = MediaRig::new(1600, 1000).expect("GPU adapter available");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/workspaces");
    std::fs::create_dir_all(&dir).unwrap();
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/bracket.py"));
    let part = w.called("Bracket");
    w.choose(part);
    let spec = ShotSpec {
        shading: ShadingMode::Material,
        centre: DVec3::new(0.0, 0.0, 0.008),
        radius: 0.055,
        ..shot(&w, "bracket.kreate")
    };
    hd.render_to_png(&spec, &dir.join("cad.png"), |state| {
        state.open_workspace("CAD");
        state.features = kreate::sketching::feature_rows(&w.doc, &state.catalog, &|_| Vec::new());
        show_tab(state, kreate::shell::PropertiesTab::Data);
    });
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/house.py"));
    let spec = ShotSpec {
        centre: DVec3::new(2.4, 0.0, 3.0),
        radius: 6.5,
        rotation: DQuat::from_rotation_z(-0.5) * DQuat::from_rotation_x(1.1),
        ..shot(&w, "house.kreate")
    };
    hd.render_to_png(&spec, &dir.join("architecture.png"), |state| {
        state.open_workspace("Architecture");
        show_tab(state, kreate::shell::PropertiesTab::Data);
    });
}

/// 05-sculpt.png: brush strokes on a Scanned Person, both sides at once.
#[test]
#[ignore]
fn generate_sculpt() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/ogre.py"));
    let ogre = w.called("Ogre");
    w.choose(ogre);
    hd.render_to_png(
        &ShotSpec {
            mode: Mode::Sculpt,
            centre: DVec3::new(0.0, -0.02, 1.78),
            radius: 0.20,
            rotation: DQuat::from_rotation_z(0.36) * DQuat::from_rotation_x(1.5),
            ..shot(&w, "*ogre.kreate")
        },
        &shots_dir().join("05-sculpt.png"),
        |state| {
            state.sculpt.mirror_x = true;
            state.sculpt.show_overlay = false;
            state.sculpt_hover_world = Some(DVec3::new(0.032, -0.137, 1.862));
        },
    );
}

/// 08-pose.png: a walk as an animator works on it, with the frames before and
/// after, coloured bones, kept poses and a voice under the keys.
#[test]
#[ignore]
fn generate_pose() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let (mut w, heard) = build_animator_scene();
    let skeleton = w.skeleton_of("Jina");
    let rig = w.doc.object_mut(skeleton).expect("the skeleton");
    for bone in ["UpperArm.L", "Hand.L"] {
        rig.pose.entry(bone).selected = true;
    }
    w.go_to(26.0);
    // More from the side than the others, for the stride to be seen.
    let spec = ShotSpec {
        rotation: DQuat::from_rotation_z(1.25) * DQuat::from_rotation_x(1.42),
        ..walk_shot(&w)
    };
    hd.render_to_png(&spec, &shots_dir().join("08-pose.png"), |state| {
        arrange_animator(state, &w, &heard);
        show_tab(state, kreate::shell::PropertiesTab::Data);
    });
}

/// 09-people.png: three Scanned Persons, and the panel their sliders and
/// hairstyles are in.
#[test]
#[ignore]
fn generate_people() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let w = build_people_scene();
    hd.render_to_png(
        &ShotSpec {
            centre: DVec3::new(0.0, 0.1, 1.46),
            radius: 0.31,
            rotation: DQuat::from_rotation_z(0.0) * DQuat::from_rotation_x(1.5),
            ..shot(&w, "people.kreate")
        },
        &shots_dir().join("09-people.png"),
        |state| {
            show_tab(state, kreate::shell::PropertiesTab::Object);
            state.view_status.overlays.outline = false;
        },
    );
}

/// 10-architecture.png: a house of building elements, and the settings of its
/// roof. 11-interior.png: a room by the light of the sun and the sky.
#[test]
#[ignore]
fn generate_architecture() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let w = build_villa_scene("");
    hd.render_to_png(
        &villa_shot(&w),
        &shots_dir().join("10-architecture.png"),
        arrange_villa,
    );
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/living_room.py"));
    let window = w.called("Garden Window");
    w.choose(window);
    hd.render_to_png(
        &ShotSpec {
            shading: ShadingMode::Rendered,
            path_trace: true,
            samples: 512,
            studio_preset: None,
            through: Some("Shot"),
            scroll: 440.0,
            ..shot(&w, "living_room.kreate")
        },
        &shots_dir().join("11-interior.png"),
        |state| show_tab(state, kreate::shell::PropertiesTab::Object),
    );
}

/// 12-hair-wind.png: long hair in the wind, and the settings it hangs by.
#[test]
#[ignore]
fn generate_hair() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut w = build_wind_scene();
    w.go_to(60.0);
    hd.render_to_png(
        &wind_shot(&w),
        &shots_dir().join("12-hair-wind.png"),
        arrange_wind,
    );
}

/// The flange in the CAD workspace: its features, its parameters and the table
/// of its sizes.
fn flange_shot(w: &Written, turn: f64) -> ShotSpec<'_> {
    ShotSpec {
        centre: DVec3::new(0.0, 0.0, 0.022),
        radius: 0.088,
        rotation: DQuat::from_rotation_z(-0.45 + turn) * DQuat::from_rotation_x(0.98),
        scroll: 900.0,
        ..shot(w, "pipe_flange.kreate")
    }
}

fn arrange_flange(state: &mut kreate::shell::ShellState, w: &Written, across: f32) {
    state.open_workspace("CAD");
    state.features = kreate::sketching::feature_rows(&w.doc, &state.catalog, &|_| Vec::new());
    show_tab(state, kreate::shell::PropertiesTab::Scene);
    // At once, for its layout to be the one that is changed here.
    let index = state.workspaces.iter().position(|w| w.name == "CAD");
    state.workspaces.switch_to(index.expect("the workspace"));
    // The boundary beside the Properties drawn to the left, for all of the
    // table to be seen.
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(across, 1000.0));
    let handles = state.screen().layout(window).handles;
    let upright = handles
        .iter()
        .filter(|h| h.axis == kreate_ui::Axis::Vertical);
    let last = upright.max_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
    let last = last.expect("a boundary");
    let ratio = (across - 510.0 - last.parent.min.x) / last.parent.width();
    let wide = last.parent.width();
    state.screen_mut().resize(last.id, ratio, wide);
}

/// 13-drawing-sheet.png: a part on paper, with its section, a detail and what
/// it may be off by. 14-configurations.png: the part, and the table of its
/// sizes. 07-print-bed.png: the part in the printer, and what the check
/// found. 18-standard-parts.png: parts to standards, called what they are
/// ordered by.
#[test]
#[ignore]
fn generate_designs() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/flange.py"));
    w.choose(w.called("Flange"));
    // As it is when the file is opened: nothing done to it yet.
    let opened = History::new();
    let sheet = ShotSpec {
        history: &opened,
        scroll: 0.0,
        ..flange_shot(&w, 0.0)
    };
    let path = shots_dir().join("13-drawing-sheet.png");
    hd.render_to_png(&sheet, &path, |state| {
        arrange_flange(state, &w, 1920.0);
        state.sheets.open = true;
        state.sheets.turn_to(1);
    });
    let table = ShotSpec {
        history: &opened,
        ..flange_shot(&w, 0.0)
    };
    let path = shots_dir().join("14-configurations.png");
    hd.render_to_png(&table, &path, |state| arrange_flange(state, &w, 1920.0));

    let part = w.called("Flange");
    // The part as its features make it, which is what the app checks.
    let mesh = kreate_scene::modifier::ModifierCache::new().evaluated(
        &w.doc,
        part,
        &kreate_scene::modifier::EvalCtx::default(),
    );
    let mesh = mesh.expect("the part's mesh");
    assert!(mesh.num_faces() > 0, "nothing to check");
    let extent = kreate_mesh::measure::extent(&mesh, |p| p);
    let found = kreate_mesh::check::check(&mesh, |p| p, 0.001, true);
    let counts = [
        found.open_edges.len(),
        found.non_manifold_edges.len(),
        found.flipped_edges.len(),
        found.degenerate_faces.len(),
        found.loose_verts.len(),
        found.intersecting_faces.len(),
        found.thin_faces.len(),
        found.overhang_faces.len(),
    ];
    let printer = ShotSpec {
        history: &opened,
        centre: DVec3::new(0.0, 0.0, 0.085),
        radius: 0.165,
        rotation: DQuat::from_rotation_z(-0.56) * DQuat::from_rotation_x(1.12),
        ..shot(&w, "pipe_flange.kreate")
    };
    let path = shots_dir().join("07-print-bed.png");
    hd.render_to_png(&printer, &path, |state| {
        show_tab(state, kreate::shell::PropertiesTab::Inspect);
        state.print_bed_preset = 1; // 256 x 256 x 256 mm
        state.show_print_bed = true;
        state.mesh_check = Some((part, counts));
        state.extent = extent;
    });

    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/parts.py"));
    w.choose(w.called("Bearing 6204 (20x47x14)"));
    let parts = ShotSpec {
        history: &opened,
        shading: ShadingMode::Rendered,
        path_trace: true,
        samples: 512,
        studio_preset: None,
        centre: DVec3::new(0.02, 0.025, 0.03),
        radius: 0.125,
        rotation: DQuat::from_rotation_z(0.29) * DQuat::from_rotation_x(0.97),
        ..shot(&w, "standard_parts.kreate")
    };
    let path = shots_dir().join("18-standard-parts.png");
    hd.render_to_png(&parts, &path, |_| {});
}

/// 19-materials.png: a table radio, and what it is made of in the Materials
/// window.
#[test]
#[ignore]
fn generate_materials() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/radio.py"));
    w.choose(w.called("Tuning knob"));
    let opened = History::new();
    let radio = ShotSpec {
        history: &opened,
        centre: DVec3::new(0.02, 0.0, 0.07),
        radius: 0.17,
        rotation: DQuat::from_rotation_z(0.35) * DQuat::from_rotation_x(1.25),
        ..shot(&w, "table_radio.kreate")
    };
    let path = shots_dir().join("19-materials.png");
    hd.render_to_png(&radio, &path, |state| {
        show_tab(state, kreate::shell::PropertiesTab::Material);
        state
            .materials
            .show(kreate::shell::materials::Tab::Physical);
    });
}

/// The house as far as the line that makes the object called `last`.
fn build_plan(w: &mut Written, lines: &mut std::str::Lines<'_>, last: &str) {
    let last = format!("name=\"{last}\"");
    for line in lines.by_ref() {
        w.run(Mode::Object, line);
        if line.contains(&last) {
            return;
        }
    }
    panic!("no line makes {last}");
}

/// Cut over the floor, or whole.
fn cut_plan(w: &mut Written, cut: bool) {
    let on = if cut { "True" } else { "False" };
    w.run(
        Mode::Object,
        &format!("kreate.ops.scene.section_set(enabled={on}, axis=\"z\", offset=1.2, cap=True)"),
    );
}

/// The house from straight above, as it is drawn.
fn plan_shot(w: &Written) -> ShotSpec<'_> {
    ShotSpec {
        centre: DVec3::new(5.0, 4.0, 1.0),
        radius: 5.6,
        rotation: DQuat::IDENTITY,
        ortho: true,
        ..shot(w, "family_house.kreate")
    }
}

/// On the way from there to the house as it stands, `t` from 0 to 1.
fn tilted_shot(w: &Written, t: f64) -> ShotSpec<'_> {
    let t = t * t * (3.0 - 2.0 * t);
    ShotSpec {
        centre: DVec3::new(5.0, 4.0 - 0.7 * t, 1.0 + 0.8 * t),
        radius: 5.6 + 0.3 * t,
        rotation: DQuat::from_rotation_z(0.75 * t) * DQuat::from_rotation_x(1.12 * t),
        ortho: false,
        ..plan_shot(w)
    }
}

fn arrange_plan(
    state: &mut kreate::shell::ShellState,
    walls: Option<kreate::building::WallPreview>,
) {
    state.open_workspace("Architecture");
    show_tab(state, kreate::shell::PropertiesTab::Scene);
    state.building.show = true;
    state.building.storey = Some("1F".into());
    state.building.in_plan = true;
    state.building.walls = walls;
}

/// Walls being drawn along `points`.
fn pen(points: &[glam::DVec2]) -> kreate::building::WallPreview {
    kreate::building::WallPreview {
        points: points.to_vec(),
        guides: Vec::new(),
        level: 0.0,
        thickness: 0.2,
        typed: String::new(),
    }
}

/// 15-draw-walls.png: walls drawn by their corners, over the storeys and the
/// grid. 16-floor-plan.png: the same house on paper, with its tables.
#[test]
#[ignore]
fn generate_plans() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut w = Written::new();
    let mut lines = include_str!("media/plan.py").lines();
    build_plan(&mut w, &mut lines, "Bath window");
    w.run(
        Mode::Object,
        "kreate.ops.object.select_all(action=\"deselect\")",
    );
    cut_plan(&mut w, true);
    let at = [(10.0, 5.0), (13.2, 5.0), (13.2, 1.4)].map(|(x, y)| glam::DVec2::new(x, y));
    let mut walls = pen(&at);
    walls.guides = vec![[at[1], glam::DVec2::new(6.0, 5.0)]];
    walls.typed = "3.6".into();
    let spec = ShotSpec {
        centre: DVec3::new(6.4, 4.0, 1.0),
        ..plan_shot(&w)
    };
    hd.render_to_png(&spec, &shots_dir().join("15-draw-walls.png"), |state| {
        arrange_plan(state, Some(walls))
    });
    cut_plan(&mut w, false);
    build_plan(&mut w, &mut lines, "Roof behind");
    w.run(Mode::Object, include_str!("media/plan_sheet.py"));
    // As it is when the file is opened: nothing done to it yet.
    let opened = History::new();
    let spec = ShotSpec {
        history: &opened,
        centre: DVec3::new(5.0, 3.5, 2.0),
        radius: 6.0,
        rotation: DQuat::from_rotation_z(0.8) * DQuat::from_rotation_x(1.1),
        ortho: false,
        ..plan_shot(&w)
    };
    hd.render_to_png(&spec, &shots_dir().join("16-floor-plan.png"), |state| {
        arrange_plan(state, None);
        state.building.in_plan = false;
        state.sheets.open = true;
        state.sheets.turn_to(1);
    });
}

/// 17-reference.png: a walk beside the film it is keyed along.
#[test]
#[ignore]
fn generate_reference() {
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut w = build_filmed_scene();
    let skeleton = w.skeleton_of("Jina");
    w.doc.selection.add(skeleton);
    w.doc.selection.active = Some(w.called("Walk Film"));
    let spec = ShotSpec {
        mode: Mode::Object,
        ..walk_shot(&w)
    };
    hd.render_to_png(&spec, &shots_dir().join("17-reference.png"), |state| {
        state.open_workspace("Animation");
        show_tab(state, kreate::shell::PropertiesTab::Data);
    });
}

/// The GIFs of what is made by a script: `walk`, `wind`, `roofs`, `walls` and
/// `sizes`.
#[test]
#[ignore]
fn generate_written_gif_frames() {
    let frames = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/gif-frames");
    let mut anim = MediaRig::new(1280, 720).expect("GPU adapter available");

    // The last of the three rounds that were baked, which meets its start.
    let mut w = build_walk_scene();
    for i in 0..24 {
        w.go_to(49.0 + f64::from(i));
        anim.render_to_png(
            &walk_shot(&w),
            &frames.join(format!("walk/frame-{i:03}.png")),
            |state| arrange_walk(state, &w),
        );
    }

    let mut w = build_wind_scene();
    for i in 0..32 {
        w.go_to(24.0 + 2.0 * f64::from(i));
        anim.render_to_png(
            &wind_shot(&w),
            &frames.join(format!("wind/frame-{i:03}.png")),
            arrange_wind,
        );
    }

    // The roof of the house, one setting after another.
    let gable = |rise: f64| format!("kind=\"gable\", covering=\"tiles\", rise={rise:.2}");
    let mut roofs: Vec<String> = (0..=8).map(|i| gable(1.6 + 0.2 * f64::from(i))).collect();
    roofs.extend((1..=3).map(|i| gable(3.2 - 0.267 * f64::from(i))));
    let hip = |covering: &str, rise: f64| {
        format!("kind=\"hip\", covering=\"{covering}\", rise={rise:.2}")
    };
    for (covering, n) in [("tiles", 3), ("slates", 3), ("metal", 3)] {
        roofs.extend((0..n).map(|_| hip(covering, 2.4)));
    }
    roofs.extend((1..=4).map(|i| hip("metal", 2.4 - 0.2 * f64::from(i))));
    for (i, roof) in roofs.iter().enumerate() {
        let w = build_villa_scene(&format!(
            "{roof}, width=8.5, length=7.5, end_walls=0.25, downpipes=2.8, location=(0, 0, 2.8)"
        ));
        anim.render_to_png(
            &villa_shot(&w),
            &frames.join(format!("roofs/frame-{i:03}.png")),
            arrange_villa,
        );
    }
}

/// The frames of `draw-walls.gif` and `part-sizes.gif`.
#[test]
#[ignore]
fn generate_design_gif_frames() {
    let frames = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/gif-frames");
    let mut anim = MediaRig::new(1280, 720).expect("GPU adapter available");
    generate_walls_frames(&mut anim, &frames);

    // One part in its three sizes, the table beside it.
    let opened = History::new();
    let mut w = Written::new();
    w.run(Mode::Object, include_str!("media/flange.py"));
    for i in 0..24 {
        if i % 8 == 0 {
            let name = ["DN25", "DN40", "DN65"][i / 8];
            let line = format!("kreate.ops.design.config_use(name=\"{name}\")");
            w.run(Mode::Object, &line);
            w.choose(w.called("Flange"));
        }
        let turn = 0.3 * (i as f64 / 24.0 * std::f64::consts::TAU).sin();
        anim.render_to_png(
            &ShotSpec {
                history: &opened,
                scroll: 500.0,
                ..flange_shot(&w, turn)
            },
            &frames.join(format!("sizes/frame-{i:03}.png")),
            |state| arrange_flange(state, &w, 1280.0),
        );
    }
}

/// A house from the first corner to the roof: its walls clicked along the
/// grid in plan, the doors and the windows set in them, then all of it.
fn generate_walls_frames(anim: &mut MediaRig, frames: &Path) {
    let opened = History::new();
    let mut w = Written::new();
    let mut lines = include_str!("media/plan.py").lines();
    let mut n = 0;
    let mut take = |w: &Written, spec: Option<ShotSpec<'_>>, walls| {
        let path = frames.join(format!("walls/frame-{n:03}.png"));
        n += 1;
        let in_plan = spec.is_none();
        let spec = ShotSpec {
            history: &opened,
            ..spec.unwrap_or_else(|| plan_shot(w))
        };
        anim.render_to_png(&spec, &path, |state| {
            arrange_plan(state, walls);
            state.building.in_plan = in_plan;
        });
    };
    build_plan(&mut w, &mut lines, "C");
    let at = |x: f64, y: f64| glam::DVec2::new(x, y);
    // The first room side by side, the others at a stroke.
    let around = [(0.0, 0.0), (6.0, 0.0), (6.0, 5.0), (0.0, 5.0), (0.0, 0.0)];
    let around = around.map(|(x, y)| at(x, y));
    for k in 1..around.len() {
        for part in [0.5, 1.0] {
            let mut points = around[..k].to_vec();
            points.push(around[k - 1].lerp(around[k], part));
            take(&w, None, Some(pen(&points)));
        }
    }
    cut_plan(&mut w, true);
    build_plan(&mut w, &mut lines, "Living");
    for (name, walls) in [
        ("Bedroom", vec![at(6.0, 5.0), at(10.0, 5.0), at(10.0, 0.0)]),
        ("Study", vec![at(0.0, 5.0), at(0.0, 8.0), at(3.6, 8.0)]),
        ("Bath", vec![at(3.6, 8.0), at(6.0, 8.0), at(6.0, 5.0)]),
    ] {
        take(&w, None, Some(pen(&walls[..2])));
        take(&w, None, Some(pen(&walls)));
        build_plan(&mut w, &mut lines, name);
    }
    build_plan(&mut w, &mut lines, "Base");
    for name in [
        "Bedroom door",
        "Bath door",
        "Living window",
        "East window",
        "Bath window",
    ] {
        build_plan(&mut w, &mut lines, name);
        take(&w, None, None);
    }
    take(&w, None, None);
    cut_plan(&mut w, false);
    for i in 1..=8 {
        if i == 7 {
            build_plan(&mut w, &mut lines, "Roof");
        }
        if i == 8 {
            build_plan(&mut w, &mut lines, "Roof behind");
        }
        take(&w, Some(tilted_shot(&w, f64::from(i) / 8.0)), None);
    }
}

#[test]
#[ignore]
fn generate_gif_frames() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let frames_root = repo_root.join("target/gif-frames");
    let r = {
        let mut reg = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut reg);
        reg
    };

    // =========================================================================
    // 2. Render 1280 x 720 Multi-Frame Sequences for Animated GIFs
    // =========================================================================
    let mut anim = MediaRig::new(1280, 720).expect("GPU adapter available");

    // GIF 1: `gears` — 20-frame seamless meshing helical gear train in Studio Material Preview
    let gears_dir = frames_root.join("gears");
    let gear_frames = 20usize;
    let tooth_pitch_36 = std::f64::consts::TAU / 36.0;
    for i in 0..gear_frames {
        let t = i as f64 / gear_frames as f64;
        let angle = t * 3.0 * tooth_pitch_36;
        let sway = (t * std::f64::consts::TAU).sin();
        let (mut doc, h, gear_main, _) = build_mechanical_scene(&r, angle);
        doc.playback.frame = 1.0 + t * 119.0;
        let pivot = doc.world_transform(gear_main).translation;
        let rot = DQuat::from_rotation_z(-0.56 + 0.14 * sway)
            * DQuat::from_rotation_x(1.06 + 0.04 * (t * std::f64::consts::TAU).cos());
        anim.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Object,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.032, 0.0, 0.020),
                radius: 0.082,
                rotation: rot,
                ortho: false,
                title: "*gearbox_assembly.kreate",
                through: None,
                scroll: 0.0,
            },
            &gears_dir.join(format!("frame-{i:03}.png")),
            |state| {
                state.tools.transform_gizmo = 1;
                state.gizmo_target = Some((pivot, world_basis()));
            },
        );
    }

    // GIF 2: `overview` — 24-frame Parametric 2D Sketch -> 3D Extrude -> Live Resize
    let ov_dir = frames_root.join("overview");
    let ov_frames = 24usize;
    for i in 0..ov_frames {
        let (width_m, extrude_m, yaw, pitch) = if i < 6 {
            let u = i as f64 / 5.0;
            (0.060, 0.0, -0.45 * u, 0.72 * u)
        } else if i < 14 {
            let u = (i - 6) as f64 / 7.0;
            (0.060, 0.001 + 0.015 * u, -0.45 - 0.15 * u, 0.72 + 0.22 * u)
        } else {
            let u = (i - 14) as f64 / 9.0;
            let pulse = (u * std::f64::consts::PI).sin();
            (0.060 + 0.030 * pulse, 0.016, -0.60 + 0.35 * pulse, 0.94)
        };
        let (doc, h, sketch, _) = build_sketch_cad_scene(&r, width_m, extrude_m);
        let ui = kreate::sketching::SketchUi {
            tool: if extrude_m < 0.0005 {
                kreate::sketching::Tool::Extrude
            } else {
                kreate::sketching::Tool::Dimension
            },
            seeds: vec![glam::DVec2::new(0.004, 0.004)],
            ..Default::default()
        };
        let points = kreate_ops::ops::sketch_draw::points(&doc, sketch);
        let pinned = kreate::sketching::pinned(&points, &doc.object(sketch).unwrap().sketch);
        let rot = DQuat::from_rotation_z(yaw) * DQuat::from_rotation_x(pitch);
        anim.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Sketch,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(width_m * 0.5, 0.018, extrude_m * 0.4),
                radius: 0.056,
                rotation: rot,
                ortho: i == 0,
                title: "*parametric_bracket.kreate",
                through: None,
                scroll: 0.0,
            },
            &ov_dir.join(format!("frame-{i:03}.png")),
            |state| {
                state.sketch_view = Some(kreate::sketching::view(
                    &doc,
                    sketch,
                    &ui,
                    &state.catalog,
                    &pinned,
                ));
                state.features =
                    kreate::sketching::feature_rows(&doc, &state.catalog, &|_| Vec::new());
            },
        );
    }
}
