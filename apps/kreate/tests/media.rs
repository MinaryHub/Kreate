//! Generates repository screenshots (`screenshots/01..09.png`) and multi-frame
//! animation sequences (`target/gif-frames/{overview,gears,humanoid}/`) using
//! the real application shell, operators, studio HDRI PBR/path-traced renderer,
//! material preview orb, and overlays.
//!
//! Run manually when updating visual documentation:
//! `cargo test -j 1 -p kreate --test media -- --ignored --nocapture`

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
use kreate_scene::animation::{bone_path, Action, Interpolation};
use kreate_scene::armature::{Armature, Bone};
use kreate_scene::document::{Collection, Material, Object, ObjectData, ObjectId};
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
    readback: wgpu::Buffer,
    registry: OperatorRegistry,
    keymap: kreate_input::Keymap,
    loaded_env: Option<StudioPreset>,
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
            readback,
            registry,
            keymap,
            loaded_env: None,
        })
    }

    fn sync_environment(&mut self, preset: Option<StudioPreset>) {
        if self.loaded_env == preset {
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
            None => {
                self.viewport
                    .clear_environment(&self.gpu.device, &self.gpu.queue);
            }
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
            keys: Vec::new(),
            markers: Vec::new(),
            active_camera: false,
        };
        if spec.edit_mode {
            state.uv = kreate_ops::ops::mesh::target_mesh(spec.doc)
                .and_then(|mesh| spec.doc.mesh(mesh))
                .map(|mesh| kreate::uvview::from_bmesh(&mesh.to_bmesh()).unwrap_or_default());
        }
        arrange(&mut state);

        self.viewport.shading = spec.shading;
        self.viewport.path_trace = false;
        self.viewport.path_trace_when_still = false;
        self.viewport.path_trace_denoise = spec.path_trace;
        self.viewport.path_trace_clean = spec.path_trace;
        self.viewport.path_trace_bounces = 4;
        self.viewport.sample_cap = Some(spec.samples.max(1));
        self.viewport.show_grid = spec.shading != ShadingMode::Rendered;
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
        for pass in 0..4 {
            let mut input = raw_input.clone();
            input.time = Some(pass as f64 * 0.25);
            camera.rotation = spec.rotation;
            camera.projection = if spec.ortho {
                Projection::Orthographic
            } else {
                Projection::Perspective
            };
            camera.frame_sphere(spec.centre, spec.radius, self.viewport.aspect());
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

            self.sync_environment(preview_room);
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
                        || scenelights::shot_exposure(spec.doc, 24.0, camera.pivot) as f32,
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
        let eval_ctx = kreate_scene::modifier::EvalCtx::still();
        let mut evaluated_meshes: Vec<(ObjectId, Arc<kreate_mesh::MeshData>)> = Vec::new();
        let uploaded: Vec<(ObjectId, kreate_render::GpuMesh, u32, Vec<u32>)> = spec
            .doc
            .objects()
            .filter(|(id, _)| spec.doc.is_shown(*id))
            .filter_map(|(id, _)| {
                let mesh = cache.evaluated(spec.doc, id, &eval_ctx)?;
                let sculpting = spec.mode.acts_on() == kreate_ops::mode::ActsOn::Sculpt
                    && spec.doc.selection.active == Some(id);
                let mesh = if sculpting {
                    kreate::sculptview::SculptDisplay::default()
                        .show(&mesh)
                        .unwrap_or(mesh)
                } else {
                    mesh
                };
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

        // Accumulate temporal supersampling or path-traced samples cleanly.
        // The traced one is cleaned at the end, on a thread of its own.
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(180);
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

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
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

// --- Scene 4: Smooth Classical Digital Clay Bust + Symmetry Dots -------------

fn build_sculpt_scene() -> (Document, History, DVec3) {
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

    // Classical sculpted terracotta bust: purely C-infinity smooth transitions
    // (cranium -> face -> jaw -> graceful neck -> flared shoulders!)
    let mut mesh = kreate_mesh::primitives::uv_sphere(1.0, 128, 96);
    for p in mesh.positions_mut() {
        let u = *p; // unit sphere, facing -Y, Z up
        let mut q = u;

        // Vertical proportion: elongated classical head + neck + shoulders
        let head_w = 0.86 - 0.14 * smoothstep(0.15, -0.58, u.z);
        let head_d = 0.96 - 0.10 * smoothstep(0.10, -0.55, u.z);
        q.x *= head_w;
        q.y *= head_d;
        q.z *= 1.18;

        // Smooth neck pinch & shoulder flare below chin (no discontinuity!)
        let neck_band = smoothstep(-0.42, -0.68, u.z) * (1.0 - smoothstep(-0.74, -0.94, u.z));
        let shoulder_flare = smoothstep(-0.72, -0.98, u.z);
        let nx_scale = 1.0 - 0.44 * neck_band + 0.52 * shoulder_flare;
        let ny_scale = 1.0 - 0.38 * neck_band + 0.16 * shoulder_flare;
        q.x *= nx_scale;
        q.y *= ny_scale;
        q.z -= 0.36 * smoothstep(-0.50, -1.0, u.z);
        // Shift neck slightly back (+Y) relative to chin for natural posture
        q.y += 0.14 * smoothstep(-0.46, -0.78, u.z);

        // Front-facing mask (-Y side)
        let front = smoothstep(-0.15, -0.65, u.y);

        // Forehead & brow ridge
        let brow =
            (-((u.z - 0.24).powi(2) / 0.013) - ((u.x.abs() - 0.20).powi(2) / 0.085)).exp() * front;
        q.y -= 0.125 * brow;

        // Deep smooth eye sockets
        let eye =
            (-((u.x.abs() - 0.27).powi(2) / 0.019) - ((u.z - 0.12).powi(2) / 0.011)).exp() * front;
        q.y += 0.165 * eye;

        // Subtle eyeball/eyelid contour inside socket
        let lid =
            (-((u.x.abs() - 0.27).powi(2) / 0.008) - ((u.z - 0.115).powi(2) / 0.004)).exp() * front;
        q.y -= 0.055 * lid;

        // Sculpted nose bridge, tip & nostrils
        let nose_bridge = (-(u.x.powi(2) / 0.0075) - ((u.z - 0.04).powi(2) / 0.038)).exp() * front;
        let nose_tip = (-(u.x.powi(2) / 0.010) - ((u.z + 0.09).powi(2) / 0.0085)).exp() * front;
        let alar = (-((u.x.abs() - 0.105).powi(2) / 0.0038) - ((u.z + 0.11).powi(2) / 0.0038))
            .exp()
            * front;
        q.y -= 0.21 * nose_bridge + 0.20 * nose_tip + 0.065 * alar;

        // High cheekbones & gentle jaw definition
        let cheek =
            (-((u.x.abs() - 0.44).powi(2) / 0.038) - ((u.z + 0.03).powi(2) / 0.028)).exp() * front;
        q.x += u.x.signum() * 0.085 * cheek;
        q.y -= 0.11 * cheek;

        // Upper & lower sculpted lips + mouth crease
        let upper_lip = (-(u.x.powi(2) / 0.025) - ((u.z + 0.24).powi(2) / 0.0032)).exp() * front;
        let mouth_cut = (-(u.x.powi(2) / 0.024) - ((u.z + 0.275).powi(2) / 0.0012)).exp() * front;
        let lower_lip = (-(u.x.powi(2) / 0.022) - ((u.z + 0.31).powi(2) / 0.0038)).exp() * front;
        let chin = (-(u.x.powi(2) / 0.026) - ((u.z + 0.43).powi(2) / 0.015)).exp() * front;
        q.y -= 0.105 * upper_lip + 0.095 * lower_lip + 0.135 * chin;
        q.y += 0.065 * mouth_cut;

        // Subtle sculpted ear forms on +/-X sides
        let ear = (-((u.x.abs() - 0.85).powi(2) / 0.028)
            - ((u.z + 0.02).powi(2) / 0.030)
            - ((u.y - 0.06).powi(2) / 0.018))
            .exp();
        q.x += u.x.signum() * 0.095 * ear;

        // Subtle smooth classical hair crown
        let crown = smoothstep(0.24, 0.56, u.z);
        let wave = (u.x * 9.0 + u.y * 5.0).sin() * 0.012 + (u.y * 8.0).cos() * 0.008;
        q += u * (0.032 * crown + wave * crown);

        *p = q * 0.115 + Vec3::new(0.0, 0.0, 0.22);
    }
    smooth_shade(&mut mesh);

    // Find exact surface vertex near right cheekbone (+X) for crisp symmetry dots!
    let target = Vec3::new(0.054, -0.088, 0.215);
    let hover_v = mesh
        .positions()
        .iter()
        .min_by(|a, b| {
            a.distance_squared(target)
                .total_cmp(&b.distance_squared(target))
        })
        .copied()
        .unwrap_or(target);

    let bust = doc.add_mesh_object("Classical Clay Bust", mesh);
    assign_mat(
        &mut doc,
        bust,
        Material {
            name: "Terracotta Sculpt Clay".into(),
            base_color: Srgb::new(0.74, 0.43, 0.30).as_reflectance(),
            metallic: 0.0,
            roughness: 0.46,
            layers: kreate_scene::shader::SurfaceLayers {
                coat: 0.15,
                coat_roughness: 0.35,
                ..Default::default()
            },
            ..Default::default()
        },
    );

    // Dark slate museum pedestal under the bust
    let mut plinth_mesh = kreate_mesh::primitives::cylinder(0.082, 0.048, 64);
    for p in plinth_mesh.positions_mut() {
        p.z += 0.024;
    }
    smooth_shade(&mut plinth_mesh);
    let plinth = doc.add_mesh_object("Sculptor Plinth", plinth_mesh);
    assign_mat(
        &mut doc,
        plinth,
        physical_mat("granite", "Dark Granite Plinth"),
    );

    doc.selection.clear();
    doc.selection.add(bust);
    doc.selection.active = Some(bust);

    let mut reg = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut reg);
    run_op(
        &reg,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.select",
        &[
            ("name", V::Text("Classical Clay Bust".into())),
            ("extend", V::Bool(false)),
        ],
    );

    (doc, h, hover_v.as_dvec3())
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

// --- Scene 6: Articulated Humanoid Robot Rig (FIXED Bone Parenting!) ---------

fn build_humanoid_scene(phase: f64) -> (Document, History, ObjectId, DVec3) {
    let h = History::new();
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

    // 1. Build articulated humanoid armature in REST POSE first!
    let mut arm = Armature::new("HumanoidRig");
    arm.in_front = true;
    arm.bones.clear();
    let add_b = |arm: &mut Armature,
                 name: &str,
                 parent: Option<&str>,
                 head: DVec3,
                 tail: DVec3,
                 connected: bool| {
        let p_idx = parent.and_then(|p| arm.bone_index(p));
        arm.add_bone(Bone {
            name: name.into(),
            parent: p_idx,
            head,
            tail,
            connected,
            ..Default::default()
        });
    };

    add_b(
        &mut arm,
        "Hips",
        None,
        DVec3::new(0.0, 0.0, 0.92),
        DVec3::new(0.0, 0.0, 1.08),
        false,
    );
    add_b(
        &mut arm,
        "Chest",
        Some("Hips"),
        DVec3::new(0.0, 0.0, 1.08),
        DVec3::new(0.0, 0.0, 1.44),
        true,
    );
    add_b(
        &mut arm,
        "Head",
        Some("Chest"),
        DVec3::new(0.0, 0.0, 1.46),
        DVec3::new(0.0, 0.0, 1.70),
        false,
    );

    for (suf, sx) in [(".L", 1.0), (".R", -1.0)] {
        add_b(
            &mut arm,
            &format!("UpperArm{suf}"),
            Some("Chest"),
            DVec3::new(sx * 0.22, 0.0, 1.38),
            DVec3::new(sx * 0.48, 0.0, 1.32),
            false,
        );
        add_b(
            &mut arm,
            &format!("Forearm{suf}"),
            Some(&format!("UpperArm{suf}")),
            DVec3::new(sx * 0.48, 0.0, 1.32),
            DVec3::new(sx * 0.72, 0.0, 1.30),
            true,
        );
        add_b(
            &mut arm,
            &format!("Hand{suf}"),
            Some(&format!("Forearm{suf}")),
            DVec3::new(sx * 0.72, 0.0, 1.30),
            DVec3::new(sx * 0.84, 0.0, 1.30),
            true,
        );
        add_b(
            &mut arm,
            &format!("Thigh{suf}"),
            Some("Hips"),
            DVec3::new(sx * 0.12, 0.0, 0.90),
            DVec3::new(sx * 0.13, 0.0, 0.48),
            false,
        );
        add_b(
            &mut arm,
            &format!("Shin{suf}"),
            Some(&format!("Thigh{suf}")),
            DVec3::new(sx * 0.13, 0.0, 0.48),
            DVec3::new(sx * 0.13, 0.0, 0.06),
            true,
        );
        add_b(
            &mut arm,
            &format!("Foot{suf}"),
            Some(&format!("Shin{suf}")),
            DVec3::new(sx * 0.13, 0.0, 0.06),
            DVec3::new(sx * 0.13, -0.15, 0.02),
            true,
        );
    }

    let arm_id = doc.add_armature(arm);
    // Add rig in REST pose BEFORE parenting meshes so parent_inverse matches rest!
    let rig = doc.add_object(Object::new("Atlas Humanoid", ObjectData::Armature(arm_id)));

    let armor_white = doc.add_material(physical_mat("car_paint_white", "Titanium Ceramic Armor"));
    let joint_cobalt = doc.add_material(physical_mat(
        "anodized_aluminum_blue",
        "Cobalt Actuator Housing",
    ));
    let joint_dark = doc.add_material(physical_mat(
        "anodized_aluminum_black",
        "Carbon Servo Joint",
    ));
    let visor_cyan = doc.add_material(Material {
        name: "Cyan Optic Visor".into(),
        base_color: Srgb::new(0.10, 0.88, 1.0).as_reflectance(),
        emission: Srgb::new(0.18, 0.92, 1.0).as_reflectance(),
        emission_strength: 6.0,
        roughness: 0.10,
        ..Default::default()
    });

    let (_, arm_ref) = doc.armature_of(rig).unwrap();
    let bone_frames: Vec<(String, kreate_math::DAffine3, f64)> = arm_ref
        .bones
        .iter()
        .map(|b| (b.name.clone(), b.rest(), b.length()))
        .collect();

    let add_limb = |doc: &mut Document,
                    name: &str,
                    bone: &str,
                    sx: f32,
                    sy: f32,
                    sz: f32,
                    mat: kreate_scene::document::MaterialId| {
        let (_, frame, len) = bone_frames.iter().find(|(n, _, _)| n == bone).unwrap();
        let mut m = kreate_mesh::primitives::cube(2.0);
        for p in m.positions_mut() {
            *p = Vec3::new(p.x * sx, (p.y + 1.0) * 0.5 * (*len as f32) * sy, p.z * sz);
        }
        let mid = doc.add_mesh(m);
        doc.set_mesh_slot(mid, 0, Some(mat));
        let mut obj = Object::new(name, ObjectData::Mesh(mid));
        obj.transform = kreate_math::DTransform::from_affine(*frame);
        let oid = doc.add_object(obj);
        doc.set_parent_bone(oid, rig, bone).expect("bone parent");
    };

    let add_joint_sphere = |doc: &mut Document,
                            name: &str,
                            bone: &str,
                            radius: f32,
                            mat: kreate_scene::document::MaterialId| {
        let (_, frame, _) = bone_frames.iter().find(|(n, _, _)| n == bone).unwrap();
        let mut m = kreate_mesh::primitives::uv_sphere(radius, 24, 16);
        smooth_shade(&mut m);
        let mid = doc.add_mesh(m);
        doc.set_mesh_slot(mid, 0, Some(mat));
        let mut obj = Object::new(name, ObjectData::Mesh(mid));
        obj.transform = kreate_math::DTransform::from_affine(*frame);
        let oid = doc.add_object(obj);
        doc.set_parent_bone(oid, rig, bone).expect("bone parent");
    };

    add_limb(
        &mut doc,
        "Pelvis Chassis",
        "Hips",
        0.145,
        0.94,
        0.095,
        joint_dark,
    );
    add_limb(
        &mut doc,
        "Torso Armor",
        "Chest",
        0.195,
        0.92,
        0.125,
        armor_white,
    );
    add_limb(&mut doc, "Helmet", "Head", 0.105, 0.88, 0.11, armor_white);
    // Glowing Cyan Visor on Head
    {
        let (_, frame, len) = bone_frames.iter().find(|(n, _, _)| n == "Head").unwrap();
        let mut m = kreate_mesh::primitives::cube(2.0);
        for p in m.positions_mut() {
            *p = Vec3::new(
                p.x * 0.096,
                (*len as f32) * 0.54 + p.y * 0.032,
                0.108 + p.z * 0.022,
            );
        }
        let mid = doc.add_mesh(m);
        doc.set_mesh_slot(mid, 0, Some(visor_cyan));
        let mut obj = Object::new("Optic Visor", ObjectData::Mesh(mid));
        obj.transform = kreate_math::DTransform::from_affine(*frame);
        let oid = doc.add_object(obj);
        doc.set_parent_bone(oid, rig, "Head").unwrap();
    }

    for suf in [".L", ".R"] {
        add_joint_sphere(
            &mut doc,
            &format!("Shoulder Servo{suf}"),
            &format!("UpperArm{suf}"),
            0.068,
            joint_dark,
        );
        add_limb(
            &mut doc,
            &format!("UpperArm Plate{suf}"),
            &format!("UpperArm{suf}"),
            0.054,
            0.88,
            0.054,
            armor_white,
        );
        add_joint_sphere(
            &mut doc,
            &format!("Elbow Servo{suf}"),
            &format!("Forearm{suf}"),
            0.054,
            joint_dark,
        );
        add_limb(
            &mut doc,
            &format!("Forearm Plate{suf}"),
            &format!("Forearm{suf}"),
            0.046,
            0.88,
            0.046,
            joint_cobalt,
        );
        add_limb(
            &mut doc,
            &format!("Hand Manipulator{suf}"),
            &format!("Hand{suf}"),
            0.038,
            0.88,
            0.026,
            armor_white,
        );
        add_joint_sphere(
            &mut doc,
            &format!("Hip Servo{suf}"),
            &format!("Thigh{suf}"),
            0.072,
            joint_dark,
        );
        add_limb(
            &mut doc,
            &format!("Thigh Actuator{suf}"),
            &format!("Thigh{suf}"),
            0.072,
            0.90,
            0.072,
            armor_white,
        );
        add_joint_sphere(
            &mut doc,
            &format!("Knee Servo{suf}"),
            &format!("Shin{suf}"),
            0.062,
            joint_dark,
        );
        add_limb(
            &mut doc,
            &format!("Shin Guard{suf}"),
            &format!("Shin{suf}"),
            0.058,
            0.90,
            0.062,
            joint_cobalt,
        );
        add_limb(
            &mut doc,
            &format!("Foot Boot{suf}"),
            &format!("Foot{suf}"),
            0.066,
            0.96,
            0.042,
            armor_white,
        );
    }

    // 2. NOW apply the animated pose — every parented mesh tracks its bone accurately!
    let wave = phase.sin();
    let cos_p = phase.cos();
    let rig_obj = doc.object_mut(rig).unwrap();
    rig_obj.pose.entry("Hips").transform.translation =
        DVec3::new(0.03 * wave, 0.0, 0.015 * cos_p.abs());
    rig_obj.pose.entry("Chest").transform.rotation =
        DQuat::from_rotation_z(0.10 * wave) * DQuat::from_rotation_x(-0.06);
    rig_obj.pose.entry("Head").transform.rotation = DQuat::from_rotation_z(-0.14 * wave);
    // Left arm raised in an expressive greeting/wave!
    rig_obj.pose.entry("UpperArm.L").transform.rotation =
        DQuat::from_rotation_y(-0.55 - 0.12 * wave) * DQuat::from_rotation_z(-0.28);
    rig_obj.pose.entry("Forearm.L").transform.rotation =
        DQuat::from_rotation_z(-0.92 + 0.36 * wave);
    rig_obj.pose.entry("Forearm.L").selected = true;
    rig_obj.pose.active = Some("Forearm.L".into());
    // Right arm relaxed athletic guard
    rig_obj.pose.entry("UpperArm.R").transform.rotation =
        DQuat::from_rotation_y(0.95) * DQuat::from_rotation_x(-0.22 * wave);
    rig_obj.pose.entry("Forearm.R").transform.rotation = DQuat::from_rotation_z(0.55);
    // Subtle athletic stance in legs
    rig_obj.pose.entry("Thigh.L").transform.rotation = DQuat::from_rotation_x(-0.14 + 0.08 * wave);
    rig_obj.pose.entry("Shin.L").transform.rotation = DQuat::from_rotation_x(0.22);
    rig_obj.pose.entry("Thigh.R").transform.rotation = DQuat::from_rotation_x(0.12 - 0.08 * wave);
    rig_obj.pose.entry("Shin.R").transform.rotation = DQuat::from_rotation_x(0.16);

    // Keyframe action for Dope Sheet & Timeline
    let mut action = Action::new("WaveCycle");
    for bone_name in [
        "Hips",
        "Chest",
        "UpperArm.L",
        "Forearm.L",
        "Thigh.L",
        "Thigh.R",
    ] {
        for f in [1.0, 12.0, 24.0, 36.0, 48.0] {
            for c in 0..4u8 {
                action
                    .curve_mut(&bone_path(bone_name, "rotation_quaternion"), c)
                    .insert(f, if c == 0 { 1.0 } else { 0.15 }, Interpolation::Bezier);
            }
        }
    }
    action.select_all_with(|_| false);
    action.select_range(
        Some(&bone_path("Forearm.L", "rotation_quaternion")),
        12.0,
        24.0,
        true,
    );
    let act_id = doc.add_action(action);
    doc.object_mut(rig).unwrap().action = Some(act_id);

    let frame = 1.0 + (phase / std::f64::consts::TAU) * 47.0;
    doc.playback.fps = 24.0;
    doc.playback.start = 1;
    doc.playback.end = 48;
    doc.playback.frame = frame;

    let posed = doc.posed_bones(rig);
    let (_, arm_ref) = doc.armature_of(rig).unwrap();
    let fa_idx = arm_ref.bone_index("Forearm.L").unwrap();
    let gizmo_pos = posed[fa_idx].translation;

    doc.selection.clear();
    doc.selection.add(rig);
    doc.selection.active = Some(rig);

    (doc, h, rig, gizmo_pos)
}

#[test]
#[ignore]
fn generate_screenshots_and_frames() {
    generate_screenshots();
    generate_people();
    generate_gif_frames();
}

#[test]
#[ignore]
fn generate_screenshots() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let shots_dir = repo_root.join("screenshots");

    // =========================================================================
    // 1. Render all 8 Full-HD (1920 x 1080) Repository Screenshots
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
            },
            &shots_dir.join("02-rendered.png"),
            |state| {
                state.switch_workspace(3); // Shading workspace (Viewport + Shader Graph + Properties)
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
            },
            &shots_dir.join("03-ai-assistant.png"),
            |state| {
                use kreate_ui::chat::{ChatAccount, ChatMessage, ChatRole};
                state.switch_workspace(5); // Scripting workspace: Viewport + AI Chat + Live Script Console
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
            },
            &shots_dir.join("04-edit-mode.png"),
            |state| {
                state.switch_workspace(2); // UV Editing workspace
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

    // 05-sculpt.png — Classical Digital Clay Sculpting with Live X-Symmetry
    {
        let (doc, h, hover) = build_sculpt_scene();
        let rot = DQuat::from_rotation_z(-0.34) * DQuat::from_rotation_x(1.40);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Sculpt,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.0, 0.0, 0.205),
                radius: 0.155,
                rotation: rot,
                ortho: false,
                title: "*classical_bust.kreate",
            },
            &shots_dir.join("05-sculpt.png"),
            |state| {
                state.sculpt.mirror_x = true;
                state.sculpt_hover_world = Some(hover);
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
                        expression: "width / 6".into(),
                        row: ext_row,
                    });
                }
            },
        );
    }

    // 07-drawing-print.png — 3D Print Bed Check & Engineering Drawing Sheet (Multi-Page PDF + GD&T)
    {
        let (mut doc, h, _, _) = build_mechanical_scene(&r, 0.14);
        // Select Baseplate so Mesh Check + Print Bed fit readout shows 200 x 124 x 10 mm!
        let plate_id = doc
            .objects()
            .find(|(_, o)| o.name.starts_with("Baseplate"))
            .map(|(id, _)| id)
            .expect("baseplate");
        doc.selection.clear();
        doc.selection.add(plate_id);
        doc.selection.active = Some(plate_id);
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
                centre: DVec3::new(-0.020, 0.0, 0.055),
                radius: 0.185,
                rotation: rot,
                ortho: false,
                title: "gearbox_production.kreate",
            },
            &shots_dir.join("07-drawing-print.png"),
            |state| {
                state.print_bed_preset = 1; // 256 x 256 x 256 mm
                state.show_print_bed = true;
                state.mesh_check = Some((plate_id, [0; 8])); // Watertight / clean!
                state.sheet.open = true;
                state.sheet.paper = 1; // A3
                state.sheet.landscape = true;
                state.sheet.third_angle = true;
                state.sheet.iso = true;
                state.sheet.section = true;
                state.sheet.multi_page = true;
                state.sheet.detail_enabled = true;
                state.sheet.detail_scale = 2.0;
                state.sheet.gdt_rows = vec![kreate::shell::SheetGdtRow {
                    symbol: 2, // Perpendicularity (ISO 1101)
                    tolerance_mm: 0.05,
                    material_condition: 1, // (M)
                    datum: "A".into(),
                }];
                state.sheet.title = "Helical Gearbox 3:2".into();
                state.sheet.number = "KR-2026-042".into();
                state.sheet.material = "6061-T6 / C360 Brass".into();
                state.sheet.author = "MinaryHub".into();
                state.sheet.date = "2026-12-27".into();
            },
        );
    }

    // 08-humanoid.png — Articulated Humanoid Rigging, Pose Mode & Dope Sheet
    {
        let (doc, h, _, gizmo_pos) = build_humanoid_scene(0.75);
        let rot = DQuat::from_rotation_z(-0.34) * DQuat::from_rotation_x(1.38);
        hd.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Pose,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.06, 0.0, 0.90),
                radius: 0.78,
                rotation: rot,
                ortho: false,
                title: "atlas_humanoid.kreate",
            },
            &shots_dir.join("08-humanoid.png"),
            |state| {
                state.switch_workspace(4); // Animation workspace (Dope Sheet + Timeline)
                let areas: Vec<_> = state.screen().areas().iter().map(|(a, _)| *a).collect();
                for area in areas {
                    state.set_properties_tab(area, kreate::shell::PropertiesTab::Bone);
                }
                state.tools.transform_gizmo = 2; // 3D Rotate Gizmo on active bone!
                state.gizmo_target = Some((gizmo_pos, world_basis()));
            },
        );
    }
}

/// 09-people.png: three people from `object.add_human`, and the panel their
/// sliders are in.
#[test]
#[ignore]
fn generate_people() {
    let shots_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../screenshots");
    let mut hd = MediaRig::new(1920, 1080).expect("GPU adapter available");
    let mut r = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut r);
    let mut doc = Document::new();
    let mut h = History::new();
    for line in [
        "kreate.ops.object.add_human(gender=1, age=68, weight=0.6, beard=0.9, \
         hair_color=(0.55, 0.53, 0.5), european=1, asian=0, african=0, nose_hump=0.6, \
         face_age=0.8, skin_color=(0.5, 0.3, 0.22), location=(-0.62, 0.35, 0))",
        "kreate.ops.object.add_human(gender=1, age=30, muscle=0.75, african=1, asian=0, \
         european=0, skin_color=(0.11, 0.05, 0.03), lip_color=(0.16, 0.05, 0.04), \
         hair_color=(0.01, 0.01, 0.01), beard=0.35, location=(0.6, 0.35, 0))",
        "kreate.ops.object.add_human(gender=0, age=27, asian=1, european=0, african=0, \
         hair_color=(0.02, 0.015, 0.012), skin_color=(0.58, 0.36, 0.26), mouth_corners=0.4)",
    ] {
        let call = kreate_ops::script::parse_call(&r, line).expect("it reads");
        h.dispatch(
            &r,
            &mut doc,
            &Context { mode: Mode::Object },
            call.op_id,
            &call.params,
        )
        .expect("a person");
    }
    // Changed once in the panel, which is what is open then.
    let line = doc.selection.active.and_then(|id| doc.object(id));
    let line = line.and_then(|o| o.generator.clone()).expect("a line");
    run_op(
        &r,
        &mut h,
        &mut doc,
        Mode::Object,
        "object.human_set",
        &[("call", V::Text(line))],
    );
    let rot = DQuat::from_rotation_z(0.12) * DQuat::from_rotation_x(1.5);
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
            centre: DVec3::new(0.0, 0.1, 1.42),
            radius: 0.42,
            rotation: rot,
            ortho: false,
            title: "people.kreate",
        },
        &shots_dir.join("09-people.png"),
        |state| {
            let areas: Vec<_> = state.screen().areas().iter().map(|(a, _)| *a).collect();
            for area in areas {
                state.set_properties_tab(area, kreate::shell::PropertiesTab::Object);
            }
        },
    );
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
            },
            &gears_dir.join(format!("frame-{i:03}.png")),
            |state| {
                state.tools.transform_gizmo = 1;
                state.gizmo_target = Some((pivot, world_basis()));
            },
        );
    }

    // GIF 2: `humanoid` — 20-frame seamless articulated humanoid pose & timeline loop
    let hum_dir = frames_root.join("humanoid");
    let hum_frames = 20usize;
    for i in 0..hum_frames {
        let t = i as f64 / hum_frames as f64;
        let phase = t * std::f64::consts::TAU;
        let (doc, h, _, gizmo_pos) = build_humanoid_scene(phase);
        let rot = DQuat::from_rotation_z(-0.34 + 0.16 * phase.sin())
            * DQuat::from_rotation_x(1.38 + 0.04 * phase.cos());
        anim.render_to_png(
            &ShotSpec {
                doc: &doc,
                history: &h,
                locale: "en",
                mode: Mode::Pose,
                edit_mode: false,
                shading: ShadingMode::Material,
                path_trace: false,
                samples: STILL,
                studio_preset: Some(StudioPreset::Studio),
                centre: DVec3::new(0.06, 0.0, 0.90),
                radius: 0.78,
                rotation: rot,
                ortho: false,
                title: "atlas_humanoid.kreate",
            },
            &hum_dir.join(format!("frame-{i:03}.png")),
            |state| {
                state.switch_workspace(4);
                let areas: Vec<_> = state.screen().areas().iter().map(|(a, _)| *a).collect();
                for area in areas {
                    state.set_properties_tab(area, kreate::shell::PropertiesTab::Bone);
                }
                state.tools.transform_gizmo = 2;
                state.gizmo_target = Some((gizmo_pos, world_basis()));
            },
        );
    }

    // GIF 3: `overview` — 24-frame Parametric 2D Sketch -> 3D Extrude -> Live Resize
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
