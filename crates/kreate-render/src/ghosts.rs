//! A shape as it is at other frames, thin as glass round the one there is
//! now: an animator's onion skin. See `shaders/ghosts.wgsl`.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::DVec3;
use wgpu::util::DeviceExt;

const SOURCE: &str = include_str!("shaders/ghosts.wgsl");

/// The shader, for the portability tests.
pub fn source() -> &'static str {
    SOURCE
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GhostVertex {
    /// In the world's axes, from [`Ghost::from`].
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

/// One shape at one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ghost {
    /// The point of the world its vertices are measured from: near them, so
    /// that they are exact far from the origin.
    pub from: DVec3,
    pub vertices: Vec<GhostVertex>,
    /// Three to a triangle.
    pub indices: Vec<u32>,
    /// Display-referred RGBA, the interface palette. How opaque it is at its
    /// edge.
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuGhost {
    view_proj: [[f32; 4]; 4],
    from: [f32; 4],
    color: [f32; 4],
}

/// One that is on the device.
struct Kept {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

struct Pipelines {
    depth_only: wgpu::RenderPipeline,
    color: wgpu::RenderPipeline,
    ghost: wgpu::BindGroupLayout,
    scene: wgpu::BindGroupLayout,
}

pub(crate) struct Ghosts {
    format: wgpu::TextureFormat,
    /// Made when there is first something to draw.
    pipelines: Option<Pipelines>,
    shown: Option<Arc<Vec<Ghost>>>,
    kept: Vec<Kept>,
    /// A depth for them alone, as large as the picture's.
    depth: Option<((u32, u32), wgpu::TextureView)>,
}

impl Ghosts {
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            pipelines: None,
            shown: None,
            kept: Vec::new(),
            depth: None,
        }
    }

    /// Whether there are any to draw.
    pub fn any(&self) -> bool {
        !self.kept.is_empty()
    }

    /// Takes the ghosts to draw from now on. The same ones again cost nothing.
    pub fn set(&mut self, device: &wgpu::Device, ghosts: Option<&Arc<Vec<Ghost>>>) {
        let same = match (&self.shown, ghosts) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.shown = ghosts.cloned();
        self.kept.clear();
        let Some(ghosts) = ghosts else {
            self.depth = None;
            return;
        };
        let format = self.format;
        let pipelines = self
            .pipelines
            .get_or_insert_with(|| Pipelines::new(device, format));
        for ghost in ghosts.iter().filter(|g| !g.indices.is_empty()) {
            let buffer = |label, contents, usage| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
            };
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ghost"),
                size: std::mem::size_of::<GpuGhost>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ghost"),
                layout: &pipelines.ghost,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                }],
            });
            self.kept.push(Kept {
                vertices: buffer(
                    "ghost vertices",
                    bytemuck::cast_slice(&ghost.vertices),
                    wgpu::BufferUsages::VERTEX,
                ),
                indices: buffer(
                    "ghost indices",
                    bytemuck::cast_slice(&ghost.indices),
                    wgpu::BufferUsages::INDEX,
                ),
                count: ghost.indices.len() as u32,
                uniform,
                bind,
            });
        }
    }

    /// Puts them where the camera at `eye` sees them. `size` is the target's,
    /// all of it.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: [[f32; 4]; 4],
        eye: DVec3,
        size: (u32, u32),
    ) {
        let Some(ghosts) = self.shown.as_ref().filter(|_| !self.kept.is_empty()) else {
            return;
        };
        let drawn = ghosts.iter().filter(|g| !g.indices.is_empty());
        for (ghost, kept) in drawn.zip(&self.kept) {
            let from = (ghost.from - eye).as_vec3();
            let uniform = GpuGhost {
                view_proj,
                from: [from.x, from.y, from.z, 0.0],
                color: ghost.color,
            };
            queue.write_buffer(&kept.uniform, 0, bytemuck::bytes_of(&uniform));
        }
        if self.depth.as_ref().map(|(size, _)| *size) != Some(size) {
            let depth = crate::gpu::create_depth_texture(device, size.0, size.1);
            self.depth = Some((size, depth));
        }
    }

    /// Draws them over the `region` of `target` that is the picture, against
    /// its depth.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        scene_depth: &wgpu::TextureView,
        region: (u32, u32),
    ) {
        let (Some(pipelines), Some((_, depth))) = (&self.pipelines, &self.depth) else {
            return;
        };
        if self.kept.is_empty() {
            return;
        }
        let scene = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ghosts' scene"),
            layout: &pipelines.scene,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(scene_depth),
            }],
        });
        for ghost in &self.kept {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ghost"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(crate::gpu::DEPTH_CLEAR as f32),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(0.0, 0.0, region.0 as f32, region.1 as f32, 0.0, 1.0);
            pass.set_bind_group(0, &ghost.bind, &[]);
            pass.set_bind_group(1, &scene, &[]);
            pass.set_vertex_buffer(0, ghost.vertices.slice(..));
            pass.set_index_buffer(ghost.indices.slice(..), wgpu::IndexFormat::Uint32);
            for pipeline in [&pipelines.depth_only, &pipelines.color] {
                pass.set_pipeline(pipeline);
                pass.draw_indexed(0..ghost.count, 0, 0..1);
            }
        }
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ghosts"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let layout = |label, visibility, ty| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility,
                    ty,
                    count: None,
                }],
            })
        };
        let ghost = layout(
            "ghost",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        );
        let scene = layout(
            "ghosts' scene",
            wgpu::ShaderStages::FRAGMENT,
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        );
        let both = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ghosts"),
            bind_group_layouts: &[Some(&ghost), Some(&scene)],
            immediate_size: 0,
        });
        let pipeline = |label, mask, depth| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&both),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<GhostVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(depth),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let nearest = crate::gpu::depth_write_state();
        let there = wgpu::DepthStencilState {
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Equal),
            ..crate::gpu::depth_write_state()
        };
        Self {
            depth_only: pipeline("ghost depth", wgpu::ColorWrites::empty(), nearest),
            color: pipeline("ghost color", wgpu::ColorWrites::ALL, there),
            ghost,
            scene,
        }
    }
}
