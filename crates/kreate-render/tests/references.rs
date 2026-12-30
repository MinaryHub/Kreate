//! A picture that is worked from hides the floor's lines behind it, and is
//! crossed by those in front of it.
//!
//! The lines have no depth of their own to be told by, so this takes pictures
//! and looks.

use std::sync::Arc;

use glam::{DQuat, DVec3};
use kreate_render::{Among, Camera, GpuOptions, Pixels, Projection, Reference, Viewport};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct Rig {
    device: wgpu::Device,
    queue: wgpu::Queue,
    viewport: Viewport,
}

fn rig() -> Option<Rig> {
    let opts = GpuOptions::default();
    let instance = kreate_render::Gpu::create_instance(&opts);
    let gpu = pollster::block_on(kreate_render::Gpu::new(instance, &opts, None)).ok()?;
    Some(Rig {
        viewport: Viewport::new(&gpu.device, FORMAT, SIZE, SIZE),
        device: gpu.device.clone(),
        queue: gpu.queue.clone(),
    })
}

/// A white picture two metres wide and high, its foot `foot` over the floor.
fn white(foot: f64, among: Among, opacity: f32) -> Reference {
    let at = |x: f64, z: f64| DVec3::new(x, 0.0, foot + z);
    Reference {
        pixels: Arc::new(Pixels {
            size: (4, 4),
            rgba: vec![255; 64],
        }),
        corners: [at(-1.0, 2.0), at(1.0, 2.0), at(1.0, 0.0), at(-1.0, 0.0)],
        opacity,
        among,
    }
}

/// What is seen of it from in front and a little above.
fn shoot(rig: &mut Rig, projection: Projection, picture: Reference, floor: bool) -> Vec<[u8; 4]> {
    let Rig {
        device,
        queue,
        viewport,
    } = rig;
    viewport.show_grid = floor;
    let camera = Camera {
        pivot: DVec3::ZERO,
        distance: 6.0,
        rotation: DQuat::from_rotation_x(1.1),
        projection,
        ..Camera::default()
    };
    viewport.set_references(device, queue, vec![picture]);
    viewport.prepare(device, queue, &camera, &mut []);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shot"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    viewport.render(&mut encoder, &view, &[]);
    let row = (SIZE * 4).div_ceil(256) * 256;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row * SIZE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(SIZE),
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = staging.slice(..).get_mapped_range();
    let at = |i: u32| {
        let k = (i / SIZE * row + i % SIZE * 4) as usize;
        [data[k], data[k + 1], data[k + 2], data[k + 3]]
    };
    (0..SIZE * SIZE).map(at).collect()
}

/// Of the pixels that are the picture's, how many there are, and how many of
/// them the floor's lines change.
fn crossed(
    rig: &mut Rig,
    projection: Projection,
    foot: f64,
    among: Among,
    opacity: f32,
) -> (usize, usize) {
    let mut shot = |opacity, floor| shoot(rig, projection, white(foot, among, opacity), floor);
    let nothing = shot(0.0, false);
    let without = shot(opacity, false);
    let with = shot(opacity, true);
    // Well inside it: at its rim it is mixed with what is beside it.
    let whole = without.iter().map(|p| p[1]).max().unwrap_or(0);
    let its: Vec<usize> = (0..without.len())
        .filter(|i| without[*i] != nothing[*i] && without[*i][1].abs_diff(whole) < 3)
        .collect();
    let changed = its
        .iter()
        .filter(|i| without[**i][1].abs_diff(with[**i][1]) > 3)
        .count();
    (its.len(), changed)
}

#[test]
fn a_picture_on_the_floor_hides_the_lines_behind_it() {
    let Some(mut rig) = rig() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    for projection in [Projection::Perspective, Projection::Orthographic] {
        let mut of = |foot, among, opacity| crossed(&mut rig, projection, foot, among, opacity);
        let (seen, changed) = of(0.0, Among::Surfaces, 1.0);
        assert!(seen > 500, "{projection:?}: only {seen} pixels of it");
        assert_eq!(changed, 0, "{projection:?}: lines through a picture");
        // Under the floor they are in front of it, and over all of it.
        let (seen, changed) = of(-2.0, Among::Surfaces, 1.0);
        assert!(changed * 40 > seen, "{projection:?}: {changed} of {seen}");
        // Half under it, only the lower half has them.
        let (seen, half) = of(-1.0, Among::Surfaces, 1.0);
        assert!(half > 0 && half < changed, "{half} of {seen}");
        // What is behind everything is behind the lines too, and what is over
        // everything is over them.
        assert!(of(0.0, Among::Behind, 1.0).1 > 0, "{projection:?}");
        assert_eq!(of(-2.0, Among::Over, 1.0).1, 0, "{projection:?}");
        // One that is seen through shows them, fainter.
        assert!(of(0.0, Among::Surfaces, 0.4).1 > 0, "{projection:?}");
    }
}
