//! The material tab's ball, drawn offscreen and saved for a look, and the
//! library's pictures for the Materials window.

use kreate::material_preview::{MaterialPreview, PreviewOf, SIZE};
use kreate::shell::materials::ATLAS_ACROSS;
use kreate_render::Gpu;
use kreate_scene::material_library::LIBRARY;

fn gpu() -> Option<Gpu> {
    let opts = kreate_render::GpuOptions::default();
    let instance = Gpu::create_instance(&opts);
    let gpu = pollster::block_on(Gpu::new(instance, &opts, None));
    if gpu.is_err() {
        eprintln!("no GPU");
    }
    gpu.ok()
}

fn renderer(gpu: &Gpu) -> egui_wgpu::Renderer {
    egui_wgpu::Renderer::new(
        &gpu.device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        egui_wgpu::RendererOptions::default(),
    )
}

/// Draws until the running mean is full, as the application does.
fn settle(gpu: &Gpu, preview: &mut MaterialPreview, doc: &kreate_scene::Document, of: PreviewOf) {
    for _ in 0..32 {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let view = kreate_math::ViewTransform::AgX;
        let drew = preview.draw(&gpu.device, &gpu.queue, &mut encoder, doc, of, view);
        gpu.queue.submit([encoder.finish()]);
        if !drew {
            break;
        }
    }
}

/// The bytes of a square picture, a row after the other.
fn pixels(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<u8> {
    let size = texture.size();
    let row = size.width * 4;
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (row * size.height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(size.height),
            },
        },
        size,
    );
    gpu.queue.submit([encoder.finish()]);
    staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = staging.slice(..).get_mapped_range().to_vec();
    data
}

/// Draws a ball of everything in the library side by side, into the assets the
/// Materials window shows: `materials.jpg`, and `materials.txt` with the ids
/// in their order. To be run when the library changes.
#[test]
#[ignore = "needs a GPU; writes the Materials window's pictures"]
fn the_librarys_pictures() {
    let Some(gpu) = gpu() else {
        return;
    };
    // Drawn larger than shown, for the edges and the grain to be smooth.
    let (side, kept) = (256, 128);
    let mut renderer = renderer(&gpu);
    let mut preview = MaterialPreview::sized(&gpu.device, &gpu.queue, &mut renderer, side);
    let doc = kreate_scene::Document::new();
    let down = (LIBRARY.len() as u32).div_ceil(ATLAS_ACROSS);
    let mut sheet = image::RgbImage::new(kept * ATLAS_ACROSS, kept * down);
    let mut ids = String::new();
    for (i, entry) in LIBRARY.iter().enumerate() {
        settle(&gpu, &mut preview, &doc, PreviewOf::Physical(entry.id));
        let data = pixels(&gpu, preview.texture());
        let ball = image::RgbaImage::from_raw(side, side, data).expect("a square");
        let ball = image::DynamicImage::ImageRgba8(ball).to_rgb8();
        let filter = image::imageops::FilterType::Triangle;
        let ball = image::imageops::resize(&ball, kept, kept, filter);
        let at = [i as u32 % ATLAS_ACROSS, i as u32 / ATLAS_ACROSS].map(|n| i64::from(n * kept));
        image::imageops::replace(&mut sheet, &ball, at[0], at[1]);
        ids.push_str(entry.id);
        ids.push('\n');
    }
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let file = std::fs::File::create(assets.join("materials.jpg")).expect("created");
    let writer = std::io::BufWriter::new(file);
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(writer, 88);
    sheet.write_with_encoder(encoder).expect("saved");
    std::fs::write(assets.join("materials.txt"), ids).expect("saved");
}

/// Draws a document material and a shelf of physical ones and tiles them
/// into `target/material-preview.png`.
#[test]
#[ignore = "needs a GPU; writes a picture to look at"]
fn shot_material_preview() {
    let Some(gpu) = gpu() else {
        return;
    };
    let mut renderer = renderer(&gpu);
    let mut doc = kreate_scene::Document::new();
    let red = doc.add_material(kreate_scene::document::Material {
        name: "Red".into(),
        base_color: kreate_math::SceneRgb::new(0.6, 0.05, 0.04),
        roughness: 0.3,
        ..Default::default()
    });
    let shown = [
        PreviewOf::Material(red),
        PreviewOf::Physical("oak"),
        PreviewOf::Physical("walnut"),
        PreviewOf::Physical("marble_white"),
        PreviewOf::Physical("granite"),
        PreviewOf::Physical("brushed_steel"),
        PreviewOf::Physical("gold"),
        PreviewOf::Physical("glass_frosted"),
    ];
    let mut preview = MaterialPreview::new(&gpu.device, &gpu.queue, &mut renderer);
    let across = 4;
    let mut sheet = image::RgbaImage::new(SIZE * across, SIZE * 2);
    for (i, of) in shown.into_iter().enumerate() {
        settle(&gpu, &mut preview, &doc, of);
        let data = pixels(&gpu, preview.texture());
        let row = SIZE * 4;
        let (ox, oy) = ((i as u32 % across) * SIZE, (i as u32 / across) * SIZE);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let at = (y * row + x * 4) as usize;
                sheet.put_pixel(
                    ox + x,
                    oy + y,
                    image::Rgba([data[at], data[at + 1], data[at + 2], 255]),
                );
            }
        }
    }
    let out =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/material-preview.png");
    sheet.save(&out).expect("saved");
    eprintln!("{}", out.display());
}
