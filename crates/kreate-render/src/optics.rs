//! Real-time scene-linear HDR optical post-processing & colour grading pass:
//! 16-tap Bokeh Depth of Field, Anamorphic Bloom glare control, radial
//! Chromatic Aberration, Optical Vignette, Photographic Film Grain, and
//! Lift/Gamma/Gain + Contrast + Saturation colour grading.
//!
//! Runs with zero GPU cost when [`OpticsSettings::is_neutral`] is true.

const SOURCE: &str = include_str!("shaders/optics.wgsl");

/// The shader source, for the backend portability tests.
pub fn source() -> &'static str {
    SOURCE
}

/// User-facing optical post-processing and colour grading parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpticsSettings {
    /// Enable real-time Bokeh Depth of Field in lit viewport mode.
    pub dof_enabled: bool,
    /// Horizontal anamorphic glare stretch for bloom (`0.0..=1.0`).
    pub bloom_anamorphic: f32,
    /// Radial chromatic aberration shift in pixels (`0.0..=8.0`).
    pub chromatic_aberration: f32,
    /// Optical corner vignette strength (`0.0..=1.0`).
    pub vignette: f32,
    /// Photographic film grain intensity (`0.0..=1.0`).
    pub film_grain: f32,
    /// Filmic contrast around 18% middle grey (`0.25..=2.5`, neutral `1.0`).
    pub contrast: f32,
    /// Colour saturation multiplier (`0.0..=2.5`, neutral `1.0`).
    pub saturation: f32,
    /// Linear shadow lift offset (`[0, 0, 0]` neutral).
    pub lift: [f32; 3],
    /// Midtone gamma multiplier (`[1, 1, 1]` neutral).
    pub gamma: [f32; 3],
    /// Highlight gain multiplier (`[1, 1, 1]` neutral).
    pub gain: [f32; 3],
}

impl Default for OpticsSettings {
    fn default() -> Self {
        Self {
            dof_enabled: false,
            bloom_anamorphic: 0.0,
            chromatic_aberration: 0.0,
            vignette: 0.0,
            film_grain: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            lift: [0.0; 3],
            gamma: [1.0; 3],
            gain: [1.0; 3],
        }
    }
}

impl OpticsSettings {
    /// Whether the optical pass itself is an exact identity and can be skipped
    /// at zero GPU cost (note: `bloom_anamorphic` is applied in [`crate::bloom::Bloom`]).
    pub fn is_neutral(&self, has_lens: bool) -> bool {
        let dof = self.dof_enabled && has_lens;
        !dof && self.chromatic_aberration <= 1e-4
            && self.vignette <= 1e-4
            && self.film_grain <= 1e-4
            && (self.contrast - 1.0).abs() <= 1e-4
            && (self.saturation - 1.0).abs() <= 1e-4
            && self.lift.iter().all(|v| v.abs() <= 1e-4)
            && self.gamma.iter().all(|v| (*v - 1.0).abs() <= 1e-4)
            && self.gain.iter().all(|v| (*v - 1.0).abs() <= 1e-4)
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    region: [f32; 2],
    alloc: [f32; 2],
    dof: [f32; 4],
    lens: [f32; 4],
    grade: [f32; 4],
    lift: [f32; 4],
    gamma: [f32; 4],
    gain: [f32; 4],
    proj: [f32; 4],
}

pub struct Optics {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    scratch: Option<wgpu::Texture>,
    scratch_view: Option<wgpu::TextureView>,
    bind: Option<wgpu::BindGroup>,
    made_for: (u32, u32),
}

impl Optics {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("optics"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optics"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optics"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("optics"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("optics_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("optics_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::display::HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optics"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("optics params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            sampler,
            params,
            scratch: None,
            scratch_view: None,
            bind: None,
            made_for: (0, 0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        depth: &wgpu::TextureView,
        region: (u32, u32),
        alloc: (u32, u32),
        settings: OpticsSettings,
        lens: Option<crate::pathtrace::Lens>,
        near: f32,
        is_ortho: bool,
        exposure: f32,
        seed: u32,
    ) {
        if self.made_for != alloc || self.scratch.is_none() {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("optics scratch"),
                size: wgpu::Extent3d {
                    width: alloc.0.max(1),
                    height: alloc.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::display::HDR_FORMAT,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("optics"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: self.params.as_entire_binding(),
                    },
                ],
            });
            self.scratch = Some(tex);
            self.scratch_view = Some(view);
            self.bind = Some(bind);
            self.made_for = alloc;
        }
        let (dof_scale, focus) = match lens {
            Some(l) if settings.dof_enabled => {
                // Convert aperture radius (metres) to screen-space pixels of blur.
                let px = (l.radius * region.1 as f32 * 0.35).clamp(0.0, 24.0);
                (px, l.focus.max(0.01))
            }
            _ => (0.0, 1.0),
        };
        let flags = if settings.dof_enabled && lens.is_some() {
            1.0
        } else {
            0.0
        };
        let p = Params {
            region: [region.0.max(1) as f32, region.1.max(1) as f32],
            alloc: [alloc.0.max(1) as f32, alloc.1.max(1) as f32],
            dof: [dof_scale, focus, 0.05, lens.map_or(0.0, |l| l.radius)],
            lens: [
                settings.chromatic_aberration.clamp(0.0, 8.0),
                settings.vignette.clamp(0.0, 1.0),
                settings.film_grain.clamp(0.0, 1.0),
                (seed % 1024) as f32,
            ],
            grade: [
                settings.contrast.clamp(0.25, 2.5),
                settings.saturation.clamp(0.0, 2.5),
                2.0f32.powf(exposure),
                flags,
            ],
            lift: [settings.lift[0], settings.lift[1], settings.lift[2], 0.0],
            gamma: [settings.gamma[0], settings.gamma[1], settings.gamma[2], 0.0],
            gain: [settings.gain[0], settings.gain[1], settings.gain[2], 0.0],
            proj: [near.max(1e-4), if is_ortho { 1.0 } else { 0.0 }, 0.0, 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&p));
    }

    /// Copies the active region of `picture` into `scratch` and runs the
    /// optical post-processing shader back into `picture`.
    pub fn run(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        picture_tex: &wgpu::Texture,
        picture_view: &wgpu::TextureView,
        region: (u32, u32),
    ) {
        let (Some(scratch), Some(bind)) = (&self.scratch, &self.bind) else {
            return;
        };
        if region.0 == 0 || region.1 == 0 {
            return;
        }
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: picture_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: scratch,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: region.0,
                height: region.1,
                depth_or_array_layers: 1,
            },
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("optics"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, region.0 as f32, region.1 as f32, 0.0, 1.0);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn release(&mut self) {
        self.scratch = None;
        self.scratch_view = None;
        self.bind = None;
        self.made_for = (0, 0);
    }
}
