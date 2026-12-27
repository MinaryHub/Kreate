//! Cloth on the graphics card, for a bake of a large one.
//!
//! The simulation is `kreate-scene`'s (`physics::cloth`), which works a cloth
//! out on the processor's cores. This does the same, stage for stage, with a
//! dispatch for each: every vertex, or every thread of a colour, at once. A
//! frame goes to the card whole and only where the vertices ended up comes
//! back, since a wait for the card between two steps would take longer than
//! the steps.
//!
//! What it comes to is the same cloth, not the same bits: the card counts in
//! `f32`, may do sums in another order than the next card, and WGSL lets it.
//! So positions are kept near nought, about a middle of the cloth's own, and
//! a cloth that is larger than [`WIDEST`] is not taken.
//!
//! It has a device of its own rather than the window's: a bake runs beside
//! the window, and the two would wait for one another.

mod layers;

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Vec3};
use kreate_math::Aabb;
use rayon::prelude::*;
use wgpu::util::DeviceExt as _;

use crate::gpu::{Gpu, GpuOptions};
pub use layers::{ClothLayers, ClothTree};
use layers::{Layered, Stages};

/// How far anything may be from the middle, metres. The steps of `f32` out
/// there are a micrometre, a twentieth of what gravity moves a vertex by in a
/// part of a step.
pub const WIDEST: f64 = 16.0;

/// Things in a dispatch's group, as the shaders have it.
const SIDE: u32 = 64;

/// How many vertices a step is worked out for before the card is given what
/// there is to do: enough at a time, and never so long that the system takes
/// it for hung.
const AT_ONCE: usize = 4_000_000;

/// A thread of a cloth.
#[derive(Clone, Copy, Debug)]
pub struct ClothThread {
    pub ends: [u32; 2],
    pub length: f32,
    pub give: f32,
    /// It pulls, and does not push back when pushed together.
    pub pulls_only: bool,
}

/// A rib: a vertex between two others.
#[derive(Clone, Copy, Debug)]
pub struct ClothRib {
    pub ends: [u32; 3],
    pub along: f32,
    pub bent: f32,
    pub give: f32,
}

/// An edge that is not flat at rest.
#[derive(Clone, Copy, Debug)]
pub struct ClothCrease {
    pub ends: [u32; 4],
    pub weights: [f32; 4],
    pub bent: f32,
    pub stiffness: f32,
}

/// For each vertex a run of `items`.
#[derive(Clone, Debug)]
pub struct ClothRows<T> {
    pub start: Vec<u32>,
    pub items: Vec<T>,
}

/// Things that are drawn a colour at a time: the runs of them that have no
/// vertex in common, and those that are left over, which may.
#[derive(Clone, Debug)]
pub struct Coloured<T> {
    pub things: Vec<T>,
    pub at_once: Vec<Range<usize>>,
    pub left: Range<usize>,
}

impl<T: Copy> Coloured<T> {
    /// All of them and the runs of them, those that were left over in runs of
    /// their own: a card that is given one at a time is slower at a hundred
    /// than at a hundred thousand.
    fn sorted<const N: usize>(
        &self,
        vertices: usize,
        ends: impl Fn(&T) -> [u32; N],
    ) -> (Vec<T>, Vec<Range<usize>>) {
        let mut things = self.things[..self.left.start].to_vec();
        let mut runs = self.at_once.clone();
        let mut left = self.things[self.left.clone()].to_vec();
        let mut taken = vec![0usize; vertices];
        while !left.is_empty() {
            let (first, round) = (things.len(), runs.len() + 1);
            left.retain(|t| {
                let ends = ends(t).map(|i| i as usize);
                let free = ends.iter().all(|i| taken[*i] != round);
                if free {
                    ends.iter().for_each(|i| taken[*i] = round);
                    things.push(*t);
                }
                !free
            });
            runs.push(first..things.len());
        }
        (things, runs)
    }
}

/// A cloth, its vertices in an order of its own.
#[derive(Clone, Debug)]
pub struct ClothInput {
    pub points: Vec<DVec3>,
    pub speeds: Vec<DVec3>,
    /// One over what each weighs, nought for a pinned one.
    pub light: Vec<f32>,
    pub threads: Coloured<ClothThread>,
    pub ribs: Coloured<ClothRib>,
    pub folds: ClothRows<(u32, f32)>,
    pub tethers: ClothRows<(u32, f32)>,
    pub tris: Vec<[u32; 3]>,
    pub faces: ClothRows<u32>,
    pub creases: Vec<ClothCrease>,
    /// Which crease, and which of its four ends the vertex is.
    pub creased: ClothRows<(u32, u32)>,
    /// What of its speed it loses in a second.
    pub damping: f64,
    /// What it takes to keep it off itself, if it is to be.
    pub layers: Option<ClothLayers>,
}

/// Something a cloth lies on, while it goes from one place to another.
#[derive(Clone, Copy, Debug)]
pub struct ClothSolid<'a> {
    pub from: &'a [Vec3],
    pub to: &'a [Vec3],
    pub tris: &'a [[u32; 3]],
    /// The tree of all it goes through: its nodes as `Bvh::flat_nodes` has
    /// them, and the triangles in the order they are in it.
    pub nodes: &'a [(Aabb, u32, u32)],
    pub order: &'a [u32],
    pub gap: f32,
    /// What of a push friction can hold.
    pub grip: f32,
    /// How far any point of it goes.
    pub stride: f32,
}

/// A frame to work out.
#[derive(Clone, Copy, Debug)]
pub struct ClothFrame<'a> {
    pub seconds: f64,
    pub steps: u32,
    pub parts: u32,
    pub gravity: DVec3,
    /// Where the pinned vertices are at its beginning and its end; one for
    /// every vertex, or none where none is pinned.
    pub pins: Option<(&'a [DVec3], &'a [DVec3])>,
    /// What it lies on; nothing where that is as it was a frame ago.
    pub solids: Option<&'a [ClothSolid<'a>]>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct Step {
    gravity: [f32; 3],
    h: f32,
    per: f32,
    of_step: f32,
    done: f32,
    keep: f32,
    dt: f32,
    through: f32,
    before: f32,
    after: f32,
    vertices: u32,
    colliders: u32,
    layers: u32,
    gap: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct Contents {
    folds_at: u32,
    folds: u32,
    tethers_at: u32,
    tethers: u32,
    threads: u32,
    ribs: u32,
    faces_at: u32,
    faces: u32,
    tris: u32,
    creased_at: u32,
    creased: u32,
    creases: u32,
}

/// The device and what is built for it once.
pub struct ClothEngine {
    gpu: Gpu,
    /// The device refused something, for want of memory or worse: what it
    /// says from then on is not to be believed.
    failed: Arc<AtomicBool>,
    begin: wgpu::ComputePipeline,
    go: wgpu::ComputePipeline,
    draw: wgpu::ComputePipeline,
    unbend: wgpu::ComputePipeline,
    stay: wgpu::ComputePipeline,
    touch: wgpu::ComputePipeline,
    keep_out: wgpu::ComputePipeline,
    cloth: wgpu::BindGroupLayout,
    weave: wgpu::BindGroupLayout,
    solids: wgpu::BindGroupLayout,
    /// For cloths that are kept off themselves.
    layers: OnceLock<Option<Stages>>,
}

/// The shader `name` of `module`.
fn compute(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    groups: &[Option<&wgpu::BindGroupLayout>],
    name: &str,
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("cloth"),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(name),
        layout: Some(&layout),
        module,
        entry_point: Some(name),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn entry(binding: u32, ty: wgpu::BufferBindingType, moves: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: moves,
            min_binding_size: None,
        },
        count: None,
    }
}

fn read(binding: u32) -> wgpu::BindGroupLayoutEntry {
    let ty = wgpu::BufferBindingType::Storage { read_only: true };
    entry(binding, ty, false)
}

fn write(binding: u32) -> wgpu::BindGroupLayoutEntry {
    let ty = wgpu::BufferBindingType::Storage { read_only: false };
    entry(binding, ty, false)
}

impl ClothEngine {
    /// The graphics card this machine has, if it has one that can do it.
    pub fn new() -> Option<Self> {
        let opts = GpuOptions::default();
        let gpu = pollster::block_on(Gpu::start(&opts, |_| Ok(None))).ok()?.0;
        // The processor in a graphics card's clothes is no faster for it.
        if gpu.info.device_type == "Cpu" {
            return None;
        }
        Self::on(gpu)
    }

    /// The same on a device there is.
    pub fn on(gpu: Gpu) -> Option<Self> {
        let limits = gpu.device.limits();
        if limits.max_storage_buffers_per_shader_stage < 8 {
            return None;
        }
        let device = &gpu.device;
        let failed = Arc::new(AtomicBool::new(false));
        let tell = failed.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            tell.store(true, Ordering::Relaxed);
            tracing::error!("cloth on the graphics card: {e}");
        }));
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let cloth = layout(
            "cloth",
            &[
                entry(0, uniform, true),
                entry(1, uniform, true),
                entry(2, uniform, false),
                write(3),
                write(4),
                write(5),
                write(6),
            ],
        );
        let weave = layout("cloth weave", &[read(0), read(1), write(2), write(3)]);
        let solids = layout("cloth solids", &[write(0), read(1), read(2), read(3)]);
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let moving = module("cloth", include_str!("shaders/cloth.wgsl"));
        let touching = module("cloth touch", include_str!("shaders/cloth_touch.wgsl"));
        let stage = |module: &wgpu::ShaderModule, other: &wgpu::BindGroupLayout, name: &str| {
            compute(device, module, &[Some(&cloth), Some(other)], name)
        };
        // At the same time: each takes a while.
        let moves = ["begin", "go", "draw", "unbend", "stay"].into_par_iter();
        let touches = ["touch", "keep_out"].into_par_iter();
        let (mut moves, mut touches): (Vec<_>, Vec<_>) = rayon::join(
            || moves.map(|name| stage(&moving, &weave, name)).collect(),
            || {
                let made = touches.map(|name| stage(&touching, &solids, name));
                made.collect()
            },
        );
        let mut moves = moves.drain(..);
        let mut touches = touches.drain(..);
        Some(Self {
            failed,
            begin: moves.next()?,
            go: moves.next()?,
            draw: moves.next()?,
            unbend: moves.next()?,
            stay: moves.next()?,
            touch: touches.next()?,
            keep_out: touches.next()?,
            layers: OnceLock::new(),
            cloth,
            weave,
            solids,
            gpu,
        })
    }

    /// What keeps a cloth off itself, on a card that can.
    fn layers(&self) -> Option<&Stages> {
        let made = self.layers.get_or_init(|| {
            let device = &self.gpu.device;
            // Four buffers of the cloth's and six of its layers'.
            let can = device.limits().max_storage_buffers_per_shader_stage >= 10;
            can.then(|| Stages::new(device, &self.cloth)).flatten()
        });
        made.as_ref()
    }

    /// Whether it is a card of its own, rather than a part of the processor.
    pub fn is_discrete(&self) -> bool {
        self.gpu.info.is_discrete
    }

    /// Whether the device failed: it takes nothing on after that.
    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// What it runs on, for the log.
    pub fn name(&self) -> String {
        self.gpu.info.describe()
    }
}

/// A cloth on the card.
pub struct ClothOnCard {
    engine: Arc<ClothEngine>,
    vertices: u32,
    pinned: bool,
    middle: DVec3,
    /// How far from there any of it is.
    far: f64,
    damping: f64,
    /// The runs of each: where in the buffer of them, and how much is in it.
    threads: Vec<(u32, u32)>,
    ribs: Vec<(u32, u32)>,
    levels: Vec<(u32, u32)>,
    /// Which way the colours were last gone through.
    back: bool,
    steps: wgpu::Buffer,
    x: wgpu::Buffer,
    v: wgpu::Buffer,
    pins: wgpu::Buffer,
    planes: wgpu::Buffer,
    cloth: wgpu::BindGroup,
    weave: wgpu::BindGroup,
    solids: Option<Solids>,
    layers: Option<Layered>,
    gap: f32,
    moves: wgpu::Buffer,
    /// Where the vertices were when the frame began and how fast they went,
    /// for doing it again.
    before: wgpu::Buffer,
    was: wgpu::Buffer,
    out: wgpu::Buffer,
}

struct Solids {
    bind: wgpu::BindGroup,
    count: u32,
}

/// Where the vertices are and how fast they go, if they are near enough to
/// say; and the most finds and pairs of a step.
type Outcome = (Option<(Vec<DVec3>, Vec<DVec3>)>, [u32; 2]);

const NO_SOLIDS: &str = "nothing was said of what the cloth lies on";
const TOO_FAR: &str = "the cloth went too far from where it was";

/// The most runs of threads and ribs a cloth may be in: each is a dispatch in
/// each part of each step.
const MOST_RUNS: usize = 200;

/// The most steps a frame's numbers are kept for at a time.
const MOST_STEPS: u32 = 4096;

fn bits(of: impl Iterator<Item = f32>) -> impl Iterator<Item = u32> {
    of.map(f32::to_bits)
}

impl ClothOnCard {
    /// Puts `input` on the card. Not one it has no room for or counts too
    /// coarsely for.
    pub fn new(engine: &Arc<ClothEngine>, input: &ClothInput) -> Option<Self> {
        let n = input.points.len();
        let device = &engine.gpu.device;
        let limits = device.limits();
        let bounds = |f: fn(DVec3, DVec3) -> DVec3, from: f64| {
            input
                .points
                .iter()
                .fold(DVec3::splat(from), |a, p| f(a, *p))
        };
        let (low, high) = (bounds(DVec3::min, f64::MAX), bounds(DVec3::max, f64::MIN));
        let middle = (low + high) * 0.5;
        let (threads, thread_runs) = input.threads.sorted(n, |t| t.ends);
        let (ribs, rib_runs) = input.ribs.sorted(n, |r| r.ends);
        let runs = || thread_runs.iter().chain(&rib_runs);
        let wide = (high - low).max_element() * 0.5 > WIDEST * 0.5;
        if n == 0 || wide || runs().count() > MOST_RUNS {
            return None;
        }

        let mut table: Vec<u32> = Vec::new();
        let mut contents = Contents::default();
        let mut put = |at: &mut u32, words: &mut dyn Iterator<Item = u32>| {
            *at = table.len() as u32;
            table.extend(words);
        };
        put(
            &mut contents.folds_at,
            &mut input.folds.start.iter().copied(),
        );
        let pair = |(i, w): &(u32, f32)| [*i, w.to_bits()];
        put(
            &mut contents.folds,
            &mut input.folds.items.iter().flat_map(pair),
        );
        put(
            &mut contents.tethers_at,
            &mut input.tethers.start.iter().copied(),
        );
        put(
            &mut contents.tethers,
            &mut input.tethers.items.iter().flat_map(pair),
        );
        let thread = |t: &ClothThread| {
            // A length of nought has no sign to say that it only pulls.
            let length = t.length.max(f32::MIN_POSITIVE);
            let length = if t.pulls_only { -length } else { length };
            [t.ends[0], t.ends[1], length.to_bits(), t.give.to_bits()]
        };
        put(&mut contents.threads, &mut threads.iter().flat_map(thread));
        let rib = |r: &ClothRib| {
            let [a, i, b] = r.ends;
            [
                a,
                i,
                b,
                r.along.to_bits(),
                r.bent.to_bits(),
                r.give.to_bits(),
            ]
        };
        put(&mut contents.ribs, &mut ribs.iter().flat_map(rib));
        put(
            &mut contents.faces_at,
            &mut input.faces.start.iter().copied(),
        );
        put(&mut contents.faces, &mut input.faces.items.iter().copied());
        put(
            &mut contents.tris,
            &mut input.tris.iter().flatten().copied(),
        );
        put(
            &mut contents.creased_at,
            &mut input.creased.start.iter().copied(),
        );
        let which = |(c, k): &(u32, u32)| c << 2 | k;
        put(
            &mut contents.creased,
            &mut input.creased.items.iter().map(which),
        );
        let crease = |c: &ClothCrease| {
            let numbers = c.weights.into_iter().chain([c.bent, c.stiffness]);
            let ends = c.ends.into_iter();
            ends.chain(bits(numbers)).collect::<Vec<_>>()
        };
        put(
            &mut contents.creases,
            &mut input.creases.iter().flat_map(crease),
        );

        let most = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let biggest = (table.len() * 4).max(n * 7 * 16) as u64;
        let widest = runs().map(|r| r.len()).fold(n, usize::max) as u32;
        if biggest > most || widest.div_ceil(SIDE) > limits.max_compute_workgroups_per_dimension {
            return None;
        }

        let near = |p: &DVec3| (*p - middle).as_vec3();
        let points: Vec<[f32; 4]> = input
            .points
            .iter()
            .zip(&input.light)
            .map(|(p, w)| near(p).extend(*w).to_array())
            .collect();
        let speeds = input
            .speeds
            .iter()
            .map(|v| v.as_vec3().extend(0.0).to_array());
        let speeds: Vec<[f32; 4]> = speeds.collect();
        let storage = wgpu::BufferUsages::STORAGE;
        let taken = wgpu::BufferUsages::COPY_DST;
        let read = wgpu::BufferUsages::COPY_SRC;
        let made = |label, contents: &[u8], usage| {
            // A binding may not be empty.
            let contents = if contents.is_empty() {
                &[0; 16]
            } else {
                contents
            };
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let empty = |label, size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(16) as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let x = made(
            "cloth x",
            bytemuck::cast_slice(&points),
            storage | read | taken,
        );
        let was = made("cloth was", bytemuck::cast_slice(&points), storage | taken);
        let before = empty("cloth before", n * 32, read | taken);
        let v = made(
            "cloth v",
            bytemuck::cast_slice(&speeds),
            storage | read | taken,
        );
        let seen = empty("cloth seen", n * 3 * 16, storage);
        let table = made("cloth weave", bytemuck::cast_slice(&table), storage);
        let layered = input.layers.is_some();
        let pinned = input.light.contains(&0.0);
        let pins = empty(
            "cloth pins",
            if pinned { n * 32 } else { 0 },
            storage | taken,
        );
        let planes = empty("cloth planes", n * 7 * 16, storage);
        let moves = empty(
            "cloth moves",
            if layered { n * 16 } else { 0 },
            storage | taken,
        );
        let layers = match &input.layers {
            Some(layers) => {
                let stages = engine.layers()?;
                let made = Layered::new(device, stages, input, layers, &moves);
                Some(made?)
            }
            None => None,
        };

        // Where the numbers of a dispatch begin has to be a multiple of this.
        let apart = limits.min_uniform_buffer_offset_alignment.max(64);
        let mut runs: Vec<u8> = Vec::new();
        let mut run = |r: &Range<usize>| {
            let (at, count) = (runs.len(), r.len() as u32);
            runs.extend(bytemuck::bytes_of(&[r.start as u32, count]));
            runs.resize(at + apart as usize, 0);
            (at as u32, count)
        };
        let threads = thread_runs.iter().map(&mut run).collect();
        let ribs = rib_runs.iter().map(&mut run).collect();
        let levels = layers.iter().flat_map(|l| &l.levels);
        let levels = levels.map(&mut run).collect();
        // One for what goes over every vertex and asks for none.
        run(&(0..0));
        let uniform = wgpu::BufferUsages::UNIFORM;
        let runs = made("cloth runs", &runs, uniform);
        let steps = empty(
            "cloth steps",
            (apart * MOST_STEPS) as usize,
            uniform | taken,
        );
        let contents = made("cloth contents", bytemuck::bytes_of(&contents), uniform);

        let of = |buffer, size: usize| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: std::num::NonZeroU64::new(size as u64),
            })
        };
        let bind = |label, layout, resources: Vec<wgpu::BindingResource>| {
            let entries: Vec<_> = resources
                .into_iter()
                .zip(0..)
                .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &entries,
            })
        };
        let cloth = bind(
            "cloth",
            &engine.cloth,
            vec![
                of(&steps, size_of::<Step>()),
                of(&runs, 8),
                contents.as_entire_binding(),
                x.as_entire_binding(),
                was.as_entire_binding(),
                v.as_entire_binding(),
                seen.as_entire_binding(),
            ],
        );
        let weave = bind(
            "cloth weave",
            &engine.weave,
            vec![
                table.as_entire_binding(),
                pins.as_entire_binding(),
                planes.as_entire_binding(),
                moves.as_entire_binding(),
            ],
        );
        let mapped = wgpu::BufferUsages::MAP_READ;
        Some(Self {
            vertices: n as u32,
            pinned,
            middle,
            far: (high - low).max_element() * 0.5,
            damping: input.damping.clamp(0.0, 1.0),
            threads,
            ribs,
            back: false,
            out: empty("cloth out", n * 32 + 16, mapped | taken),
            steps,
            x,
            v,
            pins,
            planes,
            cloth,
            weave,
            solids: None,
            gap: input.layers.as_ref().map_or(0.0, |l| l.gap),
            layers,
            levels,
            moves,
            before,
            was,
            engine: engine.clone(),
        })
    }

    /// How far from its middle any of it is, metres: what `f32` rounds to
    /// there is how finely it can move.
    pub fn reach(&self) -> f64 {
        self.far
    }

    /// Takes the cloth through a frame: where its vertices are then, and how
    /// fast they go. An error when the card did not do it, or something got
    /// further from the middle than it counts well for.
    pub fn frame(&mut self, frame: &ClothFrame) -> Result<(Vec<DVec3>, Vec<DVec3>), String> {
        let engine = self.engine.clone();
        let (device, queue) = (&engine.gpu.device, &engine.gpu.queue);
        let (steps, parts) = (frame.steps.max(1), frame.parts.max(1));
        if steps * parts > MOST_STEPS {
            return Err("too many steps in a frame".into());
        }
        if let Some((from, to)) = frame.pins.filter(|_| self.pinned) {
            let both = from.iter().zip(to).flat_map(|(a, b)| [a, b]);
            let both = both.map(|p| (*p - self.middle).as_vec3().extend(0.0).to_array());
            let both: Vec<[f32; 4]> = both.collect();
            queue.write_buffer(&self.pins, 0, bytemuck::cast_slice(&both));
        }
        if let Some(solids) = frame.solids {
            self.solids = Some(self.put_solids(solids)?);
        }
        let count = self.solids.as_ref().ok_or(NO_SOLIDS)?.count;

        let limits = device.limits();
        let apart = limits.min_uniform_buffer_offset_alignment.max(64);
        let dt = frame.seconds / f64::from(steps);
        let h = dt / f64::from(parts);
        let mut numbers: Vec<u8> = Vec::new();
        for s in 0..steps {
            for p in 1..=parts {
                let done = f64::from(p) / f64::from(parts);
                let of_frame = |done: f64| ((f64::from(s) + done) / f64::from(steps)) as f32;
                let step = Step {
                    gravity: frame.gravity.as_vec3().to_array(),
                    h: h as f32,
                    per: (1.0 / (h * h)) as f32,
                    of_step: 1.0 / parts as f32,
                    done: done as f32,
                    keep: (1.0 - self.damping).powf(h) as f32,
                    dt: dt as f32,
                    through: of_frame(done),
                    before: of_frame(0.0),
                    after: of_frame(1.0),
                    vertices: self.vertices,
                    colliders: count,
                    layers: u32::from(self.layers.is_some()),
                    gap: self.gap,
                };
                numbers.extend(bytemuck::bytes_of(&step));
                numbers.resize(numbers.len().next_multiple_of(apart as usize), 0);
            }
        }
        queue.write_buffer(&self.steps, 0, &numbers);

        let back = self.back;
        loop {
            self.go_through(steps, parts, apart)?;
            let (out, near) = self.outcome()?;
            let Some(layers) = &mut self.layers else {
                return out.ok_or_else(|| TOO_FAR.into());
            };
            let stages = engine.layers().ok_or("no shaders for layers")?;
            let room = layers.had_room(device, stages, &self.moves, near);
            if room.ok_or("a cloth has too many layers for the graphics card")? {
                return out.ok_or_else(|| TOO_FAR.into());
            }
            self.start_again(back);
        }
    }

    /// Puts it back to where the frame began.
    fn start_again(&mut self, back: bool) {
        self.back = back;
        let gpu = &self.engine.gpu;
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let bytes = u64::from(self.vertices) * 16;
        encoder.copy_buffer_to_buffer(&self.before, 0, &self.x, 0, bytes);
        encoder.copy_buffer_to_buffer(&self.before, 0, &self.was, 0, bytes);
        encoder.copy_buffer_to_buffer(&self.before, bytes, &self.v, 0, bytes);
        if let Some(layers) = &self.layers {
            let size = layers.wrong.size();
            encoder.copy_buffer_to_buffer(&layers.wrong_before, 0, &layers.wrong, 0, size);
            encoder.clear_buffer(&self.moves, 0, None);
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// Has the card take it through a frame of so many `steps` in so many
    /// `parts`, the numbers of each `apart` from the next's.
    fn go_through(&mut self, steps: u32, parts: u32, apart: u32) -> Result<(), String> {
        let engine = self.engine.clone();
        let (device, queue) = (&engine.gpu.device, &engine.gpu.queue);
        let solids = self.solids.as_ref().ok_or(NO_SOLIDS)?;
        let layers = self.layers.as_ref().zip(engine.layers());
        let bytes = u64::from(self.vertices) * 16;
        let all = self.vertices.div_ceil(SIDE);
        let mut waiting = 0;
        let mut encoder = device.create_command_encoder(&Default::default());
        if let Some((layers, _)) = &layers {
            encoder.copy_buffer_to_buffer(&self.x, 0, &self.before, 0, bytes);
            encoder.copy_buffer_to_buffer(&self.v, 0, &self.before, bytes, bytes);
            let size = layers.wrong.size();
            encoder.copy_buffer_to_buffer(&layers.wrong, 0, &layers.wrong_before, 0, size);
        }
        for s in 0..steps {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("cloth"),
                timestamp_writes: None,
            });
            let first = s * parts * apart;
            pass.set_bind_group(0, &self.cloth, &[first, 0]);
            if solids.count > 0 {
                pass.set_bind_group(1, &solids.bind, &[]);
                pass.set_pipeline(&engine.touch);
                pass.dispatch_workgroups(all, 1, 1);
            }
            pass.set_bind_group(1, &self.weave, &[]);
            pass.set_pipeline(&engine.begin);
            pass.dispatch_workgroups(all, 1, 1);
            if let Some((layers, stages)) = &layers {
                self.find(&mut pass, layers, stages, first);
            }
            for p in 0..parts {
                let at = first + p * apart;
                pass.set_bind_group(0, &self.cloth, &[at, 0]);
                pass.set_pipeline(&engine.go);
                pass.dispatch_workgroups(all, 1, 1);
                pass.set_pipeline(&engine.unbend);
                for (run, count) in &self.ribs {
                    pass.set_bind_group(0, &self.cloth, &[at, *run]);
                    pass.dispatch_workgroups(count.div_ceil(SIDE), 1, 1);
                }
                pass.set_pipeline(&engine.draw);
                // There one time and back the next, so as to favour none.
                let count = self.threads.len();
                for k in 0..count {
                    let (run, count) = self.threads[if self.back { count - 1 - k } else { k }];
                    pass.set_bind_group(0, &self.cloth, &[at, run]);
                    pass.dispatch_workgroups(count.div_ceil(SIDE), 1, 1);
                }
                self.back = !self.back;
                if let Some((layers, stages)) = &layers {
                    pass.set_bind_group(1, layers.bind(), &[]);
                    pass.set_pipeline(&stages.part);
                    pass.dispatch_workgroups_indirect(layers.groups(), 12);
                    pass.set_bind_group(1, &self.weave, &[]);
                }
                pass.set_pipeline(&engine.stay);
                pass.dispatch_workgroups(all, 1, 1);
            }
            if solids.count > 0 {
                pass.set_bind_group(1, &solids.bind, &[]);
                pass.set_pipeline(&engine.keep_out);
                pass.dispatch_workgroups(all, 1, 1);
            }
            if let Some((layers, stages)) = &layers {
                pass.set_bind_group(1, layers.bind(), &[]);
                pass.set_pipeline(&stages.forget);
                pass.dispatch_workgroups(layers.remembered().div_ceil(SIDE), 1, 1);
                pass.set_pipeline(&stages.settle);
                pass.dispatch_workgroups_indirect(layers.groups(), 12);
            }
            drop(pass);
            waiting += self.vertices as usize * parts as usize;
            if waiting > AT_ONCE {
                queue.submit([encoder.finish()]);
                encoder = device.create_command_encoder(&Default::default());
                waiting = 0;
            }
        }
        encoder.copy_buffer_to_buffer(&self.x, 0, &self.out, 0, bytes);
        encoder.copy_buffer_to_buffer(&self.v, 0, &self.out, bytes, bytes);
        if let Some((layers, _)) = &layers {
            encoder.copy_buffer_to_buffer(layers.found(), 8, &self.out, bytes * 2, 8);
        }
        queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Finds what is near what in the cloth, for the step whose numbers are
    /// at `first`.
    fn find(&self, pass: &mut wgpu::ComputePass, layers: &Layered, stages: &Stages, first: u32) {
        let all = self.vertices.div_ceil(SIDE);
        pass.set_bind_group(1, layers.bind(), &[]);
        pass.set_pipeline(&stages.begin);
        pass.dispatch_workgroups(1, 1, 1);
        for stage in [&stages.drift, &stages.ways] {
            pass.set_pipeline(stage);
            pass.dispatch_workgroups(all, 1, 1);
        }
        pass.set_pipeline(&stages.fit);
        for (run, count) in &self.levels {
            pass.set_bind_group(0, &self.cloth, &[first, *run]);
            pass.dispatch_workgroups(count.div_ceil(SIDE), 1, 1);
        }
        pass.set_pipeline(&stages.corners);
        pass.dispatch_workgroups(all, 1, 1);
        if layers.edge_count() > 0 {
            pass.set_pipeline(&stages.lines);
            pass.dispatch_workgroups(layers.edge_count().div_ceil(SIDE), 1, 1);
        }
        let count = |pass: &mut wgpu::ComputePass, stage| {
            pass.set_bind_group(0, layers.count(), &[]);
            pass.set_pipeline(stage);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_bind_group(0, &self.cloth, &[first, 0]);
        };
        count(pass, &stages.count_finds);
        pass.set_bind_group(1, layers.bind(), &[]);
        pass.set_pipeline(&stages.meet);
        pass.dispatch_workgroups_indirect(layers.groups(), 0);
        count(pass, &stages.count_pairs);
        pass.set_bind_group(1, &self.weave, &[]);
    }

    /// What came of it: where the vertices are and how fast they go, unless
    /// that is too far off, and how much was near how much at the most.
    fn outcome(&mut self) -> Result<Outcome, String> {
        let whole = u64::from(self.vertices) * 32 + 16;
        crate::wait::mapped(&self.engine.gpu.device, &self.out, whole)?;
        if self.engine.has_failed() {
            return Err("the graphics card refused a part of it".into());
        }
        let out = {
            let view = self.out.slice(..whole).get_mapped_range();
            let all: &[[f32; 4]] = bytemuck::cast_slice(&view);
            let (x, v) = all.split_at(self.vertices as usize);
            let (v, near) = v.split_at(self.vertices as usize);
            let vector = |p: &[f32; 4]| Vec3::new(p[0], p[1], p[2]).as_dvec3();
            let far = x.iter().map(|p| vector(p).abs().max_element());
            let far = far.fold(
                0.0,
                |a: f64, b| if b.is_finite() { a.max(b) } else { f64::MAX },
            );
            let x: Vec<DVec3> = x.iter().map(|p| vector(p) + self.middle).collect();
            let v: Vec<DVec3> = v.iter().map(vector).collect();
            self.far = far;
            let near = [near[0][0].to_bits(), near[0][1].to_bits()];
            ((far <= WIDEST).then_some((x, v)), near)
        };
        self.out.unmap();
        Ok(out)
    }

    fn put_solids(&self, solids: &[ClothSolid]) -> Result<Solids, String> {
        let device = &self.engine.gpu.device;
        let mut heads: Vec<u32> = Vec::new();
        let mut tris: Vec<u32> = Vec::new();
        let mut points: Vec<[f32; 4]> = Vec::new();
        let mut nodes: Vec<[u32; 8]> = Vec::new();
        let head = solids.len() * 8;
        let middle = self.middle.as_vec3();
        for s in solids {
            heads.extend([
                nodes.len() as u32,
                (head + tris.len()) as u32,
                (points.len() / 2) as u32,
                s.gap.to_bits(),
                s.grip.to_bits(),
                s.stride.to_bits(),
                0,
                0,
            ]);
            tris.extend(s.order.iter().flat_map(|t| s.tris[*t as usize]));
            let both = s.from.iter().zip(s.to).flat_map(|(a, b)| [a, b]);
            points.extend(both.map(|p| (*p - middle).extend(0.0).to_array()));
            nodes.extend(s.nodes.iter().map(|(b, first, count)| {
                // A hair larger, for the rounding of the moves.
                let hair = Vec3::splat(1e-5);
                let (low, high) = (b.min - middle - hair, b.max - middle + hair);
                let [a, b, c] = low.to_array().map(f32::to_bits);
                let [d, e, f] = high.to_array().map(f32::to_bits);
                [a, b, c, *first, d, e, f, *count]
            }));
        }
        heads.extend(tris);
        let made = |label, contents: &[u8]| {
            let contents = if contents.is_empty() {
                &[0; 32]
            } else {
                contents
            };
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let limits = device.limits();
        let most = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let biggest = (heads.len() * 4)
            .max(points.len() * 16)
            .max(nodes.len() * 32);
        if biggest as u64 > most {
            return Err("what the cloth lies on does not fit on the graphics card".into());
        }
        let nodes = made("cloth solid nodes", bytemuck::cast_slice(&nodes));
        let points = made("cloth solid points", bytemuck::cast_slice(&points));
        let heads = made("cloth solids", bytemuck::cast_slice(&heads));
        let buffers = [&self.planes, &nodes, &points, &heads];
        let entries: Vec<_> = buffers
            .into_iter()
            .zip(0..)
            .map(|(buffer, binding)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        Ok(Solids {
            bind: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cloth solids"),
                layout: &self.engine.solids,
                entries: &entries,
            }),
            count: solids.len() as u32,
        })
    }
}
