//! What comes out of a render: the pictures `kreate::renders` makes of a
//! document on the device, and the files it leaves.
//!
//! Where there is no device the tests say so and pass. On one that cannot
//! trace — Windows' own stand-in, which is what its CI runner has — those that
//! need the path tracer do.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use glam::{DMat3, DQuat, DVec3};
use kreate::renders::{carry_out, News, Orbit, Order, Outcome, Progress, Render, Watch, What};
use kreate::stills::{Go, Look, Picture, Stills};
use kreate_ops::operator::{Context, Mode};
use kreate_ops::{History, OperatorRegistry, PropertyMap, PropertyValue};
use kreate_render::{Camera, Gpu, GpuOptions};
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::render::{OutputFormat, RenderSettings};
use kreate_scene::{Document, Light, LightKind, Material, ObjectId};

/// The device, for one test at a time.
struct Turn {
    gpu: Gpu,
    _turn: MutexGuard<'static, ()>,
}

fn gpu(traces: bool) -> Option<Turn> {
    static TURN: Mutex<()> = Mutex::new(());
    static SHARED: OnceLock<Option<Gpu>> = OnceLock::new();
    let gpu = SHARED
        .get_or_init(|| {
            // See `lit_scene.rs`.
            let opts = GpuOptions {
                adapter_name: std::env::var("KREATE_TEST_ADAPTER").ok(),
                ..GpuOptions::default()
            };
            let instance = Gpu::create_instance(&opts);
            pollster::block_on(Gpu::new(instance, &opts, None)).ok()
        })
        .clone();
    let Some(gpu) = gpu else {
        eprintln!("no device; skipping");
        return None;
    };
    // A processor standing in for one traces, and takes all day.
    let slow = gpu.info.device_type == "Cpu" && std::env::var_os("KREATE_TRACE_ON_CPU").is_none();
    if traces && (slow || !gpu.info.can_path_trace()) {
        eprintln!("no device to trace on; skipping");
        return None;
    }
    let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Some(Turn { gpu, _turn: turn })
}

/// A box of this size with its middle there.
fn block(doc: &mut Document, name: &str, size: [f64; 3], at: [f64; 3]) -> ObjectId {
    let id = doc.add_mesh_object(name, kreate_mesh::primitives::cube(1.0));
    let object = doc.object_mut(id).expect("just added");
    object.transform.scale = size.into();
    object.transform.translation = at.into();
    id
}

/// Something at `at` that looks down its own -Z at `to`.
fn aimed(doc: &mut Document, name: &str, data: ObjectData, at: [f64; 3], to: [f64; 3]) -> ObjectId {
    let id = doc.add_object(Object::new(name, data));
    let forward = (DVec3::from(to) - DVec3::from(at)).normalize();
    let right = forward.cross(DVec3::Z).normalize();
    let turned = DMat3::from_cols(right, right.cross(forward), -forward);
    let object = doc.object_mut(id).expect("just added");
    object.transform.translation = at.into();
    object.transform.rotation = DQuat::from_mat3(&turned);
    id
}

fn camera(doc: &mut Document, name: &str, at: [f64; 3], to: [f64; 3]) -> ObjectId {
    let data = doc.add_camera(kreate_scene::Camera {
        // Everything sharp, and wide enough for a room.
        f_stop: None,
        focal_length_mm: 24.0,
        ..kreate_scene::Camera::new(name)
    });
    aimed(doc, name, ObjectData::Camera(data), at, to)
}

fn sun(doc: &mut Document, from: [f64; 3]) {
    let mut light = Light::sun("Sun");
    light.kind = LightKind::Sun {
        angular_diameter: 0.0,
    };
    light.intensity = 20_000.0;
    let data = doc.add_light(light);
    aimed(doc, "Sun", ObjectData::Light(data), from, [0.0; 3]);
}

/// A red ball that is carried past a grey wall in ten frames, seen from the
/// front.
fn passing() -> Document {
    let mut doc = Document::new();
    block(&mut doc, "Wall", [12.0, 0.2, 8.0], [0.0, 2.0, 0.0]);
    let ball = doc.add_mesh_object("Ball", kreate_mesh::primitives::uv_sphere(0.5, 32, 16));
    let red = doc.add_material(Material {
        name: "Red".into(),
        base_color: kreate_math::SceneRgb::new(0.8, 0.01, 0.01),
        ..Default::default()
    });
    doc.object_mut(ball).expect("the ball").material_overrides = vec![Some(red)];
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut history = History::new();
    doc.selection.add(ball);
    for (frame, x) in [(1.0, -2.0), (11.0, 2.0)] {
        doc.object_mut(ball)
            .expect("the ball")
            .transform
            .translation = DVec3::new(x, 0.0, 0.0);
        let mut params = PropertyMap::new();
        params.set("frame", PropertyValue::Float(frame));
        let ctx = Context { mode: Mode::Object };
        history
            .dispatch(&registry, &mut doc, &ctx, "anim.keyframe_insert", &params)
            .expect("a key");
    }
    sun(&mut doc, [2.0, -6.0, 5.0]);
    camera(&mut doc, "Shot", [0.0, -8.0, 0.0], [0.0; 3]);
    doc
}

/// An order for small pictures of `doc`, with nothing about them that is
/// random but their grain.
fn order(doc: &Document, what: What) -> Order {
    Order {
        doc: doc.clone(),
        what,
        settings: RenderSettings {
            width: 160,
            height: 96,
            samples: 16,
            denoise: false,
            bounces: 4,
            ..RenderSettings::default()
        },
        look: Look {
            no_bloom: true,
            ..Look::default()
        },
        camera: None,
        looking_from: Camera::default(),
        aside: Vec::new(),
        folder: std::env::temp_dir(),
        limit: None,
        partial: false,
        passes: false,
        evaluator: Default::default(),
        shapes: Default::default(),
    }
}

/// A folder of its own, gone when it is let go of.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("kreate-render-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).expect("a folder");
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Watches a render, and has it go on as `until` says.
struct Watching<F> {
    until: F,
    shares: Vec<f32>,
    pictures: Vec<(Option<i32>, u32)>,
    files: Vec<PathBuf>,
}

fn watching<F: FnMut(&Progress) -> Go>(until: F) -> Watching<F> {
    Watching {
        until,
        shares: Vec::new(),
        pictures: Vec::new(),
        files: Vec::new(),
    }
}

/// To the end.
fn on(_: &Progress) -> Go {
    Go::On(Duration::from_millis(100))
}

impl<F: FnMut(&Progress) -> Go> Watch for Watching<F> {
    fn going(&mut self, progress: &Progress, _shown: Option<&wgpu::Texture>) -> Go {
        self.shares.push(progress.share());
        (self.until)(progress)
    }

    fn took(&mut self, number: Option<i32>, picture: &Picture) {
        self.pictures.push((number, picture.samples));
    }

    fn wrote(&mut self, path: &Path) {
        self.files.push(path.to_path_buf());
    }
}

/// How bright a picture is, from nought to one, as a screen has it.
fn brightness(picture: &Picture) -> f32 {
    let of = |p: &[u8; 4]| f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2]);
    let pixels = picture.rgba.as_chunks().0;
    pixels.iter().map(of).sum::<f32>() / (pixels.len() as f32 * 765.0)
}

/// How red each column of a picture is.
fn red(picture: &Picture) -> Vec<f32> {
    let width = picture.width as usize;
    let mut columns = vec![0.0; width];
    for (i, p) in picture.rgba.as_chunks::<4>().0.iter().enumerate() {
        columns[i % width] += (f32::from(p[0]) - f32::from(p[1])).max(0.0);
    }
    columns
}

/// The column the red in a picture is about, and how far from it it reaches.
fn middle(picture: &Picture) -> (f32, f32) {
    let columns = red(picture);
    let all: f32 = columns.iter().sum();
    assert!(all > 0.0, "there is no ball in it");
    let at = |i: usize, r: &f32| i as f32 * r;
    let middle = columns
        .iter()
        .enumerate()
        .map(|(i, r)| at(i, r))
        .sum::<f32>()
        / all;
    let spread = columns
        .iter()
        .enumerate()
        .map(|(i, r)| r * (i as f32 - middle).powi(2))
        .sum::<f32>()
        / all;
    (middle, spread.sqrt())
}

/// An animation's pictures come one after another, each in its own file, and
/// each of its own moment.
#[test]
fn an_animations_frames_are_taken_in_turn() {
    let Some(turn) = gpu(true) else { return };
    let folder = Folder::new();
    let mut stills = Stills::beside(turn.gpu.clone());
    let order = Order {
        folder: folder.0.clone(),
        ..order(&passing(), What::Frames(4, 8))
    };
    let mut watch = watching(on);
    let ended = carry_out(&mut stills, order, None, &mut watch);
    assert_eq!(ended.outcome, Outcome::Done);
    let numbers: Vec<_> = (4..=8).map(|n| (Some(n), 16)).collect();
    assert_eq!(watch.pictures, numbers);
    assert_eq!(ended.files.len(), 5, "{:?}", ended.files);
    assert_eq!(watch.files, ended.files);
    // How far it is only ever grows.
    assert!(watch.shares.windows(2).all(|w| w[0] <= w[1]));
    assert!(watch.shares.last().is_some_and(|s| *s > 0.9 && *s <= 1.0));
    // The ball is further on in each, by as much as the last time.
    let at: Vec<f32> = ended
        .files
        .iter()
        .map(|path| {
            let file = image::open(path).expect("a picture").to_rgba8();
            let picture = Picture {
                width: file.width(),
                height: file.height(),
                rgba: file.into_raw(),
                samples: 16,
                finished: true,
                passes: None,
                took: Default::default(),
            };
            assert_eq!((picture.width, picture.height), (160, 96));
            middle(&picture).0
        })
        .collect();
    let steps: Vec<f32> = at.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(steps.iter().all(|s| *s > 2.0), "{at:?}");
    // It starts and stops softly, and frame six is half way.
    assert!((at[2] - 79.5).abs() < 1.5, "{at:?}");
}

/// What moves while the shutter is open is seen all along its way, and what
/// stands still as it is.
#[test]
fn what_moves_is_smeared_along_its_way() {
    let Some(turn) = gpu(true) else { return };
    let doc = {
        let mut doc = passing();
        let lens = kreate::stills::camera_of(&doc, None).expect("a camera");
        let ObjectData::Camera(lens) = doc.object(lens).expect("it").data else {
            unreachable!("a camera is one")
        };
        // Open all the time from one frame to the next.
        doc.camera_mut(lens).expect("it").shutter = 1.0;
        doc.animate(6.0);
        doc
    };
    let mut stills = Stills::beside(turn.gpu.clone());
    let mut take = |motion_blur| {
        let folder = Folder::new();
        let mut order = order(&doc, What::Still(folder.0.join("ball.png")));
        order.settings.motion_blur = motion_blur;
        order.settings.samples = 64;
        let ended = carry_out(&mut stills, order, None, &mut watching(on));
        assert_eq!(ended.outcome, Outcome::Done);
        ended.picture.expect("a picture")
    };
    let (sharp, smeared) = (take(false), take(true));
    assert_eq!((sharp.samples, smeared.samples), (64, 64));
    let ((at, narrow), (about, wide)) = (middle(&sharp), middle(&smeared));
    // About the same place, for the shutter opens half a frame before it.
    assert!((at - about).abs() < 1.0, "{at} and {about}");
    assert!(wide > narrow * 1.1, "{wide} wide, and {narrow} at rest");
    // The wall behind it is what it was.
    let corner = |p: &Picture| f32::from(p.rgba[4 * (10 * 160 + 10)]);
    assert!((corner(&sharp) - corner(&smeared)).abs() < 12.0);
}

/// A render that is stopped keeps what it has, one nobody wants leaves
/// nothing, and one whose time is up is over.
#[test]
fn a_render_can_be_stopped() {
    let Some(turn) = gpu(true) else { return };
    let doc = passing();
    let folder = Folder::new();
    let to = |name: &str| folder.0.join(name);
    let mut stills = Stills::beside(turn.gpu.clone());
    let long = |to: PathBuf| {
        let mut order = order(&doc, What::Still(to));
        order.settings.samples = 100_000;
        order
    };
    let some = |then: Go| {
        move |p: &Progress| match p.step.samples > 0 {
            true => then,
            false => Go::On(Duration::from_millis(5)),
        }
    };
    for partial in [true, false] {
        let file = to(if partial { "kept.png" } else { "not.png" });
        let order = Order {
            partial,
            ..long(file.clone())
        };
        let ended = carry_out(&mut stills, order, None, &mut watching(some(Go::Stop)));
        assert_eq!(ended.outcome, Outcome::Stopped);
        let picture = ended.picture.expect("what there was so far");
        assert!(!picture.finished);
        assert!((1..100_000).contains(&picture.samples));
        assert!(brightness(&picture) > 0.1, "it is a picture");
        assert_eq!(file.exists(), partial);
        assert_eq!(ended.files.len(), usize::from(partial));
    }
    let file = to("dropped.png");
    let ended = carry_out(
        &mut stills,
        long(file.clone()),
        None,
        &mut watching(some(Go::Drop)),
    );
    assert_eq!(ended.outcome, Outcome::Stopped);
    assert!(ended.picture.is_none() && !file.exists());
    let order = Order {
        limit: Some(Duration::from_millis(300)),
        ..long(to("late.png"))
    };
    let ended = carry_out(&mut stills, order, None, &mut watching(on));
    assert_eq!(ended.outcome, Outcome::Stopped);
    assert!(ended.picture.is_some_and(|p| !p.finished));
}

/// A room by day with a small window: a photographer opens up for the room, by
/// what is in the picture, and does not go by the sun outside.
#[test]
fn a_room_by_day_is_exposed_for_the_room() {
    let Some(turn) = gpu(true) else { return };
    let mut doc = Document::new();
    // Six metres by five, three high, the window in the wall on the right.
    block(&mut doc, "Floor", [6.4, 5.4, 0.2], [0.0, 0.0, -0.1]);
    block(&mut doc, "Ceiling", [6.4, 5.4, 0.2], [0.0, 0.0, 3.1]);
    block(&mut doc, "Back", [6.4, 0.2, 3.0], [0.0, 2.6, 1.5]);
    block(&mut doc, "Front", [6.4, 0.2, 3.0], [0.0, -2.6, 1.5]);
    block(&mut doc, "Left", [0.2, 5.0, 3.0], [-3.1, 0.0, 1.5]);
    block(&mut doc, "Below", [0.2, 5.0, 1.0], [3.1, 0.0, 0.5]);
    block(&mut doc, "Above", [0.2, 5.0, 0.8], [3.1, 0.0, 2.6]);
    block(&mut doc, "Beside", [0.2, 1.8, 1.2], [3.1, -1.6, 1.6]);
    block(&mut doc, "Beyond", [0.2, 1.8, 1.2], [3.1, 1.6, 1.6]);
    sun(&mut doc, [6.0, -1.0, 5.0]);
    let lens = camera(&mut doc, "Shot", [-2.6, -2.2, 1.5], [0.6, 2.0, 1.2]);
    let mut stills = Stills::beside(turn.gpu.clone());
    let mut take = |doc: &Document| {
        let folder = Folder::new();
        let mut order = order(doc, What::Still(folder.0.join("room.png")));
        order.settings.samples = 64;
        order.settings.bounces = 8;
        let ended = carry_out(&mut stills, order, None, &mut watching(on));
        assert_eq!(ended.outcome, Outcome::Done);
        brightness(&ended.picture.expect("a picture"))
    };
    let room = take(&doc);
    assert!((0.25..0.75).contains(&room), "the room is {room} bright");
    // By the light at a point in it, which knows of no walls.
    let ObjectData::Camera(id) = doc.object(lens).expect("it").data else {
        unreachable!("a camera is one")
    };
    doc.camera_mut(id).expect("it").meter_picture = false;
    let dark = take(&doc);
    assert!(dark < room * 0.4, "{dark} by the sun, {room} by the room");
}

/// What a device has no room for in one piece is made in several, and looks
/// no different.
#[test]
fn a_picture_made_in_parts_is_the_same_picture() {
    let Some(turn) = gpu(true) else { return };
    let mut doc = passing();
    doc.animate(6.0);
    let take = |mut gpu: Gpu, format| {
        let folder = Folder::new();
        // As a device with little memory of its own.
        gpu.caps.software_gpu = true;
        let mut order = order(&doc, What::Still(folder.0.join("large")));
        order.settings.format = format;
        (order.settings.width, order.settings.height) = (1600, 960);
        order.settings.samples = 4;
        let mut bands = 0;
        let mut watch = watching(|p: &Progress| {
            bands = p.step.bands;
            on(p)
        });
        let ended = carry_out(&mut Stills::beside(gpu), order, None, &mut watch);
        assert_eq!(ended.outcome, Outcome::Done);
        assert_eq!(ended.files.len(), 1);
        (bands, ended.picture.expect("a picture"))
    };
    let (bands, parts) = take(turn.gpu.clone(), OutputFormat::Exr);
    assert_eq!(bands, 2);
    let mut whole_of = turn.gpu.clone();
    whole_of.caps.software_gpu = false;
    let folder = Folder::new();
    let mut order = order(&doc, What::Still(folder.0.join("whole.png")));
    (order.settings.width, order.settings.height) = (1600, 960);
    order.settings.samples = 4;
    let ended = carry_out(
        &mut Stills::beside(whole_of),
        order,
        None,
        &mut watching(on),
    );
    let whole = ended.picture.expect("a picture");
    assert_eq!(parts.rgba.len(), whole.rgba.len());
    let off: u64 = parts
        .rgba
        .iter()
        .zip(&whole.rgba)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let off = off as f64 / parts.rgba.len() as f64;
    assert!(off < 0.5, "{off} steps of 255 apart");
    // Its passes are whole too, and know who is who.
    let passes = parts.passes.as_ref().expect("an EXR has them");
    assert_eq!(passes.layers.mesh_ids.len(), 1600 * 960);
    assert_eq!(passes.objects, ["Wall", "Ball"]);
    let ball = passes.layers.mesh_ids.iter().filter(|id| **id == 2).count();
    assert!(ball > 1000, "{ball} pixels of the ball");
}

/// A window has its render made beside it: it hears how far that is, sees the
/// picture as it comes, and when that is good enough has the file.
#[test]
fn a_window_hears_of_its_render() {
    let Some(turn) = gpu(true) else { return };
    let folder = Folder::new();
    let to = folder.0.join("still.png");
    let woken = Arc::new(AtomicU32::new(0));
    let wake = {
        let woken = woken.clone();
        Arc::new(move || {
            woken.fetch_add(1, Ordering::Relaxed);
        })
    };
    // More than any device is done with before it is looked at.
    let mut order = order(&passing(), What::Still(to.clone()));
    order.settings.samples = 1_000_000;
    order.partial = true;
    let render = Render::start(turn.gpu.clone(), order, wake.clone()).expect("it starts");
    let (mut heard, mut shown, mut wrote) = (0, 0, Vec::new());
    let ended = loop {
        render.touched();
        if heard > 2 && shown > 0 {
            render.stop();
        }
        match render.next().expect("it says when it is over") {
            News::Going(_) => heard += 1,
            News::Showing(picture) => {
                shown += 1;
                assert_eq!((picture.width(), picture.height()), (160, 96));
                // As an interface wants it.
                let _ = picture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(kreate::stills::SHOWN_AS),
                    ..Default::default()
                });
            }
            News::Wrote(path) => wrote.push(path),
            News::Ended(ended) => break ended,
        }
    };
    assert_eq!(ended.outcome, Outcome::Stopped);
    assert!(render.next().is_none(), "that was the last of it");
    assert_eq!(shown, 1, "the picture is one and the same, as it comes");
    assert_eq!(wrote, std::slice::from_ref(&to));
    assert!(to.exists() && woken.load(Ordering::Relaxed) > 0);

    // And one that is let go of is given up, however long it would have been.
    let mut order = self::order(&passing(), What::Still(folder.0.join("never.png")));
    order.settings.samples = 1_000_000;
    let render = Render::start(turn.gpu.clone(), order, wake).expect("it starts");
    let _ = render.next();
    drop(render);
    assert!(!folder.0.join("never.png").exists());
}

/// Kreate is closed while it renders: the render is given up there and then,
/// and a video plays what it has.
#[test]
fn a_render_is_left_when_kreate_is_closed() {
    let Some(turn) = gpu(true) else { return };
    let folder = Folder::new();
    let wake: kreate::renders::Wake = Arc::new(|| {});
    let mut order = Order {
        folder: folder.0.clone(),
        ..order(&passing(), What::Frames(1, 10_000))
    };
    order.settings.format = OutputFormat::Mp4;
    let film = order.settings.video_path(&folder.0);
    let render = Render::start(turn.gpu.clone(), order, wake).expect("it starts");
    loop {
        match render.next().expect("it is not over") {
            News::Going(progress) if progress.picture >= 3 => break,
            News::Ended(ended) => panic!("it is over: {:?}", ended.outcome),
            _ => {}
        }
    }
    let began = std::time::Instant::now();
    assert!(render.leave(Duration::from_secs(60)), "it never ended");
    let took = began.elapsed();
    assert!(took < Duration::from_secs(5), "it took {took:?}");
    let film = std::fs::read(film).expect("a video");
    // The index, which is written last.
    assert!(film.windows(4).any(|w| w == b"moov"), "it does not play");
}

/// A corner of a room, looked at from above, with a bulb, a panel, a block that
/// glows and a dim sky.
fn lit_corner() -> Document {
    let mut doc = Document::new();
    block(&mut doc, "Floor", [6.0, 6.0, 0.2], [0.0, 0.0, -0.1]);
    block(&mut doc, "Wall", [6.0, 0.2, 3.0], [0.0, 1.5, 1.5]);
    let glowing = block(&mut doc, "Ember", [0.5, 0.5, 0.5], [1.2, 0.6, 0.25]);
    let ember = doc.add_material(Material {
        name: "Ember".into(),
        emission: kreate_math::SceneRgb::new(1.0, 0.4, 0.1),
        emission_strength: 40.0,
        ..Default::default()
    });
    doc.object_mut(glowing)
        .expect("the ember")
        .material_overrides = vec![Some(ember)];
    let key = doc.add_light(Light {
        intensity: 300.0,
        ..Light::of_kind("Key", LightKind::Point { radius: 0.05 })
    });
    let at = [-1.0, -0.6, 1.6];
    aimed(&mut doc, "Key", ObjectData::Light(key), at, [0.0, 0.0, 0.0]);
    let panel = LightKind::Area {
        shape: kreate_scene::light::AreaShape::Rect {
            width: 0.8,
            height: 0.5,
        },
        spread: std::f64::consts::PI,
    };
    let fill = doc.add_light(Light {
        intensity: 250.0,
        ..Light::of_kind("Fill", panel)
    });
    let at = [1.4, -1.0, 2.0];
    aimed(
        &mut doc,
        "Fill",
        ObjectData::Light(fill),
        at,
        [0.0, 0.2, 0.0],
    );
    let world = doc.add_world(kreate_scene::World {
        background: kreate_scene::Background::Flat(kreate_math::SceneRgb::new(0.6, 0.8, 1.0)),
        strength: 6.0,
        ..kreate_scene::World::new("Dusk")
    });
    doc.set_active_world(Some(world));
    camera(&mut doc, "Shot", [0.0, -3.4, 3.2], [0.0, 0.1, 0.2]);
    doc
}

/// Its passes, with every lamp's light by itself.
fn with_passes(stills: &mut Stills, doc: &Document, samples: u32) -> Arc<kreate::stills::Passes> {
    let folder = Folder::new();
    let mut order = order(doc, What::Still(folder.0.join("mixed.png")));
    order.settings.samples = samples;
    order.passes = true;
    let ended = carry_out(stills, order, None, &mut watching(on));
    assert_eq!(ended.outcome, Outcome::Done);
    let picture = ended.picture.expect("a picture");
    picture.passes.clone().expect("its passes")
}

/// How much light there is in all of it, before the camera's exposure.
fn light_in<'p>(
    pixels: impl Iterator<Item = &'p [f32]>,
    passes: &kreate::stills::Passes,
) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for p in pixels {
        for ((s, v), gain) in sum.iter_mut().zip(p).zip(passes.gain) {
            *s += f64::from(*v / gain);
        }
    }
    sum
}

/// A picture whose lamps are mixed afterwards is the picture that is made when
/// the scene's lamps are what the mixer made of them.
#[test]
fn a_mixed_picture_is_the_one_a_render_would_make() {
    use kreate::relight::{Level, Mixer, Source};
    let Some(turn) = gpu(true) else { return };
    let mut stills = Stills::beside(turn.gpu.clone());
    let mut doc = lit_corner();
    let passes = with_passes(&mut stills, &doc, 512);
    let all = &passes.layers;
    // Everything there is, and nothing twice.
    assert_eq!(passes.channels[0].source, Source::World);
    assert_eq!(passes.channels[1].source, Source::Glow);
    let names: Vec<&str> = passes.channels[2..]
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Key", "Fill"]);
    let seen = light_in(all.combined.iter().map(|p| &p[..3]), &passes);
    let mut sum = [0.0; 3];
    for (i, light) in all.lights.iter().enumerate() {
        let of = light_in(light.iter().map(|p| &p[..]), &passes);
        assert!(
            passes.channels.len() <= i || of[1] > seen[1] * 0.01,
            "{i}: {of:?}"
        );
        for c in 0..3 {
            sum[c] += of[c];
        }
    }
    for c in 0..3 {
        let off = sum[c] / seen[c] - 1.0;
        assert!(off.abs() < 1e-3, "the lamps make {sum:?} of {seen:?}");
    }

    let (tell, told) = std::sync::mpsc::channel();
    let mut mixer = Mixer::of(&passes, move || tell.send(()).expect("heard")).expect("a mixer");
    told.recv().expect("it is made ready");
    assert!(mixer.poll() && mixer.ready());
    // The bulb twice as bright behind an orange gel, the panel off, the ember
    // half as bright and the sky four times.
    mixer.levels[2] = Level {
        stops: 1.0,
        gel: [1.0, 0.6, 0.3],
        ..Level::default()
    };
    mixer.levels[3].on = false;
    mixer.levels[1].stops = -1.0;
    mixer.levels[0].stops = 2.0;
    let mixed = mixer.mixed(&passes).expect("ready");
    let mixed = light_in(mixed.iter().map(|p| &p[..3]), &passes);

    let script = mixer.script(&passes).expect("something to tell the scene");
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut params = PropertyMap::new();
    params.set("levels", PropertyValue::Text(script.clone()));
    let ctx = Context { mode: Mode::Object };
    History::new()
        .dispatch(&registry, &mut doc, &ctx, "light.mix", &params)
        .unwrap_or_else(|e| panic!("{script}: {e:?}"));
    let made = with_passes(&mut stills, &doc, 512);
    let made = light_in(made.layers.combined.iter().map(|p| &p[..3]), &made);
    for c in 0..3 {
        let off = mixed[c] / made[c] - 1.0;
        assert!(off.abs() < 0.03, "mixed {mixed:?}, made {made:?}");
    }
}

/// The map of lux has what a meter on the floor would show, on a light floor
/// and on a dark one.
#[test]
fn the_lux_on_a_floor_are_what_the_lamp_gives() {
    let Some(turn) = gpu(true) else { return };
    let mut stills = Stills::beside(turn.gpu.clone());
    for paint in [0.8f32, 0.12] {
        let mut doc = Document::new();
        let floor = block(&mut doc, "Floor", [8.0, 8.0, 0.2], [0.0, 0.0, -0.1]);
        let matt = doc.add_material(Material {
            name: "Matt".into(),
            base_color: kreate_math::SceneRgb::new(paint, paint * 0.7, paint * 0.5),
            roughness: 1.0,
            ..Default::default()
        });
        doc.object_mut(floor).expect("it").material_overrides = vec![Some(matt)];
        let bulb = doc.add_light(Light {
            intensity: 400.0,
            ..Light::of_kind("Bulb", LightKind::Point { radius: 0.02 })
        });
        let over = [0.0, 0.0, 2.0];
        aimed(
            &mut doc,
            "Bulb",
            ObjectData::Light(bulb),
            over,
            [0.01, 0.0, 0.0],
        );
        // From the side of the bulb, or it would be in the way.
        camera(&mut doc, "Shot", [0.0, -2.5, 3.5], [0.0; 3]);
        let passes = with_passes(&mut stills, &doc, 256);
        let map = kreate::lux::LuxMap::of(&passes).expect("a map");
        let (w, h) = (passes.layers.width as usize, passes.layers.height as usize);
        // 400 candela from two metres.
        let mut under = Vec::new();
        for y in h / 2 - 2..=h / 2 + 1 {
            for x in w / 2 - 2..=w / 2 + 1 {
                under.push(map.lux[y * w + x]);
            }
        }
        let mean = under.iter().sum::<f32>() / under.len() as f32;
        assert!((mean - 100.0).abs() < 6.0, "{mean} lux on {paint}");
        assert!(
            map.to >= 100.0 && map.from <= 20.0,
            "{} {}",
            map.from,
            map.to
        );
    }
}

/// A device that cannot trace makes its pictures as the view draws them, a
/// turntable's too.
#[test]
fn a_device_that_cannot_trace_makes_pictures_too() {
    let Some(turn) = gpu(false) else { return };
    let mut gpu = turn.gpu.clone();
    gpu.info.backend = "Dx12".into();
    gpu.info.device_type = "Cpu".into();
    assert!(!gpu.info.can_path_trace());
    let folder = Folder::new();
    let orbit = Orbit::past(DVec3::new(0.0, -8.0, 1.0), DVec3::ZERO, 4);
    let mut doc = passing();
    doc.animate(6.0);
    let order = Order {
        folder: folder.0.clone(),
        ..order(&doc, What::Turntable(orbit))
    };
    let ended = carry_out(&mut Stills::beside(gpu), order, None, &mut watching(on));
    assert_eq!(ended.outcome, Outcome::Done);
    assert_eq!(ended.files.len(), 4, "{:?}", ended.files);
    let front = image::open(&ended.files[0]).expect("a picture").to_rgba8();
    let picture = Picture {
        width: front.width(),
        height: front.height(),
        rgba: front.into_raw(),
        samples: 0,
        finished: true,
        passes: None,
        took: Default::default(),
    };
    assert!(brightness(&picture) > 0.1, "it is a picture");
    assert!((middle(&picture).0 - 79.5).abs() < 3.0, "of the ball");
}

/// A scene with nothing to look through it says so.
#[test]
fn a_scene_without_a_camera_is_refused() {
    let Some(turn) = gpu(false) else { return };
    let folder = Folder::new();
    let order = order(&Document::new(), What::Still(folder.0.join("no.png")));
    let ended = carry_out(
        &mut Stills::beside(turn.gpu.clone()),
        order,
        None,
        &mut watching(on),
    );
    let Outcome::Failed(why) = ended.outcome else {
        panic!("{:?}", ended.outcome);
    };
    assert!(why.contains("camera"), "{why}");
}
