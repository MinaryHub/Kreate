//! What a render asks of the path tracer beside what a view does: pictures
//! traced a slice at a time, one picture of things that move while the
//! shutter is open, scenes handed over again and again with little in them
//! that is new, and which mesh each pixel shows.
//!
//! The numbers compared are what the tracer has gathered, before any display
//! transform, so that two pictures that ought to be the same are held to it.

use glam::{DAffine3, DQuat, DVec3, Vec3};
use kreate_mesh::{primitives, MeshData};
use kreate_render::display::Display;
use kreate_render::fog::Fog;
use kreate_render::light_pictures::SlidePicture;
use kreate_render::lights::{Face, Falloff, PlacedLight, Slide, EVERY_CLASS};
use kreate_render::pathtrace::{serial, Gathered, PtMesh, PtPanel, PtSurface};
use kreate_render::viewport::{Draw, MaterialSource, ShadingMode, Viewport};
use kreate_render::{Camera, GpuOptions, Picture, RenderMeshCpu, TextureKind};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Not a multiple of the shader's groups of eight, either way.
const SIZE: (u32, u32) = (108, 84);

struct Gpu {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// One test at a time on the device: see `rendered.rs`.
    _turn: std::sync::MutexGuard<'static, ()>,
}

impl Gpu {
    fn keeps_time(&self) -> bool {
        let clock = wgpu::Features::TIMESTAMP_QUERY;
        self.device.features().contains(clock)
    }

    /// Another device on the same card, one that keeps no time: what a Mac in
    /// a virtual machine has, GitHub's among them.
    fn without_a_clock(self) -> Self {
        let (device, queue) =
            pollster::block_on(self.adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("a device without a clock"),
                required_features: self.device.features() - wgpu::Features::TIMESTAMP_QUERY,
                // SAFETY: as `kreate_render::Gpu` has it, for ray queries.
                experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
                required_limits: self.device.limits(),
                ..Default::default()
            }))
            .expect("a second device");
        Self {
            device,
            queue,
            ..self
        }
    }
}

/// The device, or none where the path tracer is not to be tried: see
/// `traced_gpu_or_skip!` in `rendered.rs`.
fn gpu() -> Option<Gpu> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static SHARED: std::sync::OnceLock<Option<kreate_render::Gpu>> = std::sync::OnceLock::new();
    let shared = SHARED
        .get_or_init(|| {
            let opts = GpuOptions::default();
            let instance = kreate_render::Gpu::create_instance(&opts);
            let gpu = pollster::block_on(kreate_render::Gpu::new(instance, &opts, None)).ok()?;
            let software = gpu.info.device_type == "Cpu";
            if software && std::env::var_os("KREATE_TRACE_ON_CPU").is_none() {
                eprintln!("a software device; the path tracer is not run on it");
                return None;
            }
            Some(gpu)
        })
        .clone()?;
    let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Some(Gpu {
        adapter: shared.adapter,
        device: shared.device,
        queue: shared.queue,
        _turn: turn,
    })
}

macro_rules! gpu_or_skip {
    () => {
        match gpu() {
            Some(gpu) => gpu,
            None => {
                eprintln!("no device to trace on; skipping");
                return;
            }
        }
    };
}

/// A mesh as the tracer takes it, with a number of its own.
#[derive(Clone)]
struct Solid {
    positions: Vec<[f32; 3]>,
    normals: Vec<Vec3>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    serial: u64,
}

impl Solid {
    fn of(mesh: &MeshData) -> Self {
        let cpu = RenderMeshCpu::extract(mesh);
        Self {
            positions: cpu.positions.iter().map(|p| p.0).collect(),
            normals: cpu
                .normals
                .iter()
                .map(|n| kreate_render::mesh_gpu::oct_decode(*n))
                .collect(),
            uvs: cpu.uvs.clone(),
            indices: cpu.indices.clone(),
            serial: serial(),
        }
    }

    /// Another shape with as many vertices: this one, leaning over.
    fn leaning(&self) -> Self {
        let mut out = self.clone();
        for p in &mut out.positions {
            p[0] += p[2] * 0.4;
        }
        out.serial = serial();
        out
    }

    fn at(&self, transform: DAffine3, surface: u32) -> PtMesh<'_> {
        PtMesh {
            positions: &self.positions,
            uvs: &self.uvs,
            normals: &self.normals,
            colors: &[],
            indices: &self.indices,
            transform,
            surface,
            light_class: 0,
            runs: &[],
            serial: self.serial,
        }
    }
}

fn to(x: f64, y: f64, z: f64) -> DAffine3 {
    DAffine3::from_translation(DVec3::new(x, y, z))
}

/// What the scenes here are made of: grey, red, and a lamp.
fn surfaces() -> [PtSurface; 3] {
    let flat = |base_color, roughness| PtSurface {
        base_color,
        roughness,
        ..Default::default()
    };
    [
        flat([0.7, 0.7, 0.7], 0.6),
        flat([0.7, 0.15, 0.1], 0.35),
        PtSurface {
            emission: [6000.0, 5000.0, 4000.0],
            ..flat([0.5, 0.5, 0.5], 0.5)
        },
    ]
}

fn camera() -> Camera {
    Camera {
        pivot: DVec3::new(0.0, 0.0, 0.5),
        distance: 6.0,
        rotation: DQuat::from_rotation_x(1.05),
        ..Camera::default()
    }
}

/// A view as a render has it: the path tracer's picture and nothing else.
fn view(gpu: &Gpu) -> Viewport {
    view_of(gpu, true)
}

/// The same, or one as a window has it: rasterised until it is traced.
fn view_of(gpu: &Gpu, traced_only: bool) -> Viewport {
    let mut view = Viewport::new(&gpu.device, FORMAT, 1, 1);
    view.traced_only = traced_only;
    view.path_trace_carry = false;
    view.resize(&gpu.device, SIZE.0, SIZE.1);
    view.set_render_size(SIZE.0, SIZE.1);
    view.shading = ShadingMode::Rendered;
    view.path_trace = true;
    view.path_trace_denoise = false;
    view.path_trace_noise_threshold = 0.0;
    view.show_bloom = false;
    view.show_grid = false;
    view.show_ground_shadow = false;
    view.sample_cap = Some(4096);
    view.set_world([300.0, 350.0, 450.0]);
    view.set_display(
        &gpu.queue,
        Display {
            white: [1.0; 3],
            view: kreate_math::ViewTransform::AgX,
            exposure: -12.0,
        },
    );
    let graph = kreate_scene::shader::ShaderGraph::standard(
        "grey",
        kreate_math::SceneRgb::new(0.7, 0.7, 0.7),
        0.0,
        0.6,
    );
    let compiled = kreate_shader::compile(&graph).expect("compiles");
    view.set_materials(
        &gpu.device,
        &gpu.queue,
        &[MaterialSource {
            wgsl: &compiled.wgsl,
            constants: &compiled.constants,
            pictures: &[],
            meanwhile: None,
        }],
    );
    view
}

fn hand_over(gpu: &Gpu, view: &mut Viewport, meshes: &[PtMesh<'_>]) {
    view.set_path_trace_scene(
        &gpu.device,
        &gpu.queue,
        meshes,
        &surfaces(),
        &[],
        &Default::default(),
    );
}

/// The sun: how much light a surface facing it stands in, and where it is.
const SUN: f32 = 15_000.0;
const SUN_FROM: Vec3 = Vec3::new(0.3, -0.5, 0.8);

/// One frame: what a render's thread does over and over.
fn frame(gpu: &Gpu, view: &mut Viewport) -> wgpu::Texture {
    frame_from(gpu, view, &camera())
}

fn frame_from(gpu: &Gpu, view: &mut Viewport, camera: &Camera) -> wgpu::Texture {
    frame_lit(gpu, view, camera, &[sun()])
}

fn sun() -> PlacedLight {
    PlacedLight {
        falloff: Falloff::Parallel,
        direction: -SUN_FROM.normalize(),
        amount: [SUN; 3],
        cast_shadow: true,
        ..PlacedLight::default()
    }
}

fn frame_lit(
    gpu: &Gpu,
    view: &mut Viewport,
    camera: &Camera,
    lights: &[PlacedLight],
) -> wgpu::Texture {
    frame_drawn(gpu, view, camera, lights, &mut [])
}

/// A frame of a view that has `draws` to rasterise.
fn frame_drawn(
    gpu: &Gpu,
    view: &mut Viewport,
    camera: &Camera,
    lights: &[PlacedLight],
    draws: &mut [Draw<'_>],
) -> wgpu::Texture {
    view.set_lights(&gpu.device, &gpu.queue, camera.eye(), lights);
    view.prepare(&gpu.device, &gpu.queue, camera, draws);
    let (width, height) = view.target_size();
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    view.render(
        &mut encoder,
        &target.create_view(&Default::default()),
        draws,
    );
    gpu.queue.submit([encoder.finish()]);
    target
}

/// Frames until the view has `samples`, and what they came to.
fn trace(gpu: &Gpu, view: &mut Viewport, samples: u32) -> Gathered {
    let mut frames = 0;
    while view.path_trace_samples() < samples {
        frame(gpu, view);
        frames += 1;
        assert!(frames < 10_000, "the samples never came");
    }
    read(gpu, view)
}

/// A frame's pixels, as they are shown.
fn pixels(gpu: &Gpu, frame: &wgpu::Texture) -> Vec<u8> {
    let (row, rows) = (frame.width() * 4, frame.height());
    let stride = row.next_multiple_of(256);
    let bytes = u64::from(stride * rows);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame read back"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        frame.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(rows),
            },
        },
        frame.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    kreate_render::wait::mapped(&gpu.device, &buffer, bytes).expect("reads back");
    let mapped = buffer.slice(..).get_mapped_range();
    mapped
        .chunks_exact(stride as usize)
        .flat_map(|line| line[..row as usize].to_vec())
        .collect()
}

fn read(gpu: &Gpu, view: &Viewport) -> Gathered {
    view.read_traced(&gpu.device, &gpu.queue, true)
        .expect("reads back")
}

/// What `meshes` made of `surfaces` look like from `camera`.
fn shot(
    gpu: &Gpu,
    view: &mut Viewport,
    camera: &Camera,
    lights: &[PlacedLight],
    meshes: &[PtMesh<'_>],
    surfaces: &[PtSurface],
) -> Gathered {
    view.set_path_trace_scene(
        &gpu.device,
        &gpu.queue,
        meshes,
        surfaces,
        &[],
        &Default::default(),
    );
    while view.path_trace_samples() < 256 {
        frame_lit(gpu, view, camera, lights);
    }
    read(gpu, view)
}

fn sum(c: &[f32; 3]) -> f32 {
    c[0] + c[1] + c[2]
}

/// All the light in a picture.
fn all(got: &Gathered) -> f32 {
    got.color.iter().map(sum).sum()
}

/// The mean difference between two pictures, as a part of the first's light.
fn apart(a: &[[f32; 3]], b: &[[f32; 3]]) -> f32 {
    assert_eq!(a.len(), b.len());
    let light: f32 = a.iter().map(sum).sum();
    let off: f32 = a
        .iter()
        .zip(b)
        .map(|(a, b)| (0..3).map(|i| (a[i] - b[i]).abs()).sum::<f32>())
        .sum();
    assert!(light > 0.0, "a black picture");
    off / light
}

/// A cube, a ball and a lamp over a floor.
struct Room {
    floor: Solid,
    cube: Solid,
    ball: Solid,
    lamp: Solid,
}

impl Room {
    fn new() -> Self {
        Self {
            floor: Solid::of(&primitives::grid(12.0, 4, 4)),
            cube: Solid::of(&primitives::cube(1.0)),
            ball: Solid::of(&primitives::uv_sphere(0.5, 24, 12)),
            lamp: Solid::of(&primitives::cube(0.3)),
        }
    }

    fn meshes(&self, cube: DAffine3) -> Vec<PtMesh<'_>> {
        vec![
            self.floor.at(DAffine3::IDENTITY, 0),
            self.cube.at(cube, 1),
            self.ball.at(to(1.3, 0.2, 0.5), 0),
            self.lamp.at(to(-1.0, -1.2, 1.4), 2),
        ]
    }
}

/// A sample traced a few rows at a time is the sample traced in one go, and
/// counts only when the last of its rows is in.
#[test]
fn a_picture_traced_in_slices_is_the_whole_one() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let mut view = view(&gpu);
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    let whole = trace(&gpu, &mut view, 3);
    // Rounded up to the shader's groups: twenty-four rows at a time, of
    // eighty-four, are four slices.
    view.path_trace_rows = 20;
    view.restart_accumulation();
    let mut counted = Vec::new();
    for _ in 0..12 {
        frame(&gpu, &mut view);
        counted.push(view.path_trace_samples());
    }
    assert_eq!(counted, [0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3]);
    let sliced = read(&gpu, &view);
    let off = apart(&whole.color, &sliced.color);
    assert!(off < 1e-6, "the slices are {off} off");
    assert_eq!(whole.mesh_ids, sliced.mesh_ids);
    // A sample begun in slices is finished before several are traced at once
    // again, whatever is asked for meanwhile.
    frame(&gpu, &mut view);
    assert_eq!(view.path_trace_samples(), 3);
    view.path_trace_rows = 0;
    view.path_trace_batch = 4;
    frame(&gpu, &mut view);
    assert_eq!(view.path_trace_samples(), 4);
    frame(&gpu, &mut view);
    assert_eq!(view.path_trace_samples(), 8);
    let mixed = read(&gpu, &view);
    view.restart_accumulation();
    let whole = trace(&gpu, &mut view, 8);
    let off = apart(&whole.color, &mixed.color);
    assert!(off < 1e-6, "slices and wholes together are {off} off");
}

/// A window gives its views so much of the device's time a frame. How long a
/// sample is, the device says by its own clock; and as many are traced as
/// there is time for, or as many rows of one.
#[test]
fn a_frame_traces_what_there_is_time_for() {
    let gpu = gpu_or_skip!();
    if !gpu.keeps_time() {
        return;
    }
    let room = Room::new();
    let mut view = view(&gpu);
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    let next = |view: &mut Viewport, seconds| {
        view.path_trace_seconds = Some(seconds);
        frame(&gpu, view);
        let share = view.path_trace_share();
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the frame is done");
        share
    };
    // One, as long as nothing is known of it.
    assert_eq!(next(&mut view, 60.0), 1.0);
    let after = view.path_trace_sample_time();
    assert_eq!(after, None, "said before it was asked");
    for _ in 0..3 {
        next(&mut view, 60.0);
    }
    let took = view.path_trace_sample_time();
    let took = took.expect("the device has a clock, and does not say");
    assert!(took > 0.0 && took < 60.0, "{took} s a sample");
    // Time to spare is as many as a frame ever takes; hardly any is a few
    // rows, and the sample is whole in the end.
    let most = kreate_render::pathtrace::MAX_BATCH as f32;
    assert_eq!(next(&mut view, 60.0), most);
    let before = view.path_trace_samples();
    let mut frames = 0;
    while view.path_trace_samples() == before {
        let share = next(&mut view, 1e-12);
        assert!(share < 0.15, "{share} of a sample in no time");
        frames += 1;
        assert!(frames < 100, "the sample is never whole");
    }
    assert_eq!(view.path_trace_samples(), before + 1);
    // Another view takes its own time: its first frame goes by the short of
    // what there is.
    view.restart_accumulation();
    let share = next(&mut view, 60.0);
    let fits = (0.012 / took) as f32;
    assert!(
        share <= fits.max(1.0) + 1.0,
        "{share} samples, {fits} of which fit"
    );
}

/// Where nothing says how long a sample takes, a frame traces as many pixels
/// as are never too many, whatever time there is: a small view over and over,
/// a large one in parts.
#[test]
fn a_device_without_a_clock_traces_so_many_pixels_a_frame() {
    let gpu = gpu_or_skip!().without_a_clock();
    let room = Room::new();
    let mut view = view(&gpu);
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    let most = kreate_render::pathtrace::MAX_BATCH;
    for (turn, seconds) in [60.0, 1e-12, 60.0].into_iter().enumerate() {
        view.path_trace_seconds = Some(seconds);
        frame(&gpu, &mut view);
        assert_eq!(view.path_trace_share(), most as f32);
        assert_eq!(view.path_trace_samples(), most * (turn as u32 + 1));
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the frame is done");
        assert_eq!(view.path_trace_sample_time(), None);
    }
    view.resize(&gpu.device, 1024, 1024);
    view.set_render_size(1024, 1024);
    for samples in [0, 0, 0, 1] {
        frame(&gpu, &mut view);
        assert_eq!(view.path_trace_share(), 0.25);
        assert_eq!(view.path_trace_samples(), samples);
    }
}

/// A device too slow to trace a view in one go keeps the rasterised picture on
/// show while it traces the first sample, a few rows a frame: no half of a
/// picture is seen, and what is gathered is what any other gathers.
#[test]
fn a_slow_device_traces_behind_the_picture_on_show() {
    let gpu = gpu_or_skip!();
    traces_behind(&gpu);
    if gpu.keeps_time() {
        traces_behind(&gpu.without_a_clock());
    }
}

fn traces_behind(gpu: &Gpu) {
    let room = Room::new();
    let meshes = room.meshes(to(0.0, 0.0, 0.5));
    let mut render = view(gpu);
    hand_over(gpu, &mut render, &meshes);
    let mut window = view_of(gpu, false);
    window.path_trace_seconds = Some(1e-12);
    window.path_trace_patience = 0.0;
    hand_over(gpu, &mut window, &meshes);
    let aside = Camera {
        rotation: DQuat::from_rotation_z(0.4) * camera().rotation,
        ..camera()
    };
    let samples_of = |view: &mut Viewport, camera: &Camera, samples: u32| {
        while view.path_trace_samples() < samples {
            frame_from(gpu, view, camera);
        }
        read(gpu, view)
    };
    // The first view of the scene, and one turned to when it is known how long
    // the first took.
    for (turned, camera) in [(false, camera()), (true, aside)] {
        let mut shown: Vec<Vec<u8>> = Vec::new();
        let mut frames = 0;
        let first = loop {
            let frame = frame_from(gpu, &mut window, &camera);
            if window.path_trace_samples() > 0 {
                break pixels(gpu, &frame);
            }
            if window.path_trace_preparing() {
                shown.push(pixels(gpu, &frame));
            }
            assert!(window.accumulating(), "nobody would draw it again");
            frames += 1;
            assert!(frames < 200, "the first sample is never whole");
        };
        // Where nothing says how fast a device is, it is given the whole of so
        // small a view.
        if turned && gpu.keeps_time() {
            assert!(shown.len() > 9, "traced in {} frames", shown.len());
        }
        assert!(shown.iter().all(|s| *s == shown[0]), "half of a picture");
        assert_ne!(first, shown[0], "the traced picture is never shown");
        assert!(!window.path_trace_preparing());
        let behind = samples_of(&mut window, &camera, 4);
        // As many: without a clock there are several more a frame.
        let whole = samples_of(&mut render, &camera, window.path_trace_samples());
        render.restart_accumulation();
        let off = apart(&whole.color, &behind.color);
        assert!(off < 1e-6, "{off} off, turned: {turned}");
    }
}

/// A scene the device has not met is begun with a little, however much time
/// there is: its driver may have made the shader in a hurry, many times slower
/// than it will be, and a device kept for seconds is taken from its program.
/// One that somebody made of the last in a step is thought to be as fast.
#[test]
fn a_scene_not_met_before_is_begun_with_a_little() {
    let gpu = gpu_or_skip!();
    if !gpu.keeps_time() {
        return;
    }
    let room = Room::new();
    let mut view = view(&gpu);
    view.resize(&gpu.device, 512, 256);
    view.set_render_size(512, 256);
    view.path_trace_seconds = Some(60.0);
    let next = |view: &mut Viewport| {
        frame(&gpu, view);
        let share = view.path_trace_share();
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the frame is done");
        share
    };
    let a_little = 32.0 / 256.0;
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    assert_eq!(next(&mut view), a_little);
    for _ in 0..12 {
        next(&mut view);
    }
    let took = view.path_trace_sample_time().expect("it has been timed");
    let edited = Room {
        cube: room.cube.leaning(),
        ..Room::new()
    };
    hand_over(&gpu, &mut view, &edited.meshes(to(0.0, 0.0, 0.5)));
    assert_eq!(view.path_trace_sample_time(), None, "of the one before");
    if took < 0.02 {
        let share = next(&mut view);
        assert!(share > 0.5, "{share} of a sample of much the same");
    }
    for _ in 0..12 {
        next(&mut view);
    }
    assert!(view.path_trace_sample_time().is_some());
    let mut many = room.meshes(to(0.0, 0.0, 0.5));
    many.extend((0..40).map(|i| room.cube.at(to(f64::from(i) * 0.1 - 2.0, 2.0, 0.5), 1)));
    hand_over(&gpu, &mut view, &many);
    assert_eq!(next(&mut view), a_little);
}

/// A picture too big for the device in one piece is traced in bands and put
/// together: the bands are the whole one's rows, passes and all. And what
/// every pixel's number says is what a denoiser or a file wants of it.
#[test]
fn a_picture_traced_in_bands_is_the_whole_one() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let mut view = view(&gpu);
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    let whole = trace(&gpu, &mut view, 4);
    let pixels = (SIZE.0 * SIZE.1) as usize;
    let mut bands: Option<Gathered> = None;
    for (y, rows) in [(0, 40), (40, 40), (80, 4)] {
        view.path_trace_tile = Some([0, y, SIZE.0, SIZE.1]);
        view.set_render_size(SIZE.0, rows);
        view.restart_accumulation();
        let band = trace(&gpu, &mut view, 4);
        assert_eq!((band.width, band.height), (SIZE.0, rows));
        match &mut bands {
            Some(above) => above.append(band),
            None => bands = Some(band),
        }
    }
    let bands = bands.expect("three of them");
    assert_eq!((bands.width, bands.height), SIZE);
    assert!(apart(&whole.color, &bands.color) < 1e-6);
    assert!(apart(&whole.albedo, &bands.albedo) < 1e-6);
    assert_eq!(whole.mesh_ids, bands.mesh_ids);
    assert_eq!(whole.material_ids, bands.material_ids);
    for (what, len) in [
        ("normal", bands.normal.len()),
        ("diffuse", bands.diffuse.len()),
        ("specular", bands.specular.len()),
        ("emission", bands.emission.len()),
        ("first", bands.first.len()),
        ("coverage", bands.coverage.len()),
    ] {
        assert_eq!(len, pixels, "{what}");
    }

    let numbers = |c: &[f32; 3]| c.iter().all(|v| v.is_finite() && *v >= 0.0);
    assert!(whole.color.iter().all(numbers), "every light is a number");
    // The floor and what stands on it fill most of the picture, and each of
    // their pixels has the surface's normal; where the view meets nothing the
    // first colour is white and there is no normal.
    let long = |v: &[f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let faced = whole
        .normal
        .iter()
        .filter(|v| (long(v) - 1.0).abs() < 1e-3)
        .count();
    assert!(faced > pixels / 2, "{faced} of {pixels} have a normal");
    assert!(whole.coverage.iter().all(|c| *c == 1.0));

    // Who only wants to denoise is spared the rest.
    let less = view
        .read_traced(&gpu.device, &gpu.queue, false)
        .expect("reads");
    assert_eq!(less.color.len(), (SIZE.0 * 4) as usize);
    assert!(less.diffuse.is_empty() && less.first.is_empty() && less.mesh_ids.is_empty());
}

/// While the shutter is open the picture goes on through whatever moves: it
/// is the mean of what each moment's samples show. The next picture stands on
/// its own.
#[test]
fn a_picture_held_open_is_the_mean_of_its_moments() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let (here, there) = (to(-0.4, 0.0, 0.5), to(0.4, 0.0, 0.5));
    let mut alone = view(&gpu);
    alone.path_trace_batch = 4;
    // What sixteen samples of the first moment and the sixteen after them of
    // the second come to, each taken out of a picture of that moment alone.
    hand_over(&gpu, &mut alone, &room.meshes(here));
    let first = trace(&gpu, &mut alone, 16).color;
    hand_over(&gpu, &mut alone, &room.meshes(there));
    let start = trace(&gpu, &mut alone, 16).color;
    let second = trace(&gpu, &mut alone, 32).color;
    let expected: Vec<[f32; 3]> = (0..first.len())
        .map(|p| {
            [0, 1, 2].map(|i| {
                let later = second[p][i] * 32.0 - start[p][i] * 16.0;
                (first[p][i] * 16.0 + later) / 32.0
            })
        })
        .collect();

    let mut held = view(&gpu);
    held.path_trace_batch = 4;
    held.path_trace_hold = true;
    hand_over(&gpu, &mut held, &room.meshes(here));
    trace(&gpu, &mut held, 16);
    hand_over(&gpu, &mut held, &room.meshes(there));
    assert_eq!(held.path_trace_samples(), 16, "it goes on");
    let blurred = trace(&gpu, &mut held, 32).color;
    let (off, moved) = (apart(&expected, &blurred), apart(&second, &blurred));
    eprintln!("held open: {off} off, and {moved} from the last moment's");
    assert!(moved > 0.02, "nothing moved: {moved}");
    // The two differ only in what is taken for a firefly.
    assert!(off < moved * 0.05, "{off} off, where {moved} moved");

    // The shutter closed, the next picture has nothing of this one.
    held.restart_accumulation();
    assert_eq!(held.path_trace_samples(), 0);
    let next = trace(&gpu, &mut held, 32).color;
    let off = apart(&second, &next);
    assert!(off < 1e-5, "the next picture is {off} off");
}

/// Each pixel says which of the meshes it shows, counted from one.
#[test]
fn every_pixel_says_which_mesh_it_shows() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let mut view = view(&gpu);
    // Two of them the same shape, placed twice.
    let mut meshes = room.meshes(to(0.0, 0.0, 0.5));
    meshes.push(room.cube.at(to(-1.6, 0.0, 0.5), 0));
    hand_over(&gpu, &mut view, &meshes);
    let seen = trace(&gpu, &mut view, 1);
    let camera = camera();
    let look = camera.view_projection(f64::from(SIZE.0) / f64::from(SIZE.1));
    let at = |p: DVec3| {
        let c = look * (p - camera.eye()).as_vec3().extend(1.0);
        let x = ((c.x / c.w * 0.5 + 0.5) * SIZE.0 as f32) as u32;
        let y = ((0.5 - c.y / c.w * 0.5) * SIZE.1 as f32) as u32;
        seen.mesh_ids[(y * SIZE.0 + x) as usize]
    };
    assert_eq!(at(DVec3::new(0.0, 0.0, 0.9)), 2, "the cube");
    assert_eq!(at(DVec3::new(1.3, 0.2, 0.6)), 3, "the ball");
    assert_eq!(at(DVec3::new(-1.0, -1.2, 1.4)), 4, "the lamp");
    assert_eq!(at(DVec3::new(-1.6, 0.0, 0.9)), 5, "the cube's copy");
    assert_eq!(at(DVec3::new(0.0, -1.5, 0.0)), 1, "the floor");
    assert!(
        seen.mesh_ids
            .iter()
            .zip(&seen.first)
            .all(|(id, first)| (*id == 0) == (first[3] < 0.5)),
        "a mesh wherever something is met, and only there"
    );
}

/// A scene handed over after another keeps on the device what the two have in
/// common. Whatever it is that changed, the picture is the one a tracer makes
/// that never saw the first.
fn handed_over_again(gpu: &Gpu) {
    let room = Room::new();
    let mut kept = view(gpu);
    let (leaning, rounder) = (
        room.cube.leaning(),
        Solid::of(&primitives::uv_sphere(0.5, 40, 20)),
    );
    let start = || room.meshes(to(0.0, 0.0, 0.5));
    let mut scenes: Vec<(&str, Vec<PtMesh<'_>>)> = vec![
        ("the first", start()),
        ("moved", room.meshes(to(0.7, -0.6, 0.5))),
    ];
    let mut bent = start();
    bent[1] = leaning.at(to(0.7, -0.6, 0.5), 1);
    scenes.push(("bent", bent.clone()));
    // Of another colour: the triangles name their surface.
    bent[1].surface = 0;
    scenes.push(("painted", bent.clone()));
    bent[2] = rounder.at(to(1.3, 0.2, 0.5), 0);
    scenes.push(("a finer ball", bent.clone()));
    let mut more = bent.clone();
    more.push(room.cube.at(to(-1.6, 0.3, 0.5), 1));
    more.push(room.cube.at(
        DAffine3::from_scale_rotation_translation(
            DVec3::new(0.5, 0.7, 1.2),
            DQuat::from_rotation_z(0.6),
            DVec3::new(0.2, 1.6, 0.6),
        ),
        1,
    ));
    scenes.push(("two more", more.clone()));
    // Flat as paper, which cannot be placed and is stored where it lies.
    more[5].transform = DAffine3::from_scale_rotation_translation(
        DVec3::new(1.0, 1.0, 0.0),
        DQuat::IDENTITY,
        DVec3::new(-1.6, 0.3, 1.1),
    );
    scenes.push(("one flattened", more.clone()));
    more[5].transform.translation.z = 1.4;
    scenes.push(("the flat one lifted", more.clone()));
    more.remove(1);
    scenes.push(("one gone", more));
    scenes.push(("the first again", start()));

    let mut last: Option<Vec<[f32; 3]>> = None;
    for (what, meshes) in &scenes {
        hand_over(gpu, &mut kept, meshes);
        let again = trace(gpu, &mut kept, 2);
        let mut fresh = view(gpu);
        hand_over(gpu, &mut fresh, meshes);
        let new = trace(gpu, &mut fresh, 2);
        let off = apart(&new.color, &again.color);
        eprintln!("{what}: {off} off");
        assert!(off < 1e-5, "{what}: {off} from a new tracer's");
        assert_eq!(new.mesh_ids, again.mesh_ids, "{what}");
        if let Some(last) = &last {
            let changed = apart(last, &new.color);
            assert!(changed > 1e-4, "{what}: only {changed} changed");
        }
        last = Some(new.color);
    }
}

#[test]
fn a_scene_handed_over_again_is_traced_as_a_new_one() {
    let gpu = gpu_or_skip!();
    handed_over_again(&gpu);
}

/// The same where the shader finds the rays' way itself.
#[test]
fn a_scene_handed_over_again_is_walked_as_a_new_one() {
    let gpu = gpu_or_skip!();
    // Read when a tracer is made.
    std::env::set_var("KREATE_RAY_QUERY", "0");
    handed_over_again(&gpu);
    std::env::remove_var("KREATE_RAY_QUERY");
}

/// A thing squashed flat as paper is lit as a sheet of paper lying there is.
#[test]
fn a_thing_squashed_flat_is_lit_as_a_sheet() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let sheet = Solid::of(&primitives::plane(1.0));
    let cube = Solid::of(&primitives::cube(1.0));
    let mut view = view(&gpu);
    let mut shot = |thing: PtMesh<'_>| {
        hand_over(&gpu, &mut view, &[floor.at(DAffine3::IDENTITY, 0), thing]);
        trace(&gpu, &mut view, 32)
    };
    let flat = shot(cube.at(
        DAffine3::from_scale_rotation_translation(
            DVec3::new(1.0, 1.0, 0.0),
            DQuat::from_rotation_y(0.2),
            DVec3::new(0.0, 0.0, 0.8),
        ),
        1,
    ));
    let paper = shot(sheet.at(
        DAffine3::from_rotation_translation(DQuat::from_rotation_y(0.2), DVec3::new(0.0, 0.0, 0.8)),
        1,
    ));
    let seen = flat.mesh_ids.iter().filter(|id| **id == 2).count();
    assert!(seen > 100, "{seen} pixels of it");
    let off = apart(&paper.color, &flat.color);
    assert!(off < 0.02, "{off} from a sheet's");
}

/// A picture that was not made in one piece is shown as one that was: put
/// through the same glow and the same lens.
#[test]
fn a_picture_developed_is_the_one_traced() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let mut view = view(&gpu);
    view.show_bloom = true;
    view.optics_settings.vignette = 0.6;
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    let gathered = trace(&gpu, &mut view, 4);
    let traced = view
        .read_light(&gpu.device, &gpu.queue, Default::default())
        .expect("reads");
    let target = frame(&gpu, &mut view);
    let light: Vec<[f32; 4]> = gathered
        .color
        .iter()
        .map(|c| [c[0], c[1], c[2], 1.0])
        .collect();
    view.develop(
        &gpu.device,
        &gpu.queue,
        &target.create_view(&Default::default()),
        SIZE,
        &light,
    );
    let shown = view
        .read_light(&gpu.device, &gpu.queue, Default::default())
        .expect("reads");
    let rgb = |v: &[[f32; 4]]| -> Vec<[f32; 3]> { v.iter().map(|p| [p[0], p[1], p[2]]).collect() };
    let (traced, shown) = (rgb(&traced), rgb(&shown));
    assert!(
        apart(&gathered.color, &traced) > 0.05,
        "neither the glow nor the lens did anything"
    );
    let off = apart(&traced, &shown);
    assert!(off < 1e-3, "developed, it is {off} off");
}

/// A closed hall with a small hole in its roof, the sun shining in.
fn hall<'a>(floor: &'a Solid, slab: &'a Solid) -> [PtMesh<'a>; 6] {
    let block = |size: [f64; 3], at: [f64; 3]| {
        slab.at(
            DAffine3::from_scale_rotation_translation(size.into(), DQuat::IDENTITY, at.into()),
            0,
        )
    };
    let (hole, half) = (DVec3::new(3.0, -1.6, 4.2), 0.25);
    [
        floor.at(DAffine3::IDENTITY, 0),
        block([24.0, 0.2, 5.0], [0.0, 2.5, 2.0]),
        block([12.0, 24.0, 0.1], [hole.x - half - 6.0, 0.0, hole.z]),
        block([12.0, 24.0, 0.1], [hole.x + half + 6.0, 0.0, hole.z]),
        block([1.0, 12.0, 0.1], [hole.x, hole.y - half - 6.0, hole.z]),
        block([1.0, 12.0, 0.1], [hole.x, hole.y + half + 6.0, hole.z]),
    ]
}

/// A wall lit by nothing but a small patch of sun on the floor is as bright
/// after a thousand samples as after a few dozen: a path that happens on the
/// patch is rare and bright, and is not a speck to be put out.
#[test]
fn a_wall_lit_by_a_patch_of_sun_stays_lit() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(24.0, 4, 4));
    let slab = Solid::of(&primitives::cube(1.0));
    let mut view = view(&gpu);
    view.set_world([0.0; 3]);
    hand_over(&gpu, &mut view, &hall(&floor, &slab));
    let wall = |view: &mut Viewport, samples: u32| {
        let got = trace(&gpu, view, samples);
        let lit: Vec<f32> = got
            .color
            .iter()
            .zip(&got.mesh_ids)
            .filter(|(_, id)| **id == 2)
            .map(|(c, _)| sum(c))
            .collect();
        assert!(lit.len() > 1000, "{} pixels of the wall", lit.len());
        lit.iter().sum::<f32>() / lit.len() as f32
    };
    let soon = wall(&mut view, 64);
    let late = wall(&mut view, 1024);
    assert!(soon > 0.0, "the wall is not lit at all");
    let ratio = late / soon;
    assert!((0.9..1.1).contains(&ratio), "{late} after {soon}: {ratio}");
}

/// What cuts a floor up by the alpha of the picture it wears.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Nothing,
    /// The material's own code, where a path has come upon it.
    ItsCode,
    /// The rays themselves, which ask the picture as they go by.
    TheRays,
}

/// How many texels a side the picture has that the floor below wears.
const TEXELS: u32 = 1024;

/// A sunlit floor, and on it a wall in its own shade, lit by nothing but what
/// comes off the floor. The floor wears a picture, `texel` of each one's
/// place, and is not there where the picture's alpha is under a half and `cut`
/// says so.
fn floor_and_wall(
    gpu: &Gpu,
    texel: impl Fn(u32, u32) -> [u8; 4],
    cut: Cut,
    camera: &Camera,
) -> Gathered {
    use kreate_render::pathtrace::{places_of, PtMaterial, PtMaterials, PtShape};
    use kreate_scene::{ColorSpace, Image, Material, PixelFormat};
    let pixels = (0..TEXELS * TEXELS).flat_map(|i| texel(i % TEXELS, i / TEXELS));
    let picture = Picture::of_pixels(TEXELS, TEXELS, TextureKind::Color, pixels.collect());
    let pictures = [std::sync::Arc::new(picture)];
    let mut doc = kreate_scene::Document::new();
    let image = doc.add_image(Image::new("specks", 4, 4, PixelFormat::Rgba8));
    let graph = kreate_scene::shader::ShaderGraph::for_material(&Material {
        base_color: kreate_math::SceneRgb::new(1.0, 1.0, 1.0),
        base_color_image: Some(image),
        roughness: 1.0,
        alpha_clip: (cut != Cut::Nothing).then_some(0.5),
        ..Default::default()
    });
    let compiled = kreate_shader::compile_with(&graph, |_| ColorSpace::Srgb).expect("compiles");
    assert_eq!(compiled.images.len(), 1);
    let mut values = compiled.constants.clone();
    values[compiled.image_slots[0]] = places_of(&pictures)[0];
    let by_ray = cut == Cut::TheRays;
    let pictured = PtSurface {
        base_color: [1.0; 3],
        roughness: 1.0,
        material: Some(0),
        may_cut: compiled.may_cut(),
        translucent: cut != Cut::Nothing,
        alpha_clip: if by_ray { 0.5 } else { 0.0 },
        base_color_image: by_ray.then_some(0),
        ..Default::default()
    };
    let [grey, ..] = surfaces();

    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let slab = Solid::of(&primitives::cube(1.0));
    let wall = DAffine3::from_scale_rotation_translation(
        DVec3::new(6.0, 0.1, 3.0),
        DQuat::IDENTITY,
        DVec3::new(0.0, 1.5, 1.5),
    );
    let mut view = view(gpu);
    view.set_world([0.0; 3]);
    view.set_path_trace_scene(
        &gpu.device,
        &gpu.queue,
        &[floor.at(DAffine3::IDENTITY, 0), slab.at(wall, 1)],
        &[pictured, grey],
        &pictures,
        &PtMaterials {
            declarations: &kreate_shader::tracer_declarations(),
            shapes: &[PtShape {
                name: kreate_shader::tracer_name(&compiled),
                code: kreate_shader::for_tracer(&compiled),
            }],
            materials: &[PtMaterial {
                shape: 0,
                values: 0,
            }],
            values: &values,
            trials: None,
        },
    );
    // From behind the wall and over it.
    let sun = PlacedLight {
        direction: Vec3::new(0.0, -0.5, -0.8).normalize(),
        ..sun()
    };
    while view.path_trace_samples() < 64 {
        frame_lit(gpu, &mut view, camera, &[sun]);
    }
    read(gpu, &view)
}

/// The room, its cube made of one of the library's materials, for a view that
/// is told of some more there are to try. How it is handed over is what a
/// window does: [`Viewport::build_aside`].
fn put_on(gpu: &Gpu, view: &mut Viewport, room: &Room, id: &str) {
    use kreate_render::pathtrace::{PtMaterial, PtMaterials, PtShape, PtTrials, Uses};
    use kreate_scene::material_library::find;
    let compiled = |id: &str| {
        let material = find(id).expect("in the library").material(id);
        kreate_shader::compile(&material.shading_graph()).expect("compiles")
    };
    let kind = |of: &kreate_shader::Compiled| PtShape {
        name: kreate_shader::tracer_name(of),
        code: kreate_shader::for_tracer(of),
    };
    let on_it = compiled(id);
    let [grey, _, lamp] = surfaces();
    let made = PtSurface {
        material: Some(0),
        uses: Uses::NONE,
        roughness: on_it.roughness(),
        ..Default::default()
    };
    view.set_path_trace_scene(
        &gpu.device,
        &gpu.queue,
        &room.meshes(to(0.0, 0.0, 0.5)),
        &[grey, made, lamp],
        &[],
        &PtMaterials {
            declarations: &kreate_shader::tracer_declarations(),
            shapes: &[kind(&on_it)],
            materials: &[PtMaterial::default()],
            values: &on_it.constants,
            trials: Some(PtTrials {
                shapes: &["gold", "oak", "marble_white"].map(|id| kind(&compiled(id))),
                uses: Uses::NONE,
            }),
        },
    );
}

/// Who puts one of a library's materials on tends to try the next. The first
/// of them is waited for, and while it is looked at a shader for them all is
/// built aside: the next is traced as soon as it is put on, and is by that
/// shader what it is by its own.
#[test]
fn the_next_material_tried_on_is_waited_for_no_more() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let mut view = view(&gpu);
    view.build_aside = true;
    let waited = |view: &mut Viewport, there: &dyn Fn(&mut Viewport) -> bool| {
        let since = std::time::Instant::now();
        while !there(view) {
            assert!(since.elapsed().as_secs() < 300, "it never came");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let built = |view: &mut Viewport| view.path_trace_prepared(&gpu.device, &gpu.queue);
    // The scene as it was opened: nobody has chosen anything yet.
    put_on(&gpu, &mut view, &room, "gold");
    waited(&mut view, &built);
    let gold = trace(&gpu, &mut view, 4);
    assert!(!view.path_trace_ready_for_trials());

    put_on(&gpu, &mut view, &room, "oak");
    assert!(!built(&mut view), "a kind of material nobody had built for");
    waited(&mut view, &built);
    let oak = trace(&gpu, &mut view, 4);
    waited(&mut view, &|view| view.path_trace_ready_for_trials());

    put_on(&gpu, &mut view, &room, "marble_white");
    assert!(built(&mut view), "marble was waited for");
    let marble = trace(&gpu, &mut view, 4);
    assert!(apart(&gold.color, &oak.color) > 0.01);
    assert!(apart(&oak.color, &marble.color) > 0.01);
    put_on(&gpu, &mut view, &room, "oak");
    assert!(built(&mut view));
    let again = trace(&gpu, &mut view, 4);
    let off = apart(&oak.color, &again.color);
    assert!(
        off < 0.01,
        "oak is {off} another by the shader for them all"
    );
}

/// The mean light of the wall in a picture of the two, and how uneven it is
/// from one pixel to the next as a part of that.
fn of_the_wall(got: &Gathered) -> (f32, f32) {
    let on_it = |at: usize| got.mesh_ids[at] == 2;
    let light: Vec<f32> = (0..got.color.len())
        .filter(|at| on_it(*at))
        .map(|at| sum(&got.color[at]))
        .collect();
    assert!(light.len() > 1000, "{} pixels of the wall", light.len());
    let mean = light.iter().sum::<f32>() / light.len() as f32;
    assert!(mean > 0.0, "the wall is not lit at all");
    // Two pixels side by side are lit alike but for the noise in both.
    let steps: Vec<f32> = (0..got.color.len() - 1)
        .filter(|at| (at + 1) % SIZE.0 as usize != 0 && on_it(*at) && on_it(at + 1))
        .map(|at| (sum(&got.color[at]) - sum(&got.color[at + 1])).powi(2))
        .collect();
    let uneven = (steps.iter().sum::<f32>() / steps.len() as f32 / 2.0).sqrt();
    (mean, uneven / mean)
}

/// Whether a square of a picture is one of so many, strewn as chance has it.
fn strewn(x: u32, y: u32, part: f32) -> bool {
    let mut h = (x + y * TEXELS).wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    h = (h ^ (h >> 15)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    ((h ^ (h >> 16)) as f32) < part * u32::MAX as f32
}

/// Light that a floor passes on is the light of all of it round there and not
/// of the one speck a path happened upon: a floor of black and white specks
/// lights a wall as the grey of them both does — as brightly, and as evenly.
/// It is what a picture of thousands of texels a side costs, too: read speck
/// by speck, each path waits for the card's memory.
#[test]
fn a_speckled_floor_lights_a_wall_as_its_grey_does() {
    let gpu = gpu_or_skip!();
    // Half the light, as sRGB has it.
    let plain = |_, _| [188, 188, 188, 255];
    let specks = |x, y| match strewn(x / 8, y / 8, 0.5) {
        true => [255; 4],
        false => [0, 0, 0, 255],
    };
    // So near the wall that what a pixel is wide is less than a speck, on the
    // floor too.
    let near = Camera {
        pivot: DVec3::new(0.0, 1.45, 1.2),
        distance: 1.5,
        ..camera()
    };
    let (grey, even) = of_the_wall(&floor_and_wall(&gpu, plain, Cut::Nothing, &near));
    let (speckled, uneven) = of_the_wall(&floor_and_wall(&gpu, specks, Cut::Nothing, &near));
    let part = speckled / grey;
    eprintln!("{part} of the light; noise {uneven} and {even}");
    // A few specks more or fewer lie just there.
    assert!((0.94..1.06).contains(&part), "{part} of the grey's light");
    assert!(
        uneven < even * 1.2,
        "noise of {uneven}, where the grey's is {even}"
    );
}

/// But what is cut away is cut away however it is come upon: a floor with
/// holes in six tenths of it passes on four tenths of the light, and from
/// afar, where a hole is less than a pixel, four tenths of it are still seen —
/// not all of it or none, as it would be by the mean of its alpha.
#[test]
fn a_floor_full_of_holes_is_as_much_of_one_from_anywhere() {
    let gpu = gpu_or_skip!();
    let whole = |_, _| [200, 200, 200, 255];
    let holes = |x, y| [200, 200, 200, u8::from(strewn(x / 8, y / 8, 0.4)) * 255];
    let left = (0..TEXELS * TEXELS).filter(|i| holes(i % TEXELS, i / TEXELS)[3] > 0);
    let left = left.count() as f32 / (TEXELS * TEXELS) as f32;
    let away = Camera {
        distance: 24.0,
        ..camera()
    };
    for cut in [Cut::ItsCode, Cut::TheRays] {
        let lit = |texel: &dyn Fn(u32, u32) -> [u8; 4]| {
            of_the_wall(&floor_and_wall(&gpu, texel, cut, &camera())).0
        };
        let part = lit(&holes) / lit(&whole);
        // Where all of the floor is seen from up there.
        let all = floor_and_wall(&gpu, whole, cut, &away);
        let some = floor_and_wall(&gpu, holes, cut, &away);
        let light = |got: &Gathered| -> f32 {
            let floor = got.color.iter().zip(&all.mesh_ids);
            floor.filter(|(_, id)| **id == 1).map(|(c, _)| sum(c)).sum()
        };
        let seen = light(&some) / light(&all);
        eprintln!("{cut:?}: {part} of the light and {seen} of the floor, of {left}");
        for part in [part, seen] {
            let off = part / left;
            assert!((0.9..1.1).contains(&off), "{part} by {cut:?}, not {left}");
        }
    }
}

/// How much light a picture's surfaces stand in is read from the picture: the
/// sun's on a floor under it, whatever its colour; and in a hall the sun hardly
/// gets into, next to none of it.
#[test]
fn a_traced_picture_says_what_light_it_stands_in() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(24.0, 4, 4));
    let slab = Solid::of(&primitives::cube(1.0));
    let mut view = view(&gpu);
    view.set_world([0.0; 3]);
    let mut lux = |meshes: &[PtMesh<'_>], samples| {
        hand_over(&gpu, &mut view, meshes);
        trace(&gpu, &mut view, samples);
        view.read_light_in_picture(&gpu.device, &gpu.queue)
            .expect("reads")
            .expect("there is a picture")
    };
    let falls = SUN * SUN_FROM.normalize().z;
    for (surface, colour) in [(0, "grey"), (1, "red")] {
        let read = lux(&[floor.at(DAffine3::IDENTITY, surface)], 8);
        // A gloss sends some of it elsewhere, and is not told from colour: a
        // quarter of a stop.
        let ratio = read / falls;
        assert!(
            (0.84..1.19).contains(&ratio),
            "{read} lux on the {colour} floor, where {falls} fall"
        );
    }
    let inside = lux(&hall(&floor, &slab), 8);
    assert!(
        inside > 0.0 && inside < falls * 0.1,
        "{inside} lux in the hall, {falls} outside"
    );
    // And a few samples are enough to tell.
    let sure = lux(&hall(&floor, &slab), 512);
    assert!(
        (0.8..1.25).contains(&(inside / sure)),
        "{inside} lux by a few samples, {sure} by many"
    );
}

/// While a view is traced its light is read beside it, waiting for nothing —
/// though every frame begins another picture, as it does while something is
/// being dragged.
#[test]
fn the_light_in_a_view_is_followed() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(24.0, 4, 4));
    let mut view = view(&gpu);
    view.set_world([0.0; 3]);
    hand_over(&gpu, &mut view, &[floor.at(DAffine3::IDENTITY, 0)]);
    trace(&gpu, &mut view, 4);
    assert_eq!(view.light_in_picture(), None, "nobody asked");
    view.path_trace_meter = true;
    let follow = |view: &mut Viewport, anew: bool| {
        for _ in 0..12 {
            if anew {
                view.restart_accumulation();
            }
            frame(&gpu, view);
            // A window's frames come to an end between one and the next.
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
        view.light_in_picture().expect("a reading")
    };
    let falls = SUN * SUN_FROM.normalize().z;
    let sun = follow(&mut view, false);
    assert!((0.84..1.19).contains(&(sun / falls)), "{sun} of {falls}");
    // The sky comes on, as much light as the sun's, and all of it moves.
    view.set_world([falls / std::f32::consts::PI; 3]);
    let both = follow(&mut view, true);
    assert!((1.7..2.4).contains(&(both / sun)), "{both} after {sun}");
    // A view of next to nothing but the sky leaves what was known.
    hand_over(&gpu, &mut view, &[floor.at(to(0.0, 0.0, -9000.0), 0)]);
    let away = follow(&mut view, false);
    assert!((away / both - 1.0).abs() < 0.1, "{away} after {both}");
}

/// A traced picture is light, and shown at another exposure without a sample
/// being traced again — its glow too, which goes by the exposure.
#[test]
fn a_traced_picture_is_shown_brighter_without_beginning_again() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let mut view = view(&gpu);
    view.show_bloom = true;
    hand_over(&gpu, &mut view, &room.meshes(to(0.0, 0.0, 0.5)));
    let show = |view: &mut Viewport, exposure| {
        view.set_display(
            &gpu.queue,
            Display {
                white: [1.0; 3],
                view: kreate_math::ViewTransform::AgX,
                exposure,
            },
        );
    };
    trace(&gpu, &mut view, 4);
    show(&mut view, -8.0);
    frame(&gpu, &mut view);
    assert_eq!(view.path_trace_samples(), 5, "it goes on");
    // Its samples all in, it is only shown.
    view.sample_cap = Some(8);
    trace(&gpu, &mut view, 8);
    let light = |view: &mut Viewport| {
        frame(&gpu, view);
        view.read_light(&gpu.device, &gpu.queue, Default::default())
            .expect("reads")
            .iter()
            .map(|p| p[0] + p[1] + p[2])
            .sum::<f32>()
    };
    let bright = light(&mut view);
    show(&mut view, -16.0);
    let dark = light(&mut view);
    assert_eq!(view.path_trace_samples(), 8);
    assert!(
        dark < bright * 0.99,
        "the glow is still the brighter picture's: {dark} and {bright}"
    );
    show(&mut view, -8.0);
    let again = light(&mut view);
    assert!((again / bright - 1.0).abs() < 1e-4, "{again} and {bright}");
}

/// A dark floor's light, lit by `lights` and by whatever glows: what is of
/// surface 1 is an area light, of surface 2 a glowing thing, and of surface 3
/// `glass`.
fn floor_under(
    gpu: &Gpu,
    view: &mut Viewport,
    lights: &[PlacedLight],
    meshes: &[PtMesh<'_>],
    glass: PtSurface,
) -> Gathered {
    let [_, _, glows] = surfaces();
    let area_light = PtSurface {
        panel: Some(PtPanel::default()),
        ..glows
    };
    let of = [matt(0.08), area_light, glows, glass];
    shot(gpu, view, &over_the_floor(), lights, meshes, &of)
}

/// Grey and matt. Dark, little goes up from it again and comes back off
/// what is over it.
fn matt(grey: f32) -> PtSurface {
    PtSurface {
        base_color: [grey; 3],
        roughness: 0.9,
        ..Default::default()
    }
}

/// The middle of the floor, from a metre over it and under what hangs there.
fn over_the_floor() -> Camera {
    Camera {
        pivot: DVec3::ZERO,
        distance: 1.4,
        rotation: DQuat::from_rotation_x(0.7),
        ..Camera::default()
    }
}

/// `square` hung `up` metres over the middle of the floor, facing down.
fn hung(square: &Solid, up: f64, surface: u32) -> PtMesh<'_> {
    let down = DQuat::from_rotation_x(std::f64::consts::PI);
    square.at(
        DAffine3::from_rotation_translation(down, DVec3::new(0.0, 0.0, up)),
        surface,
    )
}

/// Light through a window is there once, whichever way it is found: aimed at
/// through the glass or bounced into through it. So a floor under a pane is as
/// bright as one under nothing, less the twelfth the two faces turn back, by
/// the sun, by a glowing panel and by an area light, under a sheet and under a
/// slab; and red glass lets the red of it by.
#[test]
fn light_through_a_pane_is_counted_once() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let slab = Solid::of(&primitives::cube(1.0));
    let panel = Solid::of(&primitives::plane(2.0));
    let mut view = view(&gpu);
    view.set_world([0.0; 3]);
    let glass = |base_color, thin| PtSurface {
        base_color,
        roughness: 0.02,
        transmission: 1.0,
        ior: 1.5,
        thin,
        ..Default::default()
    };
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let pane = || {
        slab.at(
            DAffine3::from_scale_rotation_translation(
                DVec3::new(8.0, 8.0, 0.02),
                DQuat::IDENTITY,
                DVec3::new(0.0, 0.0, 1.5),
            ),
            3,
        )
    };
    let glowing = panel.at(to(0.0, 0.0, 3.0), 2);
    let area_light = hung(&panel, 3.0, 1);
    let light = |g: &Gathered| -> [f32; 3] {
        std::array::from_fn(|i| g.color.iter().map(|c| c[i]).sum::<f32>())
    };
    for (what, lights, lamp) in [
        ("the sun", vec![sun()], None),
        ("a glowing panel", Vec::new(), Some(glowing)),
        ("an area light", Vec::new(), Some(area_light)),
    ] {
        let mut shot = |glass_there: bool, surface| {
            let mut meshes = vec![ground];
            meshes.extend(lamp);
            if glass_there {
                meshes.push(pane());
            }
            light(&floor_under(&gpu, &mut view, &lights, &meshes, surface))
        };
        let open = shot(false, glass([1.0; 3], false));
        for (kind, thin) in [("slab", false), ("sheet", true)] {
            let under = shot(true, glass([1.0; 3], thin));
            let part = under[1] / open[1];
            assert!(
                (0.89..0.96).contains(&part),
                "{part} of the light of {what} through a {kind}"
            );
        }
        let red = shot(true, glass([1.0, 0.1, 0.1], true));
        let part = [red[0] / open[0], red[1] / open[1]];
        assert!(
            (0.89..0.96).contains(&part[0]) && (0.08..0.11).contains(&part[1]),
            "{part:?} of the red and the green of {what} through red glass"
        );
    }
}

/// A shadow's edge is as soft as the sun is wide. That is half a degree, whose
/// cosine is so near to one that a device with a rough one of its own had it
/// for one: its suns were points, and their shadows' edges sharp.
#[test]
fn a_shadows_edge_is_as_soft_as_the_sun_is_wide() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let sheet = Solid::of(&primitives::plane(40.0));
    let mut view = view(&gpu);
    view.set_world([0.0; 3]);
    let camera = over_the_floor();
    // Over the right half of the picture, its edge across the middle.
    const UP: f64 = 30.0;
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let over = sheet.at(to(20.0, 0.0, UP), 0);
    let pixel = 2.0 * camera.distance * (camera.fov_y * 0.5).tan() / f64::from(SIZE.1);
    let wide = SIZE.0 as usize;
    // The middle rows: how much of the light there is in each column.
    let rows = |got: &Gathered| -> Vec<f32> {
        let from = (SIZE.1 as usize / 2 - 4) * wide;
        let middle = &got.color[from..from + 8 * wide];
        (0..wide)
            .map(|x| middle.iter().skip(x).step_by(wide).map(sum).sum())
            .collect()
    };
    for radius in [0.0046f32, 0.012] {
        let sun = [PlacedLight {
            direction: Vec3::NEG_Z,
            angular_radius: radius,
            ..sun()
        }];
        let of = [matt(0.5)];
        let open = rows(&shot(&gpu, &mut view, &camera, &sun, &[ground], &of));
        let under = rows(&shot(&gpu, &mut view, &camera, &sun, &[ground, over], &of));
        let part: Vec<f32> = under.iter().zip(&open).map(|(u, o)| u / o).collect();
        assert!(part[2] > 0.99 && part[wide - 3] < 0.01, "{part:?}");
        // How much of a disc is left, from its whole to none of it, times what
        // is not: summed over the edge that is 0.2882 of the disc's radius.
        let edge: f32 = part.iter().map(|p| p * (1.0 - p)).sum();
        let edge = f64::from(edge) * pixel;
        let reckoned = 0.2882 * UP * f64::from(radius);
        assert!(
            (edge / reckoned - 1.0).abs() < 0.08,
            "a sun of {radius}: {edge} for {reckoned}"
        );
    }
}

/// A ball of clear glass gathers a panel's light and takes none: what the
/// floor loses round the bright spot is in the spot.
#[test]
fn a_glass_ball_moves_light_and_makes_none() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let ball = Solid::of(&primitives::uv_sphere(0.3, 48, 24));
    let panel = Solid::of(&primitives::plane(2.0));
    let mut view = view(&gpu);
    view.set_world([0.0; 3]);
    let clear = PtSurface {
        base_color: [1.0; 3],
        roughness: 0.02,
        transmission: 1.0,
        ior: 1.5,
        ..Default::default()
    };
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let lamp = panel.at(to(0.0, 0.0, 3.0), 2);
    // Out of the picture, over it.
    let glass = ball.at(to(0.0, 0.0, 1.3), 3);
    let open = floor_under(&gpu, &mut view, &[], &[ground, lamp], clear);
    let under = floor_under(&gpu, &mut view, &[], &[ground, lamp, glass], clear);
    let part = all(&under) / all(&open);
    assert!((0.9..1.06).contains(&part), "{part} of the light");
}

/// `test` where the device finds the rays' way, and where the shader does.
fn both_ways(gpu: &Gpu, test: impl Fn(&mut Viewport, &str)) {
    test(&mut view(gpu), "asked of the device");
    // Read when a tracer is made.
    std::env::set_var("KREATE_RAY_QUERY", "0");
    test(&mut view(gpu), "walked by the shader");
    std::env::remove_var("KREATE_RAY_QUERY");
}

fn area_light(glow: f32, panel: PtPanel) -> PtSurface {
    PtSurface {
        emission: [glow; 3],
        panel: Some(panel),
        ..Default::default()
    }
}

/// An area light is where light comes from and not an object: one hung between
/// the sun and the floor leaves the floor in the sun, one under the sky leaves
/// it the sky, and what it shines itself comes on top.
#[test]
fn an_area_light_is_in_the_way_of_nothing() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let square = Solid::of(&primitives::plane(2.0));
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let lamp = hung(&square, 2.0, 1);
    let camera = over_the_floor();
    both_ways(&gpu, |view, how| {
        let mut light = |lights: &[PlacedLight], sky: f32, glow: Option<f32>| {
            view.set_world([sky; 3]);
            let mut meshes = vec![ground];
            meshes.extend(glow.map(|_| lamp));
            let of = [
                matt(0.08),
                area_light(glow.unwrap_or(0.0), PtPanel::default()),
            ];
            all(&shot(&gpu, view, &camera, lights, &meshes, &of))
        };
        let alone = light(&[], 0.0, Some(3000.0));
        assert!(alone > 0.0, "{how}: the light lights nothing");
        for (what, lights, sky) in [
            ("the sun", vec![sun()], 0.0),
            ("the sky", Vec::new(), 3000.0),
        ] {
            let open = light(&lights, sky, None);
            let under = light(&lights, sky, Some(0.0)) / open;
            assert!(
                (under - 1.0).abs() < 0.005,
                "{how}: {under} of {what} under a light that is out"
            );
            let both = light(&lights, sky, Some(3000.0)) / (open + alone);
            assert!(
                (both - 1.0).abs() < 0.01,
                "{how}: {what} and the light come to {both} of the two"
            );
        }
    });
}

/// The camera sees an area light's face, as bright as it is, and from behind
/// it is not there; nor from the front, where it is told not to be seen.
#[test]
fn an_area_light_is_seen_from_the_front() {
    let gpu = gpu_or_skip!();
    let square = Solid::of(&primitives::plane(2.0));
    let lamp = hung(&square, 0.0, 0);
    let from = |turn: f64| Camera {
        pivot: DVec3::ZERO,
        distance: 3.0,
        rotation: DQuat::from_rotation_x(turn),
        ..Camera::default()
    };
    let (above, below) = (from(0.0), from(std::f64::consts::PI));
    let middle = (SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) as usize;
    both_ways(&gpu, |view, how| {
        view.set_world([200.0; 3]);
        for (seen, camera, mesh, light) in [
            (true, &below, 1, 3000.0),
            (true, &above, 0, 200.0),
            (false, &below, 0, 200.0),
        ] {
            let of = [area_light(
                3000.0,
                PtPanel {
                    seen,
                    ..Default::default()
                },
            )];
            let got = shot(&gpu, view, camera, &[], &[lamp], &of);
            let there = (got.mesh_ids[middle], got.color[middle][1]);
            assert!(
                there.0 == mesh && (there.1 / light - 1.0).abs() < 0.01,
                "{how}: {there:?}, not {mesh} and {light}"
            );
        }
    });
}

/// What an area light is told to leave out is left out, whichever way its
/// light is found — aimed at or bounced into: the shade of things, the light
/// that is scattered, the light that is mirrored.
#[test]
fn an_area_light_does_what_its_switches_say() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let square = Solid::of(&primitives::plane(2.0));
    let slab = Solid::of(&primitives::cube(1.0));
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let lamp = hung(&square, 2.0, 1);
    let lid = slab.at(
        DAffine3::from_scale_rotation_translation(
            DVec3::new(8.0, 8.0, 0.02),
            DQuat::IDENTITY,
            DVec3::new(0.0, 0.0, 1.5),
        ),
        2,
    );
    let camera = over_the_floor();
    let mirror = PtSurface {
        base_color: [0.9; 3],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    };
    let whole = PtPanel::default();
    let no_shadow = PtPanel {
        cast_shadow: false,
        ..whole
    };
    let mirrored = PtPanel {
        affect_diffuse: false,
        ..whole
    };
    let scattered = PtPanel {
        affect_specular: false,
        ..whole
    };
    both_ways(&gpu, |view, how| {
        view.set_world([0.0; 3]);
        let mut light = |floor: PtSurface, panel: PtPanel, covered: bool| {
            let mut meshes = vec![ground, lamp];
            meshes.extend(covered.then_some(lid));
            let of = [floor, area_light(3000.0, panel), matt(0.0)];
            all(&shot(&gpu, view, &camera, &[], &meshes, &of))
        };
        let open = light(matt(0.08), whole, false);
        let shaded = light(matt(0.08), whole, true) / open;
        assert!(shaded < 0.01, "{how}: {shaded} of it through the lid");
        let through = light(matt(0.08), no_shadow, true) / open;
        assert!(
            (through - 1.0).abs() < 0.02,
            "{how}: {through} of it under the lid, without shadows"
        );

        let grey = light(matt(0.5), whole, false);
        let parts = [scattered, mirrored].map(|panel| light(matt(0.5), panel, false) / grey);
        assert!(
            (parts[0] + parts[1] - 1.0).abs() < 0.01 && parts[1] > 0.01 && parts[1] < 0.2,
            "{how}: {parts:?} of a matt floor's light"
        );
        let shiny = light(mirror, whole, false);
        let parts = [scattered, mirrored].map(|panel| light(mirror, panel, false) / shiny);
        assert!(
            parts[0] < 1e-3 && (parts[1] - 1.0).abs() < 1e-3,
            "{how}: {parts:?} of a mirror's light"
        );
    });
}

/// An area light with a spread keeps its light to it: what a spot of the floor
/// gets is what its face gives it, summed over the face, and nothing is left
/// of it past the angle it ends at.
#[test]
fn an_area_light_keeps_to_its_spread() {
    let gpu = gpu_or_skip!();
    let spot = Solid::of(&primitives::plane(0.1));
    let square = Solid::of(&primitives::plane(2.0));
    const UP: f32 = 2.0;
    let lamp = hung(&square, f64::from(UP), 1);
    // By sums over the face: its light toward a spot `aside` of its middle.
    let reckoned = |panel: &PtPanel, aside: f32| {
        const N: i32 = 64;
        let step = 2.0 / N as f32;
        let at = |i: i32| (i as f32 + 0.5) * step - 1.0;
        (0..N * N)
            .map(|i| {
                let (dx, dy) = (at(i % N) - aside, at(i / N));
                let far2 = dx * dx + dy * dy + UP * UP;
                let c = UP / far2.sqrt();
                panel.beam(c) * c * c / far2
            })
            .sum::<f32>()
    };
    both_ways(&gpu, |view, how| {
        view.set_world([0.0; 3]);
        for aside in [0.0, 1.5] {
            let camera = Camera {
                pivot: DVec3::new(f64::from(aside), 0.0, 0.0),
                distance: 0.3,
                rotation: DQuat::IDENTITY,
                ..Camera::default()
            };
            let ground = spot.at(to(f64::from(aside), 0.0, 0.0), 0);
            let mut light = |spread: f32| {
                let panel = PtPanel {
                    spread,
                    // How much is mirrored hangs on where from.
                    affect_specular: false,
                    ..Default::default()
                };
                let of = [matt(0.08), area_light(3000.0, panel)];
                let meshes = [ground, lamp];
                let got = shot(&gpu, view, &camera, &[], &meshes, &of);
                (all(&got), reckoned(&panel, aside))
            };
            let wide = light(std::f32::consts::PI);
            for spread in [2.0, 1.2, 0.4] {
                let narrow = light(spread);
                let part = [narrow.0 / wide.0, narrow.1 / wide.1];
                assert!(
                    (part[0] - part[1]).abs() < 0.02 * part[1].max(0.05),
                    "{how}: a spread of {spread}, {aside} aside: {part:?}"
                );
                if part[1] == 0.0 {
                    assert_eq!(part[0], 0.0, "{how}: light past the spread");
                }
            }
        }
    });
}

// --- what a lamp lights, what shades it, what is in its beam -------------------

/// The kinds of lamp there are over a floor's middle, each `up` metres over it:
/// the light, and what a panel is made of beside.
fn lamps_over(square: &Solid, up: f64) -> [(&'static str, PlacedLight, Option<PtMesh<'_>>); 3] {
    let point = PlacedLight {
        position: DVec3::new(0.0, 0.0, up),
        amount: [9000.0; 3],
        ..PlacedLight::default()
    };
    [
        (
            "the sun",
            PlacedLight {
                direction: Vec3::NEG_Z,
                ..sun()
            },
            None,
        ),
        ("a lamp", point, None),
        (
            "a panel",
            PlacedLight {
                // Its light toward the floor's middle: how bright, by its area.
                amount: [3000.0 * 0.04; 3],
                face: Some(Face {
                    across: Vec3::X * 0.1,
                    along: Vec3::Y * 0.1,
                    round: false,
                    spread: std::f32::consts::PI,
                }),
                traced_as_geometry: true,
                ..point
            },
            Some(hung(square, up, 1)),
        ),
    ]
}

/// A panel's surface as `light` is handed over: the first of the lights.
fn panel_of(glow: f32) -> PtSurface {
    area_light(
        glow,
        PtPanel {
            light: Some(0),
            ..Default::default()
        },
    )
}

/// A lamp lights what it is told to, and is kept off by what it is told to:
/// one that leaves the floor alone leaves it black, one that leaves a thing
/// over it alone has its shadow all the same, and one in whose light that
/// throws none lights the floor as if it were not there.
#[test]
fn a_lamp_lights_and_is_shaded_by_what_it_is_told() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let square = Solid::of(&primitives::plane(0.2));
    let slab = Solid::of(&primitives::cube(1.0));
    let lid = PtMesh {
        light_class: 1,
        ..slab.at(
            DAffine3::from_scale_rotation_translation(
                DVec3::new(0.5, 0.5, 0.02),
                DQuat::IDENTITY,
                DVec3::new(0.0, 0.0, 1.5),
            ),
            2,
        )
    };
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let camera = over_the_floor();
    let of = [matt(0.3), panel_of(3000.0), matt(0.0)];
    const FLOOR: u32 = 1;
    const LID: u32 = 2;
    both_ways(&gpu, |view, how| {
        view.set_world([0.0; 3]);
        for (what, light, panel) in lamps_over(&square, 3.0) {
            let mut light = |lit: u32, shadowed: u32, covered: bool| {
                let lamp = PlacedLight {
                    lit,
                    shadowed,
                    ..light
                };
                let mut meshes = vec![ground];
                meshes.extend(panel);
                meshes.extend(covered.then_some(lid));
                all(&shot(&gpu, view, &camera, &[lamp], &meshes, &of))
            };
            let open = light(EVERY_CLASS, EVERY_CLASS, false);
            assert!(open > 0.0, "{how}: {what} lights nothing");
            let under = light(EVERY_CLASS, EVERY_CLASS, true);
            assert!(
                under < 0.95 * open,
                "{how}: {under} of {open} in the light of {what}"
            );
            for (told, lit, shadowed, covered, want) in [
                ("not the floor", !FLOOR, EVERY_CLASS, false, 0.0),
                ("not the lid", !LID, EVERY_CLASS, true, under),
                ("no shade of the lid", EVERY_CLASS, !LID, true, open),
                ("no shade of the floor", EVERY_CLASS, !FLOOR, true, under),
            ] {
                let got = light(lit, shadowed, covered);
                assert!(
                    (got - want).abs() < 0.01 * open,
                    "{how}: {what}, {told}: {} of its light, not {}",
                    got / open,
                    want / open
                );
            }
        }
    });
}

/// How many texels the pictures here are across.
const ACROSS: usize = 64;

/// The texels of a picture that is white at its top left and black elsewhere.
fn a_quarter() -> Vec<u8> {
    (0..ACROSS * ACROSS)
        .map(|i| i % ACROSS < ACROSS / 2 && i / ACROSS < ACROSS / 2)
        .flat_map(|white| {
            if white {
                [1.0; 4]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        })
        .flat_map(|v| half::f16::from_f32(v).to_le_bytes())
        .collect()
}

/// A slide is thrown on the floor as who stands behind the lamp sees it: its
/// left side to their left, its top away from them where the lamp looks down
/// ahead of them.
#[test]
fn a_slide_is_thrown_on_the_floor() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let ground = floor.at(DAffine3::IDENTITY, 0);
    // From straight over it: right in the picture is +X, up is +Y.
    let camera = Camera {
        pivot: DVec3::ZERO,
        distance: 2.0,
        rotation: DQuat::IDENTITY,
        ..Camera::default()
    };
    let quarter = a_quarter();
    let slide = SlidePicture {
        width: ACROSS as u32,
        height: ACROSS as u32,
        pixels: &quarter,
        keeps_shape: true,
    };
    let spot = |picture: Option<Slide>| PlacedLight {
        position: DVec3::new(0.0, 0.0, 3.0),
        amount: [9000.0; 3],
        cone: Some((1.4, 0.0)),
        picture,
        ..PlacedLight::default()
    };
    both_ways(&gpu, |view, how| {
        view.set_world([0.0; 3]);
        view.set_light_pictures(&gpu.device, &gpu.queue, 7, &[slide]);
        // The light in each quarter of the picture: left and right at the top,
        // then below, but for what is by the middle.
        let mut quarters = |picture: Option<Slide>| {
            let got = shot(
                &gpu,
                view,
                &camera,
                &[spot(picture)],
                &[ground],
                &[matt(0.3)],
            );
            let mut out = [0.0f32; 4];
            for (i, c) in got.color.iter().enumerate() {
                let (x, y) = (i as u32 % SIZE.0, i as u32 / SIZE.0);
                let off = (x.abs_diff(SIZE.0 / 2)).min(y.abs_diff(SIZE.1 / 2));
                if off > 8 {
                    let at = usize::from(x > SIZE.0 / 2) + 2 * usize::from(y > SIZE.1 / 2);
                    out[at] += sum(c);
                }
            }
            out
        };
        let open = quarters(None);
        for (right, lit) in [
            (Vec3::X, 0),
            (Vec3::NEG_X, 3),
            (Vec3::Y, 2),
            (Vec3::NEG_Y, 1),
        ] {
            let got = quarters(Some(Slide { picture: 0, right }));
            for i in 0..4 {
                let part = got[i] / open[i];
                let want = if i == lit { 1.0 } else { 0.0 };
                assert!(
                    (part - want).abs() < 0.03,
                    "{how}: right is {right}: {part} of the light in quarter {i}"
                );
            }
        }
    });
}

/// What a panel shows is what it shines: the floor under one a quarter of which
/// is white has a quarter of the light, and the camera before it sees the
/// picture the right way round.
#[test]
fn a_panel_shines_the_picture_it_shows() {
    let gpu = gpu_or_skip!();
    let floor = Solid::of(&primitives::grid(12.0, 4, 4));
    let square = Solid::of(&primitives::plane(2.0));
    let ground = floor.at(DAffine3::IDENTITY, 0);
    let quarter = a_quarter();
    let pictures = [SlidePicture {
        width: ACROSS as u32,
        height: ACROSS as u32,
        pixels: &quarter,
        keeps_shape: false,
    }];
    let light = |picture: bool| PlacedLight {
        position: DVec3::new(0.0, 0.0, 3.0),
        amount: [3000.0 * 4.0; 3],
        face: Some(Face {
            across: Vec3::X,
            along: Vec3::Y,
            round: false,
            spread: std::f32::consts::PI,
        }),
        traced_as_geometry: true,
        picture: picture.then_some(Slide {
            picture: 0,
            right: Vec3::X,
        }),
        ..PlacedLight::default()
    };
    both_ways(&gpu, |view, how| {
        view.set_world([0.0; 3]);
        view.set_light_pictures(&gpu.device, &gpu.queue, 7, &pictures);
        let lamp = hung(&square, 3.0, 1);
        let of = [matt(0.3), panel_of(3000.0)];
        let middle = Camera {
            pivot: DVec3::ZERO,
            distance: 0.2,
            rotation: DQuat::IDENTITY,
            ..Camera::default()
        };
        let mut lit = |picture| {
            all(&shot(
                &gpu,
                view,
                &middle,
                &[light(picture)],
                &[ground, lamp],
                &of,
            ))
        };
        let part = lit(true) / lit(false);
        assert!((part - 0.25).abs() < 0.005, "{how}: {part} of the light");
        // From under it, its own way up.
        let below = Camera {
            pivot: DVec3::new(0.0, 0.0, 3.0),
            distance: 1.5,
            rotation: DQuat::from_rotation_y(std::f64::consts::PI),
            ..Camera::default()
        };
        let got = shot(&gpu, view, &below, &[light(true)], &[lamp], &of);
        let (across, down) = (SIZE.0 as usize, SIZE.1 as usize);
        let at = |x: usize, y: usize| got.color[y * across + x][1] / 3000.0;
        let (left, right) = (across / 2 - 15, across / 2 + 15);
        let (top, bottom) = (down / 2 - 15, down / 2 + 15);
        let seen = [
            at(left, top),
            at(right, top),
            at(left, bottom),
            at(right, bottom),
        ];
        assert!(
            (seen[0] - 1.0).abs() < 0.01 && seen[1..].iter().all(|v| *v < 0.01),
            "{how}: {seen:?}"
        );
    });
}

// --- fog ------------------------------------------------------------------------

fn haze(thickness: f32, color: f32) -> Fog {
    Fog {
        thickness,
        height: 0.0,
        base: 0.0,
        top: 4.0,
        color: [color; 3],
        ahead: 0.0,
    }
}

/// White fog in a room as bright from every side as every other is not to be
/// seen: what it takes from a ray it gives it from beside. And black fog takes
/// from what is in it what its thickness by the way there comes to.
#[test]
fn fog_takes_no_more_light_than_it_gives() {
    let gpu = gpu_or_skip!();
    // Under all that is seen: with no ground there is no end to it.
    let square = Solid::of(&primitives::plane(1000.0));
    let floor = square.at(DAffine3::IDENTITY, 0);
    let camera = camera();
    let glows = PtSurface {
        emission: [1000.0; 3],
        ..matt(0.0)
    };
    let mirror = PtSurface {
        base_color: [1.0; 3],
        metallic: 1.0,
        roughness: 0.02,
        ..Default::default()
    };
    both_ways(&gpu, |view, how| {
        view.set_world([1000.0; 3]);
        for (what, height) in [("as thick up to its top", 0.0), ("thinner the higher", 0.8)] {
            view.set_fog(
                &gpu.device,
                Some(Fog {
                    height,
                    ahead: 0.5,
                    ..haze(0.02, 1.0)
                }),
            );
            let got = shot(&gpu, view, &camera, &[], &[floor], &[mirror]);
            let mean = all(&got) / (3000.0 * got.color.len() as f32);
            assert!((mean - 1.0).abs() < 0.01, "{how}, {what}: {mean}");
        }
        view.set_world([0.0; 3]);
        let fog = Fog {
            height: 0.8,
            ..haze(0.4, 0.0)
        };
        view.set_fog(&gpu.device, Some(fog));
        let got = shot(&gpu, view, &camera, &[], &[floor], &[glows]);
        // The middle of the picture looks at the pivot.
        let at = (SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) as usize;
        let eye = camera.eye();
        let first = got.first[at];
        let to = DVec3::new(first[0].into(), first[1].into(), first[2].into());
        const STEPS: i32 = 4000;
        let deep: f64 = (0..STEPS)
            .map(|i| {
                let t = (f64::from(i) + 0.5) / f64::from(STEPS);
                fog.at(eye.z + to.z * t) * to.length() / f64::from(STEPS)
            })
            .sum();
        let part = got.color[at][1] / 1000.0;
        assert!(
            (f64::from(part) / (-deep).exp() - 1.0).abs() < 0.02,
            "{how}: {part} gets through a fog {deep} deep"
        );
        view.set_fog(&gpu.device, None);
    });
}

/// The light a lamp sends into fog is seen in it: as much as comes of adding it
/// up along the ray by hand, for a sun, a lamp and a panel, and none of it
/// where something is in the way.
#[test]
fn a_beam_is_seen_in_the_fog() {
    let gpu = gpu_or_skip!();
    let square = Solid::of(&primitives::plane(0.2));
    let slab = Solid::of(&primitives::cube(1.0));
    let far = slab.at(to(0.0, 60.0, 0.0), 0);
    // Level, a metre and a half over the ground, past the lamp's beam.
    let camera = Camera {
        pivot: DVec3::new(0.0, 0.0, 1.5),
        distance: 3.0,
        rotation: DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2),
        fov_y: 0.05,
        ..Camera::default()
    };
    let eye = camera.eye();
    assert!((eye - DVec3::new(0.0, -3.0, 1.5)).length() < 1e-6, "{eye}");
    // So little of it is sent on that hardly any is a second time.
    let fog = Fog {
        ahead: 0.4,
        ..haze(0.1, 0.02)
    };
    let sends = |cosine: f64| {
        let g = f64::from(fog.ahead);
        (1.0 - g * g) / (4.0 * std::f64::consts::PI * (1.0 + g * g - 2.0 * g * cosine).powf(1.5))
    };
    const UP: f64 = 3.0;
    // One pixel's ray, by a hundredth of a metre at a time.
    let by_hand = |what: &str| -> f64 {
        const STEP: f64 = 0.01;
        let thick = f64::from(fog.thickness);
        (0..20_000)
            .map(|i| {
                let t = (f64::from(i) + 0.5) * STEP;
                let x = eye + DVec3::Y * t;
                let (e, toward, reach) = match what {
                    "the sun" => (f64::from(SUN), DVec3::Z, fog.top - x.z),
                    _ => {
                        let away = x - DVec3::new(0.0, 0.0, UP);
                        let r = away.length();
                        let lit = match what {
                            "a lamp" => 9000.0,
                            _ => 3000.0 * 0.04 * (-away.z / r).max(0.0),
                        };
                        (lit / (r * r), -away / r, r)
                    }
                };
                let gone = thick * (t + reach);
                e * thick * sends(DVec3::Y.dot(toward)) * (-gone).exp() * STEP
            })
            .sum::<f64>()
            * f64::from(fog.color[0])
    };
    both_ways(&gpu, |view, how| {
        view.set_world([0.0; 3]);
        view.set_fog(&gpu.device, Some(fog));
        for (what, light, panel) in lamps_over(&square, UP) {
            let of = [matt(0.0), panel_of(3000.0), matt(0.0)];
            let mut seen = |light: PlacedLight, covered: bool| {
                let mut meshes = vec![far];
                meshes.extend(panel);
                let lid = slab.at(
                    DAffine3::from_scale_rotation_translation(
                        DVec3::new(400.0, 400.0, 0.02),
                        DQuat::IDENTITY,
                        DVec3::new(0.0, 0.0, 2.5),
                    ),
                    2,
                );
                meshes.extend(covered.then_some(lid));
                let got = shot(&gpu, view, &camera, &[light], &meshes, &of);
                f64::from(all(&got)) / (3.0 * got.color.len() as f64)
            };
            let open = seen(light, false);
            let part = open / by_hand(what);
            assert!((part - 1.0).abs() < 0.03, "{how}: {what}: {part} of it");
            let covered = seen(light, true) / open;
            assert!(covered < 0.02, "{how}: {what}: {covered} past a lid");
            let unshaded = PlacedLight {
                shadowed: !1,
                ..light
            };
            let through = seen(unshaded, true) / open;
            assert!(
                (through - 1.0).abs() < 0.03,
                "{how}: {what}: {through} past a lid that throws no shadow"
            );
        }
        view.set_fog(&gpu.device, None);
    });
}

// --- the mixer --------------------------------------------------------------------

/// The mixer's channels are the picture taken apart: together they are it, each
/// is what its lamp alone gives, and keeping them changes nothing of it.
#[test]
fn the_mixer_takes_the_picture_apart() {
    let gpu = gpu_or_skip!();
    let room = Room::new();
    let square = Solid::of(&primitives::plane(0.2));
    let camera = camera();
    let [_, (_, lamp, _), (_, panel, _)] = lamps_over(&square, 2.0);
    let lamp = PlacedLight {
        position: DVec3::new(1.5, -2.0, 2.0),
        channel: 1,
        ..lamp
    };
    let panel = PlacedLight {
        channel: 2,
        amount: [60_000.0 * 0.04; 3],
        ..panel
    };
    let out = |l: PlacedLight| PlacedLight {
        amount: [0.0; 3],
        ..l
    };
    both_ways(&gpu, |view, how| {
        let mut meshes = room.meshes(to(0.0, 0.0, 0.5));
        meshes.push(PtMesh {
            surface: 3,
            ..hung(&square, 2.0, 0)
        });
        // `on`: the world, what glows, the sun, the lamp and the panel.
        let mut picture = |on: [bool; 5], mix: bool| {
            view.path_trace_mix = mix;
            view.set_world(if on[0] {
                [300.0, 350.0, 450.0]
            } else {
                [0.0; 3]
            });
            let [grey, red, mut glows] = surfaces();
            if !on[1] {
                glows.emission = [0.0; 3];
            }
            let shines = area_light(
                if on[4] { 60_000.0 } else { 0.0 },
                PtPanel {
                    light: Some(2),
                    ..Default::default()
                },
            );
            let lights: Vec<PlacedLight> = [(sun(), on[2]), (lamp, on[3]), (panel, on[4])]
                .into_iter()
                .map(|(l, on)| if on { l } else { out(l) })
                .collect();
            shot(
                &gpu,
                view,
                &camera,
                &lights,
                &meshes,
                &[grey, red, glows, shines],
            )
        };
        let plain = picture([true; 5], false);
        assert!(plain.lights.is_empty());
        let mixed = picture([true; 5], true);
        let same = apart(&plain.color, &mixed.color);
        assert!(same < 1e-4, "{how}: {same} off for being taken apart");
        assert_eq!(mixed.lights.len(), 5, "{how}");
        let together: Vec<[f32; 3]> = (0..mixed.color.len())
            .map(|i| std::array::from_fn(|c| mixed.lights.iter().map(|l| l[i][c]).sum()))
            .collect();
        let off = apart(&mixed.color, &together);
        assert!(off < 1e-3, "{how}: the channels are {off} off the picture");
        let whole = all(&mixed);
        for k in 0..5 {
            let mut on = [false; 5];
            on[k] = true;
            let alone = all(&picture(on, false));
            let kept: f32 = mixed.lights[k].iter().map(sum).sum();
            assert!(alone > 0.005 * whole, "{how}: channel {k} is of nothing");
            assert!(
                (kept / alone - 1.0).abs() < 0.03,
                "{how}: channel {k} has {} of what its light alone gives",
                kept / alone
            );
        }
    });
}

// --- the two views -----------------------------------------------------------------

/// What the rasterised view shows of a lamp is what the path tracer does: a
/// slide's picture, a panel's, the fog they shine into, the shade in it, and
/// the thing a lamp leaves alone.
#[test]
fn the_two_views_show_the_same_light() {
    let gpu = gpu_or_skip!();
    let (floor, block) = (primitives::grid(12.0, 4, 4), primitives::cube(1.0));
    let square = Solid::of(&primitives::plane(1.0));
    let camera = Camera {
        distance: 7.0,
        ..camera()
    };
    let stands = to(0.6, 0.2, 0.5);
    let quarter = a_quarter();
    let pictures = [true, false].map(|keeps_shape| SlidePicture {
        width: ACROSS as u32,
        height: ACROSS as u32,
        pixels: &quarter,
        keeps_shape,
    });
    let at = DVec3::new(-2.0, -1.0, 3.0);
    let aim = (DVec3::new(0.3, 0.0, 0.0) - at).normalize();
    let spot = PlacedLight {
        position: at,
        direction: aim.as_vec3(),
        amount: [200_000.0; 3],
        radius: 0.02,
        cone: Some((1.0, 0.2)),
        ..PlacedLight::default()
    };
    let slide = |picture| {
        Some(Slide {
            picture,
            right: Vec3::X,
        })
    };
    let panel = PlacedLight {
        position: DVec3::new(0.0, 0.0, 3.0),
        amount: [60_000.0; 3],
        face: Some(Face {
            across: Vec3::X * 0.5,
            along: Vec3::Y * 0.5,
            round: false,
            spread: std::f32::consts::PI,
        }),
        radius: 0.56,
        traced_as_geometry: true,
        ..PlacedLight::default()
    };
    let with = |picture, light: PlacedLight| PlacedLight {
        picture: slide(picture),
        ..light
    };
    let fog = Fog {
        ahead: 0.3,
        ..haze(0.08, 0.5)
    };
    let graph = kreate_scene::shader::ShaderGraph::standard(
        "dark",
        kreate_math::SceneRgb::new(0.1, 0.1, 0.1),
        0.0,
        0.9,
    );
    let compiled = kreate_shader::compile(&graph).expect("compiles");
    let mut wrong = Vec::new();
    // How far off they may be, as parts of the light there is: a panel's
    // picture is drawn blurred by how far off it is, and what the fog sends on
    // to more fog is left out.
    let (alike, blurred, once) = (0.06, 0.2, 0.25);
    for (what, light, fog, most) in [
        ("a spot", spot, None, alike),
        ("a spot with a slide", with(0, spot), None, alike),
        ("a panel", panel, None, alike),
        ("a panel with a picture", with(1, panel), None, blurred),
        ("the sun in fog", sun(), Some(fog), once),
        ("a spot with a slide in fog", with(0, spot), Some(fog), once),
        ("a panel in fog", panel, Some(fog), once),
        (
            "a spot that leaves the block alone",
            PlacedLight { lit: !2, ..spot },
            None,
            alike,
        ),
        (
            "a spot in whose light it throws no shadow",
            PlacedLight {
                shadowed: !2,
                ..spot
            },
            Some(fog),
            once,
        ),
    ] {
        let shows = |traced: bool| {
            let mut view = view_of(&gpu, traced);
            view.path_trace = traced;
            view.set_world([0.0; 3]);
            view.set_display(
                &gpu.queue,
                Display {
                    white: [1.0; 3],
                    view: kreate_math::ViewTransform::AgX,
                    exposure: -8.5,
                },
            );
            view.contact_shadows = false;
            view.ambient_occlusion = false;
            view.show_reflections = false;
            view.set_materials(
                &gpu.device,
                &gpu.queue,
                &[MaterialSource {
                    wgsl: &compiled.wgsl,
                    constants: &compiled.constants,
                    pictures: &[],
                    meanwhile: None,
                }],
            );
            view.set_light_pictures(&gpu.device, &gpu.queue, 7, &pictures);
            view.set_fog(&gpu.device, fog);
            let parts = [&floor, &block].map(RenderMeshCpu::extract);
            let drawn = parts.each_ref().map(|cpu| {
                kreate_render::GpuMesh::upload(
                    &gpu.device,
                    &gpu.queue,
                    &view.layouts,
                    cpu,
                    glam::Vec4::ONE,
                )
            });
            let mut draws = vec![
                Draw::new(&drawn[0], DAffine3::IDENTITY),
                Draw::new(&drawn[1], stands).with_light_class(1),
            ];
            let mut last = None;
            if traced {
                let solids = [&floor, &block].map(Solid::of);
                let mut meshes = vec![
                    solids[0].at(DAffine3::IDENTITY, 0),
                    PtMesh {
                        light_class: 1,
                        ..solids[1].at(stands, 0)
                    },
                ];
                if light.face.is_some() {
                    meshes.push(hung(&square, 3.0, 1));
                }
                let of = [matt(0.1), panel_of(60_000.0)];
                shot(&gpu, &mut view, &camera, &[light], &meshes, &of);
                last = Some(frame_lit(&gpu, &mut view, &camera, &[light]));
            } else {
                for _ in 0..kreate_render::accum::SAMPLES {
                    last = Some(frame_drawn(&gpu, &mut view, &camera, &[light], &mut draws));
                }
            }
            let shown = pixels(&gpu, &last.expect("a frame"));
            if let Ok(to) = std::env::var("LIGHTS_SEEN") {
                let name = format!("{to}/{}-{traced}.png", what.replace(' ', "-"));
                image::save_buffer(name, &shown, SIZE.0, SIZE.1, image::ColorType::Rgba8)
                    .expect("saves");
            }
            shown
        };
        let (raster, traced) = (shows(false), shows(true));
        let grey = |p: &[u8]| -> Vec<f32> {
            let (texels, _) = p.as_chunks::<4>();
            texels.iter().map(|t| f32::from(t[1])).collect()
        };
        let (raster, traced) = (grey(&raster), grey(&traced));
        let bright = traced.iter().sum::<f32>() / traced.len() as f32;
        let off = raster.iter().zip(&traced).map(|(a, b)| (a - b).abs());
        let off = off.sum::<f32>() / raster.len() as f32;
        let more = raster.iter().sum::<f32>() / raster.len() as f32 - bright;
        eprintln!("{what}: {off} of 255 off ({more:+}) where the mean is {bright}");
        if bright < 3.0 || off > most * bright {
            wrong.push(format!("{what}: {off} off a mean of {bright}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A scene with nothing in it is a picture of the sky, and no error.
#[test]
fn an_empty_scene_is_a_picture_of_the_sky() {
    let gpu = gpu_or_skip!();
    both_ways(&gpu, |view, how| {
        let got = shot(&gpu, view, &camera(), &[sun()], &[], &[]);
        let sky = got.color.iter().all(|c| (c[2] / 450.0 - 1.0).abs() < 1e-3);
        assert!(sky, "{how}: {:?}", got.color[0]);
    });
}
