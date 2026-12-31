//! What stands still in a view keeps still while something else moves.
//!
//! A scene that is played is drawn anew every frame, each time with the camera
//! nudged by another fraction of a pixel, which the average over the frames
//! smooths the edges with. What is laid over the picture is not averaged: the
//! grid, the edges and the shadow on the floor shook with the nudge, and flew
//! in and out of the faces they lie on. The floor of that shadow followed the
//! lowest thing in the scene as well, so a foot dipping into the ground turned
//! the whole floor dark for a frame.

use kreate_render::display::Display;
use kreate_render::lights::{Falloff, PlacedLight};
use kreate_render::studio::Preset;
use kreate_render::viewport::{Draw, MaterialSource, ShadingMode, Viewport};
use kreate_render::{Camera, Gpu, GpuMesh, GpuOptions, Projection, RenderMeshCpu};
use kreate_scene::shader::{Link, Node, NodeKind, ShaderGraph};

const W: u32 = 512;
const H: u32 = 320;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The materials there are, by their place.
const PLAIN: &[u32] = &[0];
/// Every other square of it cut away.
const HOLED: &[u32] = &[1];
/// Cut away, all of it.
const GONE: &[u32] = &[2];

type Pixels = Vec<[u8; 4]>;

struct Stage {
    gpu: Gpu,
    view: Viewport,
    camera: Camera,
    cube: GpuMesh,
    floor: GpuMesh,
    target: wgpu::Texture,
    /// One at a time: see `rendered.rs`.
    _turn: std::sync::MutexGuard<'static, ()>,
}

fn holed_graphs() -> [ShaderGraph; 3] {
    let color = kreate_math::SceneRgb::new(0.6, 0.6, 0.62);
    let plain = ShaderGraph::standard("plain", color, 0.0, 0.5);
    let cut = |by: f32| {
        let mut graph = plain.clone();
        if let NodeKind::Surface { alpha, clip, .. } = &mut graph.nodes[0].kind {
            (*alpha, *clip) = (by, 0.5);
        }
        graph
    };
    let mut holed = cut(1.0);
    let white = kreate_math::SceneRgb::new(1.0, 1.0, 1.0);
    let black = kreate_math::SceneRgb::new(0.0, 0.0, 0.0);
    let squares = holed
        .add_node(Node::new(
            "squares",
            NodeKind::Checker {
                scale: 1.0,
                color1: white,
                color2: black,
            },
        ))
        .expect("there is room");
    holed
        .link(Link {
            from_node: squares,
            from_socket: 1,
            to_node: 0,
            to_socket: 5,
        })
        .expect("a scalar into the opacity");
    [plain.clone(), holed, cut(0.2)]
}

impl Stage {
    /// A view of the grid, with everything that is laid over a picture off
    /// but the grid. `None` when there is no GPU.
    fn new(shading: ShadingMode) -> Option<Self> {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let opts = GpuOptions::default();
        let instance = Gpu::create_instance(&opts);
        let gpu = match pollster::block_on(Gpu::new(instance, &opts, None)) {
            Ok(gpu) => gpu,
            Err(e) => {
                eprintln!("no GPU adapter; skipping: {e}");
                return None;
            }
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let mut view = Viewport::new(device, FORMAT, W, H);
        view.shading = shading;
        view.temporal_aa = true;
        view.show_ground_shadow = false;
        view.show_outline = false;
        view.show_feature_edges = false;
        view.show_wireframe = false;
        view.set_world([3.0; 3]);
        view.backdrop = Some([[6.0, 7.9, 11.2], [36.0, 36.4, 37.3]]);
        view.set_display(
            queue,
            Display {
                white: [1.0; 3],
                exposure: -3.2,
                ..Default::default()
            },
        );
        let compiled =
            holed_graphs().map(|graph| kreate_shader::compile(&graph).expect("compiles"));
        let sources: Vec<_> = compiled
            .iter()
            .map(|c| MaterialSource {
                wgsl: &c.wgsl,
                constants: &c.constants,
                pictures: &[],
                meanwhile: None,
            })
            .collect();
        view.set_materials(device, queue, &sources);
        view.set_transmissive(&[0.0; 3]);
        let cut = compiled.iter().map(|c| c.may_cut()).collect::<Vec<_>>();
        assert_eq!(cut, [false, true, true]);
        view.set_cut_outs(&cut);
        let up = |mesh: &kreate_mesh::MeshData| {
            let mesh = RenderMeshCpu::extract(mesh);
            GpuMesh::upload(device, queue, &view.layouts, &mesh, glam::Vec4::ONE)
        };
        let cube = up(&kreate_mesh::primitives::cube(1.0));
        let floor = up(&kreate_mesh::primitives::grid(5.0, 2, 2));
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut camera = Camera {
            distance: 9.0,
            ..Camera::default()
        };
        camera.pivot = glam::DVec3::new(0.0, 0.0, 0.4);
        Some(Self {
            view,
            camera,
            cube,
            floor,
            target,
            gpu,
            _turn: turn,
        })
    }

    /// The next frame of a scene that is played: `cubes` and, where one is
    /// asked for, a floor that wears a material at a height.
    fn frame(&mut self, cubes: &[glam::DVec3], floor: Option<(f64, &'static [u32])>) -> Pixels {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let mut draws: Vec<Draw> = Vec::new();
        for (k, at) in cubes.iter().enumerate() {
            let at = glam::DAffine3::from_translation(*at);
            let cube = Draw::new(&self.cube, at).with_materials(PLAIN);
            draws.push(cube.selected(self.view.show_outline && k == 0));
        }
        if let Some((z, wears)) = floor {
            let at = glam::DAffine3::from_translation(glam::DVec3::Z * z);
            draws.push(Draw::new(&self.floor, at).with_materials(wears));
        }
        let room = Preset::Studio;
        let sun = PlacedLight {
            falloff: Falloff::Parallel,
            direction: -room.key_direction().normalize(),
            amount: room.key_color().map(|c| c * room.key_lux()),
            angular_radius: 0.1,
            cast_shadow: true,
            ..Default::default()
        };
        self.view.restart_accumulation();
        self.view
            .set_lights(device, queue, self.camera.eye(), &[sun]);
        self.view.prepare(device, queue, &self.camera, &mut draws);
        let mut encoder = device.create_command_encoder(&Default::default());
        let into = self.target.create_view(&Default::default());
        self.view.render(&mut encoder, &into, &draws);
        let row = (W * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let back = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * H),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &back,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(H),
                },
            },
            self.target.size(),
        );
        queue.submit([encoder.finish()]);
        back.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device answers");
        let bytes = back.slice(..).get_mapped_range();
        bytes
            .chunks(row as usize)
            .flat_map(|line| line[..W as usize * 4].as_chunks::<4>().0)
            .copied()
            .collect()
    }

    /// Where a point of the world is in the picture.
    fn pixel(&self, at: glam::DVec3) -> (i32, i32) {
        let to = (at - self.camera.eye()).as_vec3().extend(1.0);
        let clip = self.camera.view_projection(f64::from(W) / f64::from(H)) * to;
        let ndc = clip.truncate() / clip.w;
        (
            ((ndc.x * 0.5 + 0.5) * W as f32) as i32,
            ((0.5 - ndc.y * 0.5) * H as f32) as i32,
        )
    }
}

fn apart(a: &[u8; 4], b: &[u8; 4]) -> f32 {
    (0..3).map(|c| f32::from(a[c].abs_diff(b[c]))).sum::<f32>() / 3.0
}

/// The mean difference of the pixels in a square round `at`.
fn around(a: &Pixels, b: &Pixels, at: (i32, i32), reach: i32) -> f32 {
    let mut sum = (0.0, 0);
    for y in at.1 - reach..=at.1 + reach {
        for x in at.0 - reach..=at.0 + reach {
            assert!((0..W as i32).contains(&x) && (0..H as i32).contains(&y));
            let i = (y * W as i32 + x) as usize;
            sum = (sum.0 + apart(&a[i], &b[i]), sum.1 + 1);
        }
    }
    sum.0 / sum.1 as f32
}

/// How many pixels are further apart than `by`.
fn differ(a: &Pixels, b: &Pixels, by: f32) -> usize {
    a.iter().zip(b).filter(|(a, b)| apart(a, b) > by).count()
}

#[test]
fn what_is_laid_over_a_picture_does_not_shake_while_something_moves() {
    for (shading, floor) in [
        (ShadingMode::Studio, (0.0, PLAIN)),
        (ShadingMode::Material, (0.0, PLAIN)),
        (ShadingMode::Material, (0.3, HOLED)),
        (ShadingMode::Rendered, (0.0, PLAIN)),
    ] {
        let Some(mut stage) = Stage::new(shading) else {
            return;
        };
        stage.view.show_ground_shadow = true;
        stage.view.show_outline = true;
        stage.view.show_feature_edges = true;
        stage.view.show_wireframe = true;
        let still = [
            glam::DVec3::new(-0.4, 1.6, 0.5),
            glam::DVec3::new(-1.6, 0.0, 0.5),
        ];
        let mut frames = Vec::new();
        for i in 0..40 {
            let moves = glam::DVec3::new(2.0, -0.6, 0.5) + glam::DVec3::Z * f64::from(i) * 0.02;
            let frame = stage.frame(&[still[0], still[1], moves], Some(floor));
            // The mean over the frames has to fill first.
            if i >= 20 {
                frames.push(frame);
            }
        }
        // The part of the picture that nothing moves in.
        let (mut mean, mut worst, mut n) = (0.0f32, 0.0f32, 0);
        for i in (0..(W * H) as usize).filter(|i| i % (W as usize) < W as usize * 45 / 100) {
            let steps = frames.windows(2).map(|w| apart(&w[0][i], &w[1][i]));
            let change = steps.sum::<f32>() / (frames.len() - 1) as f32;
            (mean, worst, n) = (mean + change, worst.max(change), n + 1);
        }
        mean /= n as f32;
        assert!(
            mean < 0.15 && worst < 15.0,
            "{shading:?} over {floor:?}: a pixel changes by {mean} a frame, one by {worst}"
        );
    }
}

/// What is cut away of a surface hides nothing of the grid behind it.
#[test]
fn the_grid_shows_through_the_holes_of_a_surface() {
    let Some(mut stage) = Stage::new(ShadingMode::Material) else {
        return;
    };
    let mut shot = |floor: Option<(f64, &'static [u32])>| {
        let mut last = Vec::new();
        for _ in 0..12 {
            last = stage.frame(&[], floor);
        }
        last
    };
    let none = shot(None);
    let gone = shot(Some((0.3, GONE)));
    let whole = shot(Some((0.3, PLAIN)));
    let holed = shot(Some((0.3, HOLED)));
    assert_eq!(differ(&none, &gone, 4.0), 0, "what is not there hides it");
    let hidden = differ(&none, &whole, 4.0);
    let half = differ(&none, &holed, 4.0);
    assert!(hidden > 10_000, "the floor hides {hidden} pixels");
    let share = half as f32 / hidden as f32;
    assert!((0.35..0.7).contains(&share), "half of it hides {share}");
}

#[test]
fn a_foot_that_dips_into_the_ground_leaves_the_floor_as_it_was() {
    for projection in [Projection::Perspective, Projection::Orthographic] {
        for floor in [Some((0.0, PLAIN)), None] {
            let Some(mut stage) = Stage::new(ShadingMode::Material) else {
                return;
            };
            stage.camera.projection = projection;
            stage.view.temporal_aa = false;
            stage.view.accumulate = false;
            stage.view.show_ground_shadow = true;
            // Beside the one that stays, and on the floor behind and before them.
            let spots = [(-1.4, -0.8, 0.0), (0.0, 1.5, 0.0), (0.2, -1.2, 0.0)]
                .map(|at| stage.pixel(glam::DVec3::from(at)));
            let mut shot = |z: f64| {
                let steps = glam::DVec3::new(1.4, 0.0, 0.5 + z);
                stage.frame(&[glam::DVec3::new(-1.4, 0.0, 0.5), steps], floor)
            };
            let stands = shot(0.0);
            for dip in [-0.002, -0.01, -0.02] {
                let dips = shot(dip);
                for at in spots {
                    let change = around(&stands, &dips, at, 5);
                    assert!(
                        change < 1.0,
                        "{projection:?}, {floor:?}: {dip} m deep the floor at {at:?} \
                         changed by {change}"
                    );
                }
            }
        }
    }
}

/// Where something of an animation goes deep, the floor goes with it once and
/// stays there while the scene plays.
#[test]
fn the_shadows_floor_does_not_go_up_and_down_with_an_animation() {
    let Some(mut stage) = Stage::new(ShadingMode::Material) else {
        return;
    };
    stage.view.temporal_aa = false;
    stage.view.accumulate = false;
    stage.view.show_ground_shadow = true;
    let mut shot = |plays: bool, z: f64| {
        stage.view.plays = plays;
        let falls = glam::DVec3::new(1.8, 0.0, z);
        stage.frame(&[glam::DVec3::new(-1.4, 0.0, 0.5), falls], None)
    };
    let beside = |a: &Pixels, b: &Pixels, at: (i32, i32)| around(a, b, at, 6);
    let (up, down) = (shot(false, 1.0), shot(false, -1.0));
    let first = shot(true, 1.0);
    let sunk = shot(true, -1.0);
    let back = shot(true, 1.0);
    let rest = shot(false, 1.0);
    let at = stage.pixel(glam::DVec3::new(-1.4, -0.7, 0.0));
    assert!(
        beside(&up, &down, at) > 3.0,
        "it does follow what goes deep: {}",
        beside(&up, &down, at)
    );
    assert!(beside(&up, &first, at) < 0.5);
    assert!(beside(&down, &sunk, at) < 1.0);
    assert!(
        beside(&sunk, &back, at) < 1.0,
        "it came back up: {}",
        beside(&sunk, &back, at)
    );
    assert_eq!(differ(&up, &rest, 1.0), 0, "at rest it is as it was");
}

/// The shadow lies on a floor modelled on the ground, and does not come
/// through one half a centimetre above it.
#[test]
fn the_ground_shadow_lies_on_a_floor_on_the_ground_and_under_a_higher_one() {
    for projection in [Projection::Perspective, Projection::Orthographic] {
        let Some(mut stage) = Stage::new(ShadingMode::Material) else {
            return;
        };
        stage.camera.projection = projection;
        stage.view.temporal_aa = false;
        stage.view.accumulate = false;
        let mut change = |z: f64| {
            let cubes = [glam::DVec3::new(0.0, 0.0, 0.5 + z)];
            stage.view.show_ground_shadow = false;
            let without = stage.frame(&cubes, Some((z, PLAIN)));
            stage.view.show_ground_shadow = true;
            let with = stage.frame(&cubes, Some((z, PLAIN)));
            let at = stage.pixel(glam::DVec3::new(0.0, -0.7, z));
            around(&without, &with, at, 4)
        };
        let (on, above) = (change(0.0), change(0.005));
        assert!(on > 3.0, "{projection:?}: no shadow on the floor, {on}");
        assert!(
            above < 0.5,
            "{projection:?}: it came through the floor, {above}"
        );
    }
}
