//! How much light the surfaces of a traced picture stand in, for its exposure.
//!
//! A meter held at a point adds up the lamps and the sky around it and knows
//! nothing of walls: in a room by day it reads the sun outside, and the room
//! comes out black. The samples know. Each has met a surface, and what comes
//! back from it, over the colour it has, is the light it stands in — walls,
//! blinds and all, and whether the surface is white or black.
//!
//! It is read in blocks of a few dozen pixels, so that a few samples are
//! enough, and what counts is the brighter half of them without the brightest
//! tenth: what the picture is of, and neither its dark corners nor the patch
//! of sun on the floor or the street outside the window.

use std::sync::mpsc;

/// How many blocks the longer side of a picture is cut in, at the most.
const ACROSS: u32 = 96;

/// The room there is for blocks.
const ROOM: u64 = (ACROSS * ACROSS) as u64;

/// About how many pixels are looked at.
const LOOKED_AT: f64 = 300_000.0;

/// How many times as many samples there have to be for a view to be read
/// again: what it says moves by the root of that.
const AGAIN: u32 = 8;

/// The shader, for the portability tests.
pub fn source() -> &'static str {
    include_str!("../shaders/pathtrace_meter.wgsl")
}

pub(super) struct Meter {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    blocks: wgpu::Buffer,
    /// The same, where the processor can read it.
    back: wgpu::Buffer,
    under_way: bool,
    /// How many samples the picture had when it was last read.
    asked: u32,
    /// What was read last.
    last: Option<f32>,
    done: (mpsc::Sender<Read>, mpsc::Receiver<Read>),
    /// It could not be read: the device is gone, and nothing more is asked of
    /// it.
    lost: bool,
}

/// What came back: some light or none, or nothing at all.
type Read = Result<Option<f32>, String>;

/// How a picture is cut: the block's side, the step in it, and how many there
/// are across and down.
fn cut(size: (u32, u32)) -> (u32, u32, (u32, u32)) {
    let block = size.0.max(size.1).div_ceil(ACROSS).max(8);
    let pixels = f64::from(size.0) * f64::from(size.1);
    let step = (pixels / LOOKED_AT).sqrt().ceil().max(1.0) as u32;
    (
        block,
        step.min(block / 4),
        (size.0.div_ceil(block), size.1.div_ceil(block)),
    )
}

/// What the picture's blocks come to, in lux; none where too few of them have
/// anything in them.
fn reading(blocks: &[f32]) -> Option<f32> {
    let mut lit: Vec<f32> = blocks
        .iter()
        .copied()
        .filter(|lux| lux.is_finite() && *lux >= 0.0)
        .collect();
    if lit.is_empty() || lit.len() < blocks.len() / 100 {
        return None;
    }
    lit.sort_by(f32::total_cmp);
    let from = lit.len() / 2;
    let to = (lit.len() * 9 / 10).max(from + 1);
    let mean = lit[from..to].iter().sum::<f32>() / (to - from) as f32;
    (mean > 0.0).then_some(mean)
}

impl Meter {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("path trace meter"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let entries: Vec<_> = (0u32..)
            .zip([wgpu::BufferBindingType::Uniform, read, read, write])
            .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace meter"),
            entries: &entries,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("path trace meter"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("path trace meter"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                }),
            ),
            module: &module,
            entry_point: Some("read_light"),
            compilation_options: Default::default(),
            cache: None,
        });
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            pipeline,
            layout,
            params: buffer(
                "path trace meter params",
                16,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            blocks: buffer(
                "path trace meter blocks",
                ROOM * 4,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            ),
            back: buffer(
                "path trace meter read back",
                ROOM * 4,
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            ),
            under_way: false,
            asked: 0,
            last: None,
            done: mpsc::channel(),
            lost: false,
        }
    }

    /// Another picture begins: it has not been read.
    pub(super) fn another_picture(&mut self) {
        self.asked = 0;
    }

    /// What was read last.
    pub(super) fn last(&self) -> Option<f32> {
        self.last
    }

    /// Once a frame: takes up what has come back, and has the sums read again
    /// when that would say something new, `samples` being in them.
    pub(super) fn follow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sums: [&wgpu::Buffer; 2],
        size: (u32, u32),
        samples: u32,
    ) {
        self.take_up();
        if self.lost || self.under_way || samples == 0 || samples < self.asked.saturating_mul(AGAIN)
        {
            return;
        }
        self.asked = samples;
        self.under_way = true;
        let bytes = self.read(device, queue, sums, size);
        let (back, done) = (self.back.clone(), self.done.0.clone());
        self.back
            .slice(..bytes)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                let lux = mapped.map_err(|e| e.to_string()).map(|()| {
                    let lux = reading(bytemuck::cast_slice(
                        &back.slice(..bytes).get_mapped_range(),
                    ));
                    back.unmap();
                    lux
                });
                let _ = done.send(lux);
            });
    }

    fn take_up(&mut self) {
        while let Ok(read) = self.done.1.try_recv() {
            self.under_way = false;
            self.lost |= read.is_err();
            // A view of the sky says nothing, and leaves what was known.
            self.last = read.unwrap_or_default().or(self.last);
        }
    }

    /// Reads the sums as they stand, and waits for the answer.
    pub(super) fn now(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sums: [&wgpu::Buffer; 2],
        size: (u32, u32),
    ) -> Result<Option<f32>, String> {
        if self.under_way {
            // The buffer is out with the one before.
            crate::wait::until(device, || {
                self.take_up();
                !self.under_way
            })?;
        }
        if self.lost {
            return Err("the light in the picture could not be read".into());
        }
        let bytes = self.read(device, queue, sums, size);
        crate::wait::mapped(device, &self.back, bytes).inspect_err(|_| self.lost = true)?;
        let lux = reading(bytemuck::cast_slice(
            &self.back.slice(..bytes).get_mapped_range(),
        ));
        self.back.unmap();
        Ok(lux)
    }

    /// Has the device read the blocks, and says how many bytes come back.
    fn read(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        [sum, aux]: [&wgpu::Buffer; 2],
        size: (u32, u32),
    ) -> u64 {
        let (block, step, across) = cut(size);
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&[size.0, size.1, block, step]),
        );
        let entries: Vec<_> = (0u32..)
            .zip([&self.params, sum, aux, &self.blocks])
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path trace meter"),
            layout: &self.layout,
            entries: &entries,
        });
        let bytes = u64::from(across.0) * u64::from(across.1) * 4;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("path trace meter"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("path trace meter"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(across.0.div_ceil(8), across.1.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_buffer(&self.blocks, 0, &self.back, 0, bytes);
        queue.submit([encoder.finish()]);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_is_cut_in_as_many_blocks_as_there_is_room_for() {
        for size in [(1, 1), (16, 9), (480, 270), (1920, 1080), (16384, 16384)] {
            let (block, step, (across, down)) = cut(size);
            assert!(u64::from(across) * u64::from(down) <= ROOM, "{size:?}");
            assert!(across * block >= size.0 && down * block >= size.1);
            // At the least four by four pixels of a block.
            assert!(
                step >= 1 && step * 4 <= block,
                "{size:?}: {step} of {block}"
            );
        }
    }

    #[test]
    fn neither_a_dark_corner_nor_a_patch_of_sun_is_what_the_picture_stands_in() {
        // A third in the dark, a room, and a patch of sun: the room.
        let mut blocks = vec![1.0f32; 300];
        blocks.extend(vec![1000.0; 620]);
        blocks.extend(vec![60_000.0; 80]);
        assert_eq!(reading(&blocks), Some(1000.0));
        // The sky takes no part in it, however much of the picture it is.
        blocks.extend(vec![-1.0; 9000]);
        assert_eq!(reading(&blocks), Some(1000.0));
    }

    #[test]
    fn a_picture_with_nothing_in_it_says_nothing() {
        assert_eq!(reading(&[]), None);
        assert_eq!(reading(&[-1.0; 100]), None);
        assert_eq!(reading(&[0.0; 100]), None);
        assert_eq!(reading(&[f32::NAN; 100]), None);
        // A speck in the sky is not enough to go by.
        let mut speck = vec![-1.0; 1000];
        speck[7] = 500.0;
        assert_eq!(reading(&speck), None);
    }
}
