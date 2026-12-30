//! Pictures stood in the scene to work from: a drawing to model to, the frame
//! a film is at. See `shaders/references.wgsl`.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::DVec3;

const SOURCE: &str = include_str!("shaders/references.wgsl");

/// The shader, for the portability tests.
pub fn source() -> &'static str {
    SOURCE
}

/// What is on one: display-referred RGBA, row by row from the top, 8 bits to
/// each.
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub size: (u32, u32),
    pub rgba: Vec<u8>,
}

/// How a picture is seen among the surfaces that are there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Among {
    /// Where it stands: what is nearer hides it.
    #[default]
    Surfaces,
    Behind,
    Over,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub pixels: Arc<Pixels>,
    /// In the world, from the top left on clockwise.
    pub corners: [DVec3; 4],
    pub opacity: f32,
    pub among: Among,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuReference {
    view_proj: [[f32; 4]; 4],
    corners: [[f32; 4]; 4],
    seen: [f32; 4],
}

/// The place on the device that one is drawn from. It is kept from one frame
/// of a film to the next, which only changes what is on it.
struct Kept {
    pixels: Arc<Pixels>,
    texture: wgpu::Texture,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    picture: wgpu::BindGroupLayout,
    scene: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

pub(crate) struct References {
    format: wgpu::TextureFormat,
    /// Made when there is first something to draw.
    pipeline: Option<Pipeline>,
    shown: Vec<Reference>,
    kept: Vec<Kept>,
}

fn write(queue: &wgpu::Queue, texture: &wgpu::Texture, pixels: &Pixels) {
    let (width, height) = pixels.size;
    queue.write_texture(
        texture.as_image_copy(),
        &pixels.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

impl References {
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            pipeline: None,
            shown: Vec::new(),
            kept: Vec::new(),
        }
    }

    /// Whether there are any to draw.
    pub fn any(&self) -> bool {
        !self.shown.is_empty()
    }

    /// Takes the pictures to draw from now on, the first the farthest back.
    /// One that has the same on it as before costs nothing.
    pub fn set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut pictures: Vec<Reference>,
    ) {
        // What the device has no room for, or what is not all there.
        let most = device.limits().max_texture_dimension_2d;
        pictures.retain(|p| {
            let (w, h) = p.pixels.size;
            let bytes = 4 * w as usize * h as usize;
            (1..=most).contains(&w) && (1..=most).contains(&h) && p.pixels.rgba.len() == bytes
        });
        self.shown = pictures;
        self.kept.truncate(self.shown.len());
        if self.shown.is_empty() {
            return;
        }
        let format = self.format;
        let pipeline = self
            .pipeline
            .get_or_insert_with(|| Pipeline::new(device, format));
        for (i, picture) in self.shown.iter().enumerate() {
            let pixels = &picture.pixels;
            if let Some(kept) = self.kept.get_mut(i) {
                if Arc::ptr_eq(&kept.pixels, pixels) {
                    continue;
                }
                if kept.pixels.size == pixels.size {
                    write(queue, &kept.texture, pixels);
                    kept.pixels = pixels.clone();
                    continue;
                }
            }
            let new = pipeline.keep(device, queue, pixels);
            match self.kept.get_mut(i) {
                Some(kept) => *kept = new,
                None => self.kept.push(new),
            }
        }
    }

    /// Puts them where the camera at `eye` sees them, which looks along
    /// `parallel` everywhere when it has no perspective.
    pub fn prepare(
        &self,
        queue: &wgpu::Queue,
        view_proj: [[f32; 4]; 4],
        eye: DVec3,
        parallel: Option<DVec3>,
    ) {
        for (picture, kept) in self.shown.iter().zip(&self.kept) {
            let among = match picture.among {
                Among::Surfaces => 0.0,
                Among::Behind => 1.0,
                Among::Over => 2.0,
            };
            let uniform = GpuReference {
                view_proj,
                corners: picture
                    .corners
                    .map(|c| (c - eye).as_vec3().extend(1.0).to_array()),
                seen: [
                    picture.opacity,
                    among,
                    eye.z as f32,
                    parallel.map_or(0.0, |way| way.z as f32),
                ],
            };
            queue.write_buffer(&kept.uniform, 0, bytemuck::bytes_of(&uniform));
        }
    }

    /// Draws them over the `region` of `target` that is the picture, against
    /// its depth: what is `after` the lines of the floor, or what is before
    /// them.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        scene_depth: &wgpu::TextureView,
        region: (u32, u32),
        after: bool,
    ) {
        let Some(p) = self.pipeline.as_ref().filter(|_| self.any()) else {
            return;
        };
        let scene = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("references' scene"),
            layout: &p.scene,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(scene_depth),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("references"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_pipeline(&p.pipeline);
        pass.set_bind_group(1, &scene, &[]);
        for kept in &self.kept {
            pass.set_bind_group(0, &kept.bind, &[]);
            // Which part it is is told by which corners are asked for.
            pass.draw(if after { 6..12 } else { 0..6 }, 0..1);
        }
    }
}

impl Pipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("references"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let texture = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let picture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("reference"),
            entries: &[
                entry(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    texture(wgpu::TextureSampleType::Float { filterable: true }),
                ),
                entry(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let scene = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("references' scene"),
            entries: &[entry(
                0,
                wgpu::ShaderStages::FRAGMENT,
                texture(wgpu::TextureSampleType::Depth),
            )],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("references"),
            bind_group_layouts: &[Some(&picture), Some(&scene)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("references"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
            label: Some("references"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            picture,
            scene,
            sampler,
        }
    }

    fn keep(&self, device: &wgpu::Device, queue: &wgpu::Queue, pixels: &Arc<Pixels>) -> Kept {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reference"),
            size: wgpu::Extent3d {
                width: pixels.size.0,
                height: pixels.size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        write(queue, &texture, pixels);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("reference"),
            size: std::mem::size_of::<GpuReference>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("reference"),
            layout: &self.picture,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Kept {
            pixels: pixels.clone(),
            texture,
            uniform,
            bind,
        }
    }
}
