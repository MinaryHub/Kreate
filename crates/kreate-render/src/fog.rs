//! What hangs in the air: fog, haze, or the dust a beam of light is seen in.
//!
//! The same all over, or thinner the higher. Both have a closed form for how
//! much of it is on a way, so neither view marches through it: the rasterised
//! one draws it over the finished picture by its depth (`fog_pass.wgsl`), a few
//! places along each ray looked at for each lamp, and the path tracer has its
//! rays stopped by it. The same arithmetic does for both, in `fog.wgsl`.

/// Fog, in the renderer's terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// What part of the light a metre of it takes, where it is thickest.
    pub thickness: f32,
    /// How much higher it is a third as thick, in metres. Nought is as thick
    /// everywhere under `top`.
    pub height: f32,
    /// The height it lies from, in the world.
    pub base: f64,
    /// Where it ends, in the world.
    pub top: f64,
    /// What part of the light it meets it sends on.
    pub color: [f32; 3],
    /// How far forward it scatters, from -0.9 to 0.9.
    pub ahead: f32,
}

impl Fog {
    /// How thick it is at a height, in light lost to a metre.
    pub fn at(&self, z: f64) -> f64 {
        if z > self.top {
            return 0.0;
        }
        let over = (z - self.base).max(0.0);
        let thinner = match self.height > 0.0 {
            true => (-over / f64::from(self.height)).exp(),
            false => 1.0,
        };
        f64::from(self.thickness) * thinner
    }

    /// As `shading.wgsl` reads it, about an eye at that height: `fog`, then
    /// `fog_color`. Nought all through where there is none.
    pub(crate) fn packed(fog: Option<&Self>, eye: f64) -> [[f32; 4]; 2] {
        let Some(f) = fog else {
            return [[0.0; 4]; 2];
        };
        let thinner = match f.height > 0.0 {
            true => 1.0 / f.height,
            false => 0.0,
        };
        [
            [
                f.thickness.max(0.0),
                thinner,
                (f.base - eye) as f32,
                f.ahead.clamp(-0.9, 0.9),
            ],
            [
                f.color[0].clamp(0.0, 1.0),
                f.color[1].clamp(0.0, 1.0),
                f.color[2].clamp(0.0, 1.0),
                // Never beyond what a shader's numbers hold.
                (f.top - eye).clamp(-1e30, 1e30) as f32,
            ],
        ]
    }
}

/// The rasterised view's fog: a pass over the lit picture, made when there is
/// first any.
pub(crate) struct FogPass {
    pipeline: wgpu::RenderPipeline,
}

/// Its shader, for the portability tests too.
pub fn source() -> String {
    format!(
        "{}\n{}",
        crate::shading::shader_source(),
        include_str!("shaders/fog_pass.wgsl")
    )
}

impl FogPass {
    /// `shading` is the layout of the shading library's group.
    pub fn new(device: &wgpu::Device, shading: &wgpu::BindGroupLayout) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fog"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fog"),
            bind_group_layouts: &[None, None, Some(shading)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fog"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("fog_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fog_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::display::HDR_FORMAT,
                    // Its own light, and what it lets by of what is there.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::SrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }

    /// Draws it over `picture`, of which `size` is in use.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shading: &wgpu::BindGroup,
        picture: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fog"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture,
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
        pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, size.0, size.1);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(2, shading, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_thins_with_height_from_its_base_and_stops_at_its_top() {
        let low = Fog {
            thickness: 0.1,
            height: 2.0,
            base: 1.0,
            top: 1e30,
            color: [1.0; 3],
            ahead: 0.0,
        };
        assert!((low.at(-5.0) - 0.1).abs() < 1e-7);
        assert!((low.at(3.0) - 0.1 / std::f64::consts::E).abs() < 1e-7);
        let even = Fog {
            height: 0.0,
            top: 10.0,
            ..low
        };
        assert!((even.at(9.0) - 0.1).abs() < 1e-7);
        assert_eq!(even.at(11.0), 0.0);
        assert_eq!(Fog::packed(None, 3.0), [[0.0; 4]; 2]);
        let [fog, color] = Fog::packed(Some(&low), 3.0);
        assert_eq!(fog[1..3], [0.5, -2.0]);
        assert!(color[3] > 1e29);
    }
}
