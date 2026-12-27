//! What a compiled material needs on the device.
//!
//! `kreate-shader` turns a graph into WGSL and a block of numbers; this is the
//! other side of that contract — the bind group the generated code names, and
//! the pipeline cache that makes "one graph, one compiler" affordable.
//!
//! **This crate does not depend on that one**, and the reason is the seam §0
//! draws: `kreate-render` never sees a `Document`, and a compiled material
//! carries image *identities*, which are the document's. So what arrives here
//! is what arrives everywhere else — text, numbers and pixels — and the
//! application does the joining. A dependency the other way would have been one
//! line and would have quietly given the renderer the whole scene model.
//!
//! # The shape of the graph is the cache key
//!
//! The compiler puts a material's constants in a uniform rather than in the
//! text, so two materials that differ only in their numbers produce identical
//! code. That is what lets this keep one pipeline per *shape* instead of one
//! per material, and it is why a colour slider does not stutter: dragging it
//! writes sixteen bytes.
//!
//! # A picture is a binding of its own
//!
//! Bindless is not in wgpu's core (v1 §4.7), so a material's images cannot be
//! indexed by a number the shader computes. They need not be: which image a
//! node samples is known when its code is written. So each is a binding, in
//! the order the compiler lists them, and the layout is by how many there are
//! ([`layout`]) — no more pipelines for it, since the count is the code's.
//!
//! What is bound is the one texture the device has of a picture
//! ([`crate::pictures`]), at its own size and in its own format: sRGB for a
//! colour, plain numbers for a roughness or a normal map, which an sRGB
//! texture would bend by a curve it was never encoded with — a roughness of
//! 0.5 would shade as 0.21.
//!
//! # A shader takes seconds, a frame does not wait
//!
//! A device's compiler needs a second or more for the rendered pass with a new
//! kind of material in it, and a picture on its way from a document needs
//! some milliseconds. Both are seen to beside the window's work
//! ([`crate::aside`]); until they are there a view draws the material by
//! something simpler and its pictures by their mean colours. See
//! [`crate::Viewport::set_materials`].

use std::sync::{Arc, Mutex, Weak};

use crate::aside::{lock, run_for, Lane, Made, Slot};
use crate::pictures::Held;
pub use crate::pictures::{Picture, TextureKind};

/// The bind group a material's own data arrives in.
///
/// Mirrors `kreate_shader::MATERIAL_GROUP`. Two constants rather than one
/// because the crates do not see each other; they are held together by the
/// contract test that composes a compiled material against this library.
pub const MATERIAL_GROUP: u32 = 3;

/// The bind group layout of every material with so many pictures.
pub fn layout(device: &wgpu::Device, pictures: usize) -> wgpu::BindGroupLayout {
    let entry = |binding: u32, ty: wgpu::BindingType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let mut entries = vec![
        entry(
            0,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        ),
        entry(
            1,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        ),
    ];
    entries.extend((0..pictures as u32).map(|k| {
        entry(
            2 + k,
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        )
    }));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("material"),
        entries: &entries,
    })
}

/// How every material reads its pictures.
pub fn sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("material"),
        // Repeat, which is what a texture on a surface means when the UVs run
        // past one.
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        // A floor seen at a glancing angle is minified far more along one
        // axis than the other, and a plain trilinear tap picks the level
        // for the worse axis — the floor goes to mush a few metres out.
        // Sixteen is what every desktop part supports; wgpu clamps it
        // where it is not.
        anisotropy_clamp: 16,
        ..Default::default()
    })
}

/// A material's data on the device: its numbers, and the pictures it reads.
pub struct Material {
    constants: wgpu::Buffer,
    pictures: Vec<Arc<Held>>,
    bind: wgpu::BindGroup,
    /// How many of the pictures are in the bind group as themselves, the
    /// others being no more than a colour yet.
    arrived: usize,
}

impl Material {
    /// Puts a compiled material's numbers and pictures on the device, and
    /// returns when they are there.
    ///
    /// `pictures` is parallel to `kreate_shader::Compiled::images`: a caller
    /// handing them in another order would give the material somebody else's
    /// textures, which is why the contract is stated rather than implied.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        constants: &[[f32; 4]],
        pictures: &[Arc<Picture>],
    ) -> Self {
        let held = pictures
            .iter()
            .map(|p| crate::pictures::hold(device, queue, p, u32::MAX, false))
            .collect();
        Self::of(device, &sampler(device), constants, held)
    }

    pub(crate) fn of(
        device: &wgpu::Device,
        sampler: &wgpu::Sampler,
        constants: &[[f32; 4]],
        pictures: Vec<Arc<Held>>,
    ) -> Self {
        let constants = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("material constants"),
                // A uniform cannot be empty, and a material with no constants
                // at all is not a thing the compiler emits — but the buffer's
                // size is its own rule and the two should not have to agree by
                // luck.
                contents: match constants {
                    [] => bytemuck::bytes_of(&[0.0f32; 4]),
                    some => bytemuck::cast_slice(some),
                },
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );
        let (bind, arrived) = bind(device, sampler, &constants, &pictures);
        Self {
            constants,
            pictures,
            bind,
            arrived,
        }
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind
    }

    /// Rewrites the numbers without touching the code or the textures.
    ///
    /// What a colour slider costs: one buffer write. The whole reason the
    /// compiler keeps constants out of the text.
    pub fn set_constants(&self, queue: &wgpu::Queue, constants: &[[f32; 4]]) {
        if !constants.is_empty() {
            queue.write_buffer(&self.constants, 0, bytemuck::cast_slice(constants));
        }
    }

    /// Whether it reads these very pictures, no larger than `limit`.
    pub(crate) fn reads(&self, pictures: &[Arc<Held>]) -> bool {
        self.pictures.len() == pictures.len()
            && self
                .pictures
                .iter()
                .zip(pictures)
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }

    /// How many pictures it reads.
    pub(crate) fn pictures(&self) -> usize {
        self.pictures.len()
    }

    /// How many numbers it has room for.
    pub(crate) fn slots(&self) -> usize {
        self.constants.size() as usize / 16
    }

    /// Returns when all of its pictures are there.
    pub(crate) fn wait(&self) {
        self.pictures.iter().for_each(|p| p.wait());
    }

    /// Whether a picture of it is still on its way.
    pub(crate) fn waits(&self) -> bool {
        self.pictures.iter().any(|p| p.on_its_way())
    }

    /// Takes up the pictures that have come since. Whether there were any.
    pub(crate) fn take_up(&mut self, device: &wgpu::Device, sampler: &wgpu::Sampler) -> bool {
        if self.arrived == self.pictures.len() || count_there(&self.pictures) == self.arrived {
            return false;
        }
        (self.bind, self.arrived) = bind(device, sampler, &self.constants, &self.pictures);
        true
    }
}

fn count_there(pictures: &[Arc<Held>]) -> usize {
    pictures.iter().filter(|p| !p.on_its_way()).count()
}

/// The bind group, and how many of the pictures were there for it.
fn bind(
    device: &wgpu::Device,
    sampler: &wgpu::Sampler,
    constants: &wgpu::Buffer,
    pictures: &[Arc<Held>],
) -> (wgpu::BindGroup, usize) {
    // Counted first: one that comes between is then taken up again, rather
    // than counted and not in it.
    let arrived = count_there(pictures);
    let views: Vec<wgpu::TextureView> = pictures.iter().map(|p| p.view()).collect();
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 0,
            resource: constants.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Sampler(sampler),
        },
    ];
    entries.extend(
        views
            .iter()
            .enumerate()
            .map(|(k, view)| wgpu::BindGroupEntry {
                binding: 2 + k as u32,
                resource: wgpu::BindingResource::TextureView(view),
            }),
    );
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("material"),
        layout: &layout(device, pictures.len()),
        entries: &entries,
    });
    (group, arrived)
}

/// The rendered pass with one kind of material's code in it, on a device.
///
/// Known by that text rather than by a material's identity, because the text
/// is what a pipeline *is* — two materials of the same shape share one, the
/// same material recompiled after a colour change does not make a second, and
/// a second view of the scene makes none.
pub(crate) struct Program {
    device: wgpu::Device,
    pub wgsl: String,
    there: Slot<wgpu::RenderPipeline>,
}

/// Every one anyone still holds, on any device.
static PROGRAMS: Mutex<Vec<Weak<Program>>> = Mutex::new(Vec::new());
/// A build is one thread's work from end to end, and a scene has a handful of
/// kinds of material.
static LANE: Lane = Lane::new("material shader", 4);

impl Program {
    /// The one for `wgsl` on this device: there already, or being made by
    /// `make` on another thread.
    pub fn of(
        device: &wgpu::Device,
        wgsl: &str,
        make: impl FnOnce(&wgpu::Device, &str) -> wgpu::RenderPipeline + Send + 'static,
    ) -> Arc<Self> {
        let mut all = lock(&PROGRAMS);
        all.retain(|p| p.strong_count() > 0);
        let found = all
            .iter()
            .filter_map(Weak::upgrade)
            .find(|p| p.wgsl == wgsl && p.device == *device && !p.dropped());
        if let Some(found) = found {
            return found;
        }
        let made = Arc::new(Program {
            device: device.clone(),
            wgsl: wgsl.to_string(),
            there: Slot::new(),
        });
        all.push(Arc::downgrade(&made));
        drop(all);
        let its = made.clone();
        LANE.put(move || {
            run_for(&its.there, || {
                if Arc::strong_count(&its) == 1 {
                    return Err(NOT_WANTED.into());
                }
                build(&its, make)
            });
        });
        made
    }

    /// Given up because nobody wanted it: whoever asks now does.
    fn dropped(&self) -> bool {
        matches!(self.there.now(), Made::Failed(why) if why == NOT_WANTED)
    }

    /// It, if it is there.
    pub fn ready(&self) -> Option<wgpu::RenderPipeline> {
        self.there.ready()
    }

    /// Whether it is neither there nor given up.
    pub fn building(&self) -> bool {
        self.there.making()
    }

    /// Returns once it is there, or with why it never will be.
    pub fn wait(&self) -> Result<(), String> {
        match self.there.wait() {
            Made::Failed(why) => Err(why),
            _ => Ok(()),
        }
    }
}

const NOT_WANTED: &str = "it was no longer wanted";

fn build(
    program: &Program,
    make: impl FnOnce(&wgpu::Device, &str) -> wgpu::RenderPipeline,
) -> Result<wgpu::RenderPipeline, String> {
    let started = std::time::Instant::now();
    let device = &program.device;
    // Only this thread's errors: see `wgpu::ErrorScopeGuard`.
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let invalid = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = make(device, &program.wgsl);
    let error = pollster::block_on(invalid.pop()).or(pollster::block_on(internal.pop()));
    if let Some(e) = error {
        tracing::error!("a material's shader could not be built: {e}");
        return Err(e.to_string());
    }
    tracing::debug!(
        "a material's shader ({} KB of its own) built in {:.2} s",
        program.wgsl.len() / 1024,
        started.elapsed().as_secs_f32()
    );
    Ok(pipeline)
}
