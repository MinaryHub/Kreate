//! What a view keeps from one frame to the next shows nothing but this frame.
//!
//! A frame's draws are recorded once and played again, shadow maps stay while
//! nothing in them changes, all meshes lie in a few shared buffers, and the
//! lit view draws the depth before it shades. Each of them is a way for a
//! picture to show what is not there: a thing that was deleted, one where it
//! was before it was moved, another mesh that has taken a place in the buffers.
//!
//! So a crowd is changed a step at a time in front of one viewport that lasts,
//! and each step is drawn by a new one as well.

use kreate_mesh::MeshData;
use kreate_render::lights::{Falloff, PlacedLight};
use kreate_render::viewport::{Draw, MaterialSource, ShadingMode, Viewport};
use kreate_render::{Camera, GpuMesh, GpuOptions, RenderMeshCpu};
use kreate_scene::shader::{NodeKind, ShaderGraph};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SIZE: (u32, u32) = (240, 180);

type Pixels = Vec<[u8; 4]>;

fn gpu() -> Option<(kreate_render::Gpu, std::sync::MutexGuard<'static, ()>)> {
    // One at a time: see `rendered.rs`.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let opts = GpuOptions::default();
    let instance = kreate_render::Gpu::create_instance(&opts);
    match pollster::block_on(kreate_render::Gpu::new(instance, &opts, None)) {
        Ok(gpu) => Some((gpu, turn)),
        Err(e) => {
            eprintln!("no GPU adapter; skipping: {e}");
            None
        }
    }
}

fn viewport(gpu: &kreate_render::Gpu, shading: ShadingMode) -> Viewport {
    let mut v = Viewport::new(&gpu.device, FORMAT, SIZE.0, SIZE.1);
    v.shading = shading;
    v.show_grid = false;
    v.show_bloom = false;
    v.background = wgpu::Color::WHITE;
    // Each frame alone, and not what the last one left.
    v.accumulate = false;
    v.temporal_aa = false;
    // The lights here bring a few lux.
    v.set_display(
        &gpu.queue,
        kreate_render::display::Display {
            white: [1.0; 3],
            view: kreate_math::ViewTransform::AgX,
            exposure: 0.0,
        },
    );
    v
}

fn read(gpu: &kreate_render::Gpu, viewport: &mut Viewport, draws: &[Draw]) -> Pixels {
    let (width, height) = viewport.target_size();
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    viewport.render(
        &mut encoder,
        &target.create_view(&Default::default()),
        draws,
    );
    let row = (width * 4).next_multiple_of(256);
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row * height),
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
                rows_per_image: Some(height),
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
    data.chunks(row as usize)
        .flat_map(|line| line[..width as usize * 4].chunks(4))
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect()
}

fn upload(gpu: &kreate_render::Gpu, viewport: &Viewport, mesh: &MeshData) -> GpuMesh {
    GpuMesh::upload(
        &gpu.device,
        &gpu.queue,
        &viewport.layouts,
        &RenderMeshCpu::extract(mesh),
        glam::Vec4::ONE,
    )
}

/// How far apart two pixels are, in the channel in which they are furthest.
fn apart(a: &[u8; 4], b: &[u8; 4]) -> u8 {
    (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0)
}

/// How many pixels are further apart than `by`.
fn differ(a: &Pixels, b: &Pixels, by: u8) -> usize {
    a.iter().zip(b).filter(|(a, b)| apart(a, b) > by).count()
}

/// What a material of the crowd is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Plain([f32; 3]),
    /// Clear, and seen through.
    Glass,
    /// Cut away, all of it.
    Gone,
}

impl Look {
    fn graph(self) -> ShaderGraph {
        let color = match self {
            Self::Plain(c) => c,
            _ => [1.0; 3],
        };
        let mut graph = ShaderGraph::standard(
            "look",
            kreate_math::SceneRgb::new(color[0], color[1], color[2]),
            0.0,
            0.6,
        );
        if let NodeKind::Surface {
            transmission,
            alpha,
            clip,
            ..
        } = &mut graph.nodes[0].kind
        {
            match self {
                Self::Plain(_) => {}
                Self::Glass => *transmission = 1.0,
                Self::Gone => (*alpha, *clip) = (0.2, 0.5),
            }
        }
        graph
    }
}

/// Hands the materials over as the application does.
fn dress(gpu: &kreate_render::Gpu, viewport: &mut Viewport, looks: &[Look]) {
    let compiled: Vec<_> = looks
        .iter()
        .map(|look| kreate_shader::compile(&look.graph()).expect("compiles"))
        .collect();
    let sources: Vec<_> = compiled
        .iter()
        .map(|c| MaterialSource {
            wgsl: &c.wgsl,
            constants: &c.constants,
            pictures: &[],
            meanwhile: None,
        })
        .collect();
    viewport.set_materials(&gpu.device, &gpu.queue, &sources);
    let clear = looks.iter().map(|l| f32::from(u8::from(*l == Look::Glass)));
    viewport.set_transmissive(&clear.collect::<Vec<_>>());
    viewport.set_cut_outs(&compiled.iter().map(|c| c.may_cut()).collect::<Vec<_>>());
}

struct Thing {
    mesh: usize,
    at: glam::DAffine3,
    materials: [u32; 2],
    selected: bool,
}

/// A hundred and fifty things on a floor.
struct Crowd {
    /// Let go one at a time, so that the next one uploaded has its place.
    meshes: Vec<Option<GpuMesh>>,
    things: Vec<Thing>,
    looks: Vec<Look>,
    camera: Camera,
    lights: Vec<PlacedLight>,
}

/// A cube whose upper half wears another material than the rest.
fn in_two() -> MeshData {
    use kreate_mesh::attribute::{names, AttrData, Domain};
    let mut cube = kreate_mesh::primitives::cube(1.0);
    let slots = (0..cube.num_faces() as i32).map(|f| f % 2);
    let slots = AttrData::I32(slots.collect::<Vec<_>>().into());
    cube.attributes_mut()
        .insert(names::MATERIAL_INDEX, Domain::Face, slots);
    cube
}

fn place(i: usize) -> glam::DAffine3 {
    let (x, y) = ((i % 15) as f64 - 7.0, (i / 15) as f64 - 4.5);
    glam::DAffine3::from_rotation_translation(
        glam::DQuat::from_rotation_z(i as f64 * 0.7),
        glam::DVec3::new(x * 1.6, y * 1.6, 0.5),
    )
}

const CUBE: usize = 0;
const BALL: usize = 1;
const POLE: usize = 2;
const TWO: usize = 3;
const RING: usize = 4;
const FLOOR: usize = 5;

impl Crowd {
    fn new(gpu: &kreate_render::Gpu, viewport: &Viewport) -> Self {
        use kreate_mesh::primitives as p;
        let meshes = [
            p::cube(1.0),
            p::uv_sphere(0.5, 16, 8),
            p::cylinder(0.3, 1.0, 24),
            in_two(),
            // Too many triangles to be drawn where nobody sees it.
            p::torus(0.5, 0.15, 64, 32),
            p::grid(40.0, 2, 2),
        ];
        let mut things: Vec<Thing> = (0..150)
            .map(|i| Thing {
                mesh: [CUBE, BALL, POLE, TWO, RING][i % 5],
                at: place(i),
                materials: [(i % 3) as u32, ((i + 1) % 3) as u32],
                selected: false,
            })
            .collect();
        things[31].materials = [3, 3];
        things[92].materials = [4, 1];
        things.push(Thing {
            mesh: FLOOR,
            at: glam::DAffine3::IDENTITY,
            materials: [2, 2],
            selected: false,
        });
        Self {
            meshes: meshes
                .iter()
                .map(|mesh| Some(upload(gpu, viewport, mesh)))
                .collect(),
            things,
            looks: vec![
                Look::Plain([0.8, 0.1, 0.1]),
                Look::Plain([0.1, 0.6, 0.2]),
                Look::Plain([0.7, 0.7, 0.75]),
                Look::Glass,
                Look::Gone,
            ],
            camera: Camera {
                pivot: glam::DVec3::new(0.0, 0.0, 0.3),
                distance: 26.0,
                rotation: glam::DQuat::from_rotation_z(0.3) * glam::DQuat::from_rotation_x(0.9),
                ..Camera::default()
            },
            lights: vec![
                PlacedLight {
                    falloff: Falloff::Parallel,
                    direction: glam::Vec3::new(-0.5, -0.35, -0.79).normalize(),
                    amount: [3.0; 3],
                    angular_radius: 0.0046,
                    ..PlacedLight::default()
                },
                PlacedLight {
                    falloff: Falloff::InverseSquare,
                    position: glam::DVec3::new(2.0, -1.0, 5.0),
                    amount: [40.0; 3],
                    radius: 0.05,
                    ..PlacedLight::default()
                },
            ],
        }
    }

    /// One frame of it, and how many draws were recorded for that.
    fn frame(&self, gpu: &kreate_render::Gpu, viewport: &mut Viewport) -> (Pixels, usize) {
        let colors: Vec<[[f32; 4]; 2]> = self
            .things
            .iter()
            .map(|thing| {
                thing.materials.map(|m| match self.looks[m as usize] {
                    Look::Plain([r, g, b]) => [r, g, b, 1.0],
                    _ => [0.0; 4],
                })
            })
            .collect();
        let mut draws: Vec<Draw> = self
            .things
            .iter()
            .zip(&colors)
            .map(|(thing, colors)| {
                let mesh = self.meshes[thing.mesh].as_ref().expect("it is there");
                let mut draw = Draw::new(mesh, thing.at).selected(thing.selected);
                draw.material = thing.materials[0];
                draw.materials = &thing.materials;
                draw.colors = colors;
                draw
            })
            .collect();
        let (device, queue) = (&gpu.device, &gpu.queue);
        viewport.set_lights(device, queue, self.camera.eye(), &self.lights);
        viewport.prepare(device, queue, &self.camera, &mut draws);
        let pixels = read(gpu, viewport, &draws);
        (pixels, viewport.draws_recorded())
    }
}

/// What is done to the crowd between two frames.
type Step = (
    &'static str,
    fn(&kreate_render::Gpu, &mut Viewport, &mut Crowd),
);

/// Whether a step can be seen: wires have no materials, and only the lit views
/// have lamps.
fn shows(what: &str, shading: ShadingMode) -> bool {
    match what {
        "as it was" | "as it was, again" | "and stay" => false,
        "one wears something else" | "the materials change places" => {
            shading != ShadingMode::Wireframe
        }
        "the lamp is moved" => shading.lit(),
        _ => true,
    }
}

const STEPS: &[Step] = &[
    ("as it was", |_, _, _| {}),
    ("as it was, again", |_, _, _| {}),
    ("the camera goes round", |_, _, c| {
        c.camera.rotation = glam::DQuat::from_rotation_z(0.2) * c.camera.rotation;
    }),
    ("one is moved", |_, _, c| {
        c.things[70].at.translation += glam::DVec3::new(0.4, 0.3, 0.6);
    }),
    ("one is another thing", |_, _, c| c.things[72].mesh = RING),
    ("one wears something else", |_, _, c| {
        c.things[70].materials = [1, 2];
        c.things[73].materials[1] = 0;
    }),
    ("one is taken out", |_, _, c| {
        c.things.remove(20);
    }),
    ("one is put in front", |_, _, c| {
        let mut new = c.things.remove(101);
        new.at = place(20);
        c.things.insert(0, new);
    }),
    ("one is chosen", |_, _, c| c.things[64].selected = true),
    (
        "a mesh is another one, where the old one was",
        |gpu, v, c| {
            c.meshes[POLE] = None;
            let cone = kreate_mesh::primitives::cone(0.5, 1.2, 24);
            c.meshes[POLE] = Some(upload(gpu, v, &cone));
        },
    ),
    ("and another one, somewhere else", |gpu, v, c| {
        let bar = kreate_mesh::primitives::cylinder(0.2, 1.4, 9);
        c.meshes[POLE] = Some(upload(gpu, v, &bar));
    }),
    ("a mesh is written over", |gpu, _, c| {
        let mesh = kreate_mesh::primitives::cube(0.7);
        let cube = c.meshes[CUBE].as_mut().expect("there");
        assert!(cube.update_positions(&gpu.queue, &RenderMeshCpu::extract(&mesh)));
    }),
    ("the camera goes in among them", |_, _, c| {
        c.camera.distance = 5.0
    }),
    ("and looks about", |_, _, c| {
        c.camera.rotation = glam::DQuat::from_rotation_z(-0.5) * c.camera.rotation;
    }),
    ("and goes out", |_, _, c| c.camera.distance = 24.0),
    ("the materials change places", |gpu, v, c| {
        c.looks.swap(0, 1);
        c.looks.swap(2, 3);
        dress(gpu, v, &c.looks);
    }),
    ("the lamp is moved", |_, _, c| c.lights[1].position.x -= 3.0),
    ("most of them go", |_, _, c| {
        c.things.drain(9..140);
    }),
    ("a great many come", |_, _, c| {
        let at = |i: usize| {
            let (x, y) = ((i / 30) as f64 * 0.6 - 9.0, (i % 30) as f64 * 0.6 - 9.0);
            glam::DAffine3::from_scale_rotation_translation(
                glam::DVec3::splat(0.3),
                glam::DQuat::from_rotation_z(i as f64),
                glam::DVec3::new(x, y, 1.2),
            )
        };
        c.things.extend((0..900).map(|i| Thing {
            mesh: [CUBE, POLE, TWO][i % 3],
            at: at(i),
            materials: [(i % 3) as u32, 1],
            selected: false,
        }));
    }),
    ("and stay", |_, _, _| {}),
];

#[test]
fn a_view_that_lasts_is_the_one_a_new_viewport_draws() {
    let Some((gpu, _turn)) = gpu() else { return };
    for (shading, edges, contact) in [
        (ShadingMode::Studio, true, false),
        (ShadingMode::Flat, false, false),
        (ShadingMode::Wireframe, true, false),
        (ShadingMode::Material, false, true),
        (ShadingMode::Rendered, false, true),
        (ShadingMode::Rendered, true, false),
    ] {
        let name = format!("{shading:?}, edges {edges}, contact shadows {contact}");
        let ready = |viewport: &mut Viewport| {
            viewport.show_wireframe = edges;
            viewport.contact_shadows = contact;
            viewport.ambient_occlusion = contact;
            viewport.show_ground_shadow = false;
        };
        let mut lasts = viewport(&gpu, shading);
        ready(&mut lasts);
        let mut crowd = Crowd::new(&gpu, &lasts);
        dress(&gpu, &mut lasts, &crowd.looks);
        let (mut before, recorded) = crowd.frame(&gpu, &mut lasts);
        assert!(
            recorded > 100,
            "{name}: {recorded} draws in the first frame"
        );
        for (at, (what, step)) in STEPS.iter().enumerate() {
            step(&gpu, &mut lasts, &mut crowd);
            let (came, recorded) = crowd.frame(&gpu, &mut lasts);
            // The second frame records what is to be kept, and the third plays
            // it.
            if at == 1 {
                assert_eq!(recorded, 0, "{name}: nothing changed");
            }
            let mut fresh = viewport(&gpu, shading);
            ready(&mut fresh);
            dress(&gpu, &mut fresh, &crowd.looks);
            let (want, _) = crowd.frame(&gpu, &mut fresh);
            // To the bit, but for the edge of a shadow whose map was drawn as
            // seen from where the camera was then.
            let (by, allowed) = match shading.lit() {
                true => (5, came.len() / 400),
                false => (0, 0),
            };
            let off = differ(&came, &want, by);
            assert!(
                off <= allowed,
                "{name}: {what}: {off} of {} pixels are off by more than {by}",
                came.len(),
            );
            let changed = differ(&came, &before, 8);
            assert_eq!(
                changed > 0,
                shows(what, shading),
                "{name}: {what}: {changed} pixels changed"
            );
            before = came;
        }
    }
}

/// Of two things in the same place the first is the one that is seen, however
/// the picture is made: it is the one a click picks.
#[test]
fn of_two_in_one_place_the_first_is_seen() {
    let Some((gpu, _turn)) = gpu() else { return };
    const RED: [f32; 4] = [0.9, 0.05, 0.05, 1.0];
    const GREEN: [f32; 4] = [0.05, 0.9, 0.05, 1.0];
    for (shading, contact) in [
        (ShadingMode::Studio, false),
        (ShadingMode::Flat, false),
        (ShadingMode::Material, false),
        (ShadingMode::Material, true),
        (ShadingMode::Rendered, true),
    ] {
        let mut v = viewport(&gpu, shading);
        v.show_wireframe = false;
        v.show_ground_shadow = false;
        v.contact_shadows = contact;
        v.ambient_occlusion = contact;
        dress(
            &gpu,
            &mut v,
            &[
                Look::Plain([RED[0], RED[1], RED[2]]),
                Look::Plain([GREEN[0], GREEN[1], GREEN[2]]),
            ],
        );
        let cubes = [(); 2].map(|_| upload(&gpu, &v, &kreate_mesh::primitives::cube(2.0)));
        let camera = Camera {
            distance: 6.0,
            ..Camera::default()
        };
        let light = PlacedLight {
            falloff: Falloff::Parallel,
            direction: camera.forward().as_vec3(),
            amount: [3.0; 3],
            ..PlacedLight::default()
        };
        for first in [0, 1] {
            let colors = [[RED], [GREEN]];
            let mut draws: Vec<Draw> = [first, 1 - first]
                .iter()
                .map(|&i| {
                    let mut draw = Draw::new(&cubes[i], glam::DAffine3::IDENTITY);
                    draw.material = i as u32;
                    draw.colors = &colors[i];
                    draw
                })
                .collect();
            // Twice more, for the draws to be recorded and played.
            for _ in 0..3 {
                v.set_lights(&gpu.device, &gpu.queue, camera.eye(), &[light]);
                v.prepare(&gpu.device, &gpu.queue, &camera, &mut draws);
                let seen = read(&gpu, &mut v, &draws);
                let of = |channel: usize| {
                    seen.iter()
                        .filter(|c| {
                            (0..3).all(|o| o == channel || c[channel] > c[o].saturating_add(40))
                        })
                        .count()
                };
                let (red, green) = (of(0), of(1));
                let (this, other) = if first == 0 {
                    (red, green)
                } else {
                    (green, red)
                };
                assert!(
                    this > 2000 && other == 0,
                    "{shading:?}, contact {contact}, {first} first: {red} red, {green} green"
                );
            }
        }
    }
}

/// The depth is drawn before anything is shaded, but not of what lets the
/// light by: a card that is cut away hides nothing, and glass is seen through.
#[test]
fn what_is_cut_away_or_clear_hides_nothing() {
    let Some((gpu, _turn)) = gpu() else { return };
    let looks = [Look::Plain([0.9, 0.1, 0.1]), Look::Gone, Look::Glass];
    let mut v = viewport(&gpu, ShadingMode::Rendered);
    v.show_wireframe = false;
    v.show_reflections = false;
    v.contact_shadows = true;
    v.ambient_occlusion = false;
    dress(&gpu, &mut v, &looks);
    let cube = upload(&gpu, &v, &kreate_mesh::primitives::cube(2.0));
    let card = upload(&gpu, &v, &kreate_mesh::primitives::cube(1.0));
    let camera = Camera {
        distance: 8.0,
        ..Camera::default()
    };
    // Between the eye and the cube, all across the view.
    let ahead = glam::DAffine3::from_scale_rotation_translation(
        glam::DVec3::new(8.0, 8.0, 0.02),
        camera.rotation,
        camera.eye() + camera.forward() * 3.0,
    );
    let light = PlacedLight {
        falloff: Falloff::Parallel,
        direction: camera.forward().as_vec3(),
        amount: [3.0; 3],
        cast_shadow: false,
        ..PlacedLight::default()
    };
    let shoot = |v: &mut Viewport, wears: Option<u32>| {
        let mut draws = vec![Draw::new(&cube, glam::DAffine3::IDENTITY)];
        if let Some(material) = wears {
            let mut draw = Draw::new(&card, ahead);
            draw.material = material;
            draws.insert(0, draw);
        }
        v.set_lights(&gpu.device, &gpu.queue, camera.eye(), &[light]);
        v.prepare(&gpu.device, &gpu.queue, &camera, &mut draws);
        read(&gpu, v, &draws)
    };
    let red = |p: &Pixels| p.iter().filter(|c| c[0] > c[1].saturating_add(40)).count();
    let bare = shoot(&mut v, None);
    assert!(red(&bare) > 2000, "{} red pixels", red(&bare));
    let behind_nothing = shoot(&mut v, Some(1));
    assert_eq!(differ(&bare, &behind_nothing, 1), 0);
    let behind_glass = shoot(&mut v, Some(2));
    assert!(
        red(&behind_glass) * 10 > red(&bare) * 9,
        "{} red pixels of {} through the glass",
        red(&behind_glass),
        red(&bare)
    );
    // Said to be whole, the card would hide what is behind it: that is what
    // the viewport is told of it for.
    v.set_cut_outs(&[false, false, false]);
    assert!(red(&shoot(&mut v, Some(1))) < red(&bare) / 2);
    // And of a material it was told nothing about it thinks the best.
    v.set_cut_outs(&[]);
    assert_eq!(differ(&bare, &shoot(&mut v, Some(1)), 1), 0);
}

/// Contact shadows are looked for by what each lamp brings, but what many small
/// lamps leave dark together is what one large one does.
#[test]
fn many_small_lamps_touch_as_darkly_as_a_large_one() {
    let Some((gpu, _turn)) = gpu() else { return };
    let mut v = viewport(&gpu, ShadingMode::Rendered);
    v.show_wireframe = false;
    v.ambient_occlusion = false;
    v.show_reflections = false;
    // Light as it is, to be added up.
    v.set_display(
        &gpu.queue,
        kreate_render::display::Display {
            white: [1.0; 3],
            view: kreate_math::ViewTransform::Standard,
            exposure: 0.0,
        },
    );
    dress(&gpu, &mut v, &[Look::Plain([0.8; 3])]);
    let cube = upload(&gpu, &v, &kreate_mesh::primitives::cube(0.04));
    let floor = upload(&gpu, &v, &kreate_mesh::primitives::grid(20.0, 2, 2));
    let camera = Camera {
        distance: 1.5,
        rotation: glam::DQuat::from_rotation_x(0.9),
        ..Camera::default()
    };
    // Far more of them than there are shadow maps would hide the test in the
    // maps' own shadows: none of these has one.
    let decoys = vec![
        PlacedLight {
            falloff: Falloff::Parallel,
            direction: glam::Vec3::NEG_Z,
            amount: [1e-9; 3],
            ..PlacedLight::default()
        };
        kreate_render::shadow::MAX_SHADOWS
    ];
    let mut floor_light = |lamps: usize, contact: bool| {
        let lamp = PlacedLight {
            falloff: Falloff::InverseSquare,
            position: glam::DVec3::new(-2.0, 0.0, 1.5),
            amount: [12.0 / lamps as f32; 3],
            ..PlacedLight::default()
        };
        let mut lights = decoys.clone();
        lights.extend(vec![lamp; lamps]);
        v.contact_shadows = contact;
        let mut draws = vec![Draw::new(&floor, glam::DAffine3::IDENTITY)];
        draws.extend((0..81).map(|i| {
            let at = glam::DVec3::new(f64::from(i % 9) - 4.0, f64::from(i / 9) - 4.0, 0.0);
            let at = at * 0.12 + glam::DVec3::Z * 0.02;
            Draw::new(&cube, glam::DAffine3::from_translation(at))
        }));
        v.set_lights(&gpu.device, &gpu.queue, camera.eye(), &lights);
        v.prepare(&gpu.device, &gpu.queue, &camera, &mut draws);
        let seen = read(&gpu, &mut v, &draws);
        let linear = |c: u8| {
            let c = f64::from(c) / 255.0;
            match c <= 0.04045 {
                true => c / 12.92,
                false => ((c + 0.055) / 1.055).powf(2.4),
            }
        };
        assert!(seen.iter().all(|c| c[1] < 255), "too bright to be added up");
        seen.iter().map(|c| linear(c[1])).sum::<f64>()
    };
    let one = floor_light(1, false) - floor_light(1, true);
    assert!(one > 100.0, "one lamp has no contact shadow: {one}");
    // Fewer steps for each miss a little of what is thin.
    for (lamps, by) in [(3, 0.05), (12, 0.1), (40, 0.2)] {
        let many = floor_light(lamps, false) - floor_light(lamps, true);
        assert!(
            (many / one - 1.0).abs() < by,
            "{lamps} lamps take {many:.0} where one takes {one:.0}"
        );
    }
}
